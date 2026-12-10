use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Sse;
use axum::response::sse::{Event, KeepAlive};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::models::{PROJECT_SELECT_COLS, Project};
use crate::services::crypto::{verify_bearer_token, verify_hmac_signature};
use crate::services::validation::validate_slug;
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct WebhookPayload {
    #[serde(default)]
    pub image_tag: String,
}

#[derive(Debug, Serialize)]
pub struct WebhookResponse {
    pub status: &'static str,
    pub slug: String,
    pub deployment_id: i64,
    pub image_tag: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct LogStreamQuery {
    pub container_id: Option<String>,
}

/// POST /api/hooks/deploy/{slug}
/// Verifies either `Authorization: Bearer <token>` or HMAC-SHA256 (`X-Hub-Signature-256` / `X-DockDeck-Signature`)
/// in constant time, then triggers an async deploy with the per-project lock.
pub async fn webhook_deploy(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<WebhookResponse>> {
    validate_slug(&slug)?;

    let sql = format!("SELECT {} FROM projects WHERE slug = ?1", PROJECT_SELECT_COLS);
    let project = sqlx::query_as::<_, Project>(&sql)
        .bind(&slug)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Project '{}' not found", slug)))?;

    let mut authorized = false;

    if let Some(auth_val) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        if let Some(token) = auth_val.strip_prefix("Bearer ").map(str::trim) {
            if verify_bearer_token(token, &project.webhook_secret_hash) {
                authorized = true;
            }
        }
    }

    if !authorized {
        let sig_header = headers
            .get("x-dockdeck-signature")
            .or_else(|| headers.get("x-hub-signature-256"))
            .and_then(|v| v.to_str().ok());

        if let Some(sig) = sig_header {
            if let Ok(secret) = state.crypto.decrypt(&project.webhook_token_encrypted) {
                if verify_hmac_signature(&secret, &body, sig) {
                    authorized = true;
                }
            }
        }
    }

    if !authorized {
        return Err(AppError::Unauthorized(
            "Invalid or missing deploy webhook token/signature".into(),
        ));
    }

    let payload: WebhookPayload = if body.is_empty() {
        WebhookPayload::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| AppError::Validation("Invalid JSON webhook payload".into()))?
    };

    let image_tag = if payload.image_tag.trim().is_empty() {
        "latest".to_string()
    } else {
        payload.image_tag.trim().to_string()
    };

    let deployment_id = state
        .deploy
        .trigger_deploy(project, image_tag.clone(), "webhook")
        .await?;

    Ok(Json(WebhookResponse {
        status: "accepted",
        slug,
        deployment_id,
        image_tag,
    }))
}

/// GET /api/projects/{slug}/logs/stream
pub async fn logs_stream(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<LogStreamQuery>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream_res = match validate_slug(&slug) {
        Ok(()) => {
            state
                .docker
                .stream_logs(&slug, query.container_id.as_deref())
                .await
        }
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

/// GET /api/deployments/{id}/stream
/// Streams live stage updates & logs of an active deployment (or replays saved logs if finished).
pub async fn deploy_logs_stream(
    State(state): State<AppState>,
    Path(deployment_id): Path<i64>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    if let Some(rx) = state.deploy.subscribe_logs(deployment_id) {
        // Also prepend any already-accumulated log lines so late subscribers don't miss earlier steps
        let existing_logs: Option<(String, String)> =
            sqlx::query_as("SELECT stage, logs FROM deployments WHERE id = ?1")
                .bind(deployment_id)
                .fetch_optional(&state.pool)
                .await
                .ok()
                .flatten();

        let mut initial_events: Vec<Result<Event, Infallible>> = Vec::new();
        if let Some((stage, logs)) = existing_logs {
            let stage_json = serde_json::json!({ "stage": stage }).to_string();
            initial_events.push(Ok(Event::default().event("stage").data(stage_json)));
            for line in logs.lines() {
                initial_events.push(Ok(Event::default().event("log").data(line.to_string())));
            }
        }

        let live_stream =
            tokio_stream::wrappers::BroadcastStream::new(rx).filter_map(|msg| async {
                match msg {
                    Ok(line) if line.starts_with("__DONE__:") => {
                        let st = line.trim_start_matches("__DONE__:").to_string();
                        Some(Ok(Event::default().event("done").data(st)))
                    }
                    Ok(line) if line.starts_with("__STAGE__:") => {
                        let payload = line.trim_start_matches("__STAGE__:").to_string();
                        Some(Ok(Event::default().event("stage").data(payload)))
                    }
                    Ok(line) => Some(Ok(Event::default().event("log").data(line))),
                    Err(_) => None,
                }
            });

        let combined = futures_util::stream::iter(initial_events).chain(live_stream);
        let boxed: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
            Box::pin(combined);
        return Sse::new(boxed).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(10))
                .text("keep-alive"),
        );
    }

    // Already finished: replay stored stage + logs and emit done
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT status, stage, logs FROM deployments WHERE id = ?1")
            .bind(deployment_id)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();

    let events: Vec<Result<Event, Infallible>> = match row {
        Some((status, stage, logs)) => {
            let mut v: Vec<Result<Event, Infallible>> = vec![Ok(Event::default()
                .event("stage")
                .data(serde_json::json!({ "stage": stage }).to_string()))];
            for l in logs.lines() {
                v.push(Ok(Event::default().event("log").data(l.to_string())));
            }
            v.push(Ok(Event::default().event("done").data(status)));
            v
        }
        None => vec![Ok(Event::default().event("done").data("not_found"))],
    };

    let boxed: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        Box::pin(futures_util::stream::iter(events));

    Sse::new(boxed).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(10))
            .text("keep-alive"),
    )
}
