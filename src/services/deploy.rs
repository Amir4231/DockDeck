use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{Context, Result};
use chrono::Utc;
use sqlx::SqlitePool;
use tokio::fs;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

use crate::error::{AppError, AppResult};
use crate::models::{EnvVarRow, Project, ProjectRoute};
use crate::services::activity::record_activity;
use crate::services::compose_gen::{ResourceLimits, generate_simple_compose};
use crate::services::crypto::CryptoService;
use crate::services::docker::DockerService;
use crate::services::error_translator::translate_deploy_error;
use crate::services::validation::{validate_image_tag, validate_slug};

#[derive(Clone)]
pub struct DeployEngine {
    pool: SqlitePool,
    crypto: CryptoService,
    docker: DockerService,
    apps_dir: PathBuf,
    default_base_domain: String,
    locks: Arc<StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    streams: Arc<StdMutex<HashMap<i64, broadcast::Sender<String>>>>,
}

impl DeployEngine {
    pub fn new(
        pool: SqlitePool,
        crypto: CryptoService,
        docker: DockerService,
        apps_dir: PathBuf,
        default_base_domain: String,
    ) -> Self {
        Self {
            pool,
            crypto,
            docker,
            apps_dir,
            default_base_domain,
            locks: Arc::new(StdMutex::new(HashMap::new())),
            streams: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    fn project_lock(&self, slug: &str) -> Arc<AsyncMutex<()>> {
        let mut guard = self.locks.lock().expect("deploy locks poisoned");
        guard
            .entry(slug.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub fn is_deploying(&self, slug: &str) -> bool {
        let lock = self.project_lock(slug);
        lock.try_lock().is_err()
    }

    pub fn subscribe_logs(&self, deployment_id: i64) -> Option<broadcast::Receiver<String>> {
        let guard = self.streams.lock().expect("deploy streams poisoned");
        guard.get(&deployment_id).map(|tx| tx.subscribe())
    }

    pub fn project_dir(&self, slug: &str) -> AppResult<PathBuf> {
        validate_slug(slug)?;
        Ok(self.apps_dir.join(slug))
    }

    /// Triggers an asynchronous deployment with a per-project lock.
    /// Streams live log lines over broadcast channel and persists final status/output in SQLite.
    pub async fn trigger_deploy(
        &self,
        project: Project,
        image_tag: String,
        trigger_source: &str,
    ) -> AppResult<i64> {
        validate_slug(&project.slug)?;
        let tag = if image_tag.trim().is_empty() {
            "latest".to_string()
        } else {
            let t = image_tag.trim().to_string();
            validate_image_tag(&t)?;
            t
        };

        let lock = self.project_lock(&project.slug);
        let Ok(permit) = lock.try_lock_owned() else {
            return Err(AppError::Conflict(format!(
                "A deployment for '{}' is already in progress.",
                project.name
            )));
        };

        let started_at = Utc::now().to_rfc3339();
        let deployment_id = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO deployments (project_id, image_tag, trigger_source, status, logs, started_at)
            VALUES (?1, ?2, ?3, 'running', '', ?4)
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(&tag)
        .bind(trigger_source)
        .bind(&started_at)
        .fetch_one(&self.pool)
        .await?;

        let (tx, _) = broadcast::channel::<String>(256);
        {
            let mut guard = self.streams.lock().expect("deploy streams poisoned");
            guard.insert(deployment_id, tx.clone());
        }

        record_activity(
            &self.pool,
            &project.slug,
            "deploy_start",
            trigger_source,
            &format!("Started deployment #{} (tag: {})", deployment_id, tag),
            "ok",
        )
        .await;

        let engine = self.clone();
        let source_owned = trigger_source.to_string();
        tokio::spawn(async move {
            let _guard = permit;
            let mut logs = String::new();
            let result = engine
                .execute_deploy(&project, &tag, &mut logs, &tx)
                .await;

            let (status, final_logs) = match result {
                Ok(()) => {
                    if !project.image_ref.trim().is_empty() {
                        if let Ok(fp) = engine.docker.remote_manifest_fingerprint(&project.image_ref).await {
                            let _ = sqlx::query(
                                "UPDATE projects SET last_image_digest = ?1 WHERE id = ?2",
                            )
                            .bind(&fp)
                            .bind(project.id)
                            .execute(&engine.pool)
                            .await;
                        }
                    }
                    record_activity(
                        &engine.pool,
                        &project.slug,
                        "deploy_success",
                        &source_owned,
                        &format!("Deployment #{} succeeded (tag: {})", deployment_id, tag),
                        "ok",
                    )
                    .await;
                    ("success", logs)
                }
                Err(err) => {
                    let err_str = err.to_string();
                    push_log(&mut logs, &tx, &format!("[ERROR] {}", err_str));
                    if let Some(hint) = translate_deploy_error(&format!("{}\n{}", logs, err_str)) {
                        push_log(&mut logs, &tx, &format!("[HINT] {}", hint));
                    }
                    record_activity(
                        &engine.pool,
                        &project.slug,
                        "deploy_failed",
                        &source_owned,
                        &format!("Deployment #{} failed: {}", deployment_id, err_str),
                        "error",
                    )
                    .await;
                    ("failed", logs)
                }
            };

            let finished_at = Utc::now().to_rfc3339();
            if let Err(e) = sqlx::query(
                "UPDATE deployments SET status = ?1, logs = ?2, finished_at = ?3 WHERE id = ?4",
            )
            .bind(status)
            .bind(&final_logs)
            .bind(&finished_at)
            .bind(deployment_id)
            .execute(&engine.pool)
            .await
            {
                tracing::error!(error = %e, deployment_id, "Failed to save deployment result");
            }

            let _ = tx.send(format!("__DONE__:{}", status));
            let mut guard = engine.streams.lock().expect("deploy streams poisoned");
            guard.remove(&deployment_id);
        });

        Ok(deployment_id)
    }

    async fn execute_deploy(
        &self,
        project: &Project,
        image_tag: &str,
        logs: &mut String,
        tx: &broadcast::Sender<String>,
    ) -> Result<()> {
        let project_dir = self.apps_dir.join(&project.slug);
        fs::create_dir_all(&project_dir)
            .await
            .with_context(|| format!("Failed to create app directory {}", project_dir.display()))?;

        push_log(
            logs,
            tx,
            &format!("==> Preparing deployment for {} (tag: {})", project.slug, image_tag),
        );

        let base_domain = self
            .get_setting("base_domain")
            .await?
            .unwrap_or_else(|| self.default_base_domain.clone());
        let registry_host = self
            .get_setting("registry_host")
            .await?
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "ghcr.io".to_string());
        let proxy_network = self
            .get_setting("proxy_network")
            .await?
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "proxy".to_string());
        let traefik_entrypoint = self
            .get_setting("traefik_entrypoint")
            .await?
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "web".to_string());
        let ghcr_user = self.get_setting("ghcr_username").await?;
        let ghcr_token = self.get_setting("ghcr_token").await?;

        if let (Some(user), Some(token)) = (ghcr_user.as_deref(), ghcr_token.as_deref()) {
            if !user.is_empty() && !token.is_empty() {
                push_log(logs, tx, &format!("==> Authenticating with {}...", registry_host));
                let login_out = self.docker.registry_login(&registry_host, user, token).await?;
                for line in login_out.lines() {
                    if !line.trim().is_empty() {
                        push_log(logs, tx, line.trim());
                    }
                }
            }
        }

        let routes = sqlx::query_as::<_, ProjectRoute>(
            "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;

        let compose_yaml = if project.compose_mode == "custom_compose" {
            if project.custom_compose_yaml.trim().is_empty() {
                anyhow::bail!("Custom Compose YAML is empty");
            }
            project.custom_compose_yaml.clone()
        } else {
            let limits = ResourceLimits {
                memory_limit_mb: project.memory_limit_mb,
                cpu_limit: project.cpu_limit.clone(),
                proxy_network,
                traefik_entrypoint,
            };
            generate_simple_compose(&project.slug, &base_domain, &routes, &limits)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?
        };

        let compose_path = project_dir.join("compose.yml");
        atomic_write_file(&compose_path, compose_yaml.as_bytes(), false).await?;
        push_log(logs, tx, &format!("==> Wrote {}", compose_path.display()));

        let env_rows = sqlx::query_as::<_, EnvVarRow>(
            "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;

        let mut env_content = String::new();
        env_content.push_str("# Managed by DockDeck — secrets decrypted at deploy time\n");
        if !project.image_ref.trim().is_empty() {
            env_content.push_str(&format!(
                "IMAGE_NAME={}\n",
                format_env_value(project.image_ref.trim())
            ));
        }
        env_content.push_str(&format!("IMAGE_TAG={}\n", format_env_value(image_tag)));

        for row in &env_rows {
            let decrypted = self.crypto.decrypt(&row.value_encrypted)?;
            env_content.push_str(&format!("{}={}\n", row.key, format_env_value(&decrypted)));
        }

        let env_path = project_dir.join(".env");
        atomic_write_file(&env_path, env_content.as_bytes(), true).await?;
        push_log(
            logs,
            tx,
            &format!(
                "==> Wrote {} ({} variables, mode 0600)",
                env_path.display(),
                env_rows.len()
            ),
        );

        push_log(logs, tx, "==> Running: docker compose pull");
        let (pull_ok, pull_out) = self
            .docker
            .run_compose(&project_dir, &project.slug, &["pull"])
            .await?;
        for line in pull_out.lines() {
            push_log(logs, tx, line);
        }
        if !pull_ok {
            anyhow::bail!("docker compose pull exited with non-zero status");
        }

        push_log(logs, tx, "==> Running: docker compose up -d --remove-orphans");
        let (up_ok, up_out) = self
            .docker
            .run_compose(
                &project_dir,
                &project.slug,
                &["up", "-d", "--remove-orphans"],
            )
            .await?;
        for line in up_out.lines() {
            push_log(logs, tx, line);
        }
        if !up_ok {
            anyhow::bail!("docker compose up exited with non-zero status");
        }

        push_log(logs, tx, "==> Running: docker image prune -f");
        if let Ok(prune_out) = self.docker.prune_dangling_images().await {
            for line in prune_out.lines() {
                if !line.trim().is_empty() {
                    push_log(logs, tx, line.trim());
                }
            }
        }

        push_log(logs, tx, "==> Deployment completed successfully.");
        Ok(())
    }

    async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let row: Option<(Vec<u8>,)> =
            sqlx::query_as("SELECT value_encrypted FROM settings WHERE key = ?1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        match row {
            Some((blob,)) => Ok(Some(self.crypto.decrypt(&blob)?)),
            None => Ok(None),
        }
    }
}

fn push_log(logs: &mut String, tx: &broadcast::Sender<String>, line: &str) {
    logs.push_str(line);
    logs.push('\n');
    let _ = tx.send(line.to_string());
}

fn format_env_value(val: &str) -> String {
    if val.is_empty() {
        return String::new();
    }
    let needs_quotes = val.contains(' ')
        || val.contains('#')
        || val.contains('"')
        || val.contains('\'')
        || val.contains('\n')
        || val.contains('$');
    if needs_quotes {
        let escaped = val
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        format!("\"{}\"", escaped)
    } else {
        val.to_string()
    }
}

async fn atomic_write_file(path: &Path, bytes: &[u8], secret: bool) -> Result<()> {
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );
    let tmp_path = path.with_file_name(tmp_name);

    fs::write(&tmp_path, bytes)
        .await
        .with_context(|| format!("Failed to write temp file {}", tmp_path.display()))?;

    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        fs::set_permissions(&tmp_path, perms)
            .await
            .context("Failed to chmod 0600 on .env temp file")?;
    }

    #[cfg(not(unix))]
    let _ = secret;

    fs::rename(&tmp_path, path)
        .await
        .with_context(|| format!("Failed to atomically move file to {}", path.display()))?;

    Ok(())
}
