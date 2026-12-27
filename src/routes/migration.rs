use axum::Json;
use axum::extract::State;

use crate::error::AppResult;
use crate::services::activity::record_activity;
use crate::services::github::get_setting;
use crate::services::migration::{
    MigrationPreflightRequest, MigrationPreflightResponse, MigrationRollbackRequest,
    MigrationScanResponse, MigrationService, MigrationStartRequest, MigrationStatusResponse,
    MigrationSyncDnsRequest, MigrationSyncDnsResponse,
};
use crate::state::AppState;

async fn active_base_domain(state: &AppState) -> String {
    get_setting(&state.pool, &state.crypto, "base_domain")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.config.default_base_domain.clone())
}

pub async fn scan(State(state): State<AppState>) -> AppResult<Json<MigrationScanResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    let domain = active_base_domain(&state).await;
    Ok(Json(svc.scan(&domain).await?))
}

pub async fn preflight(
    State(state): State<AppState>,
    Json(req): Json<MigrationPreflightRequest>,
) -> AppResult<Json<MigrationPreflightResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    Ok(Json(svc.preflight(req).await?))
}

pub async fn start(
    State(state): State<AppState>,
    Json(req): Json<MigrationStartRequest>,
) -> AppResult<Json<MigrationStatusResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    let old_domain = active_base_domain(&state).await;
    let target_host = req.target_host.clone();
    let domain_mode = req.domain_mode.clone();
    let status = svc.start(req, &old_domain).await?;
    record_activity(
        &state.pool,
        "migration",
        "started",
        "host",
        &format!("Started VPS migration to {} (domain mode: {})", target_host, domain_mode),
        "info",
    )
    .await;
    Ok(Json(status))
}

pub async fn status(State(state): State<AppState>) -> AppResult<Json<MigrationStatusResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    Ok(Json(svc.status()))
}

pub async fn cancel(State(state): State<AppState>) -> AppResult<Json<MigrationStatusResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    let status = svc.cancel().await?;
    record_activity(
        &state.pool,
        "migration",
        "cancelled",
        "host",
        "Requested VPS migration cancellation",
        "warn",
    )
    .await;
    Ok(Json(status))
}

pub async fn rollback(
    State(state): State<AppState>,
    Json(req): Json<MigrationRollbackRequest>,
) -> AppResult<Json<MigrationStatusResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    let status = svc.rollback(req.force).await?;
    record_activity(
        &state.pool,
        "migration",
        "rollback",
        "host",
        if req.force {
            "Forced rollback of source server services from migration standby"
        } else {
            "Rolled back source server services from migration standby"
        },
        "warn",
    )
    .await;
    Ok(Json(status))
}

pub async fn sync_dns(
    State(state): State<AppState>,
    Json(req): Json<MigrationSyncDnsRequest>,
) -> AppResult<Json<MigrationSyncDnsResponse>> {
    let svc = MigrationService::new(state.config.data_dir());
    let domain = req.new_domain.clone();
    let resp = svc.sync_dns(req).await?;
    record_activity(
        &state.pool,
        "migration",
        "dns_synced",
        &domain,
        &format!("Cloudflare DNS sync for {} -> {}", domain, resp.zone_status),
        if resp.zone_status == "active" { "ok" } else { "info" },
    )
    .await;
    Ok(Json(resp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::routes::build_router;
    use crate::services::github::upsert_setting;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use std::path::PathBuf;
    use tower::ServiceExt;

    async fn test_state(name: &str) -> (AppState, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "dockdeck-mig-route-{}-{}",
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("dockdeck.db");
        let db_url = format!("sqlite:{}?mode=rwc", db_path.to_string_lossy().replace('\\', "/"));
        let pool = crate::db::init_pool(&db_url).await.unwrap();
        let cfg = AppConfig {
            bind_addr: "127.0.0.1:0".into(),
            database_url: db_url,
            master_key: [7u8; 32],
            apps_dir: dir.join("apps"),
            default_base_domain: "amirdevs.org".into(),
            panel_tailscale_url: "http://127.0.0.1:9000".into(),
            public_url: None,
            update_repo: "Amir4231/DockDeck".into(),
            github_client_id: None,
            github_client_secret: None,
        };
        (AppState::new(cfg, pool), dir)
    }

    #[tokio::test]
    async fn test_migration_status_returns_idle() {
        let (state, dir) = test_state("status").await;
        let app = build_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/migration/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "idle");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_migration_start_rejects_bad_host() {
        let (state, dir) = test_state("badhost").await;
        let app = build_router(state);
        let payload = serde_json::json!({
            "target_host": "-oProxyCommand=whoami",
            "ssh_port": 22,
            "ssh_user": "root",
            "ssh_password": "secret"
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/migration/start")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_migration_start_returns_409_when_active() {
        let (state, dir) = test_state("conflict").await;
        let mdir = dir.join("migration");
        std::fs::create_dir_all(&mdir).unwrap();
        std::fs::write(
            mdir.join("status.json"),
            r#"{"status":"running","job_id":"abc","stages":[]}"#,
        )
        .unwrap();
        let app = build_router(state);
        let payload = serde_json::json!({
            "target_host": "103.24.10.5",
            "ssh_port": 22,
            "ssh_user": "root",
            "ssh_password": "secret",
            "domain_mode": "keep"
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/migration/start")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_migration_routes_require_auth() {
        let (state, dir) = test_state("auth").await;
        upsert_setting(&state.pool, &state.crypto, "auth_enabled", "true")
            .await
            .unwrap();
        let app = build_router(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/migration/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
