use std::time::Duration;

use sqlx::SqlitePool;

use crate::models::{PROJECT_SELECT_COLS, Project};
use crate::services::crypto::CryptoService;
use crate::services::deploy::DeployEngine;
use crate::services::github::{GitHubClient, load_github_token};

/// Watches GitHub-linked projects (`auto_deploy = 1 AND github_owner != ''`) for new
/// GitHub Actions workflow runs (e.g. triggered by `git push`) and automatically attaches
/// to stream the build & deploy the resulting image without requiring Tailscale secrets in GitHub.
pub fn spawn_actions_watcher(
    pool: SqlitePool,
    crypto: CryptoService,
    github: GitHubClient,
    deploy: DeployEngine,
) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await;
        let query_sql = format!(
            "SELECT {} FROM projects WHERE auto_deploy = 1 AND trim(github_owner) != '' AND trim(github_repo) != ''",
            PROJECT_SELECT_COLS
        );

        loop {
            if let Some(token) = load_github_token(&pool, &crypto).await {
                if let Ok(projects) = sqlx::query_as::<_, Project>(&query_sql)
                    .fetch_all(&pool)
                    .await
                {
                    for project in projects {
                        if deploy.is_deploying(&project.slug) {
                            continue;
                        }
                        let wf = if project.workflow_path.trim().is_empty() {
                            ".github/workflows/dockdeck.yml"
                        } else {
                            project.workflow_path.trim()
                        };
                        let branch = if project.github_branch.trim().is_empty() {
                            "main"
                        } else {
                            project.github_branch.trim()
                        };

                        if let Ok(runs) = github
                            .list_workflow_runs(
                                &token,
                                project.github_owner.trim(),
                                project.github_repo.trim(),
                                wf,
                                branch,
                                1,
                            )
                            .await
                        {
                            if let Some(latest) = runs.first() {
                                if project.last_workflow_run_id == 0 {
                                    // Record baseline run ID so we don't unexpectedly redeploy historical runs
                                    let _ = sqlx::query(
                                        "UPDATE projects SET last_workflow_run_id = ?1 WHERE id = ?2",
                                    )
                                    .bind(latest.id)
                                    .bind(project.id)
                                    .execute(&pool)
                                    .await;
                                } else if latest.id > project.last_workflow_run_id {
                                    tracing::info!(
                                        slug = %project.slug,
                                        run_id = latest.id,
                                        "Detected new GitHub Actions workflow run; attaching deploy pipeline"
                                    );
                                    let _ = sqlx::query(
                                        "UPDATE projects SET last_workflow_run_id = ?1 WHERE id = ?2",
                                    )
                                    .bind(latest.id)
                                    .bind(project.id)
                                    .execute(&pool)
                                    .await;

                                    let _ = deploy
                                        .trigger_github_deploy(
                                            project,
                                            false,
                                            false,
                                            "github_push",
                                            Some(latest.id),
                                        )
                                        .await;
                                }
                            }
                        }
                    }
                }
            }

            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    });
}
