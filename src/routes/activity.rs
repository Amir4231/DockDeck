use askama::Template;
use axum::extract::{Query, State};
use axum::response::Html;
use serde::Deserialize;

use crate::error::AppResult;
use crate::models::{HostTelemetry, SidebarProject};
use crate::routes::{load_sidebar_projects, render_template};
use crate::services::activity::{ActivityRow, ActivityView, to_activity_view};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct ActivityFilter {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Template)]
#[template(path = "activity.html")]
struct ActivityTemplate {
    active_nav: String,
    sidebar_projects: Vec<SidebarProject>,
    telemetry: HostTelemetry,
    events: Vec<ActivityView>,
    filter_q: String,
    filter_status: String,
}

pub async fn page(
    State(state): State<AppState>,
    Query(filter): Query<ActivityFilter>,
) -> AppResult<Html<String>> {
    let sidebar_projects = load_sidebar_projects(&state.pool).await?;
    let connected = state.docker.is_connected().await;
    let telemetry = state.telemetry.snapshot(connected);

    let rows = sqlx::query_as::<_, ActivityRow>(
        "SELECT id, project_slug, action, actor, summary, status, created_at FROM activity_logs ORDER BY id DESC LIMIT 150",
    )
    .fetch_all(&state.pool)
    .await?;

    let q = filter.q.trim().to_ascii_lowercase();
    let st = filter.status.trim().to_ascii_lowercase();

    let events: Vec<ActivityView> = rows
        .into_iter()
        .filter(|r| {
            if !st.is_empty() && st != "all" && r.status != st {
                return false;
            }
            if !q.is_empty() {
                return r.project_slug.to_ascii_lowercase().contains(&q)
                    || r.summary.to_ascii_lowercase().contains(&q)
                    || r.action.to_ascii_lowercase().contains(&q);
            }
            true
        })
        .map(to_activity_view)
        .collect();

    render_template(ActivityTemplate {
        active_nav: "activity".into(),
        sidebar_projects,
        telemetry,
        events,
        filter_q: filter.q,
        filter_status: if filter.status.is_empty() {
            "all".into()
        } else {
            filter.status
        },
    })
}
