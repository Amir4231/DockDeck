use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::extract::{Query, State};
use axum::response::Html;
use serde::Deserialize;

use crate::error::AppResult;
use crate::models::{
    ContainerHealth, Deployment, HostTelemetry, Project, ProjectCardView, ProjectRoute,
    RouteDisplay, SidebarProject, format_compose_mode, format_deploy_status,
    format_timestamp_short, natural_cmp,
};
use crate::routes::{load_global_settings, load_sidebar_projects, render_template};
use crate::services::activity::{ActivityRow, ActivityView, to_activity_view};
use crate::services::anomaly::{AnomalyIncident, detect_anomalies};
use crate::services::docker::HostContainerInfo;
use crate::services::telemetry_history::{
    TrendChart, build_trend_charts, fetch_recent_samples,
};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct DashboardFilter {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub sort: String,
}

#[derive(Template)]
#[template(path = "dashboard.html")]
struct DashboardTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    base_domain: String,
    projects: Vec<ProjectCardView>,
    total_projects: usize,
    running_projects: usize,
    host_total_containers: usize,
    host_running_containers: usize,
    host_warn_containers: usize,
    host_health_percent: f64,
    host_containers: Vec<HostContainerInfo>,
    peak_temp_c: Option<f32>,
    cpu_sparkline: TrendChart,
    ram_sparkline: TrendChart,
    anomalies: Vec<AnomalyIncident>,
    recent_events: Vec<ActivityView>,
    filter_q: String,
    filter_status: String,
    filter_sort: String,
}

#[derive(Template)]
#[template(path = "partials/telemetry.html")]
struct TelemetryPartialTemplate {
    telemetry: HostTelemetry,
}

#[derive(Template)]
#[template(path = "partials/project_rows.html")]
struct ProjectRowsPartialTemplate {
    projects: Vec<ProjectCardView>,
    filter_q: String,
    filter_status: String,
}

pub async fn index(
    State(state): State<AppState>,
    Query(filter): Query<DashboardFilter>,
) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let (docker_connected, all_cards) = build_project_cards(&state, &settings.base_domain).await?;
    let mut telemetry = state.telemetry.snapshot(docker_connected);
    if !settings.node_display_name.trim().is_empty() {
        telemetry.machine_model = settings.node_display_name.trim().to_string();
    }

    let total_projects = all_cards.len();
    let running_projects = all_cards
        .iter()
        .filter(|p| p.container_status == ContainerHealth::Running)
        .count();

    let managed_slugs: HashSet<String> = all_cards.iter().map(|p| p.slug.clone()).collect();
    let (_, host_containers) = state.docker.list_all_host_containers(&managed_slugs).await;
    let host_total_containers = host_containers.len();
    let host_running_containers = host_containers.iter().filter(|c| c.is_running).count();
    let host_warn_containers = host_total_containers.saturating_sub(host_running_containers);
    let host_health_percent = if host_total_containers > 0 {
        (host_running_containers as f64 / host_total_containers as f64) * 100.0
    } else if docker_connected {
        100.0
    } else {
        0.0
    };

    let projects = apply_filter_and_sort(all_cards, &filter);
    let (cpu_sparkline, ram_sparkline) = build_trend_charts(&state.pool, "1h").await;
    let recent_samples = fetch_recent_samples(&state.pool, 1).await;
    let thermals = state.telemetry.thermals_snapshot();
    let peak_temp_c = thermals
        .iter()
        .map(|t| t.temp_c)
        .reduce(f32::max);
    let anomalies = detect_anomalies(&telemetry, &recent_samples, &host_containers, &thermals);

    let recent_rows = sqlx::query_as::<_, ActivityRow>(
        "SELECT id, project_slug, action, actor, summary, status, created_at FROM activity_logs ORDER BY id DESC LIMIT 6",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let recent_events: Vec<ActivityView> = recent_rows.into_iter().map(to_activity_view).collect();

    render_template(DashboardTemplate {
        active_nav: "dashboard".into(),
        sidebar_projects,
        telemetry,
        base_domain: settings.base_domain,
        projects,
        total_projects,
        running_projects,
        host_total_containers,
        host_running_containers,
        host_warn_containers,
        host_health_percent,
        host_containers,
        peak_temp_c,
        cpu_sparkline,
        ram_sparkline,
        anomalies,
        recent_events,
        filter_q: filter.q,
        filter_status: if filter.status.is_empty() {
            "all".into()
        } else {
            filter.status
        },
        filter_sort: if filter.sort.is_empty() {
            "name_asc".into()
        } else {
            filter.sort
        },
    })
}

pub async fn telemetry_partial(State(state): State<AppState>) -> AppResult<Html<String>> {
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);
    render_template(TelemetryPartialTemplate { telemetry })
}

pub async fn projects_partial(
    State(state): State<AppState>,
    Query(filter): Query<DashboardFilter>,
) -> AppResult<Html<String>> {
    let settings = load_global_settings(&state).await?;
    let (_, all_cards) = build_project_cards(&state, &settings.base_domain).await?;
    let projects = apply_filter_and_sort(all_cards, &filter);

    render_template(ProjectRowsPartialTemplate {
        projects,
        filter_q: filter.q,
        filter_status: if filter.status.is_empty() {
            "all".into()
        } else {
            filter.status
        },
    })
}

async fn build_project_cards(
    state: &AppState,
    base_domain: &str,
) -> AppResult<(bool, Vec<ProjectCardView>)> {
    let projects = sqlx::query_as::<_, Project>(
        "SELECT id, name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml, memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs, last_image_digest, webhook_secret_hash, webhook_token_encrypted, created_at, updated_at FROM projects ORDER BY id DESC",
    )
    .fetch_all(&state.pool)
    .await?;

    let routes = sqlx::query_as::<_, ProjectRoute>(
        "SELECT id, project_id, subdomain, container_service, internal_port FROM project_routes ORDER BY id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let latest_deployments = sqlx::query_as::<_, Deployment>(
        r#"
        SELECT d.id, d.project_id, d.image_tag, d.trigger_source, d.status, d.logs, d.started_at, d.finished_at
        FROM deployments d
        INNER JOIN (
            SELECT project_id, MAX(id) AS max_id
            FROM deployments
            GROUP BY project_id
        ) latest ON d.id = latest.max_id
        "#,
    )
    .fetch_all(&state.pool)
    .await?;

    let mut routes_by_project: HashMap<i64, Vec<ProjectRoute>> = HashMap::new();
    for r in routes {
        routes_by_project.entry(r.project_id).or_default().push(r);
    }

    let mut deploy_by_project: HashMap<i64, Deployment> = HashMap::new();
    for d in latest_deployments {
        deploy_by_project.insert(d.project_id, d);
    }

    let (docker_connected, docker_map) = state.docker.project_summaries().await;

    let mut cards = Vec::with_capacity(projects.len());
    for p in projects {
        let p_routes: Vec<RouteDisplay> = routes_by_project
            .remove(&p.id)
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                let fqdn = format!("{}.{}", r.subdomain, base_domain);
                RouteDisplay {
                    subdomain: r.subdomain,
                    url: format!("https://{}", fqdn),
                    fqdn,
                    container_service: r.container_service,
                    internal_port: r.internal_port,
                }
            })
            .collect();

        let primary_url = p_routes.first().map(|r| r.url.clone());
        let primary_host = p_routes.first().map(|r| r.fqdn.clone());
        let extra_routes_count = p_routes.len().saturating_sub(1);

        let (container_status, container_count, running_count) = if !docker_connected {
            (ContainerHealth::DockerOffline, 0, 0)
        } else if let Some(sum) = docker_map.get(&p.slug) {
            (sum.health, sum.total, sum.running)
        } else {
            (ContainerHealth::NotDeployed, 0, 0)
        };

        let (last_deploy_status_label, last_deploy_status_class, last_deploy_time) =
            if let Some(d) = deploy_by_project.get(&p.id) {
                let (lbl, cls) = format_deploy_status(&d.status);
                (
                    lbl.to_string(),
                    cls.to_string(),
                    format_timestamp_short(&d.started_at),
                )
            } else {
                (
                    "Never deployed".to_string(),
                    "ledger-tag-slate".to_string(),
                    "No deployments yet".to_string(),
                )
            };

        let is_deploying = state.deploy.is_deploying(&p.slug);

        cards.push(ProjectCardView {
            id: p.id,
            name: p.name,
            slug: p.slug,
            compose_mode_label: format_compose_mode(&p.compose_mode).to_string(),
            primary_url,
            primary_host,
            extra_routes_count,
            routes: p_routes,
            container_status,
            container_count,
            running_count,
            last_deploy_status_label,
            last_deploy_status_class,
            last_deploy_time,
            is_deploying,
        });
    }

    Ok((docker_connected, cards))
}

fn apply_filter_and_sort(
    mut cards: Vec<ProjectCardView>,
    filter: &DashboardFilter,
) -> Vec<ProjectCardView> {
    let q = filter.q.trim().to_ascii_lowercase();
    if !q.is_empty() {
        cards.retain(|c| {
            c.name.to_ascii_lowercase().contains(&q)
                || c.slug.to_ascii_lowercase().contains(&q)
                || c.routes
                    .iter()
                    .any(|r| r.fqdn.to_ascii_lowercase().contains(&q))
        });
    }

    let status = filter.status.trim().to_ascii_lowercase();
    if !status.is_empty() && status != "all" {
        cards.retain(|c| c.container_status.filter_key() == status);
    }

    match filter.sort.as_str() {
        "name_desc" => cards.sort_by(|a, b| natural_cmp(&b.name, &a.name)),
        "status" => cards.sort_by(|a, b| {
            a.container_status
                .label()
                .cmp(b.container_status.label())
                .then_with(|| natural_cmp(&a.name, &b.name))
        }),
        "recent" => cards.sort_by(|a, b| b.last_deploy_time.cmp(&a.last_deploy_time)),
        _ => cards.sort_by(|a, b| natural_cmp(&a.name, &b.name)),
    }

    cards
}
