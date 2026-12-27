use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use bollard::Docker;
use bollard::container::{
    ListContainersOptions, LogOutput, LogsOptions, RemoveContainerOptions,
    RestartContainerOptions, StartContainerOptions, StatsOptions, StopContainerOptions,
};
use bollard::exec::{CreateExecOptions, ResizeExecOptions, StartExecOptions, StartExecResults};
use futures_util::{Stream, StreamExt};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::models::ContainerHealth;
use crate::services::auto_deploy::normalize_tagged_image;
use crate::services::telemetry::ContainerComputeStat;

#[derive(Debug, Clone, Serialize)]
pub struct DockerDiskRow {
    pub kind: String,
    pub total_count: String,
    pub active: String,
    pub size: String,
    pub reclaimable: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct DockerDiskSummary {
    pub images_size: String,
    pub images_reclaimable: String,
    pub containers_size: String,
    pub containers_reclaimable: String,
    pub volumes_size: String,
    pub volumes_reclaimable: String,
    pub build_cache_size: String,
    pub build_cache_reclaimable: String,
    pub raw_rows: Vec<DockerDiskRow>,
}

pub fn parse_docker_df_lines(stdout: &str) -> DockerDiskSummary {
    let mut summary = DockerDiskSummary::default();
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let kind = v.get("Type").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let total_count = v
            .get("TotalCount")
            .and_then(|x| x.as_str())
            .unwrap_or("0")
            .to_string();
        let active = v
            .get("Active")
            .and_then(|x| x.as_str())
            .unwrap_or("0")
            .to_string();
        let size = v
            .get("Size")
            .and_then(|x| x.as_str())
            .unwrap_or("0B")
            .to_string();
        let reclaimable = v
            .get("Reclaimable")
            .and_then(|x| x.as_str())
            .unwrap_or("0B")
            .to_string();

        match kind.to_ascii_lowercase().as_str() {
            "images" => {
                summary.images_size = size.clone();
                summary.images_reclaimable = reclaimable.clone();
            }
            "containers" => {
                summary.containers_size = size.clone();
                summary.containers_reclaimable = reclaimable.clone();
            }
            "local volumes" | "volumes" => {
                summary.volumes_size = size.clone();
                summary.volumes_reclaimable = reclaimable.clone();
            }
            "build cache" => {
                summary.build_cache_size = size.clone();
                summary.build_cache_reclaimable = reclaimable.clone();
            }
            _ => {}
        }

        summary.raw_rows.push(DockerDiskRow {
            kind,
            total_count,
            active,
            size,
            reclaimable,
        });
    }
    summary
}

#[derive(Debug, Clone, Serialize)]
pub struct ContainerMountInfo {
    pub mount_type: String,
    pub name: String,
    pub source: String,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContainerStorageRaw {
    pub id: String,
    pub name: String,
    pub image: String,
    pub project_slug: String,
    pub state: String,
    pub is_running: bool,
    pub labels: HashMap<String, String>,
    pub writable_bytes: u64,
    pub log_path: Option<String>,
    pub mounts: Vec<ContainerMountInfo>,
}

fn parse_human_bytes(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() || s == "N/A" {
        return None;
    }
    let split_idx = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let num: f64 = s[..split_idx].trim().parse().ok()?;
    let unit = s[split_idx..].trim().to_ascii_lowercase();
    let mult = match unit.as_str() {
        "" | "b" => 1.0,
        "kb" => 1_000.0,
        "kib" => 1_024.0,
        "mb" => 1_000_000.0,
        "mib" => 1_048_576.0,
        "gb" => 1_000_000_000.0,
        "gib" => 1_073_741_824.0,
        "tb" => 1_000_000_000_000.0,
        "tib" => 1_099_511_627_776.0,
        _ => return None,
    };
    Some((num * mult).max(0.0).round() as u64)
}

pub fn parse_docker_volume_df_lines(stdout: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(arr) = v.get("Volumes").and_then(|x| x.as_array()) {
            for item in arr {
                if let (Some(name), Some(size_str)) = (
                    item.get("Name").and_then(|x| x.as_str()),
                    item.get("Size").and_then(|x| x.as_str()),
                ) {
                    if let Some(bytes) = parse_human_bytes(size_str) {
                        map.insert(name.to_string(), bytes);
                    }
                }
            }
        }
    }
    map
}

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
    docker_config_dir: PathBuf,
    login_cache: Arc<StdMutex<HashMap<String, (String, Instant)>>>,
}

impl DockerService {
    #[allow(dead_code)]
    pub fn new() -> Self {
        let dir = std::env::var("DOCKER_CONFIG")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".docker"));
        Self::with_config_dir(dir)
    }

    pub fn with_config_dir(docker_config_dir: PathBuf) -> Self {
        let client = Docker::connect_with_local_defaults().ok();
        Self {
            client,
            docker_config_dir,
            login_cache: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    /// Spawns `docker` with `DOCKER_CONFIG` pointed at a writable directory (e.g. `/srv/apps/.docker`)
    /// so `docker login` & `docker compose` never fail under systemd `ProtectHome=true`.
    fn docker_cmd(&self) -> Command {
        if let Err(err) = std::fs::create_dir_all(&self.docker_config_dir) {
            tracing::warn!(
                error = %err,
                path = %self.docker_config_dir.display(),
                "Failed to ensure DOCKER_CONFIG directory exists"
            );
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &self.docker_config_dir,
                    std::fs::Permissions::from_mode(0o700),
                );
            }
        }
        let mut cmd = Command::new("docker");
        cmd.env("DOCKER_CONFIG", &self.docker_config_dir);
        cmd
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

    /// Authenticates Docker CLI with a container registry (e.g., ghcr.io, docker.io) using stdin,
    /// caching successful logins for 30 minutes to eliminate redundant subprocess spawns on deploys.
    pub async fn registry_login(&self, registry: &str, username: &str, token: &str) -> Result<String> {
        let host = if registry.trim().is_empty() {
            "ghcr.io"
        } else {
            registry.trim()
        };

        let mut hasher = Sha256::new();
        hasher.update(username.as_bytes());
        hasher.update(b":");
        hasher.update(token.as_bytes());
        let cred_hash = hex::encode(hasher.finalize());

        {
            let guard = self.login_cache.lock().expect("login cache poisoned");
            if let Some((prev_hash, ts)) = guard.get(host) {
                if prev_hash == &cred_hash && ts.elapsed() < Duration::from_secs(30 * 60) {
                    return Ok(String::new());
                }
            }
        }

        let mut child = self
            .docker_cmd()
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

        {
            let mut guard = self.login_cache.lock().expect("login cache poisoned");
            guard.insert(host.to_string(), (cred_hash, Instant::now()));
        }

        Ok(combined)
    }

    pub async fn has_local_image(&self, image_with_tag: &str) -> bool {
        let Some(ref client) = self.client else {
            return false;
        };
        client.inspect_image(image_with_tag).await.is_ok()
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
        let output = self
            .docker_cmd()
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
        let compose_files = resolve_compose_files(project_dir);
        let mut cmd = self.docker_cmd();
        cmd.arg("compose").arg("-p").arg(slug);
        for file in compose_files {
            cmd.arg("-f").arg(file);
        }
        cmd.args(args)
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
    #[allow(dead_code)]
    pub async fn run_compose_streaming<F>(
        &self,
        project_dir: &Path,
        slug: &str,
        args: &[&str],
        on_line: F,
    ) -> Result<(bool, String)>
    where
        F: FnMut(String) + Send,
    {
        self.run_compose_streaming_cancellable(project_dir, slug, args, None, on_line)
            .await
    }

    /// Runs a `docker compose` subcommand streaming stdout/stderr lines with optional cancellation.
    pub async fn run_compose_streaming_cancellable<F>(
        &self,
        project_dir: &Path,
        slug: &str,
        args: &[&str],
        cancel: Option<&CancellationToken>,
        on_line: F,
    ) -> Result<(bool, String)>
    where
        F: FnMut(String) + Send,
    {
        let compose_files = resolve_compose_files(project_dir);
        self.run_compose_files_streaming_cancellable(
            project_dir,
            slug,
            &compose_files,
            args,
            cancel,
            on_line,
        )
        .await
    }

    /// Runs a `docker compose` subcommand with one or more `-f` compose files, streaming output.
    pub async fn run_compose_files_streaming_cancellable<F>(
        &self,
        project_dir: &Path,
        slug: &str,
        compose_files: &[&str],
        args: &[&str],
        cancel: Option<&CancellationToken>,
        mut on_line: F,
    ) -> Result<(bool, String)>
    where
        F: FnMut(String) + Send,
    {
        let mut cmd = self.docker_cmd();
        cmd.arg("compose").arg("-p").arg(slug);
        for file in compose_files {
            cmd.arg("-f").arg(file);
        }
        let mut child = cmd
            .args(args)
            .current_dir(project_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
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
                _ = async {
                    if let Some(tok) = cancel {
                        tok.cancelled().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    let _ = child.kill().await;
                    bail!("Deployment cancelled");
                }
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

    /// Runs an on-host BuildKit image build (`DOCKER_BUILDKIT=1 docker build --progress=plain`)
    /// with persistent local layer cache, live log streaming, and cancellation support.
    pub async fn run_docker_build_streaming<F>(
        &self,
        context_dir: &Path,
        dockerfile_path: &Path,
        tags: &[String],
        build_args: &[(String, String)],
        cancel: &CancellationToken,
        mut on_line: F,
    ) -> Result<(bool, String)>
    where
        F: FnMut(String) + Send,
    {
        let mut cmd = self.docker_cmd();
        cmd.env("DOCKER_BUILDKIT", "1")
            .arg("build")
            .arg("--progress=plain")
            .arg("-f")
            .arg(dockerfile_path);

        for tag in tags {
            cmd.arg("-t").arg(tag);
        }
        for (k, v) in build_args {
            cmd.arg("--build-arg").arg(format!("{}={}", k, v));
        }
        cmd.arg(context_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().context("Failed to spawn `docker build`")?;
        let stdout = child.stdout.take().context("Missing build stdout pipe")?;
        let stderr = child.stderr.take().context("Missing build stderr pipe")?;
        let mut out_lines = BufReader::new(stdout).lines();
        let mut err_lines = BufReader::new(stderr).lines();
        let mut out_done = false;
        let mut err_done = false;
        let mut combined = String::new();

        while !out_done || !err_done {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = child.kill().await;
                    bail!("Deployment cancelled");
                }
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
            .context("Failed waiting for `docker build`")?;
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
        let output = self
            .docker_cmd()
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

    pub async fn system_disk_usage(&self) -> Result<DockerDiskSummary> {
        let output = self
            .docker_cmd()
            .args(["system", "df", "--format", "{{json .}}"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to execute `docker system df`")?;

        if !output.status.success() {
            bail!(
                "docker system df failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }

        Ok(parse_docker_df_lines(&String::from_utf8_lossy(&output.stdout)))
    }

    pub async fn volume_sizes_map(&self) -> HashMap<String, u64> {
        let output = tokio::time::timeout(
            Duration::from_secs(12),
            self.docker_cmd()
                .args(["system", "df", "-v", "--format", "{{json .}}"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output(),
        )
        .await;
        match output {
            Ok(Ok(out)) if out.status.success() => {
                parse_docker_volume_df_lines(&String::from_utf8_lossy(&out.stdout))
            }
            _ => HashMap::new(),
        }
    }

    pub async fn inspect_container_basic(
        &self,
        name_or_id: &str,
    ) -> Result<(String, String, String, HashMap<String, String>)> {
        let client = self.client.as_ref().context("Docker client unavailable")?;
        let cleaned = name_or_id.trim().trim_start_matches('/');
        if cleaned.is_empty() {
            bail!("Container identifier cannot be empty");
        }
        let info = client
            .inspect_container(cleaned, None)
            .await
            .with_context(|| format!("Container '{}' not found", cleaned))?;
        let id = info.id.unwrap_or_else(|| cleaned.to_string());
        let name = info
            .name
            .unwrap_or_else(|| cleaned.to_string())
            .trim()
            .trim_start_matches('/')
            .to_string();
        let cfg = info.config.unwrap_or_default();
        let image = cfg.image.unwrap_or_default();
        let labels = cfg.labels.unwrap_or_default();
        Ok((id, name, image, labels))
    }

    pub async fn container_network_bytes(&self) -> Vec<(String, String, u64, u64)> {
        let Some(client) = self.client.as_ref() else {
            return Vec::new();
        };
        let Ok(containers) = client
            .list_containers(Some(ListContainersOptions::<String> {
                all: false,
                ..Default::default()
            }))
            .await
        else {
            return Vec::new();
        };

        let items: Vec<(String, String)> = containers
            .into_iter()
            .filter_map(|c| {
                let id = c.id?;
                let name = c
                    .names
                    .as_ref()
                    .and_then(|ns| ns.first())
                    .cloned()
                    .unwrap_or_else(|| id.chars().take(12).collect())
                    .trim()
                    .trim_start_matches('/')
                    .to_string();
                Some((name, id))
            })
            .collect();

        futures_util::stream::iter(items.into_iter().map(|(name, id)| {
            let cli = client.clone();
            async move {
                let mut stream = cli.stats(
                    &id,
                    Some(StatsOptions {
                        stream: false,
                        one_shot: true,
                    }),
                );
                let Ok(Some(Ok(stat))) =
                    tokio::time::timeout(Duration::from_secs(3), stream.next()).await
                else {
                    return None;
                };
                let mut rx: u64 = 0;
                let mut tx: u64 = 0;
                if let Some(nets) = stat.networks {
                    for iface in nets.values() {
                        rx = rx.saturating_add(iface.rx_bytes);
                        tx = tx.saturating_add(iface.tx_bytes);
                    }
                }
                Some((name, id, rx, tx))
            }
        }))
        .buffer_unordered(8)
        .filter_map(|res| async move { res })
        .collect()
        .await
    }

    pub async fn list_containers_with_sizes(&self) -> Result<Vec<ContainerStorageRaw>> {
        let client = self.client.as_ref().context("Docker client unavailable")?;
        let containers = client
            .list_containers(Some(ListContainersOptions::<String> {
                all: true,
                size: true,
                ..Default::default()
            }))
            .await
            .context("Failed to list Docker containers with sizes")?;

        let mut out = Vec::with_capacity(containers.len());
        for c in containers {
            let id = c.id.unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let raw_name = c
                .names
                .as_ref()
                .and_then(|ns| ns.first())
                .cloned()
                .unwrap_or_else(|| id.chars().take(12).collect());
            let name = raw_name.trim().trim_start_matches('/').to_string();
            let image = c.image.unwrap_or_default();
            let labels = c.labels.unwrap_or_default();
            let project_slug = labels
                .get("dockdeck.project")
                .or_else(|| labels.get("com.docker.compose.project"))
                .cloned()
                .unwrap_or_default();
            let state = c.state.unwrap_or_else(|| "unknown".to_string());
            let is_running = state.eq_ignore_ascii_case("running");
            let writable_bytes = c.size_rw.unwrap_or(0).max(0) as u64;

            let mut log_path = None;
            let mut mounts = Vec::new();
            if let Ok(inspected) = client.inspect_container(&id, None).await {
                log_path = inspected.log_path.filter(|p| !p.trim().is_empty());
                if let Some(ms) = inspected.mounts {
                    for m in ms {
                        let mount_type = m
                            .typ
                            .map(|t| format!("{:?}", t).to_ascii_lowercase())
                            .unwrap_or_else(|| "unknown".to_string());
                        mounts.push(ContainerMountInfo {
                            mount_type,
                            name: m.name.unwrap_or_default(),
                            source: m.source.unwrap_or_default(),
                            destination: m.destination.unwrap_or_default(),
                        });
                    }
                }
            } else if let Some(ms) = c.mounts {
                for m in ms {
                    let mount_type = m
                        .typ
                        .map(|t| format!("{:?}", t).to_ascii_lowercase())
                        .unwrap_or_else(|| "unknown".to_string());
                    mounts.push(ContainerMountInfo {
                        mount_type,
                        name: m.name.unwrap_or_default(),
                        source: m.source.unwrap_or_default(),
                        destination: m.destination.unwrap_or_default(),
                    });
                }
            }

            out.push(ContainerStorageRaw {
                id,
                name,
                image,
                project_slug,
                state,
                is_running,
                labels,
                writable_bytes,
                log_path,
                mounts,
            });
        }
        Ok(out)
    }

    /// Runs `docker system prune -f` (explicitly preserving named volumes) plus `docker builder prune -f`.
    pub async fn safe_system_prune(&self) -> Result<String> {
        let sys_out = self
            .docker_cmd()
            .args(["system", "prune", "-f"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to execute `docker system prune -f`")?;

        let bld_out = self
            .docker_cmd()
            .args(["builder", "prune", "-f"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .context("Failed to execute `docker builder prune -f`")?;

        let mut combined = String::new();
        combined.push_str(String::from_utf8_lossy(&sys_out.stdout).trim());
        let bld_txt = String::from_utf8_lossy(&bld_out.stdout);
        if !bld_txt.trim().is_empty() {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(bld_txt.trim());
        }
        if combined.is_empty() {
            combined = "Nothing reclaimable found.".to_string();
        }
        Ok(combined)
    }

    /// Fetches the remote registry manifest for `image_ref` (defaulting to `:latest`)
    /// and returns a deterministic SHA-256 hex fingerprint of the manifest without pulling layers.
    pub async fn remote_manifest_fingerprint(&self, image_ref: &str) -> Result<String> {
        use sha2::{Digest, Sha256};

        let target = normalize_tagged_image(image_ref);
        let output = self
            .docker_cmd()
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

    pub async fn remove_container_force(&self, container_id: &str) -> Result<()> {
        let Some(ref client) = self.client else {
            bail!("Docker daemon is not reachable");
        };
        client
            .remove_container(
                container_id,
                Some(RemoveContainerOptions {
                    force: true,
                    ..Default::default()
                }),
            )
            .await
            .context("Failed to remove container")
    }

    pub async fn tail_container_logs(&self, container_id: &str, lines: usize) -> Vec<String> {
        let Some(ref client) = self.client else {
            return Vec::new();
        };

        let opts = LogsOptions::<String> {
            follow: false,
            stdout: true,
            stderr: true,
            tail: lines.to_string(),
            timestamps: false,
            ..Default::default()
        };

        let mut stream = client.logs(container_id, Some(opts));
        let mut out = Vec::new();
        let deadline = tokio::time::sleep(Duration::from_secs(3));
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                _ = &mut deadline => break,
                item = stream.next() => {
                    match item {
                        Some(Ok(LogOutput::StdOut { message }))
                        | Some(Ok(LogOutput::Console { message }))
                        | Some(Ok(LogOutput::StdIn { message })) => {
                            let text = String::from_utf8_lossy(&message);
                            for line in text.lines() {
                                let trimmed = line.trim_end();
                                if !trimmed.is_empty() {
                                    out.push(trimmed.to_string());
                                }
                            }
                        }
                        Some(Ok(LogOutput::StdErr { message })) => {
                            let text = String::from_utf8_lossy(&message);
                            for line in text.lines() {
                                let trimmed = line.trim_end();
                                if !trimmed.is_empty() {
                                    out.push(format!("[stderr] {}", trimmed));
                                }
                            }
                        }
                        Some(Err(_)) | None => break,
                    }
                }
            }
        }

        out
    }

    /// Polls Bollard `inspect_container` until every container ID is running (and healthy if a
    /// Docker `HEALTHCHECK` is defined) and remains stable for a short 1.2s window.
    pub async fn wait_containers_ready(
        &self,
        container_ids: &[String],
        timeout: Duration,
    ) -> Result<()> {
        if container_ids.is_empty() {
            return Ok(());
        }
        let Some(ref client) = self.client else {
            return Ok(());
        };

        let deadline = Instant::now() + timeout;
        let mut stable_since: Option<Instant> = None;

        loop {
            let mut all_ready = true;
            for cid in container_ids {
                let info = client
                    .inspect_container(cid, None)
                    .await
                    .with_context(|| format!("Failed to inspect container {}", cid))?;

                let state = info.state.as_ref();
                let status = state
                    .and_then(|s| s.status.as_ref())
                    .map(|s| s.to_string().to_ascii_lowercase())
                    .unwrap_or_default();

                if status == "exited" || status == "dead" || status == "removing" {
                    let exit_code = state.and_then(|s| s.exit_code).unwrap_or(1);
                    bail!(
                        "Container {} exited prematurely during startup (exit code {})",
                        &cid[..12.min(cid.len())],
                        exit_code
                    );
                }

                let running = state.and_then(|s| s.running).unwrap_or(false);
                if !running {
                    all_ready = false;
                    break;
                }

                if let Some(health) = state.and_then(|s| s.health.as_ref()) {
                    let hstatus = health
                        .status
                        .as_ref()
                        .map(|h| h.to_string().to_ascii_lowercase())
                        .unwrap_or_default();
                    if hstatus == "unhealthy" {
                        let detail = format_last_health_log(health);
                        let short_id = &cid[..12.min(cid.len())];
                        if detail.is_empty() {
                            bail!("Container {} reported unhealthy status", short_id);
                        } else {
                            bail!(
                                "Container {} reported unhealthy status ({})",
                                short_id,
                                detail
                            );
                        }
                    }
                    if hstatus != "healthy" {
                        all_ready = false;
                        break;
                    }
                }
            }

            if all_ready {
                let since = stable_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(1200) {
                    return Ok(());
                }
            } else {
                stable_since = None;
            }

            if Instant::now() >= deadline {
                bail!("Timed out waiting for new container(s) to become ready");
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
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

fn resolve_compose_files(project_dir: &Path) -> Vec<&'static str> {
    let mut files = vec!["compose.yml"];
    if project_dir.join("compose.override.yml").is_file() {
        files.push("compose.override.yml");
    } else if project_dir.join("compose.override.yaml").is_file() {
        files.push("compose.override.yaml");
    }
    if project_dir.join("dockdeck.ratelimit.override.yml").is_file() {
        files.push("dockdeck.ratelimit.override.yml");
    }
    files
}

fn format_last_health_log(health: &bollard::models::Health) -> String {
    let Some(last) = health.log.as_ref().and_then(|entries| entries.last()) else {
        return String::new();
    };
    let exit_code = last.exit_code.unwrap_or(-1);
    let output = last
        .output
        .as_deref()
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    let mut clipped = output;
    if clipped.len() > 240 {
        clipped.truncate(240);
        clipped.push_str("...");
    }
    if clipped.is_empty() {
        format!("exit {}", exit_code)
    } else {
        format!("exit {}: {}", exit_code, clipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_compose_files_includes_override() {
        let dir = std::env::temp_dir().join(format!(
            "dockdeck-compose-override-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert_eq!(resolve_compose_files(&dir), vec!["compose.yml"]);

        std::fs::write(dir.join("compose.override.yml"), "services:\n").unwrap();
        assert_eq!(
            resolve_compose_files(&dir),
            vec!["compose.yml", "compose.override.yml"]
        );

        std::fs::write(dir.join("dockdeck.ratelimit.override.yml"), "services:\n").unwrap();
        assert_eq!(
            resolve_compose_files(&dir),
            vec!["compose.yml", "compose.override.yml", "dockdeck.ratelimit.override.yml"]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_format_last_health_log() {
        let health = bollard::models::Health {
            status: None,
            failing_streak: Some(3),
            log: Some(vec![bollard::models::HealthcheckResult {
                start: None,
                end: None,
                exit_code: Some(1),
                output: Some("curl: (7) Failed to connect to 127.0.0.1 port 8080\n".to_string()),
            }]),
        };
        assert_eq!(
            format_last_health_log(&health),
            "exit 1: curl: (7) Failed to connect to 127.0.0.1 port 8080"
        );
    }

    #[test]
    fn test_parse_docker_volume_df_lines() {
        let json = r#"{"Volumes":[{"Name":"vol_pg","Size":"1.5GB"},{"Name":"vol_logs","Size":"412MB"},{"Name":"vol_tiny","Size":"512B"},{"Name":"vol_gib","Size":"2GiB"}]}"#;
        let map = parse_docker_volume_df_lines(json);
        assert_eq!(map.get("vol_pg").copied(), Some(1_500_000_000));
        assert_eq!(map.get("vol_logs").copied(), Some(412_000_000));
        assert_eq!(map.get("vol_tiny").copied(), Some(512));
        assert_eq!(map.get("vol_gib").copied(), Some(2 * 1024 * 1024 * 1024));
    }

    #[test]
    fn test_docker_cmd_sets_and_creates_custom_config_dir() {
        let dir = std::env::temp_dir().join(format!(
            "dockdeck-docker-cfg-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let svc = DockerService::with_config_dir(dir.clone());
        assert_eq!(svc.docker_config_dir, dir);
        let cmd = svc.docker_cmd();
        assert!(dir.exists());
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        assert!(envs.iter().any(|(k, v)| *k == "DOCKER_CONFIG" && *v == Some(dir.as_os_str())));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
