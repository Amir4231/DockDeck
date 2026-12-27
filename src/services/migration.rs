use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::str::FromStr;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::services::migration_domain::{is_migration_standby, migration_dir};
use crate::services::system_control::{HELPER_INSTALL_COMMAND, HELPER_PATH};

const MAX_LOG_TAIL_LINES: usize = 120;
const MAX_LOG_TAIL_BYTES: usize = 16 * 1024;
const CONFLICT_EXIT_CODE: i32 = 9;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationInventoryItem {
    pub id: String,
    pub category: String,
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "default_true")]
    pub selected_by_default: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationScanResponse {
    pub helper_ready: bool,
    #[serde(default)]
    pub helper_install_command: String,
    #[serde(default)]
    pub current_domain: String,
    #[serde(default)]
    pub total_estimated_bytes: u64,
    #[serde(default)]
    pub local_images_bytes: u64,
    #[serde(default)]
    pub items: Vec<MigrationInventoryItem>,
    #[serde(default)]
    pub excluded_auto: Vec<String>,
    #[serde(default)]
    pub status: Option<MigrationStatusResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationPreflightRequest {
    pub target_host: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_ssh_user")]
    pub ssh_user: String,
    pub ssh_password: String,
    #[serde(default)]
    pub required_bytes: u64,
}

fn default_ssh_port() -> u16 {
    22
}

fn default_ssh_user() -> String {
    "root".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationPreflightResponse {
    pub ok: bool,
    #[serde(default)]
    pub os_name: String,
    #[serde(default)]
    pub os_id: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpu_cores: u32,
    #[serde(default)]
    pub ram_total_mb: u64,
    #[serde(default)]
    pub disk_free_bytes: u64,
    #[serde(default)]
    pub required_bytes: u64,
    #[serde(default)]
    pub docker_installed: bool,
    #[serde(default)]
    pub dockdeck_exists: bool,
    #[serde(default)]
    pub internet_ok: bool,
    #[serde(default)]
    pub host_fingerprint: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationStartRequest {
    pub target_host: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_ssh_user")]
    pub ssh_user: String,
    pub ssh_password: String,
    #[serde(default)]
    pub selected_ids: Vec<String>,
    #[serde(default)]
    pub domain_mode: String, // "keep" | "new"
    #[serde(default)]
    pub new_domain: Option<String>,
    #[serde(default = "default_true")]
    pub dual_host: bool,
    #[serde(default = "default_true")]
    pub rewrite_env_urls: bool,
    #[serde(default)]
    pub cloudflare_token: Option<String>,
    #[serde(default)]
    pub tailscale_auth_key: Option<String>,
    #[serde(default)]
    pub overwrite_existing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationStageStatus {
    pub id: String,
    pub label: String,
    pub status: String, // pending | running | done | failed | skipped
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationDnsStatus {
    #[serde(default)]
    pub mode: String, // keep | pending_nameservers | synced | manual_checklist | error
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub old_domain: String,
    #[serde(default)]
    pub dual_host: bool,
    #[serde(default)]
    pub nameservers: Vec<String>,
    #[serde(default)]
    pub tunnel_id: String,
    #[serde(default)]
    pub host_mappings: Vec<(String, String)>,
    #[serde(default)]
    pub updated_records: Vec<String>,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationStatusResponse {
    pub status: String, // idle | running | completed | rolled_back | failed | manual_intervention_required
    #[serde(default)]
    pub job_id: String,
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub current_stage: String,
    #[serde(default)]
    pub past_downtime: bool,
    #[serde(default)]
    pub standby_active: bool,
    #[serde(default)]
    pub target_panel_url: String,
    #[serde(default)]
    pub tailscale_ip: String,
    #[serde(default)]
    pub tailscale_login_hint: String,
    #[serde(default)]
    pub stages: Vec<MigrationStageStatus>,
    #[serde(default)]
    pub log_tail: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub dns: Option<MigrationDnsStatus>,
    #[serde(default)]
    pub skipped_items: Vec<String>,
    #[serde(default)]
    pub changed_env_keys: Vec<String>,
    #[serde(default)]
    pub health_summary: Vec<String>,
}

impl Default for MigrationStatusResponse {
    fn default() -> Self {
        Self {
            status: "idle".to_string(),
            job_id: String::new(),
            target_host: String::new(),
            started_at: String::new(),
            updated_at: String::new(),
            current_stage: String::new(),
            past_downtime: false,
            standby_active: false,
            target_panel_url: String::new(),
            tailscale_ip: String::new(),
            tailscale_login_hint: String::new(),
            stages: Vec::new(),
            log_tail: String::new(),
            error: None,
            dns: None,
            skipped_items: Vec::new(),
            changed_env_keys: Vec::new(),
            health_summary: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationSyncDnsRequest {
    pub new_domain: String,
    #[serde(default)]
    pub old_domain: String,
    #[serde(default = "default_true")]
    pub dual_host: bool,
    pub cloudflare_token: String,
    #[serde(default)]
    pub hostnames: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationSyncDnsResponse {
    pub zone_status: String, // active | pending | error
    #[serde(default)]
    pub nameservers: Vec<String>,
    #[serde(default)]
    pub updated_records: Vec<String>,
    #[serde(default)]
    pub tunnel_updated: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationRollbackRequest {
    #[serde(default)]
    pub force: bool,
}

pub fn validate_target_host(host: &str) -> AppResult<String> {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(AppError::Validation("Target host is required".to_string()));
    }
    if trimmed.starts_with('-') {
        return Err(AppError::Validation(
            "Target host must not start with '-'".to_string(),
        ));
    }
    if IpAddr::from_str(trimmed).is_ok() {
        return Ok(trimmed.to_string());
    }
    if trimmed.contains("..") {
        return Err(AppError::Validation(
            "Target host contains invalid '..' sequence".to_string(),
        ));
    }
    let re = Regex::new(r"^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$")
        .expect("valid host regex");
    if !re.is_match(trimmed) {
        return Err(AppError::Validation(
            "Target host must be a valid IPv4, IPv6, or hostname".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_ssh_port(port: u16) -> AppResult<u16> {
    if port == 0 {
        return Err(AppError::Validation(
            "SSH port must be between 1 and 65535".to_string(),
        ));
    }
    Ok(port)
}

pub fn validate_ssh_user(user: &str) -> AppResult<String> {
    let trimmed = user.trim();
    let re = Regex::new(r"^[a-z_][a-z0-9_-]{0,31}$").expect("valid user regex");
    if !re.is_match(trimmed) {
        return Err(AppError::Validation(
            "SSH username must be a valid Linux account name".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_domain(domain: &str) -> AppResult<String> {
    let trimmed = domain.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(AppError::Validation("Domain is required".to_string()));
    }
    if trimmed.contains("://") || trimmed.contains('/') || trimmed.starts_with('-') {
        return Err(AppError::Validation(
            "Enter a bare domain name without http:// or paths (e.g. mydomain.my)".to_string(),
        ));
    }
    let re = Regex::new(
        r"^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)+$",
    )
    .expect("valid domain regex");
    if !re.is_match(&trimmed) {
        return Err(AppError::Validation(
            "Domain must be a valid FQDN (e.g. example.com or mydomain.my)".to_string(),
        ));
    }
    Ok(trimmed)
}

pub fn validate_job_selection(ids: &[String]) -> AppResult<Vec<String>> {
    let name_re = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$").expect("valid name regex");
    let unit_re = Regex::new(r"^[A-Za-z0-9@._-]{1,120}\.(service|timer)$").expect("valid unit regex");
    let mut out = Vec::with_capacity(ids.len());
    for raw in ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("..") {
            return Err(AppError::Validation(format!(
                "Invalid inventory item identifier: {}",
                trimmed
            )));
        }
        let valid = match trimmed {
            "dockdeck_core" | "dockdeck_apps" | "local_images" | "cloudflared_host"
            | "hermes_agent" | "extra:crontabs" => true,
            s if s.starts_with("vol:") => name_re.is_match(&s[4..]),
            s if s.starts_with("ctr:") => name_re.is_match(&s[4..]),
            s if s.starts_with("unit:") => {
                let unit = &s[5..];
                unit_re.is_match(unit)
                    && unit != "homelab-panel.service"
                    && unit != "dockdeck-battery-thresholds.service"
            }
            s if s.starts_with("dir:") => {
                let path = &s[4..];
                let allowed_srv = path
                    .strip_prefix("/srv/")
                    .is_some_and(|rest| !rest.contains('/') && !rest.is_empty() && rest != "dockdeck" && rest != "apps");
                let allowed_opt = path
                    .strip_prefix("/opt/")
                    .is_some_and(|rest| !rest.contains('/') && !rest.is_empty() && rest != "containerd");
                (allowed_srv || allowed_opt) && !path.contains('\0')
            }
            _ => false,
        };
        if !valid {
            return Err(AppError::Validation(format!(
                "Inventory item '{}' is not allowed",
                trimmed
            )));
        }
        out.push(trimmed.to_string());
    }
    Ok(out)
}

pub fn is_status_active(status: &str) -> bool {
    matches!(status, "running" | "starting" | "stopping")
}

fn read_bounded_log_tail(log_path: &PathBuf) -> String {
    let Ok(bytes) = fs::read(log_path) else {
        return String::new();
    };
    let slice = if bytes.len() > MAX_LOG_TAIL_BYTES {
        &bytes[bytes.len() - MAX_LOG_TAIL_BYTES..]
    } else {
        &bytes[..]
    };
    let text = String::from_utf8_lossy(slice);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > MAX_LOG_TAIL_LINES {
        lines[lines.len() - MAX_LOG_TAIL_LINES..].join("\n")
    } else {
        text.into_owned()
    }
}

#[derive(Clone)]
pub struct MigrationService {
    data_dir: PathBuf,
}

impl MigrationService {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    pub fn helper_supports_migration(&self) -> bool {
        if !cfg!(target_os = "linux") {
            return false;
        }
        let Ok(content) = fs::read_to_string(HELPER_PATH) else {
            return false;
        };
        content.contains("migrate-scan")
            && std::path::Path::new("/usr/local/sbin/dockdeck-migrate-worker").exists()
    }

    pub fn status(&self) -> MigrationStatusResponse {
        let mdir = migration_dir(&self.data_dir);
        let status_path = mdir.join("status.json");
        let log_path = mdir.join("migrate.log");
        let standby = is_migration_standby(&self.data_dir);

        let mut resp = fs::read_to_string(&status_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<MigrationStatusResponse>(&raw).ok())
            .unwrap_or_default();

        resp.standby_active = standby;
        if resp.log_tail.is_empty() {
            resp.log_tail = read_bounded_log_tail(&log_path);
        }
        resp
    }

    async fn run_helper_json(
        &self,
        args: &[&str],
        stdin_json: Option<String>,
    ) -> AppResult<String> {
        if !cfg!(target_os = "linux") {
            return Err(AppError::ServiceUnavailable(
                "VPS migration requires running DockDeck on a Linux host with the updated dockdeck-sysctl-helper."
                    .to_string(),
            ));
        }
        if !self.helper_supports_migration() {
            return Err(AppError::ServiceUnavailable(format!(
                "Migration helper is not installed or outdated. Run: {}",
                HELPER_INSTALL_COMMAND
            )));
        }

        let mut cmd = Command::new("sudo");
        cmd.arg("-n").arg(HELPER_PATH).args(args);
        cmd.stdin(if stdin_json.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to spawn helper: {}", e)))?;

        if let Some(payload) = stdin_json {
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(payload.as_bytes())
                    .await
                    .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed writing stdin: {}", e)))?;
                let _ = stdin.shutdown().await;
            }
        }

        let output = child
            .wait_with_output()
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Helper execution error: {}", e)))?;

        if !output.status.success() {
            let code = output.status.code().unwrap_or(-1);
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            if code == CONFLICT_EXIT_CODE {
                return Err(AppError::Conflict(if detail.is_empty() {
                    "Another migration job is already running.".to_string()
                } else {
                    detail
                }));
            }
            return Err(AppError::BadGateway(if detail.is_empty() {
                format!("Migration helper exited with status {}", code)
            } else {
                detail
            }));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub async fn scan(&self, current_domain: &str) -> AppResult<MigrationScanResponse> {
        let status = self.status();
        if !self.helper_supports_migration() {
            return Ok(MigrationScanResponse {
                helper_ready: false,
                helper_install_command: HELPER_INSTALL_COMMAND.to_string(),
                current_domain: current_domain.to_string(),
                status: Some(status),
                ..Default::default()
            });
        }
        let raw = self.run_helper_json(&["migrate-scan"], None).await?;
        let mut resp: MigrationScanResponse = serde_json::from_str(&raw).map_err(|e| {
            AppError::BadGateway(format!("Invalid migration scan output from helper: {}", e))
        })?;
        resp.helper_ready = true;
        resp.helper_install_command = HELPER_INSTALL_COMMAND.to_string();
        if resp.current_domain.is_empty() {
            resp.current_domain = current_domain.to_string();
        }
        resp.status = Some(status);
        Ok(resp)
    }

    pub async fn preflight(
        &self,
        mut req: MigrationPreflightRequest,
    ) -> AppResult<MigrationPreflightResponse> {
        req.target_host = validate_target_host(&req.target_host)?;
        req.ssh_port = validate_ssh_port(req.ssh_port)?;
        req.ssh_user = validate_ssh_user(&req.ssh_user)?;
        if req.ssh_password.is_empty() {
            return Err(AppError::Validation("SSH password is required".to_string()));
        }
        let payload = serde_json::to_string(&req)
            .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
        let raw = self
            .run_helper_json(&["migrate-preflight"], Some(payload))
            .await?;
        serde_json::from_str(&raw).map_err(|e| {
            AppError::BadGateway(format!("Invalid preflight response from helper: {}", e))
        })
    }

    pub async fn start(
        &self,
        mut req: MigrationStartRequest,
        old_domain: &str,
    ) -> AppResult<MigrationStatusResponse> {
        req.target_host = validate_target_host(&req.target_host)?;
        req.ssh_port = validate_ssh_port(req.ssh_port)?;
        req.ssh_user = validate_ssh_user(&req.ssh_user)?;
        if req.ssh_password.is_empty() {
            return Err(AppError::Validation("SSH password is required".to_string()));
        }
        req.selected_ids = validate_job_selection(&req.selected_ids)?;

        let current = self.status();
        if is_status_active(&current.status) {
            return Err(AppError::Conflict(
                "A VPS migration job is already running.".to_string(),
            ));
        }

        let mode = if req.domain_mode.trim().eq_ignore_ascii_case("new") {
            let nd = req
                .new_domain
                .as_deref()
                .ok_or_else(|| AppError::Validation("New domain is required".to_string()))?;
            req.new_domain = Some(validate_domain(nd)?);
            "new"
        } else {
            req.new_domain = None;
            "keep"
        };
        req.domain_mode = mode.to_string();

        let safe_old_domain = if old_domain.trim().is_empty() {
            String::new()
        } else {
            validate_domain(old_domain)?
        };

        let payload = serde_json::json!({
            "target_host": req.target_host,
            "ssh_port": req.ssh_port,
            "ssh_user": req.ssh_user,
            "ssh_password": req.ssh_password,
            "selected_ids": req.selected_ids,
            "domain_mode": req.domain_mode,
            "old_domain": safe_old_domain,
            "new_domain": req.new_domain,
            "dual_host": req.dual_host,
            "rewrite_env_urls": req.rewrite_env_urls,
            "cloudflare_token": req.cloudflare_token.unwrap_or_default().trim().to_string(),
            "tailscale_auth_key": req.tailscale_auth_key.unwrap_or_default().trim().to_string(),
            "overwrite_existing": req.overwrite_existing,
        });

        let _ = self
            .run_helper_json(&["migrate-start"], Some(payload.to_string()))
            .await?;
        Ok(self.status())
    }

    pub async fn cancel(&self) -> AppResult<MigrationStatusResponse> {
        let _ = self.run_helper_json(&["migrate-cancel"], None).await?;
        Ok(self.status())
    }

    pub async fn rollback(&self, force: bool) -> AppResult<MigrationStatusResponse> {
        let args: &[&str] = if force {
            &["migrate-rollback", "--force"]
        } else {
            &["migrate-rollback"]
        };
        let _ = self.run_helper_json(args, None).await?;
        Ok(self.status())
    }

    pub async fn sync_dns(
        &self,
        mut req: MigrationSyncDnsRequest,
    ) -> AppResult<MigrationSyncDnsResponse> {
        req.new_domain = validate_domain(&req.new_domain)?;
        if !req.old_domain.trim().is_empty() {
            req.old_domain = validate_domain(&req.old_domain)?;
        }
        let mut clean_hosts = Vec::with_capacity(req.hostnames.len());
        for h in &req.hostnames {
            if !h.trim().is_empty() {
                clean_hosts.push(validate_domain(h)?);
            }
        }
        req.hostnames = clean_hosts;
        if req.cloudflare_token.trim().is_empty() {
            return Err(AppError::Validation(
                "One-time Cloudflare API token is required to sync DNS".to_string(),
            ));
        }
        let payload = serde_json::to_string(&req)
            .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
        let raw = self
            .run_helper_json(&["migrate-sync-dns"], Some(payload))
            .await?;
        serde_json::from_str(&raw).map_err(|e| {
            AppError::BadGateway(format!("Invalid DNS sync response from helper: {}", e))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dockdeck-mig-svc-{}-{}",
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_validate_target_host_rejects_injection() {
        assert!(validate_target_host("-oProxyCommand=id").is_err());
        assert!(validate_target_host("1.2.3.4;rm").is_err());
        assert!(validate_target_host("host name").is_err());
        assert!(validate_target_host("").is_err());
        assert!(validate_target_host("a..b").is_err());
        assert_eq!(validate_target_host("103.24.10.5").unwrap(), "103.24.10.5");
        assert_eq!(validate_target_host("2001:db8::1").unwrap(), "2001:db8::1");
        assert_eq!(
            validate_target_host("vps.example.com").unwrap(),
            "vps.example.com"
        );
    }

    #[test]
    fn test_validate_ssh_port_bounds() {
        assert!(validate_ssh_port(0).is_err());
        assert_eq!(validate_ssh_port(22).unwrap(), 22);
        assert_eq!(validate_ssh_port(2222).unwrap(), 2222);
        assert_eq!(validate_ssh_port(65535).unwrap(), 65535);
    }

    #[test]
    fn test_validate_ssh_user_rules() {
        assert_eq!(validate_ssh_user("root").unwrap(), "root");
        assert_eq!(validate_ssh_user("amir").unwrap(), "amir");
        assert_eq!(validate_ssh_user("ubuntu_1").unwrap(), "ubuntu_1");
        assert!(validate_ssh_user("-root").is_err());
        assert!(validate_ssh_user("root;id").is_err());
        assert!(validate_ssh_user("").is_err());
        assert!(validate_ssh_user("a b").is_err());
    }

    #[test]
    fn test_validate_domain_rules() {
        assert_eq!(validate_domain("amirdevs.org").unwrap(), "amirdevs.org");
        assert_eq!(validate_domain("mynewsite.my").unwrap(), "mynewsite.my");
        assert!(validate_domain("https://foo.com").is_err());
        assert!(validate_domain("foo/bar").is_err());
        assert!(validate_domain("-bad.com").is_err());
        assert!(validate_domain("localhost").is_err());
    }

    #[test]
    fn test_status_defaults_to_idle_when_missing_or_corrupt() {
        let dir = temp_dir("status");
        let svc = MigrationService::new(dir.clone());
        let st = svc.status();
        assert_eq!(st.status, "idle");
        assert!(st.stages.is_empty());
        assert!(!st.standby_active);

        let mdir = dir.join("migration");
        std::fs::create_dir_all(&mdir).unwrap();
        std::fs::write(mdir.join("status.json"), "{broken json").unwrap();
        let st2 = svc.status();
        assert_eq!(st2.status, "idle");
        assert!(st2.stages.is_empty());
        assert!(!st2.standby_active);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_start_conflict_guard() {
        assert!(is_status_active("running"));
        assert!(!is_status_active("completed"));
        assert!(!is_status_active("idle"));
        assert!(!is_status_active("failed"));
        assert!(!is_status_active("rolled_back"));
    }

    #[test]
    fn test_validate_job_selection_enforces_strict_allowlist() {
        let valid = vec![
            "dockdeck_core".to_string(),
            "dockdeck_apps".to_string(),
            "local_images".to_string(),
            "cloudflared_host".to_string(),
            "hermes_agent".to_string(),
            "extra:crontabs".to_string(),
            "vol:postgres_data".to_string(),
            "ctr:traefik".to_string(),
            "dir:/srv/backups".to_string(),
            "dir:/opt/mytool".to_string(),
            "unit:my-app.service".to_string(),
        ];
        assert_eq!(validate_job_selection(&valid).unwrap().len(), valid.len());

        for bad in [
            "dir:/var/lib/tailscale",
            "dir:/etc/ssh",
            "dir:/etc",
            "dir:/srv/dockdeck",
            "dir:/srv/apps",
            "dir:/opt/containerd",
            "dir:/srv/nested/deep",
            "dir:/srv/../etc",
            "vol:foo/bar",
            "unit:homelab-panel.service",
            "unit:foo/bar.service",
            "unit:../evil.service",
            "unknown:thing",
        ] {
            assert!(
                validate_job_selection(&[bad.to_string()]).is_err(),
                "expected rejection for {bad}"
            );
        }
    }
}
