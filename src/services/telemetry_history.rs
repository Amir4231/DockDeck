use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::Serialize;
use sqlx::{FromRow, SqlitePool};

use crate::models::HostTelemetry;
use crate::services::docker::DockerService;
use crate::services::telemetry::TelemetryService;

#[derive(Debug, Clone, FromRow, Serialize)]
#[allow(dead_code)]
pub struct TelemetrySampleRow {
    pub recorded_at: String,
    pub cpu_percent: f64,
    pub ram_percent: i64,
    pub disk_used_percent: i64,
    pub battery_percent: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrendChart {
    pub label: String,
    pub unit: String,
    pub polyline_points: String,
    pub area_points: String,
    pub current_val: String,
    pub avg_val: String,
    pub max_val: String,
    pub sample_count: usize,
    pub stroke_color: String,
    pub fill_color: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeAlert {
    pub severity_class: String, // ledger-tag-crimson or ledger-tag-amber
    pub severity_label: String, // "Critical" or "Warning"
    pub title: String,
    pub detail: String,
}

/// Spawns a lightweight background sampler recording host compute usage every 30s
/// and pruning samples older than 7 days to keep SQLite compact.
pub fn spawn_telemetry_sampler(
    pool: SqlitePool,
    telemetry: TelemetryService,
    docker: DockerService,
) {
    tokio::spawn(async move {
        let mut tick_count: u64 = 0;
        loop {
            let docker_ok = docker.is_connected().await;
            let snap = telemetry.snapshot(docker_ok);
            let now = Utc::now().to_rfc3339();

            let _ = sqlx::query(
                r#"
                INSERT INTO telemetry_samples (recorded_at, cpu_percent, ram_percent, disk_used_percent, battery_percent)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
            )
            .bind(&now)
            .bind(snap.cpu_percent as f64)
            .bind(snap.ram_percent as i64)
            .bind(snap.disk_used_percent as i64)
            .bind(snap.battery_percent.map(|b| b as i64))
            .execute(&pool)
            .await;

            // Prune samples older than 7 days every ~1 hour (120 ticks * 30s)
            if tick_count % 120 == 0 {
                let cutoff = (Utc::now() - ChronoDuration::days(7)).to_rfc3339();
                let _ = sqlx::query("DELETE FROM telemetry_samples WHERE recorded_at < ?1")
                    .bind(&cutoff)
                    .execute(&pool)
                    .await;
            }

            tick_count = tick_count.wrapping_add(1);
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
}

/// Fetches recent telemetry samples for the given number of hours (for anomaly detection & charts).
pub async fn fetch_recent_samples(pool: &SqlitePool, hours: i64) -> Vec<TelemetrySampleRow> {
    let since = (Utc::now() - ChronoDuration::hours(hours)).to_rfc3339();
    sqlx::query_as::<_, TelemetrySampleRow>(
        r#"
        SELECT recorded_at, cpu_percent, ram_percent, disk_used_percent, battery_percent
        FROM telemetry_samples
        WHERE recorded_at >= ?1
        ORDER BY recorded_at ASC
        "#,
    )
    .bind(&since)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// Loads historical telemetry samples for the requested window (`1h`, `6h`, `24h`)
/// and builds zero-dependency inline SVG trend charts.
pub async fn build_trend_charts(
    pool: &SqlitePool,
    window: &str,
) -> (TrendChart, TrendChart) {
    let hours = match window {
        "6h" => 6,
        "24h" => 24,
        _ => 1,
    };
    let rows = fetch_recent_samples(pool, hours).await;

    // Downsample to at most 90 points so SVG paths remain crisp and fast
    let downsampled = downsample_rows(&rows, 90);

    let cpu_vals: Vec<f64> = downsampled
        .iter()
        .map(|r| r.cpu_percent.clamp(0.0, 100.0))
        .collect();
    let ram_vals: Vec<f64> = downsampled
        .iter()
        .map(|r| (r.ram_percent as f64).clamp(0.0, 100.0))
        .collect();

    let cpu_chart = make_svg_chart(
        "CPU Usage",
        "%",
        &cpu_vals,
        "#14171D",
        "rgba(20, 23, 29, 0.10)",
    );
    let ram_chart = make_svg_chart(
        "Memory Usage",
        "%",
        &ram_vals,
        "#059669",
        "rgba(5, 150, 105, 0.12)",
    );

    (cpu_chart, ram_chart)
}

/// Evaluates threshold alerts for the ThinkPad L490 homelab node.
pub fn evaluate_alerts(telemetry: &HostTelemetry) -> Vec<NodeAlert> {
    let mut alerts = Vec::new();

    if !telemetry.docker_connected {
        alerts.push(NodeAlert {
            severity_class: "ledger-tag-crimson".into(),
            severity_label: "Critical".into(),
            title: "Docker Engine unreachable".into(),
            detail: "Cannot reach /var/run/docker.sock. Check `sudo systemctl status docker` and ensure user `amir` is in the `docker` group.".into(),
        });
    }

    if telemetry.disk_used_percent >= 90 {
        alerts.push(NodeAlert {
            severity_class: "ledger-tag-crimson".into(),
            severity_label: "Critical".into(),
            title: format!("Disk usage at {}%", telemetry.disk_used_percent),
            detail: format!("Only {:.1} GB free on primary volume. Run `docker system prune` or remove unused volumes.", telemetry.disk_free_gb),
        });
    } else if telemetry.disk_used_percent >= 80 {
        alerts.push(NodeAlert {
            severity_class: "ledger-tag-amber".into(),
            severity_label: "Warning".into(),
            title: format!("Disk usage at {}%", telemetry.disk_used_percent),
            detail: format!("{:.1} GB remaining on primary volume.", telemetry.disk_free_gb),
        });
    }

    if telemetry.ram_percent >= 88 {
        alerts.push(NodeAlert {
            severity_class: "ledger-tag-crimson".into(),
            severity_label: "Critical".into(),
            title: format!("High memory pressure ({}%)", telemetry.ram_percent),
            detail: format!("{:.1} / {:.1} GB RAM in use. Consider setting container memory limits.", telemetry.ram_used_gb, telemetry.ram_total_gb),
        });
    }

    if telemetry.cpu_percent >= 90.0 {
        alerts.push(NodeAlert {
            severity_class: "ledger-tag-amber".into(),
            severity_label: "Warning".into(),
            title: format!("High CPU load ({:.1}%)", telemetry.cpu_percent),
            detail: "Sustained high CPU load detected across host cores.".into(),
        });
    }

    if let Some(bat) = telemetry.battery_percent {
        let discharging = telemetry
            .battery_status
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("discharging"))
            .unwrap_or(false);
        if bat <= 20 && discharging {
            alerts.push(NodeAlert {
                severity_class: "ledger-tag-crimson".into(),
                severity_label: "Critical".into(),
                title: format!("ThinkPad battery low ({}% · Discharging)", bat),
                detail: "Host appears to be running on battery power. Check AC adapter / power supply.".into(),
            });
        }
    }

    alerts
}

fn downsample_rows(rows: &[TelemetrySampleRow], max_points: usize) -> Vec<TelemetrySampleRow> {
    if rows.len() <= max_points || max_points == 0 {
        return rows.to_vec();
    }
    let step = rows.len() as f64 / max_points as f64;
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let idx = ((i as f64) * step).floor() as usize;
        if let Some(r) = rows.get(idx) {
            out.push(r.clone());
        }
    }
    out
}

fn make_svg_chart(
    label: &str,
    unit: &str,
    values: &[f64],
    stroke_color: &str,
    fill_color: &str,
) -> TrendChart {
    let width = 420.0_f64;
    let height = 96.0_f64;
    let pad_y = 6.0_f64;
    let usable_h = height - pad_y * 2.0;

    if values.is_empty() {
        return TrendChart {
            label: label.to_string(),
            unit: unit.to_string(),
            polyline_points: String::new(),
            area_points: String::new(),
            current_val: "—".into(),
            avg_val: "—".into(),
            max_val: "—".into(),
            sample_count: 0,
            stroke_color: stroke_color.to_string(),
            fill_color: fill_color.to_string(),
        };
    }

    let current = *values.last().unwrap_or(&0.0);
    let max = values.iter().copied().fold(0.0_f64, f64::max);
    let avg = values.iter().sum::<f64>() / values.len() as f64;

    let mut pts = Vec::with_capacity(values.len());
    if values.len() == 1 {
        let y = pad_y + usable_h * (1.0 - (values[0] / 100.0).clamp(0.0, 1.0));
        pts.push(format!("0.0,{:.1}", y));
        pts.push(format!("{:.1},{:.1}", width, y));
    } else {
        let denom = (values.len() - 1) as f64;
        for (i, v) in values.iter().enumerate() {
            let x = (i as f64 / denom) * width;
            let y = pad_y + usable_h * (1.0 - (v / 100.0).clamp(0.0, 1.0));
            pts.push(format!("{:.1},{:.1}", x, y));
        }
    }

    let polyline_points = pts.join(" ");
    let area_points = format!("0,{:.1} {} {:.1},{:.1}", height, polyline_points, width, height);

    TrendChart {
        label: label.to_string(),
        unit: unit.to_string(),
        polyline_points,
        area_points,
        current_val: format!("{:.1}{}", current, unit),
        avg_val: format!("{:.1}{}", avg, unit),
        max_val: format!("{:.1}{}", max, unit),
        sample_count: values.len(),
        stroke_color: stroke_color.to_string(),
        fill_color: fill_color.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_svg_chart_generation() {
        let chart = make_svg_chart("CPU", "%", &[10.0, 40.0, 20.0], "#14171D", "rgba(0,0,0,0.1)");
        assert_eq!(chart.sample_count, 3);
        assert_eq!(chart.current_val, "20.0%");
        assert_eq!(chart.max_val, "40.0%");
        assert!(!chart.polyline_points.is_empty());
        assert!(chart.area_points.starts_with("0,96.0 "));
    }
}
