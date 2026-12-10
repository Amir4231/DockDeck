use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::models::GlobalSettings;
use crate::routes::load_global_settings;
use crate::services::activity::record_activity;
use crate::services::github::{get_setting, upsert_setting};
use crate::services::validation::{validate_base_domain, validate_service_name};
use crate::state::AppState;

#[derive(Serialize)]
pub struct SettingsResponse {
    pub settings: GlobalSettings,
    pub detected_model: String,
    pub bind_addr: String,
    pub apps_dir: String,
    pub network_exists: bool,
}

#[derive(Deserialize)]
pub struct UpdateSettingsPayload {
    pub base_domain: String,
    #[serde(default)]
    pub registry_host: String,
    #[serde(default)]
    pub ghcr_username: String,
    #[serde(default)]
    pub ghcr_token: String,
    #[serde(default)]
    pub clear_ghcr_token: bool,
    #[serde(default)]
    pub proxy_network: String,
    #[serde(default)]
    pub traefik_entrypoint: String,
    #[serde(default)]
    pub panel_tailscale_url: String,
    #[serde(default)]
    pub node_display_name: String,
    #[serde(default)]
    pub github_oauth_client_id: String,
    #[serde(default)]
    pub github_oauth_client_secret: String,
}

pub async fn get_settings(State(state): State<AppState>) -> AppResult<Json<SettingsResponse>> {
    let settings = load_global_settings(&state).await?;
    let connected = state.docker.is_connected().await;
    let snap = state.telemetry.snapshot(connected);
    let network_exists = if connected {
        state.docker.network_exists(&settings.proxy_network).await
    } else {
        false
    };

    Ok(Json(SettingsResponse {
        settings,
        detected_model: snap.machine_model,
        bind_addr: state.config.bind_addr.clone(),
        apps_dir: state.config.apps_dir.display().to_string(),
        network_exists,
    }))
}

pub async fn save_settings(
    State(state): State<AppState>,
    Json(payload): Json<UpdateSettingsPayload>,
) -> AppResult<Json<SettingsResponse>> {
    let domain = payload.base_domain.trim().to_ascii_lowercase();
    validate_base_domain(&domain)?;

    let registry_host = if payload.registry_host.trim().is_empty() {
        "ghcr.io".to_string()
    } else {
        let r = payload.registry_host.trim().to_ascii_lowercase();
        if r.contains(' ') || r.contains('/') {
            return Err(AppError::Validation(
                "Registry host must be a hostname only (e.g. ghcr.io or docker.io)".into(),
            ));
        }
        r
    };

    let proxy_network = if payload.proxy_network.trim().is_empty() {
        "proxy".to_string()
    } else {
        let n = payload.proxy_network.trim().to_string();
        validate_service_name(&n)?;
        n
    };

    let traefik_entrypoint = if payload.traefik_entrypoint.trim().is_empty() {
        "web".to_string()
    } else {
        let ep = payload.traefik_entrypoint.trim().to_string();
        validate_service_name(&ep)?;
        ep
    };

    let panel_url = payload
        .panel_tailscale_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    let node_name = payload.node_display_name.trim().to_string();

    upsert_setting(&state.pool, &state.crypto, "base_domain", &domain)
        .await
        .map_err(AppError::Internal)?;
    upsert_setting(&state.pool, &state.crypto, "registry_host", &registry_host)
        .await
        .map_err(AppError::Internal)?;
    upsert_setting(
        &state.pool,
        &state.crypto,
        "ghcr_username",
        payload.ghcr_username.trim(),
    )
    .await
    .map_err(AppError::Internal)?;
    upsert_setting(&state.pool, &state.crypto, "proxy_network", &proxy_network)
        .await
        .map_err(AppError::Internal)?;
    upsert_setting(
        &state.pool,
        &state.crypto,
        "traefik_entrypoint",
        &traefik_entrypoint,
    )
    .await
    .map_err(AppError::Internal)?;
    upsert_setting(
        &state.pool,
        &state.crypto,
        "panel_tailscale_url",
        &panel_url,
    )
    .await
    .map_err(AppError::Internal)?;
    upsert_setting(&state.pool, &state.crypto, "node_display_name", &node_name)
        .await
        .map_err(AppError::Internal)?;

    if !payload.github_oauth_client_id.trim().is_empty() {
        upsert_setting(
            &state.pool,
            &state.crypto,
            "github_oauth_client_id",
            payload.github_oauth_client_id.trim(),
        )
        .await
        .map_err(AppError::Internal)?;
    }
    if !payload.github_oauth_client_secret.trim().is_empty() {
        upsert_setting(
            &state.pool,
            &state.crypto,
            "github_oauth_client_secret",
            payload.github_oauth_client_secret.trim(),
        )
        .await
        .map_err(AppError::Internal)?;
    }

    if payload.clear_ghcr_token {
        sqlx::query("DELETE FROM settings WHERE key = 'ghcr_token'")
            .execute(&state.pool)
            .await?;
    } else if !payload.ghcr_token.trim().is_empty() {
        upsert_setting(
            &state.pool,
            &state.crypto,
            "ghcr_token",
            payload.ghcr_token.trim(),
        )
        .await
        .map_err(AppError::Internal)?;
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

    get_settings(State(state)).await
}

pub async fn test_registry(State(state): State<AppState>) -> AppResult<Json<serde_json::Value>> {
    let settings = load_global_settings(&state).await?;
    let username = get_setting(&state.pool, &state.crypto, "ghcr_username")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let token = get_setting(&state.pool, &state.crypto, "ghcr_token")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    if username.trim().is_empty() || token.trim().is_empty() {
        return Ok(Json(serde_json::json!({
            "ok": false,
            "message": "Save both a registry username and token (or connect GitHub) first."
        })));
    }

    match state
        .docker
        .registry_login(&settings.registry_host, username.trim(), token.trim())
        .await
    {
        Ok(_) => Ok(Json(serde_json::json!({
            "ok": true,
            "message": format!("Login to {} succeeded! Private image pulls are ready.", settings.registry_host)
        }))),
        Err(err) => Ok(Json(serde_json::json!({
            "ok": false,
            "message": format!("Registry login failed: {}", err)
        }))),
    }
}

pub async fn create_network(State(state): State<AppState>) -> AppResult<Json<serde_json::Value>> {
    let settings = load_global_settings(&state).await?;
    let net = &settings.proxy_network;
    if state.docker.network_exists(net).await {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "message": format!("Docker network '{}' already exists.", net)
        })));
    }

    state
        .docker
        .create_network(net)
        .await
        .map_err(AppError::Internal)?;

    record_activity(
        &state.pool,
        "",
        "settings_save",
        "panel",
        &format!("Created external Docker network '{}'", net),
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": format!("Created external Docker network '{}'.", net)
    })))
}

#[derive(Serialize)]
pub struct PreflightCheck {
    pub label: String,
    pub ok: bool,
    pub status_label: String,
}

pub async fn preflight(State(state): State<AppState>) -> AppResult<Json<Vec<PreflightCheck>>> {
    let settings = load_global_settings(&state).await?;
    let docker_ok = state.docker.is_connected().await;
    let net_ok = if docker_ok {
        state.docker.network_exists(&settings.proxy_network).await
    } else {
        false
    };
    let apps_ok = std::fs::create_dir_all(&state.config.apps_dir).is_ok();

    Ok(Json(vec![
        PreflightCheck {
            label: "Docker Engine (/var/run/docker.sock)".into(),
            ok: docker_ok,
            status_label: if docker_ok { "Connected".into() } else { "Offline".into() },
        },
        PreflightCheck {
            label: format!("External Network ({})", settings.proxy_network),
            ok: net_ok,
            status_label: if net_ok { "Ready".into() } else { "Missing".into() },
        },
        PreflightCheck {
            label: format!("Apps Directory ({})", state.config.apps_dir.display()),
            ok: apps_ok,
            status_label: if apps_ok { "Writable".into() } else { "Not Writable".into() },
        },
        PreflightCheck {
            label: format!("GitHub / Registry ({})", settings.registry_host),
            ok: settings.ghcr_token_set || settings.github_connected,
            status_label: if settings.github_connected {
                format!("GitHub @{}", settings.github_username)
            } else if settings.ghcr_token_set {
                "Token Stored".into()
            } else {
                "Public Only".into()
            },
        },
    ]))
}
