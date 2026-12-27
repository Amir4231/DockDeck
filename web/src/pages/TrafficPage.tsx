import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Ban,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Plus,
  Search,
  Shield,
  SlidersHorizontal,
  Trash2,
  X,
} from "lucide-react";
import {
  apiFetch,
  AppTrafficSummary,
  formatBytes,
  TrafficIncident,
  TrafficOverviewResponse,
  TrafficSamplePoint,
  TrafficWatcherConfig,
} from "../lib/api";
import { Button, CopyChip, Frame, LedgerTag, SlidingTabs, useToast } from "../components/InkPrimitives";

type TabId = "ips" | "bans" | "apps" | "allowlist";

function formatBanSource(src: string): string {
  switch (src) {
    case "auto_flood":
      return "Auto Flood";
    case "auto_error_spike":
      return "Error Spike";
    case "hermes_agent":
      return "Hermes Agent";
    default:
      return "Operator";
  }
}

function formatRuleLabel(kind: string): string {
  switch (kind) {
    case "ip_flood":
      return "IP Flood";
    case "route_spike":
      return "Route Spike";
    case "error_spike":
      return "Error Spike";
    default:
      return "Network Burst";
  }
}

function formatExpiry(expiresAt: string | null): string {
  if (!expiresAt) return "Permanent";
  const ms = Date.parse(expiresAt) - Date.now();
  if (Number.isNaN(ms)) return expiresAt;
  if (ms <= 0) return "Expiring";
  const mins = Math.ceil(ms / 60_000);
  if (mins < 60) return `${mins}m left`;
  return `${Math.floor(mins / 60)}h ${mins % 60}m left`;
}

function RpmSparkline({ points }: { points: TrafficSamplePoint[] }) {
  const width = 480;
  const height = 112;
  const padTop = 28;
  const padBot = 16;
  const usableH = height - padTop - padBot;

  if (points.length === 0) {
    return (
      <div className="rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-4 text-xs text-[var(--dd-muted)]">
        No HTTP request history recorded yet — samples populate every minute once Traefik access logging is connected.
      </div>
    );
  }

  const maxRpm = Math.max(...points.map((p) => p.requests_per_min), 1);
  const peak = Math.max(...points.map((p) => p.requests_per_min));
  const latest = points[points.length - 1].requests_per_min;
  const coords = points.map((p, i) => {
    const x = points.length === 1 ? width / 2 : (i / (points.length - 1)) * width;
    const rawY = padTop + usableH * (1 - p.requests_per_min / maxRpm);
    const y = Math.min(Math.max(rawY, padTop), height - padBot);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const line = coords.length === 1 ? `0,${coords[0].split(",")[1]} ${width},${coords[0].split(",")[1]}` : coords.join(" ");
  const area = `0,${height - padBot} ${line} ${width},${height - padBot}`;

  return (
    <div className="rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] overflow-hidden">
      <div className="flex items-center justify-between px-3 py-2 border-b border-[var(--dd-border)] text-[11px] text-[var(--dd-muted)]">
        <span>24h Requests / Min</span>
        <span className="font-mono tabular-nums text-[var(--dd-ink)]">{latest} rpm</span>
      </div>
      <svg viewBox={`0 0 ${width} ${height}`} className="w-full h-28 block" preserveAspectRatio="none">
        <polygon points={area} fill="rgba(242, 84, 56, 0.14)" />
        <polyline points={line} fill="none" stroke="var(--dd-accent)" strokeWidth="2" vectorEffect="non-scaling-stroke" />
      </svg>
      <div className="flex items-center justify-between px-3 py-1.5 border-t border-[var(--dd-border)] bg-[var(--dd-surface)] text-[11px] font-mono tabular-nums text-[var(--dd-muted)]">
        <span>Peak {peak} rpm</span>
        <span>{points.length} samples</span>
      </div>
    </div>
  );
}

export function TrafficPage({ onRefreshShell }: { onRefreshShell?: () => void }) {
  const { pushToast } = useToast();
  const [data, setData] = useState<TrafficOverviewResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [tab, setTab] = useState<TabId>("ips");
  const [query, setQuery] = useState("");
  const [setupOpen, setSetupOpen] = useState(false);
  const [globalOpen, setGlobalOpen] = useState(false);
  const [cfgDraft, setCfgDraft] = useState<TrafficWatcherConfig | null>(null);
  const [savingCfg, setSavingCfg] = useState(false);

  // Manual ban / allowlist forms
  const [banIpInput, setBanIpInput] = useState("");
  const [banReasonInput, setBanReasonInput] = useState("");
  const [banDurationInput, setBanDurationInput] = useState("30");
  const [allowInput, setAllowInput] = useState("");
  const [allowNote, setAllowNote] = useState("");

  // Per-app policy modal
  const [editingApp, setEditingApp] = useState<AppTrafficSummary | null>(null);
  const [history, setHistory] = useState<TrafficSamplePoint[]>([]);
  const activeAppRef = useRef<string | null>(null);
  const [rlEnabled, setRlEnabled] = useState(true);
  const [rlAvg, setRlAvg] = useState("20");
  const [rlBurst, setRlBurst] = useState("60");
  const [banRpm, setBanRpm] = useState("");
  const [ban429, setBan429] = useState("");
  const [errPct, setErrPct] = useState("");
  const [autoBanApp, setAutoBanApp] = useState(true);
  const [savingPolicy, setSavingPolicy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await apiFetch<TrafficOverviewResponse>("/api/v1/traffic");
      setData(res);
      setCfgDraft((prev) => prev ?? res.config);
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to load traffic watcher", "error");
    } finally {
      setLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    load();
    const timer = window.setInterval(load, 15000);
    return () => clearInterval(timer);
  }, [load]);

  useEffect(() => {
    if (!editingApp) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        activeAppRef.current = null;
        setEditingApp(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [editingApp]);

  const handleBanIp = async (ip: string, reason: string, durationMins = 30) => {
    const clamped = Math.min(Math.max(Math.round(durationMins) || 30, 5), 1440);
    try {
      await apiFetch("/api/v1/traffic/bans", {
        method: "POST",
        body: JSON.stringify({ ip, reason, duration_mins: clamped }),
      });
      pushToast(
        data?.bans_file_writable
          ? `Temporarily banned ${ip} for ${clamped}m`
          : `Recorded ban for ${ip} (${clamped}m) — connect Traefik ban file to enforce live`
      );
      setBanIpInput("");
      setBanReasonInput("");
      await load();
      onRefreshShell?.();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to ban IP", "error");
    }
  };

  const handleUnbanIp = async (ip: string) => {
    try {
      await apiFetch(`/api/v1/traffic/bans/${encodeURIComponent(ip)}`, { method: "DELETE" });
      pushToast(`Lifted ban for ${ip}`);
      await load();
      onRefreshShell?.();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to unban IP", "error");
    }
  };

  const handleAddAllowlist = async (cidrOrIp: string, note: string) => {
    if (!cidrOrIp.trim()) return;
    try {
      await apiFetch("/api/v1/traffic/allowlist", {
        method: "POST",
        body: JSON.stringify({ cidr_or_ip: cidrOrIp.trim(), note: note.trim() }),
      });
      pushToast(`Allowlisted ${cidrOrIp.trim()}`);
      setAllowInput("");
      setAllowNote("");
      await load();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to add allowlist entry", "error");
    }
  };

  const handleRemoveAllowlist = async (id: number) => {
    try {
      await apiFetch(`/api/v1/traffic/allowlist/${id}`, { method: "DELETE" });
      pushToast("Removed allowlist entry");
      await load();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to remove entry", "error");
    }
  };

  const handleIncidentAction = async (inc: TrafficIncident, action: "acknowledge" | "resolve") => {
    try {
      await apiFetch(`/api/v1/traffic/incidents/${inc.id}/${action}`, { method: "POST" });
      pushToast(action === "acknowledge" ? "Incident acknowledged" : "Incident resolved");
      await load();
      onRefreshShell?.();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to update incident", "error");
    }
  };

  const openAppModal = async (app: AppTrafficSummary) => {
    activeAppRef.current = app.project_slug;
    setEditingApp(app);
    setHistory([]);
    setRlEnabled(app.policy.rate_limit_enabled !== 0);
    setRlAvg(String(app.policy.rate_limit_avg));
    setRlBurst(String(app.policy.rate_limit_burst));
    setBanRpm(app.policy.ip_ban_threshold_per_min ? String(app.policy.ip_ban_threshold_per_min) : "");
    setBan429(app.policy.ip_ban_429_threshold_per_min ? String(app.policy.ip_ban_429_threshold_per_min) : "");
    setErrPct(app.policy.error_spike_percent ? String(app.policy.error_spike_percent) : "");
    setAutoBanApp(app.policy.auto_ban_enabled !== 0);

    try {
      const pts = await apiFetch<TrafficSamplePoint[]>(
        `/api/v1/traffic/apps/${encodeURIComponent(app.project_slug)}/history?hours=24`
      );
      if (activeAppRef.current === app.project_slug) setHistory(pts);
    } catch {
      // leave empty gracefully
    }
  };

  const handleSaveAppPolicy = async () => {
    if (!editingApp) return;
    const parsedAvg = Number(rlAvg);
    const parsedBurst = Number(rlBurst);
    if (!Number.isFinite(parsedAvg) || parsedAvg < 1 || !Number.isFinite(parsedBurst) || parsedBurst < 1) {
      pushToast("Enter valid positive numbers for Average and Burst rate limits", "error");
      return;
    }
    setSavingPolicy(true);
    try {
      await apiFetch(`/api/v1/traffic/policies/${encodeURIComponent(editingApp.project_slug)}`, {
        method: "PUT",
        body: JSON.stringify({
          rate_limit_enabled: rlEnabled,
          rate_limit_avg: Math.round(parsedAvg),
          rate_limit_burst: Math.round(parsedBurst),
          ip_ban_threshold_per_min: banRpm.trim() ? Number(banRpm) : 0,
          ip_ban_429_threshold_per_min: ban429.trim() ? Number(ban429) : 0,
          error_spike_percent: errPct.trim() ? Number(errPct) : 0,
          auto_ban_enabled: autoBanApp,
        }),
      });
      pushToast(`Saved rate limit for ${editingApp.name} — redeploy to apply Traefik labels`);
      activeAppRef.current = null;
      setEditingApp(null);
      await load();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to save policy", "error");
    } finally {
      setSavingPolicy(false);
    }
  };

  const handleSaveConfig = async () => {
    if (!cfgDraft) return;
    setSavingCfg(true);
    try {
      const saved = await apiFetch<TrafficWatcherConfig>("/api/v1/traffic/config", {
        method: "PUT",
        body: JSON.stringify(cfgDraft),
      });
      setCfgDraft(saved);
      pushToast("Saved global Traffic Watcher policy");
      await load();
    } catch (e) {
      pushToast(e instanceof Error ? e.message : "Failed to save config", "error");
    } finally {
      setSavingCfg(false);
    }
  };

  const q = query.trim().toLowerCase();
  const filteredIps = useMemo(
    () => (data?.top_ips ?? []).filter((x) => !q || x.ip.toLowerCase().includes(q) || x.top_route.toLowerCase().includes(q)),
    [data, q]
  );
  const filteredBans = useMemo(
    () => (data?.active_bans ?? []).filter((x) => !q || x.ip.toLowerCase().includes(q) || x.reason.toLowerCase().includes(q)),
    [data, q]
  );
  const filteredApps = useMemo(
    () => (data?.apps ?? []).filter((x) => !q || x.name.toLowerCase().includes(q) || x.project_slug.toLowerCase().includes(q)),
    [data, q]
  );

  if (loading && !data) {
    return <div className="font-mono text-xs text-[var(--dd-muted)]">LOADING TRAFFIC WATCHER...</div>;
  }

  return (
    <div className="space-y-5">
      {/* Status Toolbar */}
      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
        <p className="text-xs text-[var(--dd-muted)]">
          Monitors real visitor IPs via <code className="font-mono">CF-Connecting-IP</code> (Cloudflare Tunnel + Traefik v3) with native <code className="font-mono">403</code> temporary bans and per-app rate limits.
        </p>
        <div className="flex items-center gap-2 flex-wrap shrink-0">
          <LedgerTag variant={data?.access_log_present ? "emerald" : "amber"}>
            {data?.access_log_present ? "Access Log On" : "Access Log Off"}
          </LedgerTag>
          <LedgerTag variant={data?.bans_file_writable ? "teal" : "amber"}>
            {data?.bans_file_writable ? "Ban File Ready" : "Ban File Pending"}
          </LedgerTag>
          <Button variant="secondary" size="sm" onClick={() => setSetupOpen((v) => !v)}>
            Traefik Setup
          </Button>
        </div>
      </div>

      {/* Traefik Setup Guide */}
      {data && (setupOpen || !data.access_log_present || !data.bans_file_writable) && (
        <div className="rounded-lg border border-[var(--dd-border)] border-l-[3px] border-l-[var(--dd-amber)] bg-[var(--dd-surface)] p-4 space-y-3 text-xs">
          <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
            <div>
              <div className="font-semibold text-[var(--dd-ink)]">Connect Traefik v3 JSON access log &amp; ban file</div>
              <div className="text-[var(--dd-muted)] mt-0.5">
                Ensure entrypoint <code className="font-mono">{data.traefik_entrypoint}</code> only accepts ingress from <code className="font-mono">cloudflared</code> so external callers cannot spoof <code className="font-mono">CF-Connecting-IP</code>.
              </div>
            </div>
            <CopyChip value={data.traefik_setup_snippet} label="Copy Traefik Config" />
          </div>
          {setupOpen && (
            <pre className="rounded-md bg-[var(--dd-well)] border border-[var(--dd-border)] p-3 overflow-x-auto text-[11px] font-mono text-[var(--dd-ink)]">
              {data.traefik_setup_snippet}
            </pre>
          )}
        </div>
      )}

      {/* KPI Strip */}
      <Frame stageFrame className="p-4">
        <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-accent)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Live Requests / min</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {data?.live_rpm ?? 0}
            </div>
            <div className="text-[11px] text-[var(--dd-muted)] mt-0.5">
              60s sliding window
            </div>
          </div>
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-crimson)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Active IP Bans</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {data?.active_bans_count ?? 0}
            </div>
            <div className="text-[11px] text-[var(--dd-muted)] mt-0.5">
              {data?.config.auto_ban_enabled ? "Auto-ban enabled" : "Manual-only bans"}
            </div>
          </div>
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-amber)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Open Flood Alerts</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {data?.active_alerts_count ?? 0}
            </div>
            <div className="text-[11px] tabular-nums text-[var(--dd-muted)] mt-0.5">
              {data?.active_critical_count ?? 0} critical open
            </div>
          </div>
          <div className="rounded-lg border border-[var(--dd-border)] border-t-[3px] border-t-[var(--dd-teal)] bg-[var(--dd-well)] p-3.5">
            <div className="text-[11px] text-[var(--dd-muted)]">Peak Container RX</div>
            <div className="text-2xl font-semibold tabular-nums text-[var(--dd-ink)] mt-1">
              {formatBytes(data?.peak_rx_bytes_per_sec ?? 0)}/s
            </div>
            <div className="text-[11px] text-[var(--dd-muted)] mt-0.5">
              Alert at {data?.config.net_rx_burst_mb_per_sec ?? 25} MB/s
            </div>
          </div>
        </div>
      </Frame>

      {/* Open Incidents */}
      {data && data.open_incidents.length > 0 && (
        <div className="space-y-2.5">
          {data.open_incidents.map((inc) => (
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
                  {inc.client_ip && <LedgerTag variant="slate">{inc.client_ip}</LedgerTag>}
                </div>
                <div className="text-sm font-semibold text-[var(--dd-ink)]">{inc.title}</div>
                <div className="text-xs text-[var(--dd-muted)]">{inc.detail}</div>
              </div>
              <div className="flex items-center gap-2 flex-wrap shrink-0">
                {inc.rule_kind === "ip_flood" && inc.client_ip && !data.active_bans.some((b) => b.ip === inc.client_ip) && (
                  <Button variant="danger" size="sm" onClick={() => handleBanIp(inc.client_ip, inc.detail, data.config.default_ban_duration_mins)}>
                    <Ban size={12} className="shrink-0" />
                    <span>Ban IP</span>
                  </Button>
                )}
                {inc.status === "open" && (
                  <Button variant="secondary" size="sm" onClick={() => handleIncidentAction(inc, "acknowledge")}>
                    Acknowledge
                  </Button>
                )}
                <Button variant="secondary" size="sm" onClick={() => handleIncidentAction(inc, "resolve")}>
                  <CheckCircle2 size={12} className="shrink-0" />
                  <span>Resolve</span>
                </Button>
              </div>
            </div>
          ))}
        </div>
      )}

      {/* Tabs & Search */}
      <div className="flex flex-col md:flex-row md:items-center justify-between gap-3">
        <SlidingTabs
          active={tab}
          onChange={setTab}
          tabs={[
            { id: "ips", label: "Live IPs", badge: data?.top_ips.length ?? 0 },
            { id: "bans", label: "Active Bans", badge: data?.active_bans_count ?? 0 },
            { id: "apps", label: "App Rate Limits", badge: data?.apps.length ?? 0 },
            { id: "allowlist", label: "Allowlist", badge: data?.allowlist.length ?? 0 },
          ]}
        />
        {tab !== "allowlist" && (
          <div className="nf-input-group w-full md:w-72">
            <Search size={14} className="text-[var(--dd-muted)] shrink-0" />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter IP, route, or app..."
              className="flex-1 min-w-0 bg-transparent text-xs focus:outline-none text-[var(--dd-ink)]"
            />
          </div>
        )}
      </div>

      {/* Live IPs */}
      {tab === "ips" && (
        <>
          <Frame className="hidden md:block overflow-x-auto">
            <table className="w-full text-left border-collapse text-xs">
              <thead>
                <tr className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                  <th className="py-2.5 px-4 whitespace-nowrap">Visitor IP (CF-Connecting-IP)</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">Req / 60s (Non-static)</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">4xx / 5xx / 429</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">Top Route</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">Status</th>
                  <th className="py-2.5 px-4 whitespace-nowrap text-right">Actions</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[var(--dd-border)]">
                {filteredIps.length === 0 ? (
                  <tr>
                    <td colSpan={6} className="py-8 px-4 text-center text-[var(--dd-muted)]">
                      No live visitor requests observed yet in the 60s window.
                    </td>
                  </tr>
                ) : (
                  filteredIps.map((item) => (
                    <tr key={item.ip} className="hover:bg-[var(--dd-surface-hover)]">
                      <td className="py-3 px-4 font-mono tabular-nums text-[var(--dd-ink)]">{item.ip}</td>
                      <td className="py-3 px-3 font-mono tabular-nums text-[var(--dd-ink)]">
                        {item.requests_60s} <span className="text-[var(--dd-muted)]">({item.non_static_60s})</span>
                      </td>
                      <td className="py-3 px-3 font-mono tabular-nums text-[var(--dd-muted)]">
                        {item.errors_4xx} / {item.errors_5xx} / <span className={item.rate_limited_429 > 0 ? "text-[var(--dd-amber)]" : ""}>{item.rate_limited_429}</span>
                      </td>
                      <td className="py-3 px-3 font-mono text-[11px] text-[var(--dd-muted)]">{item.top_route || "—"}</td>
                      <td className="py-3 px-3">
                        <LedgerTag variant={item.is_banned ? "crimson" : item.is_protected ? "emerald" : "slate"}>
                          {item.is_banned ? "Banned" : item.is_protected ? "Protected" : "Public"}
                        </LedgerTag>
                      </td>
                      <td className="py-3 px-4 text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1.5">
                          {!item.is_protected && !item.is_banned && (
                            <Button
                              variant="danger"
                              size="sm"
                              onClick={() => handleBanIp(item.ip, `Manual ban (${item.non_static_60s} req/min)`, 30)}
                            >
                              <Ban size={12} className="shrink-0" />
                              <span>Ban 30m</span>
                            </Button>
                          )}
                          {!item.is_protected && (
                            <Button variant="secondary" size="sm" onClick={() => handleAddAllowlist(item.ip, "Added from Live IPs")}>
                              <Shield size={12} className="shrink-0" />
                              <span>Allow</span>
                            </Button>
                          )}
                        </div>
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </Frame>

          <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-xl border border-[var(--dd-border)] bg-[var(--dd-surface)] overflow-hidden">
            {filteredIps.length === 0 ? (
              <div className="p-6 text-center text-xs text-[var(--dd-muted)]">No live visitor requests observed yet.</div>
            ) : (
              filteredIps.map((item) => (
                <div key={item.ip} className="p-3.5 space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono text-xs font-semibold text-[var(--dd-ink)]">{item.ip}</span>
                    <LedgerTag variant={item.is_banned ? "crimson" : item.is_protected ? "emerald" : "slate"}>
                      {item.is_banned ? "Banned" : item.is_protected ? "Protected" : "Public"}
                    </LedgerTag>
                  </div>
                  <div className="flex items-center justify-between text-[11px] font-mono tabular-nums text-[var(--dd-muted)]">
                    <span>{item.requests_60s} req ({item.non_static_60s} dyn)</span>
                    <span>{item.errors_4xx}/{item.errors_5xx}/{item.rate_limited_429} err</span>
                  </div>
                  {!item.is_protected && (
                    <div className={`pt-2 border-t border-[var(--dd-border)] grid gap-2 ${item.is_banned ? "grid-cols-1" : "grid-cols-2"}`}>
                      {!item.is_banned && (
                        <Button variant="danger" size="sm" className="justify-center" onClick={() => handleBanIp(item.ip, "Manual ban", 30)}>
                          Ban 30m
                        </Button>
                      )}
                      <Button variant="secondary" size="sm" className="justify-center" onClick={() => handleAddAllowlist(item.ip, "Live IP")}>
                        Allowlist
                      </Button>
                    </div>
                  )}
                </div>
              ))
            )}
          </div>
        </>
      )}

      {/* Active Bans */}
      {tab === "bans" && (
        <div className="space-y-4">
          <Frame className="p-4">
            <div className="flex flex-col md:flex-row items-stretch md:items-center gap-2.5">
              <input
                type="text"
                value={banIpInput}
                onChange={(e) => setBanIpInput(e.target.value)}
                placeholder="Public IP (e.g. 203.0.113.42)"
                className="nf-input font-mono text-xs w-full md:w-52"
              />
              <input
                type="text"
                value={banReasonInput}
                onChange={(e) => setBanReasonInput(e.target.value)}
                placeholder="Reason (optional)"
                className="nf-input text-xs w-full md:flex-1"
              />
              <input
                type="number"
                min={5}
                max={1440}
                value={banDurationInput}
                onChange={(e) => setBanDurationInput(e.target.value)}
                className="nf-input font-mono tabular-nums text-xs w-full md:w-24"
                aria-label="Duration minutes"
              />
              <Button
                variant="danger"
                size="sm"
                disabled={!banIpInput.trim()}
                onClick={() => handleBanIp(banIpInput, banReasonInput, Number(banDurationInput) || 30)}
              >
                <Ban size={12} className="shrink-0" />
                <span>Ban IP</span>
              </Button>
            </div>
          </Frame>

          <Frame className="hidden md:block overflow-x-auto">
            <table className="w-full text-left border-collapse text-xs">
              <thead>
                <tr className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                  <th className="py-2.5 px-4 whitespace-nowrap">IP Address</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">Reason</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">Source</th>
                  <th className="py-2.5 px-3 whitespace-nowrap">Expires</th>
                  <th className="py-2.5 px-4 whitespace-nowrap text-right">Action</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[var(--dd-border)]">
                {filteredBans.length === 0 ? (
                  <tr>
                    <td colSpan={5} className="py-8 px-4 text-center text-[var(--dd-muted)]">
                      No active IP bans.
                    </td>
                  </tr>
                ) : (
                  filteredBans.map((b) => (
                    <tr key={b.id} className="hover:bg-[var(--dd-surface-hover)]">
                      <td className="py-3 px-4 font-mono tabular-nums text-[var(--dd-ink)]">{b.ip}</td>
                      <td className="py-3 px-3 text-[var(--dd-muted)]">{b.reason}</td>
                      <td className="py-3 px-3"><LedgerTag variant={b.source === "auto_flood" ? "crimson" : "amber"}>{formatBanSource(b.source)}</LedgerTag></td>
                      <td className="py-3 px-3 font-mono tabular-nums text-[var(--dd-muted)]">{formatExpiry(b.expires_at)}</td>
                      <td className="py-3 px-4 text-right">
                        <Button variant="success" size="sm" onClick={() => handleUnbanIp(b.ip)}>
                          Unban
                        </Button>
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </Frame>

          <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-xl border border-[var(--dd-border)] bg-[var(--dd-surface)] overflow-hidden">
            {filteredBans.length === 0 ? (
              <div className="p-6 text-center text-xs text-[var(--dd-muted)]">No active IP bans.</div>
            ) : (
              filteredBans.map((b) => (
                <div key={b.id} className="p-3.5 space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono text-xs font-semibold text-[var(--dd-ink)]">{b.ip}</span>
                    <LedgerTag variant={b.source === "auto_flood" ? "crimson" : "amber"}>{formatBanSource(b.source)}</LedgerTag>
                  </div>
                  <div className="text-xs text-[var(--dd-muted)] break-words">{b.reason}</div>
                  <div className="pt-2 border-t border-[var(--dd-border)] flex items-center justify-between gap-2">
                    <span className="text-[11px] font-mono tabular-nums text-[var(--dd-muted)]">{formatExpiry(b.expires_at)}</span>
                    <Button variant="success" size="sm" onClick={() => handleUnbanIp(b.ip)}>Unban</Button>
                  </div>
                </div>
              ))
            )}
          </div>
        </div>
      )}

      {/* App Rate Limits */}
      {tab === "apps" && (
        <>
        <Frame className="hidden md:block overflow-x-auto">
          <table className="w-full text-left border-collapse text-xs">
            <thead>
              <tr className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                <th className="py-2.5 px-4 whitespace-nowrap">App</th>
                <th className="py-2.5 px-3 whitespace-nowrap">Live RPM</th>
                <th className="py-2.5 px-3 whitespace-nowrap">Rate Limit (Avg / Burst)</th>
                <th className="py-2.5 px-3 whitespace-nowrap">Error %</th>
                <th className="py-2.5 px-3 whitespace-nowrap">RX / TX</th>
                <th className="py-2.5 px-4 whitespace-nowrap text-right">Action</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[var(--dd-border)]">
              {filteredApps.length === 0 ? (
                <tr>
                  <td colSpan={6} className="py-8 px-4 text-center text-[var(--dd-muted)]">
                    No deployed apps found.
                  </td>
                </tr>
              ) : (
                filteredApps.map((app) => (
                  <tr key={app.project_slug} className="hover:bg-[var(--dd-surface-hover)]">
                    <td className="py-3 px-4">
                      <div className="font-semibold text-[var(--dd-ink)]">{app.name}</div>
                      <div className="text-[11px] font-mono text-[var(--dd-muted)]">
                        {app.compose_mode === "custom_compose" ? "custom compose" : app.compose_mode.replace("_", " ")}
                      </div>
                    </td>
                    <td className="py-3 px-3 font-mono tabular-nums text-[var(--dd-ink)]">{app.requests_per_min}</td>
                    <td className="py-3 px-3 font-mono tabular-nums">
                      <LedgerTag variant={app.policy.rate_limit_enabled !== 0 ? "teal" : "slate"}>
                        {app.policy.rate_limit_enabled !== 0
                          ? `${app.policy.rate_limit_avg}/s · burst ${app.policy.rate_limit_burst}`
                          : "Disabled"}
                      </LedgerTag>
                    </td>
                    <td className="py-3 px-3 font-mono tabular-nums text-[var(--dd-muted)]">
                      {app.error_percent.toFixed(1)}%
                    </td>
                    <td className="py-3 px-3 font-mono tabular-nums text-[11px] text-[var(--dd-muted)] whitespace-nowrap">
                      {formatBytes(app.rx_bytes_per_sec)}/s · {formatBytes(app.tx_bytes_per_sec)}/s
                    </td>
                    <td className="py-3 px-4 text-right">
                      <Button variant="secondary" size="sm" onClick={() => openAppModal(app)}>
                        <SlidersHorizontal size={12} className="shrink-0" />
                        <span>Configure</span>
                      </Button>
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </Frame>

        <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-xl border border-[var(--dd-border)] bg-[var(--dd-surface)] overflow-hidden">
          {filteredApps.length === 0 ? (
            <div className="p-6 text-center text-xs text-[var(--dd-muted)]">No deployed apps found.</div>
          ) : (
            filteredApps.map((app) => (
              <div key={app.project_slug} className="p-3.5 space-y-2">
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-sm font-semibold text-[var(--dd-ink)] truncate">{app.name}</div>
                    <div className="text-[11px] font-mono text-[var(--dd-muted)]">{app.requests_per_min} rpm · {app.error_percent.toFixed(1)}% err</div>
                  </div>
                  <LedgerTag variant={app.policy.rate_limit_enabled !== 0 ? "teal" : "slate"} className="shrink-0">
                    {app.policy.rate_limit_enabled !== 0 ? `${app.policy.rate_limit_avg}/s` : "Off"}
                  </LedgerTag>
                </div>
                <div className="pt-2 border-t border-[var(--dd-border)] flex items-center justify-between gap-2 text-[11px] font-mono tabular-nums text-[var(--dd-muted)]">
                  <span>{formatBytes(app.rx_bytes_per_sec)}/s RX · {formatBytes(app.tx_bytes_per_sec)}/s TX</span>
                  <Button variant="secondary" size="sm" onClick={() => openAppModal(app)}>Configure</Button>
                </div>
              </div>
            ))
          )}
        </div>
        </>
      )}

      {/* Allowlist */}
      {tab === "allowlist" && (
        <div className="space-y-4">
          <div className="rounded-lg border border-[var(--dd-border)] border-l-[3px] border-l-[var(--dd-emerald)] bg-[var(--dd-surface)] px-4 py-3 text-xs text-[var(--dd-muted)]">
            Built-in protections always prevent banning loopback (<code className="font-mono">127.0.0.0/8</code>, <code className="font-mono">::1</code>), LAN/Docker bridges (<code className="font-mono">10/8</code>, <code className="font-mono">172.16/12</code>, <code className="font-mono">192.168/16</code>), and Tailscale (<code className="font-mono">100.64.0.0/10</code>).
          </div>
          <Frame className="p-4">
            <div className="flex flex-col md:flex-row items-stretch md:items-center gap-2.5">
              <input
                type="text"
                value={allowInput}
                onChange={(e) => setAllowInput(e.target.value)}
                placeholder="IP or CIDR (e.g. 203.0.113.5 or 198.51.100.0/24)"
                className="nf-input font-mono text-xs w-full md:flex-1"
              />
              <input
                type="text"
                value={allowNote}
                onChange={(e) => setAllowNote(e.target.value)}
                placeholder="Note (e.g. Office / Home IP)"
                className="nf-input text-xs w-full md:w-64"
              />
              <Button variant="primary" size="sm" disabled={!allowInput.trim()} onClick={() => handleAddAllowlist(allowInput, allowNote)}>
                <Plus size={12} className="shrink-0" />
                <span>Add</span>
              </Button>
            </div>
          </Frame>
          <Frame className="divide-y divide-[var(--dd-border)]">
            {(data?.allowlist ?? []).length === 0 ? (
              <div className="p-6 text-center text-xs text-[var(--dd-muted)]">No custom allowlist entries yet.</div>
            ) : (
              (data?.allowlist ?? []).map((entry) => (
                <div key={entry.id} className="px-4 py-3 flex items-center justify-between gap-3 text-xs">
                  <div>
                    <div className="font-mono font-semibold text-[var(--dd-ink)]">{entry.cidr_or_ip}</div>
                    {entry.note && <div className="text-[var(--dd-muted)] mt-0.5">{entry.note}</div>}
                  </div>
                  <Button variant="danger" size="sm" onClick={() => handleRemoveAllowlist(entry.id)}>
                    <Trash2 size={12} className="shrink-0" />
                    <span>Remove</span>
                  </Button>
                </div>
              ))
            )}
          </Frame>
        </div>
      )}

      {/* Collapsible Global Policy */}
      <Frame className="overflow-hidden">
        <button
          type="button"
          onClick={() => setGlobalOpen((v) => !v)}
          className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--dd-surface-hover)] cursor-pointer"
        >
          <div>
            <div className="text-sm font-semibold text-[var(--dd-ink)]">Global Traffic Policy</div>
            <div className="text-xs text-[var(--dd-muted)]">
              Traefik log/ban file paths, auto-ban thresholds, duration, and network burst limit.
            </div>
          </div>
          {globalOpen ? <ChevronUp size={16} className="text-[var(--dd-muted)] shrink-0" /> : <ChevronDown size={16} className="text-[var(--dd-muted)] shrink-0" />}
        </button>

        {globalOpen && cfgDraft && (
          <div className="border-t border-[var(--dd-border)] p-4 space-y-4 bg-[var(--dd-well)] text-xs">
            <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
              <label className="flex items-center gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] px-3 py-2.5 cursor-pointer">
                <input type="checkbox" checked={cfgDraft.enabled} onChange={(e) => setCfgDraft({ ...cfgDraft, enabled: e.target.checked })} />
                <span className="font-medium text-[var(--dd-ink)]">Watcher Enabled</span>
              </label>
              <label className="flex items-center gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] px-3 py-2.5 cursor-pointer">
                <input type="checkbox" checked={cfgDraft.auto_ban_enabled} onChange={(e) => setCfgDraft({ ...cfgDraft, auto_ban_enabled: e.target.checked })} />
                <span className="font-medium text-[var(--dd-ink)]">Auto-Ban Offending IPs</span>
              </label>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Ban Threshold (non-static req/min)</div>
                <input type="number" value={cfgDraft.default_ip_ban_threshold_per_min} onChange={(e) => setCfgDraft({ ...cfgDraft, default_ip_ban_threshold_per_min: Number(e.target.value) })} className="nf-input w-full font-mono tabular-nums" />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">429 Ban Threshold (req/min)</div>
                <input type="number" value={cfgDraft.default_ip_ban_429_threshold_per_min} onChange={(e) => setCfgDraft({ ...cfgDraft, default_ip_ban_429_threshold_per_min: Number(e.target.value) })} className="nf-input w-full font-mono tabular-nums" />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Ban Duration (min)</div>
                <input type="number" value={cfgDraft.default_ban_duration_mins} onChange={(e) => setCfgDraft({ ...cfgDraft, default_ban_duration_mins: Number(e.target.value) })} className="nf-input w-full font-mono tabular-nums" />
              </div>
              <div>
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Network RX Burst (MB/s)</div>
                <input type="number" value={cfgDraft.net_rx_burst_mb_per_sec} onChange={(e) => setCfgDraft({ ...cfgDraft, net_rx_burst_mb_per_sec: Number(e.target.value) })} className="nf-input w-full font-mono tabular-nums" />
              </div>
              <div className="sm:col-span-2">
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Traefik Access Log Path</div>
                <input type="text" value={cfgDraft.traefik_access_log_path} onChange={(e) => setCfgDraft({ ...cfgDraft, traefik_access_log_path: e.target.value })} className="nf-input w-full font-mono" />
              </div>
              <div className="sm:col-span-2">
                <div className="text-[11px] text-[var(--dd-muted)] mb-1">Traefik Dynamic Bans File Path</div>
                <input type="text" value={cfgDraft.traefik_bans_file_path} onChange={(e) => setCfgDraft({ ...cfgDraft, traefik_bans_file_path: e.target.value })} className="nf-input w-full font-mono" />
              </div>
            </div>
            <div className="flex justify-end">
              <Button variant="primary" size="sm" disabled={savingCfg} onClick={handleSaveConfig}>
                {savingCfg ? "Saving..." : "Save Global Policy"}
              </Button>
            </div>
          </div>
        )}
      </Frame>

      {/* Per-App Rate Limit Modal */}
      {editingApp && (
        <div
          className="fixed inset-0 z-50 bg-[#141418]/65 flex items-center justify-center p-4"
          role="dialog"
          aria-modal="true"
          onClick={(e) => {
            if (e.target === e.currentTarget) {
              activeAppRef.current = null;
              setEditingApp(null);
            }
          }}
        >
          <div className="w-full max-w-lg rounded-xl border border-[var(--dd-border-strong)] bg-[var(--dd-surface)] shadow-xl overflow-hidden max-h-[90vh] flex flex-col">
            <div className="flex items-center justify-between px-4 py-3 border-b border-[var(--dd-border)]">
              <div className="min-w-0">
                <div className="text-sm font-semibold text-[var(--dd-ink)] truncate">{editingApp.name}</div>
                <div className="text-[11px] text-[var(--dd-muted)]">Per-app Traefik rate limit &amp; anomaly policy</div>
              </div>
              <button
                type="button"
                aria-label="Close modal"
                onClick={() => {
                  activeAppRef.current = null;
                  setEditingApp(null);
                }}
                className="text-[var(--dd-muted)] hover:text-[var(--dd-ink)] cursor-pointer shrink-0"
              >
                <X size={16} />
              </button>
            </div>
            <div className="p-4 space-y-4 overflow-y-auto text-xs">
              <RpmSparkline points={history} />
              <div className="grid grid-cols-2 gap-3">
                <label className="col-span-2 flex items-center gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-3 cursor-pointer">
                  <input type="checkbox" checked={rlEnabled} onChange={(e) => setRlEnabled(e.target.checked)} />
                  <span className="font-semibold text-[var(--dd-ink)]">Enable Traefik v3 rateLimit (keyed on CF-Connecting-IP)</span>
                </label>
                <div>
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Average (req/s)</div>
                  <input type="number" min={1} max={5000} value={rlAvg} onChange={(e) => setRlAvg(e.target.value)} className="nf-input w-full font-mono tabular-nums" />
                </div>
                <div>
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Burst</div>
                  <input type="number" min={1} max={10000} value={rlBurst} onChange={(e) => setRlBurst(e.target.value)} className="nf-input w-full font-mono tabular-nums" />
                </div>
                <div>
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Ban RPM (blank = global)</div>
                  <input type="number" value={banRpm} onChange={(e) => setBanRpm(e.target.value)} className="nf-input w-full font-mono tabular-nums" />
                </div>
                <div>
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Ban 429/min (blank = global)</div>
                  <input type="number" value={ban429} onChange={(e) => setBan429(e.target.value)} className="nf-input w-full font-mono tabular-nums" />
                </div>
                <div className="col-span-2">
                  <div className="text-[11px] text-[var(--dd-muted)] mb-1">Error Spike % (blank = global)</div>
                  <input type="number" value={errPct} onChange={(e) => setErrPct(e.target.value)} className="nf-input w-full font-mono tabular-nums" />
                </div>
                <label className="col-span-2 flex items-center gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-3 cursor-pointer">
                  <input type="checkbox" checked={autoBanApp} onChange={(e) => setAutoBanApp(e.target.checked)} />
                  <span className="font-medium text-[var(--dd-ink)]">Allow auto-ban for floods on this app</span>
                </label>
              </div>
              <p className="text-[11px] text-[var(--dd-muted)]">
                Redeploy the app after saving to apply updated Traefik v3 rate-limit labels{editingApp.compose_mode === "custom_compose" ? " (via auto-generated override file)." : "."}
              </p>
            </div>
            <div className="px-4 py-3 border-t border-[var(--dd-border)] bg-[var(--dd-well)] flex justify-end gap-2">
              <Button
                variant="secondary"
                size="sm"
                onClick={() => {
                  activeAppRef.current = null;
                  setEditingApp(null);
                }}
              >
                Cancel
              </Button>
              <Button variant="primary" size="sm" disabled={savingPolicy} onClick={handleSaveAppPolicy}>
                {savingPolicy ? "Saving..." : "Save Policy"}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
