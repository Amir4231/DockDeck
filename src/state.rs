use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sqlx::SqlitePool;

use crate::config::AppConfig;
use crate::services::auth::RateLimiter;
use crate::services::crypto::CryptoService;
use crate::services::deploy::DeployEngine;
use crate::services::docker::DockerService;
use crate::services::github::GitHubClient;
use crate::services::telemetry::TelemetryService;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub pool: SqlitePool,
    pub crypto: CryptoService,
    pub docker: DockerService,
    pub github: GitHubClient,
    pub deploy: DeployEngine,
    pub telemetry: TelemetryService,
    pub rate_limiter: RateLimiter,
    pub oauth_states: Arc<Mutex<HashMap<String, Instant>>>,
}

impl AppState {
    pub fn new(config: AppConfig, pool: SqlitePool) -> Self {
        let config = Arc::new(config);
        let crypto = CryptoService::new(config.master_key);
        let docker = DockerService::new();
        let github = GitHubClient::new();
        let deploy = DeployEngine::new(
            pool.clone(),
            crypto.clone(),
            docker.clone(),
            github.clone(),
            config.apps_dir.clone(),
            config.default_base_domain.clone(),
        );
        let telemetry = TelemetryService::new();
        let rate_limiter = RateLimiter::new();
        let oauth_states = Arc::new(Mutex::new(HashMap::new()));

        Self {
            config,
            pool,
            crypto,
            docker,
            github,
            deploy,
            telemetry,
            rate_limiter,
            oauth_states,
        }
    }
}
