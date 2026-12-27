use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::services::github::get_setting;
use crate::services::storage_watcher::{
    AGENT_TOKEN_HASH_KEY, ProtectionReason, verify_agent_token,
};
use crate::state::AppState;

pub fn agent_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/api/agent/v1/storage", get(storage_overview))
        .route(
            "/api/agent/v1/storage/containers/{name_or_id}",
            get(storage_container_detail),
        )
        .route("/api/agent/v1/storage/incidents", get(storage_incidents))
        .route(
            "/api/agent/v1/containers/{name_or_id}/logs",
            get(container_logs),
        )
        .route(
            "/api/agent/v1/containers/{name_or_id}/stop",
            post(stop_container),
        )
        .route(
            "/api/agent/v1/containers/{name_or_id}/restart",
            post(restart_container),
        )
        .route("/api/agent/v1/traffic", get(traffic_overview))
        .route("/api/agent/v1/traffic/incidents", get(traffic_incidents))
        .route("/api/agent/v1/traffic/bans", post(agent_create_ban))
        .route("/api/agent/v1/traffic/bans/{ip}", delete(agent_lift_ban))
        .layer(middleware::from_fn_with_state(state, require_agent_token))
}

/// Mandatory Bearer-token auth for `/api/agent/v1/*`.
/// Enforced even when the panel's human login gate (`auth_enabled`) is disabled.
pub async fn require_agent_token(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let expected_hash = match get_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY).await {
        Ok(Some(h)) if !h.trim().is_empty() => h,
        _ => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({
                    "error": "No Agent API token is configured. Generate one in Settings > Hermes Agent & Telegram Alerts.",
                    "code": 503
                })),
            )
                .into_response();
        }
    };

    let client_ip = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
        .to_string();

    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let presented = auth_header
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.strip_prefix("bearer "))
        .unwrap_or("");

    if !verify_agent_token(presented, expected_hash.trim()) {
        if !state.rate_limiter.check_and_record(
            &format!("agent_bad_auth_{}", client_ip),
            20,
            Duration::from_secs(60),
        ) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({
                    "error": "Too many invalid Agent API token attempts",
                    "code": 429
                })),
            )
                .into_response();
        }
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "Invalid or missing Agent API Bearer token",
                "code": 401
            })),
        )
            .into_response();
    }

    if !state
        .rate_limiter
        .check_and_record("hermes_agent_api", 60, Duration::from_secs(60))
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "error": "Agent API rate limit exceeded (60 req/min)",
                "code": 429
            })),
        )
            .into_response();
    }

    next.run(req).await
}

fn check_protected_stop_response(name: &str, reason: Option<ProtectionReason>) -> Response {
    let label = reason.map(|r| r.label()).unwrap_or("Protected");
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({
            "error": format!("Container '{}' is {} and cannot be stopped or restarted via the Agent API.", name, label),
            "protected": true,
            "reason": label,
            "code": 403
        })),
    )
        .into_response()
}

async fn storage_overview(State(state): State<AppState>) -> AppResult<Json<serde_json::Value>> {
    let ov = state.storage_watcher.build_overview().await;
    Ok(Json(serde_json::to_value(ov).unwrap_or_default()))
}

#[derive(Debug, Deserialize, Default)]
struct HoursQuery {
    #[serde(default = "default_hours")]
    hours: i64,
}

fn default_hours() -> i64 {
    24
}

async fn storage_container_detail(
    State(state): State<AppState>,
    Path(name_or_id): Path<String>,
    Query(query): Query<HoursQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let detail = state
        .storage_watcher
        .get_container_detail(&name_or_id, query.hours)
        .await?;
    Ok(Json(serde_json::to_value(detail).unwrap_or_default()))
}

#[derive(Debug, Deserialize, Default)]
struct IncidentsQuery {
    status: Option<String>,
}

async fn storage_incidents(
    State(state): State<AppState>,
    Query(query): Query<IncidentsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let incidents = state
        .storage_watcher
        .list_incidents(query.status.as_deref())
        .await;
    Ok(Json(serde_json::json!({ "incidents": incidents })))
}

#[derive(Debug, Deserialize, Default)]
struct LogsQuery {
    #[serde(default = "default_tail")]
    tail: usize,
}

fn default_tail() -> usize {
    120
}

async fn container_logs(
    State(state): State<AppState>,
    Path(name_or_id): Path<String>,
    Query(query): Query<LogsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let tail = query.tail.clamp(1, 500);
    let (cid, name, _prot) = state
        .storage_watcher
        .is_container_protected_live(&name_or_id)
        .await?;
    let lines = state.docker.tail_container_logs(&cid, tail).await;
    Ok(Json(serde_json::json!({
        "container_name": name,
        "container_id": cid,
        "tail": tail,
        "lines": lines
    })))
}

async fn stop_container(
    State(state): State<AppState>,
    Path(name_or_id): Path<String>,
) -> Response {
    let (cid, name, prot) = match state
        .storage_watcher
        .is_container_protected_live(&name_or_id)
        .await
    {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    if prot.is_some() {
        return check_protected_stop_response(&name, prot);
    }
    if let Err(e) = state.docker.stop_container(&cid).await {
        return AppError::BadGateway(e.to_string()).into_response();
    }
    record_activity(
        &state.pool,
        "",
        "agent_stop",
        "hermes-agent",
        &format!("Hermes Agent stopped container '{}'", name),
        "warn",
    )
    .await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "action": "stopped",
            "container_name": name,
            "container_id": cid
        })),
    )
        .into_response()
}

async fn traffic_overview(State(state): State<AppState>) -> AppResult<Json<serde_json::Value>> {
    let ov = state.traffic_watcher.build_overview().await;
    Ok(Json(serde_json::to_value(ov).unwrap_or_default()))
}

async fn traffic_incidents(
    State(state): State<AppState>,
    Query(query): Query<IncidentsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let incidents = state
        .traffic_watcher
        .list_incidents(query.status.as_deref())
        .await;
    Ok(Json(serde_json::json!({ "incidents": incidents })))
}

async fn agent_create_ban(
    State(state): State<AppState>,
    Json(payload): Json<crate::services::traffic_watcher::CreateBanPayload>,
) -> Response {
    match state
        .traffic_watcher
        .create_ban(
            &payload.ip,
            if payload.reason.trim().is_empty() {
                "Manual ban by Hermes Agent"
            } else {
                &payload.reason
            },
            "hermes_agent",
            &payload.project_slug,
            payload.duration_mins,
            0,
            "hermes-agent",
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

async fn agent_lift_ban(
    State(state): State<AppState>,
    Path(ip): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    state.traffic_watcher.lift_ban(&ip, "hermes-agent").await?;
    Ok(Json(serde_json::json!({ "ok": true, "ip": ip })))
}

async fn restart_container(
    State(state): State<AppState>,
    Path(name_or_id): Path<String>,
) -> Response {
    let (cid, name, prot) = match state
        .storage_watcher
        .is_container_protected_live(&name_or_id)
        .await
    {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    if prot.is_some() {
        return check_protected_stop_response(&name, prot);
    }
    if let Err(e) = state.docker.restart_container(&cid).await {
        return AppError::BadGateway(e.to_string()).into_response();
    }
    let _ = state.storage_watcher.grant_grace_window(&name, 5).await;
    record_activity(
        &state.pool,
        "",
        "agent_restart",
        "hermes-agent",
        &format!("Hermes Agent restarted container '{}' (5m grace window)", name),
        "ok",
    )
    .await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "action": "restarted",
            "grace_window_minutes": 5,
            "container_name": name,
            "container_id": cid
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, header};
    use tower::ServiceExt;

    use crate::config::AppConfig;
    use crate::services::github::upsert_setting;
    use crate::services::storage_watcher::{AGENT_TOKEN_HASH_KEY, generate_agent_token};

    async fn test_state() -> AppState {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        let cfg = AppConfig {
            bind_addr: "127.0.0.1:0".into(),
            database_url: "sqlite::memory:".into(),
            master_key: [7u8; 32],
            apps_dir: std::env::temp_dir().join("dockdeck-agent-test"),
            default_base_domain: "localhost".into(),
            panel_tailscale_url: "http://127.0.0.1:3000".into(),
            public_url: None,
            update_repo: "Amir4231/DockDeck".into(),
            github_client_id: None,
            github_client_secret: None,
        };
        AppState::new(cfg, pool)
    }

    #[tokio::test]
    async fn test_agent_api_returns_503_when_no_token_configured() {
        let state = test_state().await;
        let app = crate::routes::build_router(state);
        let req = Request::builder()
            .uri("/api/agent/v1/storage")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn test_agent_api_returns_401_on_missing_or_wrong_bearer_token_even_when_panel_auth_disabled() {
        let state = test_state().await;
        let (_raw, hash, _) = generate_agent_token();
        upsert_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY, &hash)
            .await
            .unwrap();

        let app = crate::routes::build_router(state);
        let req_missing = Request::builder()
            .uri("/api/agent/v1/storage")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.clone().oneshot(req_missing).await.unwrap().status(), StatusCode::UNAUTHORIZED);

        let req_bad = Request::builder()
            .uri("/api/agent/v1/storage")
            .header(header::AUTHORIZATION, "Bearer dd_ag_wrongtoken")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(req_bad).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_agent_api_rejects_access_to_admin_routes() {
        let state = test_state().await;
        let (raw, hash, _) = generate_agent_token();
        upsert_setting(&state.pool, &state.crypto, "auth_enabled", "true")
            .await
            .unwrap();
        upsert_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY, &hash)
            .await
            .unwrap();

        let app = crate::routes::build_router(state);
        let req = Request::builder()
            .uri("/api/v1/settings")
            .header(header::AUTHORIZATION, format!("Bearer {}", raw))
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_agent_api_bad_auth_does_not_exhaust_valid_token_bucket() {
        let state = test_state().await;
        let (raw, hash, _) = generate_agent_token();
        upsert_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY, &hash)
            .await
            .unwrap();

        let app = crate::routes::build_router(state);
        for _ in 0..65 {
            let req = Request::builder()
                .uri("/api/agent/v1/storage")
                .header(header::AUTHORIZATION, "Bearer dd_ag_bad")
                .body(Body::empty())
                .unwrap();
            let status = app.clone().oneshot(req).await.unwrap().status();
            assert!(status == StatusCode::UNAUTHORIZED || status == StatusCode::TOO_MANY_REQUESTS);
        }

        let valid_req = Request::builder()
            .uri("/api/agent/v1/storage")
            .header(header::AUTHORIZATION, format!("Bearer {}", raw))
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(valid_req).await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_agent_api_blocks_stop_on_protected_container_with_403() {
        let resp = check_protected_stop_response(
            "dockdeck",
            Some(ProtectionReason::System),
        );
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn test_agent_traffic_bans_reject_protected_and_allow_public_lifecycle() {
        let state = test_state().await;
        let (raw, hash, _) = generate_agent_token();
        upsert_setting(&state.pool, &state.crypto, AGENT_TOKEN_HASH_KEY, &hash)
            .await
            .unwrap();
        // Seed allowlist entry
        state
            .traffic_watcher
            .add_allowlist("198.51.100.77", "office")
            .await
            .unwrap();

        let app = crate::routes::build_router(state);

        // Protected / Tailscale / allowlisted IPs must return 403
        for bad_ip in ["127.0.0.1", "100.64.0.5", "198.51.100.77"] {
            let req = Request::builder()
                .method("POST")
                .uri("/api/agent/v1/traffic/bans")
                .header(header::AUTHORIZATION, format!("Bearer {}", raw))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(r#"{{"ip":"{}","reason":"test"}}"#, bad_ip)))
                .unwrap();
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::FORBIDDEN,
                "expected 403 for {}",
                bad_ip
            );
        }

        // Valid RFC 5737 public IP ban + unban
        let ban_req = Request::builder()
            .method("POST")
            .uri("/api/agent/v1/traffic/bans")
            .header(header::AUTHORIZATION, format!("Bearer {}", raw))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"ip":"203.0.113.42","reason":"flood","duration_mins":15}"#))
            .unwrap();
        assert_eq!(app.clone().oneshot(ban_req).await.unwrap().status(), StatusCode::OK);

        let unban_req = Request::builder()
            .method("DELETE")
            .uri("/api/agent/v1/traffic/bans/203.0.113.42")
            .header(header::AUTHORIZATION, format!("Bearer {}", raw))
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(unban_req).await.unwrap().status(), StatusCode::OK);
    }
}
