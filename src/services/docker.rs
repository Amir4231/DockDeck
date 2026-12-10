use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use bollard::Docker;
use bollard::container::{
    ListContainersOptions, LogOutput, LogsOptions, RestartContainerOptions, StartContainerOptions,
    StatsOptions, StopContainerOptions,
};
use bollard::exec::{CreateExecOptions, ResizeExecOptions, StartExecOptions, StartExecResults};
use futures_util::{Stream, StreamExt};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::models::ContainerHealth;
use crate::services::auto_deploy::normalize_tagged_image;
use crate::services::telemetry::ContainerComputeStat;

#[derive(Debug, Clone, Serialize)]
pub struct HostContainerInfo {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub image: String,
    pub project_slug: String,
    pub state: String,
    pub status_text: String,
    pub is_running: bool,
    pub is_managed: bool,
    pub cpu_percent: f64,
    pub mem_used_mb: f64,
    pub mem_percent: u8,
}

#[derive(Debug, Clone)]
pub struct ProjectContainerSummary {
    pub health: ContainerHealth,
    pub total: usize,
    pub running: usize,
    pub container_ids: Vec<(String, String)>, // (id, name)
}

#[derive(Clone)]
pub struct DockerService {
    client: Option<Docker>,
}

impl DockerService {
    pub fn new() -> Self {
        let client = Docker::connect_with_local_defaults().ok();
        Self { client }
    }

    pub async fn is_connected(&self) -> bool {
        let Some(ref client) = self.client else {
            return false;
        };
        client.ping().await.is_ok()
    }

    /// Fetches container status grouped by compose project slug in a single Docker API call.
    pub async fn project_summaries(&self) -> (bool, HashMap<String, ProjectContainerSummary>) {
        let Some(ref client) = self.client else {
            return (false, HashMap::new());
        };

        let opts = ListContainersOptions::<String> {
            all: true,
            ..Default::default()
        };

        let Ok(containers) = client.list_containers(Some(opts)).await else {
            return (false, HashMap::new());
        };

        let mut grouped: HashMap<String, (usize, usize, Vec<(String, String)>)> = HashMap::new();

        for c in containers {
            let labels = c.labels.unwrap_or_default();
            let slug = labels
                .get("dockdeck.project")
                .or_else(|| labels.get("com.docker.compose.project"))
                .cloned();

            let Some(slug) = slug else {
                continue;
            };

            let state = c.state.unwrap_or_default().to_ascii_lowercase();
            let is_running = state == "running";
            let id = c.id.unwrap_or_default();
            let name = c
                .names
                .and_then(|mut n| n.pop())
                .unwrap_or_else(|| id.chars().take(12).collect())
                .trim_start_matches('/')
                .to_string();

            let entry = grouped.entry(slug).or_insert((0, 0, Vec::new()));
            entry.0 += 1;
            if is_running {
                entry.1 += 1;
            }
            entry.2.push((id, name));
        }

        let summaries = grouped
            .into_iter()
            .map(|(slug, (total, running, ids))| {
                let health = if total == 0 {
                    ContainerHealth::NotDeployed
                } else if running == total {
                    ContainerHealth::Running
                } else if running > 0 {
                    ContainerHealth::Degraded
                } else {
                    ContainerHealth::Stopped
                };
                (
                    slug,
                    ProjectContainerSummary {
                        health,
                        total,
                        running,
                        container_ids: ids,
                    },
                )
            })
            .collect();

        (true, summaries)
    }

    pub async fn project_summary(&self, slug: &str) -> ProjectContainerSummary {
        let (connected, mut map) = self.project_summaries().await;
        if !connected {
            return ProjectContainerSummary {
                health: ContainerHealth::DockerOffline,
                total: 0,
                running: 0,
                container_ids: Vec::new(),
            };
        }
        map.remove(slug).unwrap_or(ProjectContainerSummary {
            health: ContainerHealth::NotDeployed,
            total: 0,
            running: 0,
            container_ids: Vec::new(),
        })
    }

    /// Streams live container logs via bollard for the primary (or specified) container of a project.
    pub async fn stream_logs(
        &self,
        slug: &str,
        container_id: Option<&str>,
    ) -> Result<std::pin::Pin<Box<dyn Stream<Item = String> + Send>>> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable on /var/run/docker.sock");
        };

        let target_id = if let Some(cid) = container_id {
            cid.to_string()
        } else {
            let summary = self.project_summary(slug).await;
            summary
                .container_ids
                .first()
                .map(|(id, _)| id.clone())
                .ok_or_else(|| {
                    anyhow::anyhow!("No containers found for project '{}'. Deploy it first.", slug)
                })?
        };

        let opts = LogsOptions::<String> {
            follow: true,
            stdout: true,
            stderr: true,
            tail: "200".to_string(),
            timestamps: true,
            ..Default::default()
        };

        let stream = client.logs(&target_id, Some(opts)).map(|item| match item {
            Ok(LogOutput::StdOut { message }) | Ok(LogOutput::Console { message }) => {
                String::from_utf8_lossy(&message)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string()
            }
            Ok(LogOutput::StdErr { message }) => {
                format!(
                    "[stderr] {}",
                    String::from_utf8_lossy(&message).trim_end_matches(&['\r', '\n'][..])
                )
            }
            Ok(LogOutput::StdIn { message }) => {
                String::from_utf8_lossy(&message)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string()
            }
            Err(e) => format!("[stream error] {}", e),
        });

        Ok(Box::pin(stream))
    }

    /// Authenticates Docker CLI with a container registry (e.g., ghcr.io, docker.io) using stdin.
    pub async fn registry_login(&self, registry: &str, username: &str, token: &str) -> Result<String> {
        let host = if registry.trim().is_empty() {
            "ghcr.io"
        } else {
            registry.trim()
        };
        let mut child = Command::new("docker")
            .args(["login", host, "-u", username, "--password-stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Failed to spawn `docker login`")?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(token.as_bytes())
                .await
                .context("Failed to write registry token to stdin")?;
            stdin.shutdown().await.ok();
        }

        let output = child.wait_with_output().await?;
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if !output.status.success() {
            bail!("docker login {} failed: {}", host, combined.trim());
        }
        Ok(combined)
    }

    #[allow(dead_code)]
    pub async fn ghcr_login(&self, username: &str, token: &str) -> Result<String> {
        self.registry_login("ghcr.io", username, token).await
    }

    pub async fn network_exists(&self, network_name: &str) -> bool {
        let Some(ref client) = self.client else {
            return false;
        };
        client.inspect_network::<String>(network_name, None).await.is_ok()
    }

    pub async fn create_network(&self, network_name: &str) -> Result<()> {
        let output = Command::new("docker")
            .args(["network", "create", network_name])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to execute `docker network create`")?;
        if !output.status.success() {
            bail!(
                "docker network create failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }

    /// Runs a `docker compose` subcommand in the project's directory and returns combined output.
    pub async fn run_compose(
        &self,
        project_dir: &Path,
        slug: &str,
        args: &[&str],
    ) -> Result<(bool, String)> {
        let mut cmd = Command::new("docker");
        cmd.arg("compose")
            .arg("-p")
            .arg(slug)
            .arg("-f")
            .arg("compose.yml")
            .args(args)
            .current_dir(project_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let output = cmd
            .output()
            .await
            .with_context(|| format!("Failed to execute `docker compose {}`", args.join(" ")))?;

        let mut text = String::new();
        if !output.stdout.is_empty() {
            text.push_str(&String::from_utf8_lossy(&output.stdout));
        }
        if !output.stderr.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&String::from_utf8_lossy(&output.stderr));
        }

        Ok((output.status.success(), text))
    }

    /// Runs a `docker compose` subcommand streaming stdout/stderr lines in real time.
    pub async fn run_compose_streaming<F>(
        &self,
        project_dir: &Path,
        slug: &str,
        args: &[&str],
        mut on_line: F,
    ) -> Result<(bool, String)>
    where
        F: FnMut(String) + Send,
    {
        let mut child = Command::new("docker")
            .arg("compose")
            .arg("-p")
            .arg(slug)
            .arg("-f")
            .arg("compose.yml")
            .args(args)
            .current_dir(project_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Failed to spawn `docker compose {}`", args.join(" ")))?;

        let stdout = child.stdout.take().context("Missing stdout pipe")?;
        let stderr = child.stderr.take().context("Missing stderr pipe")?;
        let mut out_lines = BufReader::new(stdout).lines();
        let mut err_lines = BufReader::new(stderr).lines();
        let mut out_done = false;
        let mut err_done = false;
        let mut combined = String::new();

        while !out_done || !err_done {
            tokio::select! {
                res = out_lines.next_line(), if !out_done => {
                    match res {
                        Ok(Some(line)) => {
                            combined.push_str(&line);
                            combined.push('\n');
                            on_line(line);
                        }
                        _ => out_done = true,
                    }
                }
                res = err_lines.next_line(), if !err_done => {
                    match res {
                        Ok(Some(line)) => {
                            combined.push_str(&line);
                            combined.push('\n');
                            on_line(line);
                        }
                        _ => err_done = true,
                    }
                }
            }
        }

        let status = child
            .wait()
            .await
            .context("Failed waiting for `docker compose`")?;
        Ok((status.success(), combined))
    }

    /// Creates and starts an interactive shell exec session inside a running container.
    pub async fn exec_terminal(
        &self,
        container_id: &str,
    ) -> Result<(String, StartExecResults)> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable on /var/run/docker.sock");
        };

        let create_opts = CreateExecOptions {
            attach_stdin: Some(true),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            tty: Some(true),
            cmd: Some(vec![
                "sh",
                "-c",
                "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi",
            ]),
            ..Default::default()
        };

        let created = client
            .create_exec(container_id, create_opts)
            .await
            .context("Failed to create Docker exec session")?;

        let start_opts = StartExecOptions {
            detach: false,
            tty: true,
            ..Default::default()
        };

        let started = client
            .start_exec(&created.id, Some(start_opts))
            .await
            .context("Failed to attach to Docker exec session")?;

        Ok((created.id, started))
    }

    pub async fn resize_exec(&self, exec_id: &str, cols: u16, rows: u16) -> Result<()> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable");
        };
        client
            .resize_exec(
                exec_id,
                ResizeExecOptions {
                    width: cols.max(20),
                    height: rows.max(5),
                },
            )
            .await
            .context("Failed to resize exec TTY")
    }

    pub async fn prune_dangling_images(&self) -> Result<String> {
        let output = Command::new("docker")
            .args(["image", "prune", "-f"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to execute `docker image prune -f`")?;

        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }

    /// Fetches the remote registry manifest for `image_ref` (defaulting to `:latest`)
    /// and returns a deterministic SHA-256 hex fingerprint of the manifest without pulling layers.
    pub async fn remote_manifest_fingerprint(&self, image_ref: &str) -> Result<String> {
        use sha2::{Digest, Sha256};

        let target = normalize_tagged_image(image_ref);
        let output = Command::new("docker")
            .args(["manifest", "inspect", &target])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .with_context(|| format!("Failed to execute `docker manifest inspect {}`", target))?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            bail!("manifest inspect failed for {}: {}", target, err.trim());
        }

        let mut hasher = Sha256::new();
        hasher.update(&output.stdout);
        Ok(hex::encode(hasher.finalize()))
    }

    /// Collects one-shot CPU % and Memory usage for all running Docker containers.
    pub async fn container_compute_stats(&self) -> (bool, Vec<ContainerComputeStat>) {
        let Some(ref client) = self.client else {
            return (false, Vec::new());
        };

        let opts = ListContainersOptions::<String> {
            all: false, // running only
            ..Default::default()
        };

        let Ok(containers) = client.list_containers(Some(opts)).await else {
            return (false, Vec::new());
        };

        let mut results = Vec::new();
        for c in containers {
            let Some(id) = c.id else { continue };
            let name = c
                .names
                .and_then(|mut n| n.pop())
                .unwrap_or_else(|| id.chars().take(12).collect())
                .trim_start_matches('/')
                .to_string();
            let labels = c.labels.unwrap_or_default();
            let project_slug = labels
                .get("dockdeck.project")
                .or_else(|| labels.get("com.docker.compose.project"))
                .cloned()
                .unwrap_or_else(|| "system".to_string());

            let stats_opts = StatsOptions {
                stream: false,
                one_shot: true,
            };

            if let Some(Ok(st)) = client.stats(&id, Some(stats_opts)).next().await {
                let cpu_delta = st
                    .cpu_stats
                    .cpu_usage
                    .total_usage
                    .saturating_sub(st.precpu_stats.cpu_usage.total_usage) as f64;
                let sys_delta = st
                    .cpu_stats
                    .system_cpu_usage
                    .unwrap_or(0)
                    .saturating_sub(st.precpu_stats.system_cpu_usage.unwrap_or(0)) as f64;
                let online_cpus = st.cpu_stats.online_cpus.unwrap_or(1).max(1) as f64;
                let cpu_percent = if sys_delta > 0.0 && cpu_delta > 0.0 {
                    (cpu_delta / sys_delta) * online_cpus * 100.0
                } else {
                    0.0
                };

                let mem_usage = st.memory_stats.usage.unwrap_or(0) as f64;
                let mem_limit = st.memory_stats.limit.unwrap_or(1).max(1) as f64;
                let mem_percent = ((mem_usage / mem_limit) * 100.0).round().clamp(0.0, 100.0) as u8;

                results.push(ContainerComputeStat {
                    name,
                    project_slug,
                    cpu_percent,
                    mem_used_mb: mem_usage / 1_048_576.0,
                    mem_limit_mb: mem_limit / 1_048_576.0,
                    mem_percent,
                });
            }
        }

        results.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        (true, results)
    }

    /// Lists ALL Docker containers on the host (managed by DockDeck + pre-existing/unmanaged),
    /// with live CPU/RAM stats for running containers so nothing on the ThinkPad is invisible.
    pub async fn list_all_host_containers(
        &self,
        managed_slugs: &HashSet<String>,
    ) -> (bool, Vec<HostContainerInfo>) {
        let Some(ref client) = self.client else {
            return (false, Vec::new());
        };

        let opts = ListContainersOptions::<String> {
            all: true,
            ..Default::default()
        };

        let Ok(containers) = client.list_containers(Some(opts)).await else {
            return (false, Vec::new());
        };

        let mut list = Vec::with_capacity(containers.len());
        for c in containers {
            let id = c.id.unwrap_or_default();
            let short_id: String = id.chars().take(12).collect();
            let name = c
                .names
                .and_then(|mut n| n.pop())
                .unwrap_or_else(|| short_id.clone())
                .trim_start_matches('/')
                .to_string();
            let image = c.image.unwrap_or_else(|| "unknown".to_string());
            let labels = c.labels.unwrap_or_default();
            let project_slug = labels
                .get("dockdeck.project")
                .or_else(|| labels.get("com.docker.compose.project"))
                .cloned()
                .unwrap_or_default();
            let state = c.state.unwrap_or_else(|| "unknown".to_string());
            let status_text = c.status.unwrap_or_else(|| state.clone());
            let is_running = state.eq_ignore_ascii_case("running");
            let is_managed = !project_slug.is_empty() && managed_slugs.contains(&project_slug);

            let (mut cpu_percent, mut mem_used_mb, mut mem_percent) = (0.0, 0.0, 0u8);
            if is_running && !id.is_empty() {
                let stats_opts = StatsOptions {
                    stream: false,
                    one_shot: true,
                };
                if let Some(Ok(st)) = client.stats(&id, Some(stats_opts)).next().await {
                    let cpu_delta = st
                        .cpu_stats
                        .cpu_usage
                        .total_usage
                        .saturating_sub(st.precpu_stats.cpu_usage.total_usage) as f64;
                    let sys_delta = st
                        .cpu_stats
                        .system_cpu_usage
                        .unwrap_or(0)
                        .saturating_sub(st.precpu_stats.system_cpu_usage.unwrap_or(0)) as f64;
                    let online_cpus = st.cpu_stats.online_cpus.unwrap_or(1).max(1) as f64;
                    if sys_delta > 0.0 && cpu_delta > 0.0 {
                        cpu_percent = (cpu_delta / sys_delta) * online_cpus * 100.0;
                    }
                    let mem_usage = st.memory_stats.usage.unwrap_or(0) as f64;
                    let mem_limit = st.memory_stats.limit.unwrap_or(1).max(1) as f64;
                    mem_used_mb = mem_usage / 1_048_576.0;
                    mem_percent = ((mem_usage / mem_limit) * 100.0).round().clamp(0.0, 100.0) as u8;
                }
            }

            list.push(HostContainerInfo {
                id,
                short_id,
                name,
                image,
                project_slug,
                state,
                status_text,
                is_running,
                is_managed,
                cpu_percent,
                mem_used_mb,
                mem_percent,
            });
        }

        list.sort_by(|a, b| {
            b.is_running
                .cmp(&a.is_running)
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });

        (true, list)
    }

    pub async fn start_container(&self, container_id: &str) -> Result<()> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable");
        };
        client
            .start_container(container_id, None::<StartContainerOptions<String>>)
            .await
            .context("Failed to start container")
    }

    pub async fn stop_container(&self, container_id: &str) -> Result<()> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable");
        };
        client
            .stop_container(container_id, Some(StopContainerOptions { t: 10 }))
            .await
            .context("Failed to stop container")
    }

    pub async fn restart_container(&self, container_id: &str) -> Result<()> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable");
        };
        client
            .restart_container(container_id, Some(RestartContainerOptions { t: 10 }))
            .await
            .context("Failed to restart container")
    }

    pub async fn stream_container_logs_by_id(
        &self,
        container_id: &str,
    ) -> Result<std::pin::Pin<Box<dyn Stream<Item = String> + Send>>> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable on /var/run/docker.sock");
        };

        let opts = LogsOptions::<String> {
            follow: true,
            stdout: true,
            stderr: true,
            tail: "200".to_string(),
            timestamps: true,
            ..Default::default()
        };

        let stream = client.logs(container_id, Some(opts)).map(|item| match item {
            Ok(LogOutput::StdOut { message }) | Ok(LogOutput::Console { message }) => {
                String::from_utf8_lossy(&message)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string()
            }
            Ok(LogOutput::StdErr { message }) => {
                format!(
                    "[stderr] {}",
                    String::from_utf8_lossy(&message).trim_end_matches(&['\r', '\n'][..])
                )
            }
            Ok(LogOutput::StdIn { message }) => {
                String::from_utf8_lossy(&message)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string()
            }
            Err(e) => format!("[stream error] {}", e),
        });

        Ok(Box::pin(stream))
    }
}
