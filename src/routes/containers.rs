use std::convert::Infallible;
use std::time::Duration;

use askama::Template;
use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive};
use axum::response::{Html, IntoResponse, Response, Sse};
use futures_util::{Stream, StreamExt};

use crate::error::{AppError, AppResult};
use crate::models::{HostTelemetry, SidebarProject};
use crate::routes::{load_sidebar_projects, render_template};
use crate::services::activity::record_activity;
use crate::state::AppState;

#[derive(Template)]
#[template(path = "container_logs.html")]
struct ContainerLogsTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    container_id: String,
    short_id: String,
}

#[derive(Template)]
#[template(path = "partials/toast.html")]
struct ToastTemplate {
    message: String,
    is_error: bool,
}

fn validate_container_id(id: &str) -> AppResult<()> {
    if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(AppError::Validation("Invalid container identifier".into()));
    }
    Ok(())
}

pub async fn start(State(state): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    let res = state.docker.start_container(&id).await;
    let (ok, msg) = match res {
        Ok(()) => (true, format!("Started container {}", short)),
        Err(e) => (false, format!("Failed to start {}: {}", short, e)),
    };
    record_activity(
        &state.pool,
        "",
        "container_start",
        "panel",
        &msg,
        if ok { "ok" } else { "error" },
    )
    .await;
    Ok(render_template(ToastTemplate { message: msg, is_error: !ok })?.into_response())
}

pub async fn stop(State(state): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    let res = state.docker.stop_container(&id).await;
    let (ok, msg) = match res {
        Ok(()) => (true, format!("Stopped container {}", short)),
        Err(e) => (false, format!("Failed to stop {}: {}", short, e)),
    };
    record_activity(
        &state.pool,
        "",
        "container_stop",
        "panel",
        &msg,
        if ok { "ok" } else { "error" },
    )
    .await;
    Ok(render_template(ToastTemplate { message: msg, is_error: !ok })?.into_response())
}

pub async fn restart(State(state): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    let res = state.docker.restart_container(&id).await;
    let (ok, msg) = match res {
        Ok(()) => (true, format!("Restarted container {}", short)),
        Err(e) => (false, format!("Failed to restart {}: {}", short, e)),
    };
    record_activity(
        &state.pool,
        "",
        "container_restart",
        "panel",
        &msg,
        if ok { "ok" } else { "error" },
    )
    .await;
    Ok(render_template(ToastTemplate { message: msg, is_error: !ok })?.into_response())
}

pub async fn logs_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Html<String>> {
    validate_container_id(&id)?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);
    let short_id: String = id.chars().take(12).collect();

    render_template(ContainerLogsTemplate {
        active_nav: "dashboard".into(),
        sidebar_projects,
        telemetry,
        container_id: id,
        short_id,
    })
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
            Ok(line_stream) => Box::pin(line_stream.map(|line| {
                Ok(Event::default().event("log").data(line))
            })),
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
