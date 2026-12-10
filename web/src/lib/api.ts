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
