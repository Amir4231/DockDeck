export interface AuthMe {
  auth_enabled: boolean;
  authenticated: boolean;
  username: string;
  github_connected: boolean;
  github_username: string;
}

export interface HostTelemetry {
  machine_model: string;
  machine_os: string;
  machine_badge: string;
  cpu_percent: number;
  ram_used_gb: number;
  ram_total_gb: number;
  ram_percent: number;
  disk_free_gb: number;
  disk_total_gb: number;
  disk_used_percent: number;
  battery_percent: number | null;
  battery_status: string | null;
  docker_connected: boolean;
}

export interface RouteDisplay {
  subdomain: string;
  fqdn: string;
  url: string;
  container_service: string;
  internal_port: number;
}

export interface ProjectCardView {
  id: number;
  name: string;
  slug: string;
  compose_mode_label: string;
  github_repo_full: string;
  github_branch: string;
  framework: string;
  auto_deploy: boolean;
  primary_url: string | null;
  primary_host: string | null;
  extra_routes_count: number;
  routes: RouteDisplay[];
  container_status_label: string;
  container_status_class: string;
  container_filter_key: string;
  container_count: number;
  running_count: number;
  last_deploy_status_label: string;
  last_deploy_status_class: string;
  last_deploy_time: string;
  last_commit_sha: string;
  last_commit_message: string;
  is_deploying: boolean;
  build_mode: string;
  build_mode_label: string;
}

export interface HostContainerInfo {
  id: string;
  short_id: string;
  name: string;
  image: string;
  project_slug: string;
  state: string;
  status_text: string;
  is_running: boolean;
  is_managed: boolean;
  cpu_percent: number;
  mem_used_mb: number;
  mem_percent: number;
}

export interface AnomalyIncident {
  id: string;
  severity: string;
  severity_class: string;
  category: string;
  title: string;
  detail: string;
  action_label: string | null;
  action_href: string | null;
}

export interface ActivityView {
  id: number;
  project_slug: string;
  action_label: string;
  actor_label: string;
  summary: string;
  status_label: string;
  status_class: string;
  created_at: string;
}

export interface TrendChart {
  label: string;
  unit: string;
  polyline_points: string;
  area_points: string;
  current_val: string;
  avg_val: string;
  max_val: string;
  sample_count: number;
  stroke_color: string;
  fill_color: string;
}

export interface TelemetrySample {
  recorded_at: string;
  cpu_percent: number;
  ram_percent: number;
  disk_used_percent?: number;
  battery_percent?: number | null;
}

export interface OverviewResponse {
  telemetry: HostTelemetry;
  base_domain: string;
  projects: ProjectCardView[];
  total_projects: number;
  running_projects: number;
  managed_databases_count: number;
  host_total_containers: number;
  host_running_containers: number;
  host_warn_containers: number;
  host_health_percent: number;
  host_containers: HostContainerInfo[];
  peak_temp_c: number | null;
  cpu_sparkline: TrendChart;
  ram_sparkline: TrendChart;
  recent_samples: TelemetrySample[];
  anomalies: AnomalyIncident[];
  recent_events: ActivityView[];
}

export interface GitHubStatus {
  connected: boolean;
  username: string;
  avatar_url: string;
  oauth_configured: boolean;
  callback_url: string;
}

export interface GitHubRepo {
  id: number;
  name: string;
  full_name: string;
  private: boolean;
  default_branch: string;
  description: string | null;
  language: string | null;
  updated_at: string;
  html_url: string;
  owner_login: string;
}

export interface RepoInspection {
  owner: string;
  repo: string;
  branch: string;
  root_dir: string;
  suggested_slug: string;
  framework: string;
  framework_label: string;
  has_dockerfile: boolean;
  has_compose_yml: boolean;
  has_dockdeck_workflow: boolean;
  detected_port: number;
  env_example_keys: string[];
}

export interface DetectedSubApp {
  path: string;
  framework: string;
  framework_label: string;
  has_dockerfile: boolean;
  detected_port: number;
  package_manager: string;
}

export interface DropInspection {
  framework: string;
  framework_label: string;
  has_dockerfile: boolean;
  has_compose_yml: boolean;
  detected_port: number;
  env_example_keys: string[];
  package_manager: string;
  file_count: number;
  sub_apps?: DetectedSubApp[];
  top_level_entries?: string[];
}

export interface ProjectRecord {
  id: number;
  name: string;
  slug: string;
  repo_url: string;
  image_ref: string;
  compose_mode: string;
  custom_compose_yaml: string;
  memory_limit_mb: number | null;
  cpu_limit: string;
  auto_deploy: number;
  auto_deploy_interval_secs: number;
  github_owner: string;
  github_repo: string;
  github_branch: string;
  root_dir: string;
  framework: string;
  workflow_path: string;
  last_workflow_run_id: number;
  github_auto_wired: number;
  build_mode: string;
  created_at: string;
  updated_at: string;
}

export interface DeploymentView {
  id: number;
  image_tag: string;
  trigger_source: string;
  trigger_label: string;
  status: string;
  status_label: string;
  status_class: string;
  stage: string;
  commit_sha: string;
  commit_message: string;
  commit_author: string;
  github_run_id: number | null;
  github_run_url: string;
  started_at: string;
  finished_at: string;
  logs: string;
  build_mode: string;
  duration_ms: number | null;
  duration_label: string;
}

export interface ProjectDetailResponse {
  project: ProjectRecord;
  compose_mode_label: string;
  base_domain: string;
  routes: RouteDisplay[];
  container_status: string;
  container_status_label: string;
  container_status_class: string;
  container_count: number;
  running_count: number;
  containers: { id: string; short_id: string; name: string; is_running: boolean }[];
  is_deploying: boolean;
  active_deploy_id: number | null;
  compose_preview: string;
  deployments: DeploymentView[];
}

export interface EnvVarItem {
  id: number;
  key: string;
  masked_value: string;
  is_build_arg: boolean;
}

export interface ManagedDatabaseView {
  id: number;
  name: string;
  slug: string;
  engine: string;
  engine_label: string;
  version: string;
  container_name: string;
  db_name: string;
  db_user: string;
  internal_port: number;
  host_port: number | null;
  memory_limit_mb: number;
  status: string;
  status_label: string;
  status_class: string;
  live_running: boolean;
  default_env_key: string;
  created_at: string;
}

export interface DatabaseCredentials {
  slug: string;
  engine: string;
  container_name: string;
  db_name: string;
  db_user: string;
  password: string;
  internal_uri: string;
  external_uri: string | null;
  default_env_key: string;
}

export interface GlobalSettings {
  base_domain: string;
  registry_host: string;
  ghcr_username: string;
  ghcr_token_set: boolean;
  proxy_network: string;
  traefik_entrypoint: string;
  panel_tailscale_url: string;
  node_display_name: string;
  auth_enabled: boolean;
  auth_username: string;
  github_connected: boolean;
  github_username: string;
  github_avatar_url: string;
  github_oauth_configured: boolean;
  github_oauth_client_id: string;
  github_oauth_callback_url: string;
}

export interface SettingsResponse {
  settings: GlobalSettings;
  detected_model: string;
  bind_addr: string;
  apps_dir: string;
  network_exists: boolean;
}

export interface SystemCapabilities {
  is_linux: boolean;
  helper_installed: boolean;
  battery_present: boolean;
  battery_thresholds: boolean;
  conservation_mode: boolean;
  power_profiles: boolean;
  cpu_governor: boolean;
  turbo_boost: boolean;
  fan_control: boolean;
  backlight: boolean;
  rfkill: boolean;
  lid_policy: boolean;
  systemd: boolean;
  host_power: boolean;
}

export interface BatteryDetails {
  name: string;
  status: string;
  percent: number;
  ac_online: boolean | null;
  power_watts: number | null;
  voltage_volts: number | null;
  energy_now_wh: number | null;
  energy_full_wh: number | null;
  energy_design_wh: number | null;
  health_percent: number | null;
  cycle_count: number | null;
  time_remaining_label: string | null;
  manufacturer: string | null;
  model_name: string | null;
  technology: string | null;
  start_threshold: number | null;
  end_threshold: number | null;
  thresholds_supported: boolean;
  conservation_mode: boolean | null;
}

export interface BacklightInfo {
  device: string;
  percent: number;
  brightness: number;
  max_brightness: number;
}

export interface PowerProfileInfo {
  active: string | null;
  available: string[];
  source: string;
}

export interface CpuTuningInfo {
  governor: string | null;
  available_governors: string[];
  turbo_enabled: boolean | null;
  turbo_supported: boolean;
  min_mhz: number | null;
  cur_mhz: number | null;
  max_mhz: number | null;
}

export interface FanReading {
  label: string;
  rpm: number | null;
  level: string | null;
  controllable: boolean;
}

export interface ThermalReading {
  label: string;
  temp_c: number;
}

export interface RadioInfo {
  kind: "wifi" | "bluetooth" | string;
  label: string;
  soft_blocked: boolean;
  hard_blocked: boolean;
  active_default_route: boolean;
}

export interface PowerAutomationConfig {
  ac_loss_power_saver: boolean;
  ac_loss_disable_turbo: boolean;
  ac_restore_balanced: boolean;
  critical_battery_shutdown: boolean;
  critical_battery_percent: number;
}

export interface DockerDiskRow {
  kind: string;
  total_count: string;
  active: string;
  size: string;
  reclaimable: string;
}

export interface DockerDiskSummary {
  images_size: string;
  images_reclaimable: string;
  containers_size: string;
  containers_reclaimable: string;
  volumes_size: string;
  volumes_reclaimable: string;
  build_cache_size: string;
  build_cache_reclaimable: string;
  raw_rows: DockerDiskRow[];
}

export interface SystemOverview {
  platform: string;
  hostname: string;
  kernel: string;
  uptime_human: string;
  helper_installed: boolean;
  helper_error: string | null;
  install_command: string;
  capabilities: SystemCapabilities;
  battery: BatteryDetails | null;
  ac_online: boolean | null;
  lid_policy: string | null;
  backlight: BacklightInfo | null;
  power_profile: PowerProfileInfo;
  cpu_tuning: CpuTuningInfo;
  fans: FanReading[];
  thermals: ThermalReading[];
  radios: RadioInfo[];
  automation: PowerAutomationConfig;
  docker_disk: DockerDiskSummary | null;
}

export interface SystemOverviewResponse {
  overview: SystemOverview;
  battery_samples: TelemetrySample[];
}

export interface SystemActionResponse {
  ok: boolean;
  message: string;
  overview: SystemOverview;
}

export interface SystemServiceItem {
  unit: string;
  display_name: string;
  description: string;
  load_state: string;
  active_state: string;
  sub_state: string;
  is_protected: boolean;
  is_featured: boolean;
}

export interface HostProcessItem {
  pid: number;
  name: string;
  cpu_percent: number;
  memory_mb: number;
  status: string;
  cmd_preview: string;
  is_self: boolean;
}

export interface UpdateReleaseInfo {
  tag_name: string;
  version: string;
  name: string;
  body: string;
  html_url: string;
  published_at: string;
  binary_url: string | null;
  checksum_url: string | null;
  helper_url: string | null;
  doctor_url: string | null;
}

export interface UpdateStateFile {
  status: string;
  from_version: string;
  to_version: string;
  snapshot_id: string;
  message: string;
  updated_at: string;
  failure_tail: string | null;
}

export interface SnapshotManifest {
  snapshot_id: string;
  created_at: string;
  version: string;
  reason: string;
  binary_name: string;
  binary_size_bytes: number;
  binary_sha256: string;
  db_size_bytes: number;
  db_sha256: string;
  has_env: boolean;
  has_db: boolean;
}

export interface SelfDiagnostics {
  version: string;
  platform: string;
  db_integrity_ok: boolean;
  db_integrity_message: string;
  migrations_applied: number;
  latest_migration: string | null;
  data_dir: string;
  backups_count: number;
  backups_total_mb: number;
  helper_installed: boolean;
  doctor_installed: boolean;
}

export interface UpdateStatusResponse {
  current_version: string;
  repo: string;
  update_available: boolean;
  latest_release: UpdateReleaseInfo | null;
  check_error: string | null;
  checked_at: string;
  can_self_update: boolean;
  state: UpdateStateFile;
  last_log: string;
  snapshots: SnapshotManifest[];
  diagnostics: SelfDiagnostics;
}

export async function apiFetch<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, {
    credentials: "same-origin",
    headers: {
      "Content-Type": "application/json",
      ...(init?.headers ?? {}),
    },
    ...init,
  });

  if (!res.ok) {
    let msg = `Request failed (${res.status})`;
    try {
      const data = (await res.json()) as { error?: string };
      if (data?.error) msg = data.error;
    } catch {
      const txt = await res.text().catch(() => "");
      if (txt) msg = txt;
    }
    throw new Error(msg);
  }

  return res.json() as Promise<T>;
}

export interface StorageWatcherConfig {
  enabled: boolean;
  auto_stop_global_enabled: boolean;
  sample_interval_secs: number;
  deep_scan_interval_secs: number;
  default_emergency_stop_percent: number;
  default_burst_mb_per_min: number;
  flood_baseline_multiplier: number;
  flood_min_delta_mb: number;
  alert_cooldown_mins: number;
}

export interface StorageIncident {
  id: number;
  container_name: string;
  container_id: string;
  project_slug: string;
  rule_kind: string;
  severity: "warning" | "critical";
  status: "open" | "acknowledged" | "resolved";
  title: string;
  detail: string;
  total_bytes: number;
  limit_bytes: number;
  capacity_percent: number;
  growth_mb_per_min: number;
  baseline_mb_per_min: number;
  action_taken: string;
  webhook_status: string;
  last_notified_at: string | null;
  created_at: string;
  updated_at: string;
  resolved_at: string | null;
}

export interface ContainerStorageItem {
  container_id: string;
  container_name: string;
  project_slug: string;
  image: string;
  state: string;
  is_running: boolean;
  kind_label: string;
  writable_bytes: number;
  volumes_bytes: number;
  bind_mounts_bytes: number;
  log_bytes: number;
  total_bytes: number;
  limit_bytes: number;
  limit_is_custom: boolean;
  capacity_percent: number;
  growth_mb_per_min: number;
  baseline_mb_per_min: number;
  has_shared_mount: boolean;
  shared_with_protected: boolean;
  unreadable_bind_mounts: number;
  is_protected: boolean;
  protection_reason: string | null;
  protection_builtin: boolean;
  auto_stop_enabled: boolean;
  grace_until: string | null;
  warn_percent: number;
  critical_percent: number;
  emergency_stop_percent: number;
  burst_mb_per_min: number | null;
  open_incidents_count: number;
  status_tag: string;
}

export interface StorageOverviewResponse {
  host_total_bytes: number;
  host_used_bytes: number;
  host_free_bytes: number;
  host_used_percent: number;
  watcher_config: StorageWatcherConfig;
  docker_connected: boolean;
  helper_storage_supported: boolean;
  webhook_configured: boolean;
  webhook_enabled: boolean;
  last_scan_at: string | null;
  last_deep_scan_at: string | null;
  containers_watched: number;
  containers_protected: number;
  active_alerts_count: number;
  active_critical_count: number;
  auto_stopped_today: number;
  containers: ContainerStorageItem[];
  open_incidents: StorageIncident[];
}

export interface StorageSamplePoint {
  recorded_at: string;
  total_bytes: number;
  eligible_bytes: number;
}

export interface ContainerStorageDetail {
  container: ContainerStorageItem;
  history: StorageSamplePoint[];
  incidents: StorageIncident[];
}

export interface AlertSettingsResponse {
  webhook_enabled: boolean;
  webhook_url: string;
  webhook_secret_set: boolean;
  agent_token_configured: boolean;
  agent_token_prefix: string;
  agent_token_created_at: string;
  hermes_config_snippet: string;
  agent_api_guide: string;
}

export interface AgentTokenRotateResponse {
  raw_token: string;
  prefix: string;
  created_at: string;
}

export interface WebhookDeliveryResult {
  ok: boolean;
  status_code: number | null;
  message: string;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let val = bytes;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return `${val >= 100 || idx === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
}

export async function apiUpload<T>(
  url: string,
  body: Blob,
  extraHeaders?: Record<string, string>
): Promise<T> {
  const res = await fetch(url, {
    method: "POST",
    credentials: "same-origin",
    headers: {
      "Content-Type": "application/octet-stream",
      ...(extraHeaders ?? {}),
    },
    body,
  });

  if (!res.ok) {
    let msg = `Upload failed (${res.status})`;
    try {
      const data = (await res.json()) as { error?: string };
      if (data?.error) msg = data.error;
    } catch {
      const txt = await res.text().catch(() => "");
      if (txt) msg = txt;
    }
    throw new Error(msg);
  }

  return res.json() as Promise<T>;
}

export interface TrafficWatcherConfig {
  enabled: boolean;
  auto_ban_enabled: boolean;
  traefik_access_log_path: string;
  traefik_bans_file_path: string;
  default_ip_ban_threshold_per_min: number;
  default_ip_ban_429_threshold_per_min: number;
  default_ban_duration_mins: number;
  route_spike_multiplier: number;
  route_min_rpm_for_spike: number;
  error_spike_percent: number;
  error_spike_min_requests: number;
  net_rx_burst_mb_per_sec: number;
  alert_cooldown_mins: number;
}

export interface TrafficPolicy {
  id: number;
  project_slug: string;
  rate_limit_enabled: number;
  rate_limit_avg: number;
  rate_limit_burst: number;
  ip_ban_threshold_per_min: number | null;
  ip_ban_429_threshold_per_min: number | null;
  error_spike_percent: number | null;
  auto_ban_enabled: number;
  updated_at: string;
}

export interface IpBanItem {
  id: number;
  ip: string;
  reason: string;
  source: string;
  project_slug: string;
  status: string;
  requests_observed: number;
  expires_at: string | null;
  created_at: string;
  lifted_at: string | null;
}

export interface AllowlistItem {
  id: number;
  cidr_or_ip: string;
  note: string;
  created_at: string;
}

export interface TrafficIncident {
  id: number;
  project_slug: string;
  container_name: string;
  client_ip: string;
  rule_kind: string;
  severity: "warning" | "critical";
  status: "open" | "acknowledged" | "resolved";
  title: string;
  detail: string;
  metric_value: number;
  baseline_value: number;
  action_taken: string;
  webhook_status: string;
  last_notified_at: string | null;
  created_at: string;
  updated_at: string;
  resolved_at: string | null;
}

export interface LiveClientIpStat {
  ip: string;
  requests_60s: number;
  non_static_60s: number;
  errors_4xx: number;
  errors_5xx: number;
  rate_limited_429: number;
  bytes_sent: number;
  top_route: string;
  is_protected: boolean;
  is_banned: boolean;
}

export interface AppTrafficSummary {
  project_slug: string;
  name: string;
  compose_mode: string;
  requests_per_min: number;
  errors_4xx: number;
  errors_5xx: number;
  rate_limited_429: number;
  error_percent: number;
  rx_bytes_per_sec: number;
  tx_bytes_per_sec: number;
  policy: TrafficPolicy;
}

export interface TrafficOverviewResponse {
  config: TrafficWatcherConfig;
  traefik_entrypoint: string;
  access_log_present: boolean;
  bans_file_writable: boolean;
  live_rpm: number;
  active_bans_count: number;
  active_alerts_count: number;
  active_critical_count: number;
  peak_rx_bytes_per_sec: number;
  top_ips: LiveClientIpStat[];
  active_bans: IpBanItem[];
  apps: AppTrafficSummary[];
  allowlist: AllowlistItem[];
  open_incidents: TrafficIncident[];
  traefik_setup_snippet: string;
}

export interface TrafficSamplePoint {
  recorded_at: string;
  scope: string;
  kind: string;
  requests_per_min: number;
  errors_4xx: number;
  errors_5xx: number;
  rate_limited_429: number;
  rx_bytes_per_sec: number;
  tx_bytes_per_sec: number;
}

// ---------- Full-VPS Migration (/migrate) ----------

export interface MigrationInventoryItem {
  id: string;
  category: string;
  label: string;
  detail: string;
  size_bytes: number;
  locked: boolean;
  selected_by_default: boolean;
}

export interface MigrationStageStatus {
  id: string;
  label: string;
  status: "pending" | "running" | "done" | "failed" | "skipped" | string;
  detail: string;
}

export interface MigrationDnsStatus {
  mode: "keep" | "pending_nameservers" | "synced" | "manual_checklist" | "error" | string;
  domain: string;
  old_domain: string;
  dual_host: boolean;
  nameservers: string[];
  tunnel_id: string;
  host_mappings: [string, string][];
  updated_records: string[];
  message: string;
}

export interface MigrationStatusResponse {
  status:
    | "idle"
    | "running"
    | "completed"
    | "rolled_back"
    | "failed"
    | "manual_intervention_required"
    | string;
  job_id: string;
  target_host: string;
  started_at: string;
  updated_at: string;
  current_stage: string;
  past_downtime: boolean;
  standby_active: boolean;
  target_panel_url: string;
  tailscale_ip: string;
  tailscale_login_hint: string;
  stages: MigrationStageStatus[];
  log_tail: string;
  error: string | null;
  dns: MigrationDnsStatus | null;
  skipped_items: string[];
  changed_env_keys: string[];
  health_summary: string[];
}

export interface MigrationScanResponse {
  helper_ready: boolean;
  helper_install_command: string;
  current_domain: string;
  total_estimated_bytes: number;
  local_images_bytes: number;
  items: MigrationInventoryItem[];
  excluded_auto: string[];
  status: MigrationStatusResponse | null;
}

export interface MigrationPreflightRequest {
  target_host: string;
  ssh_port: number;
  ssh_user: string;
  ssh_password: string;
  required_bytes: number;
}

export interface MigrationPreflightResponse {
  ok: boolean;
  os_name: string;
  os_id: string;
  arch: string;
  cpu_cores: number;
  ram_total_mb: number;
  disk_free_bytes: number;
  required_bytes: number;
  docker_installed: boolean;
  dockdeck_exists: boolean;
  internet_ok: boolean;
  host_fingerprint: string;
  warnings: string[];
  error: string | null;
}

export interface MigrationStartRequest {
  target_host: string;
  ssh_port: number;
  ssh_user: string;
  ssh_password: string;
  selected_ids: string[];
  domain_mode: "keep" | "new";
  new_domain?: string;
  dual_host: boolean;
  rewrite_env_urls: boolean;
  cloudflare_token?: string;
  tailscale_auth_key?: string;
  overwrite_existing: boolean;
}

export interface MigrationSyncDnsRequest {
  new_domain: string;
  old_domain: string;
  dual_host: boolean;
  cloudflare_token: string;
  hostnames: string[];
}

export interface MigrationSyncDnsResponse {
  zone_status: "active" | "pending" | "error" | string;
  nameservers: string[];
  updated_records: string[];
  tunnel_updated: boolean;
  message: string;
}

export function scanMigration(): Promise<MigrationScanResponse> {
  return apiFetch<MigrationScanResponse>("/api/v1/migration/scan");
}

export function preflightMigration(
  req: MigrationPreflightRequest
): Promise<MigrationPreflightResponse> {
  return apiFetch<MigrationPreflightResponse>("/api/v1/migration/preflight", {
    method: "POST",
    body: JSON.stringify(req),
  });
}

export function startMigration(
  req: MigrationStartRequest
): Promise<MigrationStatusResponse> {
  return apiFetch<MigrationStatusResponse>("/api/v1/migration/start", {
    method: "POST",
    body: JSON.stringify(req),
  });
}

export function getMigrationStatus(): Promise<MigrationStatusResponse> {
  return apiFetch<MigrationStatusResponse>("/api/v1/migration/status");
}

export function cancelMigration(): Promise<MigrationStatusResponse> {
  return apiFetch<MigrationStatusResponse>("/api/v1/migration/cancel", {
    method: "POST",
  });
}

export function rollbackMigration(force = false): Promise<MigrationStatusResponse> {
  return apiFetch<MigrationStatusResponse>("/api/v1/migration/rollback", {
    method: "POST",
    body: JSON.stringify({ force }),
  });
}

export function syncMigrationDns(
  req: MigrationSyncDnsRequest
): Promise<MigrationSyncDnsResponse> {
  return apiFetch<MigrationSyncDnsResponse>("/api/v1/migration/sync-dns", {
    method: "POST",
    body: JSON.stringify(req),
  });
}

