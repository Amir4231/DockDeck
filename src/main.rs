mod config;
mod db;
mod error;
mod models;
mod routes;
mod services;
mod state;

use anyhow::Context;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use crate::config::{APP_VERSION, AppConfig};
use crate::state::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-V") => {
            println!("dockdeck {}", APP_VERSION);
            return Ok(());
        }
        Some("--check-config") => {
            let _ = AppConfig::from_env()?;
            println!("config ok (version {})", APP_VERSION);
            return Ok(());
        }
        Some("migrate-rewrite-domain") => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            services::migration_domain::run_rewrite_domain_cli(&args).await?;
            return Ok(());
        }
        _ => {}
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("dockdeck=info,tower_http=info")),
        )
        .init();

    let config = AppConfig::from_env()?;
    let pool = db::init_pool(&config.database_url).await?;

    let data_dir = config.data_dir();
    let bind_addr = config.bind_addr.clone();
    let state = AppState::new(config, pool);

    // Spawn lightweight background compute telemetry sampler (30s interval, 7d retention)
    services::telemetry_history::spawn_telemetry_sampler(
        state.pool.clone(),
        state.telemetry.clone(),
        state.docker.clone(),
    );

    // Spawn zero-secrets pull-based auto-deploy watcher (non-GitHub-Actions projects)
    services::auto_deploy::spawn_auto_deploy_watcher(
        state.pool.clone(),
        state.crypto.clone(),
        state.docker.clone(),
        state.deploy.clone(),
        data_dir.clone(),
    );

    // Spawn GitHub Actions workflow run watcher (auto-deploys pushes on GitHub-linked repos)
    services::actions_watcher::spawn_actions_watcher(
        state.pool.clone(),
        state.crypto.clone(),
        state.github.clone(),
        state.deploy.clone(),
        data_dir.clone(),
    );

    // Spawn opt-in AC-loss / critical-battery power automation watchdog
    services::system_control::spawn_power_automation_watcher(
        state.pool.clone(),
        state.crypto.clone(),
        state.system_control.clone(),
    );

    // Spawn per-container Storage Watcher (capacity %, flood detection, auto-stop, Hermes webhook)
    services::storage_watcher::spawn_storage_watcher(
        state.storage_watcher.clone(),
        data_dir.clone(),
    );

    // Spawn Cloudflare Tunnel + Traefik v3 Traffic / Rate Limit & DDoS Watcher
    services::traffic_watcher::spawn_traffic_watcher(
        state.traffic_watcher.clone(),
        data_dir,
    );

    let app = routes::build_router(state);

    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("Failed to bind DockDeck listener to {}", bind_addr))?;

    tracing::info!(addr = %bind_addr, "DockDeck homelab control panel listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("Server exited with error")?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("Shutdown signal received, stopping DockDeck gracefully");
}
