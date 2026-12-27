pub mod activity;
pub mod agent;
pub mod api;
pub mod auth;
pub mod containers;
pub mod databases;
pub mod github;
pub mod migration;
pub mod projects_api;
pub mod settings;
pub mod storage;
pub mod system;
pub mod telemetry;
pub mod terminal;
pub mod traffic;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path};
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use rust_embed::Embed;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use crate::error::AppError;
use crate::models::GlobalSettings;
use crate::state::AppState;

#[derive(Embed)]
#[folder = "web/dist/"]
struct WebAssets;

#[derive(Embed)]
#[folder = "static/"]
struct FallbackStaticAssets;

pub fn build_router(state: AppState) -> Router {
    let upload_routes = Router::new()
        .route(
            "/api/v1/projects/drop/inspect",
            post(projects_api::inspect_drop),
        )
        .route(
            "/api/v1/projects/drop",
            post(projects_api::create_drop_project),
        )
        .route(
            "/api/v1/projects/{slug}/deploy/upload",
            post(projects_api::upload_redeploy),
        )
        .layer(DefaultBodyLimit::max(150 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(150 * 1024 * 1024));

    let standard_routes = Router::new()
        // Auth & Session
        .route("/api/v1/auth/me", get(auth::me))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/config", post(auth::update_config))
        // GitHub Integration
        .route("/api/v1/github/status", get(github::status))
        .route("/api/v1/github/connect-token", post(github::connect_token))
        .route("/api/v1/github/disconnect", post(github::disconnect))
        .route("/api/v1/github/oauth/start", get(github::oauth_start))
        .route("/api/v1/github/oauth/callback", get(github::oauth_callback))
        .route("/api/v1/github/repos", get(github::list_repos))
        .route(
            "/api/v1/github/repos/{owner}/{repo}/branches",
            get(github::list_branches),
        )
        .route(
            "/api/v1/github/repos/{owner}/{repo}/inspect",
            get(github::inspect_repo),
        )
        // Overview & Projects API
        .route("/api/v1/overview", get(projects_api::overview))
        .route("/api/v1/projects", get(projects_api::list_projects))
        .route("/api/v1/projects/import", post(projects_api::import_project))
        .route(
            "/api/v1/projects/{slug}",
            get(projects_api::get_project)
                .patch(projects_api::update_project)
                .delete(projects_api::delete_project),
        )
        .route(
            "/api/v1/projects/{slug}/deploy",
            post(projects_api::deploy_project),
        )
        .route(
            "/api/v1/projects/{slug}/deployments/cancel",
            post(projects_api::cancel_deployment),
        )
        .route(
            "/api/v1/projects/{slug}/deployments/{id}/rollback",
            post(projects_api::rollback_deployment),
        )
        .route(
            "/api/v1/projects/{slug}/check-update",
            post(projects_api::check_update),
        )
        .route(
            "/api/v1/projects/{slug}/start",
            post(projects_api::start_stack),
        )
        .route(
            "/api/v1/projects/{slug}/stop",
            post(projects_api::stop_stack),
        )
        .route(
            "/api/v1/projects/{slug}/restart",
            post(projects_api::restart_stack),
        )
        .route(
            "/api/v1/projects/{slug}/env",
            get(projects_api::list_env).post(projects_api::upsert_env),
        )
        .route(
            "/api/v1/projects/{slug}/env/bulk",
            post(projects_api::bulk_import_env),
        )
        .route(
            "/api/v1/projects/{slug}/env/{id}",
            delete(projects_api::delete_env),
        )
        .route(
            "/api/v1/projects/{slug}/env/{id}/reveal",
            get(projects_api::reveal_env),
        )
        .route(
            "/api/v1/projects/{slug}/workflow-preview",
            get(projects_api::workflow_preview),
        )
        .route(
            "/api/v1/projects/{slug}/webhook/rotate",
            post(projects_api::rotate_webhook),
        )
        // Managed Databases
        .route(
            "/api/v1/databases",
            get(databases::list).post(databases::create),
        )
        .route(
            "/api/v1/databases/{slug}",
            delete(databases::delete),
        )
        .route(
            "/api/v1/databases/{slug}/credentials",
            get(databases::credentials),
        )
        .route("/api/v1/databases/{slug}/start", post(databases::start))
        .route("/api/v1/databases/{slug}/stop", post(databases::stop))
        .route("/api/v1/databases/{slug}/restart", post(databases::restart))
        .route("/api/v1/databases/{slug}/link", post(databases::link))
        // Direct Host Containers & Web Terminal
        .route("/api/v1/containers/{id}/start", post(containers::start))
        .route("/api/v1/containers/{id}/stop", post(containers::stop))
        .route("/api/v1/containers/{id}/restart", post(containers::restart))
        .route(
            "/api/v1/containers/{id}/terminal",
            get(terminal::ws_terminal),
        )
        .route(
            "/api/containers/{id}/logs/stream",
            get(containers::logs_stream),
        )
        // Telemetry, Activity & Settings
        .route("/api/v1/health", get(system::health))
        .route("/api/v1/telemetry", get(telemetry::get_telemetry))
        // Storage Watcher
        .route("/api/v1/storage", get(storage::get_overview))
        .route("/api/v1/storage/scan", post(storage::scan_now))
        .route("/api/v1/storage/config", put(storage::update_config))
        .route(
            "/api/v1/storage/policies/{container_name}",
            put(storage::update_policy),
        )
        .route(
            "/api/v1/storage/containers/{container_name}/history",
            get(storage::get_container_history),
        )
        .route(
            "/api/v1/storage/incidents/{id}/acknowledge",
            post(storage::acknowledge_incident),
        )
        .route(
            "/api/v1/storage/incidents/{id}/resolve",
            post(storage::resolve_incident),
        )
        // Traffic / Rate Limit & DDoS Watcher
        .route("/api/v1/traffic", get(traffic::get_overview))
        .route("/api/v1/traffic/config", put(traffic::update_config))
        .route(
            "/api/v1/traffic/policies/{project_slug}",
            put(traffic::update_policy),
        )
        .route("/api/v1/traffic/bans", post(traffic::create_ban))
        .route("/api/v1/traffic/bans/{ip}", delete(traffic::lift_ban))
        .route(
            "/api/v1/traffic/allowlist",
            get(traffic::list_allowlist).post(traffic::add_allowlist),
        )
        .route(
            "/api/v1/traffic/allowlist/{id}",
            delete(traffic::remove_allowlist),
        )
        .route(
            "/api/v1/traffic/incidents/{id}/acknowledge",
            post(traffic::acknowledge_incident),
        )
        .route(
            "/api/v1/traffic/incidents/{id}/resolve",
            post(traffic::resolve_incident),
        )
        .route(
            "/api/v1/traffic/apps/{project_slug}/history",
            get(traffic::get_app_history),
        )
        // System Control
        .route("/api/v1/system/overview", get(system::get_overview))
        .route("/api/v1/system/update/status", get(system::get_update_status))
        .route("/api/v1/system/update/apply", post(system::apply_self_update))
        .route(
            "/api/v1/system/update/snapshots",
            post(system::create_backup_snapshot),
        )
        .route(
            "/api/v1/system/update/snapshots/{id}",
            delete(system::delete_backup_snapshot),
        )
        .route(
            "/api/v1/system/update/rollback",
            post(system::rollback_snapshot),
        )
        .route(
            "/api/v1/system/battery/thresholds",
            post(system::set_battery_thresholds),
        )
        .route("/api/v1/system/lid-policy", post(system::set_lid_policy))
        .route("/api/v1/system/backlight", post(system::set_backlight))
        .route(
            "/api/v1/system/power-profile",
            post(system::set_power_profile),
        )
        .route("/api/v1/system/cpu", post(system::set_cpu_tuning))
        .route("/api/v1/system/fan", post(system::set_fan_level))
        .route("/api/v1/system/radio", post(system::toggle_radio))
        .route("/api/v1/system/automation", put(system::save_automation))
        .route("/api/v1/system/services", get(system::list_services))
        .route(
            "/api/v1/system/services/{unit}/{action}",
            post(system::control_service),
        )
        .route("/api/v1/system/journal", get(system::get_journal))
        .route("/api/v1/system/processes", get(system::list_processes))
        .route(
            "/api/v1/system/processes/{pid}/signal",
            post(system::signal_process),
        )
        .route(
            "/api/v1/system/maintenance/docker-prune",
            post(system::docker_prune),
        )
        .route(
            "/api/v1/system/maintenance/journal-vacuum",
            post(system::journal_vacuum),
        )
        .route(
            "/api/v1/system/maintenance/drop-caches",
            post(system::drop_caches),
        )
        .route("/api/v1/system/power", post(system::host_power))
        .route("/api/v1/activity", get(activity::list_activity))
        .route(
            "/api/v1/settings",
            get(settings::get_settings).put(settings::save_settings),
        )
        .route(
            "/api/v1/settings/test-registry",
            post(settings::test_registry),
        )
        .route(
            "/api/v1/settings/create-network",
            post(settings::create_network),
        )
        .route("/api/v1/settings/preflight", post(settings::preflight))
        .route(
            "/api/v1/settings/alerts",
            get(storage::get_alert_settings).put(storage::save_alert_settings),
        )
        .route(
            "/api/v1/settings/alerts/test-webhook",
            post(storage::test_alert_webhook),
        )
        .route(
            "/api/v1/settings/agent-token/rotate",
            post(storage::rotate_agent_token),
        )
        .route(
            "/api/v1/settings/agent-token",
            delete(storage::revoke_agent_token),
        )
        // Full-VPS Migration
        .route("/api/v1/migration/scan", get(migration::scan))
        .route("/api/v1/migration/preflight", post(migration::preflight))
        .route("/api/v1/migration/start", post(migration::start))
        .route("/api/v1/migration/status", get(migration::status))
        .route("/api/v1/migration/cancel", post(migration::cancel))
        .route("/api/v1/migration/rollback", post(migration::rollback))
        .route("/api/v1/migration/sync-dns", post(migration::sync_dns))
        // Webhooks & SSE Streams
        .route("/api/hooks/deploy/{slug}", post(api::webhook_deploy))
        .route("/api/projects/{slug}/logs/stream", get(api::logs_stream))
        .route(
            "/api/deployments/{id}/stream",
            get(api::deploy_logs_stream),
        )
        // Embedded Static Assets & SPA Fallback
        .route("/assets/{*path}", get(serve_web_asset))
        .route("/favicon.svg", get(serve_favicon))
        .route("/favicon.ico", get(serve_favicon))
        .fallback(get(serve_spa_fallback))
        .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024));

    Router::new()
        .merge(agent::agent_router(state.clone()))
        .merge(standard_routes)
        .merge(upload_routes)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn serve_favicon() -> Response {
    if let Some(content) = WebAssets::get("favicon.svg") {
        return (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            content.data,
        )
            .into_response();
    }
    if let Some(content) = FallbackStaticAssets::get("favicon.svg") {
        return (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            content.data,
        )
            .into_response();
    }
    (StatusCode::NOT_FOUND, "Not found").into_response()
}

async fn serve_web_asset(Path(path): Path<String>) -> Response {
    let key = format!("assets/{}", path.trim_start_matches('/'));
    match WebAssets::get(&key) {
        Some(content) => {
            let mime = mime_guess::from_path(&key).first_or_octet_stream();
            (
                [
                    (header::CONTENT_TYPE, mime.as_ref()),
                    (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
                ],
                content.data,
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

async fn serve_spa_fallback(uri: axum::http::Uri) -> Response {
    if uri.path().starts_with("/api/") {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({ "error": "API endpoint not found", "code": 404 })),
        )
            .into_response();
    }
    match WebAssets::get("index.html") {
        Some(content) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            content.data,
        )
            .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Frontend bundle not built. Run `npm run build` in web/.",
        )
            .into_response(),
    }
}

pub async fn load_global_settings(state: &AppState) -> Result<GlobalSettings, AppError> {
    let rows: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT key, value_encrypted FROM settings")
            .fetch_all(&state.pool)
            .await?;

    let mut base_domain = state.config.default_base_domain.clone();
    let mut registry_host = "ghcr.io".to_string();
    let mut ghcr_username = String::new();
    let mut ghcr_token_set = false;
    let mut proxy_network = "proxy".to_string();
    let mut traefik_entrypoint = "web".to_string();
    let mut panel_tailscale_url = state.config.panel_tailscale_url.clone();
    let mut node_display_name = String::new();
    let mut auth_enabled = false;
    let mut auth_username = "admin".to_string();
    let mut github_connected = false;
    let mut github_username = String::new();
    let mut github_avatar_url = String::new();
    let mut github_oauth_client_id = state.config.github_client_id.clone().unwrap_or_default();
    let mut github_oauth_secret_set = state.config.github_client_secret.is_some();

    for (k, blob) in rows {
        if let Ok(val) = state.crypto.decrypt(&blob) {
            match k.as_str() {
                "base_domain" if !val.trim().is_empty() => base_domain = val,
                "registry_host" if !val.trim().is_empty() => registry_host = val,
                "ghcr_username" => ghcr_username = val,
                "ghcr_token" => ghcr_token_set = !val.trim().is_empty(),
                "proxy_network" if !val.trim().is_empty() => proxy_network = val,
                "traefik_entrypoint" if !val.trim().is_empty() => traefik_entrypoint = val,
                "panel_tailscale_url" if !val.trim().is_empty() => panel_tailscale_url = val,
                "node_display_name" => node_display_name = val,
                "auth_enabled" => auth_enabled = val == "true",
                "auth_username" if !val.trim().is_empty() => auth_username = val,
                "github_token" => github_connected = !val.trim().is_empty(),
                "github_username" => github_username = val,
                "github_avatar_url" => github_avatar_url = val,
                "github_oauth_client_id" if !val.trim().is_empty() => github_oauth_client_id = val,
                "github_oauth_client_secret" if !val.trim().is_empty() => {
                    github_oauth_secret_set = true
                }
                _ => {}
            }
        }
    }

    let callback_base = state
        .config
        .public_url
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&panel_tailscale_url)
        .trim_end_matches('/')
        .to_string();
    let github_oauth_callback_url = format!("{}/api/v1/github/oauth/callback", callback_base);

    Ok(GlobalSettings {
        base_domain,
        registry_host,
        ghcr_username,
        ghcr_token_set,
        proxy_network,
        traefik_entrypoint,
        panel_tailscale_url,
        node_display_name,
        auth_enabled,
        auth_username,
        github_connected,
        github_username,
        github_avatar_url,
        github_oauth_configured: !github_oauth_client_id.is_empty() && github_oauth_secret_set,
        github_oauth_client_id,
        github_oauth_callback_url,
    })
}
