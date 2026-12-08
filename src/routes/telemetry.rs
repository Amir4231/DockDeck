use askama::Template;
use axum::extract::{Query, State};
use axum::response::Html;
use serde::Deserialize;

use crate::error::AppResult;
use crate::models::{HostTelemetry, SidebarProject};
use crate::routes::{load_sidebar_projects, render_template};
use crate::services::telemetry::FullTelemetry;
use crate::services::telemetry_history::{NodeAlert, TrendChart, build_trend_charts, evaluate_alerts};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct TelemetryQuery {
    #[serde(default)]
    pub window: String,
}

#[derive(Template)]
#[template(path = "telemetry.html")]
struct TelemetryPageTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    full: FullTelemetry,
    window: String,
    charts: Vec<TrendChart>,
    alerts: Vec<NodeAlert>,
}

#[derive(Template)]
#[template(path = "partials/telemetry_full.html")]
struct TelemetryFullPartialTemplate {
    full: FullTelemetry,
    window: String,
    charts: Vec<TrendChart>,
    alerts: Vec<NodeAlert>,
}

fn normalize_window(w: &str) -> String {
    match w {
        "6h" => "6h".into(),
        "24h" => "24h".into(),
        _ => "1h".into(),
    }
}

pub async fn page(
    State(state): State<AppState>,
    Query(query): Query<TelemetryQuery>,
) -> AppResult<Html<String>> {
    let window = normalize_window(&query.window);
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let (docker_connected, container_stats) = state.docker.container_compute_stats().await;
    let full = state.telemetry.full_snapshot(docker_connected, container_stats);
    let telemetry = full.summary.clone();
    let alerts = evaluate_alerts(&telemetry);
    let (cpu_chart, ram_chart) = build_trend_charts(&state.pool, &window).await;

    render_template(TelemetryPageTemplate {
        active_nav: "telemetry".into(),
        sidebar_projects,
        telemetry,
        full,
        window,
        charts: vec![cpu_chart, ram_chart],
        alerts,
    })
}

pub async fn full_partial(
    State(state): State<AppState>,
    Query(query): Query<TelemetryQuery>,
) -> AppResult<Html<String>> {
    let window = normalize_window(&query.window);
    let (docker_connected, container_stats) = state.docker.container_compute_stats().await;
    let full = state.telemetry.full_snapshot(docker_connected, container_stats);
    let alerts = evaluate_alerts(&full.summary);
    let (cpu_chart, ram_chart) = build_trend_charts(&state.pool, &window).await;

    render_template(TelemetryFullPartialTemplate {
        full,
        window,
        charts: vec![cpu_chart, ram_chart],
        alerts,
    })
}
