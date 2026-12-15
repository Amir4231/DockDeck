use serde::{Deserialize, Serialize};
use sqlx::FromRow;

pub const PROJECT_SELECT_COLS: &str = "\
    id, name, slug, repo_url, image_ref, compose_mode, custom_compose_yaml, \
    memory_limit_mb, cpu_limit, auto_deploy, auto_deploy_interval_secs, last_image_digest, \
    github_owner, github_repo, github_branch, root_dir, framework, workflow_path, \
    last_workflow_run_id, github_auto_wired, build_mode, github_webhook_id, \
    webhook_secret_hash, webhook_token_encrypted, created_at, updated_at";

pub const DEPLOYMENT_SELECT_COLS: &str = "\
    id, project_id, image_tag, trigger_source, status, logs, started_at, finished_at, \
    commit_sha, commit_message, commit_author, github_run_id, github_run_url, stage, \
    build_mode, duration_ms";

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub repo_url: String,
    pub image_ref: String,
    pub compose_mode: String,
    pub custom_compose_yaml: String,
    pub memory_limit_mb: Option<i64>,
    pub cpu_limit: String,
    pub auto_deploy: i64,
    pub auto_deploy_interval_secs: i64,
    pub last_image_digest: String,
    pub github_owner: String,
    pub github_repo: String,
    pub github_branch: String,
    pub root_dir: String,
    pub framework: String,
    pub workflow_path: String,
    pub last_workflow_run_id: i64,
    pub github_auto_wired: i64,
    pub build_mode: String,
    pub github_webhook_id: Option<i64>,
    #[serde(skip_serializing)]
    pub webhook_secret_hash: String,
    #[serde(skip_serializing)]
    pub webhook_token_encrypted: Vec<u8>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct ProjectRoute {
    pub id: i64,
    pub project_id: i64,
    pub subdomain: String,
    pub container_service: String,
    pub internal_port: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct EnvVarRow {
    pub id: i64,
    #[allow(dead_code)]
    pub project_id: i64,
    pub key: String,
    pub value_encrypted: Vec<u8>,
    pub is_build_arg: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvVarView {
    pub id: i64,
    pub key: String,
    pub masked_value: String,
    pub is_build_arg: bool,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Deployment {
    pub id: i64,
    pub project_id: i64,
    pub image_tag: String,
    pub trigger_source: String,
    pub status: String,
    pub logs: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub commit_sha: String,
    pub commit_message: String,
    pub commit_author: String,
    pub github_run_id: Option<i64>,
    pub github_run_url: String,
    pub stage: String,
    pub build_mode: String,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct ManagedDatabase {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub engine: String,
    pub version: String,
    pub container_name: String,
    pub db_name: String,
    pub db_user: String,
    #[serde(skip_serializing)]
    pub password_encrypted: Vec<u8>,
    pub internal_port: i64,
    pub host_port: Option<i64>,
    pub memory_limit_mb: i64,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedDatabaseView {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub engine: String,
    pub engine_label: String,
    pub version: String,
    pub container_name: String,
    pub db_name: String,
    pub db_user: String,
    pub internal_port: i64,
    pub host_port: Option<i64>,
    pub memory_limit_mb: i64,
    pub status: String,
    pub status_label: String,
    pub status_class: String,
    pub live_running: bool,
    pub default_env_key: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GlobalSettings {
    pub base_domain: String,
    pub registry_host: String,
    pub ghcr_username: String,
    pub ghcr_token_set: bool,
    pub proxy_network: String,
    pub traefik_entrypoint: String,
    pub panel_tailscale_url: String,
    pub node_display_name: String,
    pub auth_enabled: bool,
    pub auth_username: String,
    pub github_connected: bool,
    pub github_username: String,
    pub github_avatar_url: String,
    pub github_oauth_configured: bool,
    pub github_oauth_client_id: String,
    pub github_oauth_callback_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostTelemetry {
    pub machine_model: String,
    pub machine_os: String,
    pub machine_badge: String,
    pub cpu_percent: f32,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub ram_percent: u8,
    pub disk_free_gb: f64,
    pub disk_total_gb: f64,
    pub disk_used_percent: u8,
    pub battery_percent: Option<u8>,
    pub battery_status: Option<String>,
    pub docker_connected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ContainerHealth {
    Running,
    Degraded,
    Stopped,
    NotDeployed,
    DockerOffline,
}

impl ContainerHealth {
    pub fn label(self) -> &'static str {
        match self {
            ContainerHealth::Running => "Running",
            ContainerHealth::Degraded => "Degraded",
            ContainerHealth::Stopped => "Stopped",
            ContainerHealth::NotDeployed => "Not deployed",
            ContainerHealth::DockerOffline => "Docker offline",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            ContainerHealth::Running => "ledger-tag-emerald",
            ContainerHealth::Degraded => "ledger-tag-amber",
            ContainerHealth::Stopped => "ledger-tag-slate",
            ContainerHealth::NotDeployed => "ledger-tag-slate",
            ContainerHealth::DockerOffline => "ledger-tag-crimson",
        }
    }

    pub fn filter_key(self) -> &'static str {
        match self {
            ContainerHealth::Running => "running",
            ContainerHealth::Degraded => "degraded",
            ContainerHealth::Stopped => "stopped",
            ContainerHealth::NotDeployed => "not_deployed",
            ContainerHealth::DockerOffline => "offline",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectCardView {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub compose_mode_label: String,
    pub github_repo_full: String,
    pub github_branch: String,
    pub framework: String,
    pub auto_deploy: bool,
    pub primary_url: Option<String>,
    pub primary_host: Option<String>,
    pub extra_routes_count: usize,
    pub routes: Vec<RouteDisplay>,
    pub container_status: ContainerHealth,
    pub container_status_label: String,
    pub container_status_class: String,
    pub container_filter_key: String,
    pub container_count: usize,
    pub running_count: usize,
    pub last_deploy_status_label: String,
    pub last_deploy_status_class: String,
    pub last_deploy_time: String,
    pub last_commit_sha: String,
    pub last_commit_message: String,
    pub is_deploying: bool,
    pub build_mode: String,
    pub build_mode_label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteDisplay {
    pub subdomain: String,
    pub fqdn: String,
    pub url: String,
    pub container_service: String,
    pub internal_port: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeploymentView {
    pub id: i64,
    pub image_tag: String,
    pub trigger_source: String,
    pub trigger_label: String,
    pub status: String,
    pub status_label: String,
    pub status_class: String,
    pub stage: String,
    pub commit_sha: String,
    pub commit_message: String,
    pub commit_author: String,
    pub github_run_id: Option<i64>,
    pub github_run_url: String,
    pub started_at: String,
    pub finished_at: String,
    pub logs: String,
    pub build_mode: String,
    pub duration_ms: Option<i64>,
    pub duration_label: String,
}

/// Centralized human-readable formatting helpers (never expose raw DB enums in UI).
pub fn format_compose_mode(mode: &str) -> &'static str {
    match mode {
        "simple_image" => "Simple Image",
        "custom_compose" => "Custom Compose",
        _ => "Simple Image",
    }
}

pub fn format_build_mode(mode: &str) -> &'static str {
    match mode {
        "local_buildkit" => "Local BuildKit",
        "github_actions" => "GitHub Actions",
        "upload" => "Drag & Drop",
        "prebuilt_image" => "Docker Image",
        _ => "Local BuildKit",
    }
}

pub fn format_duration_ms(ms: Option<i64>) -> String {
    let Some(v) = ms else {
        return String::new();
    };
    if v <= 0 {
        return String::new();
    }
    if v < 1000 {
        return format!("{}ms", v);
    }
    let total_secs = v as f64 / 1000.0;
    if total_secs < 60.0 {
        return format!("{:.1}s", total_secs);
    }
    let mins = (total_secs / 60.0).floor() as i64;
    let rem_secs = (total_secs % 60.0).round() as i64;
    format!("{}m {}s", mins, rem_secs)
}

pub fn format_deploy_status(status: &str) -> (&'static str, &'static str) {
    match status {
        "success" => ("Succeeded", "ledger-tag-emerald"),
        "running" => ("Deploying", "ledger-tag-amber"),
        "queued" => ("Queued", "ledger-tag-amber"),
        "failed" => ("Failed", "ledger-tag-crimson"),
        "cancelled" => ("Cancelled", "ledger-tag-slate"),
        _ => ("Never deployed", "ledger-tag-slate"),
    }
}

pub fn format_trigger_source(source: &str) -> &'static str {
    match source {
        "import" => "Initial Import",
        "github_push" => "GitHub Push",
        "github_webhook" => "GitHub Push",
        "git_poll" => "Auto Sync",
        "drag_drop" => "Drag & Drop",
        "rollback" => "Rollback",
        "webhook" => "Webhook",
        "auto_poll" => "Auto-Deploy (Image Poll)",
        "manual" => "Manual Deploy",
        _ => "Manual Deploy",
    }
}

pub fn format_timestamp_short(iso: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(iso) {
        dt.format("%Y-%m-%d %H:%M UTC").to_string()
    } else {
        iso.to_string()
    }
}

pub fn mask_secret(value: &str) -> String {
    if value.is_empty() {
        return "(empty)".to_string();
    }
    let len = value.chars().count();
    if len <= 4 {
        return "••••".to_string();
    }
    let tail: String = value.chars().skip(len - 3).collect();
    format!("••••••••{}", tail)
}

/// Natural alphanumeric sort comparator so `app-2` comes before `app-10`.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();

    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(&ac), Some(&bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut an = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        an.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut bn = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        bn.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let a_num = an.parse::<u128>().unwrap_or(0);
                let b_num = bn.parse::<u128>().unwrap_or(0);
                match a_num.cmp(&b_num) {
                    std::cmp::Ordering::Equal => continue,
                    other => return other,
                }
            }
            (Some(&ac), Some(&bc)) => {
                let ord = ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}
