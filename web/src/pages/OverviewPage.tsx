import { useCallback, useEffect, useMemo, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import {
  AlertTriangle,
  Box,
  Database,
  ExternalLink,
  GitBranch,
  Globe,
  Layers,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Square,
  TerminalSquare,
} from "lucide-react";
import { apiFetch, AuthMe, OverviewResponse } from "../lib/api";
import {
  Button,
  Frame,
  LedgerTag,
  ledgerVariantFromClass,
  useToast,
} from "../components/InkPrimitives";
import { ProgressMetricCard } from "../components/ProgressMetricCard";
import { OverviewPipelineCard } from "../components/DeployPipelineVisualizer";

function barFillClass(pct: number, fallbackColor: string): string {
  if (pct >= 90) return "bg-[var(--dd-crimson)]";
  if (pct >= 72) return "bg-[var(--dd-amber)]";
  return fallbackColor;
}

export function OverviewPage({
  auth = null,
  onRefreshShell,
}: {
  auth?: AuthMe | null;
  onRefreshShell: () => void;
}) {
  const navigate = useNavigate();
  const { pushToast } = useToast();
  const [data, setData] = useState<OverviewResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [q, setQ] = useState("");
  const [statusFilter, setStatusFilter] = useState("all");
  const [sortBy, setSortBy] = useState("name");
  const [busyKey, setBusyKey] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const params = new URLSearchParams();
      if (q.trim()) params.set("q", q.trim());
      if (statusFilter !== "all") params.set("status", statusFilter);
      if (sortBy !== "name") params.set("sort", sortBy);
      const res = await apiFetch<OverviewResponse>(`/api/v1/overview?${params.toString()}`);
      setData(res);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load overview", "error");
    } finally {
      setLoading(false);
    }
  }, [q, statusFilter, sortBy, pushToast]);

  useEffect(() => {
    load();
    const timer = setInterval(() => {
      if (!document.hidden) load();
    }, 6000);
    return () => clearInterval(timer);
  }, [load]);

  const handleProjectDeploy = async (slug: string) => {
    setBusyKey(`deploy:${slug}`);
    try {
      const res = await apiFetch<{ deployment_id: number }>(`/api/v1/projects/${slug}/deploy`, {
        method: "POST",
        body: JSON.stringify({}),
      });
      pushToast(`Deployment #${res.deployment_id} started for ${slug}`);
      navigate(`/projects/${slug}?deploy_id=${res.deployment_id}`);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Deploy failed", "error");
    } finally {
      setBusyKey(null);
    }
  };

  const handleContainerAction = async (id: string, action: "start" | "stop" | "restart") => {
    setBusyKey(`ctr:${id}:${action}`);
    try {
      const res = await apiFetch<{ message: string }>(`/api/v1/containers/${id}/${action}`, {
        method: "POST",
      });
      pushToast(res.message);
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Container action failed", "error");
    } finally {
      setBusyKey(null);
    }
  };

  const cpuSeries = useMemo(() => {
    if (!data) return [];
    const pts = (data.recent_samples ?? []).map((s) => ({
      value: s.cpu_percent,
      date: s.recorded_at,
    }));
    pts.push({ value: data.telemetry.cpu_percent, date: "Live" });
    return pts;
  }, [data]);

  const ramSeries = useMemo(() => {
    if (!data) return [];
    const pts = (data.recent_samples ?? []).map((s) => ({
      value: s.ram_percent,
      date: s.recorded_at,
    }));
    pts.push({ value: data.telemetry.ram_percent, date: "Live" });
    return pts;
  }, [data]);

  if (loading && !data) {
    return (
      <div className="space-y-4">
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <div className="h-56 surface-card animate-pulse" />
          <div className="h-56 surface-card animate-pulse" />
        </div>
        <div className="h-56 surface-card animate-pulse" />
      </div>
    );
  }

  if (!data) return null;

  return (
    <div className="space-y-6">
      {/* Quick Context Toolbar */}
      <div className="flex flex-col gap-2.5 sm:flex-row sm:items-center sm:justify-between">
        <div className="text-xs font-mono text-[var(--dd-muted)]">
          Wildcard Ingress:{" "}
          <span className="font-semibold text-[var(--dd-ink)]">*.{data.base_domain}</span>
          {" · "}
          <span>{data.telemetry.machine_os}</span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button onClick={load} size="sm">
            <RefreshCw size={13} />
            <span>Refresh</span>
          </Button>
          <Link to="/databases" className="nf-btn nf-btn-secondary nf-btn-sm">
            <Database size={13} />
            <span>Databases ({data.managed_databases_count})</span>
          </Link>
        </div>
      </div>

      {/* 2-Column Signature 21st.dev ProgressMetricCard Hero Telemetry */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        <ProgressMetricCard
          title="Host CPU Load"
          headline={`${data.telemetry.cpu_percent.toFixed(1)}%`}
          subtitle={
            data.peak_temp_c
              ? `Thermal peak ${data.peak_temp_c.toFixed(0)}°C · ${data.telemetry.machine_model}`
              : data.telemetry.machine_model
          }
          unit="%"
          accent="copper"
          data={cpuSeries}
          fallbackValue={data.telemetry.cpu_percent}
          deltaLabel="vs 1h window"
        />

        <ProgressMetricCard
          title="Host Memory"
          headline={`${data.telemetry.ram_used_gb.toFixed(1)} GB`}
          subtitle={`${data.telemetry.ram_percent}% of ${data.telemetry.ram_total_gb.toFixed(1)} GB · ${data.telemetry.disk_free_gb.toFixed(0)} GB disk free`}
          unit="%"
          accent="teal"
          data={ramSeries}
          fallbackValue={data.telemetry.ram_percent}
          deltaLabel="vs 1h window"
        />
      </div>

      {/* Compact Architectural Status Ledger Strip */}
      <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
        <div className="surface-card p-3.5 flex items-center justify-between gap-2 min-w-0">
          <div className="min-w-0">
            <div className="font-mono text-[10px] uppercase tracking-wider text-[var(--dd-muted)]">
              Apps Running
            </div>
            <div className="mt-0.5 text-lg font-semibold tabular-nums text-[var(--dd-ink)]">
              {data.running_projects}{" "}
              <span className="text-xs font-normal text-[var(--dd-muted)]">/ {data.total_projects}</span>
            </div>
          </div>
          <Layers size={16} className="text-[var(--dd-accent)] shrink-0" />
        </div>

        <div className="surface-card p-3.5 flex items-center justify-between gap-2 min-w-0">
          <div className="min-w-0">
            <div className="font-mono text-[10px] uppercase tracking-wider text-[var(--dd-muted)]">
              Databases
            </div>
            <div className="mt-0.5 text-lg font-semibold tabular-nums text-[var(--dd-ink)]">
              {data.managed_databases_count}{" "}
              <span className="text-xs font-normal text-[var(--dd-muted)]">managed</span>
            </div>
          </div>
          <Database size={16} className="text-[var(--dd-teal)] shrink-0" />
        </div>

        <div className="surface-card p-3.5 flex items-center justify-between gap-2 min-w-0">
          <div className="min-w-0">
            <div className="font-mono text-[10px] uppercase tracking-wider text-[var(--dd-muted)]">
              Host Containers
            </div>
            <div className="mt-0.5 text-lg font-semibold tabular-nums text-[var(--dd-ink)]">
              {data.host_running_containers}{" "}
              <span className="text-xs font-normal text-[var(--dd-muted)]">
                / {data.host_total_containers}
              </span>
            </div>
          </div>
          <Box size={16} className="text-[var(--dd-emerald)] shrink-0" />
        </div>

        <div className="surface-card p-3.5 flex items-center justify-between gap-2 min-w-0">
          <div className="min-w-0">
            <div className="font-mono text-[10px] uppercase tracking-wider text-[var(--dd-muted)]">
              Ingress Domain
            </div>
            <div className="mt-0.5 font-mono text-xs font-semibold text-[var(--dd-ink)] truncate">
              *.{data.base_domain}
            </div>
          </div>
          <Globe size={16} className="text-[var(--dd-accent-soft)] shrink-0" />
        </div>
      </div>

      {/* 21st.dev Live Delivery Pipeline Visualizer */}
      <OverviewPipelineCard
        baseDomain={data.base_domain}
        totalProjects={data.total_projects}
        runningProjects={data.running_projects}
        managedDatabasesCount={data.managed_databases_count}
        hostRunningContainers={data.host_running_containers}
        hostTotalContainers={data.host_total_containers}
        hostHealthPercent={data.host_health_percent}
        dockerConnected={data.telemetry.docker_connected}
        githubConnected={Boolean(auth?.github_connected)}
        githubUsername={auth?.github_username || ""}
        recentEvents={data.recent_events}
      />

      {/* Anomaly Banner (only when real anomalies exist) */}
      {data.anomalies.length > 0 && (
        <Frame topAccent="amber" className="p-4 sm:p-5 space-y-3">
          <div className="flex items-center gap-2 text-xs font-mono uppercase tracking-wider text-[var(--dd-amber)]">
            <AlertTriangle size={14} />
            <span>Active Host Anomalies ({data.anomalies.length})</span>
          </div>
          <div className="grid gap-2.5 sm:grid-cols-2">
            {data.anomalies.map((a) => (
              <div
                key={a.id}
                className="nf-card p-3 flex flex-col sm:flex-row sm:items-start justify-between gap-3 min-w-0"
              >
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <LedgerTag variant={ledgerVariantFromClass(a.severity_class)}>
                      {a.severity}
                    </LedgerTag>
                    <span className="text-xs font-semibold text-[var(--dd-ink)] break-words">
                      {a.title}
                    </span>
                  </div>
                  <p className="text-xs text-[var(--dd-muted)] leading-relaxed break-words">{a.detail}</p>
                </div>
                {a.action_href && a.action_label && (
                  <Link
                    to={a.action_href}
                    className="nf-btn nf-btn-secondary nf-btn-sm shrink-0 w-full sm:w-auto"
                  >
                    {a.action_label}
                  </Link>
                )}
              </div>
            ))}
          </div>
        </Frame>
      )}

      {/* Managed Projects Fleet */}
      <Frame className="p-4 sm:p-5 space-y-4">
        <div className="flex flex-col gap-3 md:flex-row md:items-center md:justify-between">
          <div>
            <h2 className="text-base font-semibold text-[var(--dd-ink)]">Deployed Applications</h2>
            <p className="text-xs text-[var(--dd-muted)]">
              Projects built via GitHub Actions or pulled from container registries.
            </p>
          </div>
          <div className="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
            <input
              type="text"
              value={q}
              onChange={(e) => setQ(e.target.value)}
              placeholder="Filter name, repo, domain..."
              className="nf-input w-full sm:w-52"
            />
            <select
              value={statusFilter}
              onChange={(e) => setStatusFilter(e.target.value)}
              aria-label="Filter by status"
            >
              <option value="all">All statuses</option>
              <option value="running">Running</option>
              <option value="degraded">Degraded</option>
              <option value="stopped">Stopped</option>
              <option value="not_deployed">Not deployed</option>
            </select>
            <select value={sortBy} onChange={(e) => setSortBy(e.target.value)} aria-label="Sort projects">
              <option value="name">Name (A-Z)</option>
              <option value="name_desc">Name (Z-A)</option>
              <option value="status">Health</option>
            </select>
          </div>
        </div>

        {data.projects.length === 0 ? (
          <div className="surface-well p-8 text-center space-y-3">
            <div className="text-sm font-semibold text-[var(--dd-ink)]">No projects deployed yet</div>
            <p className="text-xs text-[var(--dd-muted)] max-w-md mx-auto">
              Connect your GitHub account, select any repository, and deploy straight to a live{" "}
              <span className="font-mono text-[var(--dd-ink)]">*.{data.base_domain}</span> subdomain.
            </p>
            <div>
              <Link to="/new" className="nf-btn nf-btn-primary nf-btn-sm">
                <Plus size={13} />
                <span>Import GitHub Repository</span>
              </Link>
            </div>
          </div>
        ) : (
          <>
            {/* Desktop Table */}
            <div className="hidden md:block overflow-x-auto rounded-lg border border-[var(--dd-border)]">
              <table className="w-full text-left border-collapse">
                <thead>
                  <tr className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] font-mono text-[11px] uppercase tracking-wider text-[var(--dd-muted)]">
                    <th className="py-2.5 px-3.5 whitespace-nowrap w-[30%]">Project</th>
                    <th className="py-2.5 px-3.5 whitespace-nowrap">Domain</th>
                    <th className="py-2.5 px-3.5 whitespace-nowrap">Runtime</th>
                    <th className="py-2.5 px-3.5 whitespace-nowrap">Latest Deploy</th>
                    <th className="py-2.5 px-3.5 whitespace-nowrap text-right">Actions</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[var(--dd-border)]">
                  {data.projects.map((p) => (
                    <tr key={p.slug} className="hover:bg-[var(--dd-surface-hover)] transition-colors">
                      <td className="py-3 px-3.5">
                        <Link
                          to={`/projects/${p.slug}`}
                          className="text-sm font-semibold text-[var(--dd-ink)] hover:text-[var(--dd-accent)] block"
                        >
                          {p.name}
                        </Link>
                        <div className="mt-0.5 flex items-center gap-2 font-mono text-[11px] text-[var(--dd-muted)]">
                          <span>/{p.slug}</span>
                          {p.github_repo_full && (
                            <span className="inline-flex items-center gap-1 truncate max-w-[200px]">
                              <GitBranch size={11} />
                              {p.github_repo_full}
                            </span>
                          )}
                        </div>
                      </td>
                      <td className="py-3 px-3.5">
                        {p.primary_url && p.primary_host ? (
                          <a
                            href={p.primary_url}
                            target="_blank"
                            rel="noreferrer"
                            className="inline-flex items-center gap-1.5 font-mono text-xs text-[var(--dd-accent)] hover:underline"
                          >
                            <span>{p.primary_host}</span>
                            <ExternalLink size={11} />
                          </a>
                        ) : (
                          <span className="font-mono text-xs text-[var(--dd-faint)]">No domain</span>
                        )}
                        {p.extra_routes_count > 0 && (
                          <div className="font-mono text-[11px] text-[var(--dd-faint)]">
                            +{p.extra_routes_count} more route(s)
                          </div>
                        )}
                      </td>
                      <td className="py-3 px-3.5">
                        <LedgerTag variant={ledgerVariantFromClass(p.container_status_class)} dot>
                          {p.container_status_label}
                        </LedgerTag>
                        <div className="mt-1 font-mono text-[11px] tabular-nums text-[var(--dd-faint)]">
                          {p.running_count}/{p.container_count} containers
                        </div>
                      </td>
                      <td className="py-3 px-3.5">
                        <div className="flex items-center gap-2">
                          <LedgerTag variant={ledgerVariantFromClass(p.last_deploy_status_class)}>
                            {p.last_deploy_status_label}
                          </LedgerTag>
                          {p.last_commit_sha && (
                            <span className="font-mono text-[11px] text-[var(--dd-muted)]">
                              {p.last_commit_sha}
                            </span>
                          )}
                        </div>
                        <div className="mt-1 text-[11px] text-[var(--dd-faint)] truncate max-w-[220px]">
                          {p.last_commit_message || p.last_deploy_time}
                        </div>
                      </td>
                      <td className="py-3 px-3.5 text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1.5">
                          <Button
                            size="sm"
                            disabled={busyKey === `deploy:${p.slug}` || p.is_deploying}
                            onClick={() => handleProjectDeploy(p.slug)}
                          >
                            <RotateCw size={12} className={p.is_deploying ? "animate-spin" : ""} />
                            <span>{p.is_deploying ? "Deploying" : "Deploy"}</span>
                          </Button>
                          <Link to={`/projects/${p.slug}`} className="nf-btn nf-btn-secondary nf-btn-sm">
                            Manage
                          </Link>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            {/* Mobile 3-Tier Stacked Cards */}
            <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)]">
              {data.projects.map((p) => (
                <div key={p.slug} className="p-3.5 space-y-2.5">
                  <div className="flex items-start justify-between gap-2">
                    <Link to={`/projects/${p.slug}`} className="text-sm font-semibold text-[var(--dd-ink)] leading-snug">
                      {p.name}
                    </Link>
                    <LedgerTag variant={ledgerVariantFromClass(p.container_status_class)} dot className="shrink-0">
                      {p.container_status_label}
                    </LedgerTag>
                  </div>
                  <div className="flex items-center justify-between gap-2 font-mono text-xs text-[var(--dd-muted)]">
                    <span className="truncate">{p.primary_host || p.slug}</span>
                    <span className="tabular-nums shrink-0">{p.running_count}/{p.container_count}</span>
                  </div>
                  <div className="pt-2 border-t border-[var(--dd-border)] grid grid-cols-2 gap-2">
                    <Button
                      size="sm"
                      disabled={busyKey === `deploy:${p.slug}` || p.is_deploying}
                      onClick={() => handleProjectDeploy(p.slug)}
                    >
                      <RotateCw size={12} />
                      <span>{p.is_deploying ? "Deploying" : "Deploy"}</span>
                    </Button>
                    <Link to={`/projects/${p.slug}`} className="nf-btn nf-btn-secondary nf-btn-sm">
                      Open Console
                    </Link>
                  </div>
                </div>
              ))}
            </div>
          </>
        )}
      </Frame>

      {/* Host Containers Matrix (21st.dev Server Card inspired specs + utilization bars) */}
      <Frame className="p-4 sm:p-5 space-y-4">
        <div className="flex flex-col gap-1 sm:flex-row sm:items-center sm:justify-between">
          <div>
            <h2 className="text-base font-semibold text-[var(--dd-ink)]">All Host Containers</h2>
            <p className="text-xs text-[var(--dd-muted)]">
              Every Docker container running on this machine, including Traefik and managed databases.
            </p>
          </div>
          <span className="font-mono text-xs tabular-nums text-[var(--dd-muted)]">
            {data.host_running_containers} active / {data.host_total_containers} total
          </span>
        </div>

        {data.host_containers.length === 0 ? (
          <div className="surface-well p-5 text-xs text-[var(--dd-muted)]">
            {data.telemetry.docker_connected
              ? "No Docker containers found on this host."
              : "Docker daemon is offline or unreachable."}
          </div>
        ) : (
          <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
            {data.host_containers.map((c) => (
              <div key={c.id} className="nf-card p-3.5 space-y-3 min-w-0 flex flex-col justify-between">
                <div className="space-y-2 min-w-0">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono text-xs font-semibold text-[var(--dd-ink)] truncate">
                      {c.name}
                    </span>
                    <LedgerTag variant={c.is_running ? "emerald" : "slate"} dot>
                      {c.state}
                    </LedgerTag>
                  </div>
                  <div className="font-mono text-[11px] text-[var(--dd-muted)] truncate">{c.image}</div>

                  {/* Dual Threshold Micro-Meters */}
                  <div className="space-y-1.5 pt-1 font-mono text-[11px] tabular-nums text-[var(--dd-faint)]">
                    <div className="space-y-0.5">
                      <div className="flex justify-between">
                        <span>CPU</span>
                        <span className="text-[var(--dd-soft)]">{c.cpu_percent.toFixed(1)}%</span>
                      </div>
                      <div className="h-1 rounded-full bg-[var(--dd-well)] overflow-hidden">
                        <div
                          className={`h-full transition-all duration-300 ${barFillClass(c.cpu_percent, "bg-[var(--dd-accent)]")}`}
                          style={{ width: `${Math.min(100, c.cpu_percent)}%` }}
                        />
                      </div>
                    </div>
                    <div className="space-y-0.5">
                      <div className="flex justify-between">
                        <span>RAM</span>
                        <span className="text-[var(--dd-soft)]">{c.mem_used_mb.toFixed(0)} MB</span>
                      </div>
                      <div className="h-1 rounded-full bg-[var(--dd-well)] overflow-hidden">
                        <div
                          className={`h-full transition-all duration-300 ${barFillClass(c.mem_percent, "bg-[var(--dd-teal)]")}`}
                          style={{ width: `${Math.min(100, c.mem_percent)}%` }}
                        />
                      </div>
                    </div>
                  </div>
                </div>

                <div className="pt-2 border-t border-[var(--dd-border)] flex flex-wrap gap-1.5">
                  {!c.is_running ? (
                    <Button
                      variant="success"
                      size="sm"
                      disabled={busyKey === `ctr:${c.id}:start`}
                      onClick={() => handleContainerAction(c.id, "start")}
                    >
                      <Play size={11} />
                      <span>Start</span>
                    </Button>
                  ) : (
                    <>
                      <Button
                        variant="warning"
                        size="sm"
                        disabled={busyKey === `ctr:${c.id}:restart`}
                        onClick={() => handleContainerAction(c.id, "restart")}
                      >
                        <RotateCw size={11} />
                        <span>Restart</span>
                      </Button>
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={busyKey === `ctr:${c.id}:stop`}
                        onClick={() => handleContainerAction(c.id, "stop")}
                      >
                        <Square size={11} />
                        <span>Stop</span>
                      </Button>
                    </>
                  )}
                  {c.project_slug && c.is_managed && (
                    <Link
                      to={`/projects/${c.project_slug}?tab=terminal&cid=${c.id}`}
                      className="nf-btn nf-btn-secondary nf-btn-sm"
                    >
                      <TerminalSquare size={11} />
                      <span>Shell</span>
                    </Link>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
      </Frame>
    </div>
  );
}
