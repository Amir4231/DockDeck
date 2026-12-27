use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::error::AppResult;
use crate::services::activity::record_activity;
use crate::services::traffic_watcher::{
    AllowlistRow, CreateBanPayload, TrafficOverviewResponse, TrafficPolicyRow, TrafficSampleRow,
    TrafficWatcherConfig, UpdateTrafficPolicyPayload,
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

pub async fn get_overview(State(state): State<AppState>) -> AppResult<Json<TrafficOverviewResponse>> {
    Ok(Json(state.traffic_watcher.build_overview().await))
}

pub async fn update_config(
    State(state): State<AppState>,
    Json(payload): Json<TrafficWatcherConfig>,
) -> AppResult<Json<TrafficWatcherConfig>> {
    let saved = state.traffic_watcher.save_config(&payload).await?;
    record_activity(
        &state.pool,
        "traffic",
        "traffic_policy_update",
        "panel",
        &format!(
            "Updated Traffic Watcher config (enabled={}, auto_ban={}, threshold={} req/min, 429={} req/min)",
            saved.enabled,
            saved.auto_ban_enabled,
            saved.default_ip_ban_threshold_per_min,
            saved.default_ip_ban_429_threshold_per_min
        ),
        "ok",
    )
    .await;
    Ok(Json(saved))
}

pub async fn update_policy(
    State(state): State<AppState>,
    Path(project_slug): Path<String>,
    Json(payload): Json<UpdateTrafficPolicyPayload>,
) -> AppResult<Json<TrafficPolicyRow>> {
    let saved = state
        .traffic_watcher
        .upsert_policy(&project_slug, payload)
        .await?;
    Ok(Json(saved))
}

pub async fn create_ban(
    State(state): State<AppState>,
    Json(payload): Json<CreateBanPayload>,
) -> Response {
    match state
        .traffic_watcher
        .create_ban(
            &payload.ip,
            &payload.reason,
            "operator",
            &payload.project_slug,
            payload.duration_mins,
            0,
            "panel",
        )
        .await
    {
        Ok((row, _is_new)) => (StatusCode::OK, Json(row)).into_response(),
        Err((code, msg)) => {
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
            (
                status,
                Json(serde_json::json!({ "error": msg, "code": status.as_u16() })),
            )
                .into_response()
        }
    }
}

pub async fn lift_ban(
    State(state): State<AppState>,
    Path(ip): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    state.traffic_watcher.lift_ban(&ip, "panel").await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_allowlist(State(state): State<AppState>) -> AppResult<Json<Vec<AllowlistRow>>> {
    Ok(Json(state.traffic_watcher.list_allowlist().await))
}

#[derive(Debug, Deserialize)]
pub struct AddAllowlistPayload {
    pub cidr_or_ip: String,
    #[serde(default)]
    pub note: String,
}

pub async fn add_allowlist(
    State(state): State<AppState>,
    Json(payload): Json<AddAllowlistPayload>,
) -> AppResult<Json<AllowlistRow>> {
    let row = state
        .traffic_watcher
        .add_allowlist(&payload.cidr_or_ip, &payload.note)
        .await?;
    Ok(Json(row))
}

pub async fn remove_allowlist(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<serde_json::Value>> {
    state.traffic_watcher.remove_allowlist(id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn acknowledge_incident(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<serde_json::Value>> {
    state.traffic_watcher.acknowledge_incident(id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn resolve_incident(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<serde_json::Value>> {
    state.traffic_watcher.resolve_incident(id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn get_app_history(
    State(state): State<AppState>,
    Path(project_slug): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> AppResult<Json<Vec<TrafficSampleRow>>> {
    Ok(Json(
        state
            .traffic_watcher
            .get_app_history(&project_slug, query.hours)
            .await,
    ))
}
