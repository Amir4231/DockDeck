use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use sysinfo::{ProcessesToUpdate, System};
use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::services::crypto::CryptoService;
use crate::services::docker::{DockerDiskSummary, DockerService};
use crate::services::github::{get_setting, upsert_setting};
use crate::services::telemetry::{ThermalReading, discover_battery_dir};

pub const HELPER_PATH: &str = "/usr/local/sbin/dockdeck-sysctl-helper";
pub const HELPER_INSTALL_COMMAND: &str =
    "curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install-sysctl-helper.sh | sudo bash";
const POWER_AUTOMATION_KEY: &str = "system_power_automation";

#[derive(Debug, Clone, Serialize, Default)]
pub struct SystemCapabilities {
    pub is_linux: bool,
    pub helper_installed: bool,
    pub battery_present: bool,
    pub battery_thresholds: bool,
    pub conservation_mode: bool,
    pub power_profiles: bool,
    pub cpu_governor: bool,
    pub turbo_boost: bool,
    pub fan_control: bool,
    pub backlight: bool,
    pub rfkill: bool,
    pub lid_policy: bool,
    pub systemd: bool,
    pub host_power: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatteryDetails {
    pub name: String,
    pub status: String,
    pub percent: u8,
    pub ac_online: Option<bool>,
    pub power_watts: Option<f64>,
    pub voltage_volts: Option<f64>,
    pub energy_now_wh: Option<f64>,
    pub energy_full_wh: Option<f64>,
    pub energy_design_wh: Option<f64>,
    pub health_percent: Option<u8>,
    pub cycle_count: Option<u64>,
    pub time_remaining_label: Option<String>,
    pub manufacturer: Option<String>,
    pub model_name: Option<String>,
    pub technology: Option<String>,
    pub start_threshold: Option<u8>,
    pub end_threshold: Option<u8>,
    pub thresholds_supported: bool,
    pub conservation_mode: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacklightInfo {
    pub device: String,
    pub percent: u8,
    pub brightness: u64,
    pub max_brightness: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PowerProfileInfo {
    pub active: Option<String>,
    pub available: Vec<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CpuTuningInfo {
    pub governor: Option<String>,
    pub available_governors: Vec<String>,
    pub turbo_enabled: Option<bool>,
    pub turbo_supported: bool,
    pub min_mhz: Option<u64>,
    pub cur_mhz: Option<u64>,
    pub max_mhz: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FanReading {
    pub label: String,
    pub rpm: Option<u32>,
    pub level: Option<String>,
    pub controllable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RadioInfo {
    pub kind: String,
    pub label: String,
    pub soft_blocked: bool,
    pub hard_blocked: bool,
    pub active_default_route: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerAutomationConfig {
    pub ac_loss_power_saver: bool,
    pub ac_loss_disable_turbo: bool,
    pub ac_restore_balanced: bool,
    pub critical_battery_shutdown: bool,
    pub critical_battery_percent: u8,
}

impl Default for PowerAutomationConfig {
    fn default() -> Self {
        Self {
            ac_loss_power_saver: false,
            ac_loss_disable_turbo: false,
            ac_restore_balanced: false,
            critical_battery_shutdown: false,
            critical_battery_percent: 10,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemOverview {
    pub platform: String,
    pub hostname: String,
    pub kernel: String,
    pub uptime_human: String,
    pub helper_installed: bool,
    pub helper_error: Option<String>,
    pub install_command: String,
    pub capabilities: SystemCapabilities,
    pub battery: Option<BatteryDetails>,
    pub ac_online: Option<bool>,
    pub lid_policy: Option<String>,
    pub backlight: Option<BacklightInfo>,
    pub power_profile: PowerProfileInfo,
    pub cpu_tuning: CpuTuningInfo,
    pub fans: Vec<FanReading>,
    pub thermals: Vec<ThermalReading>,
    pub radios: Vec<RadioInfo>,
    pub automation: PowerAutomationConfig,
    pub docker_disk: Option<DockerDiskSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemServiceItem {
    pub unit: String,
    pub display_name: String,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub is_protected: bool,
    pub is_featured: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostProcessItem {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory_mb: f64,
    pub status: String,
    pub cmd_preview: String,
    pub is_self: bool,
}

#[derive(Clone)]
pub struct SystemControlService {
    proc_sys: Arc<Mutex<System>>,
    helper_cache: Arc<Mutex<Option<(bool, Option<String>, Instant)>>>,
}

impl SystemControlService {
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        Self {
            proc_sys: Arc::new(Mutex::new(sys)),
            helper_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub async fn check_helper(&self, force_refresh: bool) -> (bool, Option<String>) {
        if !cfg!(target_os = "linux") {
            return (
                false,
                Some("Linux-only control helper (running on non-Linux dev host).".to_string()),
            );
        }

        if !force_refresh {
            if let Ok(guard) = self.helper_cache.lock() {
                if let Some((ok, ref msg, at)) = *guard {
                    if at.elapsed() < Duration::from_secs(10) {
                        return (ok, msg.clone());
                    }
                }
            }
        }

        if !Path::new(HELPER_PATH).exists() {
            let msg = Some(format!("Helper script not found at {}", HELPER_PATH));
            if let Ok(mut guard) = self.helper_cache.lock() {
                *guard = Some((false, msg.clone(), Instant::now()));
            }
            return (false, msg);
        }

        let res = tokio::time::timeout(
            Duration::from_secs(3),
            Command::new("sudo")
                .args(["-n", HELPER_PATH, "probe"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output(),
        )
        .await;

        let (ok, err_msg) = match res {
            Ok(Ok(out)) if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok" => {
                (true, None)
            }
            Ok(Ok(out)) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let msg = if err.is_empty() {
                    "sudoers probe did not return ok".to_string()
                } else {
                    err
                };
                (false, Some(msg))
            }
            Ok(Err(e)) => (false, Some(format!("Failed to invoke sudo: {}", e))),
            Err(_) => (false, Some("Helper probe timed out".to_string())),
        };

        if let Ok(mut guard) = self.helper_cache.lock() {
            *guard = Some((ok, err_msg.clone(), Instant::now()));
        }
        (ok, err_msg)
    }

    pub async fn run_helper(&self, args: &[&str]) -> AppResult<String> {
        if !cfg!(target_os = "linux") {
            return Err(AppError::Validation(
                "Host system controls are only available on Linux hosts.".into(),
            ));
        }

        let (ok, err) = self.check_helper(false).await;
        if !ok {
            return Err(AppError::BadGateway(format!(
                "System Control helper is not configured ({}). Run the setup script from System Control.",
                err.unwrap_or_else(|| "missing sudoers rule".into())
            )));
        }

        let output = tokio::time::timeout(
            Duration::from_secs(20),
            Command::new("sudo")
                .arg("-n")
                .arg(HELPER_PATH)
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output(),
        )
        .await
        .map_err(|_| AppError::BadGateway("System control command timed out".into()))?
        .map_err(|e| AppError::BadGateway(format!("Failed to execute system helper: {}", e)))?;

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

        if !output.status.success() {
            let msg = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("Helper exited with status {}", output.status)
            };
            return Err(AppError::BadGateway(msg));
        }

        Ok(stdout)
    }

    pub async fn build_overview(
        &self,
        pool: &SqlitePool,
        crypto: &CryptoService,
        docker: &DockerService,
        thermals: Vec<ThermalReading>,
        force_probe: bool,
    ) -> SystemOverview {
        let is_linux = cfg!(target_os = "linux");
        let (helper_installed, helper_error) = self.check_helper(force_probe).await;
        let ac_online = if is_linux { read_ac_online() } else { None };
        let battery = if is_linux {
            read_battery_details(ac_online)
        } else {
            None
        };
        let lid_policy = if is_linux { read_lid_policy() } else { None };
        let backlight = if is_linux { read_backlight() } else { None };
        let power_profile = if is_linux {
            read_power_profile().await
        } else {
            PowerProfileInfo::default()
        };
        let cpu_tuning = if is_linux {
            read_cpu_tuning()
        } else {
            CpuTuningInfo::default()
        };
        let fans = if is_linux { read_fans() } else { Vec::new() };
        let radios = if is_linux { read_radios() } else { Vec::new() };

        let docker_disk = if docker.is_connected().await {
            docker.system_disk_usage().await.ok()
        } else {
            None
        };

        let automation = load_power_automation(pool, crypto).await;

        let capabilities = SystemCapabilities {
            is_linux,
            helper_installed,
            battery_present: battery.is_some(),
            battery_thresholds: battery.as_ref().map(|b| b.thresholds_supported).unwrap_or(false),
            conservation_mode: battery
                .as_ref()
                .and_then(|b| b.conservation_mode)
                .is_some(),
            power_profiles: !power_profile.available.is_empty(),
            cpu_governor: !cpu_tuning.available_governors.is_empty(),
            turbo_boost: cpu_tuning.turbo_supported,
            fan_control: fans.iter().any(|f| f.controllable),
            backlight: backlight.is_some(),
            rfkill: !radios.is_empty(),
            lid_policy: is_linux,
            systemd: is_linux && Path::new("/run/systemd/system").exists(),
            host_power: is_linux,
        };

        SystemOverview {
            platform: std::env::consts::OS.to_string(),
            hostname: System::host_name().unwrap_or_else(|| "homelab".to_string()),
            kernel: System::kernel_version().unwrap_or_else(|| "Unknown".to_string()),
            uptime_human: format_uptime_short(System::uptime()),
            helper_installed,
            helper_error,
            install_command: HELPER_INSTALL_COMMAND.to_string(),
            capabilities,
            battery,
            ac_online,
            lid_policy,
            backlight,
            power_profile,
            cpu_tuning,
            fans,
            thermals,
            radios,
            automation,
            docker_disk,
        }
    }

    pub async fn measure_container_log_size_checked(
        &self,
        container_id: &str,
    ) -> Result<u64, bool> {
        // Err(true) => helper unsupported/missing subcommand; Err(false) => transient/per-container failure
        if validate_container_id_hex(container_id).is_err() || !cfg!(target_os = "linux") {
            return Err(false);
        }
        match self.run_helper(&["container-log-size", container_id]).await {
            Ok(out) => out.trim().parse::<u64>().map_err(|_| false),
            Err(e) => {
                let msg = e.to_string().to_ascii_lowercase();
                if msg.contains("unknown subcommand") || msg.contains("not configured") {
                    Err(true)
                } else {
                    Err(false)
                }
            }
        }
    }

    pub async fn measure_dir_size(&self, path: &str) -> Option<u64> {
        if validate_allowlisted_dir_path(path).is_err() {
            return None;
        }
        if !cfg!(target_os = "linux") {
            return None;
        }
        let out = self.run_helper(&["dir-size", path]).await.ok()?;
        out.trim().parse::<u64>().ok()
    }

    pub async fn list_services(&self, query: &str, show_all: bool) -> Vec<SystemServiceItem> {
        if !cfg!(target_os = "linux") {
            return Vec::new();
        }

        let output = tokio::time::timeout(
            Duration::from_secs(5),
            Command::new("systemctl")
                .args([
                    "list-units",
                    "--type=service",
                    "--all",
                    "--no-pager",
                    "--no-legend",
                    "--plain",
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output(),
        )
        .await;

        let Ok(Ok(out)) = output else {
            return Vec::new();
        };

        let featured: HashSet<&'static str> = [
            "docker.service",
            "containerd.service",
            "tailscaled.service",
            "ssh.service",
            "sshd.service",
            "homelab-panel.service",
            "dockdeck.service",
            "traefik.service",
            "cloudflared.service",
            "tlp.service",
            "ufw.service",
            "power-profiles-daemon.service",
            "systemd-journald.service",
            "cron.service",
        ]
        .into_iter()
        .collect();

        let protected: HashSet<&'static str> = [
            "ssh.service",
            "sshd.service",
            "tailscaled.service",
            "homelab-panel.service",
            "dockdeck.service",
            "systemd-journald.service",
        ]
        .into_iter()
        .collect();

        let q = query.trim().to_ascii_lowercase();
        let text = String::from_utf8_lossy(&out.stdout);
        let mut items: Vec<SystemServiceItem> = text
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let unit = parts.next()?.trim().to_string();
                if !unit.ends_with(".service") {
                    return None;
                }
                let load_state = parts.next().unwrap_or("loaded").to_string();
                let active_state = parts.next().unwrap_or("unknown").to_string();
                let sub_state = parts.next().unwrap_or("unknown").to_string();
                let description = parts.collect::<Vec<_>>().join(" ");

                let is_featured = featured.contains(unit.as_str());
                let is_protected = protected.contains(unit.as_str());

                if !show_all && q.is_empty() && !is_featured {
                    return None;
                }
                if !q.is_empty()
                    && !unit.to_ascii_lowercase().contains(&q)
                    && !description.to_ascii_lowercase().contains(&q)
                {
                    return None;
                }

                let display_name = unit.strip_suffix(".service").unwrap_or(&unit).to_string();
                Some(SystemServiceItem {
                    unit,
                    display_name,
                    description,
                    load_state,
                    active_state,
                    sub_state,
                    is_protected,
                    is_featured,
                })
            })
            .collect();

        items.sort_by(|a, b| {
            b.is_featured
                .cmp(&a.is_featured)
                .then_with(|| a.unit.cmp(&b.unit))
        });
        items.truncate(120);
        items
    }

    pub fn list_processes(&self, sort_by: &str, query: &str) -> Vec<HostProcessItem> {
        let self_pid = std::process::id();
        let q = query.trim().to_ascii_lowercase();
        let mut sys = self.proc_sys.lock().expect("process sysinfo mutex poisoned");
        sys.refresh_processes(ProcessesToUpdate::All, true);

        let mut list: Vec<HostProcessItem> = sys
            .processes()
            .iter()
            .filter_map(|(pid, proc_info)| {
                let name = proc_info.name().to_string_lossy().to_string();
                let cmd_preview = proc_info
                    .cmd()
                    .iter()
                    .take(6)
                    .map(|s| s.to_string_lossy().to_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                let preview = if cmd_preview.is_empty() {
                    name.clone()
                } else {
                    cmd_preview
                };

                if !q.is_empty()
                    && !name.to_ascii_lowercase().contains(&q)
                    && !preview.to_ascii_lowercase().contains(&q)
                    && !pid.as_u32().to_string().contains(&q)
                {
                    return None;
                }

                let pid_u32 = pid.as_u32();
                Some(HostProcessItem {
                    pid: pid_u32,
                    name,
                    cpu_percent: proc_info.cpu_usage(),
                    memory_mb: proc_info.memory() as f64 / 1_048_576.0,
                    status: format!("{:?}", proc_info.status()),
                    cmd_preview: preview.chars().take(120).collect(),
                    is_self: pid_u32 == self_pid,
                })
            })
            .collect();

        if sort_by == "mem" {
            list.sort_by(|a, b| {
                b.memory_mb
                    .partial_cmp(&a.memory_mb)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        } else {
            list.sort_by(|a, b| {
                b.cpu_percent
                    .partial_cmp(&a.cpu_percent)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        list.truncate(40);
        list
    }
}

pub async fn load_power_automation(
    pool: &SqlitePool,
    crypto: &CryptoService,
) -> PowerAutomationConfig {
    match get_setting(pool, crypto, POWER_AUTOMATION_KEY).await {
        Ok(Some(raw)) => serde_json::from_str::<PowerAutomationConfig>(&raw).unwrap_or_default(),
        _ => PowerAutomationConfig::default(),
    }
}

pub async fn save_power_automation(
    pool: &SqlitePool,
    crypto: &CryptoService,
    cfg: &PowerAutomationConfig,
) -> AppResult<PowerAutomationConfig> {
    let mut normalized = cfg.clone();
    normalized.critical_battery_percent = normalized.critical_battery_percent.clamp(5, 30);
    let json = serde_json::to_string(&normalized)
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    upsert_setting(pool, crypto, POWER_AUTOMATION_KEY, &json)
        .await
        .map_err(AppError::Internal)?;
    Ok(normalized)
}

/// Background opt-in power automation watchdog (polls every 15s on Linux).
pub fn spawn_power_automation_watcher(
    pool: SqlitePool,
    crypto: CryptoService,
    sysctl: SystemControlService,
) {
    if !cfg!(target_os = "linux") {
        return;
    }

    tokio::spawn(async move {
        let mut last_ac_online: Option<bool> = read_ac_online();
        let mut critical_triggered = false;

        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let cfg = load_power_automation(&pool, &crypto).await;
            let any_enabled = cfg.ac_loss_power_saver
                || cfg.ac_loss_disable_turbo
                || cfg.ac_restore_balanced
                || cfg.critical_battery_shutdown;
            if !any_enabled {
                last_ac_online = read_ac_online();
                critical_triggered = false;
                continue;
            }

            let (helper_ok, _) = sysctl.check_helper(false).await;
            if !helper_ok {
                continue;
            }

            let ac_now = read_ac_online();
            if let (Some(prev), Some(curr)) = (last_ac_online, ac_now) {
                if prev && !curr {
                    if cfg.ac_loss_power_saver {
                        let _ = sysctl.run_helper(&["power-profile", "power-saver"]).await;
                    }
                    if cfg.ac_loss_disable_turbo {
                        let _ = sysctl.run_helper(&["turbo-boost", "0"]).await;
                    }
                    record_activity(
                        &pool,
                        "host",
                        "system_automation",
                        "system",
                        "AC power lost — applied battery-saver policy",
                        "warn",
                    )
                    .await;
                } else if !prev && curr {
                    critical_triggered = false;
                    if cfg.ac_restore_balanced {
                        let _ = sysctl.run_helper(&["power-profile", "balanced"]).await;
                    }
                    if cfg.ac_loss_disable_turbo {
                        let _ = sysctl.run_helper(&["turbo-boost", "1"]).await;
                    }
                    record_activity(
                        &pool,
                        "host",
                        "system_automation",
                        "system",
                        "AC power restored — restored balanced power policy",
                        "ok",
                    )
                    .await;
                }
            }
            last_ac_online = ac_now;

            if cfg.critical_battery_shutdown && !critical_triggered {
                if let Some(bat) = read_battery_details(ac_now) {
                    let discharging = bat.status.eq_ignore_ascii_case("discharging");
                    if discharging && bat.percent <= cfg.critical_battery_percent {
                        critical_triggered = true;
                        let _ = sysctl.run_helper(&["host-power", "poweroff"]).await;
                        record_activity(
                            &pool,
                            "host",
                            "system_automation",
                            "system",
                            &format!(
                                "Critical battery ({}% <= {}%) — scheduled 60s graceful shutdown",
                                bat.percent, cfg.critical_battery_percent
                            ),
                            "warn",
                        )
                        .await;
                    }
                }
            }
        }
    });
}

// ============================================================================
// Validation helpers (shared by routes & tests)
// ============================================================================

pub fn validate_battery_name(name: &str) -> AppResult<()> {
    let ok = matches!(name.len(), 4)
        && ((name.starts_with("BAT") && name.as_bytes()[3].is_ascii_digit())
            || name == "BATT"
            || (name.starts_with("CMB") && name.as_bytes()[3].is_ascii_digit()));
    if !ok {
        return Err(AppError::Validation(format!(
            "Invalid battery name '{}'",
            name
        )));
    }
    Ok(())
}

pub fn validate_thresholds(start: u8, end: u8) -> AppResult<()> {
    if !(20..=95).contains(&start) {
        return Err(AppError::Validation(
            "Start threshold must be between 20% and 95%".into(),
        ));
    }
    if !(30..=100).contains(&end) {
        return Err(AppError::Validation(
            "Stop threshold must be between 30% and 100%".into(),
        ));
    }
    if start >= end {
        return Err(AppError::Validation(
            "Start threshold must be strictly lower than Stop threshold".into(),
        ));
    }
    Ok(())
}

pub fn validate_unit_name(unit: &str) -> AppResult<()> {
    if unit.is_empty()
        || unit.len() > 128
        || !unit.ends_with(".service")
        || !unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'_' | b'.' | b'-'))
    {
        return Err(AppError::Validation(format!(
            "Invalid systemd service unit '{}'",
            unit
        )));
    }
    Ok(())
}

pub fn validate_backlight_device(dev: &str) -> AppResult<()> {
    if dev.is_empty()
        || dev.len() > 64
        || dev.contains("..")
        || !dev
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(AppError::Validation(format!(
            "Invalid backlight device '{}'",
            dev
        )));
    }
    Ok(())
}

pub fn validate_pid(pid: u32) -> AppResult<()> {
    if pid <= 1 || pid == std::process::id() {
        return Err(AppError::Validation(
            "Cannot signal PID 1 or the active DockDeck process".into(),
        ));
    }
    Ok(())
}

pub fn validate_container_id_hex(id: &str) -> AppResult<()> {
    let ok = (12..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !ok {
        return Err(AppError::Validation(
            "Container ID must be 12-64 lowercase hexadecimal characters".into(),
        ));
    }
    Ok(())
}

pub fn validate_allowlisted_dir_path(path: &str) -> AppResult<()> {
    if path.is_empty()
        || !path.starts_with('/')
        || path.contains("..")
        || path.chars().any(|c| c.is_control())
    {
        return Err(AppError::Validation("Invalid storage path".into()));
    }
    let allowed = path.starts_with("/srv/apps/") || path.starts_with("/var/lib/docker/volumes/");
    if !allowed {
        return Err(AppError::Validation(
            "Path is outside allowlisted storage roots".into(),
        ));
    }
    Ok(())
}

// ============================================================================
// Pure sysfs / proc parsers
// ============================================================================

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse::<u64>().ok()
}

pub fn read_ac_online() -> Option<bool> {
    let base = Path::new("/sys/class/power_supply");
    let entries = fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        let kind = read_trimmed(&p.join("type"));
        if kind
            .as_deref()
            .map(|t| t.eq_ignore_ascii_case("Mains"))
            .unwrap_or(false)
        {
            if let Some(online) = read_u64(&p.join("online")) {
                return Some(online == 1);
            }
        }
    }
    None
}

fn read_conservation_mode() -> Option<bool> {
    let base = Path::new("/sys/bus/platform/drivers/ideapad_acpi");
    let entries = fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let p = entry.path().join("conservation_mode");
        if let Some(v) = read_u64(&p) {
            return Some(v == 1);
        }
    }
    None
}

fn read_battery_details(ac_online: Option<bool>) -> Option<BatteryDetails> {
    let dir = discover_battery_dir()?;
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "BAT0".to_string());
    let percent = read_u64(&dir.join("capacity"))?.min(100) as u8;
    let status = read_trimmed(&dir.join("status")).unwrap_or_else(|| "Unknown".to_string());

    let voltage_uv = read_u64(&dir.join("voltage_now"));
    let voltage_volts = voltage_uv.map(|uv| uv as f64 / 1_000_000.0);

    // Energy-based reporting (µWh / µW) or Charge-based reporting (µAh / µA)
    let energy_now_wh = read_u64(&dir.join("energy_now"))
        .map(|uwh| uwh as f64 / 1_000_000.0)
        .or_else(|| {
            let charge = read_u64(&dir.join("charge_now"))? as f64;
            let v = voltage_volts?;
            Some((charge / 1_000_000.0) * v)
        });

    let energy_full_wh = read_u64(&dir.join("energy_full"))
        .map(|uwh| uwh as f64 / 1_000_000.0)
        .or_else(|| {
            let charge = read_u64(&dir.join("charge_full"))? as f64;
            let v = voltage_volts?;
            Some((charge / 1_000_000.0) * v)
        });

    let energy_design_wh = read_u64(&dir.join("energy_full_design"))
        .map(|uwh| uwh as f64 / 1_000_000.0)
        .or_else(|| {
            let charge = read_u64(&dir.join("charge_full_design"))? as f64;
            let v = voltage_volts?;
            Some((charge / 1_000_000.0) * v)
        });

    let power_watts = read_u64(&dir.join("power_now"))
        .map(|uw| uw as f64 / 1_000_000.0)
        .or_else(|| {
            let current_ua = read_u64(&dir.join("current_now"))? as f64;
            let v = voltage_volts?;
            Some((current_ua / 1_000_000.0) * v)
        });

    let health_percent = compute_battery_health(energy_full_wh, energy_design_wh);
    let time_remaining_label =
        compute_time_remaining_label(&status, energy_now_wh, energy_full_wh, power_watts);

    let start_threshold = read_u64(&dir.join("charge_control_start_threshold")).map(|v| v.min(100) as u8);
    // ThinkPad ACPI reports 0 when no upper cap (100%) is active.
    let end_threshold = read_u64(&dir.join("charge_control_end_threshold"))
        .map(|v| if v == 0 { 100 } else { v.min(100) as u8 });
    let thresholds_supported = dir.join("charge_control_start_threshold").is_file()
        && dir.join("charge_control_end_threshold").is_file();

    Some(BatteryDetails {
        name,
        status,
        percent,
        ac_online,
        power_watts,
        voltage_volts,
        energy_now_wh,
        energy_full_wh,
        energy_design_wh,
        health_percent,
        cycle_count: read_u64(&dir.join("cycle_count")),
        time_remaining_label,
        manufacturer: read_trimmed(&dir.join("manufacturer")),
        model_name: read_trimmed(&dir.join("model_name")),
        technology: read_trimmed(&dir.join("technology")),
        start_threshold,
        end_threshold,
        thresholds_supported,
        conservation_mode: read_conservation_mode(),
    })
}

pub fn compute_battery_health(full_wh: Option<f64>, design_wh: Option<f64>) -> Option<u8> {
    let (Some(full), Some(design)) = (full_wh, design_wh) else {
        return None;
    };
    if design <= 0.0 {
        return None;
    }
    Some(((full / design) * 100.0).round().clamp(0.0, 100.0) as u8)
}

pub fn compute_time_remaining_label(
    status: &str,
    now_wh: Option<f64>,
    full_wh: Option<f64>,
    watts: Option<f64>,
) -> Option<String> {
    let w = watts?;
    if w <= 0.4 {
        return None;
    }
    let now = now_wh?;
    if status.eq_ignore_ascii_case("discharging") {
        let mins = ((now / w) * 60.0).round() as u64;
        return Some(format!("{} to empty", format_duration_mins(mins)));
    }
    if status.eq_ignore_ascii_case("charging") {
        let full = full_wh?;
        if full > now {
            let mins = (((full - now) / w) * 60.0).round() as u64;
            return Some(format!("{} to full", format_duration_mins(mins)));
        }
    }
    None
}

fn format_duration_mins(mins: u64) -> String {
    let h = mins / 60;
    let m = mins % 60;
    if h > 0 {
        format!("{}h {}m", h, m)
    } else {
        format!("{}m", m)
    }
}

fn format_uptime_short(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

fn read_lid_policy() -> Option<String> {
    for path in [
        "/etc/systemd/logind.conf.d/99-dockdeck-lid.conf",
        "/etc/systemd/logind.conf",
    ] {
        if let Ok(text) = fs::read_to_string(path) {
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('#') || trimmed.is_empty() {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=') {
                    if k.trim() == "HandleLidSwitch" {
                        let val = v.trim().to_ascii_lowercase();
                        if !val.is_empty() {
                            return Some(val);
                        }
                    }
                }
            }
        }
    }
    Some("suspend".to_string())
}

fn read_backlight() -> Option<BacklightInfo> {
    let base = Path::new("/sys/class/backlight");
    let entries = fs::read_dir(base).ok()?;
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for dir in dirs {
        let max_b = read_u64(&dir.join("max_brightness")).unwrap_or(0);
        let cur_b = read_u64(&dir.join("brightness"));
        if max_b > 0 {
            if let Some(brightness) = cur_b {
                let device = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let percent = (((brightness as f64 / max_b as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0)) as u8;
                return Some(BacklightInfo {
                    device,
                    percent,
                    brightness,
                    max_brightness: max_b,
                });
            }
        }
    }
    None
}

async fn read_power_profile() -> PowerProfileInfo {
    if let Ok(Ok(out)) = tokio::time::timeout(
        Duration::from_secs(2),
        Command::new("powerprofilesctl")
            .arg("get")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    {
        if out.status.success() {
            let active = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let mut available = Vec::new();
            if let Ok(Ok(list_out)) = tokio::time::timeout(
                Duration::from_secs(2),
                Command::new("powerprofilesctl")
                    .arg("list")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .output(),
            )
            .await
            {
                let text = String::from_utf8_lossy(&list_out.stdout);
                for candidate in ["power-saver", "balanced", "performance"] {
                    if text.contains(candidate) {
                        available.push(candidate.to_string());
                    }
                }
            }
            if available.is_empty() {
                available = vec![
                    "power-saver".to_string(),
                    "balanced".to_string(),
                    "performance".to_string(),
                ];
            }
            return PowerProfileInfo {
                active: if active.is_empty() { None } else { Some(active) },
                available,
                source: "powerprofilesctl".to_string(),
            };
        }
    }

    // Fallback to ACPI platform_profile
    let active = read_trimmed(Path::new("/sys/firmware/acpi/platform_profile")).map(|s| {
        if s == "low-power" {
            "power-saver".to_string()
        } else {
            s
        }
    });
    let choices_raw = read_trimmed(Path::new("/sys/firmware/acpi/platform_profile_choices"))
        .unwrap_or_default();
    let available: Vec<String> = choices_raw
        .split_whitespace()
        .map(|s| {
            if s == "low-power" {
                "power-saver".to_string()
            } else {
                s.to_string()
            }
        })
        .collect();

    PowerProfileInfo {
        active,
        available,
        source: "acpi".to_string(),
    }
}

fn read_cpu_tuning() -> CpuTuningInfo {
    let cpu0 = Path::new("/sys/devices/system/cpu/cpu0/cpufreq");
    let governor = read_trimmed(&cpu0.join("scaling_governor"));
    let available_governors = read_trimmed(&cpu0.join("scaling_available_governors"))
        .map(|s| s.split_whitespace().map(|x| x.to_string()).collect())
        .unwrap_or_default();
    let min_mhz = read_u64(&cpu0.join("cpuinfo_min_freq")).map(|khz| khz / 1000);
    let cur_mhz = read_u64(&cpu0.join("scaling_cur_freq")).map(|khz| khz / 1000);
    let max_mhz = read_u64(&cpu0.join("cpuinfo_max_freq")).map(|khz| khz / 1000);

    let (turbo_enabled, turbo_supported) =
        if let Some(no_turbo) = read_u64(Path::new("/sys/devices/system/cpu/intel_pstate/no_turbo")) {
            (Some(no_turbo == 0), true)
        } else if let Some(boost) = read_u64(Path::new("/sys/devices/system/cpu/cpufreq/boost")) {
            (Some(boost == 1), true)
        } else {
            (None, false)
        };

    CpuTuningInfo {
        governor,
        available_governors,
        turbo_enabled,
        turbo_supported,
        min_mhz,
        cur_mhz,
        max_mhz,
    }
}

pub fn parse_thinkpad_fan_text(text: &str) -> Option<FanReading> {
    let mut rpm = None;
    let mut level = None;
    let mut controllable = false;

    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "speed" => {
                    rpm = val.parse::<u32>().ok();
                }
                "level" => {
                    level = Some(val.to_string());
                }
                "commands" => {
                    if val.contains("level") {
                        controllable = true;
                    }
                }
                _ => {}
            }
        }
    }

    if rpm.is_some() || level.is_some() {
        Some(FanReading {
            label: "ThinkPad Fan".to_string(),
            rpm,
            level,
            controllable,
        })
    } else {
        None
    }
}

fn read_fans() -> Vec<FanReading> {
    let mut fans = Vec::new();
    if let Ok(text) = fs::read_to_string("/proc/acpi/ibm/fan") {
        if let Some(f) = parse_thinkpad_fan_text(&text) {
            fans.push(f);
        }
    }

    if let Ok(hwmons) = fs::read_dir("/sys/class/hwmon") {
        for entry in hwmons.flatten() {
            let p = entry.path();
            let hw_name = read_trimmed(&p.join("name")).unwrap_or_else(|| "Fan".to_string());
            for idx in 1..=4 {
                let input_path = p.join(format!("fan{}_input", idx));
                if let Some(rpm) = read_u64(&input_path) {
                    let rpm_u32 = rpm as u32;
                    if fans.iter().any(|f| f.rpm == Some(rpm_u32) && f.label == "ThinkPad Fan") {
                        continue;
                    }
                    fans.push(FanReading {
                        label: format!("{} #{}", hw_name, idx),
                        rpm: Some(rpm_u32),
                        level: None,
                        controllable: false,
                    });
                }
            }
        }
    }

    fans.truncate(6);
    fans
}

fn has_wifi_default_route() -> bool {
    let Ok(route_txt) = fs::read_to_string("/proc/net/route") else {
        return false;
    };
    for line in route_txt.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 2 && cols[1] == "00000000" && cols[0].starts_with("wl") {
            return true;
        }
    }
    false
}

fn read_radios() -> Vec<RadioInfo> {
    let base = Path::new("/sys/class/rfkill");
    let Ok(entries) = fs::read_dir(base) else {
        return Vec::new();
    };

    let wifi_route = has_wifi_default_route();
    let mut wifi_found = false;
    let mut wifi_soft = false;
    let mut wifi_hard = false;
    let mut bt_found = false;
    let mut bt_soft = false;
    let mut bt_hard = false;

    for entry in entries.flatten() {
        let p = entry.path();
        let kind = read_trimmed(&p.join("type")).unwrap_or_default();
        let soft = read_u64(&p.join("soft")).unwrap_or(0) == 1;
        let hard = read_u64(&p.join("hard")).unwrap_or(0) == 1;
        if kind == "wlan" {
            wifi_found = true;
            wifi_soft |= soft;
            wifi_hard |= hard;
        } else if kind == "bluetooth" {
            bt_found = true;
            bt_soft |= soft;
            bt_hard |= hard;
        }
    }

    let mut out = Vec::new();
    if wifi_found {
        out.push(RadioInfo {
            kind: "wifi".to_string(),
            label: "Wi-Fi".to_string(),
            soft_blocked: wifi_soft,
            hard_blocked: wifi_hard,
            active_default_route: wifi_route,
        });
    }
    if bt_found {
        out.push(RadioInfo {
            kind: "bluetooth".to_string(),
            label: "Bluetooth".to_string(),
            soft_blocked: bt_soft,
            hard_blocked: bt_hard,
            active_default_route: false,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::docker::parse_docker_df_lines;

    #[test]
    fn test_battery_health_and_time_remaining() {
        assert_eq!(compute_battery_health(Some(38.0), Some(45.0)), Some(84));
        assert_eq!(compute_battery_health(Some(45.0), Some(0.0)), None);
        assert_eq!(
            compute_time_remaining_label("Discharging", Some(30.0), Some(45.0), Some(15.0)),
            Some("2h 0m to empty".to_string())
        );
        assert_eq!(
            compute_time_remaining_label("Charging", Some(22.5), Some(45.0), Some(22.5)),
            Some("1h 0m to full".to_string())
        );
    }

    #[test]
    fn test_validation_guards() {
        assert!(validate_battery_name("BAT0").is_ok());
        assert!(validate_battery_name("BATT").is_ok());
        assert!(validate_battery_name("../etc").is_err());

        assert!(validate_thresholds(40, 80).is_ok());
        assert!(validate_thresholds(80, 80).is_err());
        assert!(validate_thresholds(85, 70).is_err());
        assert!(validate_thresholds(10, 80).is_err());

        assert!(validate_unit_name("docker.service").is_ok());
        assert!(validate_unit_name("tailscaled.service").is_ok());
        assert!(validate_unit_name("docker;rm -rf.service").is_err());
        assert!(validate_unit_name("docker").is_err());

        assert!(validate_backlight_device("intel_backlight").is_ok());
        assert!(validate_backlight_device("../bad").is_err());

        assert!(validate_pid(1).is_err());
        assert!(validate_pid(0).is_err());
        assert!(validate_pid(std::process::id()).is_err());
        assert!(validate_pid(999_999).is_ok());
    }

    #[test]
    fn test_validate_storage_helper_args() {
        assert!(validate_container_id_hex("abcdef012345").is_ok());
        assert!(validate_container_id_hex(&"a1".repeat(32)).is_ok());
        assert!(validate_container_id_hex("short").is_err());
        assert!(validate_container_id_hex("ABCDEF012345").is_err());
        assert!(validate_container_id_hex("../0123456789ab").is_err());

        assert!(validate_allowlisted_dir_path("/srv/apps/_databases/pg/data").is_ok());
        assert!(validate_allowlisted_dir_path("/var/lib/docker/volumes/myvol/_data").is_ok());
        assert!(validate_allowlisted_dir_path("/srv/apps/../etc").is_err());
        assert!(validate_allowlisted_dir_path("/home/amir/data").is_err());
        assert!(validate_allowlisted_dir_path("/").is_err());
        assert!(validate_allowlisted_dir_path("/proc/1").is_err());
        assert!(validate_allowlisted_dir_path("").is_err());
    }

    #[test]
    fn test_parse_thinkpad_fan_and_docker_df() {
        let fan_txt = "status:\t\tenabled\nspeed:\t\t2980\nlevel:\t\tauto\ncommands:\tlevel <level> (<level> is 0-7, auto, disengaged, full-speed)\n";
        let parsed = parse_thinkpad_fan_text(fan_txt).expect("fan parsed");
        assert_eq!(parsed.rpm, Some(2980));
        assert_eq!(parsed.level.as_deref(), Some("auto"));
        assert!(parsed.controllable);

        let df = "{\"Type\":\"Images\",\"TotalCount\":\"6\",\"Active\":\"3\",\"Size\":\"2.1GB\",\"Reclaimable\":\"850MB (40%)\"}\n{\"Type\":\"Build Cache\",\"TotalCount\":\"12\",\"Active\":\"0\",\"Size\":\"420MB\",\"Reclaimable\":\"420MB\"}\n";
        let summary = parse_docker_df_lines(df);
        assert_eq!(summary.images_size, "2.1GB");
        assert_eq!(summary.images_reclaimable, "850MB (40%)");
        assert_eq!(summary.build_cache_size, "420MB");
        assert_eq!(summary.raw_rows.len(), 2);
    }
}
