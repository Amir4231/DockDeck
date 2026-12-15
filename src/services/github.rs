use anyhow::{Context, Result, bail};
use base64::Engine;
use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::services::crypto::CryptoService;
use crate::services::framework_detect::{
    DetectedFramework, detect_framework, parse_dockerfile_expose, parse_env_example_keys,
    sanitize_repo_slug,
};

const GITHUB_API: &str = "https://api.github.com";

#[derive(Clone)]
pub struct GitHubClient {
    http: Client,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubUser {
    pub login: String,
    #[serde(default)]
    pub avatar_url: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubRepo {
    pub id: i64,
    pub name: String,
    pub full_name: String,
    pub private: bool,
    pub default_branch: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    pub updated_at: String,
    pub html_url: String,
    pub owner_login: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoInspection {
    pub owner: String,
    pub repo: String,
    pub branch: String,
    pub root_dir: String,
    pub suggested_slug: String,
    pub framework: String,
    pub framework_label: String,
    pub has_dockerfile: bool,
    pub has_compose_yml: bool,
    pub has_dockdeck_workflow: bool,
    pub detected_port: u16,
    pub env_example_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: i64,
    #[serde(default)]
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    pub head_sha: String,
    #[serde(default)]
    pub head_branch: String,
    pub html_url: String,
    pub created_at: String,
    #[serde(default)]
    pub head_commit: Option<HeadCommit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeadCommit {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub author: Option<CommitAuthor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitAuthor {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct BranchHeadCommit {
    pub sha: String,
    pub message: String,
    pub author: String,
    pub etag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStep {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    pub number: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowJob {
    pub id: i64,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
}

#[derive(Debug, Deserialize)]
struct ApiRepo {
    id: i64,
    name: String,
    full_name: String,
    private: bool,
    default_branch: String,
    description: Option<String>,
    language: Option<String>,
    updated_at: String,
    html_url: String,
    owner: ApiRepoOwner,
}

#[derive(Debug, Deserialize)]
struct ApiRepoOwner {
    login: String,
}

#[derive(Debug, Deserialize)]
struct ApiBranch {
    name: String,
}

#[derive(Debug, Deserialize)]
struct ApiContentItem {
    name: String,
    #[serde(rename = "type")]
    item_type: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    encoding: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiRunsResponse {
    #[serde(default)]
    workflow_runs: Vec<WorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct ApiJobsResponse {
    #[serde(default)]
    jobs: Vec<WorkflowJob>,
}

#[derive(Debug, Deserialize)]
struct OAuthTokenResponse {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CommitResponse {
    commit: CommitInfo,
}

#[derive(Debug, Deserialize)]
struct CommitInfo {
    sha: String,
}

impl GitHubClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { http }
    }

    fn authed_get(&self, token: &str, url: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .header("User-Agent", "DockDeck/0.2")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token)
    }

    fn authed_post(&self, token: &str, url: &str) -> reqwest::RequestBuilder {
        self.http
            .post(url)
            .header("User-Agent", "DockDeck/0.2")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token)
    }

    fn authed_put(&self, token: &str, url: &str) -> reqwest::RequestBuilder {
        self.http
            .put(url)
            .header("User-Agent", "DockDeck/0.2")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token)
    }

    fn authed_patch(&self, token: &str, url: &str) -> reqwest::RequestBuilder {
        self.http
            .patch(url)
            .header("User-Agent", "DockDeck/0.2")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token)
    }

    pub async fn exchange_oauth_code(
        &self,
        client_id: &str,
        client_secret: &str,
        code: &str,
        redirect_uri: &str,
    ) -> Result<String> {
        let resp = self
            .http
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .header("User-Agent", "DockDeck/0.2")
            .form(&[
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("code", code),
                ("redirect_uri", redirect_uri),
            ])
            .send()
            .await
            .context("Failed to contact GitHub OAuth endpoint")?;

        let status = resp.status();
        let body: OAuthTokenResponse = resp
            .json()
            .await
            .context("Invalid JSON from GitHub OAuth endpoint")?;

        if !status.is_success() {
            bail!("GitHub OAuth returned HTTP {}", status);
        }

        if let Some(err) = body.error {
            let desc = body.error_description.unwrap_or_default();
            bail!("GitHub OAuth error ({}): {}", err, desc);
        }

        body.access_token
            .filter(|s| !s.trim().is_empty())
            .context("GitHub OAuth did not return an access_token")
    }

    pub async fn get_user(&self, token: &str) -> Result<GitHubUser> {
        let resp = self
            .authed_get(token, &format!("{}/user", GITHUB_API))
            .send()
            .await
            .context("Failed to reach GitHub API /user")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub /user failed ({}): {}", st, txt);
        }
        resp.json::<GitHubUser>()
            .await
            .context("Failed to parse GitHub user response")
    }

    pub async fn list_repos(&self, token: &str) -> Result<Vec<GitHubRepo>> {
        let url = format!(
            "{}/user/repos?sort=updated&per_page=100&affiliation=owner,collaborator,organization_member",
            GITHUB_API
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to fetch repositories from GitHub")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub /user/repos failed ({}): {}", st, txt);
        }
        let raw: Vec<ApiRepo> = resp
            .json()
            .await
            .context("Failed to parse GitHub repositories list")?;

        Ok(raw
            .into_iter()
            .map(|r| GitHubRepo {
                id: r.id,
                name: r.name,
                full_name: r.full_name,
                private: r.private,
                default_branch: r.default_branch,
                description: r.description,
                language: r.language,
                updated_at: r.updated_at,
                html_url: r.html_url,
                owner_login: r.owner.login,
            })
            .collect())
    }

    pub async fn list_branches(&self, token: &str, owner: &str, repo: &str) -> Result<Vec<String>> {
        let url = format!(
            "{}/repos/{}/{}/branches?per_page=100",
            GITHUB_API, owner, repo
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to fetch repository branches")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub branches lookup failed ({}): {}", st, txt);
        }
        let items: Vec<ApiBranch> = resp.json().await.context("Failed to parse branches")?;
        Ok(items.into_iter().map(|b| b.name).collect())
    }

    pub async fn get_file_text(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        branch: &str,
        path: &str,
    ) -> Result<Option<(String, String)>> {
        let clean_path = path.trim().trim_start_matches('/');
        let url = format!(
            "{}/repos/{}/{}/contents/{}?ref={}",
            GITHUB_API,
            owner,
            repo,
            clean_path,
            urlencoding::encode(branch)
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to fetch file from GitHub")?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub file lookup failed ({}): {}", st, txt);
        }
        let item: ApiContentItem = resp.json().await.context("Failed to parse file content")?;
        let decoded = match (item.content, item.encoding.as_deref()) {
            (Some(raw), Some("base64")) => {
                let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(cleaned)
                    .unwrap_or_default();
                String::from_utf8_lossy(&bytes).to_string()
            }
            (Some(raw), _) => raw,
            _ => String::new(),
        };
        Ok(Some((item.sha, decoded)))
    }

    pub async fn inspect_repo(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        branch: &str,
        root_dir: &str,
    ) -> Result<RepoInspection> {
        let clean_root = root_dir.trim().trim_matches('/');
        let dir_url = if clean_root.is_empty() {
            format!(
                "{}/repos/{}/{}/contents?ref={}",
                GITHUB_API,
                owner,
                repo,
                urlencoding::encode(branch)
            )
        } else {
            format!(
                "{}/repos/{}/{}/contents/{}?ref={}",
                GITHUB_API,
                owner,
                repo,
                clean_root,
                urlencoding::encode(branch)
            )
        };

        let resp = self
            .authed_get(token, &dir_url)
            .send()
            .await
            .context("Failed to list repository directory")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub repository inspection failed ({}): {}", st, txt);
        }
        let entries: Vec<ApiContentItem> = resp
            .json()
            .await
            .context("Failed to parse repository directory listing")?;

        let file_names: Vec<String> = entries
            .iter()
            .filter(|e| e.item_type == "file" || e.item_type == "dir")
            .map(|e| e.name.clone())
            .collect();

        let join_root = |name: &str| {
            if clean_root.is_empty() {
                name.to_string()
            } else {
                format!("{}/{}", clean_root, name)
            }
        };

        let has_dockerfile = file_names.iter().any(|n| n.eq_ignore_ascii_case("Dockerfile"));
        let has_compose_yml = file_names
            .iter()
            .any(|n| n == "compose.yml" || n == "docker-compose.yml");

        let package_json = if file_names.iter().any(|n| n == "package.json") {
            self.get_file_text(token, owner, repo, branch, &join_root("package.json"))
                .await
                .ok()
                .flatten()
                .map(|(_, text)| text)
        } else {
            None
        };

        let dockerfile_text = if has_dockerfile {
            self.get_file_text(token, owner, repo, branch, &join_root("Dockerfile"))
                .await
                .ok()
                .flatten()
                .map(|(_, text)| text)
        } else {
            None
        };

        let env_example_keys = if file_names.iter().any(|n| n == ".env.example") {
            self.get_file_text(token, owner, repo, branch, &join_root(".env.example"))
                .await
                .ok()
                .flatten()
                .map(|(_, text)| parse_env_example_keys(&text))
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let has_dockdeck_workflow = self
            .get_file_text(
                token,
                owner,
                repo,
                branch,
                ".github/workflows/dockdeck.yml",
            )
            .await
            .ok()
            .flatten()
            .is_some();

        let fw: DetectedFramework = detect_framework(&file_names, package_json.as_deref());
        let detected_port = dockerfile_text
            .as_deref()
            .and_then(parse_dockerfile_expose)
            .unwrap_or_else(|| fw.default_port());

        Ok(RepoInspection {
            owner: owner.to_string(),
            repo: repo.to_string(),
            branch: branch.to_string(),
            root_dir: clean_root.to_string(),
            suggested_slug: sanitize_repo_slug(repo),
            framework: fw.key().to_string(),
            framework_label: fw.label().to_string(),
            has_dockerfile,
            has_compose_yml,
            has_dockdeck_workflow,
            detected_port,
            env_example_keys,
        })
    }

    /// Creates or updates a file in a GitHub repository. If identical content already exists,
    /// skips the commit and returns `Ok(None)` so callers can dispatch the workflow instead.
    pub async fn upsert_file(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        branch: &str,
        path: &str,
        content: &str,
        message: &str,
    ) -> Result<Option<String>> {
        let existing = self.get_file_text(token, owner, repo, branch, path).await?;
        let existing_sha = if let Some((sha, old_text)) = existing {
            if old_text == content {
                return Ok(None);
            }
            Some(sha)
        } else {
            None
        };

        let encoded = base64::engine::general_purpose::STANDARD.encode(content.as_bytes());
        let url = format!(
            "{}/repos/{}/{}/contents/{}",
            GITHUB_API,
            owner,
            repo,
            path.trim_start_matches('/')
        );

        let mut payload = serde_json::json!({
            "message": message,
            "content": encoded,
            "branch": branch,
        });
        if let Some(sha) = existing_sha {
            payload["sha"] = serde_json::Value::String(sha);
        }

        let resp = self
            .authed_put(token, &url)
            .json(&payload)
            .send()
            .await
            .with_context(|| format!("Failed to commit {} to GitHub", path))?;

        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub contents PUT {} failed ({}): {}", path, st, txt);
        }

        let res: CommitResponse = resp
            .json()
            .await
            .context("Failed to parse GitHub commit response")?;
        Ok(Some(res.commit.sha))
    }

    pub async fn upsert_actions_variable(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        name: &str,
        value: &str,
    ) -> Result<()> {
        let patch_url = format!(
            "{}/repos/{}/{}/actions/variables/{}",
            GITHUB_API, owner, repo, name
        );
        let body = serde_json::json!({ "name": name, "value": value });
        let patch_resp = self
            .authed_patch(token, &patch_url)
            .json(&body)
            .send()
            .await
            .context("Failed to update GitHub Actions variable")?;

        if patch_resp.status().is_success() {
            return Ok(());
        }

        if patch_resp.status().as_u16() == 404 {
            let post_url = format!("{}/repos/{}/{}/actions/variables", GITHUB_API, owner, repo);
            let post_resp = self
                .authed_post(token, &post_url)
                .json(&body)
                .send()
                .await
                .context("Failed to create GitHub Actions variable")?;
            if !post_resp.status().is_success() {
                let st = post_resp.status();
                let txt = post_resp.text().await.unwrap_or_default();
                bail!(
                    "Failed to create GitHub Actions variable {} ({}): {}",
                    name,
                    st,
                    txt
                );
            }
            return Ok(());
        }

        let st = patch_resp.status();
        let txt = patch_resp.text().await.unwrap_or_default();
        bail!(
            "Failed to upsert GitHub Actions variable {} ({}): {}",
            name,
            st,
            txt
        );
    }

    pub async fn dispatch_workflow(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        workflow_file: &str,
        branch: &str,
    ) -> Result<()> {
        let file_name = workflow_file.rsplit('/').next().unwrap_or(workflow_file);
        let url = format!(
            "{}/repos/{}/{}/actions/workflows/{}/dispatches",
            GITHUB_API, owner, repo, file_name
        );
        let resp = self
            .authed_post(token, &url)
            .json(&serde_json::json!({ "ref": branch }))
            .send()
            .await
            .context("Failed to dispatch GitHub Actions workflow")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub workflow_dispatch failed ({}): {}", st, txt);
        }
        Ok(())
    }

    pub async fn list_workflow_runs(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        workflow_file: &str,
        branch: &str,
        per_page: u8,
    ) -> Result<Vec<WorkflowRun>> {
        let file_name = workflow_file.rsplit('/').next().unwrap_or(workflow_file);
        let url = format!(
            "{}/repos/{}/{}/actions/workflows/{}/runs?branch={}&per_page={}",
            GITHUB_API,
            owner,
            repo,
            file_name,
            urlencoding::encode(branch),
            per_page
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to list GitHub Actions runs")?;
        if resp.status().as_u16() == 404 {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub runs query failed ({}): {}", st, txt);
        }
        let body: ApiRunsResponse = resp
            .json()
            .await
            .context("Failed to parse workflow runs")?;
        Ok(body.workflow_runs)
    }

    pub async fn get_workflow_run(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        run_id: i64,
    ) -> Result<WorkflowRun> {
        let url = format!(
            "{}/repos/{}/{}/actions/runs/{}",
            GITHUB_API, owner, repo, run_id
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to fetch workflow run")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub run lookup failed ({}): {}", st, txt);
        }
        resp.json::<WorkflowRun>()
            .await
            .context("Failed to parse workflow run")
    }

    pub async fn get_workflow_run_jobs(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        run_id: i64,
    ) -> Result<Vec<WorkflowJob>> {
        let url = format!(
            "{}/repos/{}/{}/actions/runs/{}/jobs",
            GITHUB_API, owner, repo, run_id
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to fetch workflow run jobs")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub jobs lookup failed ({}): {}", st, txt);
        }
        let body: ApiJobsResponse = resp.json().await.context("Failed to parse workflow jobs")?;
        Ok(body.jobs)
    }

    /// Fetches the head commit of a branch with optional `If-None-Match` ETag conditional request.
    /// Returns `Ok(None)` when GitHub responds `304 Not Modified` (costs 0 API rate-limit quota).
    pub async fn get_branch_head_commit(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        branch: &str,
        if_none_match: Option<&str>,
    ) -> Result<Option<BranchHeadCommit>> {
        let url = format!(
            "{}/repos/{}/{}/commits/{}",
            GITHUB_API,
            owner,
            repo,
            urlencoding::encode(branch)
        );
        let mut req = self.authed_get(token, &url);
        if let Some(etag) = if_none_match.filter(|s| !s.trim().is_empty()) {
            req = req.header("If-None-Match", etag);
        }
        let resp = req
            .send()
            .await
            .context("Failed to fetch branch head commit")?;

        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub commit lookup failed ({}): {}", st, txt);
        }

        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        #[derive(Deserialize)]
        struct ApiCommitInnerAuthor {
            #[serde(default)]
            name: String,
        }
        #[derive(Deserialize)]
        struct ApiCommitInner {
            #[serde(default)]
            message: String,
            #[serde(default)]
            author: Option<ApiCommitInnerAuthor>,
        }
        #[derive(Deserialize)]
        struct ApiBranchCommit {
            sha: String,
            commit: ApiCommitInner,
        }

        let parsed: ApiBranchCommit = resp
            .json()
            .await
            .context("Failed to parse branch commit payload")?;
        let message = parsed
            .commit
            .message
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        let author = parsed
            .commit
            .author
            .map(|a| a.name)
            .unwrap_or_default();

        Ok(Some(BranchHeadCommit {
            sha: parsed.sha,
            message,
            author,
            etag,
        }))
    }

    /// Downloads a compressed `.tar.gz` archive of the repository at `ref_or_sha`.
    pub async fn download_tarball(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        ref_or_sha: &str,
    ) -> Result<Vec<u8>> {
        let url = format!(
            "{}/repos/{}/{}/tarball/{}",
            GITHUB_API,
            owner,
            repo,
            urlencoding::encode(ref_or_sha)
        );
        let resp = self
            .authed_get(token, &url)
            .send()
            .await
            .context("Failed to download repository tarball")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub tarball download failed ({}): {}", st, txt);
        }
        let bytes = resp
            .bytes()
            .await
            .context("Failed to read repository tarball bytes")?;
        Ok(bytes.to_vec())
    }

    /// Registers a GitHub `push` webhook on the target repository for instant webhook deploys.
    pub async fn create_repo_webhook(
        &self,
        token: &str,
        owner: &str,
        repo: &str,
        webhook_url: &str,
        secret: &str,
    ) -> Result<i64> {
        let url = format!("{}/repos/{}/{}/hooks", GITHUB_API, owner, repo);
        let payload = serde_json::json!({
            "name": "web",
            "active": true,
            "events": ["push"],
            "config": {
                "url": webhook_url,
                "content_type": "json",
                "secret": secret,
                "insecure_ssl": "0"
            }
        });
        let resp = self
            .authed_post(token, &url)
            .json(&payload)
            .send()
            .await
            .context("Failed to register GitHub webhook")?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            bail!("GitHub webhook registration failed ({}): {}", st, txt);
        }
        #[derive(Deserialize)]
        struct HookResp {
            id: i64,
        }
        let hook: HookResp = resp
            .json()
            .await
            .context("Failed to parse GitHub webhook response")?;
        Ok(hook.id)
    }
}

pub async fn get_setting(
    pool: &SqlitePool,
    crypto: &CryptoService,
    key: &str,
) -> Result<Option<String>> {
    let row: Option<(Vec<u8>,)> =
        sqlx::query_as("SELECT value_encrypted FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    match row {
        Some((blob,)) => Ok(Some(crypto.decrypt(&blob)?)),
        None => Ok(None),
    }
}

pub async fn upsert_setting(
    pool: &SqlitePool,
    crypto: &CryptoService,
    key: &str,
    value: &str,
) -> Result<()> {
    let enc = crypto.encrypt(value)?;
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        r#"
        INSERT INTO settings (key, value_encrypted, updated_at)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(key) DO UPDATE SET
            value_encrypted = excluded.value_encrypted,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(key)
    .bind(&enc)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn save_github_connection(
    pool: &SqlitePool,
    crypto: &CryptoService,
    token: &str,
    user: &GitHubUser,
) -> Result<()> {
    upsert_setting(pool, crypto, "github_token", token).await?;
    upsert_setting(pool, crypto, "github_username", &user.login).await?;
    upsert_setting(pool, crypto, "github_avatar_url", &user.avatar_url).await?;

    // Auto-populate GHCR pull credentials if not already set by user
    let existing_ghcr = get_setting(pool, crypto, "ghcr_token")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    if existing_ghcr.trim().is_empty() {
        upsert_setting(pool, crypto, "ghcr_username", &user.login).await?;
        upsert_setting(pool, crypto, "ghcr_token", token).await?;
    }
    Ok(())
}

pub async fn load_github_token(pool: &SqlitePool, crypto: &CryptoService) -> Option<String> {
    get_setting(pool, crypto, "github_token")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}
