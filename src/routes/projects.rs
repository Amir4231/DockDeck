use std::collections::HashSet;

use askama::Template;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Redirect, Response};
use chrono::Utc;
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::models::{
    ContainerHealth, Deployment, DeploymentView, EnvVarRow, EnvVarView, HostTelemetry, Project,
    ProjectRoute, RouteDisplay, SidebarProject, format_compose_mode, format_deploy_status,
    format_timestamp_short, format_trigger_source, mask_secret,
};
use crate::routes::{load_global_settings, load_sidebar_projects, render_template};
use crate::services::activity::record_activity;
use crate::services::compose_gen::{ResourceLimits, generate_simple_compose};
use crate::services::crypto::{generate_webhook_token, hash_token};
use crate::services::validation::{
    parse_bulk_env, parse_cpu_limit, parse_memory_limit_mb, validate_env_key, validate_port,
    validate_service_name, validate_slug, validate_subdomain,
};
use crate::services::workflow_gen::{
    SecretChecklistItem, StackPreset, TriggerMode, generate_github_workflow,
};
use crate::state::AppState;

// ── Templates ────────────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "project_new.html")]
struct ProjectNewTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    base_domain: String,
    error_message: Option<String>,
}

#[derive(Template)]
#[template(path = "project_detail.html")]
struct ProjectDetailTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    base_domain: String,
    project: Project,
    compose_mode_label: String,
    routes: Vec<RouteDisplay>,
    container_status: ContainerHealth,
    container_count: usize,
    running_count: usize,
    is_deploying: bool,
    active_deploy_id: Option<i64>,
    compose_preview: String,
    deployments: Vec<DeploymentView>,
    flash: Option<String>,
}

#[derive(Template)]
#[template(path = "project_env.html")]
struct ProjectEnvTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    project: Project,
    env_vars: Vec<EnvVarView>,
    flash: Option<String>,
}

#[derive(Template)]
#[template(path = "project_workflow.html")]
struct ProjectWorkflowTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    project: Project,
    preset: String,
    preset_label: String,
    trigger_mode: String,
    workflow_yaml: String,
    checklist: Vec<SecretChecklistItem>,
    webhook_url: String,
    build_arg_count: usize,
    flash: Option<String>,
}

#[derive(Template)]
#[template(path = "project_logs.html")]
struct ProjectLogsTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    project: Project,
    container_status: ContainerHealth,
    containers: Vec<(String, String)>,
}

#[derive(Template)]
#[template(path = "partials/toast.html")]
struct ToastTemplate {
    message: String,
    is_error: bool,
}

// ── Query & Form Payloads ────────────────────────────────────────────────────

#[derive(Debug, Deserialize, Default)]
pub struct FlashQuery {
    pub flash: Option<String>,
    pub deploy_id: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
pub struct WorkflowQuery {
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub mode: String,
    pub flash: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectFormPayload {
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub repo_url: String,
    #[serde(default)]
    pub image_ref: String,
    #[serde(default)]
    pub compose_mode: String,
    #[serde(default)]
    pub custom_compose_yaml: String,
    #[serde(default)]
    pub memory_limit_mb: String,
    #[serde(default)]
    pub cpu_limit: String,
    #[serde(default)]
    pub auto_deploy: Option<String>,
    #[serde(default)]
    pub auto_deploy_interval_secs: Option<i64>,
    /// JSON-encoded array of `{subdomain, container_service, internal_port}`
    #[serde(default)]
    pub routes_json: String,
}

#[derive(Debug, Deserialize)]
struct RouteInput {
    subdomain: String,
    container_service: String,
    internal_port: i64,
}

#[derive(Debug, Deserialize)]
pub struct EnvUpsertForm {
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub is_build_arg: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BulkEnvForm {
    pub raw_env: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteProjectForm {
    #[serde(default)]
    pub remove_volumes: Option<String>,
}

// ── Handlers ─────────────────────────────────────────────────────────────────

pub async fn new_page(State(state): State<AppState>) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);

    render_template(ProjectNewTemplate {
        active_nav: "new_project".into(),
        sidebar_projects,
        telemetry,
        base_domain: settings.base_domain,
        error_message: None,
    })
}

pub async fn create(
    State(state): State<AppState>,
    Form(form): Form<ProjectFormPayload>,
) -> AppResult<Response> {
    let name = form.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Validation("Project name is required".into()));
    }
    let slug = form.slug.trim().to_ascii_lowercase();
    validate_slug(&slug)?;

    let repo_url = form.repo_url.trim().to_string();
    let image_ref = normalize_image_ref(&form.image_ref, &repo_url, &slug);
    let compose_mode = if form.compose_mode == "custom_compose" {
        "custom_compose"
    } else {
        "simple_image"
    };
    let memory_limit_mb = parse_memory_limit_mb(&form.memory_limit_mb)?;
    let cpu_limit = parse_cpu_limit(&form.cpu_limit)?;
    let auto_deploy: i64 = if form.auto_deploy.is_some() { 1 } else { 0 };
    let auto_deploy_interval_secs = form
        .auto_deploy_interval_secs
        .unwrap_or(60)
        .clamp(30, 86_400);

    let routes = parse_and_validate_routes(&form.routes_json)?;

    // Enforce global subdomain uniqueness
    for r in &routes {
        let existing: Option<(i64,)> =
            sqlx::query_as("SELECT id FROM project_routes WHERE subdomain = ?1")
                .bind(&r.subdomain)
                .fetch_optional(&state.pool)
                .await?;
        if existing.is_some() {
            return Err(AppError::Conflict(format!(
                "Subdomain '{}' is already assigned to another project",
                r.subdomain
            )));
        }
    }

    let token = generate_webhook_token();
    let token_hash = hash_token(&token);
    let token_encrypted = state.crypto.encrypt(&token)?;
    let now = Utc::now().to_rfc3339();

    let mut tx = state.pool.begin().await?;

    let project_id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO projects (
            name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml,
            memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs,
            webhook_secret_hash, webhook_token_encrypted, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
        RETURNING id
        "#,
    )
    .bind(&name)
    .bind(&slug)
    .bind(&repo_url)
    .bind(&image_ref)
    .bind(compose_mode)
    .bind(&form.custom_compose_yaml)
    .bind(memory_limit_mb)
    .bind(&cpu_limit)
    .bind(auto_deploy)
    .bind(auto_deploy_interval_secs)
    .bind(&token_hash)
    .bind(&token_encrypted)
    .bind(&now)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(ref db_err) if db_err.message().contains("UNIQUE") => {
            AppError::Conflict(format!("A project with slug '{}' already exists", slug))
        }
        other => AppError::Database(other),
    })?;

    for r in routes {
        sqlx::query(
            "INSERT INTO project_routes (project_id, subdomain, container_service, internal_port) VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(project_id)
        .bind(&r.subdomain)
        .bind(&r.container_service)
        .bind(r.internal_port)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    record_activity(
        &state.pool,
        &slug,
        "project_create",
        "panel",
        &format!("Created project '{}' ({})", name, compose_mode),
        "ok",
    )
    .await;

    Ok(Redirect::to(&format!("/projects/{}?flash=Project+created", slug)).into_response())
}

pub async fn detail_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<FlashQuery>,
) -> AppResult<Html<String>> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let settings = load_global_settings(&state).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);

    let route_rows = fetch_project_routes(&state, project.id).await?;
    let routes: Vec<RouteDisplay> = route_rows
        .iter()
        .map(|r| {
            let fqdn = format!("{}.{}", r.subdomain, settings.base_domain);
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
        let limits = ResourceLimits {
            memory_limit_mb: project.memory_limit_mb,
            cpu_limit: project.cpu_limit.clone(),
            proxy_network: settings.proxy_network.clone(),
            traefik_entrypoint: settings.traefik_entrypoint.clone(),
        };
        generate_simple_compose(&project.slug, &settings.base_domain, &route_rows, &limits)
            .unwrap_or_else(|e| format!("# Unable to preview compose.yml: {}", e))
    };

    let summary = state.docker.project_summary(&project.slug).await;
    let raw_deploys = sqlx::query_as::<_, Deployment>(
        "SELECT id, project_id, image_tag, trigger_source, status, logs, started_at, finished_at FROM deployments WHERE project_id = ?1 ORDER BY id DESC LIMIT 15",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let deployments: Vec<DeploymentView> = raw_deploys
        .into_iter()
        .map(|d| {
            let (status_label, status_class) = format_deploy_status(&d.status);
            DeploymentView {
                id: d.id,
                image_tag: d.image_tag,
                trigger_label: format_trigger_source(&d.trigger_source).to_string(),
                status_label: status_label.to_string(),
                status_class: status_class.to_string(),
                started_at: format_timestamp_short(&d.started_at),
                finished_at: d
                    .finished_at
                    .as_deref()
                    .map(format_timestamp_short)
                    .unwrap_or_else(|| "In progress".to_string()),
                logs: d.logs,
            }
        })
        .collect();

    let compose_mode_label = format_compose_mode(&project.compose_mode).to_string();
    let is_deploying = state.deploy.is_deploying(&project.slug);
    let active_deploy_id = query.deploy_id.or_else(|| {
        deployments
            .first()
            .filter(|d| d.status_label == "Deploying")
            .map(|d| d.id)
    });

    render_template(ProjectDetailTemplate {
        active_nav: format!("project:{}", project.slug),
        sidebar_projects,
        telemetry,
        base_domain: settings.base_domain,
        project,
        compose_mode_label,
        routes,
        container_status: summary.health,
        container_count: summary.total,
        running_count: summary.running,
        is_deploying,
        active_deploy_id,
        compose_preview,
        deployments,
        flash: query.flash,
    })
}

pub async fn update(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<ProjectFormPayload>,
) -> AppResult<impl IntoResponse> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let name = form.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Validation("Project name is required".into()));
    }
    let repo_url = form.repo_url.trim().to_string();
    let image_ref = normalize_image_ref(&form.image_ref, &repo_url, &project.slug);
    let compose_mode = if form.compose_mode == "custom_compose" {
        "custom_compose"
    } else {
        "simple_image"
    };
    let memory_limit_mb = parse_memory_limit_mb(&form.memory_limit_mb)?;
    let cpu_limit = parse_cpu_limit(&form.cpu_limit)?;
    let auto_deploy: i64 = if form.auto_deploy.is_some() { 1 } else { 0 };
    let auto_deploy_interval_secs = form
        .auto_deploy_interval_secs
        .unwrap_or(60)
        .clamp(30, 86_400);

    let routes = parse_and_validate_routes(&form.routes_json)?;

    // Enforce global subdomain uniqueness excluding current project
    for r in &routes {
        let existing: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM project_routes WHERE subdomain = ?1 AND project_id != ?2",
        )
        .bind(&r.subdomain)
        .bind(project.id)
        .fetch_optional(&state.pool)
        .await?;
        if existing.is_some() {
            return Err(AppError::Conflict(format!(
                "Subdomain '{}' is already assigned to another project",
                r.subdomain
            )));
        }
    }

    let now = Utc::now().to_rfc3339();
    let mut tx = state.pool.begin().await?;

    sqlx::query(
        r#"
        UPDATE projects
        SET name = ?1, repo_url = ?2, image_ref = ?3, compose_mode = ?4, custom_compose_yaml = ?5,
            memory_limit_mb = ?6, cpu_limit = ?7, auto_deploy = ?8, auto_deploy_interval_secs = ?9,
            updated_at = ?10
        WHERE id = ?11
        "#,
    )
    .bind(&name)
    .bind(&repo_url)
    .bind(&image_ref)
    .bind(compose_mode)
    .bind(&form.custom_compose_yaml)
    .bind(memory_limit_mb)
    .bind(&cpu_limit)
    .bind(auto_deploy)
    .bind(auto_deploy_interval_secs)
    .bind(&now)
    .bind(project.id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM project_routes WHERE project_id = ?1")
        .bind(project.id)
        .execute(&mut *tx)
        .await?;

    for r in routes {
        sqlx::query(
            "INSERT INTO project_routes (project_id, subdomain, container_service, internal_port) VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(project.id)
        .bind(&r.subdomain)
        .bind(&r.container_service)
        .bind(r.internal_port)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    Ok(Redirect::to(&format!("/projects/{}?flash=Settings+saved", slug)))
}

pub async fn env_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<FlashQuery>,
) -> AppResult<Html<String>> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);

    let rows = sqlx::query_as::<_, EnvVarRow>(
        "SELECT id, project_id, key, value_encrypted, is_build_arg FROM env_vars WHERE project_id = ?1 ORDER BY key ASC",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;

    let mut env_vars = Vec::with_capacity(rows.len());
    for row in rows {
        let value = state
            .crypto
            .decrypt(&row.value_encrypted)
            .unwrap_or_else(|_| String::new());
        env_vars.push(EnvVarView {
            id: row.id,
            key: row.key,
            masked_value: mask_secret(&value),
            value,
            is_build_arg: row.is_build_arg != 0,
        });
    }

    render_template(ProjectEnvTemplate {
        active_nav: format!("project:{}", project.slug),
        sidebar_projects,
        telemetry,
        project,
        env_vars,
        flash: query.flash,
    })
}

pub async fn upsert_env(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<EnvUpsertForm>,
) -> AppResult<impl IntoResponse> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let key = form.key.trim().to_string();
    validate_env_key(&key)?;

    let encrypted = state.crypto.encrypt(&form.value)?;
    let is_build_arg: i64 = if form.is_build_arg.is_some() { 1 } else { 0 };

    sqlx::query(
        r#"
        INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(project_id, key) DO UPDATE
        SET value_encrypted = excluded.value_encrypted, is_build_arg = excluded.is_build_arg
        "#,
    )
    .bind(project.id)
    .bind(&key)
    .bind(encrypted)
    .bind(is_build_arg)
    .execute(&state.pool)
    .await?;

    Ok(Redirect::to(&format!(
        "/projects/{}/env?flash=Saved+{}",
        slug, key
    )))
}

pub async fn bulk_import_env(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<BulkEnvForm>,
) -> AppResult<impl IntoResponse> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let pairs = parse_bulk_env(&form.raw_env)?;

    let mut tx = state.pool.begin().await?;
    let count = pairs.len();
    for (key, value) in pairs {
        let encrypted = state.crypto.encrypt(&value)?;
        sqlx::query(
            r#"
            INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
            VALUES (?1, ?2, ?3, 0)
            ON CONFLICT(project_id, key) DO UPDATE
            SET value_encrypted = excluded.value_encrypted
            "#,
        )
        .bind(project.id)
        .bind(&key)
        .bind(encrypted)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    Ok(Redirect::to(&format!(
        "/projects/{}/env?flash=Imported+{}+variables",
        slug, count
    )))
}

pub async fn delete_env(
    State(state): State<AppState>,
    Path((slug, env_id)): Path<(String, i64)>,
) -> AppResult<impl IntoResponse> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    sqlx::query("DELETE FROM env_vars WHERE id = ?1 AND project_id = ?2")
        .bind(env_id)
        .bind(project.id)
        .execute(&state.pool)
        .await?;

    Ok(Redirect::to(&format!(
        "/projects/{}/env?flash=Variable+deleted",
        slug
    )))
}

pub async fn workflow_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<WorkflowQuery>,
) -> AppResult<Html<String>> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);

    let preset = StackPreset::from_str(&query.preset);
    let trigger_mode = TriggerMode::from_str(&query.mode, project.auto_deploy != 0);
    let build_args: Vec<(String,)> = sqlx::query_as(
        "SELECT key FROM env_vars WHERE project_id = ?1 AND is_build_arg = 1 ORDER BY key ASC",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;
    let build_arg_keys: Vec<String> = build_args.into_iter().map(|(k,)| k).collect();

    let settings = load_global_settings(&state).await?;
    let webhook_token = state
        .crypto
        .decrypt(&project.webhook_token_encrypted)
        .unwrap_or_else(|_| "(rotate token to reveal)".to_string());

    let generated = generate_github_workflow(
        &project.name,
        &project.slug,
        &project.image_ref,
        &settings.panel_tailscale_url,
        &webhook_token,
        preset,
        trigger_mode,
        &build_arg_keys,
    );

    let webhook_url = format!(
        "{}/api/hooks/deploy/{}",
        settings.panel_tailscale_url.trim_end_matches('/'),
        project.slug
    );

    render_template(ProjectWorkflowTemplate {
        active_nav: format!("project:{}", project.slug),
        sidebar_projects,
        telemetry,
        project,
        preset: preset.key().to_string(),
        preset_label: preset.label().to_string(),
        trigger_mode: trigger_mode.key().to_string(),
        workflow_yaml: generated.yaml,
        checklist: generated.checklist,
        webhook_url,
        build_arg_count: build_arg_keys.len(),
        flash: query.flash,
    })
}

pub async fn rotate_webhook_token(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<impl IntoResponse> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let new_token = generate_webhook_token();
    let new_hash = hash_token(&new_token);
    let new_encrypted = state.crypto.encrypt(&new_token)?;
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "UPDATE projects SET webhook_secret_hash = ?1, webhook_token_encrypted = ?2, updated_at = ?3 WHERE id = ?4",
    )
    .bind(&new_hash)
    .bind(&new_encrypted)
    .bind(&now)
    .bind(project.id)
    .execute(&state.pool)
    .await?;

    Ok(Redirect::to(&format!(
        "/projects/{}/workflow?flash=Webhook+token+rotated",
        slug
    )))
}

pub async fn logs_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Html<String>> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);
    let summary = state.docker.project_summary(&project.slug).await;

    render_template(ProjectLogsTemplate {
        active_nav: format!("project:{}", project.slug),
        sidebar_projects,
        telemetry,
        project,
        container_status: summary.health,
        containers: summary.container_ids,
    })
}

// ── Action Endpoints (HTMX + standard POST) ──────────────────────────────────

pub async fn deploy_now(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: String,
) -> AppResult<Response> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let tag = body
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == "image_tag")
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    let deploy_id = state.deploy.trigger_deploy(project, tag, "manual").await?;

    if headers.contains_key("hx-request") {
        let html = render_template(ToastTemplate {
            message: format!("Deployment #{} started for {}", deploy_id, slug),
            is_error: false,
        })?;
        Ok(html.into_response())
    } else {
        Ok(Redirect::to(&format!(
            "/projects/{}?deploy_id={}&flash=Deployment+%23{}+started",
            slug, deploy_id, deploy_id
        ))
        .into_response())
    }
}

/// POST /projects/{slug}/check-update
/// Checks remote registry manifest on demand (no 24/7 polling).
/// Only triggers a deploy if a newer image digest is available.
pub async fn check_update(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    if project.image_ref.trim().is_empty() {
        return Err(AppError::Validation(
            "Configure a Container Image Ref first to check for updates.".into(),
        ));
    }

    if project.image_ref.to_ascii_lowercase().starts_with("ghcr.io/") {
        let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT key, value_encrypted FROM settings WHERE key IN ('ghcr_username', 'ghcr_token')",
        )
        .fetch_all(&state.pool)
        .await?;
        let mut user = String::new();
        let mut token = String::new();
        for (k, blob) in rows {
            if let Ok(v) = state.crypto.decrypt(&blob) {
                if k == "ghcr_username" {
                    user = v;
                } else if k == "ghcr_token" {
                    token = v;
                }
            }
        }
        if !user.is_empty() && !token.is_empty() {
            let _ = state.docker.ghcr_login(&user, &token).await;
        }
    }

    let remote_fp = match state.docker.remote_manifest_fingerprint(&project.image_ref).await {
        Ok(fp) => fp,
        Err(err) => {
            let msg = format!("Could not check registry: {}", err);
            if headers.contains_key("hx-request") {
                return Ok(render_template(ToastTemplate {
                    message: msg,
                    is_error: true,
                })?
                .into_response());
            }
            return Ok(Redirect::to(&format!(
                "/projects/{}?flash={}",
                slug,
                url_encode_simple(&msg)
            ))
            .into_response());
        }
    };

    if !project.last_image_digest.is_empty() && remote_fp == project.last_image_digest {
        let msg = "Already up to date — no newer image pushed to registry.";
        if headers.contains_key("hx-request") {
            return Ok(render_template(ToastTemplate {
                message: msg.to_string(),
                is_error: false,
            })?
            .into_response());
        }
        return Ok(Redirect::to(&format!(
            "/projects/{}?flash={}",
            slug,
            url_encode_simple(msg)
        ))
        .into_response());
    }

    let _ = sqlx::query("UPDATE projects SET last_image_digest = ?1 WHERE id = ?2")
        .bind(&remote_fp)
        .bind(project.id)
        .execute(&state.pool)
        .await;

    let deploy_id = state
        .deploy
        .trigger_deploy(project, "latest".to_string(), "manual")
        .await?;

    if headers.contains_key("hx-request") {
        let html = render_template(ToastTemplate {
            message: format!("New image found — deployment #{} started", deploy_id),
            is_error: false,
        })?;
        Ok(html.into_response())
    } else {
        Ok(Redirect::to(&format!(
            "/projects/{}?deploy_id={}&flash=New+image+found,+deployment+%23{}+started",
            slug, deploy_id, deploy_id
        ))
        .into_response())
    }
}

pub async fn start_stack(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    run_stack_action(&state, &slug, &["start"], "Started containers", &headers).await
}

pub async fn stop_stack(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    run_stack_action(&state, &slug, &["stop"], "Stopped containers", &headers).await
}

pub async fn restart_stack(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    run_stack_action(&state, &slug, &["restart"], "Restarted containers", &headers).await
}

async fn run_stack_action(
    state: &AppState,
    slug: &str,
    args: &[&str],
    success_label: &str,
    headers: &HeaderMap,
) -> AppResult<Response> {
    let _project = fetch_project_by_slug(state, slug).await?;
    let dir = state.deploy.project_dir(slug)?;

    let (ok, output) = if dir.join("compose.yml").exists() {
        state.docker.run_compose(&dir, slug, args).await?
    } else {
        (false, "Project has not been deployed yet (compose.yml not found)".to_string())
    };

    let msg = if ok {
        format!("{} for {}", success_label, slug)
    } else {
        format!("Action failed: {}", output.trim())
    };

    let action_key = match args.first().copied().unwrap_or("") {
        "start" => "container_start",
        "stop" => "container_stop",
        _ => "container_restart",
    };
    record_activity(
        &state.pool,
        slug,
        action_key,
        "panel",
        &msg,
        if ok { "ok" } else { "error" },
    )
    .await;

    if headers.contains_key("hx-request") {
        let html = render_template(ToastTemplate {
            message: msg,
            is_error: !ok,
        })?;
        Ok(html.into_response())
    } else {
        Ok(Redirect::to(&format!("/projects/{}?flash={}", slug, url_encode_simple(&msg))).into_response())
    }
}

pub async fn delete_project(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Form(form): Form<DeleteProjectForm>,
) -> AppResult<impl IntoResponse> {
    let project = fetch_project_by_slug(&state, &slug).await?;
    let dir = state.deploy.project_dir(&project.slug)?;

    if dir.join("compose.yml").exists() {
        let args: &[&str] = if form.remove_volumes.is_some() {
            &["down", "-v", "--remove-orphans"]
        } else {
            &["down", "--remove-orphans"]
        };
        let _ = state.docker.run_compose(&dir, &project.slug, args).await;
    }

    sqlx::query("DELETE FROM projects WHERE id = ?1")
        .bind(project.id)
        .execute(&state.pool)
        .await?;

    Ok(Redirect::to("/"))
}

// ── Helpers ──────────────────────────────────────────────────────────────────

async fn fetch_project_by_slug(state: &AppState, slug: &str) -> AppResult<Project> {
    validate_slug(slug)?;
    sqlx::query_as::<_, Project>(
        "SELECT id, name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml, memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs, last_image_digest, webhook_secret_hash, webhook_token_encrypted, created_at, updated_at FROM projects WHERE slug = ?1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Project '{}' not found", slug)))
}

async fn fetch_project_routes(state: &AppState, project_id: i64) -> AppResult<Vec<ProjectRoute>> {
    let rows = sqlx::query_as::<_, ProjectRoute>(
        "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes WHERE project_id = ?1 ORDER BY id ASC",
    )
    .bind(project_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(rows)
}

fn normalize_image_ref(image_ref: &str, repo_url: &str, slug: &str) -> String {
    let trimmed = image_ref.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let repo = repo_url
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches(".git")
        .trim_matches('/');
    if repo.contains('/') {
        format!("ghcr.io/{}", repo.to_ascii_lowercase())
    } else {
        format!("ghcr.io/owner/{}", slug)
    }
}

fn parse_and_validate_routes(routes_json: &str) -> AppResult<Vec<RouteInput>> {
    let parsed: Vec<RouteInput> = serde_json::from_str(routes_json)
        .map_err(|_| AppError::Validation("Invalid routes payload".into()))?;
    if parsed.is_empty() {
        return Err(AppError::Validation(
            "At least one route (subdomain, service, port) is required".into(),
        ));
    }

    let mut seen = HashSet::new();
    let mut cleaned = Vec::with_capacity(parsed.len());
    for mut r in parsed {
        r.subdomain = r.subdomain.trim().to_ascii_lowercase();
        r.container_service = r.container_service.trim().to_string();
        validate_subdomain(&r.subdomain)?;
        validate_service_name(&r.container_service)?;
        validate_port(r.internal_port)?;
        if !seen.insert(r.subdomain.clone()) {
            return Err(AppError::Validation(format!(
                "Duplicate subdomain '{}' in route list",
                r.subdomain
            )));
        }
        cleaned.push(r);
    }
    Ok(cleaned)
}

fn url_encode_simple(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            ' ' => "+".to_string(),
            c if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' => c.to_string(),
            c => format!("%{:02X}", c as u8),
        })
        .collect()
}
