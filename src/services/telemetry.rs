use std::fs;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use sysinfo::{Components, Disks, Networks, System};

use crate::models::HostTelemetry;

#[derive(Debug, Clone, Serialize)]
pub struct CoreUsage {
    pub name: String,
    pub usage_percent: f32,
    pub frequency_mhz: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskUsage {
    pub name: String,
    pub mount_point: String,
    pub fs_type: String,
    pub used_gb: f64,
    pub free_gb: f64,
    pub total_gb: f64,
    pub used_percent: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThermalReading {
    pub label: String,
    pub temp_c: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkStat {
    pub interface: String,
    pub rx_mb: f64,
    pub tx_mb: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContainerComputeStat {
    pub name: String,
    pub project_slug: String,
    pub cpu_percent: f64,
    pub mem_used_mb: f64,
    pub mem_limit_mb: f64,
    pub mem_percent: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct FullTelemetry {
    pub summary: HostTelemetry,
    pub hostname: String,
    pub os_name: String,
    pub kernel_version: String,
    pub cpu_brand: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub uptime_human: String,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub swap_used_gb: f64,
    pub swap_total_gb: f64,
    pub swap_percent: u8,
    pub cores: Vec<CoreUsage>,
    pub disks: Vec<DiskUsage>,
    pub thermals: Vec<ThermalReading>,
    pub networks: Vec<NetworkStat>,
    pub containers: Vec<ContainerComputeStat>,
}

#[derive(Clone)]
pub struct TelemetryService {
    sys: Arc<Mutex<System>>,
}

impl TelemetryService {
    pub fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_cpu_all();
        sys.refresh_memory();
        Self {
            sys: Arc::new(Mutex::new(sys)),
        }
    }

    pub fn snapshot(&self, docker_connected: bool) -> HostTelemetry {
        let (cpu_percent, ram_used_gb, ram_total_gb, ram_percent) = {
            let mut sys = self.sys.lock().expect("telemetry mutex poisoned");
            sys.refresh_cpu_usage();
            sys.refresh_memory();

            let cpu = sys.global_cpu_usage();
            let total_mem = sys.total_memory() as f64;
            let used_mem = sys.used_memory() as f64;
            let total_gb = total_mem / 1_073_741_824.0;
            let used_gb = used_mem / 1_073_741_824.0;
            let pct = if total_mem > 0.0 {
                ((used_mem / total_mem) * 100.0).round().clamp(0.0, 100.0) as u8
            } else {
                0
            };
            (cpu, used_gb, total_gb, pct)
        };

        let disks = Disks::new_with_refreshed_list();
        let primary_disk = disks
            .iter()
            .find(|d| d.mount_point() == std::path::Path::new("/"))
            .or_else(|| disks.iter().next());

        let (disk_free_gb, disk_total_gb, disk_used_percent) = match primary_disk {
            Some(d) => {
                let total = d.total_space() as f64;
                let avail = d.available_space() as f64;
                let used = (total - avail).max(0.0);
                let pct = if total > 0.0 {
                    ((used / total) * 100.0).round().clamp(0.0, 100.0) as u8
                } else {
                    0
                };
                (
                    avail / 1_073_741_824.0,
                    total / 1_073_741_824.0,
                    pct,
                )
            }
            None => (0.0, 0.0, 0),
        };

        let (battery_percent, battery_status) = read_thinkpad_battery();

        HostTelemetry {
            cpu_percent,
            ram_used_gb,
            ram_total_gb,
            ram_percent,
            disk_free_gb,
            disk_total_gb,
            disk_used_percent,
            battery_percent,
            battery_status,
            docker_connected,
        }
    }

    pub fn full_snapshot(
        &self,
        docker_connected: bool,
        containers: Vec<ContainerComputeStat>,
    ) -> FullTelemetry {
        let summary = self.snapshot(docker_connected);

        let (
            cpu_brand,
            physical_cores,
            logical_cores,
            swap_used_gb,
            swap_total_gb,
            swap_percent,
            cores,
        ) = {
            let sys = self.sys.lock().expect("telemetry mutex poisoned");
            let brand = sys
                .cpus()
                .first()
                .map(|c| c.brand().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Unknown CPU".to_string());

            let cores: Vec<CoreUsage> = sys
                .cpus()
                .iter()
                .enumerate()
                .map(|(i, c)| CoreUsage {
                    name: format!("Core {}", i),
                    usage_percent: c.cpu_usage().clamp(0.0, 100.0),
                    frequency_mhz: c.frequency(),
                })
                .collect();

            let logical = cores.len();
            let physical = sys.physical_core_count().unwrap_or(logical);

            let total_swap = sys.total_swap() as f64;
            let used_swap = sys.used_swap() as f64;
            let swap_pct = if total_swap > 0.0 {
                ((used_swap / total_swap) * 100.0).round().clamp(0.0, 100.0) as u8
            } else {
                0
            };

            (
                brand,
                physical,
                logical,
                used_swap / 1_073_741_824.0,
                total_swap / 1_073_741_824.0,
                swap_pct,
                cores,
            )
        };

        let hostname = System::host_name().unwrap_or_else(|| "homelab".to_string());
        let os_name = System::long_os_version().unwrap_or_else(|| "Linux".to_string());
        let kernel_version = System::kernel_version().unwrap_or_else(|| "Unknown".to_string());
        let uptime_human = format_uptime(System::uptime());
        let load = System::load_average();

        let disks_list = Disks::new_with_refreshed_list();
        let disks: Vec<DiskUsage> = disks_list
            .iter()
            .filter(|d| d.total_space() > 0)
            .map(|d| {
                let total = d.total_space() as f64;
                let avail = d.available_space() as f64;
                let used = (total - avail).max(0.0);
                let pct = ((used / total) * 100.0).round().clamp(0.0, 100.0) as u8;
                DiskUsage {
                    name: d.name().to_string_lossy().to_string(),
                    mount_point: d.mount_point().to_string_lossy().to_string(),
                    fs_type: d.file_system().to_string_lossy().to_string(),
                    used_gb: used / 1_073_741_824.0,
                    free_gb: avail / 1_073_741_824.0,
                    total_gb: total / 1_073_741_824.0,
                    used_percent: pct,
                }
            })
            .collect();

        let components = Components::new_with_refreshed_list();
        let mut thermals: Vec<ThermalReading> = components
            .iter()
            .filter_map(|c| {
                let temp = c.temperature()?;
                if temp > 0.0 && temp < 150.0 {
                    Some(ThermalReading {
                        label: c.label().to_string(),
                        temp_c: temp,
                    })
                } else {
                    None
                }
            })
            .collect();
        thermals.truncate(8);

        let nets = Networks::new_with_refreshed_list();
        let mut networks: Vec<NetworkStat> = nets
            .iter()
            .filter(|(_, data)| data.total_received() > 0 || data.total_transmitted() > 0)
            .map(|(iface, data)| NetworkStat {
                interface: iface.clone(),
                rx_mb: data.total_received() as f64 / 1_048_576.0,
                tx_mb: data.total_transmitted() as f64 / 1_048_576.0,
            })
            .collect();
        networks.sort_by(|a, b| {
            (b.rx_mb + b.tx_mb)
                .partial_cmp(&(a.rx_mb + a.tx_mb))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        networks.truncate(6);

        FullTelemetry {
            summary,
            hostname,
            os_name,
            kernel_version,
            cpu_brand,
            physical_cores,
            logical_cores,
            uptime_human,
            load_1m: load.one,
            load_5m: load.five,
            load_15m: load.fifteen,
            swap_used_gb,
            swap_total_gb,
            swap_percent,
            cores,
            disks,
            thermals,
            networks,
            containers,
        }
    }
}

fn format_uptime(secs: u64) -> String {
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

/// Reads ThinkPad BAT0 charge level from Linux sysfs; gracefully returns None if absent.
fn read_thinkpad_battery() -> (Option<u8>, Option<String>) {
    let cap_path = "/sys/class/power_supply/BAT0/capacity";
    let status_path = "/sys/class/power_supply/BAT0/status";

    let cap = fs::read_to_string(cap_path)
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|v| v.min(100));

    let status = if cap.is_some() {
        fs::read_to_string(status_path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    (cap, status)
}
