use serde::Serialize;

use crate::models::HostTelemetry;
use crate::services::docker::HostContainerInfo;
use crate::services::telemetry::ThermalReading;
use crate::services::telemetry_history::TelemetrySampleRow;

#[derive(Debug, Clone, Serialize)]
pub struct AnomalyIncident {
    pub id: String,
    pub severity: String,       // "Critical" | "Warning"
    pub severity_class: String, // "ledger-tag-crimson" | "ledger-tag-amber"
    pub category: String,       // "CPU Spike" | "Memory Trend" | "Container" | "Thermal" | "Power" | "Storage"
    pub title: String,
    pub detail: String,
    pub action_label: Option<String>,
    pub action_href: Option<String>,
}

/// Evaluates real-time statistical + operational anomalies across the host and all Docker containers.
pub fn detect_anomalies(
    telemetry: &HostTelemetry,
    samples: &[TelemetrySampleRow],
    containers: &[HostContainerInfo],
    thermals: &[ThermalReading],
) -> Vec<AnomalyIncident> {
    let mut incidents = Vec::new();

    // 1. Docker Engine availability
    if !telemetry.docker_connected {
        incidents.push(AnomalyIncident {
            id: "docker-offline".into(),
            severity: "Critical".into(),
            severity_class: "ledger-tag-crimson".into(),
            category: "Engine".into(),
            title: "Docker daemon unreachable".into(),
            detail: "Cannot communicate with /var/run/docker.sock. Check `sudo systemctl status docker`.".into(),
            action_label: Some("Telemetry".into()),
            action_href: Some("/telemetry".into()),
        });
    }

    // 2. Container crash-loop / exited / unhealthy anomalies across ALL host containers
    for c in containers {
        let st = c.state.to_ascii_lowercase();
        if st == "restarting" {
            incidents.push(AnomalyIncident {
                id: format!("ctr-restart-{}", c.short_id),
                severity: "Critical".into(),
                severity_class: "ledger-tag-crimson".into(),
                category: "Container".into(),
                title: format!("Container '{}' is crash-looping", c.name),
                detail: format!("Status: {}. Inspect logs to diagnose repeated restarts.", c.status_text),
                action_label: Some("Logs".into()),
                action_href: Some(format!("/containers/{}/logs", c.id)),
            });
        } else if st == "dead" || st == "oomkilled" || (st == "exited" && c.status_text.contains("Exited (") && !c.status_text.contains("Exited (0)")) {
            incidents.push(AnomalyIncident {
                id: format!("ctr-exit-{}", c.short_id),
                severity: "Warning".into(),
                severity_class: "ledger-tag-amber".into(),
                category: "Container".into(),
                title: format!("Container '{}' exited abnormally", c.name),
                detail: format!("Last status: {}.", c.status_text),
                action_label: Some("Logs".into()),
                action_href: Some(format!("/containers/{}/logs", c.id)),
            });
        } else if c.status_text.to_ascii_lowercase().contains("unhealthy") {
            incidents.push(AnomalyIncident {
                id: format!("ctr-unhealthy-{}", c.short_id),
                severity: "Warning".into(),
                severity_class: "ledger-tag-amber".into(),
                category: "Container".into(),
                title: format!("Container '{}' failed healthcheck", c.name),
                detail: format!("Health status: {}.", c.status_text),
                action_label: Some("Logs".into()),
                action_href: Some(format!("/containers/{}/logs", c.id)),
            });
        }
    }

    // 3. Statistical CPU spike detection (Z-score vs 1h rolling baseline)
    if samples.len() >= 8 {
        let cpu_vals: Vec<f64> = samples.iter().map(|s| s.cpu_percent).collect();
        let (mean, std_dev) = mean_and_stddev(&cpu_vals);
        let current_cpu = telemetry.cpu_percent as f64;
        if current_cpu >= 65.0 && std_dev > 1.0 {
            let z = (current_cpu - mean) / std_dev;
            if z >= 2.5 {
                incidents.push(AnomalyIncident {
                    id: "cpu-spike".into(),
                    severity: if current_cpu >= 90.0 { "Critical".into() } else { "Warning".into() },
                    severity_class: if current_cpu >= 90.0 { "ledger-tag-crimson".into() } else { "ledger-tag-amber".into() },
                    category: "CPU Spike".into(),
                    title: format!("Abnormal CPU spike ({:.1}%)", current_cpu),
                    detail: format!(
                        "{:.1}σ above 1h baseline (avg {:.1}%). Check running containers.",
                        z, mean
                    ),
                    action_label: Some("Inspect".into()),
                    action_href: Some("/telemetry".into()),
                });
            }
        }

        // 4. Sustained RAM climb / leak trend detection
        let recent_n = samples.len().min(10);
        let tail = &samples[samples.len() - recent_n..];
        if let (Some(first), Some(last)) = (tail.first(), tail.last()) {
            let delta = last.ram_percent - first.ram_percent;
            if delta >= 12 && telemetry.ram_percent >= 78 {
                incidents.push(AnomalyIncident {
                    id: "ram-climb".into(),
                    severity: "Warning".into(),
                    severity_class: "ledger-tag-amber".into(),
                    category: "Memory Trend".into(),
                    title: format!("Rapid memory growth (+{}% in recent window)", delta),
                    detail: format!(
                        "RAM climbed from {}% to {}% ({:.1}/{:.1} GB). Possible container memory leak.",
                        first.ram_percent, telemetry.ram_percent, telemetry.ram_used_gb, telemetry.ram_total_gb
                    ),
                    action_label: Some("Inspect".into()),
                    action_href: Some("/telemetry".into()),
                });
            }
        }
    }

    // 5. Hard resource thresholds (RAM, Disk, Thermal, Battery)
    if telemetry.ram_percent >= 88 {
        incidents.push(AnomalyIncident {
            id: "ram-high".into(),
            severity: "Critical".into(),
            severity_class: "ledger-tag-crimson".into(),
            category: "Memory".into(),
            title: format!("High memory pressure ({}%)", telemetry.ram_percent),
            detail: format!(
                "{:.1} / {:.1} GB RAM in use. Consider adding memory caps to heavy stacks.",
                telemetry.ram_used_gb, telemetry.ram_total_gb
            ),
            action_label: Some("Telemetry".into()),
            action_href: Some("/telemetry".into()),
        });
    }

    if telemetry.disk_used_percent >= 90 {
        incidents.push(AnomalyIncident {
            id: "disk-critical".into(),
            severity: "Critical".into(),
            severity_class: "ledger-tag-crimson".into(),
            category: "Storage".into(),
            title: format!("Disk nearly full ({}% used)", telemetry.disk_used_percent),
            detail: format!("Only {:.1} GB free on primary volume.", telemetry.disk_free_gb),
            action_label: Some("Telemetry".into()),
            action_href: Some("/telemetry".into()),
        });
    } else if telemetry.disk_used_percent >= 80 {
        incidents.push(AnomalyIncident {
            id: "disk-warn".into(),
            severity: "Warning".into(),
            severity_class: "ledger-tag-amber".into(),
            category: "Storage".into(),
            title: format!("Elevated disk usage ({}%)", telemetry.disk_used_percent),
            detail: format!("{:.1} GB free remaining.", telemetry.disk_free_gb),
            action_label: Some("Telemetry".into()),
            action_href: Some("/telemetry".into()),
        });
    }

    if let Some(hot) = thermals.iter().max_by(|a, b| a.temp_c.total_cmp(&b.temp_c)) {
        if hot.temp_c >= 82.0 {
            incidents.push(AnomalyIncident {
                id: "thermal-high".into(),
                severity: if hot.temp_c >= 92.0 { "Critical".into() } else { "Warning".into() },
                severity_class: if hot.temp_c >= 92.0 { "ledger-tag-crimson".into() } else { "ledger-tag-amber".into() },
                category: "Thermal".into(),
                title: format!("High thermal reading ({:.1}°C)", hot.temp_c),
                detail: format!("Sensor '{}' exceeded 82°C threshold.", hot.label),
                action_label: Some("Telemetry".into()),
                action_href: Some("/telemetry".into()),
            });
        }
    }

    if let Some(bat) = telemetry.battery_percent {
        let discharging = telemetry
            .battery_status
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("discharging"))
            .unwrap_or(false);
        if discharging && bat <= 25 {
            incidents.push(AnomalyIncident {
                id: "battery-low".into(),
                severity: "Critical".into(),
                severity_class: "ledger-tag-crimson".into(),
                category: "Power".into(),
                title: format!("Host on battery ({}%)", bat),
                detail: "AC power appears disconnected and battery is low.".into(),
                action_label: Some("System Control".into()),
                action_href: Some("/system".into()),
            });
        }
    }

    incidents
}

fn mean_and_stddev(values: &[f64]) -> (f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0);
    }
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let var = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    (mean, var.sqrt())
}

pub fn append_storage_anomalies(
    incidents: &mut Vec<AnomalyIncident>,
    storage_incidents: &[crate::services::storage_watcher::StorageIncidentRow],
) {
    for inc in storage_incidents {
        if inc.status != "open" {
            continue;
        }
        let is_crit = inc.severity.eq_ignore_ascii_case("critical");
        incidents.push(AnomalyIncident {
            id: format!("storage-{}", inc.id),
            severity: if is_crit {
                "Critical".into()
            } else {
                "Warning".into()
            },
            severity_class: if is_crit {
                "ledger-tag-crimson".into()
            } else {
                "ledger-tag-amber".into()
            },
            category: "Storage".into(),
            title: inc.title.clone(),
            detail: inc.detail.clone(),
            action_label: Some("Storage".into()),
            action_href: Some("/storage".into()),
        });
    }
}

pub fn append_traffic_anomalies(
    incidents: &mut Vec<AnomalyIncident>,
    traffic_incidents: &[crate::services::traffic_watcher::TrafficIncidentRow],
) {
    for inc in traffic_incidents {
        if inc.status != "open" {
            continue;
        }
        let is_crit = inc.severity.eq_ignore_ascii_case("critical");
        incidents.push(AnomalyIncident {
            id: format!("traffic-{}", inc.id),
            severity: if is_crit {
                "Critical".into()
            } else {
                "Warning".into()
            },
            severity_class: if is_crit {
                "ledger-tag-crimson".into()
            } else {
                "ledger-tag-amber".into()
            },
            category: "Traffic".into(),
            title: inc.title.clone(),
            detail: inc.detail.clone(),
            action_label: Some("Traffic".into()),
            action_href: Some("/traffic".into()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cpu: f64, ram: i64) -> TelemetrySampleRow {
        TelemetrySampleRow {
            recorded_at: "2026-12-08T00:00:00Z".into(),
            cpu_percent: cpu,
            ram_percent: ram,
            disk_used_percent: 40,
            battery_percent: None,
        }
    }

    #[test]
    fn test_detects_cpu_spike_and_crash_loop_container() {
        let telemetry = HostTelemetry {
            machine_model: "ThinkPad L490".into(),
            machine_os: "Debian 13".into(),
            machine_badge: "L4".into(),
            cpu_percent: 92.0,
            ram_used_gb: 6.0,
            ram_total_gb: 16.0,
            ram_percent: 38,
            disk_free_gb: 100.0,
            disk_total_gb: 256.0,
            disk_used_percent: 55,
            battery_percent: None,
            battery_status: None,
            docker_connected: true,
        };
        let baseline = vec![
            sample(12.0, 35),
            sample(14.0, 36),
            sample(11.0, 35),
            sample(15.0, 36),
            sample(13.0, 37),
            sample(12.0, 36),
            sample(14.0, 36),
            sample(13.0, 37),
        ];
        let containers = vec![HostContainerInfo {
            id: "abc123456789".into(),
            short_id: "abc123456789".into(),
            name: "api-worker".into(),
            image: "ghcr.io/amir/api:latest".into(),
            project_slug: "api".into(),
            state: "restarting".into(),
            status_text: "Restarting (1) 5 seconds ago".into(),
            is_running: false,
            is_managed: true,
            cpu_percent: 0.0,
            mem_used_mb: 0.0,
            mem_percent: 0,
        }];

        let found = detect_anomalies(&telemetry, &baseline, &containers, &[]);
        assert!(found.iter().any(|i| i.category == "CPU Spike"));
        assert!(found.iter().any(|i| i.category == "Container"));
    }

    #[test]
    fn test_storage_incidents_surface_in_anomaly_list() {
        let mut incidents = Vec::new();
        let storage = vec![crate::services::storage_watcher::StorageIncidentRow {
            id: 7,
            container_name: "media-api".into(),
            container_id: "abc".into(),
            project_slug: "media-api".into(),
            rule_kind: "flood_anomaly".into(),
            severity: "critical".into(),
            status: "open".into(),
            title: "media-api auto-stopped after sudden write spike".into(),
            detail: "Grew +412 MB in 3 min".into(),
            total_bytes: 500,
            limit_bytes: 1000,
            capacity_percent: 50.0,
            growth_mb_per_min: 137.0,
            baseline_mb_per_min: 10.0,
            action_taken: "auto_stopped".into(),
            webhook_status: "delivered".into(),
            last_notified_at: None,
            created_at: "2026-12-27T04:00:00Z".into(),
            updated_at: "2026-12-27T04:00:00Z".into(),
            resolved_at: None,
        }];
        append_storage_anomalies(&mut incidents, &storage);
        assert_eq!(incidents.len(), 1);
        assert_eq!(incidents[0].category, "Storage");
        assert_eq!(incidents[0].action_href.as_deref(), Some("/storage"));
    }

    #[test]
    fn test_traffic_incidents_surface_in_anomaly_list() {
        let mut incidents = Vec::new();
        let traffic = vec![crate::services::traffic_watcher::TrafficIncidentRow {
            id: 3,
            project_slug: "api".into(),
            container_name: "api".into(),
            client_ip: "203.0.113.42".into(),
            rule_kind: "ip_flood".into(),
            severity: "critical".into(),
            status: "open".into(),
            title: "IP flood banned".into(),
            detail: "720 req/min".into(),
            metric_value: 720.0,
            baseline_value: 0.0,
            action_taken: "ip_banned".into(),
            webhook_status: "delivered".into(),
            last_notified_at: None,
            created_at: "2026-12-27T06:00:00Z".into(),
            updated_at: "2026-12-27T06:00:00Z".into(),
            resolved_at: None,
        }];
        append_traffic_anomalies(&mut incidents, &traffic);
        assert_eq!(incidents.len(), 1);
        assert_eq!(incidents[0].category, "Traffic");
        assert_eq!(incidents[0].action_href.as_deref(), Some("/traffic"));
    }
}
