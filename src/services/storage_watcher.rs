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

    if managed_db_names.contains(&norm) || managed_db_names.contains(&name_lc) {
        return Some(ProtectionReason::ManagedDb);
    }

    let is_system_name = matches!(
        name_lc.as_str(),
        "dockdeck" | "homelab-panel" | "traefik" | "cloudflared" | "tailscaled"
    ) || name_lc.starts_with("dockdeck-")
        || name_lc.starts_with("homelab-panel-")
        || name_lc.starts_with("traefik-");
    let is_system_image = image_lc.contains("traefik")
        || image_lc.contains("cloudflared")
        || image_lc.contains("tailscale")
        || image_lc.starts_with("dockdeck")
        || image_lc.contains("/dockdeck:");
    let is_system_label = labels
        .get("dockdeck.protected")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false);
    if is_system_name || is_system_image {
        return Some(ProtectionReason::System);
    }

    if name_lc.contains("hermes")
        || image_lc.contains("hermes")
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
    let image_repo = image_lc.split(':').next().unwrap_or(&image_lc);
    let image_base = image_repo.rsplit('/').next().unwrap_or(image_repo);
    if DB_TOKENS.iter().any(|tok| image_base.contains(tok)) {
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
    let emerg_pct = policy
        .emergency_stop_percent
        .clamp(85, 99)
        .max(cfg.default_emergency_stop_percent as i64) as f64;
    let eff_emerg_pct = if policy.emergency_stop_percent > 0 {
        policy.emergency_stop_percent.clamp(85, 99) as f64
    } else {
        emerg_pct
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
    let trigger_stop = flood_triggered || emergency_eligible;

    let should_auto_stop = is_running
        && trigger_stop
        && cfg.auto_stop_global_enabled
        && policy.auto_stop_enabled != 0
        && !is_protected
        && !in_grace_window;

    RuleEvaluation {
        capacity_rule,
        flood_triggered,
        capacity_percent,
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
