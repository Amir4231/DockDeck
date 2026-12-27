use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use subtle::ConstantTimeEq;

use crate::error::{AppError, AppResult};

type HmacSha256 = Hmac<Sha256>;

pub const STORAGE_WATCHER_CONFIG_KEY: &str = "storage_watcher_config";
pub const ALERT_WEBHOOK_URL_KEY: &str = "alert_webhook_url";
pub const ALERT_WEBHOOK_SECRET_KEY: &str = "alert_webhook_secret";
pub const ALERT_WEBHOOK_ENABLED_KEY: &str = "alert_webhook_enabled";
pub const AGENT_TOKEN_HASH_KEY: &str = "agent_api_token_hash";
pub const AGENT_TOKEN_PREFIX_KEY: &str = "agent_api_token_prefix";
pub const AGENT_TOKEN_CREATED_KEY: &str = "agent_api_token_created_at";

const BYTES_PER_MIB: f64 = 1_048_576.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageWatcherConfig {
    pub enabled: bool,
    pub auto_stop_global_enabled: bool,
    pub sample_interval_secs: u64,
    pub deep_scan_interval_secs: u64,
    pub default_emergency_stop_percent: u8,
    pub default_burst_mb_per_min: u64,
    pub flood_baseline_multiplier: f64,
    pub flood_min_delta_mb: f64,
    pub alert_cooldown_mins: u64,
}

impl Default for StorageWatcherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_stop_global_enabled: true,
            sample_interval_secs: 60,
            deep_scan_interval_secs: 300,
            default_emergency_stop_percent: 95,
            default_burst_mb_per_min: 100,
            flood_baseline_multiplier: 5.0,
            flood_min_delta_mb: 150.0,
            alert_cooldown_mins: 15,
        }
    }
}

impl StorageWatcherConfig {
    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.sample_interval_secs = out.sample_interval_secs.clamp(30, 300);
        out.deep_scan_interval_secs = out.deep_scan_interval_secs.clamp(120, 1800);
        out.default_emergency_stop_percent = out.default_emergency_stop_percent.clamp(85, 99);
        out.default_burst_mb_per_min = out.default_burst_mb_per_min.clamp(10, 5000);
        out.flood_baseline_multiplier = if out.flood_baseline_multiplier.is_finite() {
            out.flood_baseline_multiplier.clamp(2.0, 50.0)
        } else {
            5.0
        };
        out.flood_min_delta_mb = if out.flood_min_delta_mb.is_finite() {
            out.flood_min_delta_mb.clamp(10.0, 5000.0)
        } else {
            150.0
        };
        out.alert_cooldown_mins = out.alert_cooldown_mins.clamp(1, 1440);
        out
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct StoragePolicyRow {
    pub id: i64,
    pub container_name: String,
    pub project_slug: String,
    pub limit_bytes: Option<i64>,
    pub warn_percent: i64,
    pub critical_percent: i64,
    pub emergency_stop_percent: i64,
    pub burst_mb_per_min: Option<i64>,
    pub is_protected: i64,
    pub auto_stop_enabled: i64,
    pub grace_until: Option<String>,
    pub updated_at: String,
}

impl StoragePolicyRow {
    pub fn default_for(container_name: &str, project_slug: &str, default_emergency: u8) -> Self {
        Self {
            id: 0,
            container_name: container_name.to_string(),
            project_slug: project_slug.to_string(),
            limit_bytes: None,
            warn_percent: 80,
            critical_percent: 90,
            emergency_stop_percent: default_emergency as i64,
            burst_mb_per_min: None,
            is_protected: 0,
            auto_stop_enabled: 1,
            grace_until: None,
            updated_at: Utc::now().to_rfc3339(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageSamplePoint {
    pub recorded_at: String,
    pub total_bytes: i64,
    pub eligible_bytes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionReason {
    Manual,
    ManagedDb,
    DatabaseHeuristic,
    System,
    Agent,
}

impl ProtectionReason {
    pub fn label(&self) -> &'static str {
        match self {
            ProtectionReason::Manual => "Protected · Manual",
            ProtectionReason::ManagedDb => "Protected · Managed DB",
            ProtectionReason::DatabaseHeuristic => "Protected · Database",
            ProtectionReason::System => "Protected · System",
            ProtectionReason::Agent => "Protected · Agent",
        }
    }

    pub fn is_builtin(&self) -> bool {
        !matches!(self, ProtectionReason::Manual)
    }
}

pub fn normalize_container_name(raw: &str) -> String {
    raw.trim().trim_start_matches('/').to_string()
}

pub fn find_matching_container_index(
    candidates: &[(String, String)],
    raw_name_or_id: &str,
) -> AppResult<usize> {
    let target = normalize_container_name(raw_name_or_id);
    if target.is_empty() {
        return Err(AppError::Validation(
            "Container name or ID cannot be empty".into(),
        ));
    }
    if let Some(idx) = candidates
        .iter()
        .position(|(id, name)| name == &target || id == &target)
    {
        return Ok(idx);
    }
    let is_valid_hex_prefix = target.len() >= 12
        && target.len() <= 64
        && target
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !is_valid_hex_prefix {
        return Err(AppError::NotFound(format!(
            "Container '{}' not found",
            target
        )));
    }
    let matches: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| id.starts_with(&target))
        .map(|(idx, _)| idx)
        .collect();
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(AppError::NotFound(format!(
            "Container '{}' not found",
            target
        ))),
        _ => Err(AppError::Conflict(format!(
            "Ambiguous container ID prefix '{}'",
            target
        ))),
    }
}

fn contains_token_word_bounded(text: &str, token: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| !part.is_empty() && (part == token || part.starts_with(token) && part.len() == token.len()))
}

pub fn classify_protection(
    name: &str,
    image: &str,
    labels: &HashMap<String, String>,
    managed_db_names: &HashSet<String>,
    manual_protected: bool,
) -> Option<ProtectionReason> {
    let norm = normalize_container_name(name);
    let name_lc = norm.to_ascii_lowercase();
    let image_lc = image.to_ascii_lowercase();
    let image_tail = image_lc.rsplit('/').next().unwrap_or(&image_lc);
    let image_base = image_tail.split([':', '@']).next().unwrap_or(image_tail);

    if managed_db_names.contains(&norm) || managed_db_names.contains(&name_lc) {
        return Some(ProtectionReason::ManagedDb);
    }

    let is_system_name = matches!(
        name_lc.as_str(),
        "dockdeck" | "homelab-panel" | "traefik" | "cloudflared" | "tailscaled"
    ) || name_lc.starts_with("dockdeck-")
        || name_lc.starts_with("homelab-panel-")
        || name_lc.starts_with("traefik-");
    let is_system_image = image_base.contains("traefik")
        || image_base.contains("cloudflared")
        || image_base.contains("tailscale")
        || image_base == "dockdeck"
        || image_base.starts_with("dockdeck-");
    let is_system_label = labels
        .get("dockdeck.protected")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false);
    if is_system_name || is_system_image {
        return Some(ProtectionReason::System);
    }

    if name_lc.contains("hermes")
        || image_base.contains("hermes")
        || labels
            .get("dockdeck.role")
            .map(|v| v.eq_ignore_ascii_case("agent"))
            .unwrap_or(false)
    {
        return Some(ProtectionReason::Agent);
    }

    const DB_TOKENS: &[&str] = &[
        "postgres",
        "postgresql",
        "mariadb",
        "mysql",
        "mongo",
        "mongodb",
        "redis",
        "valkey",
        "clickhouse",
        "elasticsearch",
        "opensearch",
        "influxdb",
        "timescaledb",
        "cockroachdb",
    ];
    if DB_TOKENS.iter().any(|tok| {
        image_base.contains(tok) || contains_token_word_bounded(&name_lc, tok)
    }) {
        return Some(ProtectionReason::DatabaseHeuristic);
    }

    if manual_protected || is_system_label {
        return Some(ProtectionReason::Manual);
    }

    None
}

#[derive(Debug, Clone, Serialize)]
pub struct GrowthMetrics {
    pub growth_mb_per_min: f64,
    pub delta_mb: f64,
    pub baseline_mb_per_min: f64,
    pub has_baseline: bool,
}

fn parse_rfc3339_secs(ts: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(ts).ok().map(|dt| dt.timestamp())
}

pub fn compute_growth_metrics(
    samples: &[StorageSamplePoint],
    now_bytes: i64,
    now_rfc3339: &str,
) -> GrowthMetrics {
    let now_ts = match parse_rfc3339_secs(now_rfc3339) {
        Some(t) => t,
        None => {
            return GrowthMetrics {
                growth_mb_per_min: 0.0,
                delta_mb: 0.0,
                baseline_mb_per_min: 0.0,
                has_baseline: false,
            };
        }
    };

    let mut parsed: Vec<(i64, i64)> = samples
        .iter()
        .filter_map(|s| parse_rfc3339_secs(&s.recorded_at).map(|t| (t, s.eligible_bytes)))
        .collect();
    parsed.sort_by_key(|(t, _)| *t);

    // Recent window: pick sample closest to 3 minutes prior (strictly earlier than now_ts).
    let target_ts = now_ts - 180;
    let recent_anchor = parsed
        .iter()
        .filter(|(t, _)| *t < now_ts && *t >= now_ts - 900)
        .min_by_key(|(t, _)| (*t - target_ts).abs())
        .copied();

    let (delta_mb, growth_mb_per_min) = match recent_anchor {
        Some((t, b)) if now_ts > t => {
            let delta = (now_bytes - b).max(0) as f64 / BYTES_PER_MIB;
            let mins = ((now_ts - t) as f64 / 60.0).max(0.25);
            (delta, delta / mins)
        }
        _ => (0.0, 0.0),
    };

    // Baseline: median positive rate across consecutive pairs in trailing 1h excluding last 3m.
    let one_hour_ago = now_ts - 3600;
    let three_min_ago = now_ts - 180;
    let baseline_pts: Vec<(i64, i64)> = parsed
        .into_iter()
        .filter(|(t, _)| *t >= one_hour_ago && *t <= three_min_ago)
        .collect();

    let mut rates = Vec::new();
    for win in baseline_pts.windows(2) {
        let (t1, b1) = win[0];
        let (t2, b2) = win[1];
        if t2 > t1 {
            let mins = (t2 - t1) as f64 / 60.0;
            if mins >= 0.25 {
                let rate = (b2 - b1).max(0) as f64 / BYTES_PER_MIB / mins;
                rates.push(rate);
            }
        }
    }

    let has_baseline = rates.len() >= 6;
    let baseline_mb_per_min = if has_baseline {
        rates.sort_by(|a, b| a.total_cmp(b));
        let mid = rates.len() / 2;
        if rates.len() % 2 == 0 {
            (rates[mid - 1] + rates[mid]) / 2.0
        } else {
            rates[mid]
        }
    } else {
        0.0
    };

    GrowthMetrics {
        growth_mb_per_min,
        delta_mb,
        baseline_mb_per_min,
        has_baseline,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleEvaluation {
    pub capacity_rule: Option<&'static str>,
    pub flood_triggered: bool,
    pub capacity_percent: f64,
    pub should_auto_stop_capacity: bool,
    pub should_auto_stop_flood: bool,
    pub should_auto_stop: bool,
    pub resolve_capacity: bool,
    pub calm_for_flood_resolve: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_container_rules(
    cfg: &StorageWatcherConfig,
    policy: &StoragePolicyRow,
    total_bytes: i64,
    eligible_bytes: i64,
    host_total_bytes: i64,
    growth: &GrowthMetrics,
    is_running: bool,
    is_protected: bool,
    in_grace_window: bool,
) -> RuleEvaluation {
    let limit_bytes = policy
        .limit_bytes
        .filter(|&v| v > 0)
        .unwrap_or_else(|| host_total_bytes.max(1));
    let capacity_percent = (total_bytes.max(0) as f64 / limit_bytes as f64) * 100.0;
    let eligible_capacity_percent = (eligible_bytes.max(0) as f64 / limit_bytes as f64) * 100.0;

    let warn_pct = policy.warn_percent.clamp(10, 95) as f64;
    let crit_pct = policy.critical_percent.clamp(20, 98) as f64;
    let eff_emerg_pct = if policy.emergency_stop_percent > 0 {
        policy.emergency_stop_percent.clamp(85, 99) as f64
    } else {
        cfg.default_emergency_stop_percent.clamp(85, 99) as f64
    };

    let capacity_rule = if capacity_percent >= eff_emerg_pct {
        Some("capacity_emergency")
    } else if capacity_percent >= crit_pct {
        Some("capacity_critical")
    } else if capacity_percent >= warn_pct {
        Some("capacity_warn")
    } else {
        None
    };

    let resolve_capacity = capacity_percent < (warn_pct - 3.0);

    let effective_burst = policy
        .burst_mb_per_min
        .filter(|&v| v > 0)
        .map(|v| v as f64)
        .unwrap_or(cfg.default_burst_mb_per_min as f64);

    let flood_hard_burst = is_running && growth.growth_mb_per_min >= effective_burst;
    let flood_baseline_spike = is_running
        && growth.has_baseline
        && growth.delta_mb >= cfg.flood_min_delta_mb
        && growth.growth_mb_per_min >= (growth.baseline_mb_per_min * cfg.flood_baseline_multiplier).max(10.0);

    let flood_triggered = flood_hard_burst || flood_baseline_spike;
    let calm_for_flood_resolve = is_running && !flood_triggered;

    let emergency_eligible =
        capacity_rule == Some("capacity_emergency") && eligible_capacity_percent >= eff_emerg_pct;
    let can_stop = is_running
        && cfg.auto_stop_global_enabled
        && policy.auto_stop_enabled != 0
        && !is_protected
        && !in_grace_window;
    let should_auto_stop_capacity = can_stop && emergency_eligible;
    let should_auto_stop_flood = can_stop && flood_triggered;
    let should_auto_stop = should_auto_stop_capacity || should_auto_stop_flood;

    RuleEvaluation {
        capacity_rule,
        flood_triggered,
        capacity_percent,
        should_auto_stop_capacity,
        should_auto_stop_flood,
        should_auto_stop,
        resolve_capacity,
        calm_for_flood_resolve,
    }
}

pub fn validate_webhook_url(url: &str) -> AppResult<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("Webhook URL cannot be empty".into()));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AppError::Validation(
            "Webhook URL must not contain whitespace or control characters".into(),
        ));
    }
    let rest = if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else {
        return Err(AppError::Validation(
            "Webhook URL must start with http:// or https://".into(),
        ));
    };
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port
        .strip_prefix('[')
        .and_then(|s| s.split(']').next())
        .unwrap_or_else(|| host_port.split(':').next().unwrap_or(""));
    if host.is_empty() {
        return Err(AppError::Validation(
            "Webhook URL must include a valid host".into(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn compute_webhook_signatures(
    secret: &str,
    timestamp_secs: i64,
    raw_body: &str,
) -> (String, String) {
    let mut mac_dd = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key");
    mac_dd.update(format!("{}.{}", timestamp_secs, raw_body).as_bytes());
    let dd_hex = hex::encode(mac_dd.finalize().into_bytes());

    let mut mac_hub = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key");
    mac_hub.update(raw_body.as_bytes());
    let hub_hex = hex::encode(mac_hub.finalize().into_bytes());

    (format!("sha256={}", dd_hex), format!("sha256={}", hub_hex))
}

pub fn generate_agent_token() -> (String, String, String) {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    let raw = format!("dd_ag_{}", hex::encode(bytes));
    let hash = hash_token_hex(&raw);
    let prefix = raw.chars().take(10).collect::<String>();
    (raw, hash, prefix)
}

pub fn hash_token_hex(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn verify_agent_token(presented: &str, expected_hash_hex: &str) -> bool {
    let trimmed = presented.trim();
    if trimmed.is_empty() || expected_hash_hex.len() != 64 {
        return false;
    }
    let got_hex = hash_token_hex(trimmed);
    got_hex.as_bytes().ct_eq(expected_hash_hex.as_bytes()).into()
}

pub fn should_send_webhook(
    _rule_kind: &str,
    _action_taken: &str,
    container_is_running: bool,
    is_new: bool,
    escalated: bool,
    just_auto_stopped: bool,
    last_notified_at: Option<&str>,
    cooldown_mins: u64,
    now: DateTime<Utc>,
) -> bool {
    if just_auto_stopped {
        return true;
    }
    if !container_is_running {
        return false;
    }
    if is_new || escalated {
        return true;
    }
    match last_notified_at.and_then(|s| DateTime::parse_from_rfc3339(s).ok()) {
        None => true,
        Some(prev) => {
            let elapsed = now.signed_duration_since(prev.with_timezone(&Utc));
            elapsed >= chrono::Duration::minutes(cooldown_mins.max(1) as i64)
        }
    }
}

pub fn build_hermes_config_snippet(webhook_url: &str) -> String {
    let raw_route = webhook_url
        .rsplit("/webhooks/")
        .next()
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let route = if !raw_route.is_empty()
        && raw_route.len() <= 64
        && raw_route
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        raw_route
    } else {
        "dockdeck-storage"
    };
    format!(
        r#"# ~/.hermes/.env
WEBHOOK_ENABLED=true
WEBHOOK_PORT=8644
WEBHOOK_SECRET=replace-with-same-secret-saved-in-dockdeck

# ~/.hermes/config.yaml
webhooks:
  routes:
    {route}:
      prompt: |
        DockDeck alert received (Storage or Traffic / DDoS Watcher):
        {{__raw__}}
        Use DockDeck Agent API (/api/agent/v1/storage and /api/agent/v1/traffic) to inspect safely and report a concise summary with recommended actions.
      deliver: "telegram"
      deliver_extra:
        chat_id: "YOUR_TELEGRAM_CHAT_ID"
"#,
        route = route
    )
}

pub fn build_agent_api_guide(panel_url: &str) -> String {
    let base = panel_url.trim_end_matches('/');
    format!(
        r#"# DockDeck Scoped Agent API (for Hermes Agent)
# Set header: Authorization: Bearer <YOUR_DD_AG_TOKEN>
# Never scrape the DockDeck UI or modify Docker internals directly.

# 1. List storage status across all apps/containers
curl -sS -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/storage"

# 2. Inspect one container (breakdown, 24h samples, policy, incidents)
curl -sS -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/storage/containers/<container_name>"

# 3. List open storage incidents
curl -sS -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/storage/incidents?status=open"

# 4. Read recent container logs (tail 1..=500)
curl -sS -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/containers/<container_name>/logs?tail=120"

# 5. Stop or restart a NON-PROTECTED container only (protected returns 403)
curl -sS -X POST -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/containers/<container_name>/stop"
curl -sS -X POST -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/containers/<container_name>/restart"

# 6. Inspect live traffic, top IPs, active bans, and traffic incidents
curl -sS -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/traffic"
curl -sS -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/traffic/incidents?status=open"

# 7. Manually ban / unban a PUBLIC IP (loopback, LAN, Docker, Tailscale & allowlist return 403)
curl -sS -X POST -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{{"ip":"203.0.113.42","reason":"Flooding API","duration_mins":30}}' \
  "{base}/api/agent/v1/traffic/bans"
curl -sS -X DELETE -H "Authorization: Bearer $DOCKDECK_AGENT_TOKEN" \
  "{base}/api/agent/v1/traffic/bans/203.0.113.42"
"#,
        base = base
    )
}

// ============================================================================
// Database rows & API view models
// ============================================================================

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct StorageIncidentRow {
    pub id: i64,
    pub container_name: String,
    pub container_id: String,
    pub project_slug: String,
    pub rule_kind: String,
    pub severity: String,
    pub status: String,
    pub title: String,
    pub detail: String,
    pub total_bytes: i64,
    pub limit_bytes: i64,
    pub capacity_percent: f64,
    pub growth_mb_per_min: f64,
    pub baseline_mb_per_min: f64,
    pub action_taken: String,
    pub webhook_status: String,
    pub last_notified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContainerStorageItem {
    pub container_id: String,
    pub container_name: String,
    pub project_slug: String,
    pub image: String,
    pub state: String,
    pub is_running: bool,
    pub kind_label: String,
    pub writable_bytes: i64,
    pub volumes_bytes: i64,
    pub bind_mounts_bytes: i64,
    pub log_bytes: i64,
    pub total_bytes: i64,
    pub limit_bytes: i64,
    pub limit_is_custom: bool,
    pub capacity_percent: f64,
    pub growth_mb_per_min: f64,
    pub baseline_mb_per_min: f64,
    pub has_shared_mount: bool,
    pub shared_with_protected: bool,
    pub unreadable_bind_mounts: usize,
    pub is_protected: bool,
    pub protection_reason: Option<String>,
    pub protection_builtin: bool,
    pub auto_stop_enabled: bool,
    pub grace_until: Option<String>,
    pub warn_percent: i64,
    pub critical_percent: i64,
    pub emergency_stop_percent: i64,
    pub burst_mb_per_min: Option<i64>,
    pub open_incidents_count: usize,
    pub status_tag: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageOverviewResponse {
    pub host_total_bytes: i64,
    pub host_used_bytes: i64,
    pub host_free_bytes: i64,
    pub host_used_percent: f64,
    pub watcher_config: StorageWatcherConfig,
    pub docker_connected: bool,
    pub helper_storage_supported: bool,
    pub webhook_configured: bool,
    pub webhook_enabled: bool,
    pub last_scan_at: Option<String>,
    pub last_deep_scan_at: Option<String>,
    pub containers_watched: usize,
    pub containers_protected: usize,
    pub active_alerts_count: usize,
    pub active_critical_count: usize,
    pub auto_stopped_today: usize,
    pub containers: Vec<ContainerStorageItem>,
    pub open_incidents: Vec<StorageIncidentRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContainerStorageDetail {
    pub container: ContainerStorageItem,
    pub history: Vec<StorageSamplePoint>,
    pub incidents: Vec<StorageIncidentRow>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdatePolicyPayload {
    pub limit_bytes: Option<i64>,
    pub warn_percent: Option<i64>,
    pub critical_percent: Option<i64>,
    pub emergency_stop_percent: Option<i64>,
    pub burst_mb_per_min: Option<i64>,
    pub is_protected: Option<bool>,
    pub auto_stop_enabled: Option<bool>,
    #[serde(default)]
    pub project_slug: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebhookDeliveryResult {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub message: String,
}

// ============================================================================
// Runtime Service
// ============================================================================

#[derive(Default)]
struct ScanCache {
    last_deep_scan: Option<std::time::Instant>,
    last_scan_at: Option<String>,
    last_deep_scan_at: Option<String>,
    volume_sizes: HashMap<String, u64>,
    bind_sizes: HashMap<String, Option<u64>>,
    containers: Vec<ContainerStorageItem>,
    host_total_bytes: i64,
    host_used_bytes: i64,
    host_free_bytes: i64,
    helper_storage_supported: bool,
    calm_since: HashMap<String, DateTime<Utc>>,
    prev_measured_keys: HashMap<String, HashSet<String>>,
}

#[derive(Clone)]
pub struct StorageWatcherService {
    pool: sqlx::SqlitePool,
    crypto: crate::services::crypto::CryptoService,
    docker: crate::services::docker::DockerService,
    sysctl: crate::services::system_control::SystemControlService,
    http: reqwest::Client,
    cache: std::sync::Arc<tokio::sync::RwLock<ScanCache>>,
}

impl StorageWatcherService {
    pub fn new(
        pool: sqlx::SqlitePool,
        crypto: crate::services::crypto::CryptoService,
        docker: crate::services::docker::DockerService,
        sysctl: crate::services::system_control::SystemControlService,
    ) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            pool,
            crypto,
            docker,
            sysctl,
            http,
            cache: std::sync::Arc::new(tokio::sync::RwLock::new(ScanCache::default())),
        }
    }

    pub async fn load_config(&self) -> StorageWatcherConfig {
        match crate::services::github::get_setting(&self.pool, &self.crypto, STORAGE_WATCHER_CONFIG_KEY).await {
            Ok(Some(raw)) => serde_json::from_str::<StorageWatcherConfig>(&raw)
                .unwrap_or_default()
                .normalized(),
            _ => StorageWatcherConfig::default(),
        }
    }

    pub async fn save_config(&self, cfg: &StorageWatcherConfig) -> AppResult<StorageWatcherConfig> {
        let norm = cfg.normalized();
        let json = serde_json::to_string(&norm)
            .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
        crate::services::github::upsert_setting(
            &self.pool,
            &self.crypto,
            STORAGE_WATCHER_CONFIG_KEY,
            &json,
        )
        .await
        .map_err(AppError::Internal)?;
        Ok(norm)
    }

    pub async fn load_webhook_settings(&self) -> (bool, String, String) {
        let enabled = crate::services::github::get_setting(&self.pool, &self.crypto, ALERT_WEBHOOK_ENABLED_KEY)
            .await
            .ok()
            .flatten()
            .map(|v| v == "true")
            .unwrap_or(false);
        let url = crate::services::github::get_setting(&self.pool, &self.crypto, ALERT_WEBHOOK_URL_KEY)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let secret = crate::services::github::get_setting(&self.pool, &self.crypto, ALERT_WEBHOOK_SECRET_KEY)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        (enabled, url, secret)
    }

    pub async fn managed_db_container_names(&self) -> HashSet<String> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT container_name FROM managed_databases WHERE engine != 'sqlite'",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        rows.into_iter()
            .map(|(n,)| normalize_container_name(&n).to_ascii_lowercase())
            .collect()
    }

    async fn load_policies_map(&self) -> HashMap<String, StoragePolicyRow> {
        let rows: Vec<StoragePolicyRow> = sqlx::query_as("SELECT * FROM storage_policies")
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();
        rows.into_iter()
            .map(|r| (normalize_container_name(&r.container_name), r))
            .collect()
    }

    pub async fn list_incidents(&self, status_filter: Option<&str>) -> Vec<StorageIncidentRow> {
        match status_filter {
            Some("open") | Some("acknowledged") | Some("resolved") => {
                sqlx::query_as::<_, StorageIncidentRow>(
                    "SELECT * FROM storage_incidents WHERE status = ?1 ORDER BY created_at DESC LIMIT 200",
                )
                .bind(status_filter.unwrap())
                .fetch_all(&self.pool)
                .await
                .unwrap_or_default()
            }
            _ => sqlx::query_as::<_, StorageIncidentRow>(
                "SELECT * FROM storage_incidents ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'acknowledged' THEN 1 ELSE 2 END, created_at DESC LIMIT 200",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default(),
        }
    }

    pub async fn acknowledge_incident(&self, id: i64) -> AppResult<()> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE storage_incidents SET status = 'acknowledged', updated_at = ?1 WHERE id = ?2 AND status = 'open'",
        )
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("Open storage incident not found".into()));
        }
        crate::services::activity::record_activity(
            &self.pool,
            "storage",
            "storage_incident_ack",
            "panel",
            &format!("Acknowledged storage incident #{}", id),
            "ok",
        )
        .await;
        Ok(())
    }

    pub async fn resolve_incident(&self, id: i64) -> AppResult<()> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE storage_incidents SET status = 'resolved', resolved_at = ?1, updated_at = ?1 WHERE id = ?2 AND status != 'resolved'",
        )
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("Active storage incident not found".into()));
        }
        crate::services::activity::record_activity(
            &self.pool,
            "storage",
            "storage_incident_resolve",
            "panel",
            &format!("Resolved storage incident #{}", id),
            "ok",
        )
        .await;
        Ok(())
    }

    pub async fn grant_grace_window(&self, container_name: &str, minutes: i64) -> AppResult<()> {
        let norm = normalize_container_name(container_name);
        let until = (Utc::now() + chrono::Duration::minutes(minutes.clamp(1, 60))).to_rfc3339();
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO storage_policies (container_name, grace_until, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(container_name) DO UPDATE SET grace_until = excluded.grace_until, updated_at = excluded.updated_at
            "#,
        )
        .bind(&norm)
        .bind(&until)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn upsert_policy(
        &self,
        container_name: &str,
        payload: UpdatePolicyPayload,
    ) -> AppResult<StoragePolicyRow> {
        let norm = normalize_container_name(container_name);
        if norm.is_empty() {
            return Err(AppError::Validation("Container name is required".into()));
        }
        let cfg = self.load_config().await;
        let existing = sqlx::query_as::<_, StoragePolicyRow>(
            "SELECT * FROM storage_policies WHERE container_name = ?1",
        )
        .bind(&norm)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or_else(|| {
            StoragePolicyRow::default_for(&norm, &payload.project_slug, cfg.default_emergency_stop_percent)
        });

        let limit_bytes = match payload.limit_bytes {
            Some(v) if v <= 0 => None,
            Some(v) => Some(v),
            None => existing.limit_bytes,
        };
        let warn_percent = payload.warn_percent.unwrap_or(existing.warn_percent).clamp(10, 95);
        let critical_percent = payload
            .critical_percent
            .unwrap_or(existing.critical_percent)
            .clamp(warn_percent + 1, 98);
        let emergency_stop_percent = payload
            .emergency_stop_percent
            .unwrap_or(existing.emergency_stop_percent)
            .clamp(critical_percent.max(85), 99);
        let burst_mb_per_min = match payload.burst_mb_per_min {
            Some(v) if v <= 0 => None,
            Some(v) => Some(v.clamp(10, 5000)),
            None => existing.burst_mb_per_min,
        };
        let is_protected = payload
            .is_protected
            .map(|b| if b { 1 } else { 0 })
            .unwrap_or(existing.is_protected);
        let auto_stop_enabled = payload
            .auto_stop_enabled
            .map(|b| if b { 1 } else { 0 })
            .unwrap_or(existing.auto_stop_enabled);
        let project_slug = if payload.project_slug.trim().is_empty() {
            existing.project_slug
        } else {
            payload.project_slug.trim().to_string()
        };
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            r#"
            INSERT INTO storage_policies (
                container_name, project_slug, limit_bytes, warn_percent, critical_percent,
                emergency_stop_percent, burst_mb_per_min, is_protected, auto_stop_enabled, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(container_name) DO UPDATE SET
                project_slug = excluded.project_slug,
                limit_bytes = excluded.limit_bytes,
                warn_percent = excluded.warn_percent,
                critical_percent = excluded.critical_percent,
                emergency_stop_percent = excluded.emergency_stop_percent,
                burst_mb_per_min = excluded.burst_mb_per_min,
                is_protected = excluded.is_protected,
                auto_stop_enabled = excluded.auto_stop_enabled,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&norm)
        .bind(&project_slug)
        .bind(limit_bytes)
        .bind(warn_percent)
        .bind(critical_percent)
        .bind(emergency_stop_percent)
        .bind(burst_mb_per_min)
        .bind(is_protected)
        .bind(auto_stop_enabled)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        let saved = sqlx::query_as::<_, StoragePolicyRow>(
            "SELECT * FROM storage_policies WHERE container_name = ?1",
        )
        .bind(&norm)
        .fetch_one(&self.pool)
        .await?;

        crate::services::activity::record_activity(
            &self.pool,
            &saved.project_slug,
            "storage_policy_update",
            "panel",
            &format!("Updated storage policy for {}", norm),
            "ok",
        )
        .await;

        Ok(saved)
    }

    pub async fn run_scan(&self, force_deep: bool) -> AppResult<StorageOverviewResponse> {
        let cfg = self.load_config().await;
        if !self.docker.is_connected().await {
            return Ok(self.build_overview().await);
        }

        let (host_total, host_used, host_free) = read_primary_disk_bytes();
        let raw_containers = self
            .docker
            .list_containers_with_sizes()
            .await
            .map_err(|e| AppError::BadGateway(e.to_string()))?;

        let managed_dbs = self.managed_db_container_names().await;
        let policies = self.load_policies_map().await;

        let should_deep = {
            let guard = self.cache.read().await;
            force_deep
                || guard
                    .last_deep_scan
                    .map(|t| t.elapsed() >= std::time::Duration::from_secs(cfg.deep_scan_interval_secs))
                    .unwrap_or(true)
        };

        let (helper_ok, _) = self.sysctl.check_helper(false).await;
        let mut helper_storage_supported = helper_ok && cfg!(target_os = "linux");

        let (mut volume_sizes, mut bind_sizes) = {
            let guard = self.cache.read().await;
            (guard.volume_sizes.clone(), guard.bind_sizes.clone())
        };

        if should_deep {
            let vol_map = self.docker.volume_sizes_map().await;
            if !vol_map.is_empty() {
                volume_sizes = vol_map;
            }
            for c in &raw_containers {
                for m in &c.mounts {
                    if m.mount_type == "volume" && !m.name.is_empty() && !volume_sizes.contains_key(&m.name) {
                        let vol_path = format!("/var/lib/docker/volumes/{}/_data", m.name);
                        if helper_storage_supported {
                            if let Some(bytes) = self.sysctl.measure_dir_size(&vol_path).await {
                                volume_sizes.insert(m.name.clone(), bytes);
                            }
                        }
                    } else if m.mount_type == "bind" && !m.source.is_empty() {
                        if helper_storage_supported
                            && crate::services::system_control::validate_allowlisted_dir_path(&m.source).is_ok()
                        {
                            let measured = self.sysctl.measure_dir_size(&m.source).await;
                            bind_sizes.insert(m.source.clone(), measured);
                        } else if !bind_sizes.contains_key(&m.source) {
                            let local = std::fs::metadata(&m.source).ok().filter(|md| md.is_file()).map(|md| md.len());
                            bind_sizes.insert(m.source.clone(), local);
                        }
                    }
                }
            }
        }

        // First pass: determine protection and mount sharing across containers
        let mut mount_owners: HashMap<String, Vec<(String, bool)>> = HashMap::new();
        let mut prot_map: HashMap<String, Option<ProtectionReason>> = HashMap::new();
        for c in &raw_containers {
            let manual = policies.get(&c.name).map(|p| p.is_protected != 0).unwrap_or(false);
            let reason = classify_protection(&c.name, &c.image, &c.labels, &managed_dbs, manual);
            let is_prot = reason.is_some();
            prot_map.insert(c.name.clone(), reason);
            for m in &c.mounts {
                let key = if m.mount_type == "volume" && !m.name.is_empty() {
                    format!("vol:{}", m.name)
                } else if m.mount_type == "bind" && !m.source.is_empty() {
                    format!("bind:{}", m.source)
                } else {
                    continue;
                };
                mount_owners.entry(key).or_default().push((c.name.clone(), is_prot));
            }
        }

        let now = Utc::now();
        let now_rfc3339 = now.to_rfc3339();
        let (webhook_enabled, webhook_url, webhook_secret) = self.load_webhook_settings().await;

        let mut items = Vec::with_capacity(raw_containers.len());
        let (mut calm_since, mut prev_measured_keys) = {
            let g = self.cache.read().await;
            (g.calm_since.clone(), g.prev_measured_keys.clone())
        };

        for c in &raw_containers {
            let policy = policies
                .get(&c.name)
                .cloned()
                .unwrap_or_else(|| StoragePolicyRow::default_for(&c.name, &c.project_slug, cfg.default_emergency_stop_percent));
            let reason = prot_map.get(&c.name).copied().flatten();
            let is_protected = reason.is_some();

            // Log size via root helper first; only flip helper_storage_supported off on explicit unsupported/missing subcommand
            let (log_bytes, log_measured_by_helper) = if helper_storage_supported {
                match self.sysctl.measure_container_log_size_checked(&c.id).await {
                    Ok(b) => (b, true),
                    Err(true) => {
                        helper_storage_supported = false;
                        (read_direct_log_size(c.log_path.as_deref()), false)
                    }
                    Err(false) => (read_direct_log_size(c.log_path.as_deref()), false),
                }
            } else {
                (read_direct_log_size(c.log_path.as_deref()), false)
            };

            let mut volumes_bytes: u64 = 0;
            let mut bind_mounts_bytes: u64 = 0;
            let mut eligible_mount_bytes: u64 = 0;
            let mut has_shared_mount = false;
            let mut shared_with_protected = false;
            let mut unreadable_bind_mounts = 0usize;
            let mut seen_keys = HashSet::new();
            let mut current_measured_keys = HashSet::new();
            if log_measured_by_helper {
                current_measured_keys.insert("log".to_string());
            }

            for m in &c.mounts {
                if m.mount_type == "volume" && !m.name.is_empty() {
                    let key = format!("vol:{}", m.name);
                    if !seen_keys.insert(key.clone()) {
                        continue;
                    }
                    let size = match volume_sizes.get(&m.name) {
                        Some(&b) => {
                            current_measured_keys.insert(key.clone());
                            b
                        }
                        None => 0,
                    };
                    volumes_bytes = volumes_bytes.saturating_add(size);
                    let owners = mount_owners.get(&key).map(|v| v.as_slice()).unwrap_or(&[]);
                    let shared = owners.len() > 1;
                    let with_prot = owners.iter().any(|(n, p)| n != &c.name && *p);
                    if shared {
                        has_shared_mount = true;
                    }
                    if with_prot {
                        shared_with_protected = true;
                    } else {
                        eligible_mount_bytes = eligible_mount_bytes.saturating_add(size);
                    }
                } else if m.mount_type == "bind" && !m.source.is_empty() {
                    let key = format!("bind:{}", m.source);
                    if !seen_keys.insert(key.clone()) {
                        continue;
                    }
                    let size = match bind_sizes.get(&m.source) {
                        Some(Some(b)) => {
                            current_measured_keys.insert(key.clone());
                            *b
                        }
                        _ => {
                            unreadable_bind_mounts += 1;
                            0
                        }
                    };
                    bind_mounts_bytes = bind_mounts_bytes.saturating_add(size);
                    let owners = mount_owners.get(&key).map(|v| v.as_slice()).unwrap_or(&[]);
                    let shared = owners.len() > 1;
                    let with_prot = owners.iter().any(|(n, p)| n != &c.name && *p);
                    if shared {
                        has_shared_mount = true;
                    }
                    if with_prot {
                        shared_with_protected = true;
                    } else {
                        eligible_mount_bytes = eligible_mount_bytes.saturating_add(size);
                    }
                }
            }

            let had_prev = prev_measured_keys.get(&c.name);
            let measurement_source_expanded = had_prev
                .map(|prev| current_measured_keys.iter().any(|k| !prev.contains(k)))
                .unwrap_or(false);
            prev_measured_keys.insert(c.name.clone(), current_measured_keys);

            let total_bytes = (c.writable_bytes + volumes_bytes + bind_mounts_bytes + log_bytes) as i64;
            let eligible_bytes = (c.writable_bytes + eligible_mount_bytes + log_bytes) as i64;

            // Load recent 1h samples with persisted eligible_bytes
            let recent_since = (now - chrono::Duration::hours(1)).to_rfc3339();
            let history_rows: Vec<(String, i64, i64)> = sqlx::query_as(
                "SELECT recorded_at, total_bytes, eligible_bytes FROM storage_samples WHERE container_name = ?1 AND recorded_at >= ?2 ORDER BY recorded_at ASC",
            )
            .bind(&c.name)
            .bind(&recent_since)
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();

            let points: Vec<StorageSamplePoint> = history_rows
                .into_iter()
                .map(|(recorded_at, tb, eb)| StorageSamplePoint {
                    recorded_at,
                    total_bytes: tb,
                    eligible_bytes: if eb > 0 { eb } else { tb },
                })
                .collect();

            let growth = if measurement_source_expanded {
                GrowthMetrics {
                    growth_mb_per_min: 0.0,
                    delta_mb: 0.0,
                    baseline_mb_per_min: 0.0,
                    has_baseline: false,
                }
            } else {
                compute_growth_metrics(&points, eligible_bytes, &now_rfc3339)
            };

            // Persist sample
            let _ = sqlx::query(
                r#"
                INSERT INTO storage_samples (
                    recorded_at, container_name, container_id, project_slug,
                    writable_bytes, volumes_bytes, bind_mounts_bytes, log_bytes,
                    total_bytes, eligible_bytes, host_total_bytes
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                "#,
            )
            .bind(&now_rfc3339)
            .bind(&c.name)
            .bind(&c.id)
            .bind(&c.project_slug)
            .bind(c.writable_bytes as i64)
            .bind(volumes_bytes as i64)
            .bind(bind_mounts_bytes as i64)
            .bind(log_bytes as i64)
            .bind(total_bytes)
            .bind(eligible_bytes)
            .bind(host_total)
            .execute(&self.pool)
            .await;

            let in_grace_window = policy
                .grace_until
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc) > now)
                .unwrap_or(false);

            let eval = evaluate_container_rules(
                &cfg,
                &policy,
                total_bytes,
                eligible_bytes,
                host_total,
                &growth,
                c.is_running,
                is_protected,
                in_grace_window,
            );

            let limit_bytes = policy.limit_bytes.filter(|&v| v > 0).unwrap_or(host_total.max(1));

            // Evaluate & persist capacity / flood incidents
            let mut is_running_after = c.is_running;
            let mut stopped_this_scan = false;
            if cfg.enabled {
                if let Some(cap_rule) = eval.capacity_rule {
                    let sev = if cap_rule == "capacity_warn" { "warning" } else { "critical" };
                    let (title, detail) = format_capacity_incident(&c.name, cap_rule, eval.capacity_percent, total_bytes, limit_bytes);
                    let mut action = "alert_only".to_string();
                    let mut just_stopped = false;
                    if cap_rule == "capacity_emergency" && is_running_after {
                        if eval.should_auto_stop_capacity {
                            match self.docker.stop_container(&c.id).await {
                                Ok(_) => {
                                    action = "auto_stopped".to_string();
                                    just_stopped = true;
                                    stopped_this_scan = true;
                                    is_running_after = false;
                                    crate::services::activity::record_activity(
                                        &self.pool,
                                        &c.project_slug,
                                        "storage_auto_stop",
                                        "system",
                                        &format!("Auto-stopped '{}' after hitting {:.1}% emergency storage cap", c.name, eval.capacity_percent),
                                        "warn",
                                    )
                                    .await;
                                }
                                Err(e) => {
                                    action = "auto_stop_failed".to_string();
                                    tracing::error!(container = %c.name, error = %e, "Failed to auto-stop container");
                                }
                            }
                        } else if is_protected {
                            action = "auto_stop_skipped_protected".to_string();
                        } else if in_grace_window {
                            action = "alert_only_grace_window".to_string();
                        }
                    }

                    self.upsert_and_notify_incident(
                        &c.name,
                        &c.id,
                        &c.project_slug,
                        cap_rule,
                        sev,
                        &title,
                        &detail,
                        total_bytes,
                        limit_bytes,
                        eval.capacity_percent,
                        c.writable_bytes as i64,
                        volumes_bytes as i64,
                        bind_mounts_bytes as i64,
                        log_bytes as i64,
                        growth.growth_mb_per_min,
                        growth.baseline_mb_per_min,
                        &action,
                        is_protected,
                        is_running_after,
                        just_stopped,
                        cfg.alert_cooldown_mins,
                        webhook_enabled,
                        &webhook_url,
                        &webhook_secret,
                    )
                    .await;
                } else if eval.resolve_capacity {
                    let _ = sqlx::query(
                        "UPDATE storage_incidents SET status = 'resolved', resolved_at = ?1, updated_at = ?1 WHERE container_name = ?2 AND rule_kind IN ('capacity_warn','capacity_critical','capacity_emergency') AND status != 'resolved'",
                    )
                    .bind(&now_rfc3339)
                    .bind(&c.name)
                    .execute(&self.pool)
                    .await;
                }

                if eval.flood_triggered {
                    calm_since.remove(&c.name);
                    let mut action = "alert_only".to_string();
                    let mut just_stopped = false;
                    if eval.should_auto_stop_flood && is_running_after {
                        match self.docker.stop_container(&c.id).await {
                            Ok(_) => {
                                action = "auto_stopped".to_string();
                                just_stopped = true;
                                is_running_after = false;
                                crate::services::activity::record_activity(
                                    &self.pool,
                                    &c.project_slug,
                                    "storage_auto_stop",
                                    "system",
                                    &format!("Auto-stopped '{}' after sudden write flood (+{:.1} MB/min)", c.name, growth.growth_mb_per_min),
                                    "warn",
                                )
                                .await;
                            }
                            Err(e) => {
                                action = "auto_stop_failed".to_string();
                                tracing::error!(container = %c.name, error = %e, "Failed to auto-stop flooding container");
                            }
                        }
                    } else if stopped_this_scan {
                        action = "auto_stopped".to_string();
                    } else if is_protected {
                        action = "auto_stop_skipped_protected".to_string();
                    } else if in_grace_window {
                        action = "alert_only_grace_window".to_string();
                    }

                    let title = if action == "auto_stopped" {
                        format!("{} auto-stopped after sudden write spike", c.name)
                    } else {
                        format!("Sudden storage flood detected on {}", c.name)
                    };
                    let detail = if growth.has_baseline && growth.baseline_mb_per_min > 0.1 {
                        format!(
                            "Grew +{:.0} MB recently ({:.1} MB/min vs {:.1} MB/min baseline) — {:.1}% of limit.",
                            growth.delta_mb, growth.growth_mb_per_min, growth.baseline_mb_per_min, eval.capacity_percent
                        )
                    } else {
                        format!(
                            "Burst write rate {:.1} MB/min exceeded threshold — {:.1}% of limit.",
                            growth.growth_mb_per_min, eval.capacity_percent
                        )
                    };

                    self.upsert_and_notify_incident(
                        &c.name,
                        &c.id,
                        &c.project_slug,
                        "flood_anomaly",
                        "critical",
                        &title,
                        &detail,
                        total_bytes,
                        limit_bytes,
                        eval.capacity_percent,
                        c.writable_bytes as i64,
                        volumes_bytes as i64,
                        bind_mounts_bytes as i64,
                        log_bytes as i64,
                        growth.growth_mb_per_min,
                        growth.baseline_mb_per_min,
                        &action,
                        is_protected,
                        is_running_after,
                        just_stopped,
                        cfg.alert_cooldown_mins,
                        webhook_enabled,
                        &webhook_url,
                        &webhook_secret,
                    )
                    .await;
                } else if eval.calm_for_flood_resolve {
                    let start = calm_since.entry(c.name.clone()).or_insert(now);
                    if now.signed_duration_since(*start) >= chrono::Duration::minutes(15) {
                        let _ = sqlx::query(
                            "UPDATE storage_incidents SET status = 'resolved', resolved_at = ?1, updated_at = ?1 WHERE container_name = ?2 AND rule_kind = 'flood_anomaly' AND status != 'resolved'",
                        )
                        .bind(&now_rfc3339)
                        .bind(&c.name)
                        .execute(&self.pool)
                        .await;
                    }
                }
            }

            let open_incidents_count = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM storage_incidents WHERE container_name = ?1 AND status = 'open'",
            )
            .bind(&c.name)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0) as usize;

            let kind_label = match reason {
                Some(ProtectionReason::ManagedDb) => "managed db",
                Some(ProtectionReason::DatabaseHeuristic) => "database",
                Some(ProtectionReason::System) => "system",
                Some(ProtectionReason::Agent) => "agent",
                _ if !c.project_slug.is_empty() => "app",
                _ => "standalone",
            }
            .to_string();

            let status_tag = if is_protected {
                reason.map(|r| r.label()).unwrap_or("Protected").to_string()
            } else if policy.auto_stop_enabled != 0 && cfg.auto_stop_global_enabled {
                "Auto-Stop On".to_string()
            } else {
                "Alert Only".to_string()
            };

            items.push(ContainerStorageItem {
                container_id: c.id.clone(),
                container_name: c.name.clone(),
                project_slug: c.project_slug.clone(),
                image: c.image.clone(),
                state: if is_running_after { c.state.clone() } else { "exited".to_string() },
                is_running: is_running_after,
                kind_label,
                writable_bytes: c.writable_bytes as i64,
                volumes_bytes: volumes_bytes as i64,
                bind_mounts_bytes: bind_mounts_bytes as i64,
                log_bytes: log_bytes as i64,
                total_bytes,
                limit_bytes,
                limit_is_custom: policy.limit_bytes.is_some(),
                capacity_percent: eval.capacity_percent,
                growth_mb_per_min: growth.growth_mb_per_min,
                baseline_mb_per_min: growth.baseline_mb_per_min,
                has_shared_mount,
                shared_with_protected,
                unreadable_bind_mounts,
                is_protected,
                protection_reason: reason.map(|r| r.label().to_string()),
                protection_builtin: reason.map(|r| r.is_builtin()).unwrap_or(false),
                auto_stop_enabled: policy.auto_stop_enabled != 0,
                grace_until: if in_grace_window { policy.grace_until } else { None },
                warn_percent: policy.warn_percent,
                critical_percent: policy.critical_percent,
                emergency_stop_percent: policy.emergency_stop_percent,
                burst_mb_per_min: policy.burst_mb_per_min,
                open_incidents_count,
                status_tag,
            });
        }

        // Sort highest capacity % first, then highest growth rate
        items.sort_by(|a, b| {
            b.capacity_percent
                .total_cmp(&a.capacity_percent)
                .then_with(|| b.growth_mb_per_min.total_cmp(&a.growth_mb_per_min))
        });

        {
            let mut guard = self.cache.write().await;
            guard.containers = items;
            guard.volume_sizes = volume_sizes;
            guard.bind_sizes = bind_sizes;
            guard.host_total_bytes = host_total;
            guard.host_used_bytes = host_used;
            guard.host_free_bytes = host_free;
            guard.helper_storage_supported = helper_storage_supported;
            guard.last_scan_at = Some(now_rfc3339.clone());
            guard.calm_since = calm_since;
            guard.prev_measured_keys = prev_measured_keys;
            if should_deep {
                guard.last_deep_scan = Some(std::time::Instant::now());
                guard.last_deep_scan_at = Some(now_rfc3339);
            }
        }

        Ok(self.build_overview().await)
    }

    #[allow(clippy::too_many_arguments)]
    async fn upsert_and_notify_incident(
        &self,
        container_name: &str,
        container_id: &str,
        project_slug: &str,
        rule_kind: &str,
        severity: &str,
        title: &str,
        detail: &str,
        total_bytes: i64,
        limit_bytes: i64,
        capacity_percent: f64,
        writable_bytes: i64,
        volumes_bytes: i64,
        bind_mounts_bytes: i64,
        log_bytes: i64,
        growth_mb_per_min: f64,
        baseline_mb_per_min: f64,
        action_taken: &str,
        is_protected: bool,
        container_is_running: bool,
        just_auto_stopped: bool,
        cooldown_mins: u64,
        webhook_enabled: bool,
        webhook_url: &str,
        webhook_secret: &str,
    ) {
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let is_capacity = rule_kind.starts_with("capacity_");
        let existing = if is_capacity {
            sqlx::query_as::<_, StorageIncidentRow>(
                "SELECT * FROM storage_incidents WHERE container_name = ?1 AND rule_kind IN ('capacity_warn','capacity_critical','capacity_emergency') AND status != 'resolved' ORDER BY created_at DESC LIMIT 1",
            )
            .bind(container_name)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
        } else {
            sqlx::query_as::<_, StorageIncidentRow>(
                "SELECT * FROM storage_incidents WHERE container_name = ?1 AND rule_kind = ?2 AND status != 'resolved' ORDER BY created_at DESC LIMIT 1",
            )
            .bind(container_name)
            .bind(rule_kind)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
        };

        let (incident_id, is_new, escalated, last_notified, merged_action) = match existing {
            Some(row) => {
                let rank = |k: &str| match k {
                    "capacity_warn" => 1,
                    "capacity_critical" => 2,
                    "capacity_emergency" => 3,
                    _ => 3,
                };
                let esc = (row.severity == "warning" && severity == "critical")
                    || (is_capacity && rank(rule_kind) > rank(&row.rule_kind));
                let merged_action = if just_auto_stopped || container_is_running {
                    action_taken.to_string()
                } else {
                    row.action_taken.clone()
                };
                let _ = sqlx::query(
                    r#"
                    UPDATE storage_incidents
                    SET container_id = ?1, rule_kind = ?2, severity = ?3, title = ?4, detail = ?5,
                        total_bytes = ?6, limit_bytes = ?7, capacity_percent = ?8,
                        growth_mb_per_min = ?9, baseline_mb_per_min = ?10,
                        action_taken = ?11, updated_at = ?12
                    WHERE id = ?13
                    "#,
                )
                .bind(container_id)
                .bind(rule_kind)
                .bind(severity)
                .bind(title)
                .bind(detail)
                .bind(total_bytes)
                .bind(limit_bytes)
                .bind(capacity_percent)
                .bind(growth_mb_per_min)
                .bind(baseline_mb_per_min)
                .bind(&merged_action)
                .bind(&now_str)
                .bind(row.id)
                .execute(&self.pool)
                .await;
                (row.id, false, esc, row.last_notified_at, merged_action)
            }
            None => {
                let res = sqlx::query(
                    r#"
                    INSERT INTO storage_incidents (
                        container_name, container_id, project_slug, rule_kind, severity, status,
                        title, detail, total_bytes, limit_bytes, capacity_percent,
                        growth_mb_per_min, baseline_mb_per_min, action_taken,
                        webhook_status, created_at, updated_at
                    )
                    VALUES (?1, ?2, ?3, ?4, ?5, 'open', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'not_sent', ?14, ?14)
                    "#,
                )
                .bind(container_name)
                .bind(container_id)
                .bind(project_slug)
                .bind(rule_kind)
                .bind(severity)
                .bind(title)
                .bind(detail)
                .bind(total_bytes)
                .bind(limit_bytes)
                .bind(capacity_percent)
                .bind(growth_mb_per_min)
                .bind(baseline_mb_per_min)
                .bind(action_taken)
                .bind(&now_str)
                .execute(&self.pool)
                .await;
                let id = res.map(|r| r.last_insert_rowid()).unwrap_or(0);
                (id, true, false, None, action_taken.to_string())
            }
        };

        if !should_send_webhook(
            rule_kind,
            &merged_action,
            container_is_running,
            is_new,
            escalated,
            just_auto_stopped,
            last_notified.as_deref(),
            cooldown_mins,
            now,
        ) {
            return;
        }

        if !webhook_enabled || webhook_url.trim().is_empty() {
            let _ = sqlx::query("UPDATE storage_incidents SET webhook_status = 'disabled' WHERE id = ?1")
                .bind(incident_id)
                .execute(&self.pool)
                .await;
            return;
        }

        let payload = serde_json::json!({
            "event": format!("storage.{}", rule_kind),
            "incident_id": incident_id,
            "severity": severity,
            "container_name": container_name,
            "container_id": container_id,
            "project_slug": project_slug,
            "is_protected": is_protected,
            "action_taken": merged_action,
            "storage": {
                "total_bytes": total_bytes,
                "limit_bytes": limit_bytes,
                "capacity_percent": (capacity_percent * 10.0).round() / 10.0,
                "writable_bytes": writable_bytes,
                "volumes_bytes": volumes_bytes,
                "bind_mounts_bytes": bind_mounts_bytes,
                "log_bytes": log_bytes,
                "growth_mb_per_min": (growth_mb_per_min * 10.0).round() / 10.0,
                "baseline_mb_per_min": (baseline_mb_per_min * 10.0).round() / 10.0,
            },
            "title": title,
            "detail": detail,
            "agent_api": {
                "inspect_url": format!("/api/agent/v1/storage/containers/{}", container_name),
                "logs_url": format!("/api/agent/v1/containers/{}/logs?tail=120", container_name),
            },
            "occurred_at": now_str,
        });

        let delivery = self
            .dispatch_webhook(&format!("storage.{}", rule_kind), webhook_url, webhook_secret, &payload)
            .await;

        if delivery.ok {
            let _ = sqlx::query(
                "UPDATE storage_incidents SET webhook_status = 'delivered', last_notified_at = ?1 WHERE id = ?2",
            )
            .bind(&now_str)
            .bind(incident_id)
            .execute(&self.pool)
            .await;
        } else {
            let _ = sqlx::query(
                "UPDATE storage_incidents SET webhook_status = 'failed' WHERE id = ?1",
            )
            .bind(incident_id)
            .execute(&self.pool)
            .await;
        }
    }

    pub async fn dispatch_webhook(
        &self,
        event: &str,
        url: &str,
        secret: &str,
        payload: &serde_json::Value,
    ) -> WebhookDeliveryResult {
        let valid_url = match validate_webhook_url(url) {
            Ok(u) => u,
            Err(e) => {
                return WebhookDeliveryResult {
                    ok: false,
                    status_code: None,
                    message: e.to_string(),
                };
            }
        };

        let raw_body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
        let ts = Utc::now().timestamp();
        let (dd_sig, hub_sig) = if !secret.trim().is_empty() {
            let (a, b) = compute_webhook_signatures(secret.trim(), ts, &raw_body);
            (Some(a), Some(b))
        } else {
            (None, None)
        };

        for attempt in 0..2 {
            let mut req = self
                .http
                .post(&valid_url)
                .header("Content-Type", "application/json")
                .header("User-Agent", "DockDeck-StorageWatcher/1.0")
                .header("X-DockDeck-Event", event)
                .header("X-DockDeck-Timestamp", ts.to_string());
            if let (Some(a), Some(b)) = (&dd_sig, &hub_sig) {
                req = req
                    .header("X-DockDeck-Signature-256", a)
                    .header("X-Hub-Signature-256", b);
            }
            match req.body(raw_body.clone()).send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if resp.status().is_success() {
                        return WebhookDeliveryResult {
                            ok: true,
                            status_code: Some(status),
                            message: format!("Delivered (HTTP {})", status),
                        };
                    }
                    if status >= 500 && attempt == 0 {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        continue;
                    }
                    let body_preview = resp.text().await.unwrap_or_default();
                    return WebhookDeliveryResult {
                        ok: false,
                        status_code: Some(status),
                        message: format!("HTTP {}: {}", status, body_preview.chars().take(160).collect::<String>()),
                    };
                }
                Err(e) => {
                    if attempt == 0 {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        continue;
                    }
                    return WebhookDeliveryResult {
                        ok: false,
                        status_code: None,
                        message: format!("Network error: {}", e),
                    };
                }
            }
        }

        WebhookDeliveryResult {
            ok: false,
            status_code: None,
            message: "Webhook delivery exhausted retries".into(),
        }
    }

    pub async fn send_test_webhook(&self) -> AppResult<WebhookDeliveryResult> {
        let (_enabled, url, secret) = self.load_webhook_settings().await;
        if url.trim().is_empty() {
            return Err(AppError::Validation(
                "Save a webhook URL before sending a test alert".into(),
            ));
        }
        let payload = serde_json::json!({
            "event": "storage.test",
            "severity": "warning",
            "container_name": "dockdeck-test",
            "action_taken": "alert_only",
            "storage": {
                "total_bytes": 1_073_741_824i64,
                "limit_bytes": 5_368_709_120i64,
                "capacity_percent": 20.0,
                "growth_mb_per_min": 0.5,
                "baseline_mb_per_min": 0.4,
            },
            "title": "DockDeck Storage Watcher test alert",
            "detail": "If you received this via Hermes / Telegram, your webhook wiring is working.",
            "occurred_at": Utc::now().to_rfc3339(),
        });
        let result = self
            .dispatch_webhook("storage.test", &url, &secret, &payload)
            .await;
        crate::services::activity::record_activity(
            &self.pool,
            "storage",
            "webhook_test",
            "panel",
            &format!("Test webhook: {}", result.message),
            if result.ok { "ok" } else { "error" },
        )
        .await;
        Ok(result)
    }

    pub async fn build_overview(&self) -> StorageOverviewResponse {
        let cfg = self.load_config().await;
        let (webhook_enabled, webhook_url, _) = self.load_webhook_settings().await;
        let docker_connected = self.docker.is_connected().await;
        let guard = self.cache.read().await;
        let (host_total, host_used, host_free) = if guard.host_total_bytes > 0 {
            (guard.host_total_bytes, guard.host_used_bytes, guard.host_free_bytes)
        } else {
            read_primary_disk_bytes()
        };
        let host_used_percent = if host_total > 0 {
            (host_used as f64 / host_total as f64) * 100.0
        } else {
            0.0
        };
        drop(guard);

        let open_incidents = self.list_incidents(Some("open")).await;
        let active_alerts_count = open_incidents.len();
        let active_critical_count = open_incidents.iter().filter(|i| i.severity == "critical").count();
        let since_24h = (Utc::now() - chrono::Duration::hours(24)).to_rfc3339();
        let auto_stopped_today = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM storage_incidents WHERE action_taken = 'auto_stopped' AND updated_at >= ?1",
        )
        .bind(&since_24h)
        .fetch_one(&self.pool)
        .await
        .unwrap_or(0) as usize;

        let guard = self.cache.read().await;
        let containers = guard.containers.clone();
        let containers_watched = containers.len();
        let containers_protected = containers.iter().filter(|c| c.is_protected).count();

        StorageOverviewResponse {
            host_total_bytes: host_total,
            host_used_bytes: host_used,
            host_free_bytes: host_free,
            host_used_percent,
            watcher_config: cfg,
            docker_connected,
            helper_storage_supported: guard.helper_storage_supported,
            webhook_configured: !webhook_url.trim().is_empty(),
            webhook_enabled,
            last_scan_at: guard.last_scan_at.clone(),
            last_deep_scan_at: guard.last_deep_scan_at.clone(),
            containers_watched,
            containers_protected,
            active_alerts_count,
            active_critical_count,
            auto_stopped_today,
            containers,
            open_incidents,
        }
    }

    pub async fn get_container_detail(
        &self,
        name_or_id: &str,
        hours: i64,
    ) -> AppResult<ContainerStorageDetail> {
        let guard = self.cache.read().await;
        let candidates: Vec<(String, String)> = guard
            .containers
            .iter()
            .map(|c| (c.container_id.clone(), c.container_name.clone()))
            .collect();
        let idx = find_matching_container_index(&candidates, name_or_id)?;
        let item = guard.containers[idx].clone();
        drop(guard);

        let since = (Utc::now() - chrono::Duration::hours(hours.clamp(1, 168))).to_rfc3339();
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT recorded_at, total_bytes, eligible_bytes FROM storage_samples WHERE container_name = ?1 AND recorded_at >= ?2 ORDER BY recorded_at ASC",
        )
        .bind(&item.container_name)
        .bind(&since)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let history = rows
            .into_iter()
            .map(|(recorded_at, total_bytes, eligible_bytes)| StorageSamplePoint {
                recorded_at,
                total_bytes,
                eligible_bytes: if eligible_bytes > 0 { eligible_bytes } else { total_bytes },
            })
            .collect();

        let incidents = sqlx::query_as::<_, StorageIncidentRow>(
            "SELECT * FROM storage_incidents WHERE container_name = ?1 ORDER BY created_at DESC LIMIT 50",
        )
        .bind(&item.container_name)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        Ok(ContainerStorageDetail {
            container: item,
            history,
            incidents,
        })
    }

    pub async fn is_container_protected_live(&self, name_or_id: &str) -> AppResult<(String, String, Option<ProtectionReason>)> {
        let target = normalize_container_name(name_or_id);
        if target.is_empty() {
            return Err(AppError::Validation(
                "Container name or ID cannot be empty".into(),
            ));
        }
        let (id, name, image, labels) = self
            .docker
            .inspect_container_basic(&target)
            .await
            .map_err(|e| AppError::NotFound(e.to_string()))?;
        let is_exact_name = name == target;
        let is_exact_id = id == target;
        let is_safe_prefix = target.len() >= 12
            && target
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && id.starts_with(&target);
        if !is_exact_name && !is_exact_id && !is_safe_prefix {
            return Err(AppError::NotFound(format!(
                "Container '{}' not found",
                target
            )));
        }
        let managed = self.managed_db_container_names().await;
        let policies = self.load_policies_map().await;
        let manual = policies.get(&name).map(|p| p.is_protected != 0).unwrap_or(false);
        let reason = classify_protection(&name, &image, &labels, &managed, manual);
        Ok((id, name, reason))
    }

    pub async fn prune_old_samples(&self) {
        let cutoff = (Utc::now() - chrono::Duration::days(7)).to_rfc3339();
        let _ = sqlx::query("DELETE FROM storage_samples WHERE recorded_at < ?1")
            .bind(&cutoff)
            .execute(&self.pool)
            .await;
    }
}

pub fn spawn_storage_watcher(service: StorageWatcherService, data_dir: std::path::PathBuf) {
    tokio::spawn(async move {
        let mut tick: u64 = 0;
        // Short initial delay so DB & Docker socket settle on boot.
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        loop {
            if crate::services::migration_domain::is_migration_standby(&data_dir) {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                continue;
            }
            let cfg = service.load_config().await;
            if cfg.enabled {
                if let Err(e) = service.run_scan(tick == 0).await {
                    tracing::warn!(error = %e, "Storage watcher scan skipped");
                }
            }
            if tick % 60 == 0 {
                service.prune_old_samples().await;
            }
            tick = tick.wrapping_add(1);
            tokio::time::sleep(std::time::Duration::from_secs(cfg.sample_interval_secs)).await;
        }
    });
}

fn read_primary_disk_bytes() -> (i64, i64, i64) {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let best = disks
        .list()
        .iter()
        .find(|d| d.mount_point() == std::path::Path::new("/"))
        .or_else(|| disks.list().iter().max_by_key(|d| d.total_space()));
    match best {
        Some(d) => {
            let total = d.total_space() as i64;
            let free = d.available_space() as i64;
            let used = (total - free).max(0);
            (total, used, free)
        }
        None => (0, 0, 0),
    }
}

fn read_direct_log_size(log_path: Option<&str>) -> u64 {
    log_path
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0)
}

fn format_capacity_incident(
    container_name: &str,
    rule_kind: &str,
    capacity_percent: f64,
    total_bytes: i64,
    limit_bytes: i64,
) -> (String, String) {
    let used_gb = total_bytes as f64 / 1_073_741_824.0;
    let limit_gb = limit_bytes as f64 / 1_073_741_824.0;
    match rule_kind {
        "capacity_emergency" => (
            format!("{} reached emergency storage cap ({:.1}%)", container_name, capacity_percent),
            format!("{:.2} / {:.2} GB used — emergency protection threshold breached.", used_gb, limit_gb),
        ),
        "capacity_critical" => (
            format!("{} storage critical ({:.1}%)", container_name, capacity_percent),
            format!("{:.2} / {:.2} GB used — approaching emergency stop limit.", used_gb, limit_gb),
        ),
        _ => (
            format!("{} storage warning ({:.1}%)", container_name, capacity_percent),
            format!("{:.2} / {:.2} GB used.", used_gb, limit_gb),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    const MIB: i64 = 1024 * 1024;
    const GIB: i64 = 1024 * 1024 * 1024;

    fn sample_policy(name: &str) -> StoragePolicyRow {
        StoragePolicyRow {
            id: 1,
            container_name: name.to_string(),
            project_slug: name.to_string(),
            limit_bytes: Some(5 * GIB),
            warn_percent: 80,
            critical_percent: 90,
            emergency_stop_percent: 95,
            burst_mb_per_min: None,
            is_protected: 0,
            auto_stop_enabled: 1,
            grace_until: None,
            updated_at: "2026-12-27T04:00:00Z".to_string(),
        }
    }

    #[test]
    fn test_normalize_container_name_strips_leading_slash() {
        assert_eq!(normalize_container_name("/media-api"), "media-api");
        assert_eq!(normalize_container_name("///worker-1"), "worker-1");
        assert_eq!(normalize_container_name("  portfolio-web "), "portfolio-web");
    }

    #[test]
    fn test_classify_protection_covers_db_system_hermes_and_manual() {
        let managed = HashSet::from(["my-pg-db".to_string()]);
        let empty_labels = HashMap::new();

        assert_eq!(
            classify_protection("my-pg-db", "custom:latest", &empty_labels, &managed, false),
            Some(ProtectionReason::ManagedDb)
        );
        assert_eq!(
            classify_protection("app-db-1", "postgres:16-alpine", &empty_labels, &managed, false),
            Some(ProtectionReason::DatabaseHeuristic)
        );
        assert_eq!(
            classify_protection("cache", "redis:7", &empty_labels, &managed, false),
            Some(ProtectionReason::DatabaseHeuristic)
        );
        assert_eq!(
            classify_protection("dockdeck", "dockdeck:latest", &empty_labels, &managed, false),
            Some(ProtectionReason::System)
        );
        assert_eq!(
            classify_protection("traefik", "traefik:v3.2", &empty_labels, &managed, false),
            Some(ProtectionReason::System)
        );
        assert_eq!(
            classify_protection("cloudflared", "cloudflare/cloudflared:latest", &empty_labels, &managed, false),
            Some(ProtectionReason::System)
        );
        assert_eq!(
            classify_protection("tailscaled", "tailscale/tailscale:latest", &empty_labels, &managed, false),
            Some(ProtectionReason::System)
        );
        assert_eq!(
            classify_protection("hermes-agent", "nous/hermes:latest", &empty_labels, &managed, false),
            Some(ProtectionReason::Agent)
        );
        assert_eq!(
            classify_protection("portfolio-web", "nginx:alpine", &empty_labels, &managed, true),
            Some(ProtectionReason::Manual)
        );
        assert_eq!(
            classify_protection("portfolio-web", "nginx:alpine", &empty_labels, &managed, false),
            None
        );
    }

    #[test]
    fn test_growth_and_flood_hard_burst_without_baseline() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("media-api");
        let samples = vec![
            StorageSamplePoint {
                recorded_at: "2026-12-27T04:00:00Z".into(),
                total_bytes: 500 * MIB,
                eligible_bytes: 500 * MIB,
            },
            StorageSamplePoint {
                recorded_at: "2026-12-27T04:03:00Z".into(),
                total_bytes: 850 * MIB,
                eligible_bytes: 850 * MIB,
            },
        ];
        let growth = compute_growth_metrics(&samples, 850 * MIB, "2026-12-27T04:03:00Z");
        assert!(!growth.has_baseline);
        assert!(growth.growth_mb_per_min >= 100.0);

        let eval = evaluate_container_rules(
            &cfg,
            &policy,
            850 * MIB,
            850 * MIB,
            100 * GIB,
            &growth,
            true,
            false,
            false,
        );
        assert!(eval.flood_triggered);
        assert!(eval.should_auto_stop);
    }

    #[test]
    fn test_growth_noise_suppression_low_delta() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("quiet-app");
        let mut samples = Vec::new();
        for i in 0..10 {
            let mins = i * 3;
            samples.push(StorageSamplePoint {
                recorded_at: format!("2026-12-27T04:{:02}:00Z", mins),
                total_bytes: 100 * MIB + (i as i64) * 300_000, // ~0.1 MB/min
                eligible_bytes: 100 * MIB + (i as i64) * 300_000,
            });
        }
        let now_bytes = samples.last().unwrap().eligible_bytes + (15 * MIB / 10); // +1.5 MB over 3 min
        let growth = compute_growth_metrics(&samples, now_bytes, "2026-12-27T04:30:00Z");
        let eval = evaluate_container_rules(
            &cfg,
            &policy,
            now_bytes,
            now_bytes,
            100 * GIB,
            &growth,
            true,
            false,
            false,
        );
        assert!(!eval.flood_triggered);
        assert!(!eval.should_auto_stop);
    }

    #[test]
    fn test_median_baseline_resists_prior_spike() {
        let mut samples = Vec::new();
        let mut bytes = 100 * MIB;
        for i in 0..12 {
            if i == 4 {
                bytes += 1500 * MIB; // huge 500 MB/min outlier
            } else {
                bytes += 15 * MIB; // steady 5 MB/min
            }
            samples.push(StorageSamplePoint {
                recorded_at: format!("2026-12-27T04:{:02}:00Z", i * 3),
                total_bytes: bytes,
                eligible_bytes: bytes,
            });
        }
        let growth = compute_growth_metrics(&samples, bytes + 15 * MIB, "2026-12-27T04:36:00Z");
        assert!(growth.has_baseline);
        assert!((growth.baseline_mb_per_min - 5.0).abs() < 1.0, "got {}", growth.baseline_mb_per_min);
    }

    #[test]
    fn test_capacity_emergency_auto_stops_and_grace_window_blocks_stop() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("media-api"); // 5 GiB limit
        let used = (4.8 * GIB as f64) as i64; // 96%
        let flat = GrowthMetrics {
            growth_mb_per_min: 1.0,
            delta_mb: 3.0,
            baseline_mb_per_min: 1.0,
            has_baseline: true,
        };

        let eval = evaluate_container_rules(&cfg, &policy, used, used, 100 * GIB, &flat, true, false, false);
        assert_eq!(eval.capacity_rule, Some("capacity_emergency"));
        assert!(eval.should_auto_stop);

        let eval_grace = evaluate_container_rules(&cfg, &policy, used, used, 100 * GIB, &flat, true, false, true);
        assert_eq!(eval_grace.capacity_rule, Some("capacity_emergency"));
        assert!(!eval_grace.should_auto_stop);
    }

    #[test]
    fn test_protected_container_never_auto_stops() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("postgres-main");
        let used = (4.9 * GIB as f64) as i64;
        let spike = GrowthMetrics {
            growth_mb_per_min: 300.0,
            delta_mb: 900.0,
            baseline_mb_per_min: 2.0,
            has_baseline: true,
        };
        let eval = evaluate_container_rules(&cfg, &policy, used, used, 100 * GIB, &spike, true, true, false);
        assert!(eval.flood_triggered);
        assert_eq!(eval.capacity_rule, Some("capacity_emergency"));
        assert!(!eval.should_auto_stop);
    }

    #[test]
    fn test_shared_protected_mount_excluded_from_eligible_bytes() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("web-app"); // 5 GiB limit
        let total = (4.8 * GIB as f64) as i64; // 96% including shared protected DB mount
        let eligible = 200 * MIB; // only 200 MB is exclusive to web-app
        let flat = GrowthMetrics {
            growth_mb_per_min: 0.2,
            delta_mb: 0.6,
            baseline_mb_per_min: 0.2,
            has_baseline: true,
        };
        let eval = evaluate_container_rules(&cfg, &policy, total, eligible, 100 * GIB, &flat, true, false, false);
        assert!(eval.capacity_percent >= 95.0);
        assert_eq!(eval.capacity_rule, Some("capacity_emergency"));
        assert!(!eval.should_auto_stop, "should not auto-stop when exclusive bytes are low");
    }

    #[test]
    fn test_capacity_hysteresis_auto_resolve() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("web-app"); // 5 GiB, warn 80%
        let flat = GrowthMetrics {
            growth_mb_per_min: 0.0,
            delta_mb: 0.0,
            baseline_mb_per_min: 0.0,
            has_baseline: false,
        };
        let eval_78 = evaluate_container_rules(&cfg, &policy, (3.9 * GIB as f64) as i64, (3.9 * GIB as f64) as i64, 100 * GIB, &flat, true, false, false);
        assert!(!eval_78.resolve_capacity);

        let eval_76 = evaluate_container_rules(&cfg, &policy, (3.8 * GIB as f64) as i64, (3.8 * GIB as f64) as i64, 100 * GIB, &flat, true, false, false);
        assert!(eval_76.resolve_capacity);
    }

    #[test]
    fn test_validate_webhook_url() {
        assert!(validate_webhook_url("http://127.0.0.1:8644/webhooks/dockdeck-storage").is_ok());
        assert!(validate_webhook_url("https://hooks.example.com/storage").is_ok());
        assert!(validate_webhook_url("file:///etc/passwd").is_err());
        assert!(validate_webhook_url("").is_err());
        assert!(validate_webhook_url("http://host\nheader").is_err());
    }

    #[test]
    fn test_webhook_hmac_signatures_deterministic() {
        let (dd_sig, hub_sig) = compute_webhook_signatures("top-secret", 1700000000, r#"{"ok":true}"#);
        assert!(dd_sig.starts_with("sha256="));
        assert!(hub_sig.starts_with("sha256="));
        assert_ne!(dd_sig, hub_sig);
        let (dd_sig2, hub_sig2) = compute_webhook_signatures("top-secret", 1700000000, r#"{"ok":true}"#);
        assert_eq!(dd_sig, dd_sig2);
        assert_eq!(hub_sig, hub_sig2);
    }

    #[test]
    fn test_agent_token_generate_and_constant_time_verify() {
        let (raw, hash, prefix) = generate_agent_token();
        assert!(raw.starts_with("dd_ag_"));
        assert!(prefix.starts_with("dd_ag_"));
        assert_eq!(prefix.len(), 10);
        assert!(verify_agent_token(&raw, &hash));
        let mut wrong = raw.clone();
        wrong.push('x');
        assert!(!verify_agent_token(&wrong, &hash));
        assert!(!verify_agent_token("", &hash));
    }

    #[test]
    fn test_should_send_webhook_stops_spam_after_auto_stop() {
        let now = DateTime::parse_from_rfc3339("2026-12-27T05:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let old = "2026-12-27T04:00:00Z";
        assert!(should_send_webhook("flood_anomaly", "auto_stopped", false, true, false, true, None, 15, now));
        assert!(!should_send_webhook("flood_anomaly", "auto_stopped", false, false, false, false, Some(old), 15, now));
        assert!(!should_send_webhook("capacity_emergency", "auto_stopped", false, false, false, false, Some(old), 15, now));
    }

    #[test]
    fn test_should_send_webhook_cooldown_and_escalation() {
        let now = DateTime::parse_from_rfc3339("2026-12-27T05:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let recent = "2026-12-27T04:50:00Z"; // 10m ago (< 15m cooldown)
        let old = "2026-12-27T04:40:00Z";    // 20m ago (> 15m cooldown)
        assert!(!should_send_webhook("capacity_warn", "alert_only", true, false, false, false, Some(recent), 15, now));
        assert!(should_send_webhook("capacity_warn", "alert_only", true, false, false, false, Some(old), 15, now));
        assert!(should_send_webhook("capacity_critical", "alert_only", true, false, true, false, Some(recent), 15, now));
    }

    #[test]
    fn test_find_container_target_rejects_empty_and_short_prefix() {
        let candidates = vec![
            ("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string(), "alpha".to_string()),
            ("1111111111112222222222223333333333334444444444445555555555556666".to_string(), "beta".to_string()),
        ];
        assert!(find_matching_container_index(&candidates, "///").is_err());
        assert!(find_matching_container_index(&candidates, "a").is_err());
        assert!(find_matching_container_index(&candidates, "abcdef").is_err());
        assert_eq!(find_matching_container_index(&candidates, "abcdef012345").unwrap(), 0);
        assert_eq!(find_matching_container_index(&candidates, "/beta").unwrap(), 1);
    }

    #[test]
    fn test_classify_protection_registry_port_and_db_name() {
        let managed = HashSet::from(["my-pg-db".to_string()]);
        let empty = HashMap::new();
        assert_eq!(
            classify_protection("svc-1", "localhost:5000/postgres:16", &empty, &managed, false),
            Some(ProtectionReason::DatabaseHeuristic)
        );
        assert_eq!(
            classify_protection("svc-2", "registry.internal:5000/redis:7", &empty, &managed, false),
            Some(ProtectionReason::DatabaseHeuristic)
        );
        assert_eq!(
            classify_protection("postgres-primary", "custom/wrapper:latest", &empty, &managed, false),
            Some(ProtectionReason::DatabaseHeuristic)
        );
        assert_eq!(
            classify_protection("panel", "localhost:5000/dockdeck@sha256:deadbeef", &empty, &managed, false),
            Some(ProtectionReason::System)
        );
        assert_eq!(
            classify_protection("MY-PG-DB", "custom:latest", &empty, &managed_lowercase(&managed), false),
            Some(ProtectionReason::ManagedDb)
        );
        // Word-bounded check: "credit-app" should NOT match "redis"
        assert_eq!(
            classify_protection("credit-app", "myorg/credit-app:latest", &empty, &managed, false),
            None
        );
    }

    fn managed_lowercase(set: &HashSet<String>) -> HashSet<String> {
        set.iter().map(|s| s.to_ascii_lowercase()).collect()
    }

    #[test]
    fn test_rule_evaluation_splits_capacity_and_flood_auto_stop() {
        let cfg = StorageWatcherConfig::default();
        let policy = sample_policy("web-app"); // 5 GiB
        let total = (4.8 * GIB as f64) as i64; // 96% including shared protected mount
        let eligible = 800 * MIB; // low capacity %, but flooding rapidly
        let flood = GrowthMetrics {
            growth_mb_per_min: 150.0,
            delta_mb: 450.0,
            baseline_mb_per_min: 1.0,
            has_baseline: true,
        };
        let eval = evaluate_container_rules(&cfg, &policy, total, eligible, 100 * GIB, &flood, true, false, false);
        assert_eq!(eval.capacity_rule, Some("capacity_emergency"));
        assert!(!eval.should_auto_stop_capacity);
        assert!(eval.should_auto_stop_flood);
    }

    #[test]
    fn test_should_send_webhook_skips_new_when_already_stopped() {
        let now = DateTime::parse_from_rfc3339("2026-12-27T05:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(!should_send_webhook("capacity_emergency", "alert_only", false, true, false, false, None, 15, now));
        assert!(should_send_webhook("capacity_emergency", "auto_stopped", false, true, false, true, None, 15, now));
    }

    #[test]
    fn test_build_hermes_config_snippet_sanitizes_route_key() {
        let snippet = build_hermes_config_snippet("http://127.0.0.1:8644/webhooks/my-route?token=abc#frag");
        assert!(snippet.contains("    my-route:\n"));
        assert!(!snippet.contains("?token="));
        let evil = build_hermes_config_snippet("http://127.0.0.1:8644/webhooks/bad: key\ninjected");
        assert!(evil.contains("    dockdeck-storage:\n"));
    }

    #[tokio::test]
    async fn test_migration_0007_in_memory_sqlite() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        sqlx::query(
            "INSERT INTO storage_policies (container_name, project_slug, limit_bytes, updated_at) VALUES (?1, ?2, ?3, ?4)",
        )
        .bind("media-api")
        .bind("media-api")
        .bind(5 * GIB)
        .bind("2026-12-27T04:00:00Z")
        .execute(&pool)
        .await
        .unwrap();

        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM storage_policies WHERE container_name = 'media-api'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count.0, 1);

        sqlx::query(
            "INSERT INTO storage_incidents (container_name, rule_kind, severity, title, detail, total_bytes, limit_bytes, capacity_percent, created_at, updated_at) VALUES (?1, 'capacity_emergency', 'critical', 'Full', 'Detail', 100, 100, 100.0, '2026-12-27T04:00:00Z', '2026-12-27T04:00:00Z')",
        )
        .bind("media-api")
        .execute(&pool)
        .await
        .unwrap();

        let inc_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM storage_incidents")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(inc_count.0, 1);
    }
}
