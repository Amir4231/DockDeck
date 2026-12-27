use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::response::Sse;
use axum::response::sse::{Event, KeepAlive};
use futures_util::{Stream, StreamExt};

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::state::AppState;

fn validate_container_id(id: &str) -> AppResult<()> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Validation("Invalid container identifier".into()));
    }
    Ok(())
}

pub async fn start(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    state
        .docker
        .start_container(&id)
        .await
        .map_err(AppError::Internal)?;
    if let Ok((_cid, name, _)) = state.storage_watcher.is_container_protected_live(&id).await {
        let _ = state.storage_watcher.grant_grace_window(&name, 5).await;
    }
    let msg = format!("Started container {}", short);
    record_activity(&state.pool, "", "container_start", "panel", &msg, "ok").await;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub async fn stop(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    state
        .docker
        .stop_container(&id)
        .await
        .map_err(AppError::Internal)?;
    let msg = format!("Stopped container {}", short);
    record_activity(&state.pool, "", "container_stop", "panel", &msg, "ok").await;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub async fn restart(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    state
        .docker
        .restart_container(&id)
        .await
        .map_err(AppError::Internal)?;
    if let Ok((_cid, name, _)) = state.storage_watcher.is_container_protected_live(&id).await {
        let _ = state.storage_watcher.grant_grace_window(&name, 5).await;
    }
    let msg = format!("Restarted container {}", short);
    record_activity(&state.pool, "", "container_restart", "panel", &msg, "ok").await;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub async fn logs_stream(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream_res = match validate_container_id(&id) {
        Ok(()) => state.docker.stream_container_logs_by_id(&id).await,
        Err(e) => Err(anyhow::anyhow!(e.to_string())),
    };

    let event_stream: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        match stream_res {
            Ok(line_stream) => {
                Box::pin(line_stream.map(|line| Ok(Event::default().event("log").data(line))))
            }
            Err(err) => {
                let msg = format!("[DockDeck] {}", err);
                Box::pin(futures_util::stream::once(async move {
                    Ok(Event::default().event("status").data(msg))
                }))
            }
        };

    Sse::new(event_stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}
