use askama::Template;
use axum::Form;
use axum::extract::{Query, State};
use axum::response::{Html, IntoResponse, Redirect};
use chrono::Utc;
use serde::Deserialize;

use crate::error::AppResult;
use crate::models::{GlobalSettings, HostTelemetry, SidebarProject};
use crate::routes::{load_global_settings, load_sidebar_projects, render_template};
use crate::services::activity::record_activity;
use crate::services::validation::validate_base_domain;
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct SettingsQuery {
    #[serde(default)]
    pub saved: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SettingsForm {
    pub base_domain: String,
    #[serde(default)]
    pub ghcr_username: String,
    #[serde(default)]
    pub ghcr_token: String,
    #[serde(default)]
    pub clear_ghcr_token: Option<String>,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    settings: GlobalSettings,
    bind_addr: String,
    apps_dir: String,
    panel_tailscale_url: String,
    saved: bool,
}

pub async fn page(
    State(state): State<AppState>,
    Query(query): Query<SettingsQuery>,
) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);

    render_template(SettingsTemplate {
        active_nav: "settings".into(),
        sidebar_projects,
        telemetry,
        settings,
        bind_addr: state.config.bind_addr.clone(),
        apps_dir: state.config.apps_dir.display().to_string(),
        panel_tailscale_url: state.config.panel_tailscale_url.clone(),
        saved: query.saved.is_some(),
    })
}

pub async fn save(
    State(state): State<AppState>,
    Form(form): Form<SettingsForm>,
) -> AppResult<impl IntoResponse> {
    let domain = form.base_domain.trim().to_ascii_lowercase();
    validate_base_domain(&domain)?;

    let now = Utc::now().to_rfc3339();
    upsert_setting(&state, "base_domain", &domain, &now).await?;
    upsert_setting(&state, "ghcr_username", form.ghcr_username.trim(), &now).await?;

    if form.clear_ghcr_token.is_some() {
        sqlx::query("DELETE FROM settings WHERE key = 'ghcr_token'")
            .execute(&state.pool)
            .await?;
    } else if !form.ghcr_token.trim().is_empty() {
        upsert_setting(&state, "ghcr_token", form.ghcr_token.trim(), &now).await?;
    }

    record_activity(
        &state.pool,
        "",
        "settings_save",
        "panel",
        &format!("Updated base domain to {}", domain),
        "ok",
    )
    .await;

    Ok(Redirect::to("/settings?saved=1"))
}

/// POST /settings/test-ghcr — verifies saved GHCR credentials with `docker login ghcr.io`
pub async fn test_ghcr(State(state): State<AppState>) -> AppResult<Html<String>> {
    let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT key, value_encrypted FROM settings WHERE key IN ('ghcr_username', 'ghcr_token')",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut username = String::new();
    let mut token = String::new();
    for (k, blob) in rows {
        if let Ok(v) = state.crypto.decrypt(&blob) {
            if k == "ghcr_username" {
                username = v;
            } else if k == "ghcr_token" {
                token = v;
            }
        }
    }

    if username.trim().is_empty() || token.trim().is_empty() {
        return Ok(Html(
            r#"<div class="rounded-[3px] border border-amber-300 border-l-[3px] border-l-amber-600 bg-amber-50 px-3.5 py-2.5 text-xs text-amber-900">Save both a GHCR username and Personal Access Token first, then click Test Connection.</div>"#.to_string(),
        ));
    }

    match state.docker.ghcr_login(username.trim(), token.trim()).await {
        Ok(_) => Ok(Html(
            r#"<div class="flex items-center gap-2 rounded-[3px] border border-emerald-300 border-l-[3px] border-l-emerald-600 bg-emerald-50 px-3.5 py-2.5 text-xs text-emerald-900"><svg class="h-4 w-4 shrink-0 text-emerald-600" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path class="check-draw" d="M5 13l4 4L19 7"/></svg><span>GHCR login succeeded! Your server can pull private images from ghcr.io.</span></div>"#.to_string(),
        )),
        Err(err) => {
            let safe = err
                .to_string()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            Ok(Html(format!(
                r#"<div class="rounded-[3px] border border-red-300 border-l-[3px] border-l-red-600 bg-red-50 px-3.5 py-2.5 text-xs text-red-900"><strong>GHCR test failed:</strong> {}</div>"#,
                safe
            )))
        }
    }
}

async fn upsert_setting(state: &AppState, key: &str, value: &str, now: &str) -> AppResult<()> {
    let encrypted = state.crypto.encrypt(value)?;
    sqlx::query(
        r#"
        INSERT INTO settings (key, value_encrypted, updated_at)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(key) DO UPDATE SET value_encrypted = excluded.value_encrypted, updated_at = excluded.updated_at
        "#,
    )
    .bind(key)
    .bind(encrypted)
    .bind(now)
    .execute(&state.pool)
    .await?;
    Ok(())
}
