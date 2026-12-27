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
use crate::services::storage_watcher::StorageWatcherService;
use crate::services::system_control::SystemControlService;
use crate::services::telemetry::TelemetryService;
use crate::services::traffic_watcher::TrafficWatcherService;
use crate::services::updater::UpdaterService;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub pool: SqlitePool,
    pub crypto: CryptoService,
    pub docker: DockerService,
    pub github: GitHubClient,
    pub deploy: DeployEngine,
    pub telemetry: TelemetryService,
    pub system_control: SystemControlService,
    pub storage_watcher: StorageWatcherService,
    pub traffic_watcher: TrafficWatcherService,
    pub updater: UpdaterService,
    pub rate_limiter: RateLimiter,
    pub oauth_states: Arc<Mutex<HashMap<String, Instant>>>,
}

impl AppState {
    pub fn new(config: AppConfig, pool: SqlitePool) -> Self {
        let config = Arc::new(config);
        let crypto = CryptoService::new(config.master_key);
        let docker_config_dir = std::env::var("DOCKER_CONFIG")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| config.apps_dir.join(".docker"));
        let docker = DockerService::with_config_dir(docker_config_dir);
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
        let system_control = SystemControlService::new();
        let storage_watcher = StorageWatcherService::new(
            pool.clone(),
            crypto.clone(),
            docker.clone(),
            system_control.clone(),
        );
        let traffic_watcher = TrafficWatcherService::new(
            pool.clone(),
            crypto.clone(),
            docker.clone(),
            storage_watcher.clone(),
        );
        let updater = UpdaterService::new();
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
            system_control,
            storage_watcher,
            traffic_watcher,
            updater,
            rate_limiter,
            oauth_states,
        }
    }
}
