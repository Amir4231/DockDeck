use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path, State, WebSocketUpgrade};
use axum::response::Response;
use bollard::exec::StartExecResults;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::state::AppState;

#[derive(Deserialize)]
struct ResizeMsg {
    #[serde(rename = "type")]
    kind: String,
    cols: u16,
    rows: u16,
}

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

pub async fn ws_terminal(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> AppResult<Response> {
    validate_container_id(&id)?;
    let short: String = id.chars().take(12).collect();
    record_activity(
        &state.pool,
        "",
        "terminal_open",
        "panel",
        &format!("Opened interactive shell on container {}", short),
        "ok",
    )
    .await;

    Ok(ws.on_upgrade(move |socket| handle_socket(state, id, socket)))
}

async fn handle_socket(state: AppState, container_id: String, mut socket: WebSocket) {
    let exec_res = state.docker.exec_terminal(&container_id).await;
    let (exec_id, started) = match exec_res {
        Ok(res) => res,
        Err(e) => {
            let _ = socket
                .send(Message::Text(
                    format!("\r\n\x1b[31m[DockDeck] Failed to attach shell: {}\x1b[0m\r\n", e)
                        .into(),
                ))
                .await;
            let _ = socket.close().await;
            return;
        }
    };

    let StartExecResults::Attached {
        mut output,
        mut input,
    } = started
    else {
        let _ = socket
            .send(Message::Text(
                "\r\n\x1b[31m[DockDeck] Exec session detached unexpectedly\x1b[0m\r\n".into(),
            ))
            .await;
        let _ = socket.close().await;
        return;
    };

    let (mut ws_tx, mut ws_rx) = socket.split();

    let mut out_task = tokio::spawn(async move {
        while let Some(item) = output.next().await {
            match item {
                Ok(log) => {
                    let bytes = log.into_bytes();
                    let text = String::from_utf8_lossy(&bytes).to_string();
                    if ws_tx.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = ws_tx.close().await;
    });

    let docker_clone = state.docker.clone();
    let exec_id_clone = exec_id.clone();
    let mut in_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            match msg {
                Message::Text(txt) => {
                    let s: &str = &txt;
                    if s.starts_with('{') {
                        if let Ok(resize) = serde_json::from_str::<ResizeMsg>(s) {
                            if resize.kind == "resize" {
                                let _ = docker_clone
                                    .resize_exec(&exec_id_clone, resize.cols, resize.rows)
                                    .await;
                                continue;
                            }
                        }
                    }
                    if input.write_all(s.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = input.flush().await;
                }
                Message::Binary(bin) => {
                    if input.write_all(&bin).await.is_err() {
                        break;
                    }
                    let _ = input.flush().await;
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut out_task => { in_task.abort(); }
        _ = &mut in_task => { out_task.abort(); }
    }
}
