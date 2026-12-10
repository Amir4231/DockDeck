use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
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
use crate::services::framework_detect::{
    DetectedFramework, generate_dockdeck_workflow, generate_dockerfile,
};
use crate::services::github::{GitHubClient, load_github_token};
use crate::services::validation::{validate_image_tag, validate_slug};

#[derive(Clone)]
pub struct DeployEngine {
    pool: SqlitePool,
    crypto: CryptoService,
    docker: DockerService,
    github: GitHubClient,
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
        github: GitHubClient,
        apps_dir: PathBuf,
        default_base_domain: String,
    ) -> Self {
        Self {
            pool,
            crypto,
            docker,
            github,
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

    /// Triggers a direct image pull + compose up deployment (used for presets, rollbacks,
    /// custom images, or webhooks).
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
            INSERT INTO deployments (project_id, image_tag, trigger_source, status, logs, started_at, stage)
            VALUES (?1, ?2, ?3, 'running', '', ?4, 'pulling')
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(&tag)
        .bind(trigger_source)
        .bind(&started_at)
        .fetch_one(&self.pool)
        .await?;

        let (tx, _) = broadcast::channel::<String>(512);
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
                .execute_deploy(deployment_id, &project, &tag, &mut logs, &tx)
                .await;

            engine
                .finalize_deployment(deployment_id, &project, &tag, &source_owned, result, logs, &tx)
                .await;
        });

        Ok(deployment_id)
    }

    /// Triggers a full Vercel-style GitHub Actions build + GHCR pull + Traefik deploy pipeline.
    pub async fn trigger_github_deploy(
        &self,
        project: Project,
        wire_files: bool,
        auto_dockerfile: bool,
        trigger_source: &str,
        attach_run_id: Option<i64>,
    ) -> AppResult<i64> {
        validate_slug(&project.slug)?;
        if project.github_owner.trim().is_empty() || project.github_repo.trim().is_empty() {
            return Err(AppError::Validation(
                "Project is not linked to a GitHub repository".into(),
            ));
        }

        let lock = self.project_lock(&project.slug);
        let Ok(permit) = lock.try_lock_owned() else {
            return Err(AppError::Conflict(format!(
                "A deployment for '{}' is already in progress.",
                project.name
            )));
        };

        let initial_stage = if wire_files { "wiring" } else { "building" };
        let started_at = Utc::now().to_rfc3339();
        let deployment_id = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO deployments (project_id, image_tag, trigger_source, status, logs, started_at, stage, github_run_id)
            VALUES (?1, 'latest', ?2, 'running', '', ?3, ?4, ?5)
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(trigger_source)
        .bind(&started_at)
        .bind(initial_stage)
        .bind(attach_run_id)
        .fetch_one(&self.pool)
        .await?;

        let (tx, _) = broadcast::channel::<String>(512);
        {
            let mut guard = self.streams.lock().expect("deploy streams poisoned");
            guard.insert(deployment_id, tx.clone());
        }

        record_activity(
            &self.pool,
            &project.slug,
            "deploy_start",
            trigger_source,
            &format!(
                "Started GitHub Actions pipeline #{} ({}/{})",
                deployment_id, project.github_owner, project.github_repo
            ),
            "ok",
        )
        .await;

        let engine = self.clone();
        let source_owned = trigger_source.to_string();
        tokio::spawn(async move {
            let _guard = permit;
            let mut logs = String::new();
            let res = engine
                .execute_github_pipeline(
                    deployment_id,
                    &project,
                    wire_files,
                    auto_dockerfile,
                    attach_run_id,
                    &mut logs,
                    &tx,
                )
                .await;

            match res {
                Ok(tag) => {
                    engine
                        .finalize_deployment(
                            deployment_id,
                            &project,
                            &tag,
                            &source_owned,
                            Ok(()),
                            logs,
                            &tx,
                        )
                        .await;
                }
                Err(e) => {
                    engine
                        .finalize_deployment(
                            deployment_id,
                            &project,
                            "latest",
                            &source_owned,
                            Err(e),
                            logs,
                            &tx,
                        )
                        .await;
                }
            }
        });

        Ok(deployment_id)
    }

    async fn execute_github_pipeline(
        &self,
        deployment_id: i64,
        project: &Project,
        wire_files: bool,
        auto_dockerfile: bool,
        attach_run_id: Option<i64>,
        logs: &mut String,
        tx: &broadcast::Sender<String>,
    ) -> Result<String> {
        let token = load_github_token(&self.pool, &self.crypto)
            .await
            .context("GitHub is not connected. Connect your GitHub account in Settings or New Project.")?;

        let owner = project.github_owner.trim();
        let repo = project.github_repo.trim();
        let branch = if project.github_branch.trim().is_empty() {
            "main"
        } else {
            project.github_branch.trim()
        };
        let wf_path = if project.workflow_path.trim().is_empty() {
            ".github/workflows/dockdeck.yml"
        } else {
            project.workflow_path.trim()
        };

        let mut min_run_id = project.last_workflow_run_id;

        if wire_files {
            self.update_stage(deployment_id, "wiring", tx, None).await;
            push_log(
                logs,
                tx,
                &format!("==> Wiring repository {}/{} (branch: {})...", owner, repo, branch),
            );

            // 1. Sync build_arg env vars to GitHub Actions Variables
            let env_rows = sqlx::query_as::<_, EnvVarRow>(
                "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
            )
            .bind(project.id)
            .fetch_all(&self.pool)
            .await?;

            let mut build_arg_keys = Vec::new();
            for row in &env_rows {
                if row.is_build_arg == 1 {
                    let val = self.crypto.decrypt(&row.value_encrypted)?;
                    push_log(
                        logs,
                        tx,
                        &format!("--> Syncing GitHub Actions variable: {}", row.key),
                    );
                    self.github
                        .upsert_actions_variable(&token, owner, repo, &row.key, &val)
                        .await?;
                    build_arg_keys.push(row.key.clone());
                }
            }

            // 2. Ensure Dockerfile exists if auto_dockerfile enabled
            let clean_root = project.root_dir.trim().trim_matches('/');
            let df_path = if clean_root.is_empty() {
                "Dockerfile".to_string()
            } else {
                format!("{}/Dockerfile", clean_root)
            };

            if auto_dockerfile {
                let existing_df = self
                    .github
                    .get_file_text(&token, owner, repo, branch, &df_path)
                    .await?;
                if existing_df.is_none() {
                    let fw = DetectedFramework::from_key(&project.framework);
                    let route_port = sqlx::query_scalar::<_, i64>(
                        "SELECT internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC LIMIT 1",
                    )
                    .bind(project.id)
                    .fetch_optional(&self.pool)
                    .await?
                    .unwrap_or_else(|| fw.default_port() as i64)
                    .clamp(1, 65535) as u16;

                    if let Some(df_content) = generate_dockerfile(fw, route_port) {
                        push_log(
                            logs,
                            tx,
                            &format!("--> No {} found; committing {} Dockerfile", df_path, fw.label()),
                        );
                        let _ = self
                            .github
                            .upsert_file(
                                &token,
                                owner,
                                repo,
                                branch,
                                &df_path,
                                &df_content,
                                "chore(dockdeck): add generated Dockerfile",
                            )
                            .await?;
                    }
                }
            }

            // Capture baseline latest run ID before committing/dispatching workflow
            if let Ok(existing_runs) = self
                .github
                .list_workflow_runs(&token, owner, repo, wf_path, branch, 5)
                .await
            {
                if let Some(top) = existing_runs.first() {
                    min_run_id = min_run_id.max(top.id);
                }
            }

            // 3. Commit .github/workflows/dockdeck.yml (or dispatch if already up-to-date)
            let wf_yaml = generate_dockdeck_workflow(
                owner,
                repo,
                branch,
                clean_root,
                &build_arg_keys,
            );

            let committed = self
                .github
                .upsert_file(
                    &token,
                    owner,
                    repo,
                    branch,
                    wf_path,
                    &wf_yaml,
                    "ci(dockdeck): configure GitHub Actions GHCR deploy workflow",
                )
                .await?;

            let _ = sqlx::query("UPDATE projects SET github_auto_wired = 1 WHERE id = ?1")
                .bind(project.id)
                .execute(&self.pool)
                .await;

            if let Some(commit_sha) = committed {
                push_log(
                    logs,
                    tx,
                    &format!("--> Committed {} ({})", wf_path, &commit_sha[..7.min(commit_sha.len())]),
                );
            } else {
                push_log(
                    logs,
                    tx,
                    &format!("--> {} is already up-to-date; dispatching workflow run...", wf_path),
                );
                self.github
                    .dispatch_workflow(&token, owner, repo, wf_path, branch)
                    .await?;
            }
        } else if attach_run_id.is_none() {
            if let Ok(existing_runs) = self
                .github
                .list_workflow_runs(&token, owner, repo, wf_path, branch, 5)
                .await
            {
                if let Some(top) = existing_runs.first() {
                    min_run_id = min_run_id.max(top.id);
                }
            }
            push_log(
                logs,
                tx,
                &format!("==> Dispatching GitHub Actions workflow on {}/{} ({})...", owner, repo, branch),
            );
            self.github
                .dispatch_workflow(&token, owner, repo, wf_path, branch)
                .await?;
        }

        // 4. Locate the active GitHub Actions run
        self.update_stage(deployment_id, "building", tx, None).await;
        let run = if let Some(rid) = attach_run_id {
            self.github.get_workflow_run(&token, owner, repo, rid).await?
        } else {
            push_log(logs, tx, "==> Waiting for GitHub Actions runner to pick up job...");
            let mut found = None;
            for _ in 0..18 {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if let Ok(runs) = self
                    .github
                    .list_workflow_runs(&token, owner, repo, wf_path, branch, 5)
                    .await
                {
                    if let Some(new_run) = runs.into_iter().find(|r| r.id > min_run_id) {
                        found = Some(new_run);
                        break;
                    }
                }
            }
            found.context("Timed out waiting for GitHub Actions workflow run to appear")?
        };

        let commit_sha = run.head_sha.clone();
        let short_sha: String = commit_sha.chars().take(7).collect();
        let commit_msg = run
            .head_commit
            .as_ref()
            .map(|c| c.message.lines().next().unwrap_or("").to_string())
            .unwrap_or_default();
        let commit_author = run
            .head_commit
            .as_ref()
            .and_then(|c| c.author.as_ref())
            .map(|a| a.name.clone())
            .unwrap_or_default();

        let _ = sqlx::query(
            r#"
            UPDATE deployments
            SET github_run_id = ?1, github_run_url = ?2, commit_sha = ?3, commit_message = ?4, commit_author = ?5
            WHERE id = ?6
            "#,
        )
        .bind(run.id)
        .bind(&run.html_url)
        .bind(&commit_sha)
        .bind(&commit_msg)
        .bind(&commit_author)
        .bind(deployment_id)
        .execute(&self.pool)
        .await;

        let _ = sqlx::query("UPDATE projects SET last_workflow_run_id = ?1 WHERE id = ?2")
            .bind(run.id)
            .bind(project.id)
            .execute(&self.pool)
            .await;

        push_log(
            logs,
            tx,
            &format!(
                "==> GitHub Actions Run #{} started ({}) — {}",
                run.id, short_sha, run.html_url
            ),
        );

        // 5. Watch GitHub Actions run + job steps live
        let mut seen_steps: HashSet<String> = HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(20 * 60);
        let final_run = loop {
            let current = self
                .github
                .get_workflow_run(&token, owner, repo, run.id)
                .await?;

            if let Ok(jobs) = self
                .github
                .get_workflow_run_jobs(&token, owner, repo, run.id)
                .await
            {
                let stage_payload = serde_json::json!({
                    "stage": "building",
                    "run_id": current.id,
                    "run_url": current.html_url,
                    "status": current.status,
                    "conclusion": current.conclusion,
                    "jobs": jobs,
                });
                let _ = tx.send(format!("__STAGE__:{}", stage_payload));

                for job in &jobs {
                    for step in &job.steps {
                        let key = format!(
                            "{}:{}:{}:{}",
                            job.id,
                            step.number,
                            step.status,
                            step.conclusion.as_deref().unwrap_or("")
                        );
                        if seen_steps.insert(key) {
                            let symbol = match (step.status.as_str(), step.conclusion.as_deref()) {
                                ("completed", Some("success")) => "✓",
                                ("completed", Some("skipped")) => "−",
                                ("completed", Some(_)) => "✗",
                                ("in_progress", _) => "▸",
                                _ => "·",
                            };
                            push_log(
                                logs,
                                tx,
                                &format!("[BUILD] {} {}", symbol, step.name),
                            );
                        }
                    }
                }
            }

            if current.status == "completed" {
                break current;
            }
            if Instant::now() >= deadline {
                bail!("GitHub Actions build exceeded 20-minute watch timeout");
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
        };

        let conclusion = final_run
            .conclusion
            .as_deref()
            .unwrap_or("failure");
        if conclusion != "success" {
            bail!(
                "GitHub Actions build finished with conclusion '{}'. View logs: {}",
                conclusion,
                final_run.html_url
            );
        }

        push_log(
            logs,
            tx,
            &format!("==> GitHub Actions build succeeded for commit {}", short_sha),
        );

        let image_tag = if short_sha.len() >= 7 {
            format!("sha-{}", short_sha)
        } else {
            "latest".to_string()
        };

        // 6. Pull built image and bring container up
        self.execute_deploy(deployment_id, project, &image_tag, logs, tx)
            .await?;

        Ok(image_tag)
    }

    async fn finalize_deployment(
        &self,
        deployment_id: i64,
        project: &Project,
        tag: &str,
        source_owned: &str,
        result: Result<()>,
        mut logs: String,
        tx: &broadcast::Sender<String>,
    ) {
        let (status, stage, final_logs) = match result {
            Ok(()) => {
                if !project.image_ref.trim().is_empty() {
                    if let Ok(fp) = self.docker.remote_manifest_fingerprint(&project.image_ref).await {
                        let _ = sqlx::query(
                            "UPDATE projects SET last_image_digest = ?1 WHERE id = ?2",
                        )
                        .bind(&fp)
                        .bind(project.id)
                        .execute(&self.pool)
                        .await;
                    }
                }
                self.update_stage(deployment_id, "live", tx, None).await;
                record_activity(
                    &self.pool,
                    &project.slug,
                    "deploy_success",
                    source_owned,
                    &format!("Deployment #{} succeeded (tag: {})", deployment_id, tag),
                    "ok",
                )
                .await;
                ("success", "live", logs)
            }
            Err(err) => {
                let err_str = err.to_string();
                push_log(&mut logs, tx, &format!("[ERROR] {}", err_str));
                if let Some(hint) = translate_deploy_error(&format!("{}\n{}", logs, err_str)) {
                    push_log(&mut logs, tx, &format!("[HINT] {}", hint));
                }
                self.update_stage(deployment_id, "failed", tx, None).await;
                record_activity(
                    &self.pool,
                    &project.slug,
                    "deploy_failed",
                    source_owned,
                    &format!("Deployment #{} failed: {}", deployment_id, err_str),
                    "error",
                )
                .await;
                ("failed", "failed", logs)
            }
        };

        let finished_at = Utc::now().to_rfc3339();
        if let Err(e) = sqlx::query(
            "UPDATE deployments SET status = ?1, stage = ?2, image_tag = ?3, logs = ?4, finished_at = ?5 WHERE id = ?6",
        )
        .bind(status)
        .bind(stage)
        .bind(tag)
        .bind(&final_logs)
        .bind(&finished_at)
        .bind(deployment_id)
        .execute(&self.pool)
        .await
        {
            tracing::error!(error = %e, deployment_id, "Failed to save deployment result");
        }

        let _ = tx.send(format!("__DONE__:{}", status));
        let mut guard = self.streams.lock().expect("deploy streams poisoned");
        guard.remove(&deployment_id);
    }

    async fn update_stage(
        &self,
        deployment_id: i64,
        stage: &str,
        tx: &broadcast::Sender<String>,
        extra: Option<serde_json::Value>,
    ) {
        let _ = sqlx::query("UPDATE deployments SET stage = ?1 WHERE id = ?2")
            .bind(stage)
            .bind(deployment_id)
            .execute(&self.pool)
            .await;

        let mut payload = serde_json::json!({ "stage": stage });
        if let Some(serde_json::Value::Object(map)) = extra {
            if let serde_json::Value::Object(ref mut target) = payload {
                for (k, v) in map {
                    target.insert(k, v);
                }
            }
        }
        let _ = tx.send(format!("__STAGE__:{}", payload));
    }

    async fn execute_deploy(
        &self,
        deployment_id: i64,
        project: &Project,
        image_tag: &str,
        logs: &mut String,
        tx: &broadcast::Sender<String>,
    ) -> Result<()> {
        self.update_stage(deployment_id, "pulling", tx, None).await;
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

        // Prefer saved registry credentials, falling back to connected GitHub account for ghcr.io
        let mut reg_user = self.get_setting("ghcr_username").await?.unwrap_or_default();
        let mut reg_token = self.get_setting("ghcr_token").await?.unwrap_or_default();
        if (reg_user.trim().is_empty() || reg_token.trim().is_empty())
            && project.image_ref.to_ascii_lowercase().starts_with("ghcr.io/")
        {
            if let (Some(gu), Some(gt)) = (
                self.get_setting("github_username").await?,
                self.get_setting("github_token").await?,
            ) {
                reg_user = gu;
                reg_token = gt;
            }
        }

        if !reg_user.trim().is_empty() && !reg_token.trim().is_empty() {
            push_log(logs, tx, &format!("==> Authenticating with {}...", registry_host));
            let login_out = self
                .docker
                .registry_login(&registry_host, reg_user.trim(), reg_token.trim())
                .await?;
            for line in login_out.lines() {
                if !line.trim().is_empty() {
                    push_log(logs, tx, line.trim());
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
        let (pull_ok, _) = self
            .docker
            .run_compose_streaming(&project_dir, &project.slug, &["pull"], |line| {
                push_log(logs, tx, &line);
            })
            .await?;
        if !pull_ok {
            anyhow::bail!("docker compose pull exited with non-zero status");
        }

        self.update_stage(deployment_id, "starting", tx, None).await;
        push_log(logs, tx, "==> Running: docker compose up -d --remove-orphans");
        let (up_ok, _) = self
            .docker
            .run_compose_streaming(
                &project_dir,
                &project.slug,
                &["up", "-d", "--remove-orphans"],
                |line| {
                    push_log(logs, tx, &line);
                },
            )
            .await?;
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
