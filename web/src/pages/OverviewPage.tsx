import { useCallback, useId, useEffect, useMemo, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import {
  AlertTriangle,
  ArrowUpRight,
  Database,
  GitBranch,
  LayoutGrid,
  List,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Search,
  Square,
  TerminalSquare,
} from "lucide-react";
import { apiFetch, AuthMe, OverviewResponse } from "../lib/api";
import {
  Button,
  Frame,
  LedgerTag,
  ledgerVariantFromClass,
  SlidingTabs,
  useToast,
} from "../components/InkPrimitives";
import { ProgressMetricCard } from "../components/ProgressMetricCard";

function MicroSparkline({
  values,
  stroke,
}: {
  values: number[];
  stroke: string;
}) {
  const gradId = useId().replace(/:/g, "");
  const pts = values.length > 1 ? values.slice(-24) : [0, values[0] ?? 0];
  const max = Math.max(100, ...pts);
  const w = 68;
  const h = 24;
  const coords = pts.map((v, i) => {
    const x = (i / Math.max(1, pts.length - 1)) * w;
    const y = h - 2 - (Math.max(0, v) / max) * (h - 5);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const polyline = coords.join(" ");
  const area = `0,${h} ${polyline} ${w},${h}`;

  return (
    <svg width={w} height={h} viewBox={`0 0 ${w} ${h}`} className="shrink-0 overflow-visible" aria-hidden="true">
      <defs>
        <linearGradient id={`ms-${gradId}`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={stroke} stopOpacity="0.22" />
          <stop offset="100%" stopColor={stroke} stopOpacity="0.0" />
        </linearGradient>
      </defs>
      <polygon points={area} fill={`url(#ms-${gradId})`} />
      <polyline
        points={polyline}
        fill="none"
        stroke={stroke}
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function barFillClass(pct: number, fallbackColor: string): string {
  if (pct >= 90) return "bg-[var(--dd-crimson)]";
  if (pct >= 72) return "bg-[var(--dd-amber)]";
  return fallbackColor;
}

function buildModeTagVariant(mode: string): "teal" | "cyan" | "slate" {
  if (mode === "local_buildkit") return "teal";
  if (mode === "upload") return "cyan";
  return "slate";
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
  const [fleetLayout, setFleetLayout] = useState<"table" | "grid">("table");
  const [chartMetric, setChartMetric] = useState<"cpu" | "ram">("cpu");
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
        <div className="h-24 surface-card animate-pulse" />
        <div className="h-64 surface-card animate-pulse" />
        <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
          <div className="lg:col-span-7 h-56 surface-card animate-pulse" />
          <div className="lg:col-span-5 h-56 surface-card animate-pulse" />
        </div>
      </div>
    );
  }

  if (!data) return null;

  return (
    <div className="space-y-6">
      {/* Band 1: Unified 4-Cell Hairline Telemetry Strip (compact above-the-fold status) */}
      <div className="surface-card overflow-hidden grid grid-cols-2 lg:grid-cols-4 divide-y lg:divide-y-0 lg:divide-x divide-[var(--dd-border)]">
        <div className="p-4 flex items-center justify-between gap-3 min-w-0">
          <div className="min-w-0 space-y-0.5">
            <div className="text-xs font-medium text-[var(--dd-muted)]">Live deployments</div>
            <div className="text-xl font-semibold tabular-nums text-[var(--dd-ink)]">
              {data.running_projects}
              <span className="text-xs font-normal text-[var(--dd-muted)]">
                {" "}
                / {data.total_projects}
              </span>
            </div>
            <div className="text-[11px] text-[var(--dd-faint)] truncate">
              {data.telemetry.machine_os}
            </div>
          </div>
          <span
            className={`h-2.5 w-2.5 rounded-[2px] shrink-0 ${
              data.running_projects > 0 ? "bg-[var(--dd-emerald)]" : "bg-[var(--dd-faint)]"
            }`}
          />
        </div>

        <div className="p-4 flex items-center justify-between gap-3 min-w-0">
          <div className="min-w-0 space-y-0.5">
            <div className="text-xs font-medium text-[var(--dd-muted)]">Host CPU</div>
            <div className="text-xl font-semibold tabular-nums text-[var(--dd-ink)]">
              {data.telemetry.cpu_percent.toFixed(1)}%
            </div>
            <div className="text-[11px] text-[var(--dd-faint)] truncate">
              {data.peak_temp_c
                ? `${data.peak_temp_c.toFixed(0)}°C thermal peak`
                : data.telemetry.machine_model}
            </div>
          </div>
          <MicroSparkline
            values={cpuSeries.map((p) => p.value)}
            stroke="var(--dd-accent)"
          />
        </div>

        <div className="p-4 flex items-center justify-between gap-3 min-w-0">
          <div className="min-w-0 space-y-0.5">
            <div className="text-xs font-medium text-[var(--dd-muted)]">Host memory</div>
            <div className="text-xl font-semibold tabular-nums text-[var(--dd-ink)]">
              {data.telemetry.ram_used_gb.toFixed(1)}{" "}
              <span className="text-xs font-normal text-[var(--dd-muted)]">GB</span>
            </div>
            <div className="text-[11px] text-[var(--dd-faint)] tabular-nums truncate">
              {data.telemetry.ram_percent}% used, {data.telemetry.disk_free_gb.toFixed(0)} GB disk free
            </div>
          </div>
          <MicroSparkline
            values={ramSeries.map((p) => p.value)}
            stroke="var(--dd-teal)"
          />
        </div>

        <div className="p-4 flex items-center justify-between gap-3 min-w-0">
          <div className="min-w-0 space-y-0.5">
            <div className="text-xs font-medium text-[var(--dd-muted)]">Ingress & data</div>
            <div className="font-mono text-xs font-semibold text-[var(--dd-ink)] truncate pt-1">
              *.{data.base_domain}
            </div>
            <div className="flex items-center gap-2 pt-0.5 text-[11px] text-[var(--dd-teal)]">
              <Database size={12} className="shrink-0" />
              <Link to="/databases" className="hover:underline truncate">
                {data.managed_databases_count} managed databases
              </Link>
            </div>
          </div>
          <Button onClick={load} size="sm" variant="secondary" title="Refresh telemetry">
            <RefreshCw size={13} />
          </Button>
        </div>
      </div>

      {/* Anomaly Banner (only when real anomalies exist) */}
      {data.anomalies.length > 0 && (
        <Frame topAccent="amber" className="p-4 space-y-3">
          <div className="flex items-center gap-2 text-xs font-semibold text-[var(--dd-amber)]">
            <AlertTriangle size={14} className="shrink-0" />
            <span>Active host alerts ({data.anomalies.length})</span>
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
                  <p className="text-xs text-[var(--dd-muted)] leading-relaxed break-words">
                    {a.detail}
                  </p>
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

      {/* Band 2: Primary Focal Stage — Deployments Fleet */}
      <Frame stageFrame className="p-4 sm:p-5 space-y-4">
        <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
          <div>
            <h2 className="text-base font-semibold text-[var(--dd-ink)]">
              Deployed applications
            </h2>
            <p className="text-xs text-[var(--dd-muted)]">
              Local BuildKit, Drag & Drop bundles, GitHub Actions, and prebuilt images routed via Traefik.
            </p>
          </div>
          <div className="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
            <div className="nf-input-group w-full sm:w-52">
              <Search size={13} className="shrink-0 text-[var(--dd-muted)]" />
              <input
                type="text"
                value={q}
                onChange={(e) => setQ(e.target.value)}
                placeholder="Filter name, repo, domain..."
                className="flex-1 min-w-0 bg-transparent text-xs text-[var(--dd-ink)] placeholder:text-[var(--dd-faint)] focus:outline-none"
              />
            </div>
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
            <select
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value)}
              aria-label="Sort projects"
            >
              <option value="name">Name (A-Z)</option>
              <option value="name_desc">Name (Z-A)</option>
              <option value="status">Health</option>
            </select>
            <div className="hidden md:inline-flex rounded-lg border border-[var(--dd-border-strong)] bg-[var(--dd-well)] p-0.5 shrink-0">
              <button
                type="button"
                onClick={() => setFleetLayout("table")}
                title="Table view"
                aria-label="Table view"
                className={`p-1.5 rounded-md cursor-pointer transition-colors ${
                  fleetLayout === "table"
                    ? "bg-[var(--dd-surface)] text-[var(--dd-ink)]"
                    : "text-[var(--dd-muted)] hover:text-[var(--dd-ink)]"
                }`}
              >
                <List size={13} />
              </button>
              <button
                type="button"
                onClick={() => setFleetLayout("grid")}
                title="Grid view"
                aria-label="Grid view"
                className={`p-1.5 rounded-md cursor-pointer transition-colors ${
                  fleetLayout === "grid"
                    ? "bg-[var(--dd-surface)] text-[var(--dd-ink)]"
                    : "text-[var(--dd-muted)] hover:text-[var(--dd-ink)]"
                }`}
              >
                <LayoutGrid size={13} />
              </button>
            </div>
          </div>
        </div>

        {data.projects.length === 0 ? (
          <div className="surface-well p-6 sm:p-8 flex flex-col sm:flex-row sm:items-center justify-between gap-4">
            <div className="space-y-1.5 max-w-lg">
              <div className="text-sm font-semibold text-[var(--dd-ink)]">
                Launch your first service on *.{data.base_domain}
              </div>
              <p className="text-xs text-[var(--dd-muted)] leading-relaxed">
                Drop a project folder, connect a GitHub repository for fast on-host BuildKit caching,
                or pull any container image with zero-downtime Traefik routing.
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-2 shrink-0">
              <Link to="/new" className="nf-btn nf-btn-primary nf-btn-sm">
                <Plus size={13} />
                <span>Deploy repository or folder</span>
              </Link>
            </div>
          </div>
        ) : (
          <>
            {fleetLayout === "table" ? (
              <div className="hidden md:block overflow-x-auto rounded-lg border border-[var(--dd-border)]">
                <table className="w-full text-left border-collapse">
                  <thead>
                    <tr className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-semibold text-[var(--dd-muted)]">
                      <th className="py-2.5 px-3.5 whitespace-nowrap w-[30%]">Project</th>
                      <th className="py-2.5 px-3.5 whitespace-nowrap">Domain</th>
                      <th className="py-2.5 px-3.5 whitespace-nowrap">Engine & Runtime</th>
                      <th className="py-2.5 px-3.5 whitespace-nowrap">Latest Deploy</th>
                      <th className="py-2.5 px-3.5 whitespace-nowrap text-right">Actions</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[var(--dd-border)]">
                    {data.projects.map((p) => (
                      <tr
                        key={p.slug}
                        className="hover:bg-[var(--dd-surface-hover)] transition-colors"
                      >
                        <td className="py-3 px-3.5">
                          <Link
                            to={`/projects/${p.slug}`}
                            className="text-sm font-semibold text-[var(--dd-ink)] hover:text-[var(--dd-accent)] block"
                          >
                            {p.name}
                          </Link>
                          <div className="mt-0.5 flex items-center gap-2.5 text-[11px] text-[var(--dd-muted)]">
                            <span className="font-mono">/{p.slug}</span>
                            {p.github_repo_full && (
                              <span className="inline-flex items-center gap-1 font-mono truncate max-w-[190px]">
                                <GitBranch size={11} className="shrink-0" />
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
                              className="inline-flex items-center gap-1 font-mono text-xs text-[var(--dd-ink)] hover:text-[var(--dd-accent)] hover:underline"
                            >
                              <span>{p.primary_host}</span>
                              <ArrowUpRight size={12} className="shrink-0 text-[var(--dd-muted)]" />
                            </a>
                          ) : (
                            <span className="text-xs text-[var(--dd-faint)]">No domain</span>
                          )}
                          {p.extra_routes_count > 0 && (
                            <div className="text-[11px] text-[var(--dd-faint)] tabular-nums">
                              +{p.extra_routes_count} more route(s)
                            </div>
                          )}
                        </td>
                        <td className="py-3 px-3.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <LedgerTag variant={ledgerVariantFromClass(p.container_status_class)} dot>
                              {p.container_status_label}
                            </LedgerTag>
                            <LedgerTag variant={buildModeTagVariant(p.build_mode)}>
                              {p.build_mode_label}
                            </LedgerTag>
                          </div>
                          <div className="mt-1 text-[11px] tabular-nums text-[var(--dd-faint)]">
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
                            {p.build_mode !== "upload" && (
                              <Button
                                size="sm"
                                disabled={busyKey === `deploy:${p.slug}` || p.is_deploying}
                                onClick={() => handleProjectDeploy(p.slug)}
                              >
                                <RotateCw
                                  size={12}
                                  className={p.is_deploying ? "animate-spin" : ""}
                                />
                                <span>{p.is_deploying ? "Deploying" : "Deploy"}</span>
                              </Button>
                            )}
                            <Link
                              to={`/projects/${p.slug}`}
                              className="nf-btn nf-btn-secondary nf-btn-sm"
                            >
                              Manage
                            </Link>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            ) : (
              <div className="hidden md:grid md:grid-cols-2 lg:grid-cols-3 gap-3">
                {data.projects.map((p) => (
                  <div
                    key={p.slug}
                    className="nf-card p-4 flex flex-col justify-between gap-3 min-w-0"
                  >
                    <div className="space-y-2 min-w-0">
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0">
                          <Link
                            to={`/projects/${p.slug}`}
                            className="text-sm font-semibold text-[var(--dd-ink)] hover:text-[var(--dd-accent)] truncate block"
                          >
                            {p.name}
                          </Link>
                          <div className="font-mono text-[11px] text-[var(--dd-muted)] truncate">
                            {p.primary_host || `/${p.slug}`}
                          </div>
                        </div>
                        <LedgerTag variant={ledgerVariantFromClass(p.container_status_class)} dot>
                          {p.container_status_label}
                        </LedgerTag>
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <LedgerTag variant={buildModeTagVariant(p.build_mode)}>
                          {p.build_mode_label}
                        </LedgerTag>
                        <LedgerTag variant={ledgerVariantFromClass(p.last_deploy_status_class)}>
                          {p.last_deploy_status_label}
                        </LedgerTag>
                      </div>
                      <p className="text-[11px] text-[var(--dd-faint)] truncate">
                        {p.last_commit_message || p.last_deploy_time}
                      </p>
                    </div>
                    <div className="pt-2.5 border-t border-[var(--dd-border)] flex items-center justify-between gap-2">
                      <span className="text-[11px] tabular-nums text-[var(--dd-muted)]">
                        {p.running_count}/{p.container_count} active
                      </span>
                      <div className="flex items-center gap-1.5">
                        {p.build_mode !== "upload" && (
                          <Button
                            size="sm"
                            disabled={busyKey === `deploy:${p.slug}` || p.is_deploying}
                            onClick={() => handleProjectDeploy(p.slug)}
                          >
                            <RotateCw size={12} className={p.is_deploying ? "animate-spin" : ""} />
                            <span>{p.is_deploying ? "Deploying" : "Deploy"}</span>
                          </Button>
                        )}
                        <Link
                          to={`/projects/${p.slug}`}
                          className="nf-btn nf-btn-secondary nf-btn-sm"
                        >
                          Open
                        </Link>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            )}

            {/* Mobile 3-Tier Stacked Cards */}
            <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)]">
              {data.projects.map((p) => (
                <div key={p.slug} className="p-3.5 space-y-2.5">
                  <div className="flex items-start justify-between gap-2">
                    <Link
                      to={`/projects/${p.slug}`}
                      className="text-sm font-semibold text-[var(--dd-ink)] leading-snug"
                    >
                      {p.name}
                    </Link>
                    <LedgerTag
                      variant={ledgerVariantFromClass(p.container_status_class)}
                      dot
                      className="shrink-0"
                    >
                      {p.container_status_label}
                    </LedgerTag>
                  </div>
                  <div className="flex items-center justify-between gap-2 text-xs text-[var(--dd-muted)]">
                    <span className="font-mono truncate">{p.primary_host || p.slug}</span>
                    <span className="tabular-nums shrink-0">
                      {p.running_count}/{p.container_count}
                    </span>
                  </div>
                  <div className="pt-2 border-t border-[var(--dd-border)] grid grid-cols-2 gap-2">
                    {p.build_mode !== "upload" ? (
                      <Button
                        size="sm"
                        disabled={busyKey === `deploy:${p.slug}` || p.is_deploying}
                        onClick={() => handleProjectDeploy(p.slug)}
                      >
                        <RotateCw size={12} />
                        <span>{p.is_deploying ? "Deploying" : "Deploy"}</span>
                      </Button>
                    ) : (
                      <Link
                        to={`/projects/${p.slug}`}
                        className="nf-btn nf-btn-secondary nf-btn-sm"
                      >
                        Drop Build
                      </Link>
                    )}
                    <Link
                      to={`/projects/${p.slug}`}
                      className="nf-btn nf-btn-secondary nf-btn-sm"
                    >
                      Open Console
                    </Link>
                  </div>
                </div>
              ))}
            </div>
          </>
        )}
      </Frame>

      {/* Band 3: Asymmetric 7fr / 5fr Operations Dock (Interactive Telemetry + Delivery Ledger) */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5 items-stretch">
        <div className="lg:col-span-7 space-y-2.5">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-semibold text-[var(--dd-ink)]">Node compute trend</h2>
            <SlidingTabs
              tabs={[
                { id: "cpu", label: "CPU Load" },
                { id: "ram", label: "Memory" },
              ]}
              active={chartMetric}
              onChange={(m) => setChartMetric(m)}
            />
          </div>
          {chartMetric === "cpu" ? (
            <ProgressMetricCard
              title="Host CPU Load"
              headline={`${data.telemetry.cpu_percent.toFixed(1)}%`}
              subtitle={data.telemetry.machine_model}
              unit="%"
              accent="vermilion"
              data={cpuSeries}
              fallbackValue={data.telemetry.cpu_percent}
              deltaLabel="vs 1h window"
            />
          ) : (
            <ProgressMetricCard
              title="Host Memory"
              headline={`${data.telemetry.ram_used_gb.toFixed(1)} GB`}
              subtitle={`${data.telemetry.ram_percent}% of ${data.telemetry.ram_total_gb.toFixed(1)} GB`}
              unit="%"
              accent="teal"
              data={ramSeries}
              fallbackValue={data.telemetry.ram_percent}
              deltaLabel="vs 1h window"
            />
          )}
        </div>

        <Frame className="lg:col-span-5 flex flex-col justify-between overflow-hidden">
          <div>
            <div className="px-4 py-3 border-b border-[var(--dd-border)] bg-[var(--dd-well)]/60 flex items-center justify-between gap-2">
              <h2 className="text-sm font-semibold text-[var(--dd-ink)]">Recent delivery ledger</h2>
              <Link
                to="/activity"
                className="text-xs font-medium text-[var(--dd-accent)] hover:underline"
              >
                Full log
              </Link>
            </div>
            {data.recent_events.length === 0 ? (
              <div className="p-6 text-xs text-[var(--dd-muted)]">
                No recent deployment events recorded yet. Trigger a build or drop a folder to see live history.
              </div>
            ) : (
              <div className="divide-y divide-[var(--dd-border)]">
                {data.recent_events.slice(0, 6).map((ev) => (
                  <div key={ev.id} className="px-4 py-2.5 space-y-1 hover:bg-[var(--dd-surface-hover)] transition-colors">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-2 min-w-0">
                        <LedgerTag variant={ledgerVariantFromClass(ev.status_class)}>
                          {ev.action_label}
                        </LedgerTag>
                        {ev.project_slug && (
                          <Link
                            to={`/projects/${ev.project_slug}`}
                            className="font-mono text-xs font-medium text-[var(--dd-ink)] hover:text-[var(--dd-accent)] truncate"
                          >
                            {ev.project_slug}
                          </Link>
                        )}
                      </div>
                      <span className="text-[11px] tabular-nums text-[var(--dd-faint)] shrink-0">
                        {ev.created_at}
                      </span>
                    </div>
                    <p className="text-xs text-[var(--dd-muted)] truncate">{ev.summary}</p>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="px-4 py-2.5 border-t border-[var(--dd-border)] bg-[var(--dd-well)]/50 flex items-center justify-between gap-2 text-xs text-[var(--dd-muted)]">
            <span>
              {auth?.github_connected
                ? `GitHub connected as @${auth.github_username}`
                : "GitHub not linked"}
            </span>
            <Link to="/telemetry" className="font-medium text-[var(--dd-ink)] hover:text-[var(--dd-accent)]">
              Detailed metrics
            </Link>
          </div>
        </Frame>
      </div>

      {/* Band 4: Host Containers Matrix */}
      <Frame className="p-4 sm:p-5 space-y-4">
        <div className="flex flex-col gap-1 sm:flex-row sm:items-center sm:justify-between">
          <div>
            <h2 className="text-base font-semibold text-[var(--dd-ink)]">All host containers</h2>
            <p className="text-xs text-[var(--dd-muted)]">
              Every Docker container running on this machine, including Traefik and managed databases.
            </p>
          </div>
          <span className="text-xs tabular-nums text-[var(--dd-muted)]">
            {data.host_running_containers} active / {data.host_total_containers} total
          </span>
        </div>

        {data.host_containers.length === 0 ? (
          <div className="surface-well p-5 text-xs text-[var(--dd-muted)]">
            {data.telemetry.docker_connected
              ? "No containers running on the Docker socket yet."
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

                  <div className="space-y-1.5 pt-1 text-[11px] tabular-nums text-[var(--dd-faint)]">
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
