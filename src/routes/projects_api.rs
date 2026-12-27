use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::fs;

use crate::error::{AppError, AppResult};
use crate::models::{
    ContainerHealth, DEPLOYMENT_SELECT_COLS, Deployment, DeploymentView, EnvVarRow, EnvVarView,
    HostTelemetry, PROJECT_SELECT_COLS, Project, ProjectCardView, ProjectRoute, RouteDisplay,
    format_build_mode, format_compose_mode, format_deploy_status, format_duration_ms,
    format_timestamp_short, format_trigger_source, mask_secret, natural_cmp,
};
use crate::routes::load_global_settings;
use crate::services::activity::{ActivityRow, ActivityView, record_activity, to_activity_view};
use crate::services::anomaly::{AnomalyIncident, detect_anomalies};
use crate::services::archive::{extract_archive_bytes, inspect_local_dir};
use crate::services::compose_gen::{ResourceLimits, generate_simple_compose};
use crate::services::crypto::{generate_webhook_token, hash_token};
use crate::services::docker::HostContainerInfo;
use crate::services::framework_detect::{
    DetectedFramework, generate_dockdeck_workflow, generate_dockerfile,
};
use crate::services::github::load_github_token;
use crate::services::telemetry_history::{
    TelemetrySampleRow, TrendChart, build_trend_charts, fetch_recent_samples,
};
use crate::services::validation::{
    format_route_fqdn, normalize_subdomain, parse_bulk_env, parse_cpu_limit,
    parse_memory_limit_mb, validate_env_key, validate_port, validate_service_name, validate_slug,
    validate_subdomain,
};
use crate::services::workflow_gen::{
    SecretChecklistItem, StackPreset, TriggerMode, generate_github_workflow,
};
use crate::state::AppState;

// ── DTOs ──────────────────────────────────────────────────────────────────────

#[derive(Deserialize, Default)]
pub struct OverviewQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub sort: String,
}

#[derive(Serialize)]
pub struct OverviewResponse {
    pub telemetry: HostTelemetry,
    pub base_domain: String,
    pub projects: Vec<ProjectCardView>,
    pub total_projects: usize,
    pub running_projects: usize,
    pub managed_databases_count: usize,
    pub host_total_containers: usize,
    pub host_running_containers: usize,
    pub host_warn_containers: usize,
    pub host_health_percent: f64,
    pub host_containers: Vec<HostContainerInfo>,
    pub peak_temp_c: Option<f32>,
    pub cpu_sparkline: TrendChart,
    pub ram_sparkline: TrendChart,
    pub recent_samples: Vec<TelemetrySampleRow>,
    pub anomalies: Vec<AnomalyIncident>,
    pub recent_events: Vec<ActivityView>,
}

#[derive(Deserialize, Clone)]
pub struct RouteInput {
    #[serde(default)]
    pub subdomain: String,
    #[serde(default = "default_service")]
    pub container_service: String,
    #[serde(default = "default_port")]
    pub internal_port: i64,
}

fn default_service() -> String {
    "app".to_string()
}
fn default_port() -> i64 {
    3000
}

#[derive(Deserialize, Clone)]
pub struct InlineEnvInput {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub is_build_arg: bool,
}

#[derive(Deserialize)]
pub struct ImportProjectPayload {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub github_owner: String,
    #[serde(default)]
    pub github_repo: String,
    #[serde(default = "default_branch")]
    pub github_branch: String,
    #[serde(default)]
    pub root_dir: String,
    #[serde(default = "default_framework")]
    pub framework: String,
    #[serde(default)]
    pub image_ref: String,
    #[serde(default = "default_compose_mode")]
    pub compose_mode: String,
    #[serde(default)]
    pub custom_compose_yaml: String,
    pub memory_limit_mb: Option<i64>,
    #[serde(default)]
    pub cpu_limit: String,
    #[serde(default = "default_true")]
    pub auto_deploy: bool,
    #[serde(default = "default_interval")]
    pub auto_deploy_interval_secs: i64,
    #[serde(default)]
    pub routes: Vec<RouteInput>,
    #[serde(default)]
    pub env_vars: Vec<InlineEnvInput>,
    #[serde(default = "default_true")]
    pub deploy_now: bool,
    #[serde(default = "default_true")]
    pub wire_github: bool,
    #[serde(default = "default_true")]
    pub auto_dockerfile: bool,
    #[serde(default)]
    pub build_mode: String,
    #[serde(default = "default_true")]
    pub register_webhook: bool,
}

fn default_branch() -> String {
    "main".to_string()
}
fn default_framework() -> String {
    "docker".to_string()
}
fn default_compose_mode() -> String {
    "simple_image".to_string()
}
fn default_true() -> bool {
    true
}
fn default_interval() -> i64 {
    60
}

#[derive(Deserialize)]
pub struct UpdateProjectPayload {
    pub name: String,
    #[serde(default)]
    pub github_branch: String,
    #[serde(default)]
    pub root_dir: String,
    #[serde(default)]
    pub image_ref: String,
    #[serde(default = "default_compose_mode")]
    pub compose_mode: String,
    #[serde(default)]
    pub custom_compose_yaml: String,
    pub memory_limit_mb: Option<i64>,
    #[serde(default)]
    pub cpu_limit: String,
    #[serde(default)]
    pub auto_deploy: bool,
    #[serde(default = "default_interval")]
    pub auto_deploy_interval_secs: i64,
    #[serde(default)]
    pub build_mode: String,
    #[serde(default)]
    pub routes: Vec<RouteInput>,
}

#[derive(Deserialize, Default)]
pub struct DeployRequestPayload {
    #[serde(default)]
    pub mode: String, // "github" | "pull"
    #[serde(default)]
    pub wire_files: bool,
    #[serde(default = "default_true")]
    pub auto_dockerfile: bool,
    #[serde(default)]
    pub image_tag: String,
}

#[derive(Serialize)]
pub struct ProjectContainerItem {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub is_running: bool,
}

#[derive(Serialize)]
pub struct ProjectDetailResponse {
    pub project: Project,
    pub compose_mode_label: String,
    pub base_domain: String,
    pub routes: Vec<RouteDisplay>,
    pub container_status: String,
    pub container_status_label: String,
    pub container_status_class: String,
    pub container_count: usize,
    pub running_count: usize,
    pub containers: Vec<ProjectContainerItem>,
    pub is_deploying: bool,
    pub active_deploy_id: Option<i64>,
    pub compose_preview: String,
    pub deployments: Vec<DeploymentView>,
}

#[derive(Deserialize)]
pub struct EnvUpsertPayload {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub is_build_arg: bool,
}

#[derive(Deserialize)]
pub struct BulkEnvPayload {
    pub raw_env: String,
    #[serde(default)]
    pub is_build_arg: bool,
}

#[derive(Serialize)]
pub struct WorkflowPreviewResponse {
    pub dockdeck_workflow_yaml: String,
    pub generated_dockerfile: Option<String>,
    pub legacy_workflow_yaml: String,
    pub checklist: Vec<SecretChecklistItem>,
    pub webhook_url: String,
    pub build_arg_count: usize,
}

#[derive(Deserialize, Default)]
pub struct WorkflowPreviewQuery {
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub trigger: String,
}

#[derive(Deserialize, Default)]
pub struct DeleteProjectQuery {
    #[serde(default)]
    pub remove_files: bool,
}

// ── Handlers ──────────────────────────────────────────────────────────────────

pub async fn overview(
    State(state): State<AppState>,
    Query(filter): Query<OverviewQuery>,
) -> AppResult<Json<OverviewResponse>> {
    let settings = load_global_settings(&state).await?;
    let (docker_connected, all_cards) = build_project_cards(&state, &settings.base_domain).await?;
    let mut telemetry = state.telemetry.snapshot(docker_connected);
    if !settings.node_display_name.trim().is_empty() {
        telemetry.machine_model = settings.node_display_name.trim().to_string();
    }

    let total_projects = all_cards.len();
    let running_projects = all_cards
        .iter()
        .filter(|p| p.container_status == ContainerHealth::Running)
        .count();

    let managed_databases_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM managed_databases")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);

    let managed_slugs: HashSet<String> = all_cards.iter().map(|p| p.slug.clone()).collect();
    let (_, host_containers) = state.docker.list_all_host_containers(&managed_slugs).await;
    let host_total_containers = host_containers.len();
    let host_running_containers = host_containers.iter().filter(|c| c.is_running).count();
    let host_warn_containers = host_total_containers.saturating_sub(host_running_containers);
    let host_health_percent = if host_total_containers > 0 {
        (host_running_containers as f64 / host_total_containers as f64) * 100.0
    } else if docker_connected {
        100.0
    } else {
        0.0
    };

    let projects = apply_filter_and_sort(all_cards, &filter);
    let (cpu_sparkline, ram_sparkline) = build_trend_charts(&state.pool, "1h").await;
    let recent_samples = fetch_recent_samples(&state.pool, 1).await;
    let thermals = state.telemetry.thermals_snapshot();
    let peak_temp_c = thermals.iter().map(|t| t.temp_c).reduce(f32::max);
    let anomalies = detect_anomalies(&telemetry, &recent_samples, &host_containers, &thermals);

    let recent_rows = sqlx::query_as::<_, ActivityRow>(
        "SELECT id, project_slug, action, actor, summary, status, created_at FROM activity_logs ORDER BY id DESC LIMIT 8",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let recent_events = recent_rows.into_iter().map(to_activity_view).collect();

    Ok(Json(OverviewResponse {
        telemetry,
        base_domain: settings.base_domain,
        projects,
        total_projects,
        running_projects,
        managed_databases_count: managed_databases_count.max(0) as usize,
        host_total_containers,
        host_running_containers,
        host_warn_containers,
        host_health_percent,
        host_containers,
        peak_temp_c,
        cpu_sparkline,
        ram_sparkline,
        recent_samples,
        anomalies,
        recent_events,
    }))
}

pub async fn list_projects(State(state): State<AppState>) -> AppResult<Json<Vec<ProjectCardView>>> {
    let settings = load_global_settings(&state).await?;
    let (_, cards) = build_project_cards(&state, &settings.base_domain).await?;
    Ok(Json(cards))
}

pub async fn import_project(
    State(state): State<AppState>,
    Json(payload): Json<ImportProjectPayload>,
) -> AppResult<Json<serde_json::Value>> {
    let name = payload.name.trim().to_string();
    let slug = payload.slug.trim().to_ascii_lowercase();
    if name.is_empty() {
        return Err(AppError::Validation("Project name is required".into()));
    }
    validate_slug(&slug)?;

    let compose_mode = match payload.compose_mode.as_str() {
        "custom_compose" => "custom_compose",
        _ => "simple_image",
    };

    if payload.routes.is_empty() {
        return Err(AppError::Validation(
            "At least one subdomain route is required".into(),
        ));
    }
    validate_routes(&state.pool, &payload.routes, None).await?;

    let github_owner = payload.github_owner.trim().to_string();
    let github_repo = payload.github_repo.trim().to_string();
    let github_branch = if payload.github_branch.trim().is_empty() {
        "main".to_string()
    } else {
        payload.github_branch.trim().to_string()
    };
    let root_dir = payload.root_dir.trim().trim_matches('/').to_string();
    let framework = DetectedFramework::from_key(&payload.framework)
        .key()
        .to_string();

    let repo_url = if !github_owner.is_empty() && !github_repo.is_empty() {
        format!("{}/{}", github_owner, github_repo)
    } else {
        String::new()
    };

    let is_github_source = !github_owner.is_empty() && !github_repo.is_empty();
    let build_mode = match payload.build_mode.trim() {
        "local_buildkit" => "local_buildkit",
        "github_actions" => "github_actions",
        "upload" => "upload",
        "prebuilt_image" => "prebuilt_image",
        _ => {
            if is_github_source {
                "local_buildkit"
            } else {
                "prebuilt_image"
            }
        }
    };

    let image_ref = if !payload.image_ref.trim().is_empty() && build_mode == "prebuilt_image" {
        payload.image_ref.trim().to_string()
    } else if build_mode == "local_buildkit" || build_mode == "upload" {
        format!("dockdeck/{}", slug)
    } else if !payload.image_ref.trim().is_empty() {
        payload.image_ref.trim().to_string()
    } else if is_github_source {
        format!(
            "ghcr.io/{}/{}",
            github_owner.to_ascii_lowercase(),
            github_repo.to_ascii_lowercase()
        )
    } else {
        String::new()
    };

    if compose_mode == "simple_image" && image_ref.is_empty() {
        return Err(AppError::Validation(
            "A GitHub repository or container image reference is required".into(),
        ));
    }

    let cpu_str = payload.cpu_limit.trim().to_string();
    if !cpu_str.is_empty() {
        parse_cpu_limit(&cpu_str)?;
    }
    if let Some(mem) = payload.memory_limit_mb {
        parse_memory_limit_mb(&mem.to_string())?;
    }

    for ev in &payload.env_vars {
        validate_env_key(ev.key.trim())?;
    }

    let token = generate_webhook_token();
    let token_hash = hash_token(&token);
    let token_encrypted = state
        .crypto
        .encrypt(&token)
        .map_err(AppError::Internal)?;
    let now = Utc::now().to_rfc3339();
    let auto_deploy = if payload.auto_deploy { 1i64 } else { 0i64 };
    let interval = payload.auto_deploy_interval_secs.clamp(30, 86_400);

    let mut tx = state.pool.begin().await?;
    let project_id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO projects (
            name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml,
            memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs,
            github_owner, github_repo, github_branch, root_dir, framework, workflow_path,
            build_mode, webhook_secret_hash, webhook_token_encrypted, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, '.github/workflows/dockdeck.yml', ?16, ?17, ?18, ?19, ?19)
        RETURNING id
        "#,
    )
    .bind(&name)
    .bind(&slug)
    .bind(&repo_url)
    .bind(&image_ref)
    .bind(compose_mode)
    .bind(&payload.custom_compose_yaml)
    .bind(payload.memory_limit_mb)
    .bind(&cpu_str)
    .bind(auto_deploy)
    .bind(interval)
    .bind(&github_owner)
    .bind(&github_repo)
    .bind(&github_branch)
    .bind(&root_dir)
    .bind(&framework)
    .bind(build_mode)
    .bind(&token_hash)
    .bind(&token_encrypted)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            AppError::Conflict(format!("A project with slug '{}' already exists", slug))
        } else {
            AppError::Database(e)
        }
    })?;

    for route in &payload.routes {
        let sub = normalize_subdomain(&route.subdomain);
        sqlx::query(
            "INSERT INTO project_routes (project_id, subdomain, container_service, internal_port) VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(project_id)
        .bind(&sub)
        .bind(route.container_service.trim())
        .bind(route.internal_port)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                if sub.is_empty() {
                    AppError::Conflict("Main domain is already assigned to another project".into())
                } else {
                    AppError::Conflict(format!("Subdomain '{}' is already assigned to another project", sub))
                }
            } else {
                AppError::Database(e)
            }
        })?;
    }

    for ev in &payload.env_vars {
        let enc = state
            .crypto
            .encrypt(&ev.value)
            .map_err(AppError::Internal)?;
        sqlx::query(
            r#"
            INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(project_id, key) DO UPDATE SET
                value_encrypted = excluded.value_encrypted,
                is_build_arg = excluded.is_build_arg
            "#,
        )
        .bind(project_id)
        .bind(ev.key.trim())
        .bind(&enc)
        .bind(if ev.is_build_arg { 1i64 } else { 0i64 })
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    // Best-effort instant GitHub push webhook registration when panel URL is publicly reachable HTTPS
    if is_github_source && payload.auto_deploy && payload.register_webhook {
        if let Ok(settings) = load_global_settings(&state).await {
            let base = settings.panel_tailscale_url.trim().trim_end_matches('/');
            if base.starts_with("https://") {
                if let Some(gh_token) = load_github_token(&state.pool, &state.crypto).await {
                    let hook_url = format!("{}/api/hooks/deploy/{}", base, slug);
                    match state
                        .github
                        .create_repo_webhook(&gh_token, &github_owner, &github_repo, &hook_url, &token)
                        .await
                    {
                        Ok(hook_id) => {
                            let _ = sqlx::query(
                                "UPDATE projects SET github_webhook_id = ?1 WHERE id = ?2",
                            )
                            .bind(hook_id)
                            .bind(project_id)
                            .execute(&state.pool)
                            .await;
                        }
                        Err(err) => {
                            tracing::debug!(slug = %slug, error = %err, "Skipped GitHub webhook registration; ETag commit poller remains active");
                        }
                    }
                }
            }
        }
    }

    record_activity(
        &state.pool,
        &slug,
        "project_create",
        "import",
        &format!("Imported project '{}' ({})", name, slug),
        "ok",
    )
    .await;

    let mut deployment_id: Option<i64> = None;
    if payload.deploy_now {
        let project = load_project_by_slug(&state.pool, &slug).await?;
        let did = if build_mode == "local_buildkit" && is_github_source {
            state
                .deploy
                .trigger_local_github_deploy(project, "import", None)
                .await?
        } else if build_mode == "github_actions" && is_github_source {
            state
                .deploy
                .trigger_github_deploy(
                    project,
                    payload.wire_github,
                    payload.auto_dockerfile,
                    "import",
                    None,
                )
                .await?
        } else {
            state
                .deploy
                .trigger_deploy(project, "latest".to_string(), "import")
                .await?
        };
        deployment_id = Some(did);
    }

    Ok(Json(serde_json::json!({
        "slug": slug,
        "deployment_id": deployment_id
    })))
}

pub async fn get_project(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<ProjectDetailResponse>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let settings = load_global_settings(&state).await?;

    let route_rows = sqlx::query_as::<_, ProjectRoute>(
        "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let routes: Vec<RouteDisplay> = route_rows
        .iter()
        .map(|r| {
            let fqdn = format_route_fqdn(&r.subdomain, &settings.base_domain);
            RouteDisplay {
                subdomain: r.subdomain.clone(),
                url: format!("https://{}", fqdn),
                fqdn,
                container_service: r.container_service.clone(),
                internal_port: r.internal_port,
            }
        })
        .collect();

    let compose_preview = if project.compose_mode == "custom_compose" {
        project.custom_compose_yaml.clone()
    } else {
        let pol = state.traffic_watcher.load_project_policy(&project.slug).await;
        let limits = ResourceLimits {
            memory_limit_mb: project.memory_limit_mb,
            cpu_limit: project.cpu_limit.clone(),
            proxy_network: settings.proxy_network.clone(),
            traefik_entrypoint: settings.traefik_entrypoint.clone(),
            rate_limit: Some(crate::services::compose_gen::RateLimitOptions {
                enabled: pol.rate_limit_enabled != 0,
                avg: pol.rate_limit_avg.clamp(1, 5000) as u32,
                burst: pol.rate_limit_burst.clamp(1, 10_000) as u32,
            }),
        };
        generate_simple_compose(&project.slug, &settings.base_domain, &route_rows, &limits)
            .unwrap_or_else(|e| format!("# Invalid route config: {}", e))
    };

    let summary = state.docker.project_summary(&slug).await;
    let containers = summary
        .container_ids
        .into_iter()
        .map(|(id, name)| ProjectContainerItem {
            short_id: id.chars().take(12).collect(),
            id,
            name,
            is_running: summary.running > 0,
        })
        .collect();

    let dep_rows = sqlx::query_as::<_, Deployment>(&format!(
        "SELECT {} FROM deployments WHERE project_id = ?1 ORDER BY id DESC LIMIT 30",
        DEPLOYMENT_SELECT_COLS
    ))
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let active_deploy_id = dep_rows
        .iter()
        .find(|d| d.status == "running" || d.status == "queued")
        .map(|d| d.id);

    let deployments: Vec<DeploymentView> = dep_rows
        .into_iter()
        .map(|d| {
            let (status_label, status_class) = format_deploy_status(&d.status);
            let duration_label = format_duration_ms(d.duration_ms);
            DeploymentView {
                id: d.id,
                image_tag: d.image_tag,
                trigger_source: d.trigger_source.clone(),
                trigger_label: format_trigger_source(&d.trigger_source).to_string(),
                status: d.status,
                status_label: status_label.to_string(),
                status_class: status_class.to_string(),
                stage: d.stage,
                commit_sha: d.commit_sha,
                commit_message: d.commit_message,
                commit_author: d.commit_author,
                github_run_id: d.github_run_id,
                github_run_url: d.github_run_url,
                started_at: format_timestamp_short(&d.started_at),
                finished_at: d
                    .finished_at
                    .as_deref()
                    .map(format_timestamp_short)
                    .unwrap_or_else(|| "In progress".to_string()),
                logs: d.logs,
                build_mode: d.build_mode,
                duration_ms: d.duration_ms,
                duration_label,
            }
        })
        .collect();

    let compose_mode_label = format_compose_mode(&project.compose_mode).to_string();

    Ok(Json(ProjectDetailResponse {
        project,
        compose_mode_label,
        base_domain: settings.base_domain,
        routes,
        container_status: summary.health.filter_key().to_string(),
        container_status_label: summary.health.label().to_string(),
        container_status_class: summary.health.css_class().to_string(),
        container_count: summary.total,
        running_count: summary.running,
        containers,
        is_deploying: state.deploy.is_deploying(&slug),
        active_deploy_id,
        compose_preview,
        deployments,
    }))
}

pub async fn update_project(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(payload): Json<UpdateProjectPayload>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let existing = load_project_by_slug(&state.pool, &slug).await?;
    if payload.name.trim().is_empty() {
        return Err(AppError::Validation("Project name is required".into()));
    }
    if payload.routes.is_empty() {
        return Err(AppError::Validation(
            "At least one subdomain route is required".into(),
        ));
    }
    validate_routes(&state.pool, &payload.routes, Some(existing.id)).await?;

    let cpu_str = payload.cpu_limit.trim().to_string();
    if !cpu_str.is_empty() {
        parse_cpu_limit(&cpu_str)?;
    }
    if let Some(mem) = payload.memory_limit_mb {
        parse_memory_limit_mb(&mem.to_string())?;
    }

    let compose_mode = match payload.compose_mode.as_str() {
        "custom_compose" => "custom_compose",
        _ => "simple_image",
    };
    let branch = if payload.github_branch.trim().is_empty() {
        existing.github_branch.clone()
    } else {
        payload.github_branch.trim().to_string()
    };

    let next_build_mode = match payload.build_mode.trim() {
        "local_buildkit" => "local_buildkit".to_string(),
        "github_actions" => "github_actions".to_string(),
        "upload" => "upload".to_string(),
        "prebuilt_image" => "prebuilt_image".to_string(),
        _ => existing.build_mode.clone(),
    };
    let next_image_ref = if next_build_mode == "local_buildkit" || next_build_mode == "upload" {
        if payload.image_ref.trim().is_empty() || payload.image_ref.starts_with("ghcr.io/") && existing.build_mode == "github_actions" {
            format!("dockdeck/{}", slug)
        } else {
            payload.image_ref.trim().to_string()
        }
    } else if next_build_mode == "github_actions" && existing.build_mode != "github_actions" && !existing.github_owner.is_empty() && (payload.image_ref.trim().is_empty() || payload.image_ref.starts_with("dockdeck/")) {
        format!(
            "ghcr.io/{}/{}",
            existing.github_owner.to_ascii_lowercase(),
            existing.github_repo.to_ascii_lowercase()
        )
    } else {
        payload.image_ref.trim().to_string()
    };

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        r#"
        UPDATE projects
        SET name = ?1, github_branch = ?2, root_dir = ?3, image_ref = ?4,
            compose_mode = ?5, custom_compose_yaml = ?6,
            memory_limit_mb = ?7, cpu_limit = ?8,
            auto_deploy = ?9, auto_deploy_interval_secs = ?10, build_mode = ?11, updated_at = ?12
        WHERE id = ?13
        "#,
    )
    .bind(payload.name.trim())
    .bind(&branch)
    .bind(payload.root_dir.trim().trim_matches('/'))
    .bind(&next_image_ref)
    .bind(compose_mode)
    .bind(&payload.custom_compose_yaml)
    .bind(payload.memory_limit_mb)
    .bind(&cpu_str)
    .bind(if payload.auto_deploy { 1i64 } else { 0i64 })
    .bind(payload.auto_deploy_interval_secs.clamp(30, 86_400))
    .bind(&next_build_mode)
    .bind(Utc::now().to_rfc3339())
    .bind(existing.id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM project_routes WHERE project_id = ?1")
        .bind(existing.id)
        .execute(&mut *tx)
        .await?;

    for route in &payload.routes {
        let sub = normalize_subdomain(&route.subdomain);
        sqlx::query(
            "INSERT INTO project_routes (project_id, subdomain, container_service, internal_port) VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(existing.id)
        .bind(&sub)
        .bind(route.container_service.trim())
        .bind(route.internal_port)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                if sub.is_empty() {
                    AppError::Conflict("Main domain is already assigned to another project".into())
                } else {
                    AppError::Conflict(format!("Subdomain '{}' is already assigned to another project", sub))
                }
            } else {
                AppError::Database(e)
            }
        })?;
    }
    tx.commit().await?;

    record_activity(
        &state.pool,
        &slug,
        "project_update",
        "panel",
        &format!("Updated settings and {} route(s)", payload.routes.len()),
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn deploy_project(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    body: Option<Json<DeployRequestPayload>>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let payload = body.map(|b| b.0).unwrap_or_default();

    let has_github = !project.github_owner.is_empty() && !project.github_repo.is_empty();
    let effective_mode = match payload.mode.trim() {
        "local_buildkit" => "local_buildkit",
        "github_actions" | "github" => "github_actions",
        "pull" => "pull",
        _ => project.build_mode.as_str(),
    };

    let deployment_id = if effective_mode == "local_buildkit" && has_github {
        state
            .deploy
            .trigger_local_github_deploy(project, "manual", None)
            .await?
    } else if effective_mode == "github_actions" && has_github {
        let wire = payload.wire_files || project.github_auto_wired == 0;
        state
            .deploy
            .trigger_github_deploy(project, wire, payload.auto_dockerfile, "manual", None)
            .await?
    } else {
        let tag = if payload.image_tag.trim().is_empty() {
            "latest".to_string()
        } else {
            payload.image_tag.trim().to_string()
        };
        state.deploy.trigger_deploy(project, tag, "manual").await?
    };

    Ok(Json(serde_json::json!({
        "deployment_id": deployment_id
    })))
}

pub async fn cancel_deployment(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let _ = load_project_by_slug(&state.pool, &slug).await?;
    let cancelled = state.deploy.cancel_active_deploy(&slug);
    Ok(Json(serde_json::json!({ "cancelled": cancelled })))
}

#[derive(Serialize)]
pub struct DropInspectionResponse {
    pub framework: String,
    pub framework_label: String,
    pub has_dockerfile: bool,
    pub has_compose_yml: bool,
    pub detected_port: u16,
    pub env_example_keys: Vec<String>,
    pub package_manager: String,
    pub file_count: usize,
    pub sub_apps: Vec<crate::services::archive::DetectedSubApp>,
    pub top_level_entries: Vec<String>,
}

pub async fn inspect_drop(body: Bytes) -> AppResult<Json<DropInspectionResponse>> {
    if body.is_empty() {
        return Err(AppError::Validation("Uploaded archive is empty".into()));
    }
    let temp_dir = std::env::temp_dir().join(format!(
        "dockdeck_inspect_{}",
        Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let bytes_vec = body.to_vec();
    let dir_clone = temp_dir.clone();

    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<DropInspectionResponse> {
        let info = extract_archive_bytes(&bytes_vec, &dir_clone)?;
        let insp = inspect_local_dir(&dir_clone)?;
        let _ = std::fs::remove_dir_all(&dir_clone);
        Ok(DropInspectionResponse {
            framework: insp.framework.key().to_string(),
            framework_label: insp.framework.label().to_string(),
            has_dockerfile: insp.has_dockerfile,
            has_compose_yml: insp.has_compose_yml,
            detected_port: insp.detected_port,
            env_example_keys: insp.env_example_keys,
            package_manager: insp.package_manager,
            file_count: info.file_count,
            sub_apps: insp.sub_apps,
            top_level_entries: insp.top_level_entries,
        })
    })
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("Inspect task panicked: {}", e)))?;

    let resp = res.map_err(|e| AppError::Validation(e.to_string()))?;
    Ok(Json(resp))
}

#[derive(Deserialize)]
pub struct DropCreateMeta {
    pub name: String,
    pub slug: String,
    #[serde(default)]
    pub subdomain: String,
    #[serde(default = "default_port")]
    pub internal_port: i64,
    #[serde(default = "default_framework")]
    pub framework: String,
    #[serde(default)]
    pub root_dir: String,
    pub memory_limit_mb: Option<i64>,
    #[serde(default)]
    pub cpu_limit: String,
    #[serde(default)]
    pub env_vars: Vec<InlineEnvInput>,
    #[serde(default)]
    pub label: String,
}

pub async fn create_drop_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<serde_json::Value>> {
    if body.is_empty() {
        return Err(AppError::Validation("Uploaded archive is empty".into()));
    }
    let meta_hdr = headers
        .get("x-dockdeck-meta")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::Validation("Missing X-DockDeck-Meta header".into()))?;
    let decoded_meta = urlencoding::decode(meta_hdr)
        .map_err(|_| AppError::Validation("Invalid X-DockDeck-Meta encoding".into()))?;
    let meta: DropCreateMeta = serde_json::from_str(&decoded_meta)
        .map_err(|e| AppError::Validation(format!("Invalid X-DockDeck-Meta JSON: {}", e)))?;

    let name = meta.name.trim().to_string();
    let slug = meta.slug.trim().to_ascii_lowercase();
    if name.is_empty() {
        return Err(AppError::Validation("Project name is required".into()));
    }
    validate_slug(&slug)?;

    let route = RouteInput {
        subdomain: meta.subdomain.clone(),
        container_service: "app".to_string(),
        internal_port: meta.internal_port,
    };
    validate_routes(&state.pool, &[route.clone()], None).await?;

    let cpu_str = meta.cpu_limit.trim().to_string();
    if !cpu_str.is_empty() {
        parse_cpu_limit(&cpu_str)?;
    }
    if let Some(mem) = meta.memory_limit_mb {
        parse_memory_limit_mb(&mem.to_string())?;
    }
    for ev in &meta.env_vars {
        validate_env_key(ev.key.trim())?;
    }

    let framework = DetectedFramework::from_key(&meta.framework)
        .key()
        .to_string();
    let image_ref = format!("dockdeck/{}", slug);
    let token = generate_webhook_token();
    let token_hash = hash_token(&token);
    let token_encrypted = state
        .crypto
        .encrypt(&token)
        .map_err(AppError::Internal)?;
    let now = Utc::now().to_rfc3339();

    let mut tx = state.pool.begin().await?;
    let project_id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO projects (
            name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml,
            memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs,
            github_owner, github_repo, github_branch, root_dir, framework, workflow_path,
            build_mode, webhook_secret_hash, webhook_token_encrypted, created_at, updated_at
        )
        VALUES (?1, ?2, '', ?3, 'simple_image', '', ?4, ?5, 0, 60, '', '', 'main', ?6, ?7, '.github/workflows/dockdeck.yml', 'upload', ?8, ?9, ?10, ?10)
        RETURNING id
        "#,
    )
    .bind(&name)
    .bind(&slug)
    .bind(&image_ref)
    .bind(meta.memory_limit_mb)
    .bind(&cpu_str)
    .bind(meta.root_dir.trim().trim_matches('/'))
    .bind(&framework)
    .bind(&token_hash)
    .bind(&token_encrypted)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            AppError::Conflict(format!("A project with slug '{}' already exists", slug))
        } else {
            AppError::Database(e)
        }
    })?;

    let sub = normalize_subdomain(&route.subdomain);
    sqlx::query(
        "INSERT INTO project_routes (project_id, subdomain, container_service, internal_port) VALUES (?1, ?2, 'app', ?3)",
    )
    .bind(project_id)
    .bind(&sub)
    .bind(route.internal_port)
    .execute(&mut *tx)
    .await?;

    for ev in &meta.env_vars {
        let enc = state
            .crypto
            .encrypt(&ev.value)
            .map_err(AppError::Internal)?;
        sqlx::query(
            r#"
            INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(project_id, key) DO UPDATE SET
                value_encrypted = excluded.value_encrypted,
                is_build_arg = excluded.is_build_arg
            "#,
        )
        .bind(project_id)
        .bind(ev.key.trim())
        .bind(&enc)
        .bind(if ev.is_build_arg { 1i64 } else { 0i64 })
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    record_activity(
        &state.pool,
        &slug,
        "project_create",
        "drag_drop",
        &format!("Created Drag & Drop project '{}' ({})", name, slug),
        "ok",
    )
    .await;

    let project = load_project_by_slug(&state.pool, &slug).await?;
    let label = if meta.label.trim().is_empty() {
        format!("Drop bundle ({:.1} KB)", body.len() as f64 / 1024.0)
    } else {
        meta.label.trim().to_string()
    };
    let deployment_id = state
        .deploy
        .trigger_upload_deploy(project, body.to_vec(), label, "drag_drop")
        .await?;

    Ok(Json(serde_json::json!({
        "slug": slug,
        "deployment_id": deployment_id
    })))
}

pub async fn upload_redeploy(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    if body.is_empty() {
        return Err(AppError::Validation("Uploaded archive is empty".into()));
    }
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let label = headers
        .get("x-dockdeck-label")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| urlencoding::decode(s).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Drop bundle ({:.1} KB)", body.len() as f64 / 1024.0));

    let deployment_id = state
        .deploy
        .trigger_upload_deploy(project, body.to_vec(), label, "drag_drop")
        .await?;

    Ok(Json(serde_json::json!({
        "deployment_id": deployment_id
    })))
}

pub async fn rollback_deployment(
    State(state): State<AppState>,
    Path((slug, dep_id)): Path<(String, i64)>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let target_tag: Option<String> = sqlx::query_scalar(
        "SELECT image_tag FROM deployments WHERE id = ?1 AND project_id = ?2",
    )
    .bind(dep_id)
    .bind(project.id)
    .fetch_optional(&state.pool)
    .await?;

    let tag = target_tag.ok_or_else(|| {
        AppError::NotFound(format!("Deployment #{} not found for {}", dep_id, slug))
    })?;

    let deployment_id = state
        .deploy
        .trigger_deploy(project, tag.clone(), "rollback")
        .await?;

    Ok(Json(serde_json::json!({
        "deployment_id": deployment_id,
        "image_tag": tag
    })))
}

pub async fn check_update(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    if project.image_ref.trim().is_empty() {
        return Err(AppError::Validation(
            "Project has no container image configured".into(),
        ));
    }

    let settings = load_global_settings(&state).await?;
    if let (Some(u), Some(t)) = (
        crate::services::github::get_setting(&state.pool, &state.crypto, "ghcr_username")
            .await
            .ok()
            .flatten(),
        crate::services::github::get_setting(&state.pool, &state.crypto, "ghcr_token")
            .await
            .ok()
            .flatten(),
    ) {
        if !u.trim().is_empty() && !t.trim().is_empty() {
            let _ = state
                .docker
                .registry_login(&settings.registry_host, &u, &t)
                .await;
        }
    }

    let remote_fp = state
        .docker
        .remote_manifest_fingerprint(&project.image_ref)
        .await
        .map_err(|e| AppError::BadGateway(format!("Manifest check failed: {}", e)))?;

    if !project.last_image_digest.is_empty() && remote_fp == project.last_image_digest {
        return Ok(Json(serde_json::json!({
            "updated": false,
            "message": "Already running the latest image digest"
        })));
    }

    sqlx::query("UPDATE projects SET last_image_digest = ?1 WHERE id = ?2")
        .bind(&remote_fp)
        .bind(project.id)
        .execute(&state.pool)
        .await?;

    let did = state
        .deploy
        .trigger_deploy(project, "latest".to_string(), "manual")
        .await?;

    Ok(Json(serde_json::json!({
        "updated": true,
        "deployment_id": did,
        "message": "New image digest found — deploying update"
    })))
}

pub async fn start_stack(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    compose_action(&state, &slug, &["start"], "container_start").await
}

pub async fn stop_stack(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    compose_action(&state, &slug, &["stop"], "container_stop").await
}

pub async fn restart_stack(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    compose_action(&state, &slug, &["restart"], "container_restart").await
}

async fn compose_action(
    state: &AppState,
    slug: &str,
    args: &[&str],
    action_name: &str,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(slug)?;
    let dir = state.deploy.project_dir(slug)?;
    if !dir.join("compose.yml").exists() {
        return Err(AppError::Validation(
            "No compose.yml deployed yet. Click Deploy first.".into(),
        ));
    }
    let (ok, out) = state.docker.run_compose(&dir, slug, args).await?;
    record_activity(
        &state.pool,
        slug,
        action_name,
        "panel",
        if ok {
            "Stack action succeeded"
        } else {
            out.trim()
        },
        if ok { "ok" } else { "error" },
    )
    .await;
    if !ok {
        return Err(AppError::Internal(anyhow::anyhow!(out)));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_project(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<DeleteProjectQuery>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let dir = state.deploy.project_dir(&slug)?;
    if dir.join("compose.yml").exists() {
        let _ = state
            .docker
            .run_compose(&dir, &slug, &["down", "--remove-orphans"])
            .await;
    }
    if query.remove_files && dir.exists() {
        let _ = fs::remove_dir_all(&dir).await;
    }
    sqlx::query("DELETE FROM projects WHERE id = ?1")
        .bind(project.id)
        .execute(&state.pool)
        .await?;

    record_activity(
        &state.pool,
        &slug,
        "project_delete",
        "panel",
        &format!("Deleted project '{}'", project.name),
        "warn",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_env(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<Vec<EnvVarView>>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let rows = sqlx::query_as::<_, EnvVarRow>(
        "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let decrypted = state.crypto.decrypt(&r.value_encrypted).unwrap_or_default();
        out.push(EnvVarView {
            id: r.id,
            key: r.key,
            masked_value: mask_secret(&decrypted),
            is_build_arg: r.is_build_arg == 1,
        });
    }
    Ok(Json(out))
}

pub async fn reveal_env(
    State(state): State<AppState>,
    Path((slug, env_id)): Path<(String, i64)>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let blob: Option<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT key, value_encrypted FROM env_vars WHERE id = ?1 AND project_id = ?2",
    )
    .bind(env_id)
    .bind(project.id)
    .fetch_optional(&state.pool)
    .await?;

    let (key, enc) = blob.ok_or_else(|| AppError::NotFound("Env variable not found".into()))?;
    let value = state.crypto.decrypt(&enc).map_err(AppError::Internal)?;
    Ok(Json(serde_json::json!({ "id": env_id, "key": key, "value": value })))
}

pub async fn upsert_env(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(payload): Json<EnvUpsertPayload>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let key = payload.key.trim();
    validate_env_key(key)?;
    let enc = state
        .crypto
        .encrypt(&payload.value)
        .map_err(AppError::Internal)?;

    sqlx::query(
        r#"
        INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(project_id, key) DO UPDATE SET
            value_encrypted = excluded.value_encrypted,
            is_build_arg = excluded.is_build_arg
        "#,
    )
    .bind(project.id)
    .bind(key)
    .bind(&enc)
    .bind(if payload.is_build_arg { 1i64 } else { 0i64 })
    .execute(&state.pool)
    .await?;

    record_activity(
        &state.pool,
        &slug,
        "env_update",
        "panel",
        &format!("Saved environment variable {}", key),
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn bulk_import_env(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(payload): Json<BulkEnvPayload>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let pairs = parse_bulk_env(&payload.raw_env)?;
    let is_build = if payload.is_build_arg { 1i64 } else { 0i64 };

    let mut tx = state.pool.begin().await?;
    for (k, v) in &pairs {
        let enc = state.crypto.encrypt(v).map_err(AppError::Internal)?;
        sqlx::query(
            r#"
            INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(project_id, key) DO UPDATE SET
                value_encrypted = excluded.value_encrypted,
                is_build_arg = excluded.is_build_arg
            "#,
        )
        .bind(project.id)
        .bind(k)
        .bind(&enc)
        .bind(is_build)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    record_activity(
        &state.pool,
        &slug,
        "env_import",
        "panel",
        &format!("Bulk imported {} environment variable(s)", pairs.len()),
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "imported": pairs.len()
    })))
}

pub async fn delete_env(
    State(state): State<AppState>,
    Path((slug, env_id)): Path<(String, i64)>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    sqlx::query("DELETE FROM env_vars WHERE id = ?1 AND project_id = ?2")
        .bind(env_id)
        .bind(project.id)
        .execute(&state.pool)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn workflow_preview(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<WorkflowPreviewQuery>,
) -> AppResult<Json<WorkflowPreviewResponse>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let settings = load_global_settings(&state).await?;

    let build_arg_keys: Vec<String> = sqlx::query_scalar(
        "SELECT key FROM env_vars WHERE project_id = ?1 AND is_build_arg = 1 ORDER BY key ASC",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let owner = if project.github_owner.is_empty() {
        "owner".to_string()
    } else {
        project.github_owner.clone()
    };
    let repo = if project.github_repo.is_empty() {
        project.slug.clone()
    } else {
        project.github_repo.clone()
    };
    let branch = if project.github_branch.is_empty() {
        "main".to_string()
    } else {
        project.github_branch.clone()
    };

    let dockdeck_workflow_yaml = generate_dockdeck_workflow(
        &owner,
        &repo,
        &branch,
        &project.root_dir,
        &build_arg_keys,
    );

    let fw = DetectedFramework::from_key(&project.framework);
    let port = sqlx::query_scalar::<_, i64>(
        "SELECT internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC LIMIT 1",
    )
    .bind(project.id)
    .fetch_optional(&state.pool)
    .await?
    .unwrap_or_else(|| fw.default_port() as i64)
    .clamp(1, 65535) as u16;
    let generated_dockerfile = generate_dockerfile(fw, port);

    let token = state
        .crypto
        .decrypt(&project.webhook_token_encrypted)
        .unwrap_or_default();
    let preset = StackPreset::from_str(&query.preset);
    let trigger_mode = TriggerMode::from_str(&query.trigger, project.auto_deploy == 1);
    let legacy = generate_github_workflow(
        &project.name,
        &project.slug,
        &project.image_ref,
        &settings.panel_tailscale_url,
        &token,
        preset,
        trigger_mode,
        &build_arg_keys,
    );

    Ok(Json(WorkflowPreviewResponse {
        dockdeck_workflow_yaml,
        generated_dockerfile,
        legacy_workflow_yaml: legacy.yaml,
        checklist: legacy.checklist,
        webhook_url: format!("{}/api/hooks/deploy/{}", settings.panel_tailscale_url, project.slug),
        build_arg_count: build_arg_keys.len(),
    }))
}

pub async fn rotate_webhook(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let project = load_project_by_slug(&state.pool, &slug).await?;
    let token = generate_webhook_token();
    let hash = hash_token(&token);
    let enc = state.crypto.encrypt(&token).map_err(AppError::Internal)?;

    sqlx::query(
        "UPDATE projects SET webhook_secret_hash = ?1, webhook_token_encrypted = ?2, updated_at = ?3 WHERE id = ?4",
    )
    .bind(&hash)
    .bind(&enc)
    .bind(Utc::now().to_rfc3339())
    .bind(project.id)
    .execute(&state.pool)
    .await?;

    record_activity(
        &state.pool,
        &slug,
        "webhook_rotate",
        "panel",
        "Rotated project webhook secret token",
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

// ── Shared Query Helpers ──────────────────────────────────────────────────────

pub async fn load_project_by_slug(pool: &SqlitePool, slug: &str) -> AppResult<Project> {
    let sql = format!("SELECT {} FROM projects WHERE slug = ?1", PROJECT_SELECT_COLS);
    sqlx::query_as::<_, Project>(&sql)
        .bind(slug)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Project '{}' not found", slug)))
}

async fn validate_routes(
    pool: &sqlx::SqlitePool,
    routes: &[RouteInput],
    exclude_project_id: Option<i64>,
) -> AppResult<()> {
    let mut seen_subs = HashSet::new();
    for r in routes {
        let sub = normalize_subdomain(&r.subdomain);
        validate_subdomain(&sub)?;
        validate_service_name(r.container_service.trim())?;
        validate_port(r.internal_port)?;
        if !seen_subs.insert(sub.clone()) {
            if sub.is_empty() {
                return Err(AppError::Validation(
                    "Duplicate main (root) domain route in request".into(),
                ));
            }
            return Err(AppError::Validation(format!(
                "Duplicate subdomain '{}' in routes",
                sub
            )));
        }

        let existing: Option<i64> = if let Some(pid) = exclude_project_id {
            sqlx::query_scalar(
                "SELECT id FROM project_routes WHERE subdomain = ?1 AND project_id != ?2",
            )
            .bind(&sub)
            .bind(pid)
            .fetch_optional(pool)
            .await?
        } else {
            sqlx::query_scalar("SELECT id FROM project_routes WHERE subdomain = ?1")
                .bind(&sub)
                .fetch_optional(pool)
                .await?
        };
        if existing.is_some() {
            if sub.is_empty() {
                return Err(AppError::Conflict(
                    "Main domain is already assigned to another project".into(),
                ));
            }
            return Err(AppError::Conflict(format!(
                "Subdomain '{}' is already assigned to another project",
                sub
            )));
        }
    }
    Ok(())
}

pub async fn build_project_cards(
    state: &AppState,
    base_domain: &str,
) -> AppResult<(bool, Vec<ProjectCardView>)> {
    let sql = format!("SELECT {} FROM projects ORDER BY name ASC", PROJECT_SELECT_COLS);
    let projects = sqlx::query_as::<_, Project>(&sql)
        .fetch_all(&state.pool)
        .await?;

    let routes = sqlx::query_as::<_, ProjectRoute>(
        "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes ORDER BY id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let latest_deps = sqlx::query_as::<_, Deployment>(&format!(
        r#"
        SELECT {}
        FROM deployments d
        WHERE d.id IN (SELECT MAX(id) FROM deployments GROUP BY project_id)
        "#,
        DEPLOYMENT_SELECT_COLS
    ))
    .fetch_all(&state.pool)
    .await?;

    let mut routes_map: HashMap<i64, Vec<RouteDisplay>> = HashMap::new();
    for r in routes {
        let fqdn = format_route_fqdn(&r.subdomain, base_domain);
        routes_map.entry(r.project_id).or_default().push(RouteDisplay {
            subdomain: r.subdomain,
            url: format!("https://{}", fqdn),
            fqdn,
            container_service: r.container_service,
            internal_port: r.internal_port,
        });
    }

    let mut dep_map: HashMap<i64, Deployment> = HashMap::new();
    for d in latest_deps {
        dep_map.insert(d.project_id, d);
    }

    let (docker_connected, docker_summaries) = state.docker.project_summaries().await;

    let mut cards = Vec::with_capacity(projects.len());
    for p in projects {
        let proj_routes = routes_map.remove(&p.id).unwrap_or_default();
        let primary_url = proj_routes.first().map(|r| r.url.clone());
        let primary_host = proj_routes.first().map(|r| r.fqdn.clone());
        let extra_routes_count = proj_routes.len().saturating_sub(1);

        let (container_status, container_count, running_count) = if !docker_connected {
            (ContainerHealth::DockerOffline, 0, 0)
        } else if let Some(sum) = docker_summaries.get(&p.slug) {
            (sum.health, sum.total, sum.running)
        } else {
            (ContainerHealth::NotDeployed, 0, 0)
        };

        let (last_deploy_status_label, last_deploy_status_class, last_deploy_time, last_commit_sha, last_commit_message) =
            if let Some(d) = dep_map.get(&p.id) {
                let (lbl, cls) = format_deploy_status(&d.status);
                (
                    lbl.to_string(),
                    cls.to_string(),
                    format_timestamp_short(&d.started_at),
                    d.commit_sha.chars().take(7).collect(),
                    d.commit_message.clone(),
                )
            } else {
                (
                    "Never deployed".to_string(),
                    "ledger-tag-slate".to_string(),
                    "—".to_string(),
                    String::new(),
                    String::new(),
                )
            };

        let is_deploying = state.deploy.is_deploying(&p.slug);
        let github_repo_full = if !p.github_owner.is_empty() && !p.github_repo.is_empty() {
            format!("{}/{}", p.github_owner, p.github_repo)
        } else {
            p.repo_url.clone()
        };

        let build_mode_label = format_build_mode(&p.build_mode).to_string();
        cards.push(ProjectCardView {
            id: p.id,
            name: p.name,
            slug: p.slug,
            compose_mode_label: format_compose_mode(&p.compose_mode).to_string(),
            github_repo_full,
            github_branch: p.github_branch,
            framework: p.framework,
            auto_deploy: p.auto_deploy == 1,
            primary_url,
            primary_host,
            extra_routes_count,
            routes: proj_routes,
            container_status,
            container_status_label: container_status.label().to_string(),
            container_status_class: container_status.css_class().to_string(),
            container_filter_key: container_status.filter_key().to_string(),
            container_count,
            running_count,
            last_deploy_status_label,
            last_deploy_status_class,
            last_deploy_time,
            last_commit_sha,
            last_commit_message,
            is_deploying,
            build_mode: p.build_mode,
            build_mode_label,
        });
    }

    Ok((docker_connected, cards))
}

fn apply_filter_and_sort(
    mut cards: Vec<ProjectCardView>,
    filter: &OverviewQuery,
) -> Vec<ProjectCardView> {
    let q = filter.q.trim().to_ascii_lowercase();
    let status = filter.status.trim().to_ascii_lowercase();

    if !q.is_empty() {
        cards.retain(|c| {
            c.name.to_ascii_lowercase().contains(&q)
                || c.slug.to_ascii_lowercase().contains(&q)
                || c.github_repo_full.to_ascii_lowercase().contains(&q)
                || c.routes.iter().any(|r| r.fqdn.to_ascii_lowercase().contains(&q))
        });
    }

    if !status.is_empty() && status != "all" {
        cards.retain(|c| c.container_filter_key == status);
    }

    match filter.sort.as_str() {
        "name_desc" => cards.sort_by(|a, b| natural_cmp(&b.name, &a.name)),
        "status" => cards.sort_by(|a, b| {
            let rank = |h: ContainerHealth| match h {
                ContainerHealth::Running => 0,
                ContainerHealth::Degraded => 1,
                ContainerHealth::Stopped => 2,
                ContainerHealth::NotDeployed => 3,
                ContainerHealth::DockerOffline => 4,
            };
            rank(a.container_status)
                .cmp(&rank(b.container_status))
                .then_with(|| natural_cmp(&a.name, &b.name))
        }),
        _ => cards.sort_by(|a, b| natural_cmp(&a.name, &b.name)),
    }

    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    #[tokio::test]
    async fn test_denies_duplicate_main_domain_route_with_conflict() {
        let pool = SqlitePoolOptions::new()
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE project_routes (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER NOT NULL, subdomain TEXT NOT NULL UNIQUE, container_service TEXT NOT NULL, internal_port INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // First project takes the main (root) domain ""
        let r1 = vec![RouteInput {
            subdomain: "".into(),
            container_service: "app".into(),
            internal_port: 3000,
        }];
        assert!(validate_routes(&pool, &r1, None).await.is_ok());

        sqlx::query("INSERT INTO project_routes (project_id, subdomain, container_service, internal_port) VALUES (1, '', 'app', 3000)")
            .execute(&pool)
            .await
            .unwrap();

        // Another project attempting "" or "@" must be denied as Conflict
        let conflict_blank = vec![RouteInput {
            subdomain: "".into(),
            container_service: "app".into(),
            internal_port: 5678,
        }];
        assert!(matches!(
            validate_routes(&pool, &conflict_blank, None).await,
            Err(AppError::Conflict(_))
        ));

        let conflict_at = vec![RouteInput {
            subdomain: "@".into(),
            container_service: "app".into(),
            internal_port: 5678,
        }];
        assert!(matches!(
            validate_routes(&pool, &conflict_at, None).await,
            Err(AppError::Conflict(_))
        ));

        // Same project updating its own main domain route succeeds
        assert!(validate_routes(&pool, &conflict_blank, Some(1)).await.is_ok());
    }
}
