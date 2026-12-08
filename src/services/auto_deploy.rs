use std::collections::HashMap;
use std::time::{Duration, Instant};

use sqlx::SqlitePool;

use crate::models::Project;
use crate::services::crypto::CryptoService;
use crate::services::deploy::DeployEngine;
use crate::services::docker::DockerService;

/// Normalizes an image reference so it always includes a tag (defaulting to `:latest`).
pub fn normalize_tagged_image(image_ref: &str) -> String {
    let trimmed = image_ref.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Check if the final path segment already contains a `:` tag or `@sha256:` digest
    let last_segment = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if last_segment.contains(':') || last_segment.contains('@') {
        trimmed.to_string()
    } else {
        format!("{}:latest", trimmed)
    }
}

/// Spawns the lightweight background image watcher for Zero-Secrets Auto-Deploy.
/// Checks each project with `auto_deploy = 1` on its configured interval and triggers
/// a deployment whenever the remote registry manifest changes.
pub fn spawn_auto_deploy_watcher(
    pool: SqlitePool,
    crypto: CryptoService,
    docker: DockerService,
    deploy: DeployEngine,
) {
    tokio::spawn(async move {
        let mut last_checked: HashMap<i64, Instant> = HashMap::new();
        // Initial short grace delay after boot
        tokio::time::sleep(Duration::from_secs(15)).await;

        loop {
            if docker.is_connected().await {
                if let Ok(projects) = sqlx::query_as::<_, Project>(
                    r#"
                    SELECT id, name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml,
                           memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs, last_image_digest,
                           webhook_secret_hash, webhook_token_encrypted, created_at, updated_at
                    FROM projects
                    WHERE auto_deploy = 1 AND trim(image_ref) != ''
                    "#,
                )
                .fetch_all(&pool)
                .await
                {
                    let mut ghcr_logged_in = false;

                    for project in projects {
                        let interval = Duration::from_secs(
                            project.auto_deploy_interval_secs.clamp(30, 86_400) as u64,
                        );
                        if let Some(prev) = last_checked.get(&project.id) {
                            if prev.elapsed() < interval {
                                continue;
                            }
                        }
                        last_checked.insert(project.id, Instant::now());

                        if deploy.is_deploying(&project.slug) {
                            continue;
                        }

                        // Authenticate GHCR once per sweep if needed
                        if !ghcr_logged_in && project.image_ref.to_ascii_lowercase().starts_with("ghcr.io/") {
                            if let (Ok(Some(user)), Ok(Some(token))) = (
                                get_setting(&pool, &crypto, "ghcr_username").await,
                                get_setting(&pool, &crypto, "ghcr_token").await,
                            ) {
                                if !user.is_empty() && !token.is_empty() {
                                    let _ = docker.ghcr_login(&user, &token).await;
                                    ghcr_logged_in = true;
                                }
                            }
                        }

                        match docker.remote_manifest_fingerprint(&project.image_ref).await {
                            Ok(remote_fp) => {
                                if project.last_image_digest.is_empty() {
                                    // Baseline record on first check so we only deploy on subsequent pushes
                                    let _ = sqlx::query(
                                        "UPDATE projects SET last_image_digest = ?1 WHERE id = ?2",
                                    )
                                    .bind(&remote_fp)
                                    .bind(project.id)
                                    .execute(&pool)
                                    .await;
                                } else if remote_fp != project.last_image_digest {
                                    tracing::info!(
                                        slug = %project.slug,
                                        image = %project.image_ref,
                                        "New remote image digest detected; triggering auto-deploy"
                                    );
                                    let _ = sqlx::query(
                                        "UPDATE projects SET last_image_digest = ?1 WHERE id = ?2",
                                    )
                                    .bind(&remote_fp)
                                    .bind(project.id)
                                    .execute(&pool)
                                    .await;

                                    let _ = deploy
                                        .trigger_deploy(project, "latest".to_string(), "auto_poll")
                                        .await;
                                }
                            }
                            Err(err) => {
                                tracing::debug!(
                                    slug = %project.slug,
                                    error = %err,
                                    "Auto-deploy manifest check skipped"
                                );
                            }
                        }
                    }
                }
            }

            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

async fn get_setting(
    pool: &SqlitePool,
    crypto: &CryptoService,
    key: &str,
) -> anyhow::Result<Option<String>> {
    let row: Option<(Vec<u8>,)> =
        sqlx::query_as("SELECT value_encrypted FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    match row {
        Some((blob,)) => Ok(Some(crypto.decrypt(&blob)?)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_tagged_image() {
        assert_eq!(
            normalize_tagged_image("ghcr.io/amir4231/app"),
            "ghcr.io/amir4231/app:latest"
        );
        assert_eq!(
            normalize_tagged_image("ghcr.io/amir4231/app:v1.2"),
            "ghcr.io/amir4231/app:v1.2"
        );
        assert_eq!(
            normalize_tagged_image("localhost:5000/my-app"),
            "localhost:5000/my-app:latest"
        );
        assert_eq!(
            normalize_tagged_image("localhost:5000/my-app:prod"),
            "localhost:5000/my-app:prod"
        );
    }
}
