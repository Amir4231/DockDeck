use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use futures_util::future::try_join_all;
use sqlx::SqlitePool;
use tokio::fs;
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;

use crate::error::AppResult;
use crate::models::{EnvVarRow, Project, ProjectRoute};
use crate::services::activity::record_activity;
use crate::services::archive::{extract_archive_bytes, inspect_local_dir};
use crate::services::compose_gen::{
    RateLimitOptions, ResourceLimits, extract_required_compose_env_vars, find_compose_file,
    generate_compose_override, generate_ratelimit_override_yaml, generate_simple_compose,
    parse_compose_services, pick_routed_service,
};
use crate::services::crypto::CryptoService;
use crate::services::docker::DockerService;
use crate::services::error_translator::translate_deploy_error;
use crate::services::framework_detect::{
    DetectedFramework, default_dockerignore_for, generate_dockdeck_workflow,
    generate_dockerfile_for_pm,
};
use crate::services::github::{GitHubClient, load_github_token};
use crate::services::validation::validate_slug;

const MAX_BUFFERED_LOG_LINES: usize = 4000;

pub struct DeployStreamBuffer {
    tx: broadcast::Sender<String>,
    history: StdMutex<Vec<String>>,
    current_stage: StdMutex<String>,
}

impl DeployStreamBuffer {
    fn new(initial_stage: &str) -> Arc<Self> {
        let (tx, _) = broadcast::channel::<String>(1024);
        Arc::new(Self {
            tx,
            history: StdMutex::new(Vec::new()),
            current_stage: StdMutex::new(initial_stage.to_string()),
        })
    }

    fn push_line(&self, line: &str) {
        {
            let mut h = self.history.lock().expect("stream history poisoned");
            if h.len() >= MAX_BUFFERED_LOG_LINES {
                let overflow = h.len() - MAX_BUFFERED_LOG_LINES + 1;
                h.drain(0..overflow);
            }
            h.push(line.to_string());
        }
        let _ = self.tx.send(line.to_string());
    }

    fn set_stage(&self, stage: &str, payload_json: &str) {
        {
            let mut st = self.current_stage.lock().expect("stream stage poisoned");
            *st = stage.to_string();
        }
        let _ = self.tx.send(format!("__STAGE__:{}", payload_json));
    }

    fn finish(&self, status: &str) {
        let _ = self.tx.send(format!("__DONE__:{}", status));
    }
}

#[derive(Clone)]
pub struct DeployEngine {
    pool: SqlitePool,
    crypto: CryptoService,
    docker: DockerService,
    github: GitHubClient,
    apps_dir: PathBuf,
    default_base_domain: String,
    locks: Arc<StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    active_cancels: Arc<StdMutex<HashMap<String, (i64, CancellationToken)>>>,
    streams: Arc<StdMutex<HashMap<i64, Arc<DeployStreamBuffer>>>>,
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
            active_cancels: Arc::new(StdMutex::new(HashMap::new())),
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

    /// Registers a new deployment slot for `slug`, cancelling any superseded in-flight deployment
    /// so the latest push/click wins (Vercel/Railway behavior, never returning 409 Conflict).
    fn register_deploy_slot(
        &self,
        slug: &str,
        deployment_id: i64,
        initial_stage: &str,
    ) -> (Arc<AsyncMutex<()>>, CancellationToken, Arc<DeployStreamBuffer>) {
        let token = CancellationToken::new();
        {
            let mut cancels = self.active_cancels.lock().expect("active cancels poisoned");
            if let Some((prev_id, prev_tok)) = cancels.insert(slug.to_string(), (deployment_id, token.clone())) {
                if !prev_tok.is_cancelled() {
                    prev_tok.cancel();
                    if let Some(prev_buf) = self
                        .streams
                        .lock()
                        .expect("deploy streams poisoned")
                        .get(&prev_id)
                        .cloned()
                    {
                        prev_buf.push_line(&format!(
                            "==> Superseded by newer deployment #{}; cancelling this run...",
                            deployment_id
                        ));
                    }
                }
            }
        }

        let buf = DeployStreamBuffer::new(initial_stage);
        {
            let mut guard = self.streams.lock().expect("deploy streams poisoned");
            guard.insert(deployment_id, buf.clone());
        }

        (self.project_lock(slug), token, buf)
    }

    fn clear_deploy_slot(&self, slug: &str, deployment_id: i64) {
        {
            let mut cancels = self.active_cancels.lock().expect("active cancels poisoned");
            if let Some((active_id, _)) = cancels.get(slug) {
                if *active_id == deployment_id {
                    cancels.remove(slug);
                }
            }
        }
        let mut guard = self.streams.lock().expect("deploy streams poisoned");
        guard.remove(&deployment_id);
    }

    /// Cancels the currently active deployment for `slug`, if one is running or queued.
    pub fn cancel_active_deploy(&self, slug: &str) -> bool {
        let guard = self.active_cancels.lock().expect("active cancels poisoned");
        if let Some((dep_id, token)) = guard.get(slug) {
            if !token.is_cancelled() {
                token.cancel();
                if let Some(buf) = self
                    .streams
                    .lock()
                    .expect("deploy streams poisoned")
                    .get(dep_id)
                    .cloned()
                {
                    buf.push_line("==> Cancellation requested by operator...");
                }
                return true;
            }
        }
        false
    }

    pub fn is_deploying(&self, slug: &str) -> bool {
        let lock = self.project_lock(slug);
        lock.try_lock().is_err()
    }

    /// Returns `(current_stage, buffered_lines, live_rx)` for zero-loss SSE subscription.
    pub fn subscribe_stream(
        &self,
        deployment_id: i64,
    ) -> Option<(String, Vec<String>, broadcast::Receiver<String>)> {
        let guard = self.streams.lock().expect("deploy streams poisoned");
        let buf = guard.get(&deployment_id)?;
        let stage = buf.current_stage.lock().expect("stage poisoned").clone();
        let history = buf.history.lock().expect("history poisoned").clone();
        let rx = buf.tx.subscribe();
        Some((stage, history, rx))
    }

    pub fn project_dir(&self, slug: &str) -> AppResult<PathBuf> {
        validate_slug(slug)?;
        Ok(self.apps_dir.join(slug))
    }

    /// Triggers a direct image pull + zero-downtime cutover (used for presets, rollbacks,
    /// custom Docker images, or registry webhooks). Skips pull automatically if the exact
    /// image tag is already cached locally on the Docker daemon.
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
            crate::services::validation::validate_image_tag(&t)?;
            t
        };

        let started_at = Utc::now().to_rfc3339();
        let build_mode = if project.image_ref.starts_with("dockdeck/") {
            "local_buildkit"
        } else {
            "prebuilt_image"
        };

        let deployment_id = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO deployments (project_id, image_tag, trigger_source, status, logs, started_at, stage, build_mode)
            VALUES (?1, ?2, ?3, 'running', '', ?4, 'pulling', ?5)
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(&tag)
        .bind(trigger_source)
        .bind(&started_at)
        .bind(build_mode)
        .fetch_one(&self.pool)
        .await?;

        let (lock, cancel, buf) = self.register_deploy_slot(&project.slug, deployment_id, "pulling");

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
            let started_instant = Instant::now();
            let _permit = lock.lock_owned().await;
            let mut logs = String::new();
            let result = if cancel.is_cancelled() {
                Err(anyhow::anyhow!("Deployment cancelled"))
            } else {
                engine
                    .execute_cutover(
                        deployment_id,
                        &project,
                        &tag,
                        None,
                        false,
                        &mut logs,
                        &buf,
                        &cancel,
                    )
                    .await
            };

            engine
                .finalize_deployment(
                    deployment_id,
                    &project,
                    &tag,
                    &source_owned,
                    started_instant,
                    &cancel,
                    result,
                    logs,
                    &buf,
                )
                .await;
        });

        Ok(deployment_id)
    }

    /// Triggers a Vercel/Railway-speed on-host BuildKit deployment from GitHub tarball +
    /// zero-downtime blue/green container swap (zero repo commits, ~5-25s cached builds).
    pub async fn trigger_local_github_deploy(
        &self,
        project: Project,
        trigger_source: &str,
        commit_override: Option<(String, String, String)>,
    ) -> AppResult<i64> {
        validate_slug(&project.slug)?;
        if project.github_owner.trim().is_empty() || project.github_repo.trim().is_empty() {
            return Err(crate::error::AppError::Validation(
                "Project is not linked to a GitHub repository".into(),
            ));
        }

        let started_at = Utc::now().to_rfc3339();
        let (init_sha, init_msg, init_author) = commit_override.clone().unwrap_or_default();
        let deployment_id = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO deployments (
                project_id, image_tag, trigger_source, status, logs, started_at, stage,
                build_mode, commit_sha, commit_message, commit_author
            )
            VALUES (?1, 'latest', ?2, 'running', '', ?3, 'cloning', 'local_buildkit', ?4, ?5, ?6)
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(trigger_source)
        .bind(&started_at)
        .bind(&init_sha)
        .bind(&init_msg)
        .bind(&init_author)
        .fetch_one(&self.pool)
        .await?;

        let (lock, cancel, buf) = self.register_deploy_slot(&project.slug, deployment_id, "cloning");

        record_activity(
            &self.pool,
            &project.slug,
            "deploy_start",
            trigger_source,
            &format!(
                "Started fast BuildKit deploy #{} ({}/{})",
                deployment_id, project.github_owner, project.github_repo
            ),
            "ok",
        )
        .await;

        let engine = self.clone();
        let source_owned = trigger_source.to_string();
        tokio::spawn(async move {
            let started_instant = Instant::now();
            let _permit = lock.lock_owned().await;
            let mut logs = String::new();

            let res = if cancel.is_cancelled() {
                Err(anyhow::anyhow!("Deployment cancelled"))
            } else {
                engine
                    .execute_local_github_pipeline(
                        deployment_id,
                        &project,
                        commit_override,
                        &mut logs,
                        &buf,
                        &cancel,
                    )
                    .await
            };

            match res {
                Ok(tag) => {
                    engine
                        .finalize_deployment(
                            deployment_id,
                            &project,
                            &tag,
                            &source_owned,
                            started_instant,
                            &cancel,
                            Ok(()),
                            logs,
                            &buf,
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
                            started_instant,
                            &cancel,
                            Err(e),
                            logs,
                            &buf,
                        )
                        .await;
                }
            }
        });

        Ok(deployment_id)
    }

    /// Triggers an instant Drag & Drop deployment from an uploaded folder `.tar.gz`/`.zip` archive.
    pub async fn trigger_upload_deploy(
        &self,
        project: Project,
        archive_bytes: Vec<u8>,
        label: String,
        trigger_source: &str,
    ) -> AppResult<i64> {
        validate_slug(&project.slug)?;

        let started_at = Utc::now().to_rfc3339();
        let drop_tag = format!("drop-{}", Utc::now().timestamp());
        let deployment_id = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO deployments (
                project_id, image_tag, trigger_source, status, logs, started_at, stage,
                build_mode, commit_message
            )
            VALUES (?1, ?2, ?3, 'running', '', ?4, 'cloning', 'upload', ?5)
            RETURNING id
            "#,
        )
        .bind(project.id)
        .bind(&drop_tag)
        .bind(trigger_source)
        .bind(&started_at)
        .bind(&label)
        .fetch_one(&self.pool)
        .await?;

        let (lock, cancel, buf) = self.register_deploy_slot(&project.slug, deployment_id, "cloning");

        record_activity(
            &self.pool,
            &project.slug,
            "deploy_start",
            trigger_source,
            &format!("Started Drag & Drop deploy #{} ({})", deployment_id, label),
            "ok",
        )
        .await;

        let engine = self.clone();
        let source_owned = trigger_source.to_string();
        tokio::spawn(async move {
            let started_instant = Instant::now();
            let _permit = lock.lock_owned().await;
            let mut logs = String::new();

            let res = if cancel.is_cancelled() {
                Err(anyhow::anyhow!("Deployment cancelled"))
            } else {
                engine
                    .execute_upload_pipeline(
                        deployment_id,
                        &project,
                        archive_bytes,
                        &drop_tag,
                        &mut logs,
                        &buf,
                        &cancel,
                    )
                    .await
            };

            match res {
                Ok(tag) => {
                    engine
                        .finalize_deployment(
                            deployment_id,
                            &project,
                            &tag,
                            &source_owned,
                            started_instant,
                            &cancel,
                            Ok(()),
                            logs,
                            &buf,
                        )
                        .await;
                }
                Err(e) => {
                    engine
                        .finalize_deployment(
                            deployment_id,
                            &project,
                            &drop_tag,
                            &source_owned,
                            started_instant,
                            &cancel,
                            Err(e),
                            logs,
                            &buf,
                        )
                        .await;
                }
            }
        });

        Ok(deployment_id)
    }

    /// Triggers the GitHub Actions remote build + GHCR pull + zero-downtime deploy pipeline
    /// (retained as a first-class option for low-RAM VPS hosts).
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
            return Err(crate::error::AppError::Validation(
                "Project is not linked to a GitHub repository".into(),
            ));
        }

        let initial_stage = if wire_files { "wiring" } else { "building" };
        let started_at = Utc::now().to_rfc3339();
        let deployment_id = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO deployments (
                project_id, image_tag, trigger_source, status, logs, started_at, stage,
                github_run_id, build_mode
            )
            VALUES (?1, 'latest', ?2, 'running', '', ?3, ?4, ?5, 'github_actions')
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

        let (lock, cancel, buf) =
            self.register_deploy_slot(&project.slug, deployment_id, initial_stage);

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
            let started_instant = Instant::now();
            let _permit = lock.lock_owned().await;
            let mut logs = String::new();
            let res = if cancel.is_cancelled() {
                Err(anyhow::anyhow!("Deployment cancelled"))
            } else {
                engine
                    .execute_github_pipeline(
                        deployment_id,
                        &project,
                        wire_files,
                        auto_dockerfile,
                        attach_run_id,
                        &mut logs,
                        &buf,
                        &cancel,
                    )
                    .await
            };

            match res {
                Ok(tag) => {
                    engine
                        .finalize_deployment(
                            deployment_id,
                            &project,
                            &tag,
                            &source_owned,
                            started_instant,
                            &cancel,
                            Ok(()),
                            logs,
                            &buf,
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
                            started_instant,
                            &cancel,
                            Err(e),
                            logs,
                            &buf,
                        )
                        .await;
                }
            }
        });

        Ok(deployment_id)
    }

    async fn execute_local_github_pipeline(
        &self,
        deployment_id: i64,
        project: &Project,
        commit_override: Option<(String, String, String)>,
        logs: &mut String,
        buf: &Arc<DeployStreamBuffer>,
        cancel: &CancellationToken,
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

        self.update_stage(deployment_id, "cloning", buf, None).await;
        push_log(
            logs,
            buf,
            &format!("==> Fetching source archive for {}/{} ({})...", owner, repo, branch),
        );

        let (sha, message, author) = if let Some((s, m, a)) = commit_override {
            (s, m, a)
        } else {
            let head = self
                .github
                .get_branch_head_commit(&token, owner, repo, branch, None)
                .await?
                .context("GitHub did not return branch commit metadata")?;
            (head.sha, head.message, head.author)
        };

        if cancel.is_cancelled() {
            bail!("Deployment cancelled");
        }

        let short_sha: String = sha.chars().take(7).collect();
        let _ = sqlx::query(
            "UPDATE deployments SET commit_sha = ?1, commit_message = ?2, commit_author = ?3 WHERE id = ?4",
        )
        .bind(&sha)
        .bind(&message)
        .bind(&author)
        .bind(deployment_id)
        .execute(&self.pool)
        .await;

        let _ = sqlx::query("UPDATE projects SET last_image_digest = ?1 WHERE id = ?2")
            .bind(&sha)
            .bind(project.id)
            .execute(&self.pool)
            .await;

        push_log(
            logs,
            buf,
            &format!("--> Commit {} — {}", short_sha, if message.is_empty() { "HEAD" } else { &message }),
        );

        let t_dl = Instant::now();
        let tarball = self.github.download_tarball(&token, owner, repo, &sha).await?;
        push_log(
            logs,
            buf,
            &format!(
                "--> Downloaded source archive ({:.1} KB) in {:.2}s",
                tarball.len() as f64 / 1024.0,
                t_dl.elapsed().as_secs_f64()
            ),
        );

        if cancel.is_cancelled() {
            bail!("Deployment cancelled");
        }

        let src_dir = self.apps_dir.join(&project.slug).join(".src");
        let src_dir_clone = src_dir.clone();
        let info = tokio::task::spawn_blocking(move || extract_archive_bytes(&tarball, &src_dir_clone))
            .await
            .context("Archive extraction task panicked")??;
        push_log(
            logs,
            buf,
            &format!(
                "--> Extracted {} files ({:.1} KB)",
                info.file_count,
                info.total_bytes as f64 / 1024.0
            ),
        );

        let clean_root = project.root_dir.trim().trim_matches('/');
        let context_dir = if clean_root.is_empty() {
            src_dir
        } else {
            src_dir.join(clean_root)
        };
        if !context_dir.exists() {
            bail!(
                "Configured root directory '{}' was not found inside repository",
                clean_root
            );
        }

        let image_tag = if short_sha.len() >= 7 {
            format!("sha-{}", short_sha)
        } else {
            format!("build-{}", Utc::now().timestamp())
        };

        self.run_local_buildkit_and_cutover(
            deployment_id,
            project,
            &context_dir,
            &image_tag,
            logs,
            buf,
            cancel,
        )
        .await?;

        Ok(image_tag)
    }

    async fn execute_upload_pipeline(
        &self,
        deployment_id: i64,
        project: &Project,
        archive_bytes: Vec<u8>,
        image_tag: &str,
        logs: &mut String,
        buf: &Arc<DeployStreamBuffer>,
        cancel: &CancellationToken,
    ) -> Result<String> {
        self.update_stage(deployment_id, "cloning", buf, None).await;
        push_log(
            logs,
            buf,
            &format!(
                "==> Extracting Drag & Drop bundle ({:.1} KB)...",
                archive_bytes.len() as f64 / 1024.0
            ),
        );

        let src_dir = self.apps_dir.join(&project.slug).join(".src");
        let src_dir_clone = src_dir.clone();
        let info =
            tokio::task::spawn_blocking(move || extract_archive_bytes(&archive_bytes, &src_dir_clone))
                .await
                .context("Archive extraction task panicked")??;
        push_log(
            logs,
            buf,
            &format!(
                "--> Unpacked {} files ({:.1} KB)",
                info.file_count,
                info.total_bytes as f64 / 1024.0
            ),
        );

        if cancel.is_cancelled() {
            bail!("Deployment cancelled");
        }

        let clean_root = project.root_dir.trim().trim_matches('/');
        let context_dir = if clean_root.is_empty() {
            src_dir
        } else {
            src_dir.join(clean_root)
        };

        self.run_local_buildkit_and_cutover(
            deployment_id,
            project,
            &context_dir,
            image_tag,
            logs,
            buf,
            cancel,
        )
        .await?;

        Ok(image_tag.to_string())
    }

    async fn run_local_buildkit_and_cutover(
        &self,
        deployment_id: i64,
        project: &Project,
        context_dir: &Path,
        image_tag: &str,
        logs: &mut String,
        buf: &Arc<DeployStreamBuffer>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        self.update_stage(deployment_id, "building", buf, None).await;

        if !context_dir.exists() {
            bail!(
                "Root directory '{}' does not exist in extracted bundle",
                project.root_dir
            );
        }

        let mut effective_context_dir = context_dir.to_path_buf();
        let ctx_for_inspect = effective_context_dir.clone();
        let mut inspection = tokio::task::spawn_blocking(move || inspect_local_dir(&ctx_for_inspect))
            .await
            .context("Directory inspection task panicked")??;

        if project.root_dir.trim().is_empty()
            && !inspection.has_dockerfile
            && inspection.framework == DetectedFramework::Docker
        {
            if inspection.has_compose_yml {
                if let Some(compose_file) = find_compose_file(&effective_context_dir) {
                    return self
                        .run_compose_stack_deploy(
                            deployment_id,
                            project,
                            &effective_context_dir,
                            &compose_file,
                            image_tag,
                            logs,
                            buf,
                            cancel,
                        )
                        .await;
                }
                bail!(
                    "Docker Compose file detected but could not be read from '{}'",
                    effective_context_dir.display()
                );
            } else if inspection.sub_apps.len() == 1 {
                let sub = &inspection.sub_apps[0];
                push_log(
                    logs,
                    buf,
                    &format!(
                        "--> Auto-selected single deployable subdirectory '{}' ({})",
                        sub.path, sub.framework_label
                    ),
                );
                effective_context_dir = effective_context_dir.join(&sub.path);
                let sub_ctx = effective_context_dir.clone();
                inspection = tokio::task::spawn_blocking(move || inspect_local_dir(&sub_ctx))
                    .await
                    .context("Subdirectory inspection task panicked")??;
            } else if inspection.sub_apps.len() > 1 {
                let summary = inspection
                    .sub_apps
                    .iter()
                    .map(|s| format!("{} ({})", s.path, s.framework_label))
                    .collect::<Vec<_>>()
                    .join(", ");
                push_log(
                    logs,
                    buf,
                    &format!("[HINT] Monorepo detected with sub-apps: {}", summary),
                );
                bail!(
                    "No root Dockerfile found. Detected sub-apps: {}. Set Root Directory in project settings or add a root Dockerfile.",
                    summary
                );
            }
        }

        let fw = if project.framework.trim().is_empty() || project.framework == "docker" {
            inspection.framework
        } else {
            DetectedFramework::from_key(&project.framework)
        };

        let existing_dockerfile = inspection
            .dockerfile_name
            .as_ref()
            .map(|name| effective_context_dir.join(name))
            .filter(|p| p.exists());

        let dockerfile_path = if let Some(existing) = existing_dockerfile {
            push_log(logs, buf, "--> Using repository Dockerfile");
            existing
        } else {
            let route_port = sqlx::query_scalar::<_, i64>(
                "SELECT internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC LIMIT 1",
            )
            .bind(project.id)
            .fetch_optional(&self.pool)
            .await?
            .unwrap_or_else(|| inspection.detected_port as i64)
            .clamp(1, 65535) as u16;

            let Some(df_content) =
                generate_dockerfile_for_pm(fw, route_port, &inspection.package_manager)
            else {
                let entries = if inspection.top_level_entries.is_empty() {
                    "(empty directory)".to_string()
                } else {
                    inspection.top_level_entries.join(", ")
                };
                push_log(
                    logs,
                    buf,
                    &format!("[HINT] Top-level entries found: {}", entries),
                );
                bail!("No Dockerfile found and framework could not be auto-detected");
            };

            let ephemeral_df = effective_context_dir.join(".dockdeck.Dockerfile");
            atomic_write_file(&ephemeral_df, df_content.as_bytes(), false).await?;
            push_log(
                logs,
                buf,
                &format!(
                    "--> Zero-config {} ({}) BuildKit recipe ready (port {})",
                    fw.label(),
                    inspection.package_manager,
                    route_port
                ),
            );
            ephemeral_df
        };

        let dockerignore_path = effective_context_dir.join(".dockerignore");
        if !dockerignore_path.exists() {
            let ignore_content = default_dockerignore_for(fw);
            let _ = atomic_write_file(&dockerignore_path, ignore_content.as_bytes(), false).await;
        }

        let env_rows = sqlx::query_as::<_, EnvVarRow>(
            "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;

        let mut build_args = Vec::new();
        for row in &env_rows {
            if row.is_build_arg == 1 {
                let val = self.crypto.decrypt(&row.value_encrypted)?;
                build_args.push((row.key.clone(), val));
            }
        }

        let local_image_name = format!("dockdeck/{}", project.slug);
        let tagged_sha = format!("{}:{}", local_image_name, image_tag);
        let tagged_latest = format!("{}:latest", local_image_name);

        push_log(
            logs,
            buf,
            &format!("==> Building {} with local BuildKit cache...", tagged_sha),
        );
        let t_build = Instant::now();
        let (build_ok, _) = self
            .docker
            .run_docker_build_streaming(
                &effective_context_dir,
                &dockerfile_path,
                &[tagged_sha.clone(), tagged_latest],
                &build_args,
                cancel,
                |line| {
                    push_log(logs, buf, &line);
                },
            )
            .await?;

        if !build_ok {
            bail!("Local BuildKit build exited with non-zero status");
        }

        push_log(
            logs,
            buf,
            &format!(
                "==> Image built in {:.2}s (zero registry push/pull round-trip)",
                t_build.elapsed().as_secs_f64()
            ),
        );

        self.execute_cutover(
            deployment_id,
            project,
            image_tag,
            Some(&local_image_name),
            true,
            logs,
            buf,
            cancel,
        )
        .await
    }

    async fn run_compose_stack_deploy(
        &self,
        deployment_id: i64,
        project: &Project,
        context_dir: &Path,
        compose_file: &str,
        image_tag: &str,
        logs: &mut String,
        buf: &Arc<DeployStreamBuffer>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let compose_path = context_dir.join(compose_file);
        let compose_yaml = fs::read_to_string(&compose_path)
            .await
            .with_context(|| format!("Failed to read {}", compose_path.display()))?;

        let services = parse_compose_services(&compose_yaml);
        if services.is_empty() {
            bail!(
                "No services found under `services:` in '{}'",
                compose_file
            );
        }

        let service_list = services
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        push_log(
            logs,
            buf,
            &format!(
                "--> Multi-service Docker Compose stack detected ({}): {}",
                compose_file, service_list
            ),
        );

        let project_dir = self.apps_dir.join(&project.slug);
        fs::create_dir_all(&project_dir)
            .await
            .with_context(|| format!("Failed to create app directory {}", project_dir.display()))?;

        let base_domain = self
            .get_setting("base_domain")
            .await?
            .unwrap_or_else(|| self.default_base_domain.clone());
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

        let routes = sqlx::query_as::<_, ProjectRoute>(
            "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;

        let preferred: Vec<&str> = routes
            .iter()
            .map(|r| r.container_service.as_str())
            .collect();
        let routed_service = pick_routed_service(&services, &preferred);
        if let Some(ref svc) = routed_service {
            if !routes.is_empty() {
                push_log(
                    logs,
                    buf,
                    &format!(
                        "--> Routing public traffic to Compose service '{}' via Traefik ({})",
                        svc, proxy_network
                    ),
                );
            }
        }

        if !routes.is_empty() && !self.docker.network_exists(&proxy_network).await {
            push_log(
                logs,
                buf,
                &format!("--> Creating external Docker network '{}'...", proxy_network),
            );
            if let Err(err) = self.docker.create_network(&proxy_network).await {
                push_log(
                    logs,
                    buf,
                    &format!(
                        "[WARN] Could not create network '{}': {}",
                        proxy_network, err
                    ),
                );
            }
        }

        // Preserve any previously persisted `.env` keys (outside `.src` so re-deploys keep them).
        let persisted_env_path = project_dir.join(".env");
        let mut merged_env: BTreeMap<String, String> = BTreeMap::new();
        if let Ok(existing) = fs::read_to_string(&persisted_env_path).await {
            for line in existing.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=') {
                    let key = k.trim();
                    if !key.is_empty() {
                        merged_env.insert(key.to_string(), v.to_string());
                    }
                }
            }
        }

        // Overlay DockDeck encrypted env vars on top.
        let env_rows = sqlx::query_as::<_, EnvVarRow>(
            "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;
        for row in &env_rows {
            let val = self.crypto.decrypt(&row.value_encrypted)?;
            merged_env.insert(row.key.clone(), format_env_value(&val));
        }

        merged_env
            .entry("IMAGE_TAG".to_string())
            .or_insert_with(|| format_env_value(image_tag));

        // Auto-generate strong random hex values for missing required `${VAR:?...}` secrets so
        // 1-click deploys (e.g. ClipForge's INTERNAL_API_SECRET) work immediately.
        let required_vars = extract_required_compose_env_vars(&compose_yaml);
        for var in required_vars {
            let already_set = merged_env
                .get(&var)
                .is_some_and(|v| !v.trim().trim_matches('"').is_empty());
            if already_set {
                continue;
            }
            let upper = var.to_ascii_uppercase();
            if upper.contains("SECRET")
                || upper.contains("TOKEN")
                || upper.contains("PASSWORD")
                || upper.ends_with("_KEY")
            {
                let mut bytes = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::rng(), &mut bytes);
                let generated = hex::encode(bytes);
                merged_env.insert(var.clone(), generated);
                push_log(
                    logs,
                    buf,
                    &format!(
                        "[AUTO] Generated persistent random secret for required variable '{}'",
                        var
                    ),
                );
            } else {
                push_log(
                    logs,
                    buf,
                    &format!(
                        "[HINT] Required Compose variable '{}' is not set — add it in project Env Vars if deploy fails.",
                        var
                    ),
                );
            }
        }

        let mut env_content = String::from("# Managed by DockDeck — Compose stack environment\n");
        for (k, v) in &merged_env {
            env_content.push_str(&format!("{}={}\n", k, v));
        }
        atomic_write_file(&persisted_env_path, env_content.as_bytes(), true).await?;
        let context_env_path = context_dir.join(".env");
        atomic_write_file(&context_env_path, env_content.as_bytes(), true).await?;

        let rl_opts = load_project_rate_limit(&self.pool, &project.slug).await;
        let limits = ResourceLimits {
            memory_limit_mb: project.memory_limit_mb,
            cpu_limit: project.cpu_limit.clone(),
            proxy_network,
            traefik_entrypoint,
            rate_limit: Some(rl_opts),
        };
        let override_yaml = generate_compose_override(
            &project.slug,
            &base_domain,
            &services,
            routed_service.as_deref(),
            &routes,
            &limits,
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;

        let override_name = "compose.dockdeck.override.yml";
        let override_path = context_dir.join(override_name);
        atomic_write_file(&override_path, override_yaml.as_bytes(), false).await?;

        self.update_stage(deployment_id, "starting", buf, None).await;
        push_log(
            logs,
            buf,
            &format!(
                "==> Starting Compose stack ({} + {}) with `docker compose up -d --build --remove-orphans`...",
                compose_file, override_name
            ),
        );
        let t_start = Instant::now();
        let (ok, _) = self
            .docker
            .run_compose_files_streaming_cancellable(
                context_dir,
                &project.slug,
                &[compose_file, override_name],
                &["up", "-d", "--build", "--remove-orphans"],
                Some(cancel),
                |line| {
                    push_log(logs, buf, &line);
                },
            )
            .await?;

        if !ok {
            bail!("Docker Compose stack deploy exited with non-zero status");
        }

        push_log(
            logs,
            buf,
            &format!(
                "==> Compose stack '{}' deployed in {:.2}s ({} services)",
                project.slug,
                t_start.elapsed().as_secs_f64(),
                services.len()
            ),
        );

        Ok(())
    }

    async fn execute_github_pipeline(
        &self,
        deployment_id: i64,
        project: &Project,
        wire_files: bool,
        auto_dockerfile: bool,
        attach_run_id: Option<i64>,
        logs: &mut String,
        buf: &Arc<DeployStreamBuffer>,
        cancel: &CancellationToken,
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
            self.update_stage(deployment_id, "wiring", buf, None).await;
            push_log(
                logs,
                buf,
                &format!("==> Wiring repository {}/{} (branch: {})...", owner, repo, branch),
            );

            // 1. Sync build_arg env vars in parallel to GitHub Actions Variables
            let env_rows = sqlx::query_as::<_, EnvVarRow>(
                "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
            )
            .bind(project.id)
            .fetch_all(&self.pool)
            .await?;

            let mut build_arg_pairs = Vec::new();
            let mut build_arg_keys = Vec::new();
            for row in &env_rows {
                if row.is_build_arg == 1 {
                    let val = self.crypto.decrypt(&row.value_encrypted)?;
                    push_log(
                        logs,
                        buf,
                        &format!("--> Syncing GitHub Actions variable: {}", row.key),
                    );
                    build_arg_keys.push(row.key.clone());
                    build_arg_pairs.push((row.key.clone(), val));
                }
            }
            if !build_arg_pairs.is_empty() {
                let futs = build_arg_pairs.iter().map(|(k, v)| {
                    self.github
                        .upsert_actions_variable(&token, owner, repo, k, v)
                });
                try_join_all(futs).await?;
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

                    if let Some(df_content) = generate_dockerfile_for_pm(fw, route_port, "npm") {
                        push_log(
                            logs,
                            buf,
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

            if let Ok(existing_runs) = self
                .github
                .list_workflow_runs(&token, owner, repo, wf_path, branch, 5)
                .await
            {
                if let Some(top) = existing_runs.first() {
                    min_run_id = min_run_id.max(top.id);
                }
            }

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
                    buf,
                    &format!("--> Committed {} ({})", wf_path, &commit_sha[..7.min(commit_sha.len())]),
                );
            } else {
                push_log(
                    logs,
                    buf,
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
                buf,
                &format!("==> Dispatching GitHub Actions workflow on {}/{} ({})...", owner, repo, branch),
            );
            self.github
                .dispatch_workflow(&token, owner, repo, wf_path, branch)
                .await?;
        }

        if cancel.is_cancelled() {
            bail!("Deployment cancelled");
        }

        // 4. Locate the active GitHub Actions run
        self.update_stage(deployment_id, "building", buf, None).await;
        let run = if let Some(rid) = attach_run_id {
            self.github.get_workflow_run(&token, owner, repo, rid).await?
        } else {
            push_log(logs, buf, "==> Waiting for GitHub Actions runner to pick up job...");
            let mut found = None;
            for _ in 0..24 {
                tokio::select! {
                    _ = cancel.cancelled() => bail!("Deployment cancelled"),
                    _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                }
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
            buf,
            &format!(
                "==> GitHub Actions Run #{} started ({}) — {}",
                run.id, short_sha, run.html_url
            ),
        );

        // 5. Watch GitHub Actions run + job steps live
        let mut seen_steps: HashSet<String> = HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(20 * 60);
        let final_run = loop {
            if cancel.is_cancelled() {
                bail!("Deployment cancelled");
            }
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
                buf.set_stage("building", &stage_payload.to_string());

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
                                buf,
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
            tokio::select! {
                _ = cancel.cancelled() => bail!("Deployment cancelled"),
                _ = tokio::time::sleep(Duration::from_millis(2500)) => {}
            }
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
            buf,
            &format!("==> GitHub Actions build succeeded for commit {}", short_sha),
        );

        let image_tag = if short_sha.len() >= 7 {
            format!("sha-{}", short_sha)
        } else {
            "latest".to_string()
        };

        // 6. Pull built image and perform zero-downtime swap
        self.execute_cutover(
            deployment_id,
            project,
            &image_tag,
            None,
            false,
            logs,
            buf,
            cancel,
        )
        .await?;

        Ok(image_tag)
    }

    async fn execute_cutover(
        &self,
        deployment_id: i64,
        project: &Project,
        image_tag: &str,
        image_name_override: Option<&str>,
        force_skip_pull: bool,
        logs: &mut String,
        buf: &Arc<DeployStreamBuffer>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if cancel.is_cancelled() {
            bail!("Deployment cancelled");
        }

        let project_dir = self.apps_dir.join(&project.slug);
        fs::create_dir_all(&project_dir)
            .await
            .with_context(|| format!("Failed to create app directory {}", project_dir.display()))?;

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

        let effective_image = image_name_override
            .map(str::to_string)
            .unwrap_or_else(|| project.image_ref.trim().to_string());

        let full_image_ref = if effective_image.is_empty() {
            String::new()
        } else {
            format!("{}:{}", effective_image, image_tag)
        };

        let skip_pull = force_skip_pull
            || effective_image.starts_with("dockdeck/")
            || (!full_image_ref.is_empty() && self.docker.has_local_image(&full_image_ref).await);

        let routes = sqlx::query_as::<_, ProjectRoute>(
            "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;

        let rl_opts = load_project_rate_limit(&self.pool, &project.slug).await;
        let mut custom_rl_override: Option<String> = None;
        let compose_yaml = if project.compose_mode == "custom_compose" {
            if project.custom_compose_yaml.trim().is_empty() {
                anyhow::bail!("Custom Compose YAML is empty");
            }
            custom_rl_override = generate_ratelimit_override_yaml(&project.custom_compose_yaml, &rl_opts);
            project.custom_compose_yaml.clone()
        } else {
            let limits = ResourceLimits {
                memory_limit_mb: project.memory_limit_mb,
                cpu_limit: project.cpu_limit.clone(),
                proxy_network,
                traefik_entrypoint,
                rate_limit: Some(rl_opts),
            };
            generate_simple_compose(&project.slug, &base_domain, &routes, &limits)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?
        };

        let compose_path = project_dir.join("compose.yml");
        atomic_write_file(&compose_path, compose_yaml.as_bytes(), false).await?;
        let rl_override_name = "dockdeck.ratelimit.override.yml";
        let rl_override_path = project_dir.join(rl_override_name);
        if let Some(ref ov_yml) = custom_rl_override {
            atomic_write_file(&rl_override_path, ov_yml.as_bytes(), false).await?;
        } else if rl_override_path.exists() {
            let _ = tokio::fs::remove_file(&rl_override_path).await;
        }

        let env_rows = sqlx::query_as::<_, EnvVarRow>(
            "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
        )
        .bind(project.id)
        .fetch_all(&self.pool)
        .await?;

        let mut env_content = String::new();
        env_content.push_str("# Managed by DockDeck — secrets decrypted at deploy time\n");
        if !effective_image.is_empty() {
            env_content.push_str(&format!(
                "IMAGE_NAME={}\n",
                format_env_value(&effective_image)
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
            buf,
            &format!(
                "==> Synced compose.yml & .env ({} variables)",
                env_rows.len()
            ),
        );

        if !skip_pull {
            self.update_stage(deployment_id, "pulling", buf, None).await;
            let mut reg_user = self.get_setting("ghcr_username").await?.unwrap_or_default();
            let mut reg_token = self.get_setting("ghcr_token").await?.unwrap_or_default();
            if (reg_user.trim().is_empty() || reg_token.trim().is_empty())
                && effective_image.to_ascii_lowercase().starts_with("ghcr.io/")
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
                let login_out = self
                    .docker
                    .registry_login(&registry_host, reg_user.trim(), reg_token.trim())
                    .await?;
                if !login_out.trim().is_empty() {
                    push_log(logs, buf, login_out.trim());
                }
            }

            push_log(logs, buf, "==> Pulling image: docker compose pull");
            let (pull_ok, _) = self
                .docker
                .run_compose_streaming_cancellable(
                    &project_dir,
                    &project.slug,
                    &["pull"],
                    Some(cancel),
                    |line| {
                        push_log(logs, buf, &line);
                    },
                )
                .await?;
            if !pull_ok {
                anyhow::bail!("docker compose pull exited with non-zero status");
            }
        } else {
            push_log(
                logs,
                buf,
                &format!("--> Local image {} ready — skipped registry pull", full_image_ref),
            );
        }

        // Snapshot existing containers before cutover for zero-downtime blue/green swap
        let before_summary = self.docker.project_summary(&project.slug).await;
        let old_ids: Vec<String> = before_summary
            .container_ids
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        let old_set: HashSet<String> = old_ids.iter().cloned().collect();

        let unique_services: HashSet<&str> = routes
            .iter()
            .map(|r| r.container_service.as_str())
            .collect();
        let can_blue_green = project.compose_mode == "simple_image"
            && !old_ids.is_empty()
            && unique_services.len() == 1;

        self.update_stage(deployment_id, "starting", buf, None).await;

        if can_blue_green {
            let svc = unique_services.into_iter().next().unwrap_or("app");
            let scale_target = old_ids.len() + 1;
            let scale_arg = format!("{}={}", svc, scale_target);
            push_log(
                logs,
                buf,
                &format!("==> Zero-downtime cutover: starting green slot ({})", scale_arg),
            );

            let (up_ok, _) = self
                .docker
                .run_compose_streaming_cancellable(
                    &project_dir,
                    &project.slug,
                    &["up", "-d", "--no-deps", "--scale", &scale_arg, "--no-recreate"],
                    Some(cancel),
                    |line| {
                        push_log(logs, buf, &line);
                    },
                )
                .await?;

            if !up_ok {
                anyhow::bail!("Failed to start new container slot");
            }

            self.update_stage(deployment_id, "healthcheck", buf, None).await;
            let after_summary = self.docker.project_summary(&project.slug).await;
            let new_ids: Vec<String> = after_summary
                .container_ids
                .into_iter()
                .map(|(id, _)| id)
                .filter(|id| !old_set.contains(id))
                .collect();

            if new_ids.is_empty() {
                push_log(logs, buf, "--> Container state unchanged; falling back to compose up");
                let (reup_ok, _) = self
                    .docker
                    .run_compose_streaming_cancellable(
                        &project_dir,
                        &project.slug,
                        &["up", "-d", "--remove-orphans"],
                        Some(cancel),
                        |line| {
                            push_log(logs, buf, &line);
                        },
                    )
                    .await?;
                if !reup_ok {
                    anyhow::bail!("docker compose up exited with non-zero status");
                }
            } else {
                push_log(
                    logs,
                    buf,
                    &format!("==> Verifying new container readiness ({} instance)...", new_ids.len()),
                );
                if let Err(err) = self
                    .docker
                    .wait_containers_ready(&new_ids, Duration::from_secs(30))
                    .await
                {
                    push_log(
                        logs,
                        buf,
                        &format!("[ROLLBACK] New slot failed healthcheck ({}); keeping previous live container.", err),
                    );
                    for nid in &new_ids {
                        let short_id = &nid[..12.min(nid.len())];
                        let tail = self.docker.tail_container_logs(nid, 30).await;
                        if !tail.is_empty() {
                            push_log(
                                logs,
                                buf,
                                &format!("[ROLLBACK] Last {} log line(s) from {}:", tail.len(), short_id),
                            );
                            for line in tail {
                                push_log(logs, buf, &format!("[{}] {}", short_id, line));
                            }
                        }
                        let _ = self.docker.remove_container_force(nid).await;
                    }
                    return Err(err);
                }

                push_log(
                    logs,
                    buf,
                    "--> Green slot healthy; draining and removing previous container(s)...",
                );
                for oid in &old_ids {
                    let _ = self.docker.stop_container(oid).await;
                    let _ = self.docker.remove_container_force(oid).await;
                }
                push_log(logs, buf, "--> Zero-downtime swap complete.");
            }
        } else {
            let up_files: Vec<&str> = if custom_rl_override.is_some() {
                vec!["compose.yml", rl_override_name]
            } else {
                vec!["compose.yml"]
            };
            push_log(
                logs,
                buf,
                if custom_rl_override.is_some() {
                    "==> Starting containers with auto-injected CF-Connecting-IP rate limit override..."
                } else {
                    "==> Starting containers: docker compose up -d --remove-orphans"
                },
            );
            let (up_ok, _) = self
                .docker
                .run_compose_files_streaming_cancellable(
                    &project_dir,
                    &project.slug,
                    &up_files,
                    &["up", "-d", "--remove-orphans"],
                    Some(cancel),
                    |line| {
                        push_log(logs, buf, &line);
                    },
                )
                .await?;
            if !up_ok {
                anyhow::bail!("docker compose up exited with non-zero status");
            }

            self.update_stage(deployment_id, "healthcheck", buf, None).await;
            let after_summary = self.docker.project_summary(&project.slug).await;
            let target_ids: Vec<String> = after_summary
                .container_ids
                .into_iter()
                .map(|(id, _)| id)
                .filter(|id| !old_set.contains(id))
                .collect();
            if !target_ids.is_empty() {
                push_log(logs, buf, "==> Waiting for container readiness...");
                self.docker
                    .wait_containers_ready(&target_ids, Duration::from_secs(30))
                    .await?;
            }
        }

        push_log(logs, buf, "==> Deployment is live behind Traefik.");
        Ok(())
    }

    async fn finalize_deployment(
        &self,
        deployment_id: i64,
        project: &Project,
        tag: &str,
        source_owned: &str,
        started_instant: Instant,
        cancel: &CancellationToken,
        result: Result<()>,
        mut logs: String,
        buf: &Arc<DeployStreamBuffer>,
    ) {
        let duration_ms = started_instant.elapsed().as_millis() as i64;
        let (status, stage, final_logs) = match result {
            Ok(()) => {
                if !project.image_ref.trim().is_empty() && !project.image_ref.starts_with("dockdeck/") {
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
                self.update_stage(deployment_id, "live", buf, None).await;
                record_activity(
                    &self.pool,
                    &project.slug,
                    "deploy_success",
                    source_owned,
                    &format!(
                        "Deployment #{} succeeded in {:.1}s (tag: {})",
                        deployment_id,
                        duration_ms as f64 / 1000.0,
                        tag
                    ),
                    "ok",
                )
                .await;

                // Prune dangling layers asynchronously so the live transition is never delayed
                let docker_bg = self.docker.clone();
                tokio::spawn(async move {
                    let _ = docker_bg.prune_dangling_images().await;
                });

                ("success", "live", logs)
            }
            Err(err) => {
                let err_str = err.to_string();
                let is_cancelled = cancel.is_cancelled() || err_str.contains("Deployment cancelled");
                if is_cancelled {
                    push_log(&mut logs, buf, "==> Deployment cancelled.");
                    self.update_stage(deployment_id, "cancelled", buf, None).await;
                    record_activity(
                        &self.pool,
                        &project.slug,
                        "deploy_cancelled",
                        source_owned,
                        &format!("Deployment #{} cancelled", deployment_id),
                        "warn",
                    )
                    .await;
                    ("cancelled", "cancelled", logs)
                } else {
                    push_log(&mut logs, buf, &format!("[ERROR] {}", err_str));
                    if let Some(hint) = translate_deploy_error(&format!("{}\n{}", logs, err_str)) {
                        push_log(&mut logs, buf, &format!("[HINT] {}", hint));
                    }
                    self.update_stage(deployment_id, "failed", buf, None).await;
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
            }
        };

        let finished_at = Utc::now().to_rfc3339();
        if let Err(e) = sqlx::query(
            "UPDATE deployments SET status = ?1, stage = ?2, image_tag = ?3, logs = ?4, finished_at = ?5, duration_ms = ?6 WHERE id = ?7",
        )
        .bind(status)
        .bind(stage)
        .bind(tag)
        .bind(&final_logs)
        .bind(&finished_at)
        .bind(duration_ms)
        .bind(deployment_id)
        .execute(&self.pool)
        .await
        {
            tracing::error!(error = %e, deployment_id, "Failed to save deployment result");
        }

        buf.finish(status);
        self.clear_deploy_slot(&project.slug, deployment_id);
    }

    async fn update_stage(
        &self,
        deployment_id: i64,
        stage: &str,
        buf: &Arc<DeployStreamBuffer>,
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
        buf.set_stage(stage, &payload.to_string());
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

fn push_log(logs: &mut String, buf: &Arc<DeployStreamBuffer>, line: &str) {
    logs.push_str(line);
    logs.push('\n');
    buf.push_line(line);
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

async fn load_project_rate_limit(pool: &SqlitePool, slug: &str) -> RateLimitOptions {
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT rate_limit_enabled, rate_limit_avg, rate_limit_burst FROM traffic_policies WHERE project_slug = ?1",
    )
    .bind(slug)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    match row {
        Some((enabled, avg, burst)) => RateLimitOptions {
            enabled: enabled != 0,
            avg: avg.clamp(1, 5000) as u32,
            burst: burst.clamp(1, 10_000) as u32,
        },
        None => RateLimitOptions::default(),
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
