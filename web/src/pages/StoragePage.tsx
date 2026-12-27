import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Play,
  RefreshCw,
  Search,
  Shield,
  SlidersHorizontal,
  Square,
  X,
} from "lucide-react";
import {
  apiFetch,
  ContainerStorageDetail,
  ContainerStorageItem,
  formatBytes,
  StorageIncident,
  StorageOverviewResponse,
  StorageSamplePoint,
  StorageWatcherConfig,
} from "../lib/api";
import { Button, Frame, LedgerTag, SlidingTabs, useToast } from "../components/InkPrimitives";

type FilterTab = "all" | "alerts" | "protected" | "autostop";

function formatActionLabel(action: string): string {
  switch (action) {
    case "auto_stopped":
      return "Auto-stopped";
    case "auto_stop_skipped_protected":
      return "Protected (Alert Only)";
    case "auto_stop_failed":
      return "Auto-stop failed";
    case "alert_only_grace_window":
      return "Grace window (Alert Only)";
    default:
      return "Alert only";
  }
}

function formatWebhookLabel(status: string): string {
  switch (status) {
    case "delivered":
      return "Hermes notified";
    case "failed":
      return "Webhook failed";
    case "disabled":
      return "Webhook off";
    default:
      return "Not sent";
  }
}

function formatRuleLabel(kind: string): string {
  switch (kind) {
    case "flood_anomaly":
      return "Flood Spike";
    case "capacity_emergency":
      return "Emergency Cap";
    case "capacity_critical":
      return "Critical Cap";
    default:
      return "Capacity Warning";
  }
}

function barColor(pct: number, warn: number, crit: number): string {
  if (pct >= crit) return "var(--dd-crimson)";
  if (pct >= warn) return "var(--dd-amber)";
  return "var(--dd-teal)";
}

function StorageSparkline({ points, limitBytes }: { points: StorageSamplePoint[]; limitBytes: number }) {
  const width = 480;
  const height = 112;
  const padTop = 28;
  const padBot = 16;
  const usableH = height - padTop - padBot;

  if (points.length === 0) {
    return (
      <div className="rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-4 text-xs text-[var(--dd-muted)]">
        No historical storage samples yet — they populate automatically every scan.
      </div>
    );
  }

  const maxVal = Math.max(
    limitBytes > 0 ? limitBytes : 0,
    ...points.map((p) => p.total_bytes),
    1
  );
  const peak = Math.max(...points.map((p) => p.total_bytes));
  const low = Math.min(...points.map((p) => p.total_bytes));
  const latest = points[points.length - 1].total_bytes;

  const coords = points.map((p, i) => {
    const x = points.length === 1 ? width / 2 : (i / (points.length - 1)) * width;
    const rawY = padTop + usableH * (1 - p.total_bytes / maxVal);
    const y = Math.min(Math.max(rawY, padTop), height - padBot);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const line = coords.length === 1 ? `0,${coords[0].split(",")[1]} ${width},${coords[0].split(",")[1]}` : coords.join(" ");
  const area = `0,${height - padBot} ${line} ${width},${height - padBot}`;

  return (
    <div className="rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] overflow-hidden">
      <div className="flex items-center justify-between px-3 py-2 border-b border-[var(--dd-border)] text-[11px] text-[var(--dd-muted)]">
        <span>24h Storage Trend</span>
        <span className="font-mono tabular-nums text-[var(--dd-ink)]">{formatBytes(latest)}</span>
      </div>
      <svg viewBox={`0 0 ${width} ${height}`} className="w-full h-28 block" preserveAspectRatio="none">
        <polygon points={area} fill="rgba(56, 189, 248, 0.14)" />
        <polyline points={line} fill="none" stroke="var(--dd-teal)" strokeWidth="2" strokeLinejoin="round" />
      </svg>
      <div className="flex items-center justify-between px-3 py-1.5 border-t border-[var(--dd-border)] bg-[var(--dd-surface)] text-[11px] font-mono tabular-nums text-[var(--dd-muted)]">
        <span>Low {formatBytes(low)}</span>
        <span>Peak {formatBytes(peak)}</span>
        <span>{points.length} samples</span>
      </div>
    </div>
  );
}

export function StoragePage({ onRefreshShell }: { onRefreshShell?: () => void }) {
  const { pushToast } = useToast();
  const [data, setData] = useState<StorageOverviewResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [scanning, setScanning] = useState(false);
  const [tab, setTab] = useState<FilterTab>("all");
  const [query, setQuery] = useState("");
  const [globalOpen, setGlobalOpen] = useState(false);
  const [cfgDraft, setCfgDraft] = useState<StorageWatcherConfig | null>(null);
  const [savingCfg, setSavingCfg] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);

  const [editing, setEditing] = useState<ContainerStorageItem | null>(null);
  const [detail, setDetail] = useState<ContainerStorageDetail | null>(null);
  const activeModalContainerRef = useRef<string | null>(null);
  const [limitGb, setLimitGb] = useState("");
  const [warnPct, setWarnPct] = useState("80");
  const [critPct, setCritPct] = useState("90");
  const [emergPct, setEmergPct] = useState("95");
  const [burstMb, setBurstMb] = useState("");
  const [isProtDraft, setIsProtDraft] = useState(false);
  const [autoStopDraft, setAutoStopDraft] = useState(true);
  const [savingPolicy, setSavingPolicy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await apiFetch<StorageOverviewResponse>("/api/v1/storage");
      setData(res);
      setCfgDraft((prev) => prev ?? res.watcher_config);
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to load storage status", "error");
    } finally {
      setLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    load();
    const timer = window.setInterval(load, 20000);
    return () => clearInterval(timer);
  }, [load]);

  const handleScanNow = async () => {
    setScanning(true);
    try {
      const res = await apiFetch<StorageOverviewResponse>("/api/v1/storage/scan", { method: "POST" });
      setData(res);
      onRefreshShell?.();
      pushToast("Storage scan completed");
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Scan failed", "error");
    } finally {
      setScanning(false);
    }
  };

  const handleIncidentAction = async (inc: StorageIncident, action: "acknowledge" | "resolve") => {
    try {
      await apiFetch(`/api/v1/storage/incidents/${inc.id}/${action}`, { method: "POST" });
      pushToast(action === "acknowledge" ? "Incident acknowledged" : "Incident resolved");
      await load();
      onRefreshShell?.();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to update incident", "error");
    }
  };

  const handleContainerLifecycle = async (item: ContainerStorageItem, action: "start" | "stop" | "restart") => {
    setBusyId(`${item.container_id}:${action}`);
    try {
      await apiFetch(`/api/v1/containers/${item.container_id}/${action}`, { method: "POST" });
      pushToast(`${action === "start" ? "Started" : action === "stop" ? "Stopped" : "Restarted"} ${item.container_name}`);
      await load();
      onRefreshShell?.();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : `Failed to ${action} container`, "error");
    } finally {
      setBusyId(null);
    }
  };

  const openPolicyModal = async (item: ContainerStorageItem) => {
    activeModalContainerRef.current = item.container_name;
    setEditing(item);
    setDetail(null);
    setLimitGb(item.limit_is_custom ? (item.limit_bytes / 1_073_741_824).toFixed(1) : "");
    setWarnPct(String(item.warn_percent));
    setCritPct(String(item.critical_percent));
    setEmergPct(String(item.emergency_stop_percent));
    setBurstMb(item.burst_mb_per_min ? String(item.burst_mb_per_min) : "");
    setIsProtDraft(item.is_protected);
    setAutoStopDraft(item.auto_stop_enabled);

    try {
      const det = await apiFetch<ContainerStorageDetail>(
        `/api/v1/storage/containers/${encodeURIComponent(item.container_name)}/history?hours=24`
      );
      if (activeModalContainerRef.current === item.container_name) {
        setDetail(det);
      }
    } catch {
      // leave history empty gracefully
    }
  };

  const handleSavePolicy = async () => {
    if (!editing) return;
    setSavingPolicy(true);
    try {
      const parsedGb = parseFloat(limitGb);
      const limitBytes = limitGb.trim() === "" || Number.isNaN(parsedGb) || parsedGb <= 0 ? 0 : Math.round(parsedGb * 1_073_741_824);
      const parsedBurst = parseInt(burstMb, 10);
      await apiFetch(`/api/v1/storage/policies/${encodeURIComponent(editing.container_name)}`, {
        method: "PUT",
        body: JSON.stringify({
          project_slug: editing.project_slug,
          limit_bytes: limitBytes,
          warn_percent: parseInt(warnPct, 10) || 80,
          critical_percent: parseInt(critPct, 10) || 90,
          emergency_stop_percent: parseInt(emergPct, 10) || 95,
          burst_mb_per_min: burstMb.trim() === "" || Number.isNaN(parsedBurst) || parsedBurst <= 0 ? 0 : parsedBurst,
          is_protected: editing.protection_builtin ? true : isProtDraft,
          auto_stop_enabled: autoStopDraft,
        }),
      });
      pushToast(`Saved storage policy for ${editing.container_name}`);
      setEditing(null);
      await load();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to save policy", "error");
    } finally {
      setSavingPolicy(false);
    }
  };

  const handleSaveGlobalConfig = async () => {
    if (!cfgDraft) return;
    setSavingCfg(true);
    try {
      const saved = await apiFetch<StorageWatcherConfig>("/api/v1/storage/config", {
        method: "PUT",
        body: JSON.stringify(cfgDraft),
      });
      setCfgDraft(saved);
      pushToast("Saved global Storage Watcher settings");
      await load();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to save settings", "error");
    } finally {
      setSavingCfg(false);
    }
  };

  const filtered = useMemo(() => {
    const list = data?.containers ?? [];
    const q = query.trim().toLowerCase();
    return list.filter((c) => {
      if (tab === "alerts" && c.open_incidents_count === 0 && c.capacity_percent < c.warn_percent) return false;
      if (tab === "protected" && !c.is_protected) return false;
      if (tab === "autostop" && (c.is_protected || !c.auto_stop_enabled || !data?.watcher_config.auto_stop_global_enabled)) return false;
      if (!q) return true;
      return (
        c.container_name.toLowerCase().includes(q) ||
        c.project_slug.toLowerCase().includes(q) ||
        c.kind_label.toLowerCase().includes(q)
      );
    });
  }, [data, tab, query]);

  if (loading && !data) {
    return (
      <div className="p-6 font-mono text-xs text-[var(--dd-muted)]">
        LOADING STORAGE WATCHER...
      </div>
    );
  }

  return (
    <div className="space-y-5">
      {/* Page Action Header */}
      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
        <div>
          <h1 className="text-lg sm:text-xl font-semibold tracking-tight text-[var(--dd-ink)]">
            Storage Watcher
          </h1>
          <p className="text-xs text-[var(--dd-muted)] mt-0.5">
            Tracks per-container writable layers, volumes, bind mounts, and logs with automatic flood protection.
          </p>
        </div>
        <div className="flex items-center gap-2 flex-wrap">
          <LedgerTag variant={data?.watcher_config.enabled ? "emerald" : "slate"}>
            {data?.watcher_config.enabled
              ? `Active · ${data.watcher_config.sample_interval_secs}s`
              : "Paused"}
          </LedgerTag>
          <span className="hidden md:inline-flex">
            <LedgerTag variant={data?.webhook_configured && data?.webhook_enabled ? "teal" : "amber"}>
              {data?.webhook_configured && data?.webhook_enabled ? "Hermes Hook On" : "Hermes Hook Off"}
            </LedgerTag>
          </span>
          <Button variant="primary" size="sm" onClick={handleScanNow} disabled={scanning}>
            <RefreshCw size={13} className={`shrink-0 ${scanning ? "animate-spin" : ""}`} />
            <span>{scanning ? "Scanning..." : "Scan Now"}</span>
          </Button>
        </div>
      </div>

      {/* Onboarding / Helper Notices */}
      {data && (!data.webhook_configured || !data.webhook_enabled) && (
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 rounded-lg border border-[var(--dd-border)] border-l-[3px] border-l-[var(--dd-amber)] bg-[var(--dd-surface)] px-4 py-3 text-xs">
          <div className="flex items-start gap-2.5 min-w-0">
            <AlertTriangle size={15} className="text-[var(--dd-amber)] shrink-0 mt-0.5" />
            <div className="min-w-0">
              <div className="font-semibold text-[var(--dd-ink)]">
                Auto-stop is active — wire up Hermes Agent / Telegram alerts
              </div>
              <div className="text-[var(--dd-muted)] mt-0.5">
                Local flood protection is already protecting non-protected containers. Add your Hermes webhook URL in Settings to get Telegram notifications.
              </div>
            </div>
          </div>
          <Link to="/settings" className="nf-btn nf-btn-secondary nf-btn-sm shrink-0 justify-center">
            Configure Alerts
          </Link>
        </div>
      )}

      {data && !data.helper_storage_supported && data.docker_connected && (
        <div className="flex items-start gap-2.5 rounded-lg border border-[var(--dd-border)] border-l-[3px] border-l-[var(--dd-teal)] bg-[var(--dd-surface)] px-4 py-2.5 text-xs text-[var(--dd-muted)]">
          <Shield size={14} className="text-[var(--dd-teal)] shrink-0 mt-0.5" />
          <span>
            Root size helper unavailable for protected logs or <code className="font-mono">/srv/apps/</code> bind mounts — using Docker layer and named volume sizes. Update <code className="font-mono">dockdeck-sysctl-helper</code> on your Linux host for full visibility.
          </span>
        </div>
      )}

      {/* KPI Strip */}
      <Frame stageFrame className="p-4">
        <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-teal)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Host Disk Used</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {(data?.host_used_percent ?? 0).toFixed(1)}%
            </div>
            <div className="text-[11px] font-mono tabular-nums text-[var(--dd-muted)] mt-0.5">
              {formatBytes(data?.host_used_bytes ?? 0)} / {formatBytes(data?.host_total_bytes ?? 0)}
            </div>
          </div>
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-amber)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Containers Watched</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {data?.containers_watched ?? 0}
            </div>
            <div className="text-[11px] tabular-nums text-[var(--dd-muted)] mt-0.5">
              {data?.containers_protected ?? 0} protected · {(data?.containers_watched ?? 0) - (data?.containers_protected ?? 0)} guarded
            </div>
          </div>
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-accent)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Active Flood &amp; Cap Alerts</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {data?.active_alerts_count ?? 0}
            </div>
            <div className="text-[11px] tabular-nums text-[var(--dd-muted)] mt-0.5">
              {data?.active_critical_count ?? 0} critical open
            </div>
          </div>
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-emerald)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Auto-Stopped (24h)</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {data?.auto_stopped_today ?? 0}
            </div>
            <div className="text-[11px] text-[var(--dd-muted)] mt-0.5">
              {data?.watcher_config.auto_stop_global_enabled ? "Guard enabled" : "Alert-only mode"}
            </div>
          </div>
        </div>
      </Frame>

      {/* Active Incidents */}
      {data && data.open_incidents.length > 0 && (
        <div className="space-y-2.5">
          {data.open_incidents.map((inc) => {
            const matchContainer = data.containers.find((c) => c.container_name === inc.container_name);
            return (
              <div
                key={inc.id}
                className={`rounded-lg border bg-[var(--dd-surface)] border-l-[3px] p-4 flex flex-col md:flex-row md:items-center justify-between gap-3 ${
                  inc.severity === "critical"
                    ? "border-[var(--dd-border-strong)] border-l-[var(--dd-crimson)]"
                    : "border-[var(--dd-border)] border-l-[var(--dd-amber)]"
                }`}
              >
                <div className="min-w-0 space-y-1">
                  <div className="flex items-center gap-2 flex-wrap">
                    <LedgerTag variant={inc.severity === "critical" ? "crimson" : "amber"}>
                      {formatRuleLabel(inc.rule_kind)}
                    </LedgerTag>
                    <LedgerTag variant="slate">{formatActionLabel(inc.action_taken)}</LedgerTag>
                    <span className="text-[11px] font-mono text-[var(--dd-muted)]">
                      {formatWebhookLabel(inc.webhook_status)}
                    </span>
                  </div>
                  <div className="text-sm font-semibold text-[var(--dd-ink)]">{inc.title}</div>
                  <div className="text-xs text-[var(--dd-muted)]">{inc.detail}</div>
                </div>
                <div className="grid grid-cols-2 md:flex items-center gap-2 shrink-0">
                  {matchContainer && !matchContainer.is_running && (
                    <Button
                      variant="success"
                      size="sm"
                      disabled={busyId === `${matchContainer.container_id}:start`}
                      onClick={() => handleContainerLifecycle(matchContainer, "start")}
                    >
                      <Play size={12} className="shrink-0" />
                      <span>Resume</span>
                    </Button>
                  )}
                  <Button variant="secondary" size="sm" onClick={() => handleIncidentAction(inc, "acknowledge")}>
                    Acknowledge
                  </Button>
                  <Button variant="secondary" size="sm" onClick={() => handleIncidentAction(inc, "resolve")}>
                    <CheckCircle2 size={12} className="shrink-0" />
                    <span>Resolve</span>
                  </Button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Filters & Search */}
      <div className="flex flex-col md:flex-row md:items-center justify-between gap-3">
        <SlidingTabs
          active={tab}
          onChange={setTab}
          tabs={[
            { id: "all", label: "All", badge: data?.containers.length ?? 0 },
            { id: "alerts", label: "Alerts", badge: data?.active_alerts_count ?? 0 },
            { id: "protected", label: "Protected", badge: data?.containers_protected ?? 0 },
            { id: "autostop", label: "Auto-Stop On" },
          ]}
        />
        <div className="nf-input-group w-full md:w-72">
          <Search size={14} className="text-[var(--dd-muted)] shrink-0" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter app or container..."
            className="flex-1 min-w-0 bg-transparent text-xs focus:outline-none text-[var(--dd-ink)]"
          />
        </div>
      </div>

      {/* Desktop Table */}
      <Frame className="hidden md:block overflow-x-auto">
        <table className="w-full text-left border-collapse text-xs">
          <thead>
            <tr className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
              <th className="py-2.5 px-4 whitespace-nowrap w-[28%]">App / Container</th>
              <th className="py-2.5 px-3 whitespace-nowrap">Capacity %</th>
              <th className="py-2.5 px-3 whitespace-nowrap">Breakdown (Layer / Vol / Bind / Logs)</th>
              <th className="py-2.5 px-3 whitespace-nowrap">Growth Rate</th>
              <th className="py-2.5 px-3 whitespace-nowrap">Protection</th>
              <th className="py-2.5 px-4 whitespace-nowrap text-right">Actions</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[var(--dd-border)]">
            {filtered.length === 0 ? (
              <tr>
                <td colSpan={6} className="py-8 px-4 text-center text-[var(--dd-muted)]">
                  {data?.docker_connected
                    ? "No containers match this filter."
                    : "Docker engine not connected on this host."}
                </td>
              </tr>
            ) : (
              filtered.map((item) => {
                const pct = Math.min(Math.max(item.capacity_percent, 0), 100);
                const color = barColor(item.capacity_percent, item.warn_percent, item.critical_percent);
                return (
                  <tr key={item.container_id} className="hover:bg-[var(--dd-surface-hover)] transition-colors">
                    <td className="py-3 px-4">
                      <div className="font-semibold text-[var(--dd-ink)]">{item.container_name}</div>
                      <div className="text-[11px] font-mono text-[var(--dd-muted)] mt-0.5 flex items-center gap-1.5 flex-wrap">
                        <span>{item.is_running ? "running" : item.state}</span>
                        <span>·</span>
                        <span>{item.kind_label}</span>
                        {item.has_shared_mount && (
                          <span className="text-[var(--dd-amber)]">
                            · shared{item.shared_with_protected ? " (protected)" : ""}
                          </span>
                        )}
                      </div>
                    </td>
                    <td className="py-3 px-3 whitespace-nowrap">
                      <div className="font-mono tabular-nums text-[var(--dd-ink)]">
                        <span style={{ color }}>{item.capacity_percent.toFixed(1)}%</span>
                        <span className="text-[var(--dd-muted)] ml-1.5">
                          {formatBytes(item.total_bytes)} / {formatBytes(item.limit_bytes)}
                          {!item.limit_is_custom ? " host" : ""}
                        </span>
                      </div>
                      <div className="h-1.5 w-36 bg-[var(--dd-well)] rounded-[3px] overflow-hidden mt-1.5 border border-[var(--dd-border)]">
                        <div className="h-full transition-all duration-300" style={{ width: `${pct}%`, backgroundColor: color }} />
                      </div>
                    </td>
                    <td className="py-3 px-3 font-mono tabular-nums text-[11px] text-[var(--dd-muted)] whitespace-nowrap">
                      {formatBytes(item.writable_bytes)} / {formatBytes(item.volumes_bytes)} / {formatBytes(item.bind_mounts_bytes)} / {formatBytes(item.log_bytes)}
                    </td>
                    <td className="py-3 px-3 font-mono tabular-nums whitespace-nowrap">
                      <div className={item.growth_mb_per_min >= 50 ? "text-[var(--dd-crimson)] font-semibold" : "text-[var(--dd-ink)]"}>
                        +{item.growth_mb_per_min.toFixed(1)} MB/min
                      </div>
                      <div className="text-[11px] text-[var(--dd-muted)]">
                        base {item.baseline_mb_per_min.toFixed(1)}
                      </div>
                    </td>
                    <td className="py-3 px-3 whitespace-nowrap">
                      <LedgerTag
                        variant={
                          item.is_protected
                            ? item.protection_builtin
                              ? "amber"
                              : "slate"
                            : item.auto_stop_enabled && data?.watcher_config.auto_stop_global_enabled
                              ? "teal"
                              : "slate"
                        }
                      >
                        {item.status_tag}
                      </LedgerTag>
                    </td>
                    <td className="py-3 px-4 text-right whitespace-nowrap">
                      <div className="inline-flex items-center gap-1.5">
                        <Button variant="secondary" size="sm" onClick={() => openPolicyModal(item)}>
                          <SlidersHorizontal size={12} className="shrink-0" />
                          <span>Limit</span>
                        </Button>
                        {item.is_running ? (
                          <Button
                            variant="danger"
                            size="sm"
                            disabled={item.protection_builtin || busyId === `${item.container_id}:stop`}
                            onClick={() => handleContainerLifecycle(item, "stop")}
                          >
                            <Square size={11} className="shrink-0" />
                            <span>Stop</span>
                          </Button>
                        ) : (
                          <Button
                            variant="success"
                            size="sm"
                            disabled={busyId === `${item.container_id}:start`}
                            onClick={() => handleContainerLifecycle(item, "start")}
                          >
                            <Play size={11} className="shrink-0" />
                            <span>Start</span>
                          </Button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </Frame>

      {/* Mobile 3-Tier Stacked Feed */}
      <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-xl border border-[var(--dd-border)] bg-[var(--dd-surface)] overflow-hidden">
        {filtered.length === 0 ? (
          <div className="p-6 text-center text-xs text-[var(--dd-muted)]">
            {data?.docker_connected ? "No containers match this filter." : "Docker engine not connected."}
          </div>
        ) : (
          filtered.map((item) => {
            const pct = Math.min(Math.max(item.capacity_percent, 0), 100);
            const color = barColor(item.capacity_percent, item.warn_percent, item.critical_percent);
            return (
              <div key={item.container_id} className="p-3.5 space-y-2.5">
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-sm font-semibold text-[var(--dd-ink)] break-words">
                      {item.container_name}
                    </div>
                    <div className="text-[11px] font-mono text-[var(--dd-muted)] mt-0.5">
                      {item.is_running ? "running" : item.state} · {item.kind_label}
                    </div>
                  </div>
                  <LedgerTag
                    variant={
                      item.is_protected
                        ? item.protection_builtin
                          ? "amber"
                          : "slate"
                        : item.auto_stop_enabled && data?.watcher_config.auto_stop_global_enabled
                          ? "teal"
                          : "slate"
                    }
                    className="shrink-0"
                  >
                    {item.status_tag}
                  </LedgerTag>
                </div>

                <div>
                  <div className="flex items-center justify-between text-xs font-mono tabular-nums">
                    <span style={{ color }}>{item.capacity_percent.toFixed(1)}%</span>
                    <span className="text-[var(--dd-muted)]">
                      {formatBytes(item.total_bytes)} / {formatBytes(item.limit_bytes)}
                    </span>
                  </div>
                  <div className="h-1.5 w-full bg-[var(--dd-well)] rounded-[3px] overflow-hidden mt-1 border border-[var(--dd-border)]">
                    <div className="h-full" style={{ width: `${pct}%`, backgroundColor: color }} />
                  </div>
                  <div className="mt-1.5 flex items-center justify-between gap-2 text-[11px] font-mono tabular-nums text-[var(--dd-muted)]">
                    <span className="truncate">
                      L {formatBytes(item.writable_bytes)} · V {formatBytes(item.volumes_bytes)} · B {formatBytes(item.bind_mounts_bytes)} · Log {formatBytes(item.log_bytes)}
                    </span>
                    <span className="shrink-0">+{item.growth_mb_per_min.toFixed(1)} MB/m</span>
                  </div>
                </div>

                <div className="pt-2 border-t border-[var(--dd-border)] grid grid-cols-2 gap-2">
                  <Button variant="secondary" size="sm" onClick={() => openPolicyModal(item)} className="justify-center">
                    <SlidersHorizontal size={12} className="shrink-0" />
                    <span>Limit</span>
                  </Button>
                  {item.is_running ? (
                    <Button
                      variant="danger"
                      size="sm"
                      disabled={item.protection_builtin || busyId === `${item.container_id}:stop`}
                      onClick={() => handleContainerLifecycle(item, "stop")}
                      className="justify-center"
                    >
                      <Square size={11} className="shrink-0" />
                      <span>Stop</span>
                    </Button>
                  ) : (
                    <Button
                      variant="success"
                      size="sm"
                      disabled={busyId === `${item.container_id}:start`}
                      onClick={() => handleContainerLifecycle(item, "start")}
                      className="justify-center"
                    >
                      <Play size={11} className="shrink-0" />
                      <span>Start</span>
                    </Button>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>

      {/* Collapsible Global Policy Panel */}
      <Frame className="overflow-hidden">
        <button
          type="button"
          onClick={() => setGlobalOpen((v) => !v)}
          className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--dd-surface-hover)] transition-colors cursor-pointer"
        >
          <div>
            <div className="text-sm font-semibold text-[var(--dd-ink)]">Global Watcher Policy</div>
            <div className="text-xs text-[var(--dd-muted)]">
              Default thresholds, burst flood rules, scan cadence, and global auto-stop kill switch.
            </div>
          </div>
          {globalOpen ? (
            <ChevronUp size={16} className="text-[var(--dd-muted)] shrink-0" />
          ) : (
            <ChevronDown size={16} className="text-[var(--dd-muted)] shrink-0" />
          )}
        </button>

        {globalOpen && cfgDraft && (
          <div className="border-t border-[var(--dd-border)] p-4 space-y-4 bg-[var(--dd-well)]">
            <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3 text-xs">
              <label className="flex items-center gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] px-3 py-2.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={cfgDraft.enabled}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, enabled: e.target.checked })}
                />
                <span className="font-medium text-[var(--dd-ink)]">Watcher Enabled</span>
              </label>
              <label className="flex items-center gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] px-3 py-2.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={cfgDraft.auto_stop_global_enabled}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, auto_stop_global_enabled: e.target.checked })}
                />
                <span className="font-medium text-[var(--dd-ink)]">Global Auto-Stop On</span>
              </label>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Emergency Auto-Stop (%)</div>
                <input
                  type="number"
                  min={85}
                  max={99}
                  value={cfgDraft.default_emergency_stop_percent}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, default_emergency_stop_percent: Number(e.target.value) })}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Hard Burst Limit (MB/min)</div>
                <input
                  type="number"
                  min={10}
                  max={5000}
                  value={cfgDraft.default_burst_mb_per_min}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, default_burst_mb_per_min: Number(e.target.value) })}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Baseline Multiplier (×)</div>
                <input
                  type="number"
                  min={2}
                  max={50}
                  step="0.5"
                  value={cfgDraft.flood_baseline_multiplier}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, flood_baseline_multiplier: Number(e.target.value) })}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Min Flood Delta (MB)</div>
                <input
                  type="number"
                  min={10}
                  max={5000}
                  value={cfgDraft.flood_min_delta_mb}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, flood_min_delta_mb: Number(e.target.value) })}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Fast Scan Interval (sec)</div>
                <input
                  type="number"
                  min={30}
                  max={300}
                  value={cfgDraft.sample_interval_secs}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, sample_interval_secs: Number(e.target.value) })}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Alert Cooldown (min)</div>
                <input
                  type="number"
                  min={1}
                  max={1440}
                  value={cfgDraft.alert_cooldown_mins}
                  onChange={(e) => setCfgDraft({ ...cfgDraft, alert_cooldown_mins: Number(e.target.value) })}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
            </div>
            <div className="flex justify-end">
              <Button variant="primary" size="sm" onClick={handleSaveGlobalConfig} disabled={savingCfg}>
                {savingCfg ? "Saving..." : "Save Global Policy"}
              </Button>
            </div>
          </div>
        )}
      </Frame>

      {/* Per-Container Policy & History Modal */}
      {editing && (
        <div className="fixed inset-0 z-50 bg-[#141418]/65 flex items-center justify-center p-4">
          <div className="w-full max-w-lg rounded-xl border border-[var(--dd-border-strong)] bg-[var(--dd-surface)] shadow-xl overflow-hidden max-h-[90vh] flex flex-col">
            <div className="flex items-center justify-between px-4 py-3 border-b border-[var(--dd-border)]">
              <div className="min-w-0">
                <div className="text-sm font-semibold text-[var(--dd-ink)] truncate">
                  {editing.container_name}
                </div>
                <div className="text-[11px] text-[var(--dd-muted)]">
                  Per-container quota, flood threshold, and protection policy
                </div>
              </div>
              <button
                type="button"
                onClick={() => setEditing(null)}
                className="text-[var(--dd-muted)] hover:text-[var(--dd-ink)] cursor-pointer shrink-0"
                aria-label="Close modal"
              >
                <X size={16} />
              </button>
            </div>

            <div className="p-4 space-y-4 overflow-y-auto">
              <StorageSparkline points={detail?.history ?? []} limitBytes={editing.limit_bytes} />

              <div className="grid grid-cols-2 gap-3 text-xs">
                <div className="col-span-2 sm:col-span-1">
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Custom Limit (GB, blank = host disk)</div>
                  <input
                    type="number"
                    min="0"
                    step="0.5"
                    value={limitGb}
                    onChange={(e) => setLimitGb(e.target.value)}
                    placeholder="e.g. 5.0"
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
                <div className="col-span-2 sm:col-span-1">
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Burst Limit (MB/min, blank = global)</div>
                  <input
                    type="number"
                    min="0"
                    value={burstMb}
                    onChange={(e) => setBurstMb(e.target.value)}
                    placeholder={String(data?.watcher_config.default_burst_mb_per_min ?? 100)}
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
                <div>
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Warning (%)</div>
                  <input
                    type="number"
                    min={10}
                    max={95}
                    value={warnPct}
                    onChange={(e) => setWarnPct(e.target.value)}
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
                <div>
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Critical (%)</div>
                  <input
                    type="number"
                    min={20}
                    max={98}
                    value={critPct}
                    onChange={(e) => setCritPct(e.target.value)}
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
                <div className="col-span-2">
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Emergency Auto-Stop (%)</div>
                  <input
                    type="number"
                    min={85}
                    max={99}
                    value={emergPct}
                    onChange={(e) => setEmergPct(e.target.value)}
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
              </div>

              <div className="space-y-2 text-xs">
                <label
                  className={`flex items-start gap-2.5 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-3 ${
                    editing.protection_builtin ? "opacity-75" : "cursor-pointer"
                  }`}
                >
                  <input
                    type="checkbox"
                    disabled={editing.protection_builtin}
                    checked={editing.protection_builtin ? true : isProtDraft}
                    onChange={(e) => setIsProtDraft(e.target.checked)}
                    className="mt-0.5"
                  />
                  <div>
                    <div className="font-semibold text-[var(--dd-ink)]">
                      {editing.protection_builtin
                        ? `${editing.protection_reason} (built-in)`
                        : "Protect container (never auto-stop or let Agent stop it)"}
                    </div>
                    <div className="text-[11px] text-[var(--dd-muted)] mt-0.5">
                      Protected containers still generate alerts and Hermes webhook notifications.
                    </div>
                  </div>
                </label>

                {!editing.protection_builtin && !isProtDraft && (
                  <label className="flex items-start gap-2.5 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-3 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={autoStopDraft}
                      onChange={(e) => setAutoStopDraft(e.target.checked)}
                      className="mt-0.5"
                    />
                    <div>
                      <div className="font-semibold text-[var(--dd-ink)]">Enable Auto-Stop on flood or emergency cap</div>
                      <div className="text-[11px] text-[var(--dd-muted)] mt-0.5">
                        Stops this container immediately if it breaches the flood or emergency threshold.
                      </div>
                    </div>
                  </label>
                )}
              </div>
            </div>

            <div className="px-4 py-3 border-t border-[var(--dd-border)] bg-[var(--dd-well)] flex items-center justify-end gap-2">
              <Button variant="secondary" size="sm" onClick={() => setEditing(null)}>
                Cancel
              </Button>
              <Button variant="primary" size="sm" onClick={handleSavePolicy} disabled={savingPolicy}>
                {savingPolicy ? "Saving..." : "Save Policy"}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
