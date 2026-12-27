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
    #[serde(default, rename = "ref")]
    pub git_ref: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub head_commit: Option<GitHubPushCommit>,
}

#[derive(Debug, Deserialize, Default)]
pub struct GitHubPushCommit {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub author: Option<GitHubPushAuthor>,
}

#[derive(Debug, Deserialize, Default)]
pub struct GitHubPushAuthor {
    #[serde(default)]
    pub name: String,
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
    if crate::services::migration_domain::is_migration_standby(&state.config.data_dir()) {
        return Err(AppError::ServiceUnavailable(
            "Server migrated to standby mode".to_string(),
        ));
    }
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

    let gh_event = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase());

    if gh_event.as_deref() == Some("ping") {
        return Ok(Json(WebhookResponse {
            status: "pong",
            slug,
            deployment_id: 0,
            image_tag: String::new(),
        }));
    }

    let payload: WebhookPayload = if body.is_empty() {
        WebhookPayload::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| AppError::Validation("Invalid JSON webhook payload".into()))?
    };

    if gh_event.as_deref() == Some("push") {
        let target_branch = if project.github_branch.trim().is_empty() {
            "main"
        } else {
            project.github_branch.trim()
        };
        let expected_ref = format!("refs/heads/{}", target_branch);
        if !payload.git_ref.is_empty() && payload.git_ref != expected_ref {
            return Ok(Json(WebhookResponse {
                status: "ignored",
                slug,
                deployment_id: 0,
                image_tag: String::new(),
            }));
        }

        if project.build_mode == "local_buildkit" && !project.github_owner.trim().is_empty() {
            let sha = payload.after.trim().to_string();
            let msg = payload
                .head_commit
                .as_ref()
                .map(|c| c.message.lines().next().unwrap_or("").to_string())
                .unwrap_or_default();
            let author = payload
                .head_commit
                .as_ref()
                .and_then(|c| c.author.as_ref())
                .map(|a| a.name.clone())
                .unwrap_or_default();

            if !sha.is_empty() {
                let _ = sqlx::query("UPDATE projects SET last_image_digest = ?1 WHERE id = ?2")
                    .bind(&sha)
                    .bind(project.id)
                    .execute(&state.pool)
                    .await;
            }

            let commit_override = if sha.is_empty() {
                None
            } else {
                Some((sha.clone(), msg, author))
            };
            let short_tag = if sha.len() >= 7 {
                format!("sha-{}", &sha[..7])
            } else {
                "latest".to_string()
            };
            let deployment_id = state
                .deploy
                .trigger_local_github_deploy(project, "github_webhook", commit_override)
                .await?;

            return Ok(Json(WebhookResponse {
                status: "accepted",
                slug,
                deployment_id,
                image_tag: short_tag,
            }));
        }

        return Ok(Json(WebhookResponse {
            status: "accepted_ci",
            slug,
            deployment_id: 0,
            image_tag: "latest".to_string(),
        }));
    }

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
    if let Some((stage, history, rx)) = state.deploy.subscribe_stream(deployment_id) {
        let mut initial_events: Vec<Result<Event, Infallible>> = Vec::with_capacity(history.len() + 1);
        let stage_json = serde_json::json!({ "stage": stage }).to_string();
        initial_events.push(Ok(Event::default().event("stage").data(stage_json)));
        for line in history {
            initial_events.push(Ok(Event::default().event("log").data(line)));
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
