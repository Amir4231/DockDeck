use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect};
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::routes::load_global_settings;
use crate::services::activity::record_activity;
use crate::services::github::{
    GitHubRepo, RepoInspection, get_setting, load_github_token, save_github_connection,
};
use crate::state::AppState;

#[derive(Serialize)]
pub struct GitHubStatusResponse {
    pub connected: bool,
    pub username: String,
    pub avatar_url: String,
    pub oauth_configured: bool,
    pub callback_url: String,
}

#[derive(Deserialize)]
pub struct ConnectTokenPayload {
    pub token: String,
}

#[derive(Deserialize, Default)]
pub struct RepoQuery {
    #[serde(default)]
    pub q: String,
}

#[derive(Deserialize, Default)]
pub struct InspectQuery {
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub root_dir: String,
}

#[derive(Deserialize)]
pub struct OAuthCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

async fn resolve_oauth_creds(state: &AppState) -> (Option<String>, Option<String>, String) {
    let settings = load_global_settings(state).await.ok();
    let db_cid = get_setting(&state.pool, &state.crypto, "github_oauth_client_id")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());
    let db_secret = get_setting(&state.pool, &state.crypto, "github_oauth_client_secret")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());

    let cid = db_cid.or_else(|| state.config.github_client_id.clone());
    let secret = db_secret.or_else(|| state.config.github_client_secret.clone());

    let callback = settings
        .map(|s| s.github_oauth_callback_url)
        .unwrap_or_else(|| {
            format!(
                "{}/api/v1/github/oauth/callback",
                state
                    .config
                    .public_url
                    .as_deref()
                    .unwrap_or(&state.config.panel_tailscale_url)
                    .trim_end_matches('/')
            )
        });

    (cid, secret, callback)
}

pub async fn status(State(state): State<AppState>) -> AppResult<Json<GitHubStatusResponse>> {
    let settings = load_global_settings(&state).await?;
    Ok(Json(GitHubStatusResponse {
        connected: settings.github_connected,
        username: settings.github_username,
        avatar_url: settings.github_avatar_url,
        oauth_configured: settings.github_oauth_configured,
        callback_url: settings.github_oauth_callback_url,
    }))
}

pub async fn connect_token(
    State(state): State<AppState>,
    Json(payload): Json<ConnectTokenPayload>,
) -> AppResult<Json<GitHubStatusResponse>> {
    let token = payload.token.trim();
    if token.len() < 12 {
        return Err(AppError::Validation(
            "Enter a valid GitHub Personal Access Token".into(),
        ));
    }

    let user = state
        .github
        .get_user(token)
        .await
        .map_err(|e| AppError::BadGateway(format!("GitHub token verification failed: {}", e)))?;

    save_github_connection(&state.pool, &state.crypto, token, &user)
        .await
        .map_err(AppError::Internal)?;

    record_activity(
        &state.pool,
        "",
        "github_connect",
        "panel",
        &format!("Connected GitHub account @{} via Personal Access Token", user.login),
        "ok",
    )
    .await;

    status(State(state)).await
}

pub async fn disconnect(State(state): State<AppState>) -> AppResult<Json<serde_json::Value>> {
    sqlx::query(
        "DELETE FROM settings WHERE key IN ('github_token', 'github_username', 'github_avatar_url')",
    )
    .execute(&state.pool)
    .await?;

    record_activity(
        &state.pool,
        "",
        "github_disconnect",
        "panel",
        "Disconnected GitHub account",
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn oauth_start(State(state): State<AppState>) -> AppResult<Redirect> {
    let (cid_opt, secret_opt, callback) = resolve_oauth_creds(&state).await;
    let cid = cid_opt.ok_or_else(|| {
        AppError::Validation("GitHub OAuth Client ID is not configured".into())
    })?;
    if secret_opt.is_none() {
        return Err(AppError::Validation(
            "GitHub OAuth Client Secret is not configured".into(),
        ));
    }

    let mut state_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut state_bytes);
    let csrf_state = hex::encode(state_bytes);

    {
        let mut guard = state.oauth_states.lock().expect("oauth_states poisoned");
        let now = Instant::now();
        guard.retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(600));
        guard.insert(csrf_state.clone(), now);
    }

    let auth_url = format!(
        "https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}&scope={}&state={}",
        urlencoding::encode(&cid),
        urlencoding::encode(&callback),
        urlencoding::encode("repo workflow read:packages write:packages read:user"),
        urlencoding::encode(&csrf_state)
    );

    Ok(Redirect::temporary(&auth_url))
}

pub async fn oauth_callback(
    State(state): State<AppState>,
    Query(query): Query<OAuthCallbackQuery>,
) -> impl IntoResponse {
    if let Some(err) = query.error {
        let desc = query.error_description.unwrap_or(err);
        return Redirect::temporary(&format!(
            "/new?github_error={}",
            urlencoding::encode(&desc)
        ));
    }

    let Some(code) = query.code.filter(|s| !s.is_empty()) else {
        return Redirect::temporary("/new?github_error=Missing+OAuth+code");
    };
    let Some(csrf) = query.state.filter(|s| !s.is_empty()) else {
        return Redirect::temporary("/new?github_error=Missing+OAuth+state");
    };

    let valid_state = {
        let mut guard = state.oauth_states.lock().expect("oauth_states poisoned");
        guard
            .remove(&csrf)
            .map(|ts| ts.elapsed() < Duration::from_secs(600))
            .unwrap_or(false)
    };
    if !valid_state {
        return Redirect::temporary("/new?github_error=Expired+or+invalid+OAuth+state");
    }

    let (cid_opt, secret_opt, callback) = resolve_oauth_creds(&state).await;
    let (Some(cid), Some(secret)) = (cid_opt, secret_opt) else {
        return Redirect::temporary("/new?github_error=OAuth+credentials+missing");
    };

    match state
        .github
        .exchange_oauth_code(&cid, &secret, &code, &callback)
        .await
    {
        Ok(token) => match state.github.get_user(&token).await {
            Ok(user) => {
                if let Err(e) =
                    save_github_connection(&state.pool, &state.crypto, &token, &user).await
                {
                    return Redirect::temporary(&format!(
                        "/new?github_error={}",
                        urlencoding::encode(&e.to_string())
                    ));
                }
                record_activity(
                    &state.pool,
                    "",
                    "github_connect",
                    "panel",
                    &format!("Connected GitHub account @{} via OAuth", user.login),
                    "ok",
                )
                .await;
                Redirect::temporary("/new?github=connected")
            }
            Err(e) => Redirect::temporary(&format!(
                "/new?github_error={}",
                urlencoding::encode(&e.to_string())
            )),
        },
        Err(e) => Redirect::temporary(&format!(
            "/new?github_error={}",
            urlencoding::encode(&e.to_string())
        )),
    }
}

pub async fn list_repos(
    State(state): State<AppState>,
    Query(query): Query<RepoQuery>,
) -> AppResult<Json<Vec<GitHubRepo>>> {
    let token = load_github_token(&state.pool, &state.crypto)
        .await
        .ok_or_else(|| AppError::Unauthorized("GitHub account is not connected".into()))?;

    let mut repos = state
        .github
        .list_repos(&token)
        .await
        .map_err(|e| AppError::BadGateway(e.to_string()))?;

    let needle = query.q.trim().to_ascii_lowercase();
    if !needle.is_empty() {
        repos.retain(|r| {
            r.full_name.to_ascii_lowercase().contains(&needle)
                || r.description
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .contains(&needle)
        });
    }

    Ok(Json(repos))
}

pub async fn list_branches(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
) -> AppResult<Json<Vec<String>>> {
    let token = load_github_token(&state.pool, &state.crypto)
        .await
        .ok_or_else(|| AppError::Unauthorized("GitHub account is not connected".into()))?;

    let branches = state
        .github
        .list_branches(&token, &owner, &repo)
        .await
        .map_err(|e| AppError::BadGateway(e.to_string()))?;
    Ok(Json(branches))
}

pub async fn inspect_repo(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
    Query(query): Query<InspectQuery>,
) -> AppResult<Json<RepoInspection>> {
    let token = load_github_token(&state.pool, &state.crypto)
        .await
        .ok_or_else(|| AppError::Unauthorized("GitHub account is not connected".into()))?;

    let branch = if query.branch.trim().is_empty() {
        "main".to_string()
    } else {
        query.branch.trim().to_string()
    };

    let inspection = state
        .github
        .inspect_repo(&token, &owner, &repo, &branch, &query.root_dir)
        .await
        .map_err(|e| AppError::BadGateway(e.to_string()))?;

    Ok(Json(inspection))
}
