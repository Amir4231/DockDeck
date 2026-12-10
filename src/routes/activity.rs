use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;

use crate::error::AppResult;
use crate::services::activity::{ActivityRow, ActivityView, to_activity_view};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct ActivityFilter {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub status: String,
}

pub async fn list_activity(
    State(state): State<AppState>,
    Query(filter): Query<ActivityFilter>,
) -> AppResult<Json<Vec<ActivityView>>> {
    let rows = sqlx::query_as::<_, ActivityRow>(
        "SELECT id, project_slug, action, actor, summary, status, created_at FROM activity_logs ORDER BY id DESC LIMIT 200",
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

    Ok(Json(events))
}
