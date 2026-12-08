use std::sync::Arc;

use sqlx::SqlitePool;

use crate::config::AppConfig;
use crate::services::crypto::CryptoService;
use crate::services::deploy::DeployEngine;
use crate::services::docker::DockerService;
use crate::services::telemetry::TelemetryService;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub pool: SqlitePool,
    pub crypto: CryptoService,
    pub docker: DockerService,
    pub deploy: DeployEngine,
    pub telemetry: TelemetryService,
}

impl AppState {
    pub fn new(config: AppConfig, pool: SqlitePool) -> Self {
        let config = Arc::new(config);
        let crypto = CryptoService::new(config.master_key);
        let docker = DockerService::new();
        let deploy = DeployEngine::new(
            pool.clone(),
            crypto.clone(),
            docker.clone(),
            config.apps_dir.clone(),
            config.default_base_domain.clone(),
        );
        let telemetry = TelemetryService::new();

        Self {
            config,
            pool,
            crypto,
            docker,
            deploy,
            telemetry,
        }
    }
}
