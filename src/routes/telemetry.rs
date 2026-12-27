use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::routes::load_global_settings;
use crate::services::anomaly::{AnomalyIncident, detect_anomalies};
use crate::services::telemetry::FullTelemetry;
use crate::services::telemetry_history::{
    NodeAlert, TelemetrySampleRow, TrendChart, build_trend_charts, evaluate_alerts,
    fetch_recent_samples,
};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct TelemetryQuery {
    #[serde(default)]
    pub range: String,
}

#[derive(Serialize)]
pub struct TelemetryResponse {
    pub full: FullTelemetry,
    pub range: String,
    pub charts: Vec<TrendChart>,
    pub samples: Vec<TelemetrySampleRow>,
    pub alerts: Vec<NodeAlert>,
    pub anomalies: Vec<AnomalyIncident>,
}

fn normalize_window(w: &str) -> String {
    match w {
        "6h" => "6h".into(),
        "24h" => "24h".into(),
        _ => "1h".into(),
    }
}

pub async fn get_telemetry(
    State(state): State<AppState>,
    Query(query): Query<TelemetryQuery>,
) -> AppResult<Json<TelemetryResponse>> {
    let range = normalize_window(&query.range);
    let settings = load_global_settings(&state).await?;
    let (docker_connected, container_stats) = state.docker.container_compute_stats().await;
    let mut full = state.telemetry.full_snapshot(docker_connected, container_stats);
    if !settings.node_display_name.trim().is_empty() {
        full.summary.machine_model = settings.node_display_name.trim().to_string();
    }

    let alerts = evaluate_alerts(&full.summary);
    let (cpu_chart, ram_chart) = build_trend_charts(&state.pool, &range).await;
    let hours = match range.as_str() {
        "6h" => 6,
        "24h" => 24,
        _ => 1,
    };
    let samples = fetch_recent_samples(&state.pool, hours).await;
    let (_, host_containers) = state
        .docker
        .list_all_host_containers(&std::collections::HashSet::new())
        .await;
    let mut anomalies = detect_anomalies(&full.summary, &samples, &host_containers, &full.thermals);
    let open_storage = state.storage_watcher.list_incidents(Some("open")).await;
    crate::services::anomaly::append_storage_anomalies(&mut anomalies, &open_storage);
    let open_traffic = state.traffic_watcher.list_incidents(Some("open")).await;
    crate::services::anomaly::append_traffic_anomalies(&mut anomalies, &open_traffic);

    Ok(Json(TelemetryResponse {
        full,
        range,
        charts: vec![cpu_chart, ram_chart],
        samples,
        alerts,
        anomalies,
    }))
}
