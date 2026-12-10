use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::fs;

use crate::error::{AppError, AppResult};
use crate::models::{ManagedDatabase, ManagedDatabaseView};
use crate::routes::load_global_settings;
use crate::services::activity::record_activity;
use crate::services::databases::{
    DbEngine, connection_strings, db_dir, provision_database, to_database_view,
};
use crate::services::validation::{validate_env_key, validate_slug};
use crate::state::AppState;

const DB_SELECT: &str = "id, name, slug, engine, version, container_name, db_name, db_user, password_encrypted, internal_port, host_port, memory_limit_mb, status, created_at, updated_at";

#[derive(Deserialize)]
pub struct CreateDatabasePayload {
    pub name: String,
    pub slug: String,
    pub engine: String,
    #[serde(default)]
    pub db_name: String,
    #[serde(default)]
    pub db_user: String,
    pub host_port: Option<i64>,
    pub memory_limit_mb: Option<i64>,
}

#[derive(Deserialize)]
pub struct LinkDatabasePayload {
    pub project_slug: String,
    #[serde(default)]
    pub env_key: String,
}

#[derive(Deserialize, Default)]
pub struct DeleteDatabaseQuery {
    #[serde(default)]
    pub remove_volumes: bool,
}

#[derive(Serialize)]
pub struct DatabaseCredentialsResponse {
    pub slug: String,
    pub engine: String,
    pub container_name: String,
    pub db_name: String,
    pub db_user: String,
    pub password: String,
    pub internal_uri: String,
    pub external_uri: Option<String>,
    pub default_env_key: String,
}

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<ManagedDatabaseView>>> {
    let rows = sqlx::query_as::<_, ManagedDatabase>(&format!(
        "SELECT {} FROM managed_databases ORDER BY created_at DESC",
        DB_SELECT
    ))
    .fetch_all(&state.pool)
    .await?;

    let (_, host_containers) = state
        .docker
        .list_all_host_containers(&HashSet::new())
        .await;
    let running_names: HashSet<String> = host_containers
        .into_iter()
        .filter(|c| c.is_running)
        .map(|c| c.name)
        .collect();

    let views = rows
        .into_iter()
        .map(|db| {
            let live = running_names.contains(&db.container_name);
            to_database_view(db, live)
        })
        .collect();

    Ok(Json(views))
}

pub async fn create(
    State(state): State<AppState>,
    Json(payload): Json<CreateDatabasePayload>,
) -> AppResult<Json<ManagedDatabaseView>> {
    if payload.name.trim().is_empty() {
        return Err(AppError::Validation("Database name is required".into()));
    }
    let slug = payload.slug.trim().to_ascii_lowercase();
    let engine = DbEngine::from_str(&payload.engine)?;
    let settings = load_global_settings(&state).await?;

    let db_name = if payload.db_name.trim().is_empty() {
        slug.replace('-', "_")
    } else {
        payload.db_name.trim().to_string()
    };
    let db_user = if payload.db_user.trim().is_empty() {
        format!("{}_user", slug.replace('-', "_"))
            .chars()
            .take(32)
            .collect()
    } else {
        payload.db_user.trim().to_string()
    };

    let created = provision_database(
        &state.pool,
        &state.crypto,
        &state.docker,
        &state.config.apps_dir,
        &settings.proxy_network,
        &payload.name,
        &slug,
        engine,
        &db_name,
        &db_user,
        payload.host_port,
        payload.memory_limit_mb.unwrap_or(512),
    )
    .await?;

    Ok(Json(to_database_view(created.clone(), created.status == "online")))
}

pub async fn credentials(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<DatabaseCredentialsResponse>> {
    validate_slug(&slug)?;
    let db = sqlx::query_as::<_, ManagedDatabase>(&format!(
        "SELECT {} FROM managed_databases WHERE slug = ?1",
        DB_SELECT
    ))
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Database '{}' not found", slug)))?;

    let password = state
        .crypto
        .decrypt(&db.password_encrypted)
        .map_err(AppError::Internal)?;

    let settings = load_global_settings(&state).await?;
    let host_hint = settings
        .panel_tailscale_url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split(':')
        .next()
        .unwrap_or("127.0.0.1")
        .to_string();

    let (internal_uri, external_uri) = connection_strings(&db, &password, &host_hint);
    let engine = DbEngine::from_str(&db.engine)?;

    Ok(Json(DatabaseCredentialsResponse {
        slug: db.slug,
        engine: db.engine,
        container_name: db.container_name,
        db_name: db.db_name,
        db_user: db.db_user,
        password,
        internal_uri,
        external_uri,
        default_env_key: engine.default_env_key().to_string(),
    }))
}

pub async fn start(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    control_db(&state, &slug, &["start"], "online").await
}

pub async fn stop(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    control_db(&state, &slug, &["stop"], "stopped").await
}

pub async fn restart(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    control_db(&state, &slug, &["restart"], "online").await
}

async fn control_db(
    state: &AppState,
    slug: &str,
    args: &[&str],
    next_status: &str,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(slug)?;
    let db = sqlx::query_as::<_, ManagedDatabase>(&format!(
        "SELECT {} FROM managed_databases WHERE slug = ?1",
        DB_SELECT
    ))
    .bind(slug)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Database '{}' not found", slug)))?;

    if db.engine == "sqlite" {
        return Ok(Json(serde_json::json!({ "ok": true, "status": "online" })));
    }

    let dir = db_dir(&state.config.apps_dir, slug);
    let compose_slug = format!("db-{}", slug);
    let (ok, out) = state.docker.run_compose(&dir, &compose_slug, args).await?;
    if !ok {
        return Err(AppError::Internal(anyhow::anyhow!(
            "Database action failed: {}",
            out.trim()
        )));
    }

    sqlx::query("UPDATE managed_databases SET status = ?1, updated_at = ?2 WHERE id = ?3")
        .bind(next_status)
        .bind(Utc::now().to_rfc3339())
        .bind(db.id)
        .execute(&state.pool)
        .await?;

    Ok(Json(serde_json::json!({ "ok": true, "status": next_status })))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<DeleteDatabaseQuery>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    let db = sqlx::query_as::<_, ManagedDatabase>(&format!(
        "SELECT {} FROM managed_databases WHERE slug = ?1",
        DB_SELECT
    ))
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Database '{}' not found", slug)))?;

    let dir = db_dir(&state.config.apps_dir, &slug);
    if db.engine != "sqlite" && dir.join("compose.yml").exists() {
        let compose_slug = format!("db-{}", slug);
        let args: &[&str] = if query.remove_volumes {
            &["down", "-v", "--remove-orphans"]
        } else {
            &["down", "--remove-orphans"]
        };
        let _ = state.docker.run_compose(&dir, &compose_slug, args).await;
    }

    if query.remove_volumes && dir.exists() {
        let _ = fs::remove_dir_all(&dir).await;
    }

    sqlx::query("DELETE FROM managed_databases WHERE id = ?1")
        .bind(db.id)
        .execute(&state.pool)
        .await?;

    record_activity(
        &state.pool,
        &slug,
        "db_delete",
        "panel",
        &format!("Deleted database '{}' ({})", db.name, db.engine),
        "warn",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn link(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(payload): Json<LinkDatabasePayload>,
) -> AppResult<Json<serde_json::Value>> {
    validate_slug(&slug)?;
    validate_slug(&payload.project_slug)?;

    let db = sqlx::query_as::<_, ManagedDatabase>(&format!(
        "SELECT {} FROM managed_databases WHERE slug = ?1",
        DB_SELECT
    ))
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Database '{}' not found", slug)))?;

    let project_id = sqlx::query_scalar::<_, i64>("SELECT id FROM projects WHERE slug = ?1")
        .bind(&payload.project_slug)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!("Project '{}' not found", payload.project_slug))
        })?;

    let engine = DbEngine::from_str(&db.engine)?;
    let env_key = if payload.env_key.trim().is_empty() {
        engine.default_env_key().to_string()
    } else {
        payload.env_key.trim().to_string()
    };
    validate_env_key(&env_key)?;

    let password = state
        .crypto
        .decrypt(&db.password_encrypted)
        .map_err(AppError::Internal)?;
    let (internal_uri, _) = connection_strings(&db, &password, "127.0.0.1");
    let encrypted = state
        .crypto
        .encrypt(&internal_uri)
        .map_err(AppError::Internal)?;

    sqlx::query(
        r#"
        INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg)
        VALUES (?1, ?2, ?3, 0)
        ON CONFLICT(project_id, key) DO UPDATE SET
            value_encrypted = excluded.value_encrypted
        "#,
    )
    .bind(project_id)
    .bind(&env_key)
    .bind(&encrypted)
    .execute(&state.pool)
    .await?;

    record_activity(
        &state.pool,
        &payload.project_slug,
        "db_link",
        "panel",
        &format!("Linked database '{}' as {}", db.name, env_key),
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "project_slug": payload.project_slug,
        "env_key": env_key
    })))
}
