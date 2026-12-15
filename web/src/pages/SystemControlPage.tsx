import { useCallback, useEffect, useMemo, useState } from "react";
import { useSearchParams } from "react-router-dom";
import {
  AlertTriangle,
  ArchiveRestore,
  BatteryCharging,
  Bluetooth,
  CheckCircle2,
  Cpu,
  DownloadCloud,
  Fan,
  HardDrive,
  Laptop,
  Monitor,
  PlugZap,
  Power,
  RefreshCw,
  RotateCcw,
  Search,
  Server,
  ShieldAlert,
  ShieldCheck,
  Stethoscope,
  TerminalSquare,
  Trash2,
  Wifi,
  Zap,
} from "lucide-react";
import {
  apiFetch,
  HostProcessItem,
  PowerAutomationConfig,
  SnapshotManifest,
  SystemActionResponse,
  SystemOverview,
  SystemOverviewResponse,
  SystemServiceItem,
  UpdateStatusResponse,
} from "../lib/api";
import {
  Button,
  CopyChip,
  Frame,
  LedgerTag,
  SlidingTabs,
  useToast,
} from "../components/InkPrimitives";
import { ProgressMetricCard } from "../components/ProgressMetricCard";

type SystemTab = "power" | "performance" | "services" | "host" | "updates";

function formatProfileLabel(raw: string): string {
  switch (raw) {
    case "power-saver":
      return "Power Saver";
    case "balanced":
      return "Balanced";
    case "performance":
      return "Performance";
    default:
      return raw.replace(/-/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
  }
}

function formatGovernorLabel(raw: string): string {
  switch (raw) {
    case "powersave":
      return "Power Save";
    case "schedutil":
      return "Schedutil";
    case "performance":
      return "Performance";
    case "ondemand":
      return "On-Demand";
    case "conservative":
      return "Conservative";
    case "userspace":
      return "Userspace";
    default:
      return raw;
  }
}

function formatBatteryStatus(status: string): {
  label: string;
  variant: "emerald" | "amber" | "crimson" | "teal" | "slate";
} {
  const s = status.toLowerCase();
  if (s === "charging") return { label: "Charging", variant: "emerald" };
  if (s === "full") return { label: "Full", variant: "teal" };
  if (s === "not charging") return { label: "Threshold Hold", variant: "teal" };
  if (s === "discharging") return { label: "Discharging", variant: "amber" };
  return { label: status || "Unknown", variant: "slate" };
}

function formatServiceState(state: string): {
  label: string;
  variant: "emerald" | "amber" | "crimson" | "slate";
} {
  const s = state.toLowerCase();
  if (s === "active") return { label: "Running", variant: "emerald" };
  if (s === "activating" || s === "reloading" || s === "deactivating") {
    return { label: "Transitioning", variant: "amber" };
  }
  if (s === "failed") return { label: "Failed", variant: "crimson" };
  if (s === "inactive") return { label: "Stopped", variant: "slate" };
  return { label: state, variant: "slate" };
}

function formatProcessStatus(raw: string): string {
  const s = raw.toLowerCase();
  if (s.includes("run")) return "Running";
  if (s.includes("sleep")) return "Sleeping";
  if (s.includes("idle")) return "Idle";
  if (s.includes("stop")) return "Stopped";
  if (s.includes("zombie")) return "Zombie";
  return raw;
}

function formatBytesHuman(bytes: number): string {
  if (!bytes || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(0)} KB`;
  return `${(kb / 1024).toFixed(1)} MB`;
}

function formatSnapshotReason(reason: string): {
  label: string;
  variant: "emerald" | "amber" | "cyan" | "slate";
} {
  switch (reason) {
    case "pre-update":
      return { label: "Pre-Update", variant: "cyan" };
    case "pre-rollback":
      return { label: "Pre-Rollback", variant: "amber" };
    default:
      return { label: "Manual", variant: "slate" };
  }
}

export function SystemControlPage() {
  const { pushToast } = useToast();
  const [searchParams, setSearchParams] = useSearchParams();
  const initialTab = (() => {
    const t = searchParams.get("tab");
    if (t === "performance" || t === "services" || t === "host" || t === "updates") {
      return t;
    }
    return "power";
  })();
  const [tab, setTabState] = useState<SystemTab>(initialTab);
  const setTab = useCallback(
    (next: SystemTab) => {
      setTabState(next);
      setSearchParams(next === "power" ? {} : { tab: next }, { replace: true });
    },
    [setSearchParams]
  );
  const [data, setData] = useState<SystemOverviewResponse | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);

  // Updates & Recovery state
  const [updateStatus, setUpdateStatus] = useState<UpdateStatusResponse | null>(null);
  const [rollbackModal, setRollbackModal] = useState<SnapshotManifest | null>(null);
  const [rollbackBinaryOnly, setRollbackBinaryOnly] = useState(false);

  // Battery threshold inputs
  const [startThreshold, setStartThreshold] = useState(40);
  const [endThreshold, setEndThreshold] = useState(80);
  const [thresholdsDirty, setThresholdsDirty] = useState(false);

  // Backlight slider
  const [backlightPct, setBacklightPct] = useState(50);
  const [backlightDirty, setBacklightDirty] = useState(false);

  // Automation form
  const [automation, setAutomation] = useState<PowerAutomationConfig>({
    ac_loss_power_saver: false,
    ac_loss_disable_turbo: false,
    ac_restore_balanced: false,
    critical_battery_shutdown: false,
    critical_battery_percent: 10,
  });
  const [automationDirty, setAutomationDirty] = useState(false);

  // Services & Journal
  const [services, setServices] = useState<SystemServiceItem[]>([]);
  const [svcQuery, setSvcQuery] = useState("");
  const [showAllServices, setShowAllServices] = useState(false);
  const [journalUnit, setJournalUnit] = useState<string | null>(null);
  const [journalLines, setJournalLines] = useState(120);
  const [journalText, setJournalText] = useState("");
  const [journalLoading, setJournalLoading] = useState(false);

  // Processes
  const [processes, setProcesses] = useState<HostProcessItem[]>([]);
  const [procSort, setProcSort] = useState<"cpu" | "mem">("cpu");
  const [procQuery, setProcQuery] = useState("");

  // Host power confirmation modal
  const [powerModal, setPowerModal] = useState<{
    action: "reboot" | "poweroff" | "reboot-now" | "poweroff-now";
    title: string;
    description: string;
  } | null>(null);
  const [confirmHostname, setConfirmHostname] = useState("");

  const syncFromOverview = useCallback(
    (ov: SystemOverview) => {
      if (!thresholdsDirty && ov.battery) {
        if (ov.battery.start_threshold !== null) setStartThreshold(ov.battery.start_threshold);
        if (ov.battery.end_threshold !== null) setEndThreshold(ov.battery.end_threshold);
      }
      if (!backlightDirty && ov.backlight) {
        setBacklightPct(ov.backlight.percent);
      }
      if (!automationDirty) {
        setAutomation(ov.automation);
      }
    },
    [thresholdsDirty, backlightDirty, automationDirty]
  );

  const loadOverview = useCallback(
    async (refreshProbe = false) => {
      try {
        const res = await apiFetch<SystemOverviewResponse>(
          `/api/v1/system/overview${refreshProbe ? "?refresh_probe=true" : ""}`
        );
        setData(res);
        syncFromOverview(res.overview);
      } catch (e: unknown) {
        pushToast(e instanceof Error ? e.message : "Failed to load system status", "error");
      }
    },
    [pushToast, syncFromOverview]
  );

  const loadServices = useCallback(async () => {
    try {
      const params = new URLSearchParams({
        q: svcQuery,
        all: String(showAllServices),
      });
      const list = await apiFetch<SystemServiceItem[]>(`/api/v1/system/services?${params.toString()}`);
      setServices(list);
    } catch {
      // ignore background refresh error
    }
  }, [svcQuery, showAllServices]);

  const loadProcesses = useCallback(async () => {
    try {
      const params = new URLSearchParams({
        sort: procSort,
        q: procQuery,
      });
      const list = await apiFetch<HostProcessItem[]>(`/api/v1/system/processes?${params.toString()}`);
      setProcesses(list);
    } catch {
      // ignore background refresh error
    }
  }, [procSort, procQuery]);

  useEffect(() => {
    const t = searchParams.get("tab");
    if (t === "power" || t === "performance" || t === "services" || t === "host" || t === "updates") {
      setTabState(t);
    }
  }, [searchParams]);

  const loadUpdateStatus = useCallback(async (force = false) => {
    try {
      const res = await apiFetch<UpdateStatusResponse>(
        `/api/v1/system/update/status${force ? "?force=true" : ""}`
      );
      setUpdateStatus(res);
    } catch {
      // non-fatal
    }
  }, []);

  useEffect(() => {
    loadOverview(false);
    loadUpdateStatus(false);
    const timer = setInterval(() => {
      if (!document.hidden) loadOverview(false);
    }, 5000);
    return () => clearInterval(timer);
  }, [loadOverview, loadUpdateStatus]);

  useEffect(() => {
    if (tab !== "updates") return;
    loadUpdateStatus(false);
    const timer = setInterval(() => {
      if (!document.hidden) loadUpdateStatus(false);
    }, 4000);
    return () => clearInterval(timer);
  }, [tab, loadUpdateStatus]);

  useEffect(() => {
    if (tab !== "services") return;
    loadServices();
    loadProcesses();
    const timer = setInterval(() => {
      if (!document.hidden) {
        loadServices();
        loadProcesses();
      }
    }, 4000);
    return () => clearInterval(timer);
  }, [tab, loadServices, loadProcesses]);

  const runAction = async (
    key: string,
    url: string,
    init: RequestInit,
    onDone?: (res: SystemActionResponse) => void
  ) => {
    setBusyKey(key);
    try {
      const res = await apiFetch<SystemActionResponse>(url, init);
      setData((prev) => (prev ? { ...prev, overview: res.overview } : prev));
      syncFromOverview(res.overview);
      pushToast(res.message || "Applied");
      onDone?.(res);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Action failed", "error");
    } finally {
      setBusyKey(null);
    }
  };

  const fetchJournal = async (unit: string, lines = journalLines) => {
    setJournalUnit(unit);
    setJournalLoading(true);
    try {
      const params = new URLSearchParams({ unit, lines: String(lines) });
      const res = await apiFetch<{ unit: string; logs: string }>(
        `/api/v1/system/journal?${params.toString()}`
      );
      setJournalText(res.logs || "No journal entries returned.");
    } catch (e: unknown) {
      setJournalText(e instanceof Error ? e.message : "Failed to read journal logs");
    } finally {
      setJournalLoading(false);
    }
  };

  const batterySeries = useMemo(() => {
    if (!data?.overview.battery) return [];
    const pts = data.battery_samples
      .filter((s) => s.battery_percent !== null && s.battery_percent !== undefined)
      .map((s) => ({
        value: Number(s.battery_percent),
        date: s.recorded_at,
      }));
    pts.push({ value: data.overview.battery.percent, date: "Live" });
    return pts;
  }, [data]);

  if (!data) {
    return <div className="h-64 nf-paper animate-pulse" />;
  }

  const ov = data.overview;
  const controlsReady = ov.capabilities.is_linux && ov.helper_installed;
  const bat = ov.battery;
  const batStatus = bat ? formatBatteryStatus(bat.status) : null;

  return (
    <div className="space-y-5">
      {/* Top Host & Privilege Summary Bar */}
      <Frame className="p-4 sm:p-5 space-y-3">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
          <div className="min-w-0 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-sm font-semibold text-[var(--dd-ink)] font-mono truncate">
                {ov.hostname}
              </h2>
              <LedgerTag variant={controlsReady ? "emerald" : "amber"} dot>
                {controlsReady
                  ? "Controls Ready"
                  : ov.capabilities.is_linux
                    ? "Read-Only Mode"
                    : "Non-Linux Dev Host"}
              </LedgerTag>
              {ov.ac_online !== null && (
                <LedgerTag variant={ov.ac_online ? "emerald" : "amber"} dot>
                  {ov.ac_online ? "AC Connected" : "On Battery"}
                </LedgerTag>
              )}
            </div>
            <p className="text-xs text-[var(--dd-muted)] font-mono tabular-nums break-words">
              {ov.platform} · kernel {ov.kernel} · uptime {ov.uptime_human}
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2 shrink-0">
            <Button
              size="sm"
              variant="secondary"
              disabled={busyKey === "probe"}
              onClick={async () => {
                setBusyKey("probe");
                await loadOverview(true);
                setBusyKey(null);
                pushToast("System status refreshed");
              }}
            >
              <RefreshCw
                className={`h-3.5 w-3.5 shrink-0 ${busyKey === "probe" ? "animate-spin" : ""}`}
              />
              <span>Re-check</span>
            </Button>
          </div>
        </div>

        {/* Setup Callout when Linux helper isn't installed yet */}
        {ov.capabilities.is_linux && !ov.helper_installed && (
          <div className="surface-well p-3.5 space-y-2.5">
            <div className="flex items-start gap-2.5">
              <ShieldAlert className="h-4 w-4 text-[var(--dd-amber)] shrink-0 mt-0.5" />
              <div className="min-w-0 space-y-1">
                <p className="text-xs font-semibold text-[var(--dd-ink)]">
                  Enable Hardware & System Write Controls (1-Command Setup)
                </p>
                <p className="text-xs text-[var(--dd-soft)] leading-relaxed">
                  DockDeck runs unprivileged by default. Run this once on your server to install the
                  allowlisted root helper (
                  <code className="font-mono text-[11px]">/usr/local/sbin/dockdeck-sysctl-helper</code>
                  ):
                </p>
              </div>
            </div>
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] px-3 py-2">
              <code className="font-mono text-[11px] text-[var(--dd-ink)] break-all">
                {ov.install_command}
              </code>
              <CopyChip value={ov.install_command} label="Copy Command" className="shrink-0 w-full sm:w-auto justify-center" />
            </div>
            {ov.helper_error && (
              <p className="font-mono text-[11px] text-[var(--dd-muted)]">
                Probe detail: {ov.helper_error}
              </p>
            )}
          </div>
        )}

        {!ov.capabilities.is_linux && (
          <div className="surface-well p-3 flex items-start gap-2.5 text-xs text-[var(--dd-soft)]">
            <AlertTriangle className="h-4 w-4 text-[var(--dd-amber)] shrink-0 mt-0.5" />
            <span>
              You are running DockDeck on <span className="font-mono">{ov.platform}</span>. Host
              processes and Docker hygiene work locally; Linux sysfs battery, thermal, fan, and
              systemd controls activate automatically when deployed on Debian/Ubuntu.
            </span>
          </div>
        )}
      </Frame>

      {/* Section Tabs */}
      <SlidingTabs
        tabs={[
          { id: "power", label: "Power & Battery" },
          { id: "performance", label: "Performance & Radios" },
          { id: "services", label: "Services & Maintenance" },
          { id: "host", label: "Host Power" },
          {
            id: "updates",
            label: "Updates & Recovery",
            badge: updateStatus?.update_available ? "New" : undefined,
          },
        ]}
        active={tab}
        onChange={(next) => setTab(next)}
      />

      {/* ===================================================================== */}
      {/* TAB 1: POWER & BATTERY                                                */}
      {/* ===================================================================== */}
      {tab === "power" && (
        <div className="space-y-5">
          {bat ? (
            <div className="grid gap-5 lg:grid-cols-12">
              {/* Battery Live Card */}
              <Frame topAccent={bat.percent <= 20 ? "crimson" : "emerald"} className="p-4 sm:p-5 space-y-4 lg:col-span-7">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="flex items-center gap-2.5 min-w-0">
                    <BatteryCharging className="h-4 w-4 text-[var(--dd-emerald)] shrink-0" />
                    <div className="min-w-0">
                      <h3 className="text-sm font-semibold text-[var(--dd-ink)] truncate">
                        Battery ({bat.name})
                      </h3>
                      <p className="text-xs text-[var(--dd-muted)] truncate">
                        {[bat.manufacturer, bat.model_name, bat.technology].filter(Boolean).join(" · ") ||
                          "Primary Pack"}
                      </p>
                    </div>
                  </div>
                  {batStatus && (
                    <LedgerTag variant={batStatus.variant} dot>
                      {batStatus.label}
                    </LedgerTag>
                  )}
                </div>

                <div className="flex flex-wrap items-baseline justify-between gap-2">
                  <div className="text-3xl font-semibold tracking-tight text-[var(--dd-ink)] tabular-nums">
                    {bat.percent}%
                  </div>
                  <div className="font-mono text-xs text-[var(--dd-soft)] tabular-nums">
                    {bat.time_remaining_label ||
                      (bat.ac_online ? "Running on AC power" : "Power telemetry active")}
                  </div>
                </div>

                <div className="h-2.5 rounded-full bg-[var(--dd-well)] overflow-hidden border border-[var(--dd-border)]">
                  <div
                    className="h-full transition-all duration-300"
                    style={{
                      width: `${bat.percent}%`,
                      backgroundColor:
                        bat.percent <= 20
                          ? "var(--dd-crimson)"
                          : bat.percent <= 45
                            ? "var(--dd-amber)"
                            : "var(--dd-emerald)",
                    }}
                  />
                </div>

                {/* Recessed Telemetry & Health Well */}
                <div className="surface-well p-3.5 grid grid-cols-2 sm:grid-cols-4 gap-3 text-xs tabular-nums">
                  <div>
                    <div className="text-[11px] text-[var(--dd-muted)]">Power Draw</div>
                    <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                      {bat.power_watts !== null ? `${bat.power_watts.toFixed(1)} W` : "—"}
                    </div>
                  </div>
                  <div>
                    <div className="text-[11px] text-[var(--dd-muted)]">Voltage</div>
                    <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                      {bat.voltage_volts !== null ? `${bat.voltage_volts.toFixed(2)} V` : "—"}
                    </div>
                  </div>
                  <div>
                    <div className="text-[11px] text-[var(--dd-muted)]">Battery Health</div>
                    <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                      {bat.health_percent !== null ? `${bat.health_percent}%` : "—"}
                    </div>
                  </div>
                  <div>
                    <div className="text-[11px] text-[var(--dd-muted)]">Cycle Count</div>
                    <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                      {bat.cycle_count !== null ? bat.cycle_count : "—"}
                    </div>
                  </div>
                </div>

                {bat.energy_full_wh !== null && bat.energy_design_wh !== null && (
                  <p className="font-mono text-[11px] text-[var(--dd-muted)] tabular-nums">
                    Capacity: {bat.energy_now_wh?.toFixed(1) ?? "—"} Wh current ·{" "}
                    {bat.energy_full_wh.toFixed(1)} Wh full / {bat.energy_design_wh.toFixed(1)} Wh design
                  </p>
                )}
              </Frame>

              {/* Battery Charge Chart */}
              <div className="lg:col-span-5">
                <ProgressMetricCard
                  title="Battery Charge (6h)"
                  headline={`${bat.percent}%`}
                  subtitle={bat.ac_online ? "AC online" : "On battery"}
                  unit="%"
                  accent="emerald"
                  data={batterySeries}
                  fallbackValue={bat.percent}
                  deltaLabel="in 6h range"
                />
              </div>
            </div>
          ) : (
            <Frame className="p-4 sm:p-5 flex items-start gap-3">
              <PlugZap className="h-4 w-4 text-[var(--dd-teal)] shrink-0 mt-0.5" />
              <div className="space-y-1">
                <h3 className="text-sm font-semibold text-[var(--dd-ink)]">No Battery Detected</h3>
                <p className="text-xs text-[var(--dd-muted)]">
                  No Linux <code className="font-mono">/sys/class/power_supply/BAT*</code> device was
                  found on this machine. Desktop/VPS nodes run directly on mains power; lid, service,
                  CPU, and host controls below still apply where supported.
                </p>
              </div>
            </Frame>
          )}

          {/* Charge Thresholds + Lid & Backlight */}
          <div className="grid gap-5 lg:grid-cols-2">
            {/* Charge Threshold Guardrails */}
            <Frame className="p-4 sm:p-5 space-y-4">
              <div className="flex items-start justify-between gap-2">
                <div className="space-y-0.5">
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                    Charge Limit Guardrails
                  </h3>
                  <p className="text-xs text-[var(--dd-muted)]">
                    Protect a 24/7 plugged-in laptop battery from constant 100% float wear.
                  </p>
                </div>
                {bat?.start_threshold !== null && bat?.end_threshold !== null && bat && (
                  <LedgerTag variant="teal">
                    {bat.start_threshold}% – {bat.end_threshold}%
                  </LedgerTag>
                )}
              </div>

              {bat?.thresholds_supported ? (
                <>
                  <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
                    <Button
                      size="sm"
                      variant={
                        bat.start_threshold === 40 && bat.end_threshold === 80
                          ? "primary"
                          : "secondary"
                      }
                      disabled={!controlsReady || busyKey === "thresh"}
                      onClick={() => {
                        setStartThreshold(40);
                        setEndThreshold(80);
                        setThresholdsDirty(false);
                        runAction("thresh", "/api/v1/system/battery/thresholds", {
                          method: "POST",
                          body: JSON.stringify({
                            battery_name: bat.name,
                            start_threshold: 40,
                            end_threshold: 80,
                          }),
                        });
                      }}
                    >
                      Server 24/7 (40–80%)
                    </Button>
                    <Button
                      size="sm"
                      variant={
                        bat.start_threshold === 50 && bat.end_threshold === 60
                          ? "primary"
                          : "secondary"
                      }
                      disabled={!controlsReady || busyKey === "thresh"}
                      onClick={() => {
                        setStartThreshold(50);
                        setEndThreshold(60);
                        setThresholdsDirty(false);
                        runAction("thresh", "/api/v1/system/battery/thresholds", {
                          method: "POST",
                          body: JSON.stringify({
                            battery_name: bat.name,
                            start_threshold: 50,
                            end_threshold: 60,
                          }),
                        });
                      }}
                    >
                      Longevity (50–60%)
                    </Button>
                    <Button
                      size="sm"
                      variant={
                        bat.start_threshold === 95 && bat.end_threshold === 100
                          ? "primary"
                          : "secondary"
                      }
                      disabled={!controlsReady || busyKey === "thresh"}
                      onClick={() => {
                        setStartThreshold(95);
                        setEndThreshold(100);
                        setThresholdsDirty(false);
                        runAction("thresh", "/api/v1/system/battery/thresholds", {
                          method: "POST",
                          body: JSON.stringify({
                            battery_name: bat.name,
                            start_threshold: 95,
                            end_threshold: 100,
                          }),
                        });
                      }}
                    >
                      Full Travel (95–100%)
                    </Button>
                  </div>

                  {/* Visual Charging Window Bar */}
                  {startThreshold < endThreshold &&
                    startThreshold >= 20 &&
                    endThreshold <= 100 && (
                      <div className="space-y-1">
                        <div className="relative h-2 rounded-full bg-[var(--dd-well)] border border-[var(--dd-border)] overflow-hidden">
                          <div
                            className="absolute inset-y-0 bg-[var(--dd-teal)] rounded-full transition-all duration-200"
                            style={{
                              left: `${startThreshold}%`,
                              width: `${Math.max(2, endThreshold - startThreshold)}%`,
                            }}
                          />
                        </div>
                        <div className="flex justify-between font-mono text-[10px] text-[var(--dd-muted)] tabular-nums">
                          <span>0%</span>
                          <span>
                            Charges between {startThreshold}% and {endThreshold}%
                          </span>
                          <span>100%</span>
                        </div>
                      </div>
                    )}

                  <div className="surface-well p-3.5 space-y-3">
                    <div className="flex flex-col md:flex-row items-stretch md:items-end gap-3">
                      <div className="flex-1 min-w-0 space-y-1">
                        <label className="text-[11px] font-medium text-[var(--dd-ink)] block">
                          Resume Charging Below (%)
                        </label>
                        <input
                          type="number"
                          min={20}
                          max={95}
                          value={startThreshold}
                          onChange={(e) => {
                            setStartThreshold(Number(e.target.value));
                            setThresholdsDirty(true);
                          }}
                          className="nf-input w-full font-mono tabular-nums"
                        />
                        <span className="text-[10px] text-[var(--dd-muted)] block">
                          Lower floor (20–95%): starts charging below this level
                        </span>
                      </div>
                      <div className="flex-1 min-w-0 space-y-1">
                        <label className="text-[11px] font-medium text-[var(--dd-ink)] block">
                          Stop Charging At (%)
                        </label>
                        <input
                          type="number"
                          min={30}
                          max={100}
                          value={endThreshold}
                          onChange={(e) => {
                            setEndThreshold(Number(e.target.value));
                            setThresholdsDirty(true);
                          }}
                          className="nf-input w-full font-mono tabular-nums"
                        />
                        <span className="text-[10px] text-[var(--dd-muted)] block">
                          Upper cap (30–100%): stops charging at this level
                        </span>
                      </div>
                      <Button
                        variant="primary"
                        disabled={
                          !controlsReady ||
                          busyKey === "thresh" ||
                          startThreshold >= endThreshold ||
                          startThreshold < 20 ||
                          startThreshold > 95 ||
                          endThreshold < 30 ||
                          endThreshold > 100
                        }
                        onClick={() => {
                          setThresholdsDirty(false);
                          runAction("thresh", "/api/v1/system/battery/thresholds", {
                            method: "POST",
                            body: JSON.stringify({
                              battery_name: bat.name,
                              start_threshold: startThreshold,
                              end_threshold: endThreshold,
                            }),
                          });
                        }}
                      >
                        Apply & Persist
                      </Button>
                    </div>

                    {(startThreshold >= endThreshold ||
                      startThreshold < 20 ||
                      startThreshold > 95 ||
                      endThreshold < 30 ||
                      endThreshold > 100) && (
                      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-2 border-t border-[var(--dd-border)] text-xs text-[var(--dd-amber)]">
                        <span>
                          {startThreshold >= endThreshold
                            ? `Resume threshold (${startThreshold}%) must be lower than Stop cap (${endThreshold}%).`
                            : "Resume threshold must be 20–95% and Stop cap must be 30–100%."}
                        </span>
                        {startThreshold > endThreshold &&
                          endThreshold >= 20 &&
                          endThreshold <= 95 &&
                          startThreshold >= 30 &&
                          startThreshold <= 100 && (
                            <Button
                              size="sm"
                              variant="secondary"
                              onClick={() => {
                                const prevStart = startThreshold;
                                setStartThreshold(endThreshold);
                                setEndThreshold(prevStart);
                                setThresholdsDirty(true);
                              }}
                            >
                              Swap to {endThreshold}%–{startThreshold}%
                            </Button>
                          )}
                      </div>
                    )}
                  </div>
                </>
              ) : bat?.conservation_mode !== null && bat?.conservation_mode !== undefined ? (
                <div className="surface-well p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
                  <div>
                    <div className="text-xs font-semibold text-[var(--dd-ink)]">
                      Lenovo Conservation Mode
                    </div>
                    <p className="text-xs text-[var(--dd-muted)]">
                      Caps charge around 55–60% when plugged in continuously.
                    </p>
                  </div>
                  <Button
                    variant={bat.conservation_mode ? "warning" : "success"}
                    disabled={!controlsReady || busyKey === "conservation"}
                    onClick={() =>
                      runAction("conservation", "/api/v1/system/battery/thresholds", {
                        method: "POST",
                        body: JSON.stringify({ conservation_mode: !bat.conservation_mode }),
                      })
                    }
                  >
                    {bat.conservation_mode ? "Disable Conservation" : "Enable Conservation"}
                  </Button>
                </div>
              ) : (
                <div className="surface-well p-3 text-xs text-[var(--dd-muted)]">
                  Hardware charge threshold sysfs files were not exposed by this kernel/ACPI driver.
                </div>
              )}
            </Frame>

            {/* Lid Policy & Screen Backlight */}
            <Frame className="p-4 sm:p-5 space-y-4">
              <div className="flex items-start justify-between gap-2">
                <div className="flex items-center gap-2 min-w-0">
                  <Laptop className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
                  <div className="min-w-0">
                    <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                      Lid Switch & Display
                    </h3>
                    <p className="text-xs text-[var(--dd-muted)]">
                      Keep your homelab awake with the lid closed and dim or blank the screen.
                    </p>
                  </div>
                </div>
                {ov.lid_policy && (
                  <LedgerTag variant={ov.lid_policy === "ignore" ? "emerald" : "slate"}>
                    {ov.lid_policy === "ignore" ? "Keep Awake" : "Suspend on Close"}
                  </LedgerTag>
                )}
              </div>

              <div className="grid grid-cols-2 gap-2">
                <Button
                  size="sm"
                  variant={ov.lid_policy === "ignore" ? "primary" : "secondary"}
                  disabled={!controlsReady || busyKey === "lid"}
                  onClick={() =>
                    runAction("lid", "/api/v1/system/lid-policy", {
                      method: "POST",
                      body: JSON.stringify({ policy: "ignore" }),
                    })
                  }
                >
                  Keep Awake (Server)
                </Button>
                <Button
                  size="sm"
                  variant={ov.lid_policy === "suspend" ? "primary" : "secondary"}
                  disabled={!controlsReady || busyKey === "lid"}
                  onClick={() =>
                    runAction("lid", "/api/v1/system/lid-policy", {
                      method: "POST",
                      body: JSON.stringify({ policy: "suspend" }),
                    })
                  }
                >
                  Suspend on Lid Close
                </Button>
              </div>

              {ov.backlight ? (
                <div className="surface-well p-3.5 space-y-3">
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="flex items-center gap-1.5 font-medium text-[var(--dd-ink)]">
                      <Monitor className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                      <span>Backlight ({ov.backlight.device})</span>
                    </span>
                    <span className="font-mono font-semibold text-[var(--dd-ink)] tabular-nums">
                      {backlightPct}%
                    </span>
                  </div>
                  <input
                    type="range"
                    min={0}
                    max={100}
                    value={backlightPct}
                    disabled={!controlsReady}
                    onChange={(e) => {
                      setBacklightPct(Number(e.target.value));
                      setBacklightDirty(true);
                    }}
                    className="w-full accent-[var(--dd-accent)] cursor-pointer"
                  />
                  <div className="grid grid-cols-2 sm:flex sm:items-center gap-2">
                    <Button
                      size="sm"
                      variant="primary"
                      disabled={!controlsReady || busyKey === "backlight"}
                      onClick={() => {
                        setBacklightDirty(false);
                        runAction("backlight", "/api/v1/system/backlight", {
                          method: "POST",
                          body: JSON.stringify({
                            device: ov.backlight!.device,
                            percent: backlightPct,
                          }),
                        });
                      }}
                    >
                      Set Brightness
                    </Button>
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={!controlsReady || busyKey === "backlight"}
                      onClick={() => {
                        setBacklightPct(0);
                        setBacklightDirty(false);
                        runAction("backlight", "/api/v1/system/backlight", {
                          method: "POST",
                          body: JSON.stringify({
                            device: ov.backlight!.device,
                            percent: 0,
                          }),
                        });
                      }}
                    >
                      Screen Off (0%)
                    </Button>
                  </div>
                </div>
              ) : (
                <div className="surface-well p-3 text-xs text-[var(--dd-muted)]">
                  No <code className="font-mono">/sys/class/backlight</code> device detected.
                </div>
              )}
            </Frame>
          </div>

          {/* Power Automation Guard */}
          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Zap className="h-4 w-4 text-[var(--dd-amber)] shrink-0" />
                <div>
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                    AC-Loss & Critical Battery Automation
                  </h3>
                  <p className="text-xs text-[var(--dd-muted)]">
                    Opt-in background watchdog (checks every 15s) to stretch battery runtime during
                    power outages.
                  </p>
                </div>
              </div>
              <Button
                size="sm"
                variant="primary"
                disabled={busyKey === "automation"}
                onClick={() => {
                  setAutomationDirty(false);
                  runAction("automation", "/api/v1/system/automation", {
                    method: "PUT",
                    body: JSON.stringify(automation),
                  });
                }}
              >
                Save Rules
              </Button>
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <label className="nf-card p-3 flex items-start gap-2.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={automation.ac_loss_power_saver}
                  onChange={(e) => {
                    setAutomation((a) => ({ ...a, ac_loss_power_saver: e.target.checked }));
                    setAutomationDirty(true);
                  }}
                  className="mt-0.5 accent-[var(--dd-accent)]"
                />
                <span className="text-xs">
                  <span className="font-semibold text-[var(--dd-ink)] block">
                    Switch to Power Saver on AC loss
                  </span>
                  <span className="text-[var(--dd-muted)]">
                    Automatically drops power profile when unplugged.
                  </span>
                </span>
              </label>

              <label className="nf-card p-3 flex items-start gap-2.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={automation.ac_loss_disable_turbo}
                  onChange={(e) => {
                    setAutomation((a) => ({ ...a, ac_loss_disable_turbo: e.target.checked }));
                    setAutomationDirty(true);
                  }}
                  className="mt-0.5 accent-[var(--dd-accent)]"
                />
                <span className="text-xs">
                  <span className="font-semibold text-[var(--dd-ink)] block">
                    Disable Turbo Boost on battery
                  </span>
                  <span className="text-[var(--dd-muted)]">
                    Caps peak boost clocks on battery and restores them on AC.
                  </span>
                </span>
              </label>

              <label className="nf-card p-3 flex items-start gap-2.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={automation.ac_restore_balanced}
                  onChange={(e) => {
                    setAutomation((a) => ({ ...a, ac_restore_balanced: e.target.checked }));
                    setAutomationDirty(true);
                  }}
                  className="mt-0.5 accent-[var(--dd-accent)]"
                />
                <span className="text-xs">
                  <span className="font-semibold text-[var(--dd-ink)] block">
                    Restore Balanced profile on AC reconnect
                  </span>
                  <span className="text-[var(--dd-muted)]">
                    Returns host performance to Balanced when wall power comes back.
                  </span>
                </span>
              </label>

              <div className="nf-card p-3 flex flex-col gap-2">
                <label className="flex items-start gap-2.5 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={automation.critical_battery_shutdown}
                    onChange={(e) => {
                      setAutomation((a) => ({
                        ...a,
                        critical_battery_shutdown: e.target.checked,
                      }));
                      setAutomationDirty(true);
                    }}
                    className="mt-0.5 accent-[var(--dd-accent)]"
                  />
                  <span className="text-xs">
                    <span className="font-semibold text-[var(--dd-ink)] block">
                      Graceful shutdown at critical battery
                    </span>
                    <span className="text-[var(--dd-muted)]">
                      Schedules a clean shutdown so SQLite & Docker containers don&apos;t suffer hard
                      power cutoffs.
                    </span>
                  </span>
                </label>
                <div className="flex items-center gap-2 pl-6">
                  <span className="text-[11px] text-[var(--dd-muted)]">Trigger below (%):</span>
                  <input
                    type="number"
                    min={5}
                    max={30}
                    value={automation.critical_battery_percent}
                    onChange={(e) => {
                      setAutomation((a) => ({
                        ...a,
                        critical_battery_percent: Number(e.target.value),
                      }));
                      setAutomationDirty(true);
                    }}
                    className="nf-input w-20 font-mono text-xs tabular-nums"
                  />
                </div>
              </div>
            </div>
          </Frame>
        </div>
      )}

      {/* ===================================================================== */}
      {/* TAB 2: PERFORMANCE, THERMALS & RADIOS                                 */}
      {/* ===================================================================== */}
      {tab === "performance" && (
        <div className="space-y-5">
          <div className="grid gap-5 lg:grid-cols-2">
            {/* Power Profile & CPU Governor */}
            <Frame className="p-4 sm:p-5 space-y-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Cpu className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                    Power Profile & CPU Frequency
                  </h3>
                </div>
                {ov.power_profile.active && (
                  <LedgerTag variant="cyan">
                    {formatProfileLabel(ov.power_profile.active)}
                  </LedgerTag>
                )}
              </div>

              {ov.power_profile.available.length > 0 ? (
                <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
                  {ov.power_profile.available.map((prof) => {
                    const active = ov.power_profile.active === prof;
                    return (
                      <Button
                        key={prof}
                        size="sm"
                        variant={active ? "primary" : "secondary"}
                        disabled={!controlsReady || busyKey === "profile"}
                        onClick={() =>
                          runAction("profile", "/api/v1/system/power-profile", {
                            method: "POST",
                            body: JSON.stringify({ profile: prof }),
                          })
                        }
                      >
                        {formatProfileLabel(prof)}
                      </Button>
                    );
                  })}
                </div>
              ) : (
                <div className="surface-well p-3 text-xs text-[var(--dd-muted)]">
                  No <code className="font-mono">powerprofilesctl</code> or ACPI platform profile
                  detected.
                </div>
              )}

              <div className="surface-well p-3.5 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                  <span className="font-medium text-[var(--dd-ink)]">CPU Scaling Governor</span>
                  <span className="font-mono text-[var(--dd-muted)] tabular-nums">
                    {ov.cpu_tuning.cur_mhz !== null ? `${ov.cpu_tuning.cur_mhz} MHz` : "—"}
                    {ov.cpu_tuning.min_mhz !== null && ov.cpu_tuning.max_mhz !== null
                      ? ` (${ov.cpu_tuning.min_mhz}–${ov.cpu_tuning.max_mhz})`
                      : ""}
                  </span>
                </div>

                {ov.cpu_tuning.available_governors.length > 0 ? (
                  <div className="flex flex-wrap gap-2">
                    {ov.cpu_tuning.available_governors.map((gov) => (
                      <Button
                        key={gov}
                        size="sm"
                        variant={ov.cpu_tuning.governor === gov ? "primary" : "secondary"}
                        disabled={!controlsReady || busyKey === "cpu"}
                        onClick={() =>
                          runAction("cpu", "/api/v1/system/cpu", {
                            method: "POST",
                            body: JSON.stringify({ governor: gov }),
                          })
                        }
                      >
                        {formatGovernorLabel(gov)}
                      </Button>
                    ))}
                  </div>
                ) : (
                  <p className="text-xs text-[var(--dd-muted)]">CPUFreq governors unavailable.</p>
                )}

                {ov.cpu_tuning.turbo_supported && (
                  <div className="pt-2 border-t border-[var(--dd-border)] flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                    <div className="text-xs">
                      <span className="font-semibold text-[var(--dd-ink)]">Turbo Boost</span>
                      <span className="text-[var(--dd-muted)] block">
                        Disable to lower fan noise and temperatures under sustained container builds.
                      </span>
                    </div>
                    <Button
                      size="sm"
                      variant={ov.cpu_tuning.turbo_enabled ? "warning" : "success"}
                      disabled={!controlsReady || busyKey === "turbo"}
                      onClick={() =>
                        runAction("turbo", "/api/v1/system/cpu", {
                          method: "POST",
                          body: JSON.stringify({ turbo_enabled: !ov.cpu_tuning.turbo_enabled }),
                        })
                      }
                    >
                      {ov.cpu_tuning.turbo_enabled ? "Disable Turbo" : "Enable Turbo"}
                    </Button>
                  </div>
                )}
              </div>
            </Frame>

            {/* Fans & Thermals */}
            <Frame className="p-4 sm:p-5 space-y-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Fan className="h-4 w-4 text-[var(--dd-teal)] shrink-0" />
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                    Fans & Thermal Sensors
                  </h3>
                </div>
                <span className="font-mono text-xs text-[var(--dd-muted)] tabular-nums">
                  {ov.thermals.length} sensors
                </span>
              </div>

              {ov.fans.length > 0 ? (
                <div className="space-y-3">
                  {ov.fans.map((f) => (
                    <div key={f.label} className="surface-well p-3 space-y-2.5">
                      <div className="flex items-center justify-between gap-2 text-xs">
                        <span className="font-semibold text-[var(--dd-ink)]">{f.label}</span>
                        <div className="flex items-center gap-2 font-mono tabular-nums">
                          {f.rpm !== null && <LedgerTag variant="teal">{f.rpm} RPM</LedgerTag>}
                          {f.level && <LedgerTag variant="slate">Level: {f.level}</LedgerTag>}
                        </div>
                      </div>

                      {f.controllable && (
                        <div className="flex flex-wrap gap-1.5 pt-1">
                          {["auto", "2", "4", "6", "7", "full-speed"].map((lvl) => (
                            <Button
                              key={lvl}
                              size="sm"
                              variant={f.level === lvl ? "primary" : "secondary"}
                              disabled={!controlsReady || busyKey === "fan"}
                              onClick={() =>
                                runAction("fan", "/api/v1/system/fan", {
                                  method: "POST",
                                  body: JSON.stringify({ level: lvl }),
                                })
                              }
                            >
                              {lvl === "auto"
                                ? "Auto"
                                : lvl === "full-speed"
                                  ? "Full Speed"
                                  : `Lvl ${lvl}`}
                            </Button>
                          ))}
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              ) : (
                <div className="surface-well p-3 text-xs text-[var(--dd-muted)]">
                  No fan RPM sensors exposed on this host.
                </div>
              )}

              {ov.thermals.length > 0 && (
                <div className="grid grid-cols-2 gap-2 pt-1">
                  {ov.thermals.map((t) => (
                    <div
                      key={t.label}
                      className="nf-card px-3 py-2 flex items-center justify-between gap-2 text-xs tabular-nums"
                    >
                      <span className="text-[var(--dd-soft)] truncate">{t.label}</span>
                      <LedgerTag variant={t.temp_c >= 82 ? "crimson" : t.temp_c >= 70 ? "amber" : "slate"}>
                        {t.temp_c.toFixed(0)}°C
                      </LedgerTag>
                    </div>
                  ))}
                </div>
              )}
            </Frame>
          </div>

          {/* Wireless Radios */}
          <Frame className="p-4 sm:p-5 space-y-3">
            <h3 className="text-sm font-semibold text-[var(--dd-ink)]">Wireless Radios (rfkill)</h3>
            {ov.radios.length === 0 ? (
              <p className="text-xs text-[var(--dd-muted)]">
                No software-controllable Wi-Fi or Bluetooth rfkill devices detected.
              </p>
            ) : (
              <div className="grid gap-3 sm:grid-cols-2">
                {ov.radios.map((r) => {
                  const Icon = r.kind === "wifi" ? Wifi : Bluetooth;
                  const blocked = r.soft_blocked || r.hard_blocked;
                  return (
                    <div
                      key={r.kind}
                      className="surface-well p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3"
                    >
                      <div className="flex items-start gap-2.5 min-w-0">
                        <Icon className="h-4 w-4 text-[var(--dd-teal)] shrink-0 mt-0.5" />
                        <div className="min-w-0 space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-xs font-semibold text-[var(--dd-ink)]">
                              {r.label}
                            </span>
                            <LedgerTag variant={blocked ? "amber" : "emerald"} dot>
                              {r.hard_blocked
                                ? "Hardware Switch Off"
                                : r.soft_blocked
                                  ? "Blocked"
                                  : "Enabled"}
                            </LedgerTag>
                          </div>
                          {r.active_default_route && (
                            <p className="text-[11px] text-[var(--dd-amber)]">
                              Active default network route — disabling may disconnect SSH/Tailscale.
                            </p>
                          )}
                        </div>
                      </div>

                      <Button
                        size="sm"
                        variant={blocked ? "success" : "danger"}
                        disabled={!controlsReady || r.hard_blocked || busyKey === `radio-${r.kind}`}
                        onClick={() => {
                          if (
                            r.kind === "wifi" &&
                            !blocked &&
                            r.active_default_route &&
                            !window.confirm(
                              "Wi-Fi is currently your active default route. Disabling it could drop your connection to DockDeck. Continue?"
                            )
                          ) {
                            return;
                          }
                          runAction(`radio-${r.kind}`, "/api/v1/system/radio", {
                            method: "POST",
                            body: JSON.stringify({ kind: r.kind, blocked: !blocked }),
                          });
                        }}
                      >
                        {blocked ? `Enable ${r.label}` : `Disable ${r.label}`}
                      </Button>
                    </div>
                  );
                })}
              </div>
            )}
          </Frame>
        </div>
      )}

      {/* ===================================================================== */}
      {/* TAB 3: SERVICES, PROCESSES & MAINTENANCE                              */}
      {/* ===================================================================== */}
      {tab === "services" && (
        <div className="space-y-5">
          {/* Storage & Memory Hygiene */}
          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <HardDrive className="h-4 w-4 text-[var(--dd-teal)] shrink-0" />
                <div>
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                    Storage & Memory Hygiene
                  </h3>
                  <p className="text-xs text-[var(--dd-muted)]">
                    Reclaim disk space safely without deleting named database or project volumes.
                  </p>
                </div>
              </div>
              <div className="flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="warning"
                  disabled={busyKey === "prune"}
                  onClick={() =>
                    runAction("prune", "/api/v1/system/maintenance/docker-prune", {
                      method: "POST",
                    })
                  }
                >
                  <Trash2 className="h-3.5 w-3.5 shrink-0" />
                  <span>Safe Docker Prune</span>
                </Button>
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={!controlsReady || busyKey === "vacuum"}
                  onClick={() =>
                    runAction("vacuum", "/api/v1/system/maintenance/journal-vacuum", {
                      method: "POST",
                      body: JSON.stringify({ size_mb: 200 }),
                    })
                  }
                >
                  Vacuum Journal (200 MB)
                </Button>
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={!controlsReady || busyKey === "caches"}
                  onClick={() =>
                    runAction("caches", "/api/v1/system/maintenance/drop-caches", {
                      method: "POST",
                    })
                  }
                >
                  Drop Page Caches
                </Button>
              </div>
            </div>

            {ov.docker_disk ? (
              <div className="grid grid-cols-2 lg:grid-cols-4 gap-3 text-xs tabular-nums">
                <div className="surface-well p-3">
                  <div className="text-[11px] text-[var(--dd-muted)]">Docker Images</div>
                  <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                    {ov.docker_disk.images_size || "0B"}
                  </div>
                  <div className="text-[11px] text-[var(--dd-muted)]">
                    Reclaimable: {ov.docker_disk.images_reclaimable || "0B"}
                  </div>
                </div>
                <div className="surface-well p-3">
                  <div className="text-[11px] text-[var(--dd-muted)]">Containers</div>
                  <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                    {ov.docker_disk.containers_size || "0B"}
                  </div>
                  <div className="text-[11px] text-[var(--dd-muted)]">
                    Reclaimable: {ov.docker_disk.containers_reclaimable || "0B"}
                  </div>
                </div>
                <div className="surface-well p-3">
                  <div className="text-[11px] text-[var(--dd-muted)]">Build Cache</div>
                  <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                    {ov.docker_disk.build_cache_size || "0B"}
                  </div>
                  <div className="text-[11px] text-[var(--dd-muted)]">
                    Reclaimable: {ov.docker_disk.build_cache_reclaimable || "0B"}
                  </div>
                </div>
                <div className="surface-well p-3">
                  <div className="text-[11px] text-[var(--dd-muted)]">Volumes (Preserved)</div>
                  <div className="font-mono font-semibold text-[var(--dd-ink)] mt-0.5">
                    {ov.docker_disk.volumes_size || "0B"}
                  </div>
                  <div className="text-[11px] text-[var(--dd-emerald)]">Protected from prune</div>
                </div>
              </div>
            ) : (
              <div className="surface-well p-3 text-xs text-[var(--dd-muted)]">
                Docker Engine disk breakdown unavailable (daemon offline).
              </div>
            )}
          </Frame>

          {/* Systemd Services */}
          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex flex-col gap-3 md:flex-row md:items-center md:justify-between">
              <div className="flex items-center gap-2">
                <Server className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
                <h3 className="text-sm font-semibold text-[var(--dd-ink)]">Systemd Services</h3>
              </div>

              <div className="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
                <div className="nf-input-group sm:w-60">
                  <Search className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                  <input
                    type="text"
                    value={svcQuery}
                    onChange={(e) => setSvcQuery(e.target.value)}
                    placeholder="Filter systemd units..."
                    className="flex-1 min-w-0 bg-transparent focus:outline-none text-xs"
                  />
                </div>
                <div className="flex gap-2">
                  <Button
                    size="sm"
                    variant={showAllServices ? "primary" : "secondary"}
                    onClick={() => setShowAllServices((v) => !v)}
                  >
                    {showAllServices ? "Showing All Units" : "Key Homelab Units"}
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={!controlsReady}
                    onClick={() => fetchJournal("system", journalLines)}
                  >
                    <TerminalSquare className="h-3.5 w-3.5 shrink-0" />
                    <span>System Log</span>
                  </Button>
                </div>
              </div>
            </div>

            {services.length === 0 ? (
              <div className="surface-well p-4 text-xs text-[var(--dd-muted)]">
                {ov.capabilities.is_linux
                  ? "No matching systemd services found."
                  : "Systemd service unit control is active on Linux hosts."}
              </div>
            ) : (
              <>
                {/* Desktop Table */}
                <div className="hidden md:block overflow-x-auto rounded-lg border border-[var(--dd-border)]">
                  <table className="w-full text-left text-xs">
                    <thead className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                      <tr>
                        <th className="px-3.5 py-2.5 whitespace-nowrap">Unit</th>
                        <th className="px-3.5 py-2.5 whitespace-nowrap">State</th>
                        <th className="px-3.5 py-2.5">Description</th>
                        <th className="px-3.5 py-2.5 text-right whitespace-nowrap">Actions</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-[var(--dd-border)] bg-[var(--dd-surface)]">
                      {services.map((s) => {
                        const st = formatServiceState(s.active_state);
                        const running = s.active_state === "active";
                        return (
                          <tr key={s.unit} className="hover:bg-[var(--dd-surface-hover)]">
                            <td className="px-3.5 py-2.5 font-mono font-semibold text-[var(--dd-ink)] whitespace-nowrap">
                              <div className="flex items-center gap-1.5">
                                <span>{s.display_name}</span>
                                {s.is_protected && (
                                  <ShieldCheck className="h-3.5 w-3.5 text-[var(--dd-amber)] shrink-0" />
                                )}
                              </div>
                            </td>
                            <td className="px-3.5 py-2.5 whitespace-nowrap">
                              <LedgerTag variant={st.variant} dot>
                                {st.label}
                              </LedgerTag>
                            </td>
                            <td className="px-3.5 py-2.5 text-[var(--dd-soft)] max-w-md truncate">
                              {s.description}
                            </td>
                            <td className="px-3.5 py-2.5 text-right whitespace-nowrap">
                              <div className="inline-flex items-center gap-1.5">
                                {!running && (
                                  <Button
                                    size="sm"
                                    variant="success"
                                    disabled={!controlsReady || busyKey === `svc-${s.unit}`}
                                    onClick={async () => {
                                      setBusyKey(`svc-${s.unit}`);
                                      try {
                                        const res = await apiFetch<{ message: string }>(
                                          `/api/v1/system/services/${encodeURIComponent(s.unit)}/start`,
                                          { method: "POST" }
                                        );
                                        pushToast(res.message);
                                        await loadServices();
                                      } catch (e: unknown) {
                                        pushToast(
                                          e instanceof Error ? e.message : "Start failed",
                                          "error"
                                        );
                                      } finally {
                                        setBusyKey(null);
                                      }
                                    }}
                                  >
                                    Start
                                  </Button>
                                )}
                                <Button
                                  size="sm"
                                  variant="warning"
                                  disabled={!controlsReady || busyKey === `svc-${s.unit}`}
                                  onClick={async () => {
                                    setBusyKey(`svc-${s.unit}`);
                                    try {
                                      const res = await apiFetch<{ message: string }>(
                                        `/api/v1/system/services/${encodeURIComponent(s.unit)}/restart`,
                                        { method: "POST" }
                                      );
                                      pushToast(res.message);
                                      await loadServices();
                                    } catch (e: unknown) {
                                      pushToast(
                                        e instanceof Error ? e.message : "Restart failed",
                                        "error"
                                      );
                                    } finally {
                                      setBusyKey(null);
                                    }
                                  }}
                                >
                                  Restart
                                </Button>
                                {running && (
                                  <Button
                                    size="sm"
                                    variant="danger"
                                    disabled={!controlsReady || busyKey === `svc-${s.unit}`}
                                    onClick={async () => {
                                      if (
                                        s.is_protected &&
                                        !window.confirm(
                                          `${s.unit} is critical for remote access or DockDeck itself. Are you sure you want to stop it?`
                                        )
                                      ) {
                                        return;
                                      }
                                      setBusyKey(`svc-${s.unit}`);
                                      try {
                                        const res = await apiFetch<{ message: string }>(
                                          `/api/v1/system/services/${encodeURIComponent(s.unit)}/stop`,
                                          { method: "POST" }
                                        );
                                        pushToast(res.message);
                                        await loadServices();
                                      } catch (e: unknown) {
                                        pushToast(
                                          e instanceof Error ? e.message : "Stop failed",
                                          "error"
                                        );
                                      } finally {
                                        setBusyKey(null);
                                      }
                                    }}
                                  >
                                    Stop
                                  </Button>
                                )}
                                <Button
                                  size="sm"
                                  variant="secondary"
                                  disabled={!controlsReady}
                                  onClick={() => fetchJournal(s.unit)}
                                >
                                  Logs
                                </Button>
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>

                {/* Mobile Stacked Feed */}
                <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)]">
                  {services.map((s) => {
                    const st = formatServiceState(s.active_state);
                    const running = s.active_state === "active";
                    return (
                      <div key={s.unit} className="p-3.5 space-y-2.5">
                        <div className="flex items-start justify-between gap-2">
                          <span className="font-mono text-sm font-semibold text-[var(--dd-ink)] break-all">
                            {s.display_name}
                          </span>
                          <LedgerTag variant={st.variant} dot className="shrink-0">
                            {st.label}
                          </LedgerTag>
                        </div>
                        {s.description && (
                          <p className="text-xs text-[var(--dd-muted)]">{s.description}</p>
                        )}
                        <div className="grid grid-cols-3 gap-2 pt-1">
                          {!running ? (
                            <Button
                              size="sm"
                              variant="success"
                              disabled={!controlsReady || busyKey === `svc-${s.unit}`}
                              onClick={async () => {
                                setBusyKey(`svc-${s.unit}`);
                                try {
                                  const res = await apiFetch<{ message: string }>(
                                    `/api/v1/system/services/${encodeURIComponent(s.unit)}/start`,
                                    { method: "POST" }
                                  );
                                  pushToast(res.message);
                                  await loadServices();
                                } catch (e: unknown) {
                                  pushToast(e instanceof Error ? e.message : "Start failed", "error");
                                } finally {
                                  setBusyKey(null);
                                }
                              }}
                            >
                              Start
                            </Button>
                          ) : (
                            <Button
                              size="sm"
                              variant="danger"
                              disabled={!controlsReady || busyKey === `svc-${s.unit}`}
                              onClick={async () => {
                                if (
                                  s.is_protected &&
                                  !window.confirm(
                                    `${s.unit} is critical for remote access or DockDeck itself. Stop it?`
                                  )
                                ) {
                                  return;
                                }
                                setBusyKey(`svc-${s.unit}`);
                                try {
                                  const res = await apiFetch<{ message: string }>(
                                    `/api/v1/system/services/${encodeURIComponent(s.unit)}/stop`,
                                    { method: "POST" }
                                  );
                                  pushToast(res.message);
                                  await loadServices();
                                } catch (e: unknown) {
                                  pushToast(e instanceof Error ? e.message : "Stop failed", "error");
                                } finally {
                                  setBusyKey(null);
                                }
                              }}
                            >
                              Stop
                            </Button>
                          )}
                          <Button
                            size="sm"
                            variant="warning"
                            disabled={!controlsReady || busyKey === `svc-${s.unit}`}
                            onClick={async () => {
                              setBusyKey(`svc-${s.unit}`);
                              try {
                                const res = await apiFetch<{ message: string }>(
                                  `/api/v1/system/services/${encodeURIComponent(s.unit)}/restart`,
                                  { method: "POST" }
                                );
                                pushToast(res.message);
                                await loadServices();
                              } catch (e: unknown) {
                                pushToast(
                                  e instanceof Error ? e.message : "Restart failed",
                                  "error"
                                );
                              } finally {
                                setBusyKey(null);
                              }
                            }}
                          >
                            Restart
                          </Button>
                          <Button
                            size="sm"
                            variant="secondary"
                            disabled={!controlsReady}
                            onClick={() => fetchJournal(s.unit)}
                          >
                            Logs
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </>
            )}

            {/* Inline Journald Log Drawer */}
            {journalUnit && (
              <div className="surface-well p-3.5 space-y-2.5">
                <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                  <div className="font-mono text-xs font-semibold text-[var(--dd-ink)]">
                    journalctl: {journalUnit}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <select
                      value={journalLines}
                      onChange={(e) => {
                        const n = Number(e.target.value);
                        setJournalLines(n);
                        fetchJournal(journalUnit, n);
                      }}
                    >
                      <option value={60}>60 lines</option>
                      <option value={120}>120 lines</option>
                      <option value={250}>250 lines</option>
                    </select>
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={journalLoading}
                      onClick={() => fetchJournal(journalUnit, journalLines)}
                    >
                      Refresh
                    </Button>
                    <CopyChip value={journalText} label="Copy Logs" />
                    <Button size="sm" variant="secondary" onClick={() => setJournalUnit(null)}>
                      Close
                    </Button>
                  </div>
                </div>
                <pre className="max-h-72 overflow-auto rounded-lg bg-[var(--dd-rail)] text-[#e4e4e7] p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap">
                  {journalLoading ? "Loading journal entries..." : journalText}
                </pre>
              </div>
            )}
          </Frame>

          {/* Top Host Processes */}
          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex flex-col gap-3 md:flex-row md:items-center md:justify-between">
              <div>
                <h3 className="text-sm font-semibold text-[var(--dd-ink)]">Top Host Processes</h3>
                <p className="text-xs text-[var(--dd-muted)]">
                  Live process table (top 40 by CPU or memory).
                </p>
              </div>
              <div className="flex flex-col sm:flex-row items-stretch sm:items-center gap-2">
                <div className="nf-input-group sm:w-56">
                  <Search className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                  <input
                    type="text"
                    value={procQuery}
                    onChange={(e) => setProcQuery(e.target.value)}
                    placeholder="Search PID or process..."
                    className="flex-1 min-w-0 bg-transparent focus:outline-none text-xs"
                  />
                </div>
                <div className="grid grid-cols-2 gap-1.5">
                  <Button
                    size="sm"
                    variant={procSort === "cpu" ? "primary" : "secondary"}
                    onClick={() => setProcSort("cpu")}
                  >
                    Sort: CPU
                  </Button>
                  <Button
                    size="sm"
                    variant={procSort === "mem" ? "primary" : "secondary"}
                    onClick={() => setProcSort("mem")}
                  >
                    Sort: Memory
                  </Button>
                </div>
              </div>
            </div>

            {/* Desktop Table */}
            <div className="hidden md:block overflow-x-auto rounded-lg border border-[var(--dd-border)]">
              <table className="w-full text-left text-xs tabular-nums">
                <thead className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                  <tr>
                    <th className="px-3.5 py-2.5 whitespace-nowrap">PID</th>
                    <th className="px-3.5 py-2.5 whitespace-nowrap">Process</th>
                    <th className="px-3.5 py-2.5 whitespace-nowrap">State</th>
                    <th className="px-3.5 py-2.5 whitespace-nowrap">CPU</th>
                    <th className="px-3.5 py-2.5 whitespace-nowrap">RAM</th>
                    <th className="px-3.5 py-2.5 text-right whitespace-nowrap">Signal</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[var(--dd-border)] bg-[var(--dd-surface)]">
                  {processes.map((p) => {
                    const blocked = !controlsReady || p.pid <= 1 || p.is_self;
                    return (
                      <tr key={p.pid} className="hover:bg-[var(--dd-surface-hover)]">
                        <td className="px-3.5 py-2 font-mono text-[var(--dd-muted)] whitespace-nowrap">
                          {p.pid}
                        </td>
                        <td className="px-3.5 py-2 max-w-md">
                          <div className="font-semibold text-[var(--dd-ink)] truncate">
                            {p.name} {p.is_self && <LedgerTag variant="cyan">DockDeck</LedgerTag>}
                          </div>
                          <div className="font-mono text-[11px] text-[var(--dd-muted)] truncate">
                            {p.cmd_preview}
                          </div>
                        </td>
                        <td className="px-3.5 py-2 whitespace-nowrap text-[var(--dd-soft)]">
                          {formatProcessStatus(p.status)}
                        </td>
                        <td className="px-3.5 py-2 font-mono whitespace-nowrap">
                          {p.cpu_percent.toFixed(1)}%
                        </td>
                        <td className="px-3.5 py-2 font-mono whitespace-nowrap">
                          {p.memory_mb.toFixed(1)} MB
                        </td>
                        <td className="px-3.5 py-2 text-right whitespace-nowrap">
                          <div className="inline-flex gap-1.5">
                            <Button
                              size="sm"
                              variant="warning"
                              disabled={blocked || busyKey === `pid-${p.pid}`}
                              onClick={async () => {
                                setBusyKey(`pid-${p.pid}`);
                                try {
                                  const res = await apiFetch<{ message: string }>(
                                    `/api/v1/system/processes/${p.pid}/signal`,
                                    { method: "POST", body: JSON.stringify({ signal: "TERM" }) }
                                  );
                                  pushToast(res.message);
                                  await loadProcesses();
                                } catch (e: unknown) {
                                  pushToast(
                                    e instanceof Error ? e.message : "Signal failed",
                                    "error"
                                  );
                                } finally {
                                  setBusyKey(null);
                                }
                              }}
                            >
                              Terminate
                            </Button>
                            <Button
                              size="sm"
                              variant="danger"
                              disabled={blocked || busyKey === `pid-${p.pid}`}
                              onClick={async () => {
                                if (
                                  !window.confirm(
                                    `Force kill process ${p.name} (PID ${p.pid}) with SIGKILL?`
                                  )
                                ) {
                                  return;
                                }
                                setBusyKey(`pid-${p.pid}`);
                                try {
                                  const res = await apiFetch<{ message: string }>(
                                    `/api/v1/system/processes/${p.pid}/signal`,
                                    { method: "POST", body: JSON.stringify({ signal: "KILL" }) }
                                  );
                                  pushToast(res.message);
                                  await loadProcesses();
                                } catch (e: unknown) {
                                  pushToast(
                                    e instanceof Error ? e.message : "SIGKILL failed",
                                    "error"
                                  );
                                } finally {
                                  setBusyKey(null);
                                }
                              }}
                            >
                              Kill
                            </Button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {/* Mobile Stacked Feed */}
            <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] tabular-nums">
              {processes.map((p) => {
                const blocked = !controlsReady || p.pid <= 1 || p.is_self;
                return (
                  <div key={p.pid} className="p-3.5 space-y-2">
                    <div className="flex items-start justify-between gap-2">
                      <span className="text-sm font-semibold text-[var(--dd-ink)] truncate">
                        {p.name}
                      </span>
                      <LedgerTag variant="slate" className="shrink-0">
                        PID {p.pid}
                      </LedgerTag>
                    </div>
                    <div className="flex items-center justify-between text-xs font-mono text-[var(--dd-muted)]">
                      <span>{formatProcessStatus(p.status)}</span>
                      <span>
                        CPU {p.cpu_percent.toFixed(1)}% · {p.memory_mb.toFixed(0)} MB
                      </span>
                    </div>
                    <div className="grid grid-cols-2 gap-2 pt-1">
                      <Button
                        size="sm"
                        variant="warning"
                        disabled={blocked || busyKey === `pid-${p.pid}`}
                        onClick={async () => {
                          setBusyKey(`pid-${p.pid}`);
                          try {
                            const res = await apiFetch<{ message: string }>(
                              `/api/v1/system/processes/${p.pid}/signal`,
                              { method: "POST", body: JSON.stringify({ signal: "TERM" }) }
                            );
                            pushToast(res.message);
                            await loadProcesses();
                          } catch (e: unknown) {
                            pushToast(e instanceof Error ? e.message : "Signal failed", "error");
                          } finally {
                            setBusyKey(null);
                          }
                        }}
                      >
                        Terminate
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        disabled={blocked || busyKey === `pid-${p.pid}`}
                        onClick={async () => {
                          if (!window.confirm(`Force kill ${p.name} (PID ${p.pid})?`)) return;
                          setBusyKey(`pid-${p.pid}`);
                          try {
                            const res = await apiFetch<{ message: string }>(
                              `/api/v1/system/processes/${p.pid}/signal`,
                              { method: "POST", body: JSON.stringify({ signal: "KILL" }) }
                            );
                            pushToast(res.message);
                            await loadProcesses();
                          } catch (e: unknown) {
                            pushToast(e instanceof Error ? e.message : "SIGKILL failed", "error");
                          } finally {
                            setBusyKey(null);
                          }
                        }}
                      >
                        Kill
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          </Frame>
        </div>
      )}

      {/* ===================================================================== */}
      {/* TAB 4: HOST POWER                                                     */}
      {/* ===================================================================== */}
      {tab === "host" && (
        <div className="grid gap-5 md:grid-cols-2">
          <Frame className="p-4 sm:p-5 space-y-3">
            <div className="flex items-center gap-2">
              <RotateCcw className="h-4 w-4 text-[var(--dd-amber)] shrink-0" />
              <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                Reboot & Suspend
              </h3>
            </div>
            <p className="text-xs text-[var(--dd-muted)] leading-relaxed">
              Reboot schedules a 60-second graceful countdown (so you can cancel if needed) or runs
              immediately. Suspend puts the machine into S3/s2idle sleep.
            </p>
            <div className="flex flex-wrap gap-2 pt-1">
              <Button
                variant="warning"
                disabled={!controlsReady || busyKey === "power"}
                onClick={() => {
                  setConfirmHostname("");
                  setPowerModal({
                    action: "reboot",
                    title: "Confirm Host Reboot",
                    description: `Schedules a 60-second reboot countdown on ${ov.hostname}.`,
                  });
                }}
              >
                Schedule Reboot (+1m)
              </Button>
              <Button
                variant="secondary"
                disabled={!controlsReady || busyKey === "power"}
                onClick={() =>
                  runAction("power", "/api/v1/system/power", {
                    method: "POST",
                    body: JSON.stringify({ action: "suspend" }),
                  })
                }
              >
                Suspend Host
              </Button>
              <Button
                variant="secondary"
                disabled={!controlsReady || busyKey === "power"}
                onClick={() =>
                  runAction("power", "/api/v1/system/power", {
                    method: "POST",
                    body: JSON.stringify({ action: "cancel" }),
                  })
                }
              >
                Cancel Scheduled Power Action
              </Button>
            </div>
          </Frame>

          <Frame topAccent="crimson" className="p-4 sm:p-5 space-y-3">
            <div className="flex items-center gap-2">
              <Power className="h-4 w-4 text-[var(--dd-crimson)] shrink-0" />
              <h3 className="text-sm font-semibold text-[var(--dd-ink)]">Power Off Host</h3>
            </div>
            <p className="text-xs text-[var(--dd-muted)] leading-relaxed">
              Shuts down the physical server cleanly. Physical access or Wake-on-LAN is required to
              power the node back on.
            </p>
            <div className="flex flex-wrap gap-2 pt-1">
              <Button
                variant="danger"
                disabled={!controlsReady || busyKey === "power"}
                onClick={() => {
                  setConfirmHostname("");
                  setPowerModal({
                    action: "poweroff",
                    title: "Confirm Host Shutdown",
                    description: `Schedules a 60-second shutdown countdown on ${ov.hostname}.`,
                  });
                }}
              >
                Schedule Shutdown (+1m)
              </Button>
              <Button
                variant="danger"
                disabled={!controlsReady || busyKey === "power"}
                onClick={() => {
                  setConfirmHostname("");
                  setPowerModal({
                    action: "poweroff-now",
                    title: "Confirm Immediate Power Off",
                    description: `Powers off ${ov.hostname} immediately.`,
                  });
                }}
              >
                Power Off Now
              </Button>
            </div>
          </Frame>
        </div>
      )}

      {/* ===================================================================== */}
      {/* TAB 5: UPDATES & RECOVERY                                             */}
      {/* ===================================================================== */}
      {tab === "updates" && (
        <div className="space-y-5">
          {/* GitHub Release Self-Update Card */}
          <Frame
            topAccent={updateStatus?.update_available ? "cobalt" : "emerald"}
            className="p-4 sm:p-5 space-y-4"
          >
            <div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
              <div className="flex items-start gap-2.5 min-w-0">
                <DownloadCloud className="h-4 w-4 text-[var(--dd-accent)] shrink-0 mt-0.5" />
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                      DockDeck GitHub Release & Auto-Rollback Updater
                    </h3>
                    {updateStatus ? (
                      <LedgerTag
                        variant={
                          updateStatus.update_available
                            ? "cyan"
                            : updateStatus.latest_release
                              ? "emerald"
                              : "slate"
                        }
                        dot
                      >
                        {updateStatus.update_available
                          ? `Update Available (v${updateStatus.latest_release?.version})`
                          : updateStatus.latest_release
                            ? "Up to Date"
                            : "No Published Release"}
                      </LedgerTag>
                    ) : (
                      <LedgerTag variant="slate">Checking...</LedgerTag>
                    )}
                  </div>
                  <p className="text-xs text-[var(--dd-muted)] font-mono tabular-nums">
                    Installed: v{updateStatus?.current_version ?? "0.1.0"} · Upstream:{" "}
                    {updateStatus?.repo ?? "Amir4231/DockDeck"}
                    {updateStatus?.latest_release
                      ? ` · Latest: ${updateStatus.latest_release.tag_name}`
                      : ""}
                  </p>
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-2 shrink-0">
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={busyKey === "upd-check"}
                  onClick={async () => {
                    setBusyKey("upd-check");
                    await loadUpdateStatus(true);
                    setBusyKey(null);
                    pushToast("Checked GitHub Releases");
                  }}
                >
                  <RefreshCw
                    className={`h-3.5 w-3.5 shrink-0 ${busyKey === "upd-check" ? "animate-spin" : ""}`}
                  />
                  <span>Check Now</span>
                </Button>

                {updateStatus?.update_available && updateStatus.latest_release && (
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={!updateStatus.can_self_update || busyKey === "upd-apply"}
                    onClick={async () => {
                      if (
                        !window.confirm(
                          `Back up current binary + SQLite database and update DockDeck to v${updateStatus.latest_release?.version}? If the new version fails health checks after restart, DockDeck will automatically roll back.`
                        )
                      ) {
                        return;
                      }
                      setBusyKey("upd-apply");
                      try {
                        const res = await apiFetch<{ ok: boolean; message: string }>(
                          "/api/v1/system/update/apply",
                          { method: "POST" }
                        );
                        pushToast(res.message);
                        await loadUpdateStatus(false);
                      } catch (e: unknown) {
                        pushToast(e instanceof Error ? e.message : "Update failed", "error");
                      } finally {
                        setBusyKey(null);
                      }
                    }}
                  >
                    <DownloadCloud className="h-3.5 w-3.5 shrink-0" />
                    <span>Backup & Update to v{updateStatus.latest_release.version}</span>
                  </Button>
                )}
              </div>
            </div>

            {updateStatus?.check_error && (
              <div className="surface-well p-3 text-xs text-[var(--dd-muted)]">
                Release check note: {updateStatus.check_error}
              </div>
            )}

            {updateStatus?.update_available && updateStatus.latest_release?.body && (
              <div className="surface-well p-3.5 space-y-1.5">
                <div className="text-[11px] font-semibold uppercase tracking-wider text-[var(--dd-muted)]">
                  Release Notes ({updateStatus.latest_release.tag_name})
                </div>
                <pre className="text-xs text-[var(--dd-soft)] whitespace-pre-wrap font-sans leading-relaxed max-h-40 overflow-auto">
                  {updateStatus.latest_release.body}
                </pre>
              </div>
            )}

            {/* Live Updater State & Rollback Alert */}
            {updateStatus && updateStatus.state.status !== "idle" && (
              <div className="surface-well p-3.5 space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <LedgerTag
                      variant={
                        updateStatus.state.status === "succeeded"
                          ? "emerald"
                          : updateStatus.state.status === "applying"
                            ? "amber"
                            : updateStatus.state.status.startsWith("rolled_back")
                              ? "crimson"
                              : "slate"
                      }
                      dot
                    >
                      {updateStatus.state.status === "succeeded"
                        ? "Update Succeeded"
                        : updateStatus.state.status === "applying"
                          ? "Applying & Verifying Health"
                          : updateStatus.state.status === "rolled_back"
                            ? "Auto-Rolled Back"
                            : updateStatus.state.status === "rolled_back_manual"
                              ? "Manual Rollback Complete"
                              : "Update Failed"}
                    </LedgerTag>
                    {updateStatus.state.snapshot_id && (
                      <span className="font-mono text-[11px] text-[var(--dd-muted)]">
                        Snapshot: {updateStatus.state.snapshot_id}
                      </span>
                    )}
                  </div>
                  {updateStatus.state.updated_at && (
                    <span className="font-mono text-[11px] text-[var(--dd-muted)] tabular-nums">
                      {updateStatus.state.updated_at}
                    </span>
                  )}
                </div>
                {updateStatus.state.message && (
                  <p className="text-xs text-[var(--dd-ink)]">{updateStatus.state.message}</p>
                )}
                {updateStatus.state.failure_tail && (
                  <pre className="max-h-36 overflow-auto rounded-lg bg-[var(--dd-rail)] text-[#fda4af] p-2.5 font-mono text-[11px] whitespace-pre-wrap">
                    {updateStatus.state.failure_tail}
                  </pre>
                )}
                {updateStatus.last_log && (
                  <details className="text-xs">
                    <summary className="cursor-pointer font-medium text-[var(--dd-soft)]">
                      View updater execution log
                    </summary>
                    <pre className="mt-2 max-h-48 overflow-auto rounded-lg bg-[var(--dd-rail)] text-[#e4e4e7] p-3 font-mono text-[11px] whitespace-pre-wrap">
                      {updateStatus.last_log}
                    </pre>
                  </details>
                )}
              </div>
            )}
          </Frame>

          {/* Recovery Snapshots & Instant Rollback */}
          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
              <div className="flex items-start gap-2.5 min-w-0">
                <ArchiveRestore className="h-4 w-4 text-[var(--dd-teal)] shrink-0 mt-0.5" />
                <div className="min-w-0">
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                    Recovery Snapshots & Instant Rollback
                  </h3>
                  <p className="text-xs text-[var(--dd-muted)]">
                    Captures the executable binary, consistent SQLite hot backup (VACUUM INTO), and{" "}
                    <code className="font-mono">.env</code> config (retains newest 8).
                  </p>
                </div>
              </div>
              <Button
                size="sm"
                variant="primary"
                disabled={busyKey === "snap-create"}
                onClick={async () => {
                  setBusyKey("snap-create");
                  try {
                    const snap = await apiFetch<SnapshotManifest>(
                      "/api/v1/system/update/snapshots",
                      {
                        method: "POST",
                        body: JSON.stringify({ reason: "manual" }),
                      }
                    );
                    pushToast(`Created snapshot ${snap.snapshot_id}`);
                    await loadUpdateStatus(false);
                  } catch (e: unknown) {
                    pushToast(e instanceof Error ? e.message : "Snapshot failed", "error");
                  } finally {
                    setBusyKey(null);
                  }
                }}
              >
                Create Backup Snapshot
              </Button>
            </div>

            {!updateStatus || updateStatus.snapshots.length === 0 ? (
              <div className="surface-well p-4 text-xs text-[var(--dd-muted)]">
                No snapshots created yet. Create one before upgrading or testing schema changes.
              </div>
            ) : (
              <>
                {/* Desktop Table */}
                <div className="hidden md:block overflow-x-auto rounded-lg border border-[var(--dd-border)]">
                  <table className="w-full text-left text-xs tabular-nums">
                    <thead className="bg-[var(--dd-well)] border-b border-[var(--dd-border)] text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                      <tr>
                        <th className="px-3.5 py-2.5 whitespace-nowrap">Snapshot ID</th>
                        <th className="px-3.5 py-2.5 whitespace-nowrap">Version</th>
                        <th className="px-3.5 py-2.5 whitespace-nowrap">Reason</th>
                        <th className="px-3.5 py-2.5 whitespace-nowrap">Payload</th>
                        <th className="px-3.5 py-2.5 text-right whitespace-nowrap">Actions</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-[var(--dd-border)] bg-[var(--dd-surface)]">
                      {updateStatus.snapshots.map((snap) => {
                        const r = formatSnapshotReason(snap.reason);
                        return (
                          <tr key={snap.snapshot_id} className="hover:bg-[var(--dd-surface-hover)]">
                            <td className="px-3.5 py-2.5 font-mono font-semibold text-[var(--dd-ink)] whitespace-nowrap">
                              {snap.snapshot_id}
                            </td>
                            <td className="px-3.5 py-2.5 font-mono whitespace-nowrap">
                              v{snap.version}
                            </td>
                            <td className="px-3.5 py-2.5 whitespace-nowrap">
                              <LedgerTag variant={r.variant}>{r.label}</LedgerTag>
                            </td>
                            <td className="px-3.5 py-2.5 font-mono text-[var(--dd-muted)] whitespace-nowrap">
                              Bin {formatBytesHuman(snap.binary_size_bytes)} · DB{" "}
                              {snap.has_db ? formatBytesHuman(snap.db_size_bytes) : "—"}
                            </td>
                            <td className="px-3.5 py-2.5 text-right whitespace-nowrap">
                              <div className="inline-flex gap-1.5">
                                <Button
                                  size="sm"
                                  variant="warning"
                                  disabled={!updateStatus.can_self_update || busyKey === `rb-${snap.snapshot_id}`}
                                  onClick={() => {
                                    setRollbackBinaryOnly(false);
                                    setRollbackModal(snap);
                                  }}
                                >
                                  Rollback
                                </Button>
                                <Button
                                  size="sm"
                                  variant="danger"
                                  disabled={busyKey === `del-${snap.snapshot_id}`}
                                  onClick={async () => {
                                    setBusyKey(`del-${snap.snapshot_id}`);
                                    try {
                                      await apiFetch(
                                        `/api/v1/system/update/snapshots/${encodeURIComponent(snap.snapshot_id)}`,
                                        { method: "DELETE" }
                                      );
                                      pushToast(`Deleted ${snap.snapshot_id}`);
                                      await loadUpdateStatus(false);
                                    } catch (e: unknown) {
                                      pushToast(
                                        e instanceof Error ? e.message : "Delete failed",
                                        "error"
                                      );
                                    } finally {
                                      setBusyKey(null);
                                    }
                                  }}
                                >
                                  Delete
                                </Button>
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>

                {/* Mobile Stacked Feed */}
                <div className="block md:hidden divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] tabular-nums">
                  {updateStatus.snapshots.map((snap) => {
                    const r = formatSnapshotReason(snap.reason);
                    return (
                      <div key={snap.snapshot_id} className="p-3.5 space-y-2.5">
                        <div className="flex items-start justify-between gap-2">
                          <span className="font-mono text-xs font-semibold text-[var(--dd-ink)] break-all">
                            {snap.snapshot_id}
                          </span>
                          <LedgerTag variant={r.variant} className="shrink-0">
                            {r.label}
                          </LedgerTag>
                        </div>
                        <div className="flex items-center justify-between font-mono text-[11px] text-[var(--dd-muted)]">
                          <span>v{snap.version}</span>
                          <span>
                            Bin {formatBytesHuman(snap.binary_size_bytes)} · DB{" "}
                            {snap.has_db ? formatBytesHuman(snap.db_size_bytes) : "—"}
                          </span>
                        </div>
                        <div className="grid grid-cols-2 gap-2 pt-1">
                          <Button
                            size="sm"
                            variant="warning"
                            disabled={!updateStatus.can_self_update}
                            onClick={() => {
                              setRollbackBinaryOnly(false);
                              setRollbackModal(snap);
                            }}
                          >
                            Rollback
                          </Button>
                          <Button
                            size="sm"
                            variant="danger"
                            disabled={busyKey === `del-${snap.snapshot_id}`}
                            onClick={async () => {
                              setBusyKey(`del-${snap.snapshot_id}`);
                              try {
                                await apiFetch(
                                  `/api/v1/system/update/snapshots/${encodeURIComponent(snap.snapshot_id)}`,
                                  { method: "DELETE" }
                                );
                                pushToast(`Deleted ${snap.snapshot_id}`);
                                await loadUpdateStatus(false);
                              } catch (e: unknown) {
                                pushToast(
                                  e instanceof Error ? e.message : "Delete failed",
                                  "error"
                                );
                              } finally {
                                setBusyKey(null);
                              }
                            }}
                          >
                            Delete
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </>
            )}
          </Frame>

          {/* Self-Diagnostics & dockdeck-doctor CLI Rescue Tool */}
          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex items-start gap-2.5">
              <Stethoscope className="h-4 w-4 text-[var(--dd-emerald)] shrink-0 mt-0.5" />
              <div className="min-w-0">
                <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                  Self-Diagnostics & <code className="font-mono">dockdeck-doctor</code> CLI Rescue
                </h3>
                <p className="text-xs text-[var(--dd-muted)]">
                  Emergency SSH recovery tool for schema checks, out-of-band rollbacks, and
                  sanitized diagnostics bundles if an update ever prevents the web panel from booting.
                </p>
              </div>
            </div>

            {updateStatus && (
              <div className="grid grid-cols-2 lg:grid-cols-4 gap-3 text-xs tabular-nums">
                <div className="surface-well p-3 space-y-1">
                  <div className="text-[11px] text-[var(--dd-muted)]">SQLite Integrity</div>
                  <div className="flex items-center gap-1.5 font-mono font-semibold text-[var(--dd-ink)]">
                    <CheckCircle2
                      className={`h-3.5 w-3.5 shrink-0 ${
                        updateStatus.diagnostics.db_integrity_ok
                          ? "text-[var(--dd-emerald)]"
                          : "text-[var(--dd-crimson)]"
                      }`}
                    />
                    <span>{updateStatus.diagnostics.db_integrity_ok ? "OK" : "Error"}</span>
                  </div>
                </div>
                <div className="surface-well p-3 space-y-1">
                  <div className="text-[11px] text-[var(--dd-muted)]">Schema Migrations</div>
                  <div className="font-mono font-semibold text-[var(--dd-ink)] truncate">
                    {updateStatus.diagnostics.migrations_applied} applied
                  </div>
                  <div className="font-mono text-[10px] text-[var(--dd-muted)] truncate">
                    {updateStatus.diagnostics.latest_migration ?? "—"}
                  </div>
                </div>
                <div className="surface-well p-3 space-y-1">
                  <div className="text-[11px] text-[var(--dd-muted)]">Backup Storage</div>
                  <div className="font-mono font-semibold text-[var(--dd-ink)]">
                    {updateStatus.diagnostics.backups_count} snapshots
                  </div>
                  <div className="font-mono text-[10px] text-[var(--dd-muted)]">
                    {updateStatus.diagnostics.backups_total_mb.toFixed(1)} MB total
                  </div>
                </div>
                <div className="surface-well p-3 space-y-1">
                  <div className="text-[11px] text-[var(--dd-muted)]">CLI Rescue Binary</div>
                  <div>
                    <LedgerTag
                      variant={updateStatus.diagnostics.doctor_installed ? "emerald" : "slate"}
                    >
                      {updateStatus.diagnostics.doctor_installed
                        ? "dockdeck-doctor Ready"
                        : "Linux Install Only"}
                    </LedgerTag>
                  </div>
                </div>
              </div>
            )}

            <div className="space-y-2">
              {[
                { label: "Inspect health & DB over SSH", cmd: "sudo dockdeck-doctor status" },
                {
                  label: "Instant emergency rollback to latest snapshot",
                  cmd: "sudo dockdeck-doctor rollback latest",
                },
                {
                  label: "Verify SQLite integrity & migrations",
                  cmd: "sudo dockdeck-doctor verify-db --checkpoint",
                },
                {
                  label: "Export secret-redacted troubleshooting bundle",
                  cmd: "sudo dockdeck-doctor bundle",
                },
              ].map((item) => (
                <div
                  key={item.cmd}
                  className="surface-well px-3.5 py-2.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2"
                >
                  <div className="min-w-0 space-y-0.5">
                    <div className="text-[11px] text-[var(--dd-muted)]">{item.label}</div>
                    <code className="font-mono text-xs text-[var(--dd-ink)] break-all">
                      {item.cmd}
                    </code>
                  </div>
                  <CopyChip
                    value={item.cmd}
                    label="Copy"
                    className="shrink-0 w-full sm:w-auto justify-center"
                  />
                </div>
              ))}
            </div>
          </Frame>
        </div>
      )}

      {/* Snapshot Rollback Modal */}
      {rollbackModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60">
          <Frame className="w-full max-w-md p-5 space-y-4">
            <div className="space-y-1">
              <h3 className="text-sm font-semibold text-[var(--dd-ink)]">
                Confirm Instant Rollback
              </h3>
              <p className="text-xs text-[var(--dd-muted)]">
                Restore DockDeck to snapshot{" "}
                <code className="font-mono text-[var(--dd-ink)]">{rollbackModal.snapshot_id}</code>{" "}
                (v{rollbackModal.version}). A safety pre-rollback snapshot is created first.
              </p>
            </div>
            <label className="nf-card p-3 flex items-start gap-2.5 cursor-pointer">
              <input
                type="checkbox"
                checked={rollbackBinaryOnly}
                onChange={(e) => setRollbackBinaryOnly(e.target.checked)}
                className="mt-0.5 accent-[var(--dd-accent)]"
              />
              <span className="text-xs">
                <span className="font-semibold text-[var(--dd-ink)] block">
                  Binary-only rollback (keep current SQLite database)
                </span>
                <span className="text-[var(--dd-muted)]">
                  Leave unchecked for Full Restore (recommended if an update changed or corrupted DB
                  migrations).
                </span>
              </span>
            </label>
            <div className="flex flex-col-reverse sm:flex-row sm:justify-end gap-2">
              <Button variant="secondary" onClick={() => setRollbackModal(null)}>
                Cancel
              </Button>
              <Button
                variant="warning"
                disabled={busyKey === `rb-${rollbackModal.snapshot_id}`}
                onClick={async () => {
                  const snapId = rollbackModal.snapshot_id;
                  const binaryOnly = rollbackBinaryOnly;
                  setRollbackModal(null);
                  setBusyKey(`rb-${snapId}`);
                  try {
                    const res = await apiFetch<{ message: string }>(
                      "/api/v1/system/update/rollback",
                      {
                        method: "POST",
                        body: JSON.stringify({
                          snapshot_id: snapId,
                          binary_only: binaryOnly,
                        }),
                      }
                    );
                    pushToast(res.message);
                    await loadUpdateStatus(false);
                  } catch (e: unknown) {
                    pushToast(e instanceof Error ? e.message : "Rollback failed", "error");
                  } finally {
                    setBusyKey(null);
                  }
                }}
              >
                Restore Now
              </Button>
            </div>
          </Frame>
        </div>
      )}

      {/* Typed Hostname Confirmation Modal for Reboot / Shutdown */}
      {powerModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60">
          <Frame className="w-full max-w-md p-5 space-y-4">
            <div className="space-y-1">
              <h3 className="text-sm font-semibold text-[var(--dd-ink)]">{powerModal.title}</h3>
              <p className="text-xs text-[var(--dd-muted)]">{powerModal.description}</p>
            </div>
            <div className="space-y-1.5">
              <label className="text-xs text-[var(--dd-soft)] block">
                Type <code className="font-mono font-semibold text-[var(--dd-ink)]">{ov.hostname}</code>{" "}
                to confirm:
              </label>
              <input
                autoFocus
                type="text"
                value={confirmHostname}
                onChange={(e) => setConfirmHostname(e.target.value)}
                placeholder={ov.hostname}
                className="nf-input w-full font-mono"
              />
            </div>
            <div className="flex flex-col-reverse sm:flex-row sm:justify-end gap-2">
              <Button variant="secondary" onClick={() => setPowerModal(null)}>
                Cancel
              </Button>
              <Button
                variant="danger"
                disabled={confirmHostname.trim() !== ov.hostname || busyKey === "power"}
                onClick={() => {
                  const payload = {
                    action: powerModal.action,
                    confirm_hostname: confirmHostname.trim(),
                  };
                  setPowerModal(null);
                  runAction("power", "/api/v1/system/power", {
                    method: "POST",
                    body: JSON.stringify(payload),
                  });
                }}
              >
                Confirm {powerModal.action}
              </Button>
            </div>
          </Frame>
        </div>
      )}
    </div>
  );
}
