use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::services::auth::{
    SESSION_COOKIE_NAME, create_session, delete_session, extract_session_cookie, hash_password,
    is_auth_enabled, validate_session, verify_password,
};
use crate::services::github::{get_setting, upsert_setting};
use crate::state::AppState;

#[derive(Serialize)]
pub struct AuthMeResponse {
    pub auth_enabled: bool,
    pub authenticated: bool,
    pub username: String,
    pub github_connected: bool,
    pub github_username: String,
}

#[derive(Deserialize)]
pub struct LoginPayload {
    pub username: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct AuthConfigPayload {
    pub auth_enabled: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
}

pub async fn me(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<AuthMeResponse>> {
    let enabled = is_auth_enabled(&state.pool, &state.crypto).await;
    let gh_user = get_setting(&state.pool, &state.crypto, "github_username")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let gh_token = get_setting(&state.pool, &state.crypto, "github_token")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    let cookie_header = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    let session_user = match extract_session_cookie(cookie_header) {
        Some(tok) => validate_session(&state.pool, &tok).await,
        None => None,
    };

    let configured_user = get_setting(&state.pool, &state.crypto, "auth_username")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin".to_string());

    Ok(Json(AuthMeResponse {
        auth_enabled: enabled,
        authenticated: !enabled || session_user.is_some(),
        username: session_user.unwrap_or(configured_user),
        github_connected: !gh_token.trim().is_empty(),
        github_username: gh_user,
    }))
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginPayload>,
) -> AppResult<Response> {
    let client_ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
        .to_string();

    if !state
        .rate_limiter
        .check_and_record(&format!("login_{}", client_ip), 5, Duration::from_secs(300))
    {
        return Err(AppError::TooManyRequests(
            "Too many login attempts. Please wait 5 minutes before trying again.".into(),
        ));
    }

    let expected_user = get_setting(&state.pool, &state.crypto, "auth_username")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin".to_string());

    let stored_hash = get_setting(&state.pool, &state.crypto, "auth_password_hash")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    if stored_hash.is_empty() {
        return Err(AppError::Unauthorized(
            "No panel password is configured yet".into(),
        ));
    }

    if payload.username.trim() != expected_user || !verify_password(&payload.password, &stored_hash)
    {
        return Err(AppError::Unauthorized("Invalid username or password".into()));
    }

    let token = create_session(&state.pool, &expected_user, "password").await?;
    let cookie = format!(
        "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
        SESSION_COOKIE_NAME,
        token,
        14 * 86_400
    );

    let mut resp = Json(serde_json::json!({
        "ok": true,
        "username": expected_user
    }))
    .into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    Ok(resp)
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let cookie_header = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    if let Some(tok) = extract_session_cookie(cookie_header) {
        delete_session(&state.pool, &tok).await;
    }

    let clear_cookie = format!(
        "{}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0",
        SESSION_COOKIE_NAME
    );
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    if let Ok(hv) = HeaderValue::from_str(&clear_cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

pub async fn update_config(
    State(state): State<AppState>,
    Json(payload): Json<AuthConfigPayload>,
) -> AppResult<Response> {
    let username = if payload.username.trim().is_empty() {
        get_setting(&state.pool, &state.crypto, "auth_username")
            .await
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "admin".to_string())
    } else {
        payload.username.trim().to_string()
    };

    let existing_hash = get_setting(&state.pool, &state.crypto, "auth_password_hash")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    if payload.auth_enabled && existing_hash.is_empty() && payload.password.trim().is_empty() {
        return Err(AppError::Validation(
            "Enter a password (at least 8 characters) before enabling the Login Gate".into(),
        ));
    }

    if !payload.password.trim().is_empty() {
        if payload.password.trim().len() < 8 {
            return Err(AppError::Validation(
                "Password must be at least 8 characters long".into(),
            ));
        }
        let hashed = hash_password(payload.password.trim())?;
        upsert_setting(&state.pool, &state.crypto, "auth_password_hash", &hashed).await?;
    }

    upsert_setting(&state.pool, &state.crypto, "auth_username", &username).await?;
    upsert_setting(
        &state.pool,
        &state.crypto,
        "auth_enabled",
        if payload.auth_enabled { "true" } else { "false" },
    )
    .await?;

    record_activity(
        &state.pool,
        "",
        "auth_update",
        "panel",
        &format!(
            "Panel Login Gate {} (user: {})",
            if payload.auth_enabled { "enabled" } else { "disabled" },
            username
        ),
        "ok",
    )
    .await;

    // Issue a fresh session cookie immediately when enabling auth so the current operator isn't locked out
    let mut resp = Json(serde_json::json!({
        "ok": true,
        "auth_enabled": payload.auth_enabled,
        "username": username
    }))
    .into_response();

    if payload.auth_enabled {
        if let Ok(token) = create_session(&state.pool, &username, "config").await {
            let cookie = format!(
                "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
                SESSION_COOKIE_NAME,
                token,
                14 * 86_400
            );
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, hv);
            }
        }
    }

    Ok(resp)
}

/// Middleware protecting `/api/v1/*` and live streams when `auth_enabled = true`.
/// Public exceptions: `/api/v1/auth/*` and `/api/hooks/deploy/*`.
pub async fn require_auth(
    State(state): State<AppState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let path = req.uri().path();
    let is_protected = path.starts_with("/api/v1/")
        || path.starts_with("/api/projects/")
        || path.starts_with("/api/deployments/")
        || path.starts_with("/api/containers/");

    if !is_protected || path.starts_with("/api/v1/auth/") || path == "/api/v1/health" {
        return next.run(req).await;
    }

    if !is_auth_enabled(&state.pool, &state.crypto).await {
        return next.run(req).await;
    }

    let cookie_header = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok());
    if let Some(tok) = extract_session_cookie(cookie_header) {
        if validate_session(&state.pool, &tok).await.is_some() {
            return next.run(req).await;
        }
    }

    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": "Authentication required",
            "code": 401
        })),
    )
        .into_response()
}
