use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::routes::load_global_settings;
use crate::services::activity::record_activity;
use crate::services::github::{get_setting, upsert_setting};
use crate::services::storage_watcher::{
    AGENT_TOKEN_CREATED_KEY, AGENT_TOKEN_HASH_KEY, AGENT_TOKEN_PREFIX_KEY,
    ALERT_WEBHOOK_ENABLED_KEY, ALERT_WEBHOOK_SECRET_KEY, ALERT_WEBHOOK_URL_KEY,
    ContainerStorageDetail, StorageOverviewResponse, StoragePolicyRow, StorageWatcherConfig,
    UpdatePolicyPayload, WebhookDeliveryResult, build_agent_api_guide, build_hermes_config_snippet,
    generate_agent_token, validate_webhook_url,
};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct HistoryQuery {
    #[serde(default = "default_hours")]
    pub hours: i64,
}

fn default_hours() -> i64 {
    24
}

pub async fn get_overview(State(state): State<AppState>) -> AppResult<Json<StorageOverviewResponse>> {
    Ok(Json(state.storage_watcher.build_overview().await))
}

pub async fn scan_now(State(state): State<AppState>) -> AppResult<Json<StorageOverviewResponse>> {
    if !state
        .rate_limiter
        .check_and_record("storage_scan_now", 4, std::time::Duration::from_secs(60))
    {
        return Err(AppError::TooManyRequests(
            "Storage scan ran recently — please wait a few seconds before scanning again.".into(),
        ));
    }
    let overview = state.storage_watcher.run_scan(true).await?;
    Ok(Json(overview))
}

pub async fn update_config(
    State(state): State<AppState>,
    Json(payload): Json<StorageWatcherConfig>,
) -> AppResult<Json<StorageWatcherConfig>> {
    let saved = state.storage_watcher.save_config(&payload).await?;
    record_activity(
        &state.pool,
        "storage",
        "storage_policy_update",
        "panel",
        &format!(
            "Updated Storage Watcher config (enabled={}, auto_stop={}, emergency={}%, burst={} MB/min)",
            saved.enabled,
            saved.auto_stop_global_enabled,
            saved.default_emergency_stop_percent,
            saved.default_burst_mb_per_min
        ),
        "ok",
    )
    .await;
    Ok(Json(saved))
}

pub async fn update_policy(
    State(state): State<AppState>,
    Path(container_name): Path<String>,
    Json(payload): Json<UpdatePolicyPayload>,
) -> AppResult<Json<StoragePolicyRow>> {
    let saved = state
        .storage_watcher
        .upsert_policy(&container_name, payload)
        .await?;
    Ok(Json(saved))
}

pub async fn get_container_history(
    State(state): State<AppState>,
    Path(container_name): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> AppResult<Json<ContainerStorageDetail>> {
    let detail = state
        .storage_watcher
        .get_container_detail(&container_name, query.hours)
        .await?;
    Ok(Json(detail))
}

pub async fn acknowledge_incident(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<serde_json::Value>> {
    state.storage_watcher.acknowledge_incident(id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn resolve_incident(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<serde_json::Value>> {
    state.storage_watcher.resolve_incident(id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Debug, Serialize)]
pub struct AlertSettingsResponse {
    pub webhook_enabled: bool,
    pub webhook_url: String,
    pub webhook_secret_set: bool,
    pub agent_token_configured: bool,
    pub agent_token_prefix: String,
    pub agent_token_created_at: String,
    pub hermes_config_snippet: String,
    pub agent_api_guide: String,
}

#[derive(Debug, Deserialize)]
pub struct SaveAlertSettingsPayload {
    pub webhook_enabled: bool,
    #[serde(default)]
    pub webhook_url: String,
    #[serde(default)]
    pub webhook_secret: String,
    #[serde(default)]
    pub clear_secret: bool,
}

#[derive(Debug, Serialize)]
pub struct AgentTokenRotateResponse {
    pub raw_token: String,
    pub prefix: String,
    pub created_at: String,
}

pub async fn get_alert_settings(
    State(state): State<AppState>,
) -> AppResult<Json<AlertSettingsResponse>> {
    let (enabled, url, secret) = state.storage_watcher.load_webhook_settings().await;
    let hash = get_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let prefix = get_setting(&state.pool, &state.crypto, AGENT_TOKEN_PREFIX_KEY)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let created_at = get_setting(&state.pool, &state.crypto, AGENT_TOKEN_CREATED_KEY)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    let global = load_global_settings(&state).await?;
    let panel_base = state
        .config
        .public_url
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&global.panel_tailscale_url);

    Ok(Json(AlertSettingsResponse {
        webhook_enabled: enabled,
        webhook_url: url.clone(),
        webhook_secret_set: !secret.trim().is_empty(),
        agent_token_configured: !hash.trim().is_empty(),
        agent_token_prefix: prefix,
        agent_token_created_at: created_at,
        hermes_config_snippet: build_hermes_config_snippet(&url),
        agent_api_guide: build_agent_api_guide(panel_base),
    }))
}

pub async fn save_alert_settings(
    State(state): State<AppState>,
    Json(payload): Json<SaveAlertSettingsPayload>,
) -> AppResult<Json<AlertSettingsResponse>> {
    let trimmed_url = payload.webhook_url.trim();
    if !trimmed_url.is_empty() {
        validate_webhook_url(trimmed_url)?;
    } else if payload.webhook_enabled {
        return Err(AppError::Validation(
            "Provide a webhook URL before enabling alert webhooks".into(),
        ));
    }

    upsert_setting(
        &state.pool,
        &state.crypto,
        ALERT_WEBHOOK_ENABLED_KEY,
        if payload.webhook_enabled { "true" } else { "false" },
    )
    .await?;
    upsert_setting(
        &state.pool,
        &state.crypto,
        ALERT_WEBHOOK_URL_KEY,
        trimmed_url,
    )
    .await?;

    if payload.clear_secret {
        sqlx::query("DELETE FROM settings WHERE key = ?1")
            .bind(ALERT_WEBHOOK_SECRET_KEY)
            .execute(&state.pool)
            .await?;
    } else if !payload.webhook_secret.trim().is_empty() {
        upsert_setting(
            &state.pool,
            &state.crypto,
            ALERT_WEBHOOK_SECRET_KEY,
            payload.webhook_secret.trim(),
        )
        .await?;
    }

    record_activity(
        &state.pool,
        "storage",
        "settings_save",
        "panel",
        &format!(
            "Updated alert webhook settings (enabled={})",
            payload.webhook_enabled
        ),
        "ok",
    )
    .await;

    get_alert_settings(State(state)).await
}

pub async fn test_alert_webhook(
    State(state): State<AppState>,
) -> AppResult<Json<WebhookDeliveryResult>> {
    Ok(Json(state.storage_watcher.send_test_webhook().await?))
}

pub async fn rotate_agent_token(
    State(state): State<AppState>,
) -> AppResult<Json<AgentTokenRotateResponse>> {
    let (raw, hash, prefix) = generate_agent_token();
    let created_at = chrono::Utc::now().to_rfc3339();
    upsert_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY, &hash).await?;
    upsert_setting(&state.pool, &state.crypto, AGENT_TOKEN_PREFIX_KEY, &prefix).await?;
    upsert_setting(
        &state.pool,
        &state.crypto,
        AGENT_TOKEN_CREATED_KEY,
        &created_at,
    )
    .await?;

    record_activity(
        &state.pool,
        "storage",
        "agent_token_rotate",
        "panel",
        &format!("Generated/rotated Hermes Agent API token ({}...)", prefix),
        "ok",
    )
    .await;

    Ok(Json(AgentTokenRotateResponse {
        raw_token: raw,
        prefix,
        created_at,
    }))
}

pub async fn revoke_agent_token(
    State(state): State<AppState>,
) -> AppResult<Json<serde_json::Value>> {
    for key in [
        AGENT_TOKEN_HASH_KEY,
        AGENT_TOKEN_PREFIX_KEY,
        AGENT_TOKEN_CREATED_KEY,
    ] {
        sqlx::query("DELETE FROM settings WHERE key = ?1")
            .bind(key)
            .execute(&state.pool)
            .await?;
    }

    record_activity(
        &state.pool,
        "storage",
        "agent_token_revoke",
        "panel",
        "Revoked Hermes Agent API token",
        "warn",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}
