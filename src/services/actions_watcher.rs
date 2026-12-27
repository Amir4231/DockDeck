use std::collections::HashMap;
use std::time::Duration;

use sqlx::SqlitePool;

use crate::models::{PROJECT_SELECT_COLS, Project};
use crate::services::crypto::CryptoService;
use crate::services::deploy::DeployEngine;
use crate::services::github::{GitHubClient, load_github_token};

/// Watches GitHub-linked projects (`auto_deploy = 1 AND github_owner != ''`) for new pushes:
/// - `local_buildkit`: Uses ETag conditional commit polling (`304 Not Modified` costs 0 API quota)
///   and immediately triggers an on-host BuildKit tarball deploy on new commits.
/// - `github_actions`: Watches for new GitHub Actions workflow runs and attaches live streaming.
pub fn spawn_actions_watcher(
    pool: SqlitePool,
    crypto: CryptoService,
    github: GitHubClient,
    deploy: DeployEngine,
    data_dir: std::path::PathBuf,
) {
    tokio::spawn(async move {
        let mut commit_etags: HashMap<i64, String> = HashMap::new();
        tokio::time::sleep(Duration::from_secs(10)).await;
        let query_sql = format!(
            "SELECT {} FROM projects WHERE auto_deploy = 1 AND trim(github_owner) != '' AND trim(github_repo) != ''",
            PROJECT_SELECT_COLS
        );

        loop {
            if crate::services::migration_domain::is_migration_standby(&data_dir) {
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
            if let Some(token) = load_github_token(&pool, &crypto).await {
                if let Ok(projects) = sqlx::query_as::<_, Project>(&query_sql)
                    .fetch_all(&pool)
                    .await
                {
                    for project in projects {
                        let owner = project.github_owner.trim();
                        let repo = project.github_repo.trim();
                        let branch = if project.github_branch.trim().is_empty() {
                            "main"
                        } else {
                            project.github_branch.trim()
                        };

                        if project.build_mode == "local_buildkit" {
                            let prev_etag = commit_etags.get(&project.id).map(String::as_str);
                            if let Ok(Some(head)) = github
                                .get_branch_head_commit(&token, owner, repo, branch, prev_etag)
                                .await
                            {
                                if let Some(etag) = head.etag {
                                    commit_etags.insert(project.id, etag);
                                }
                                if project.last_image_digest.trim().is_empty() {
                                    let _ = sqlx::query(
                                        "UPDATE projects SET last_image_digest = ?1 WHERE id = ?2",
                                    )
                                    .bind(&head.sha)
                                    .bind(project.id)
                                    .execute(&pool)
                                    .await;
                                } else if head.sha != project.last_image_digest {
                                    tracing::info!(
                                        slug = %project.slug,
                                        sha = %head.sha,
                                        "New commit detected; triggering fast local BuildKit deploy"
                                    );
                                    let _ = sqlx::query(
                                        "UPDATE projects SET last_image_digest = ?1 WHERE id = ?2",
                                    )
                                    .bind(&head.sha)
                                    .bind(project.id)
                                    .execute(&pool)
                                    .await;

                                    let _ = deploy
                                        .trigger_local_github_deploy(
                                            project,
                                            "git_poll",
                                            Some((head.sha, head.message, head.author)),
                                        )
                                        .await;
                                }
                            }
                            continue;
                        }

                        if project.build_mode != "github_actions" {
                            continue;
                        }
                        if deploy.is_deploying(&project.slug) {
                            continue;
                        }

                        let wf = if project.workflow_path.trim().is_empty() {
                            ".github/workflows/dockdeck.yml"
                        } else {
                            project.workflow_path.trim()
                        };

                        if let Ok(runs) = github
                            .list_workflow_runs(&token, owner, repo, wf, branch, 1)
                            .await
                        {
                            if let Some(latest) = runs.first() {
                                if project.last_workflow_run_id == 0 {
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

            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
}
