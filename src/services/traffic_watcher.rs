use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::RwLock;

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::services::crypto::CryptoService;
use crate::services::docker::DockerService;
use crate::services::github::{get_setting, upsert_setting};
use crate::services::storage_watcher::StorageWatcherService;

pub fn evaluate_ip_flood(
    cfg: &TrafficWatcherConfig,
    non_static_rpm: u32,
    _total_rpm: u32,
    status_429_rpm: u32,
) -> Option<&'static str> {
    if status_429_rpm >= cfg.default_ip_ban_429_threshold_per_min {
        Some("ip_flood_429")
    } else if non_static_rpm >= cfg.default_ip_ban_threshold_per_min {
        Some("ip_flood_non_static")
    } else {
        None
    }
}

pub fn next_tail_read_offset(last_offset: Option<u64>, file_len: u64) -> u64 {
    match last_offset {
        None => file_len, // first attach seeks to EOF so historical backlog doesn't trigger bans
        Some(prev) if file_len < prev => 0, // rotated or truncated
        Some(prev) => prev,
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TrafficPolicyRow {
    pub id: i64,
    pub project_slug: String,
    pub rate_limit_enabled: i64,
    pub rate_limit_avg: i64,
    pub rate_limit_burst: i64,
    pub ip_ban_threshold_per_min: Option<i64>,
    pub ip_ban_429_threshold_per_min: Option<i64>,
    pub error_spike_percent: Option<f64>,
    pub auto_ban_enabled: i64,
    pub updated_at: String,
}

impl TrafficPolicyRow {
    pub fn default_for(project_slug: &str) -> Self {
        Self {
            id: 0,
            project_slug: project_slug.to_string(),
            rate_limit_enabled: 1,
            rate_limit_avg: 20,
            rate_limit_burst: 60,
            ip_ban_threshold_per_min: None,
            ip_ban_429_threshold_per_min: None,
            error_spike_percent: None,
            auto_ban_enabled: 1,
            updated_at: Utc::now().to_rfc3339(),
        }
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct IpBanRow {
    pub id: i64,
    pub ip: String,
    pub reason: String,
    pub source: String,
    pub project_slug: String,
    pub status: String,
    pub requests_observed: i64,
    pub expires_at: Option<String>,
    pub created_at: String,
    pub lifted_at: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AllowlistRow {
    pub id: i64,
    pub cidr_or_ip: String,
    pub note: String,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct TrafficIncidentRow {
    pub id: i64,
    pub project_slug: String,
    pub container_name: String,
    pub client_ip: String,
    pub rule_kind: String,
    pub severity: String,
    pub status: String,
    pub title: String,
    pub detail: String,
    pub metric_value: f64,
    pub baseline_value: f64,
    pub action_taken: String,
    pub webhook_status: String,
    pub last_notified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct TrafficSampleRow {
    pub recorded_at: String,
    pub scope: String,
    pub kind: String,
    pub requests_per_min: i64,
    pub errors_4xx: i64,
    pub errors_5xx: i64,
    pub rate_limited_429: i64,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveClientIpStat {
    pub ip: String,
    pub requests_60s: u32,
    pub non_static_60s: u32,
    pub errors_4xx: u32,
    pub errors_5xx: u32,
    pub rate_limited_429: u32,
    pub bytes_sent: u64,
    pub top_route: String,
    pub is_protected: bool,
    pub is_banned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppTrafficSummary {
    pub project_slug: String,
    pub name: String,
    pub compose_mode: String,
    pub requests_per_min: u32,
    pub errors_4xx: u32,
    pub errors_5xx: u32,
    pub rate_limited_429: u32,
    pub error_percent: f64,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub policy: TrafficPolicyRow,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrafficOverviewResponse {
    pub config: TrafficWatcherConfig,
    pub traefik_entrypoint: String,
    pub access_log_present: bool,
    pub bans_file_writable: bool,
    pub live_rpm: u32,
    pub active_bans_count: usize,
    pub active_alerts_count: usize,
    pub active_critical_count: usize,
    pub peak_rx_bytes_per_sec: f64,
    pub top_ips: Vec<LiveClientIpStat>,
    pub active_bans: Vec<IpBanRow>,
    pub apps: Vec<AppTrafficSummary>,
    pub allowlist: Vec<AllowlistRow>,
    pub open_incidents: Vec<TrafficIncidentRow>,
    pub traefik_setup_snippet: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateTrafficPolicyPayload {
    pub rate_limit_enabled: Option<bool>,
    pub rate_limit_avg: Option<i64>,
    pub rate_limit_burst: Option<i64>,
    pub ip_ban_threshold_per_min: Option<i64>,
    pub ip_ban_429_threshold_per_min: Option<i64>,
    pub error_spike_percent: Option<f64>,
    pub auto_ban_enabled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateBanPayload {
    pub ip: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub project_slug: String,
    pub duration_mins: Option<u64>,
}

#[derive(Debug, Clone)]
struct WindowEvent {
    at: DateTime<Utc>,
    client_ip: String,
    route_key: String,
    status: u16,
    is_static: bool,
    bytes_sent: u64,
}

#[derive(Default)]
struct TrafficRuntimeState {
    log_offset: Option<u64>,
    log_path_seen: String,
    events: VecDeque<WindowEvent>,
    prev_net: HashMap<String, (Instant, u64, u64)>,
    live_net: HashMap<String, (f64, f64)>,
    last_rollup_at: Option<Instant>,
    last_net_at: Option<Instant>,
    bans_file_writable: bool,
    access_log_present: bool,
}

#[derive(Clone)]
pub struct TrafficWatcherService {
    pool: SqlitePool,
    crypto: CryptoService,
    docker: DockerService,
    storage_watcher: StorageWatcherService,
    state: Arc<RwLock<TrafficRuntimeState>>,
}

impl TrafficWatcherService {
    pub fn new(
        pool: SqlitePool,
        crypto: CryptoService,
        docker: DockerService,
        storage_watcher: StorageWatcherService,
    ) -> Self {
        Self {
            pool,
            crypto,
            docker,
            storage_watcher,
            state: Arc::new(RwLock::new(TrafficRuntimeState::default())),
        }
    }

    pub async fn load_config(&self) -> TrafficWatcherConfig {
        match get_setting(&self.pool, &self.crypto, TRAFFIC_WATCHER_CONFIG_KEY).await {
            Ok(Some(raw)) => serde_json::from_str::<TrafficWatcherConfig>(&raw)
                .unwrap_or_default()
                .normalized(),
            _ => TrafficWatcherConfig::default(),
        }
    }

    pub async fn save_config(&self, cfg: &TrafficWatcherConfig) -> AppResult<TrafficWatcherConfig> {
        let norm = cfg.normalized();
        let json = serde_json::to_string(&norm)
            .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
        upsert_setting(&self.pool, &self.crypto, TRAFFIC_WATCHER_CONFIG_KEY, &json)
            .await
            .map_err(AppError::Internal)?;
        let _ = self.sync_traefik_bans_file().await;
        Ok(norm)
    }

    pub async fn load_traefik_entrypoint(&self) -> String {
        get_setting(&self.pool, &self.crypto, "traefik_entrypoint")
            .await
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "web".to_string())
    }

    pub async fn list_allowlist(&self) -> Vec<AllowlistRow> {
        sqlx::query_as::<_, AllowlistRow>(
            "SELECT * FROM traffic_allowlist ORDER BY created_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default()
    }

    async fn allowlist_strings(&self) -> Vec<String> {
        self.list_allowlist()
            .await
            .into_iter()
            .map(|r| r.cidr_or_ip)
            .collect()
    }

    pub async fn add_allowlist(&self, cidr_or_ip: &str, note: &str) -> AppResult<AllowlistRow> {
        let trimmed = cidr_or_ip.trim();
        if !is_valid_ip_or_cidr(trimmed) {
            return Err(AppError::Validation(
                "Enter a valid IPv4/IPv6 address or CIDR range".into(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO traffic_allowlist (cidr_or_ip, note, created_at) VALUES (?1, ?2, ?3) ON CONFLICT(cidr_or_ip) DO UPDATE SET note = excluded.note",
        )
        .bind(trimmed)
        .bind(note.trim())
        .bind(&now)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query_as::<_, AllowlistRow>(
            "SELECT * FROM traffic_allowlist WHERE cidr_or_ip = ?1",
        )
        .bind(trimmed)
        .fetch_one(&self.pool)
        .await?;
        record_activity(
            &self.pool,
            "traffic",
            "traffic_allowlist_add",
            "panel",
            &format!("Allowlisted {} ({})", trimmed, note.trim()),
            "ok",
        )
        .await;
        let _ = self.sync_traefik_bans_file().await;
        Ok(row)
    }

    pub async fn remove_allowlist(&self, id: i64) -> AppResult<()> {
        let res = sqlx::query("DELETE FROM traffic_allowlist WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("Allowlist entry not found".into()));
        }
        record_activity(
            &self.pool,
            "traffic",
            "traffic_allowlist_remove",
            "panel",
            &format!("Removed allowlist entry #{}", id),
            "ok",
        )
        .await;
        Ok(())
    }

    pub async fn list_bans(&self, active_only: bool) -> Vec<IpBanRow> {
        if active_only {
            sqlx::query_as::<_, IpBanRow>(
                "SELECT * FROM ip_bans WHERE status = 'active' ORDER BY created_at DESC LIMIT 300",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default()
        } else {
            sqlx::query_as::<_, IpBanRow>(
                "SELECT * FROM ip_bans ORDER BY CASE status WHEN 'active' THEN 0 ELSE 1 END, created_at DESC LIMIT 300",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default()
        }
    }

    pub async fn list_incidents(&self, status_filter: Option<&str>) -> Vec<TrafficIncidentRow> {
        match status_filter {
            Some("open") | Some("acknowledged") | Some("resolved") => {
                sqlx::query_as::<_, TrafficIncidentRow>(
                    "SELECT * FROM traffic_incidents WHERE status = ?1 ORDER BY created_at DESC LIMIT 200",
                )
                .bind(status_filter.unwrap())
                .fetch_all(&self.pool)
                .await
                .unwrap_or_default()
            }
            _ => sqlx::query_as::<_, TrafficIncidentRow>(
                "SELECT * FROM traffic_incidents ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'acknowledged' THEN 1 ELSE 2 END, created_at DESC LIMIT 200",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default(),
        }
    }

    pub async fn acknowledge_incident(&self, id: i64) -> AppResult<()> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE traffic_incidents SET status = 'acknowledged', updated_at = ?1 WHERE id = ?2 AND status = 'open'",
        )
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("Open traffic incident not found".into()));
        }
        record_activity(
            &self.pool,
            "traffic",
            "traffic_incident_ack",
            "panel",
            &format!("Acknowledged traffic incident #{}", id),
            "ok",
        )
        .await;
        Ok(())
    }

    pub async fn resolve_incident(&self, id: i64) -> AppResult<()> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE traffic_incidents SET status = 'resolved', resolved_at = ?1, updated_at = ?1 WHERE id = ?2 AND status != 'resolved'",
        )
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("Active traffic incident not found".into()));
        }
        record_activity(
            &self.pool,
            "traffic",
            "traffic_incident_resolve",
            "panel",
            &format!("Resolved traffic incident #{}", id),
            "ok",
        )
        .await;
        Ok(())
    }

    pub async fn load_project_policy(&self, slug: &str) -> TrafficPolicyRow {
        sqlx::query_as::<_, TrafficPolicyRow>(
            "SELECT * FROM traffic_policies WHERE project_slug = ?1",
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| TrafficPolicyRow::default_for(slug))
    }

    pub async fn upsert_policy(
        &self,
        project_slug: &str,
        payload: UpdateTrafficPolicyPayload,
    ) -> AppResult<TrafficPolicyRow> {
        let slug = project_slug.trim();
        if slug.is_empty() {
            return Err(AppError::Validation("Project slug is required".into()));
        }
        let existing = self.load_project_policy(slug).await;
        let rl_enabled = payload
            .rate_limit_enabled
            .map(|b| if b { 1 } else { 0 })
            .unwrap_or(existing.rate_limit_enabled);
        let avg = payload.rate_limit_avg.unwrap_or(existing.rate_limit_avg).clamp(1, 5000);
        let burst = payload
            .rate_limit_burst
            .unwrap_or(existing.rate_limit_burst)
            .clamp(avg, 10_000);
        let ban_rpm = match payload.ip_ban_threshold_per_min {
            Some(v) if v <= 0 => None,
            Some(v) => Some(v.clamp(60, 20_000)),
            None => existing.ip_ban_threshold_per_min,
        };
        let ban_429 = match payload.ip_ban_429_threshold_per_min {
            Some(v) if v <= 0 => None,
            Some(v) => Some(v.clamp(10, 5_000)),
            None => existing.ip_ban_429_threshold_per_min,
        };
        let err_pct = match payload.error_spike_percent {
            Some(v) if v <= 0.0 => None,
            Some(v) => Some(v.clamp(10.0, 95.0)),
            None => existing.error_spike_percent,
        };
        let auto_ban = payload
            .auto_ban_enabled
            .map(|b| if b { 1 } else { 0 })
            .unwrap_or(existing.auto_ban_enabled);
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            r#"
            INSERT INTO traffic_policies (
                project_slug, rate_limit_enabled, rate_limit_avg, rate_limit_burst,
                ip_ban_threshold_per_min, ip_ban_429_threshold_per_min,
                error_spike_percent, auto_ban_enabled, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(project_slug) DO UPDATE SET
                rate_limit_enabled = excluded.rate_limit_enabled,
                rate_limit_avg = excluded.rate_limit_avg,
                rate_limit_burst = excluded.rate_limit_burst,
                ip_ban_threshold_per_min = excluded.ip_ban_threshold_per_min,
                ip_ban_429_threshold_per_min = excluded.ip_ban_429_threshold_per_min,
                error_spike_percent = excluded.error_spike_percent,
                auto_ban_enabled = excluded.auto_ban_enabled,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(slug)
        .bind(rl_enabled)
        .bind(avg)
        .bind(burst)
        .bind(ban_rpm)
        .bind(ban_429)
        .bind(err_pct)
        .bind(auto_ban)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        record_activity(
            &self.pool,
            slug,
            "traffic_policy_update",
            "panel",
            &format!(
                "Updated rate limit for {} (enabled={}, avg={} req/s, burst={})",
                slug,
                rl_enabled != 0,
                avg,
                burst
            ),
            "ok",
        )
        .await;

        Ok(self.load_project_policy(slug).await)
    }

    pub async fn create_ban(
        &self,
        raw_ip: &str,
        reason: &str,
        source: &str,
        project_slug: &str,
        duration_mins: Option<u64>,
        requests_observed: i64,
        actor: &str,
    ) -> Result<(IpBanRow, bool), (u16, String)> {
        let ip = IpAddr::from_str(raw_ip.trim())
            .map_err(|_| (400u16, format!("Invalid IP address '{}'", raw_ip.trim())))?;
        let allowlist = self.allowlist_strings().await;
        if is_protected_ip(ip, &allowlist) {
            return Err((
                403u16,
                format!(
                    "IP '{}' is protected (loopback, LAN, Docker, Tailscale, or allowlisted) and cannot be banned.",
                    ip
                ),
            ));
        }

        let canonical = ip.to_string();
        let cfg = self.load_config().await;
        let mins = duration_mins
            .unwrap_or(cfg.default_ban_duration_mins)
            .clamp(5, 1440);
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let expires_at = (now + chrono::Duration::minutes(mins as i64)).to_rfc3339();
        let safe_source = match source {
            "auto_flood" | "auto_error_spike" | "operator" | "hermes_agent" => source,
            _ => "operator",
        };
        let clean_reason = if reason.trim().is_empty() {
            "Manual temporary block".to_string()
        } else {
            reason.trim().chars().take(240).collect()
        };

        let existing = sqlx::query_as::<_, IpBanRow>(
            "SELECT * FROM ip_bans WHERE ip = ?1 AND status = 'active' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&canonical)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten();

        let (row, is_new) = match existing {
            Some(prev) => {
                let _ = sqlx::query(
                    "UPDATE ip_bans SET reason = ?1, expires_at = ?2, requests_observed = MAX(requests_observed, ?3) WHERE id = ?4",
                )
                .bind(&clean_reason)
                .bind(&expires_at)
                .bind(requests_observed)
                .bind(prev.id)
                .execute(&self.pool)
                .await;
                let updated = sqlx::query_as::<_, IpBanRow>("SELECT * FROM ip_bans WHERE id = ?1")
                    .bind(prev.id)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(|e| (500u16, e.to_string()))?;
                (updated, false)
            }
            None => {
                let res = sqlx::query(
                    r#"
                    INSERT INTO ip_bans (ip, reason, source, project_slug, status, requests_observed, expires_at, created_at)
                    VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7)
                    "#,
                )
                .bind(&canonical)
                .bind(&clean_reason)
                .bind(safe_source)
                .bind(project_slug)
                .bind(requests_observed)
                .bind(&expires_at)
                .bind(&now_str)
                .execute(&self.pool)
                .await
                .map_err(|e| (500u16, e.to_string()))?;
                let id = res.last_insert_rowid();
                let inserted = sqlx::query_as::<_, IpBanRow>("SELECT * FROM ip_bans WHERE id = ?1")
                    .bind(id)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(|e| (500u16, e.to_string()))?;
                (inserted, true)
            }
        };

        let _synced = self.sync_traefik_bans_file().await;
        if is_new {
            record_activity(
                &self.pool,
                project_slug,
                "traffic_ip_ban",
                actor,
                &format!("Temporarily banned {} for {}m — {}", canonical, mins, clean_reason),
                "warn",
            )
            .await;
        }
        Ok((row, is_new))
    }

    pub async fn lift_ban(&self, raw_ip: &str, actor: &str) -> AppResult<()> {
        let ip = IpAddr::from_str(raw_ip.trim())
            .map_err(|_| AppError::Validation(format!("Invalid IP address '{}'", raw_ip.trim())))?;
        let canonical = ip.to_string();
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE ip_bans SET status = 'lifted', lifted_at = ?1 WHERE ip = ?2 AND status = 'active'",
        )
        .bind(&now)
        .bind(&canonical)
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("No active ban found for {}", canonical)));
        }
        let _ = self.sync_traefik_bans_file().await;
        record_activity(
            &self.pool,
            "traffic",
            "traffic_ip_unban",
            actor,
            &format!("Lifted IP ban for {}", canonical),
            "ok",
        )
        .await;
        Ok(())
    }

    pub async fn expire_elapsed_bans(&self) -> usize {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE ip_bans SET status = 'expired', lifted_at = ?1 WHERE status = 'active' AND expires_at IS NOT NULL AND expires_at <= ?1",
        )
        .bind(&now)
        .execute(&self.pool)
        .await;
        let changed = res.map(|r| r.rows_affected() as usize).unwrap_or(0);
        if changed > 0 {
            let _ = self.sync_traefik_bans_file().await;
        }
        changed
    }

    pub async fn sync_traefik_bans_file(&self) -> bool {
        let cfg = self.load_config().await;
        let path_str = cfg.traefik_bans_file_path.trim();
        if path_str.is_empty() {
            self.state.write().await.bans_file_writable = false;
            return false;
        }
        let bans = self.list_bans(true).await;
        let ips: Vec<String> = bans.into_iter().map(|b| b.ip).collect();
        let allowlist = self.allowlist_strings().await;
        let entrypoint = self.load_traefik_entrypoint().await;
        let yaml = render_traefik_bans_yaml(&ips, &entrypoint, &allowlist);

        let target = Path::new(path_str);
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                if std::fs::create_dir_all(parent).is_err() {
                    self.state.write().await.bans_file_writable = false;
                    return false;
                }
            }
        }
        let tmp_path = format!("{}.tmp", path_str);
        let ok = std::fs::write(&tmp_path, yaml.as_bytes()).is_ok()
            && std::fs::rename(&tmp_path, target).is_ok();
        if !ok {
            let _ = std::fs::remove_file(&tmp_path);
        }
        self.state.write().await.bans_file_writable = ok;
        ok
    }

    pub async fn run_tick(&self) {
        let cfg = self.load_config().await;
        if !cfg.enabled {
            return;
        }
        self.expire_elapsed_bans().await;
        self.poll_access_log(&cfg).await;
        self.evaluate_window_and_bans(&cfg).await;

        let do_net = {
            let g = self.state.read().await;
            g.last_net_at
                .map(|t| t.elapsed() >= Duration::from_secs(30))
                .unwrap_or(true)
        };
        if do_net {
            self.poll_network_io(&cfg).await;
        }
    }

    async fn poll_access_log(&self, cfg: &TrafficWatcherConfig) {
        let path_str = cfg.traefik_access_log_path.trim();
        if path_str.is_empty() || !Path::new(path_str).exists() {
            self.state.write().await.access_log_present = false;
            return;
        }
        let meta = match std::fs::metadata(path_str) {
            Ok(m) => m,
            Err(_) => {
                self.state.write().await.access_log_present = false;
                return;
            }
        };
        let file_len = meta.len();

        let offset = {
            let mut g = self.state.write().await;
            g.access_log_present = true;
            if g.log_path_seen != path_str {
                g.log_path_seen = path_str.to_string();
                g.log_offset = None;
            }
            let off = next_tail_read_offset(g.log_offset, file_len);
            if g.log_offset.is_none() {
                g.log_offset = Some(off);
                return;
            }
            off
        };

        if file_len <= offset {
            return;
        }

        // Cap read to 4 MB per tick to prevent OOM during extreme bursts
        let to_read = (file_len - offset).min(4 * 1024 * 1024);
        let Ok(mut file) = std::fs::File::open(path_str) else {
            return;
        };
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return;
        }
        let mut buf = vec![0u8; to_read as usize];
        let Ok(n) = file.read(&mut buf) else {
            return;
        };
        let chunk = String::from_utf8_lossy(&buf[..n]);
        let now = Utc::now();

        let mut parsed_events = Vec::new();
        for line in chunk.lines() {
            if let Some(e) = parse_traefik_access_log_line(line) {
                let route_key = if !e.router_name.is_empty() {
                    e.router_name
                        .split('@')
                        .next()
                        .unwrap_or(&e.router_name)
                        .to_string()
                } else {
                    e.host.clone()
                };
                parsed_events.push(WindowEvent {
                    at: now,
                    client_ip: e.client_ip,
                    route_key,
                    status: e.status,
                    is_static: e.is_static,
                    bytes_sent: e.bytes_sent,
                });
            }
        }

        let mut g = self.state.write().await;
        g.log_offset = Some(offset + n as u64);
        let cutoff = now - chrono::Duration::seconds(60);
        while g.events.front().map(|e| e.at < cutoff).unwrap_or(false) {
            g.events.pop_front();
        }
        for ev in parsed_events {
            if g.events.len() < 100_000 {
                g.events.push_back(ev);
            }
        }
    }

    async fn evaluate_window_and_bans(&self, cfg: &TrafficWatcherConfig) {
        let now = Utc::now();
        let cutoff = now - chrono::Duration::seconds(60);
        let (ip_stats, route_stats, do_rollup) = {
            let mut g = self.state.write().await;
            while g.events.front().map(|e| e.at < cutoff).unwrap_or(false) {
                g.events.pop_front();
            }
            let mut ips: HashMap<String, (u32, u32, u32, u32)> = HashMap::new(); // total, non_static, 429, err
            let mut routes: HashMap<String, (u32, u32, u32, u32)> = HashMap::new(); // total, 4xx, 5xx, 429
            for e in &g.events {
                let entry = ips.entry(e.client_ip.clone()).or_insert((0, 0, 0, 0));
                entry.0 += 1;
                let count_non_static = !e.is_static || e.status == 429 || e.status >= 500;
                if count_non_static {
                    entry.1 += 1;
                }
                if e.status == 429 {
                    entry.2 += 1;
                }
                if e.status >= 400 {
                    entry.3 += 1;
                }
                let r = routes.entry(e.route_key.clone()).or_insert((0, 0, 0, 0));
                r.0 += 1;
                if (400..500).contains(&e.status) {
                    r.1 += 1;
                }
                if e.status >= 500 {
                    r.2 += 1;
                }
                if e.status == 429 {
                    r.3 += 1;
                }
            }
            let rollup = g
                .last_rollup_at
                .map(|t| t.elapsed() >= Duration::from_secs(60))
                .unwrap_or(true);
            if rollup {
                g.last_rollup_at = Some(Instant::now());
            }
            (ips, routes, rollup)
        };

        let allowlist = self.allowlist_strings().await;
        for (ip_str, (total, non_static, r429, _err)) in ip_stats {
            let Ok(ip) = IpAddr::from_str(&ip_str) else {
                continue;
            };
            if is_protected_ip(ip, &allowlist) {
                continue;
            }
            if let Some(reason_kind) = evaluate_ip_flood(cfg, non_static, total, r429) {
                let reason = if reason_kind == "ip_flood_429" {
                    format!("Triggered {} HTTP 429 responses/min", r429)
                } else {
                    format!("Flooded {} non-static requests/min", non_static)
                };
                if cfg.auto_ban_enabled {
                    match self
                        .create_ban(
                            &ip_str,
                            &reason,
                            "auto_flood",
                            "",
                            Some(cfg.default_ban_duration_mins),
                            total as i64,
                            "system",
                        )
                        .await
                    {
                        Ok((_, is_new)) if is_new => {
                            let synced = self.state.read().await.bans_file_writable;
                            let action = if synced {
                                "ip_banned"
                            } else {
                                "ban_recorded_no_traefik_file"
                            };
                            self.open_and_notify_incident(
                                "",
                                "",
                                &ip_str,
                                "ip_flood",
                                "critical",
                                &format!("Auto-banned {} after traffic flood", ip_str),
                                &reason,
                                non_static as f64,
                                cfg.default_ip_ban_threshold_per_min as f64,
                                action,
                            )
                            .await;
                        }
                        _ => {}
                    }
                } else {
                    self.open_and_notify_incident(
                        "",
                        "",
                        &ip_str,
                        "ip_flood",
                        "warning",
                        &format!("IP flood detected from {}", ip_str),
                        &reason,
                        non_static as f64,
                        cfg.default_ip_ban_threshold_per_min as f64,
                        "alert_only",
                    )
                    .await;
                }
            }
        }

        if do_rollup {
            let now_str = now.to_rfc3339();
            for (scope, (rpm, e4, e5, e429)) in route_stats {
                let _ = sqlx::query(
                    "INSERT INTO traffic_samples (recorded_at, scope, kind, requests_per_min, errors_4xx, errors_5xx, rate_limited_429) VALUES (?1, ?2, 'http_route', ?3, ?4, ?5, ?6)",
                )
                .bind(&now_str)
                .bind(&scope)
                .bind(rpm as i64)
                .bind(e4 as i64)
                .bind(e5 as i64)
                .bind(e429 as i64)
                .execute(&self.pool)
                .await;

                if rpm >= cfg.error_spike_min_requests {
                    let err_pct = ((e4 + e5) as f64 / rpm as f64) * 100.0;
                    if err_pct >= cfg.error_spike_percent {
                        self.open_and_notify_incident(
                            &scope,
                            &scope,
                            "",
                            "error_spike",
                            "warning",
                            &format!("Elevated HTTP error rate on {} ({:.0}%)", scope, err_pct),
                            &format!("{} 4xx/5xx out of {} requests in the last minute.", e4 + e5, rpm),
                            err_pct,
                            cfg.error_spike_percent,
                            "alert_only",
                        )
                        .await;
                    }
                }
            }
        }
    }

    async fn poll_network_io(&self, cfg: &TrafficWatcherConfig) {
        let stats = self.docker.container_network_bytes().await;
        let now = Instant::now();
        let mut g = self.state.write().await;
        g.last_net_at = Some(now);
        let mut spikes = Vec::new();
        for (name, _id, rx, tx) in stats {
            if let Some((prev_t, prev_rx, prev_tx)) = g.prev_net.insert(name.clone(), (now, rx, tx)) {
                let secs = now.duration_since(prev_t).as_secs_f64().max(1.0);
                let rx_bps = rx.saturating_sub(prev_rx) as f64 / secs;
                let tx_bps = tx.saturating_sub(prev_tx) as f64 / secs;
                g.live_net.insert(name.clone(), (rx_bps, tx_bps));
                let rx_mb_s = rx_bps / 1_048_576.0;
                if rx_mb_s >= cfg.net_rx_burst_mb_per_sec {
                    spikes.push((name, rx_mb_s));
                }
            }
        }
        drop(g);

        for (name, rx_mb_s) in spikes {
            self.open_and_notify_incident(
                &name,
                &name,
                "",
                "net_io_spike",
                "warning",
                &format!("High inbound network burst on {} ({:.1} MB/s)", name, rx_mb_s),
                &format!("Container RX exceeded {:.1} MB/s threshold.", cfg.net_rx_burst_mb_per_sec),
                rx_mb_s,
                cfg.net_rx_burst_mb_per_sec,
                "alert_only",
            )
            .await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_and_notify_incident(
        &self,
        project_slug: &str,
        container_name: &str,
        client_ip: &str,
        rule_kind: &str,
        severity: &str,
        title: &str,
        detail: &str,
        metric_value: f64,
        baseline_value: f64,
        action_taken: &str,
    ) {
        let now_str = Utc::now().to_rfc3339();
        let existing = sqlx::query_as::<_, TrafficIncidentRow>(
            "SELECT * FROM traffic_incidents WHERE rule_kind = ?1 AND client_ip = ?2 AND project_slug = ?3 AND status != 'resolved' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(rule_kind)
        .bind(client_ip)
        .bind(project_slug)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten();

        let (id, should_notify) = match existing {
            Some(row) => {
                let _ = sqlx::query(
                    "UPDATE traffic_incidents SET severity = ?1, title = ?2, detail = ?3, metric_value = ?4, action_taken = ?5, updated_at = ?6 WHERE id = ?7",
                )
                .bind(severity)
                .bind(title)
                .bind(detail)
                .bind(metric_value)
                .bind(action_taken)
                .bind(&now_str)
                .bind(row.id)
                .execute(&self.pool)
                .await;
                (row.id, false)
            }
            None => {
                let res = sqlx::query(
                    r#"
                    INSERT INTO traffic_incidents (
                        project_slug, container_name, client_ip, rule_kind, severity, status,
                        title, detail, metric_value, baseline_value, action_taken, webhook_status,
                        created_at, updated_at
                    )
                    VALUES (?1, ?2, ?3, ?4, ?5, 'open', ?6, ?7, ?8, ?9, ?10, 'not_sent', ?11, ?11)
                    "#,
                )
                .bind(project_slug)
                .bind(container_name)
                .bind(client_ip)
                .bind(rule_kind)
                .bind(severity)
                .bind(title)
                .bind(detail)
                .bind(metric_value)
                .bind(baseline_value)
                .bind(action_taken)
                .bind(&now_str)
                .execute(&self.pool)
                .await;
                (res.map(|r| r.last_insert_rowid()).unwrap_or(0), true)
            }
        };

        if !should_notify {
            return;
        }
        let (enabled, url, secret) = self.storage_watcher.load_webhook_settings().await;
        if !enabled || url.trim().is_empty() {
            let _ = sqlx::query("UPDATE traffic_incidents SET webhook_status = 'disabled' WHERE id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await;
            return;
        }
        let payload = serde_json::json!({
            "event": format!("traffic.{}", rule_kind),
            "incident_id": id,
            "severity": severity,
            "project_slug": project_slug,
            "container_name": container_name,
            "client_ip": client_ip,
            "action_taken": action_taken,
            "metric_value": metric_value,
            "baseline_value": baseline_value,
            "title": title,
            "detail": detail,
            "agent_api": {
                "traffic_url": "/api/agent/v1/traffic",
                "bans_url": "/api/agent/v1/traffic/bans"
            },
            "occurred_at": now_str
        });
        let delivery = self
            .storage_watcher
            .dispatch_webhook(&format!("traffic.{}", rule_kind), &url, &secret, &payload)
            .await;
        if delivery.ok {
            let _ = sqlx::query(
                "UPDATE traffic_incidents SET webhook_status = 'delivered', last_notified_at = ?1 WHERE id = ?2",
            )
            .bind(&now_str)
            .bind(id)
            .execute(&self.pool)
            .await;
        } else {
            let _ = sqlx::query("UPDATE traffic_incidents SET webhook_status = 'failed' WHERE id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await;
        }
    }

    pub async fn get_app_history(&self, slug: &str, hours: i64) -> Vec<TrafficSampleRow> {
        let since = (Utc::now() - chrono::Duration::hours(hours.clamp(1, 168))).to_rfc3339();
        sqlx::query_as::<_, TrafficSampleRow>(
            "SELECT recorded_at, scope, kind, requests_per_min, errors_4xx, errors_5xx, rate_limited_429, rx_bytes_per_sec, tx_bytes_per_sec FROM traffic_samples WHERE scope = ?1 AND recorded_at >= ?2 ORDER BY recorded_at ASC",
        )
        .bind(slug)
        .bind(&since)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default()
    }

    pub async fn build_overview(&self) -> TrafficOverviewResponse {
        let config = self.load_config().await;
        let entrypoint = self.load_traefik_entrypoint().await;
        let active_bans = self.list_bans(true).await;
        let allowlist = self.list_allowlist().await;
        let allowlist_strs: Vec<String> = allowlist.iter().map(|a| a.cidr_or_ip.clone()).collect();
        let banned_set: std::collections::HashSet<String> =
            active_bans.iter().map(|b| b.ip.clone()).collect();
        let open_incidents = self.list_incidents(Some("open")).await;

        let projects: Vec<(String, String, String)> =
            sqlx::query_as("SELECT slug, name, compose_mode FROM projects ORDER BY name ASC")
                .fetch_all(&self.pool)
                .await
                .unwrap_or_default();

        let (top_ips, route_map, live_rpm, net_map, access_log_present, bans_file_writable) = {
            let g = self.state.read().await;
            let mut ip_acc: HashMap<String, (u32, u32, u32, u32, u32, u64, HashMap<String, u32>)> =
                HashMap::new();
            let mut r_acc: HashMap<String, (u32, u32, u32, u32)> = HashMap::new();
            for e in &g.events {
                let ent = ip_acc
                    .entry(e.client_ip.clone())
                    .or_insert((0, 0, 0, 0, 0, 0, HashMap::new()));
                ent.0 += 1;
                if !e.is_static || e.status == 429 || e.status >= 500 {
                    ent.1 += 1;
                }
                if (400..500).contains(&e.status) {
                    ent.2 += 1;
                }
                if e.status >= 500 {
                    ent.3 += 1;
                }
                if e.status == 429 {
                    ent.4 += 1;
                }
                ent.5 = ent.5.saturating_add(e.bytes_sent);
                *ent.6.entry(e.route_key.clone()).or_insert(0) += 1;

                let rm = r_acc.entry(e.route_key.clone()).or_insert((0, 0, 0, 0));
                rm.0 += 1;
                if (400..500).contains(&e.status) {
                    rm.1 += 1;
                }
                if e.status >= 500 {
                    rm.2 += 1;
                }
                if e.status == 429 {
                    rm.3 += 1;
                }
            }
            let mut top: Vec<LiveClientIpStat> = ip_acc
                .into_iter()
                .map(|(ip, (req, ns, e4, e5, e429, bytes, routes))| {
                    let top_route = routes
                        .into_iter()
                        .max_by_key(|(_, c)| *c)
                        .map(|(k, _)| k)
                        .unwrap_or_default();
                    let is_protected = IpAddr::from_str(&ip)
                        .map(|parsed| is_protected_ip(parsed, &allowlist_strs))
                        .unwrap_or(true);
                    let is_banned = banned_set.contains(&ip);
                    LiveClientIpStat {
                        ip,
                        requests_60s: req,
                        non_static_60s: ns,
                        errors_4xx: e4,
                        errors_5xx: e5,
                        rate_limited_429: e429,
                        bytes_sent: bytes,
                        top_route,
                        is_protected,
                        is_banned,
                    }
                })
                .collect();
            top.sort_by(|a, b| b.requests_60s.cmp(&a.requests_60s));
            top.truncate(50);

            (
                top,
                r_acc,
                g.events.len() as u32,
                g.live_net.clone(),
                g.access_log_present,
                g.bans_file_writable,
            )
        };

        let peak_rx_bytes_per_sec = net_map
            .values()
            .map(|(rx, _)| *rx)
            .fold(0.0_f64, f64::max);

        let mut apps = Vec::with_capacity(projects.len());
        for (slug, name, compose_mode) in projects {
            let policy = self.load_project_policy(&slug).await;
            let mut rpm = 0u32;
            let mut e4 = 0u32;
            let mut e5 = 0u32;
            let mut e429 = 0u32;
            for (rk, (tr, t4, t5, t429)) in &route_map {
                if rk == &slug || rk.starts_with(&format!("{}-", slug)) || rk.contains(&slug) {
                    rpm += tr;
                    e4 += t4;
                    e5 += t5;
                    e429 += t429;
                }
            }
            let error_percent = if rpm > 0 {
                ((e4 + e5) as f64 / rpm as f64) * 100.0
            } else {
                0.0
            };
            let mut rx = 0.0_f64;
            let mut tx = 0.0_f64;
            for (cname, (nrx, ntx)) in &net_map {
                if cname.contains(&slug) {
                    rx += nrx;
                    tx += ntx;
                }
            }
            apps.push(AppTrafficSummary {
                project_slug: slug,
                name,
                compose_mode,
                requests_per_min: rpm,
                errors_4xx: e4,
                errors_5xx: e5,
                rate_limited_429: e429,
                error_percent,
                rx_bytes_per_sec: rx,
                tx_bytes_per_sec: tx,
                policy,
            });
        }

        let active_alerts_count = open_incidents.len();
        let active_critical_count = open_incidents
            .iter()
            .filter(|i| i.severity == "critical")
            .count();
        let active_bans_count = active_bans.len();
        let traefik_setup_snippet = build_traefik_setup_snippet(
            &config.traefik_access_log_path,
            &config.traefik_bans_file_path,
            &entrypoint,
        );

        TrafficOverviewResponse {
            config,
            traefik_entrypoint: entrypoint,
            access_log_present,
            bans_file_writable,
            live_rpm,
            active_bans_count,
            active_alerts_count,
            active_critical_count,
            peak_rx_bytes_per_sec,
            top_ips,
            active_bans,
            apps,
            allowlist,
            open_incidents,
            traefik_setup_snippet,
        }
    }

    pub async fn prune_old_samples(&self) {
        let cutoff = (Utc::now() - chrono::Duration::days(7)).to_rfc3339();
        let _ = sqlx::query("DELETE FROM traffic_samples WHERE recorded_at < ?1")
            .bind(&cutoff)
            .execute(&self.pool)
            .await;
    }
}

pub fn spawn_traffic_watcher(service: TrafficWatcherService) {
    tokio::spawn(async move {
        let mut tick: u64 = 0;
        tokio::time::sleep(Duration::from_secs(6)).await;
        let _ = service.sync_traefik_bans_file().await;
        loop {
            service.run_tick().await;
            if tick % 240 == 0 {
                service.prune_old_samples().await;
            }
            tick = tick.wrapping_add(1);
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

pub const TRAFFIC_WATCHER_CONFIG_KEY: &str = "traffic_watcher_config";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TrafficWatcherConfig {
    pub enabled: bool,
    pub auto_ban_enabled: bool,
    pub traefik_access_log_path: String,
    pub traefik_bans_file_path: String,
    pub default_ip_ban_threshold_per_min: u32,
    pub default_ip_ban_429_threshold_per_min: u32,
    pub default_ban_duration_mins: u64,
    pub route_spike_multiplier: f64,
    pub route_min_rpm_for_spike: u32,
    pub error_spike_percent: f64,
    pub error_spike_min_requests: u32,
    pub net_rx_burst_mb_per_sec: f64,
    pub alert_cooldown_mins: u64,
}

impl Default for TrafficWatcherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_ban_enabled: true,
            traefik_access_log_path: "/srv/dockdeck/traefik/access.log".to_string(),
            traefik_bans_file_path: "/srv/dockdeck/traefik/dockdeck-bans.yml".to_string(),
            default_ip_ban_threshold_per_min: 600,
            default_ip_ban_429_threshold_per_min: 100,
            default_ban_duration_mins: 30,
            route_spike_multiplier: 5.0,
            route_min_rpm_for_spike: 120,
            error_spike_percent: 40.0,
            error_spike_min_requests: 50,
            net_rx_burst_mb_per_sec: 25.0,
            alert_cooldown_mins: 15,
        }
    }
}

impl TrafficWatcherConfig {
    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.traefik_access_log_path = out.traefik_access_log_path.trim().to_string();
        out.traefik_bans_file_path = out.traefik_bans_file_path.trim().to_string();
        out.default_ip_ban_threshold_per_min = out.default_ip_ban_threshold_per_min.clamp(60, 20_000);
        out.default_ip_ban_429_threshold_per_min = out.default_ip_ban_429_threshold_per_min.clamp(10, 5_000);
        out.default_ban_duration_mins = out.default_ban_duration_mins.clamp(5, 1440);
        out.route_spike_multiplier = if out.route_spike_multiplier.is_finite() {
            out.route_spike_multiplier.clamp(2.0, 50.0)
        } else {
            5.0
        };
        out.route_min_rpm_for_spike = out.route_min_rpm_for_spike.clamp(20, 50_000);
        out.error_spike_percent = if out.error_spike_percent.is_finite() {
            out.error_spike_percent.clamp(10.0, 95.0)
        } else {
            40.0
        };
        out.error_spike_min_requests = out.error_spike_min_requests.clamp(10, 5_000);
        out.net_rx_burst_mb_per_sec = if out.net_rx_burst_mb_per_sec.is_finite() {
            out.net_rx_burst_mb_per_sec.clamp(1.0, 500.0)
        } else {
            25.0
        };
        out.alert_cooldown_mins = out.alert_cooldown_mins.clamp(1, 1440);
        out
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ParsedAccessLogEntry {
    pub client_ip: String,
    pub router_name: String,
    pub host: String,
    pub path: String,
    pub status: u16,
    pub is_static: bool,
    pub bytes_sent: u64,
}

fn ipv4_in_cidr(ip: Ipv4Addr, net: Ipv4Addr, prefix: u8) -> bool {
    if prefix > 32 {
        return false;
    }
    if prefix == 0 {
        return true;
    }
    let mask = u32::MAX << (32 - prefix);
    (u32::from(ip) & mask) == (u32::from(net) & mask)
}

fn ipv6_in_cidr(ip: Ipv6Addr, net: Ipv6Addr, prefix: u8) -> bool {
    if prefix > 128 {
        return false;
    }
    if prefix == 0 {
        return true;
    }
    let mask = u128::MAX << (128 - prefix);
    (u128::from(ip) & mask) == (u128::from(net) & mask)
}

pub fn parse_cidr_match(ip: IpAddr, entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return false;
    }
    let candidate = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        IpAddr::V4(_) => ip,
    };
    if let Some((addr_str, prefix_str)) = trimmed.split_once('/') {
        let Ok(prefix) = prefix_str.parse::<u8>() else {
            return false;
        };
        let Ok(net_ip) = IpAddr::from_str(addr_str.trim()) else {
            return false;
        };
        match (candidate, net_ip) {
            (IpAddr::V4(a), IpAddr::V4(n)) => ipv4_in_cidr(a, n, prefix),
            (IpAddr::V6(a), IpAddr::V6(n)) => ipv6_in_cidr(a, n, prefix),
            _ => false,
        }
    } else if let Ok(exact) = IpAddr::from_str(trimmed) {
        let norm_exact = match exact {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(exact),
            IpAddr::V4(_) => exact,
        };
        candidate == norm_exact
    } else {
        false
    }
}

pub fn is_valid_ip_or_cidr(entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    if let Some((addr_str, prefix_str)) = trimmed.split_once('/') {
        let Ok(prefix) = prefix_str.parse::<u8>() else {
            return false;
        };
        match IpAddr::from_str(addr_str) {
            Ok(IpAddr::V4(_)) => prefix <= 32,
            Ok(IpAddr::V6(_)) => prefix <= 128,
            Err(_) => false,
        }
    } else {
        IpAddr::from_str(trimmed).is_ok()
    }
}

fn is_builtin_protected_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1])) // Tailscale / CGNAT 100.64.0.0/10
}

pub fn is_protected_ip(ip: IpAddr, allowlist: &[String]) -> bool {
    let builtin = match ip {
        IpAddr::V4(v4) => is_builtin_protected_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                is_builtin_protected_ipv4(mapped)
            } else {
                let s = v6.segments();
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                    || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 ULA
            }
        }
    };
    if builtin {
        return true;
    }
    allowlist.iter().any(|entry| parse_cidr_match(ip, entry))
}

pub fn extract_real_client_ip(val: &serde_json::Value) -> Option<IpAddr> {
    // 1. Cloudflare Tunnel header (Traefik JSON logs prefix request headers with `request_`)
    for key in [
        "request_Cf-Connecting-Ip",
        "request_CF-Connecting-IP",
        "request_cf-connecting-ip",
    ] {
        if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
            if let Ok(ip) = IpAddr::from_str(s.trim()) {
                return Some(ip);
            }
        }
    }

    // 2. X-Forwarded-For fallback (prefer leftmost valid public IP, else leftmost valid IP)
    for key in ["request_X-Forwarded-For", "request_x-forwarded-for"] {
        if let Some(raw) = val.get(key).and_then(|v| v.as_str()) {
            let mut first_valid = None;
            for part in raw.split(',') {
                if let Ok(ip) = IpAddr::from_str(part.trim()) {
                    if first_valid.is_none() {
                        first_valid = Some(ip);
                    }
                    if !is_protected_ip(ip, &[]) {
                        return Some(ip);
                    }
                }
            }
            if first_valid.is_some() {
                return first_valid;
            }
        }
    }

    // 3. Direct ClientHost fallback
    if let Some(raw) = val.get("ClientHost").and_then(|v| v.as_str()) {
        if let Ok(ip) = IpAddr::from_str(raw.trim()) {
            return Some(ip);
        }
    }
    None
}

pub fn is_static_asset_path(path: &str) -> bool {
    let base = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    const EXTS: &[&str] = &[
        ".js", ".mjs", ".css", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg",
        ".ico", ".woff", ".woff2", ".ttf", ".eot", ".map", ".avif",
    ];
    EXTS.iter().any(|ext| base.ends_with(ext))
}

pub fn parse_traefik_access_log_line(line: &str) -> Option<ParsedAccessLogEntry> {
    let trimmed = line.trim();
    if trimmed.is_empty() || !trimmed.starts_with('{') {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let router_name = val
        .get("RouterName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if router_name == "dockdeck-ip-bans@file" {
        return None;
    }
    let ip = extract_real_client_ip(&val)?;
    let host = val
        .get("RequestHost")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let path = val
        .get("RequestPath")
        .and_then(|v| v.as_str())
        .unwrap_or("/")
        .to_string();
    let status = val
        .get("DownstreamStatus")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u16;
    let bytes_sent = val
        .get("DownstreamContentSize")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let is_static = is_static_asset_path(&path);

    Some(ParsedAccessLogEntry {
        client_ip: ip.to_string(),
        router_name,
        host,
        path,
        status,
        is_static,
        bytes_sent,
    })
}

pub fn render_traefik_bans_yaml(
    active_ips: &[String],
    entrypoint: &str,
    allowlist: &[String],
) -> String {
    let ep = entrypoint.trim();
    let safe_ep = if !ep.is_empty()
        && ep
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        ep
    } else {
        "web"
    };

    let mut clean_ips: Vec<String> = active_ips
        .iter()
        .filter_map(|s| IpAddr::from_str(s.trim()).ok())
        .filter(|ip| !is_protected_ip(*ip, allowlist))
        .map(|ip| ip.to_string())
        .collect();
    clean_ips.sort();
    clean_ips.dedup();

    if clean_ips.is_empty() {
        return "# Managed automatically by DockDeck Traffic Watcher — no active IP bans.\nhttp: {}\n"
            .to_string();
    }

    let rule = clean_ips
        .iter()
        .map(|ip| format!("Header(`CF-Connecting-IP`, `{}`)", ip))
        .collect::<Vec<_>>()
        .join(" || ");

    format!(
        r#"# Managed automatically by DockDeck Traffic Watcher — do not edit manually.
http:
  middlewares:
    dockdeck-deny:
      ipAllowList:
        sourceRange:
          - "192.0.2.255/32"
  routers:
    dockdeck-ip-bans:
      rule: "{rule}"
      entryPoints:
        - {ep}
      priority: 10000
      middlewares:
        - dockdeck-deny
      service: noop@internal
"#,
        rule = rule,
        ep = safe_ep
    )
}

pub fn build_traefik_setup_snippet(
    access_log_path: &str,
    bans_file_path: &str,
    entrypoint: &str,
) -> String {
    let ep = if entrypoint.trim().is_empty() {
        "web"
    } else {
        entrypoint.trim()
    };
    let log_dir = std::path::Path::new(access_log_path)
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "/srv/dockdeck/traefik".to_string());
    let bans_name = std::path::Path::new(bans_file_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "dockdeck-bans.yml".to_string());
    format!(
        r#"# 1. Bind-mount this shared host directory into your Traefik v3 container:
#    volumes:
#      - {log_dir}:/etc/traefik/dockdeck
#
# 2. Add to Traefik static config (traefik.yml):
#    NOTE: Only allow ingress to entrypoint '{ep}' via cloudflared so CF-Connecting-IP cannot be spoofed.
entryPoints:
  {ep}:
    address: ":80"

accessLog:
  filePath: "/etc/traefik/dockdeck/access.log"
  format: json
  fields:
    headers:
      defaultMode: drop
      names:
        Cf-Connecting-Ip: keep
        X-Forwarded-For: keep

providers:
  file:
    filename: "/etc/traefik/dockdeck/{bans_name}"
    watch: true
"#,
        log_dir = log_dir,
        ep = ep,
        bans_name = bans_name
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;
    use std::str::FromStr;

    #[test]
    fn test_extract_real_client_ip_precedence_and_injection_rejection() {
        let cf = serde_json::json!({
            "request_Cf-Connecting-Ip": "203.0.113.9",
            "request_X-Forwarded-For": "198.51.100.2, 10.0.0.1",
            "ClientHost": "172.18.0.5"
        });
        assert_eq!(extract_real_client_ip(&cf), Some(IpAddr::from_str("203.0.113.9").unwrap()));

        let evil = serde_json::json!({
            "request_Cf-Connecting-Ip": "1.2.3.4`) || Host(`*",
            "request_X-Forwarded-For": "198.51.100.7, 172.18.0.1",
            "ClientHost": "172.18.0.5"
        });
        assert_eq!(extract_real_client_ip(&evil), Some(IpAddr::from_str("198.51.100.7").unwrap()));

        let fallback = serde_json::json!({
            "ClientHost": "192.0.2.42"
        });
        assert_eq!(extract_real_client_ip(&fallback), Some(IpAddr::from_str("192.0.2.42").unwrap()));

        let bad_all = serde_json::json!({
            "request_Cf-Connecting-Ip": "not-an-ip",
            "ClientHost": "bad"
        });
        assert_eq!(extract_real_client_ip(&bad_all), None);
    }

    #[test]
    fn test_is_protected_ip_ipv4_ipv6_mapped_and_cidr() {
        let allowlist = vec!["198.51.100.0/24".to_string(), "203.0.113.5".to_string()];
        let check = |s: &str| is_protected_ip(IpAddr::from_str(s).unwrap(), &allowlist);

        assert!(check("127.0.0.1"));
        assert!(check("10.0.0.5"));
        assert!(check("172.18.0.2"));
        assert!(check("192.168.1.10"));
        assert!(check("169.254.1.1"));
        assert!(check("100.64.0.5"));
        assert!(check("100.100.100.200"));
        assert!(check("::1"));
        assert!(check("fe80::1"));
        assert!(check("fd00::1"));
        // IPv4-mapped IPv6
        assert!(check("::ffff:127.0.0.1"));
        assert!(check("::ffff:100.64.0.5"));
        assert!(check("::ffff:192.168.1.1"));
        // Operator allowlist
        assert!(check("198.51.100.42"));
        assert!(check("203.0.113.5"));
        // Normal public IPs
        assert!(!check("203.0.113.42"));
        assert!(!check("8.8.8.8"));
        assert!(!check("2001:db8::1"));
    }

    #[test]
    fn test_is_static_asset_path_and_access_log_parser() {
        assert!(is_static_asset_path("/assets/index-abc.js"));
        assert!(is_static_asset_path("/styles/app.css?v=2"));
        assert!(is_static_asset_path("/favicon.ico"));
        assert!(!is_static_asset_path("/api/v1/login"));
        assert!(!is_static_asset_path("/"));

        let line = r#"{"request_Cf-Connecting-Ip":"203.0.113.9","RouterName":"my-app@docker","RequestHost":"app.example.com","RequestPath":"/api/login","DownstreamStatus":429,"DownstreamContentSize":128}"#;
        let parsed = parse_traefik_access_log_line(line).expect("should parse");
        assert_eq!(parsed.client_ip, "203.0.113.9");
        assert_eq!(parsed.router_name, "my-app@docker");
        assert_eq!(parsed.status, 429);
        assert!(!parsed.is_static);

        let blocked_line = r#"{"request_Cf-Connecting-Ip":"203.0.113.9","RouterName":"dockdeck-ip-bans@file","RequestPath":"/","DownstreamStatus":403}"#;
        assert!(parse_traefik_access_log_line(blocked_line).is_none());
    }

    #[test]
    fn test_render_traefik_bans_yaml_pure_403_and_sanitization() {
        let empty_yml = render_traefik_bans_yaml(&[], "web", &[]);
        assert!(empty_yml.contains("http: {}"));

        let ips = vec![
            "203.0.113.9".to_string(),
            "127.0.0.1".to_string(),
            "100.64.0.5".to_string(),
            "1.2.3.4`) || Host(`*".to_string(),
            "198.51.100.4".to_string(),
        ];
        let allow = vec!["198.51.100.4".to_string()];
        let yml = render_traefik_bans_yaml(&ips, "web", &allow);
        assert!(yml.contains("192.0.2.255/32"));
        assert!(yml.contains("noop@internal"));
        assert!(yml.contains("Header(`CF-Connecting-IP`, `203.0.113.9`)"));
        assert!(yml.contains("- web"));
        assert!(!yml.contains("127.0.0.1"));
        assert!(!yml.contains("100.64.0.5"));
        assert!(!yml.contains("198.51.100.4"));
        assert!(!yml.contains("Host(`*"));
    }

    #[test]
    fn test_ip_flood_evaluation_static_exclusion_and_429_threshold() {
        let cfg = TrafficWatcherConfig::default();
        assert_eq!(evaluate_ip_flood(&cfg, 50, 200, 0), None);
        assert_eq!(evaluate_ip_flood(&cfg, 600, 600, 0), Some("ip_flood_non_static"));
        assert_eq!(evaluate_ip_flood(&cfg, 10, 120, 100), Some("ip_flood_429"));
    }

    #[test]
    fn test_log_tail_offset_handles_rotation() {
        assert_eq!(next_tail_read_offset(Some(5000), 1200), 0); // rotated/truncated
        assert_eq!(next_tail_read_offset(Some(5000), 8000), 5000); // normal append
        assert_eq!(next_tail_read_offset(None, 8000), 8000); // first attach seeks to EOF
    }

    #[tokio::test]
    async fn test_migration_0008_in_memory_sqlite() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        sqlx::query("INSERT INTO ip_bans (ip, reason, source, created_at) VALUES ('203.0.113.42', 'Flood', 'operator', '2026-12-27T06:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM ip_bans WHERE status = 'active'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count.0, 1);
    }
}
