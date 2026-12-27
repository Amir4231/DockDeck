use std::collections::HashMap;
use std::time::{Duration, Instant};

use sqlx::SqlitePool;

use crate::models::{PROJECT_SELECT_COLS, Project};
use crate::services::crypto::CryptoService;
use crate::services::deploy::DeployEngine;
use crate::services::docker::DockerService;

/// Normalizes an image reference so it always includes a tag (defaulting to `:latest`).
pub fn normalize_tagged_image(image_ref: &str) -> String {
    let trimmed = image_ref.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let last_segment = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if last_segment.contains(':') || last_segment.contains('@') {
        trimmed.to_string()
    } else {
        format!("{}:latest", trimmed)
    }
}

/// Spawns the lightweight background image watcher for non-GitHub-Actions projects
/// (custom Docker images with `auto_deploy = 1 AND github_owner = ''`).
pub fn spawn_auto_deploy_watcher(
    pool: SqlitePool,
    crypto: CryptoService,
    docker: DockerService,
    deploy: DeployEngine,
    data_dir: std::path::PathBuf,
) {
    tokio::spawn(async move {
        let mut last_checked: HashMap<i64, Instant> = HashMap::new();
        tokio::time::sleep(Duration::from_secs(15)).await;
        let query_sql = format!(
            "SELECT {} FROM projects WHERE auto_deploy = 1 AND trim(image_ref) != '' AND trim(github_owner) = ''",
            PROJECT_SELECT_COLS
        );

        loop {
            if crate::services::migration_domain::is_migration_standby(&data_dir) {
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
            if docker.is_connected().await {
                if let Ok(projects) = sqlx::query_as::<_, Project>(&query_sql)
                    .fetch_all(&pool)
                    .await
                {
                    let mut logged_in = false;
                    let reg_host = get_setting(&pool, &crypto, "registry_host")
                        .await
                        .ok()
                        .flatten()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "ghcr.io".to_string());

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

                        if !logged_in {
                            if let (Ok(Some(user)), Ok(Some(token))) = (
                                get_setting(&pool, &crypto, "ghcr_username").await,
                                get_setting(&pool, &crypto, "ghcr_token").await,
                            ) {
                                if !user.is_empty() && !token.is_empty() {
                                    let _ = docker.registry_login(&reg_host, &user, &token).await;
                                    logged_in = true;
                                }
                            }
                        }

                        match docker.remote_manifest_fingerprint(&project.image_ref).await {
                            Ok(remote_fp) => {
                                if project.last_image_digest.is_empty() {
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
