use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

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
