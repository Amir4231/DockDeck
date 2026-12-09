use askama::Template;
use axum::Form;
use axum::extract::{Query, State};
use axum::response::{Html, IntoResponse, Redirect};
use chrono::Utc;
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::models::{GlobalSettings, HostTelemetry, SidebarProject};
use crate::routes::{load_global_settings, load_sidebar_projects, render_template};
use crate::services::activity::record_activity;
use crate::services::validation::{validate_base_domain, validate_service_name};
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
    pub registry_host: String,
    #[serde(default)]
    pub ghcr_username: String,
    #[serde(default)]
    pub ghcr_token: String,
    #[serde(default)]
    pub clear_ghcr_token: Option<String>,
    #[serde(default)]
    pub proxy_network: String,
    #[serde(default)]
    pub traefik_entrypoint: String,
    #[serde(default)]
    pub panel_tailscale_url: String,
    #[serde(default)]
    pub node_display_name: String,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    detected_model: String,
    settings: GlobalSettings,
    bind_addr: String,
    apps_dir: String,
    network_exists: bool,
    saved: bool,
}

pub async fn page(
    State(state): State<AppState>,
    Query(query): Query<SettingsQuery>,
) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let mut telemetry = state.telemetry.snapshot(connected);
    let detected_model = telemetry.machine_model.clone();
    if !settings.node_display_name.trim().is_empty() {
        telemetry.machine_model = settings.node_display_name.trim().to_string();
    }
    let network_exists = if connected {
        state.docker.network_exists(&settings.proxy_network).await
    } else {
        false
    };

    render_template(SettingsTemplate {
        active_nav: "settings".into(),
        sidebar_projects,
        telemetry,
        detected_model,
        settings,
        bind_addr: state.config.bind_addr.clone(),
        apps_dir: state.config.apps_dir.display().to_string(),
        network_exists,
        saved: query.saved.is_some(),
    })
}

pub async fn save(
    State(state): State<AppState>,
    Form(form): Form<SettingsForm>,
) -> AppResult<impl IntoResponse> {
    let domain = form.base_domain.trim().to_ascii_lowercase();
    validate_base_domain(&domain)?;

    let registry_host = if form.registry_host.trim().is_empty() {
        "ghcr.io".to_string()
    } else {
        let r = form.registry_host.trim().to_ascii_lowercase();
        if r.contains(' ') || r.contains('/') {
            return Err(AppError::Validation(
                "Registry host must be a hostname only (e.g. ghcr.io or docker.io)".into(),
            ));
        }
        r
    };

    let proxy_network = if form.proxy_network.trim().is_empty() {
        "proxy".to_string()
    } else {
        let n = form.proxy_network.trim().to_string();
        validate_service_name(&n)?;
        n
    };

    let traefik_entrypoint = if form.traefik_entrypoint.trim().is_empty() {
        "web".to_string()
    } else {
        let ep = form.traefik_entrypoint.trim().to_string();
        validate_service_name(&ep)?;
        ep
    };

    let panel_url = form.panel_tailscale_url.trim().trim_end_matches('/').to_string();
    let node_name = form.node_display_name.trim().to_string();

    let now = Utc::now().to_rfc3339();
    upsert_setting(&state, "base_domain", &domain, &now).await?;
    upsert_setting(&state, "registry_host", &registry_host, &now).await?;
    upsert_setting(&state, "ghcr_username", form.ghcr_username.trim(), &now).await?;
    upsert_setting(&state, "proxy_network", &proxy_network, &now).await?;
    upsert_setting(&state, "traefik_entrypoint", &traefik_entrypoint, &now).await?;
    upsert_setting(&state, "panel_tailscale_url", &panel_url, &now).await?;
    upsert_setting(&state, "node_display_name", &node_name, &now).await?;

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
        &format!(
            "Updated domain (*.{}), registry ({}), network ({})",
            domain, registry_host, proxy_network
        ),
        "ok",
    )
    .await;

    Ok(Redirect::to("/settings?saved=1"))
}

/// POST /settings/test-ghcr — verifies saved registry credentials with `docker login <registry_host>`
pub async fn test_ghcr(State(state): State<AppState>) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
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
            r#"<div class="rounded-[3px] border border-amber-300 border-l-[3px] border-l-amber-600 bg-amber-50 px-3.5 py-2.5 text-xs text-amber-900">Save both a Registry Username and Access Token first, then click Test Registry Login.</div>"#.to_string(),
        ));
    }

    match state
        .docker
        .registry_login(&settings.registry_host, username.trim(), token.trim())
        .await
    {
        Ok(_) => Ok(Html(format!(
            r#"<div class="flex items-center gap-2 rounded-[3px] border border-emerald-300 border-l-[3px] border-l-emerald-600 bg-emerald-50 px-3.5 py-2.5 text-xs text-emerald-900"><svg class="h-4 w-4 shrink-0 text-emerald-600" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path class="check-draw" d="M5 13l4 4L19 7"/></svg><span>Login to <strong>{}</strong> succeeded! Private image pulls are ready.</span></div>"#,
            escape_html(&settings.registry_host)
        ))),
        Err(err) => Ok(Html(format!(
            r#"<div class="rounded-[3px] border border-red-300 border-l-[3px] border-l-red-600 bg-red-50 px-3.5 py-2.5 text-xs text-red-900"><strong>Registry login failed:</strong> {}</div>"#,
            escape_html(&err.to_string())
        ))),
    }
}

/// POST /settings/create-network — creates the configured external Docker proxy network in 1 click
pub async fn create_network(State(state): State<AppState>) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let net = &settings.proxy_network;
    if state.docker.network_exists(net).await {
        return Ok(Html(format!(
            r#"<div class="rounded-[3px] border border-emerald-300 border-l-[3px] border-l-emerald-600 bg-emerald-50 px-3 py-2 text-xs text-emerald-900">Docker network <code>{}</code> already exists.</div>"#,
            escape_html(net)
        )));
    }
    match state.docker.create_network(net).await {
        Ok(()) => {
            record_activity(
                &state.pool,
                "",
                "settings_save",
                "panel",
                &format!("Created external Docker network '{}'", net),
                "ok",
            )
            .await;
            Ok(Html(format!(
                r#"<div class="rounded-[3px] border border-emerald-300 border-l-[3px] border-l-emerald-600 bg-emerald-50 px-3 py-2 text-xs text-emerald-900">Created external Docker network <code>{}</code> successfully.</div>"#,
                escape_html(net)
            )))
        }
        Err(err) => Ok(Html(format!(
            r#"<div class="rounded-[3px] border border-red-300 border-l-[3px] border-l-red-600 bg-red-50 px-3 py-2 text-xs text-red-900">Failed to create network: {}</div>"#,
            escape_html(&err.to_string())
        ))),
    }
}

/// POST /settings/preflight — runs live infrastructure checks (Docker, network, apps dir, registry)
pub async fn preflight(State(state): State<AppState>) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let docker_ok = state.docker.is_connected().await;
    let net_ok = if docker_ok {
        state.docker.network_exists(&settings.proxy_network).await
    } else {
        false
    };
    let apps_ok = std::fs::create_dir_all(&state.config.apps_dir).is_ok();

    let badge = |ok: bool, yes: &str, no: &str| {
        if ok {
            format!(r#"<span class="ledger-tag ledger-tag-emerald">{}</span>"#, yes)
        } else {
            format!(r#"<span class="ledger-tag ledger-tag-crimson">{}</span>"#, no)
        }
    };

    let html = format!(
        r#"<div class="surface-well p-3 space-y-2 font-mono text-xs">
          <div class="flex items-center justify-between gap-2"><span>Docker Engine (/var/run/docker.sock)</span>{}</div>
          <div class="flex items-center justify-between gap-2 border-t border-zinc-300/60 pt-2"><span>External Network ({})</span>{}</div>
          <div class="flex items-center justify-between gap-2 border-t border-zinc-300/60 pt-2"><span>Apps Directory ({})</span>{}</div>
          <div class="flex items-center justify-between gap-2 border-t border-zinc-300/60 pt-2"><span>Registry Auth ({})</span>{}</div>
        </div>"#,
        badge(docker_ok, "Connected", "Offline"),
        escape_html(&settings.proxy_network),
        badge(net_ok, "Ready", "Missing"),
        escape_html(&state.config.apps_dir.display().to_string()),
        badge(apps_ok, "Writable", "Not Writable"),
        escape_html(&settings.registry_host),
        if settings.ghcr_token_set {
            r#"<span class="ledger-tag ledger-tag-emerald">Token Stored</span>"#
        } else {
            r#"<span class="ledger-tag ledger-tag-slate">Public Only</span>"#
        }
    );

    Ok(Html(html))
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

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
