pub mod activity;
pub mod api;
pub mod containers;
pub mod dashboard;
pub mod projects;
pub mod settings;
pub mod telemetry;

use askama::Template;
use axum::Router;
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use rust_embed::Embed;
use sqlx::SqlitePool;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use crate::error::AppError;
use crate::models::{GlobalSettings, SidebarProject};
use crate::state::AppState;

#[derive(Embed)]
#[folder = "static/"]
struct StaticAssets;

pub fn build_router(state: AppState) -> Router {
    Router::new()
        // Dashboard & HTMX partials
        .route("/", get(dashboard::index))
        .route("/partials/telemetry", get(dashboard::telemetry_partial))
        .route("/partials/projects", get(dashboard::projects_partial))
        // Full Node Telemetry & Audit Activity
        .route("/telemetry", get(telemetry::page))
        .route("/partials/telemetry-full", get(telemetry::full_partial))
        .route("/activity", get(activity::page))
        // Settings
        .route("/settings", get(settings::page).post(settings::save))
        .route("/settings/test-ghcr", post(settings::test_ghcr))
        .route("/settings/create-network", post(settings::create_network))
        .route("/settings/preflight", post(settings::preflight))
        // Projects CRUD & Tabs
        .route("/projects/new", get(projects::new_page).post(projects::create))
        .route("/projects/{slug}", get(projects::detail_page).post(projects::update))
        .route("/projects/{slug}/env", get(projects::env_page).post(projects::upsert_env))
        .route("/projects/{slug}/env/bulk", post(projects::bulk_import_env))
        .route("/projects/{slug}/env/{env_id}/delete", post(projects::delete_env))
        .route("/projects/{slug}/workflow", get(projects::workflow_page))
        .route("/projects/{slug}/workflow/rotate", post(projects::rotate_webhook_token))
        .route("/projects/{slug}/logs", get(projects::logs_page))
        // Project container & deploy actions
        .route("/projects/{slug}/deploy", post(projects::deploy_now))
        .route("/projects/{slug}/check-update", post(projects::check_update))
        .route("/projects/{slug}/start", post(projects::start_stack))
        .route("/projects/{slug}/stop", post(projects::stop_stack))
        .route("/projects/{slug}/restart", post(projects::restart_stack))
        .route("/projects/{slug}/delete", post(projects::delete_project))
        // Direct Host Container Controls (works for ALL containers, managed & unmanaged)
        .route("/containers/{id}/start", post(containers::start))
        .route("/containers/{id}/stop", post(containers::stop))
        .route("/containers/{id}/restart", post(containers::restart))
        .route("/containers/{id}/logs", get(containers::logs_page))
        .route("/api/containers/{id}/logs/stream", get(containers::logs_stream))
        // API: Webhook & SSE live logs
        .route("/api/hooks/deploy/{slug}", post(api::webhook_deploy))
        .route("/api/projects/{slug}/logs/stream", get(api::logs_stream))
        .route("/api/deployments/{id}/stream", get(api::deploy_logs_stream))
        // Embedded static assets & favicon
        .route("/static/{*path}", get(serve_static))
        .route("/favicon.ico", get(serve_favicon))
        .layer(RequestBodyLimitLayer::new(2 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn serve_favicon() -> Response {
    serve_static(Path("favicon.svg".to_string())).await
}

async fn serve_static(Path(path): Path<String>) -> Response {
    match StaticAssets::get(&path) {
        Some(content) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            (
                [(header::CONTENT_TYPE, mime.as_ref()), (header::CACHE_CONTROL, "no-cache")],
                content.data,
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

pub fn render_template<T: Template>(tmpl: T) -> Result<Html<String>, AppError> {
    Ok(Html(tmpl.render()?))
}

pub async fn load_sidebar_projects(pool: &SqlitePool) -> Result<Vec<SidebarProject>, AppError> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT name, slug FROM projects ORDER BY name ASC")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(name, slug)| SidebarProject { name, slug })
        .collect())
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
                _ => {}
            }
        }
    }

    Ok(GlobalSettings {
        base_domain,
        registry_host,
        ghcr_username,
        ghcr_token_set,
        proxy_network,
        traefik_entrypoint,
        panel_tailscale_url,
        node_display_name,
    })
}
