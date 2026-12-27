import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  CheckCircle2,
  Cloud,
  Copy,
  Globe,
  HardDrive,
  KeyRound,
  Loader2,
  Lock,
  RefreshCw,
  RotateCcw,
  Server,
  ShieldAlert,
  Terminal,
  User,
  XCircle,
} from "lucide-react";
import {
  MigrationInventoryItem,
  MigrationPreflightResponse,
  MigrationScanResponse,
  MigrationStatusResponse,
  cancelMigration,
  getMigrationStatus,
  preflightMigration,
  rollbackMigration,
  scanMigration,
  startMigration,
  syncMigrationDns,
} from "../lib/api";
import { CopyChip, LedgerTag, SlidingTabs, useToast } from "../components/InkPrimitives";
import { MigrationModal } from "../components/MigrationModal";

type WizardStep = 1 | 2 | 3 | 4;

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return `${val >= 10 || idx === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
}

function formatDuration(startedAt: string): string {
  if (!startedAt) return "00:00";
  const start = Date.parse(startedAt);
  if (Number.isNaN(start)) return "00:00";
  const secs = Math.max(0, Math.floor((Date.now() - start) / 1000));
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

const STAGE_LABEL_STATUS: Record<string, { label: string; variant: "emerald" | "amber" | "crimson" | "cyan" | "slate" }> = {
  done: { label: "Done", variant: "emerald" },
  running: { label: "Running", variant: "amber" },
  failed: { label: "Failed", variant: "crimson" },
  skipped: { label: "Skipped", variant: "slate" },
  pending: { label: "Pending", variant: "slate" },
};

const MIGRATION_STATE_LABELS: Record<string, string> = {
  idle: "Ready",
  running: "In progress",
  completed: "Completed",
  rolled_back: "Rolled back safely",
  failed: "Failed before cutover",
  manual_intervention_required: "Safe fence active — check target",
};

const CATEGORY_TITLES: Record<string, string> = {
  core: "DockDeck Core",
  apps: "Managed Apps",
  volumes: "Docker Volumes",
  standalone: "Standalone Containers",
  images: "Local-Only Images",
  ingress: "Cloudflare Tunnel",
  extras: "Hermes Agent & Host Extras",
};

export function MigratePage({ onRefreshShell }: { onRefreshShell?: () => void }) {
  const { pushToast } = useToast();

  const [step, setStep] = useState<WizardStep>(1);
  const [scanData, setScanData] = useState<MigrationScanResponse | null>(null);
  const [loadingScan, setLoadingScan] = useState(true);
  const [status, setStatus] = useState<MigrationStatusResponse | null>(null);

  // Step 1 RAM-only connection & domain state
  const [targetHost, setTargetHost] = useState("");
  const [sshPort, setSshPort] = useState("22");
  const [sshUser, setSshUser] = useState("root");
  const [sshPassword, setSshPassword] = useState("");
  const [domainMode, setDomainMode] = useState<"keep" | "new">("keep");
  const [newDomain, setNewDomain] = useState("");
  const [dualHost, setDualHost] = useState(true);
  const [rewriteEnvUrls, setRewriteEnvUrls] = useState(true);
  const [cloudflareToken, setCloudflareToken] = useState("");
  const [tailscaleAuthKey, setTailscaleAuthKey] = useState("");

  // Step 2 selection & preflight state
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set(["dockdeck_core"]));
  const [preflight, setPreflight] = useState<MigrationPreflightResponse | null>(null);
  const [runningPreflight, setRunningPreflight] = useState(false);
  const [starting, setStarting] = useState(false);

  // Step 3/4 timers & actions
  const [, setTick] = useState(0);
  const [busyAction, setBusyAction] = useState(false);

  // Styled in-page modals (zero browser alert/confirm/prompt)
  const [confirmStartOpen, setConfirmStartOpen] = useState(false);
  const [confirmCancelOpen, setConfirmCancelOpen] = useState(false);
  const [confirmRollbackOpen, setConfirmRollbackOpen] = useState(false);
  const [confirmForceRollbackOpen, setConfirmForceRollbackOpen] = useState(false);
  const [syncDnsModalOpen, setSyncDnsModalOpen] = useState(false);

  const loadInitial = useCallback(async () => {
    setLoadingScan(true);
    try {
      const res = await scanMigration();
      setScanData(res);
      const defaults = new Set<string>();
      for (const it of res.items) {
        if (it.locked || it.selected_by_default) defaults.add(it.id);
      }
      if (defaults.size === 0) defaults.add("dockdeck_core");
      setSelectedIds(defaults);

      if (res.status) {
        setStatus(res.status);
        if (
          res.status.status === "running" ||
          res.status.status === "manual_intervention_required" ||
          res.status.status === "failed" ||
          res.status.status === "rolled_back"
        ) {
          setStep(3);
        } else if (res.status.status === "completed") {
          setStep(4);
        }
      }
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Failed to scan server", "error");
    } finally {
      setLoadingScan(false);
    }
  }, [pushToast]);

  const rescanInventory = useCallback(async () => {
    setLoadingScan(true);
    try {
      const res = await scanMigration();
      setScanData(res);
      setSelectedIds((prev) => {
        const validIds = new Set(res.items.map((it) => it.id));
        const next = new Set<string>();
        for (const it of res.items) {
          if (it.locked || prev.has(it.id)) next.add(it.id);
        }
        if (next.size === 0 && validIds.has("dockdeck_core")) next.add("dockdeck_core");
        return next;
      });
      pushToast("Inventory rescanned.", "success");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Failed to rescan inventory", "error");
    } finally {
      setLoadingScan(false);
    }
  }, [pushToast]);

  useEffect(() => {
    loadInitial();
  }, [loadInitial]);

  // Clear stale preflight when Step 1 connection fields change
  useEffect(() => {
    setPreflight(null);
  }, [targetHost, sshPort, sshUser, sshPassword]);

  // Poll status while running
  useEffect(() => {
    if (status?.status !== "running") return;
    let prevStandby = Boolean(status.standby_active);
    const poll = window.setInterval(async () => {
      try {
        const next = await getMigrationStatus();
        setStatus(next);
        if (Boolean(next.standby_active) !== prevStandby) {
          prevStandby = Boolean(next.standby_active);
          onRefreshShell?.();
        }
        if (next.status === "completed") {
          setStep(4);
          onRefreshShell?.();
          pushToast("VPS migration completed cleanly!", "success");
        } else if (next.status === "rolled_back") {
          onRefreshShell?.();
          pushToast("Migration failed safely and rolled back source server.", "error");
        } else if (next.status === "manual_intervention_required") {
          onRefreshShell?.();
          pushToast("Safe fence active — verify target VPS before rolling back.", "error");
        }
      } catch {
        // ignore transient poll glitch during cutover
      }
    }, 1500);
    const timer = window.setInterval(() => setTick((t) => t + 1), 1000);
    return () => {
      clearInterval(poll);
      clearInterval(timer);
    };
  }, [status?.status, status?.standby_active, onRefreshShell, pushToast]);

  const selectedBytes = useMemo(() => {
    if (!scanData) return 0;
    return scanData.items
      .filter((it) => it.locked || selectedIds.has(it.id))
      .reduce((acc, it) => acc + (it.size_bytes || 0), 0);
  }, [scanData, selectedIds]);

  const groupedItems = useMemo(() => {
    const groups = new Map<string, MigrationInventoryItem[]>();
    for (const item of scanData?.items ?? []) {
      const arr = groups.get(item.category) ?? [];
      arr.push(item);
      groups.set(item.category, arr);
    }
    return Array.from(groups.entries());
  }, [scanData]);

  const currentDomain = scanData?.current_domain || "amirdevs.org";
  const parsedPort = Number.parseInt(sshPort, 10) || 22;
  const step1Valid =
    targetHost.trim().length > 0 &&
    sshUser.trim().length > 0 &&
    sshPassword.length > 0 &&
    parsedPort >= 1 &&
    parsedPort <= 65535 &&
    (domainMode === "keep" || newDomain.trim().length > 0);

  const toggleItem = (id: string, locked: boolean) => {
    if (locked) return;
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleRunPreflight = async () => {
    if (!step1Valid) return;
    setRunningPreflight(true);
    setPreflight(null);
    try {
      const res = await preflightMigration({
        target_host: targetHost.trim(),
        ssh_port: parsedPort,
        ssh_user: sshUser.trim(),
        ssh_password: sshPassword,
        required_bytes: selectedBytes,
      });
      setPreflight(res);
      setStep(2);
      if (res.ok) {
        pushToast("Target VPS passed preflight checks.", "success");
      } else {
        pushToast(res.error || "Target VPS preflight reported issues.", "error");
      }
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Preflight check failed", "error");
    } finally {
      setRunningPreflight(false);
    }
  };

  const handleStartConfirmed = async () => {
    setStarting(true);
    try {
      const res = await startMigration({
        target_host: targetHost.trim(),
        ssh_port: parsedPort,
        ssh_user: sshUser.trim(),
        ssh_password: sshPassword,
        selected_ids: Array.from(selectedIds),
        domain_mode: domainMode,
        new_domain: domainMode === "new" ? newDomain.trim() : undefined,
        dual_host: dualHost,
        rewrite_env_urls: rewriteEnvUrls,
        cloudflare_token: cloudflareToken.trim() || undefined,
        tailscale_auth_key: tailscaleAuthKey.trim() || undefined,
        overwrite_existing: Boolean(preflight?.dockdeck_exists),
      });
      // Wipe RAM-only secrets from React state immediately after handoff
      setSshPassword("");
      setCloudflareToken("");
      setTailscaleAuthKey("");
      setStatus(res);
      setConfirmStartOpen(false);
      setStep(3);
      pushToast("Full-VPS migration started.", "success");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Failed to start migration", "error");
    } finally {
      setStarting(false);
    }
  };

  const handleCancelConfirmed = async () => {
    setBusyAction(true);
    try {
      const res = await cancelMigration();
      setStatus(res);
      setConfirmCancelOpen(false);
      pushToast("Cancellation signal sent.", "success");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Cancel failed", "error");
    } finally {
      setBusyAction(false);
    }
  };

  const handleRollbackConfirmed = async (force: boolean) => {
    setBusyAction(true);
    try {
      const res = await rollbackMigration(force);
      setStatus(res);
      setConfirmRollbackOpen(false);
      setConfirmForceRollbackOpen(false);
      onRefreshShell?.();
      pushToast("Source server restored from standby.", "success");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Rollback failed", "error");
    } finally {
      setBusyAction(false);
    }
  };

  const handleSyncDnsSubmit = async (token: string) => {
    if (!status?.dns?.domain) return;
    setBusyAction(true);
    try {
      const hostnames = status.dns.host_mappings.map(([, next]) => next);
      const res = await syncMigrationDns({
        new_domain: status.dns.domain,
        old_domain: status.dns.old_domain,
        dual_host: status.dns.dual_host,
        cloudflare_token: token,
        hostnames,
      });
      setStatus((prev) =>
        prev
          ? {
              ...prev,
              dns: {
                ...(prev.dns ?? {
                  mode: "pending_nameservers",
                  domain: "",
                  old_domain: "",
                  dual_host: true,
                  nameservers: [],
                  tunnel_id: "",
                  host_mappings: [],
                  updated_records: [],
                  message: "",
                }),
                mode:
                  res.zone_status === "active"
                    ? "synced"
                    : res.zone_status === "pending"
                      ? "pending_nameservers"
                      : "error",
                nameservers: res.nameservers.length
                  ? res.nameservers
                  : prev.dns?.nameservers ?? [],
                updated_records: res.updated_records,
                message: res.message,
              },
            }
          : prev
      );
      setSyncDnsModalOpen(false);
      pushToast(res.message, res.zone_status === "error" ? "error" : "success");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : "Cloudflare DNS sync failed", "error");
    } finally {
      setBusyAction(false);
    }
  };

  const helperReady = scanData?.helper_ready ?? false;
  const stepsMeta: { num: WizardStep; title: string; sub: string }[] = [
    { num: 1, title: "Target & Domain", sub: "IP, SSH pwd, domain" },
    { num: 2, title: "Scan & Preflight", sub: "Verify VPS & inventory" },
    { num: 3, title: "Migrate & Cut Over", sub: "Stream & health check" },
    { num: 4, title: "Finish & DNS", sub: "Tailscale & Exabytes" },
  ];

  return (
    <div className="space-y-5">
      {/* Header Row */}
      <div className="flex flex-col sm:flex-row sm:items-end justify-between gap-3">
        <div>
          <div className="text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
            Infrastructure Migration
          </div>
          <h1 className="text-xl sm:text-2xl font-bold tracking-tight text-[var(--dd-ink)]">
            Full-VPS Migration
          </h1>
          <p className="mt-1 text-xs sm:text-sm text-[var(--dd-soft)] max-w-2xl">
            Move DockDeck, apps, managed databases, Docker volumes, Traefik, Cloudflare Tunnel,
            Hermes Agent, and host extras to a brand-new VPS with automatic safe rollback.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <LedgerTag variant="emerald">RAM-only secrets</LedgerTag>
          <LedgerTag variant="cyan">Safe fence enabled</LedgerTag>
        </div>
      </div>

      {/* Helper Missing / Outdated Warning */}
      {!loadingScan && !helperReady && (
        <div className="rounded-xl bg-[var(--dd-surface)] border border-[#d97706]/40 border-l-[3px] border-l-[#d97706] p-4 space-y-2.5">
          <div className="flex items-start gap-2.5">
            <AlertTriangle className="h-4 w-4 text-[var(--dd-amber)] shrink-0 mt-0.5" />
            <div className="min-w-0">
              <h2 className="text-sm font-semibold text-[var(--dd-ink)]">
                Migration helper not installed on this server yet
              </h2>
              <p className="mt-1 text-xs text-[var(--dd-soft)]">
                Re-run DockDeck&apos;s helper installer on this Linux host to install the updated{" "}
                <code className="font-mono">dockdeck-sysctl-helper</code> and{" "}
                <code className="font-mono">dockdeck-migrate-worker</code>.
              </p>
            </div>
          </div>
          <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] px-3 py-2">
            <code className="text-[11px] font-mono text-[var(--dd-ink)] break-all">
              {scanData?.helper_install_command ||
                "curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install-sysctl-helper.sh | sudo bash"}
            </code>
            <CopyChip
              value={
                scanData?.helper_install_command ||
                "curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install-sysctl-helper.sh | sudo bash"
              }
              label="Copy"
            />
          </div>
        </div>
      )}

      {/* 4-Step Wizard Progress Header */}
      <div className="grid grid-cols-2 lg:grid-cols-4 gap-2.5">
        {stepsMeta.map((s) => {
          const active = step === s.num;
          const completed =
            step > s.num || (s.num === 4 && status?.status === "completed");
          return (
            <button
              key={s.num}
              type="button"
              onClick={() => {
                if (status?.status === "running" && s.num < 3) return;
                if (s.num === 2 && !preflight) return;
                if (s.num >= 3 && !status) return;
                setStep(s.num);
              }}
              className={`text-left rounded-xl p-3 border border-t-[3px] transition-colors cursor-pointer bg-[var(--dd-surface)] ${
                active
                  ? "border-[var(--dd-accent)]/50 border-t-[var(--dd-accent)]"
                  : completed
                    ? "border-[#10b981]/35 border-t-[#10b981]"
                    : "border-[var(--dd-border)] border-t-[var(--dd-border-strong)] opacity-80"
              }`}
            >
              <div className="flex items-center justify-between gap-2">
                <span
                  className={`text-[10px] font-mono uppercase tracking-wider ${
                    active
                      ? "text-[var(--dd-accent)]"
                      : completed
                        ? "text-[var(--dd-emerald)]"
                        : "text-[var(--dd-muted)]"
                  }`}
                >
                  Step {s.num}
                </span>
                {completed && <CheckCircle2 className="h-3.5 w-3.5 text-[var(--dd-emerald)] shrink-0" />}
              </div>
              <div className="mt-1 text-xs sm:text-sm font-semibold text-[var(--dd-ink)] truncate">
                {s.title}
              </div>
              <div className="text-[11px] text-[var(--dd-muted)] truncate">{s.sub}</div>
            </button>
          );
        })}
      </div>

      {/* STEP 1 — Target & Domain */}
      {step === 1 && (
        <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
          <div className="lg:col-span-7 rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border)] p-4 sm:p-5 space-y-4">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-sm font-semibold text-[var(--dd-ink)] flex items-center gap-2">
                <Server className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
                <span>New VPS Connection</span>
              </h2>
              <LedgerTag variant="cyan">Never saved</LedgerTag>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="sm:col-span-2 space-y-1.5">
                <label className="text-xs font-medium text-[var(--dd-ink)]">
                  Target VPS IP or Hostname
                </label>
                <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] px-3 py-2 focus-within:border-[var(--dd-accent)] focus-within:ring-1 focus-within:ring-[var(--dd-accent)]">
                  <Server className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                  <input
                    type="text"
                    value={targetHost}
                    onChange={(e) => setTargetHost(e.target.value)}
                    placeholder="103.24.xxx.xxx"
                    className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                  />
                </div>
              </div>
              <div className="space-y-1.5">
                <label className="text-xs font-medium text-[var(--dd-ink)]">SSH Port</label>
                <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] px-3 py-2 focus-within:border-[var(--dd-accent)] focus-within:ring-1 focus-within:ring-[var(--dd-accent)]">
                  <input
                    type="number"
                    min={1}
                    max={65535}
                    value={sshPort}
                    onChange={(e) => setSshPort(e.target.value)}
                    className="flex-1 min-w-0 bg-transparent text-xs font-mono tabular-nums text-[var(--dd-ink)] focus:outline-none"
                  />
                </div>
              </div>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div className="space-y-1.5">
                <label className="text-xs font-medium text-[var(--dd-ink)]">Username</label>
                <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] px-3 py-2 focus-within:border-[var(--dd-accent)] focus-within:ring-1 focus-within:ring-[var(--dd-accent)]">
                  <User className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                  <input
                    type="text"
                    value={sshUser}
                    onChange={(e) => setSshUser(e.target.value)}
                    placeholder="root"
                    className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                  />
                </div>
              </div>
              <div className="sm:col-span-2 space-y-1.5">
                <label className="text-xs font-medium text-[var(--dd-ink)]">SSH Password</label>
                <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] px-3 py-2 focus-within:border-[var(--dd-accent)] focus-within:ring-1 focus-within:ring-[var(--dd-accent)]">
                  <KeyRound className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                  <input
                    type="password"
                    value={sshPassword}
                    onChange={(e) => setSshPassword(e.target.value)}
                    placeholder="Used once in memory to install a temp Ed25519 key"
                    autoComplete="new-password"
                    className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                  />
                </div>
              </div>
            </div>

            <div className="pt-2 border-t border-[var(--dd-border)] space-y-3">
              <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                <span className="text-xs font-semibold text-[var(--dd-ink)] flex items-center gap-1.5">
                  <Globe className="h-3.5 w-3.5 text-[var(--dd-accent)] shrink-0" />
                  Domain Strategy
                </span>
                <SlidingTabs<"keep" | "new">
                  active={domainMode}
                  onChange={setDomainMode}
                  tabs={[
                    { id: "keep", label: `Keep ${currentDomain}` },
                    { id: "new", label: "New domain (Exabytes)" },
                  ]}
                />
              </div>

              {domainMode === "new" && (
                <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3.5 space-y-3">
                  <div className="space-y-1.5">
                    <label className="text-xs font-medium text-[var(--dd-ink)]">
                      New Base Domain
                    </label>
                    <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-surface)] border border-[var(--dd-border)] px-3 py-2 focus-within:border-[var(--dd-accent)]">
                      <Globe className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                      <input
                        type="text"
                        value={newDomain}
                        onChange={(e) => setNewDomain(e.target.value)}
                        placeholder="mynewsite.my"
                        className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                      />
                    </div>
                  </div>

                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                    <label className="flex items-start gap-2 rounded-lg bg-[var(--dd-surface)] border border-[var(--dd-border)] p-2.5 text-xs cursor-pointer">
                      <input
                        type="checkbox"
                        checked={dualHost}
                        onChange={(e) => setDualHost(e.target.checked)}
                        className="mt-0.5 accent-[var(--dd-accent)] shrink-0"
                      />
                      <span>
                        <span className="font-medium text-[var(--dd-ink)] block">
                          Keep old domain active alongside new
                        </span>
                        <span className="text-[11px] text-[var(--dd-muted)]">
                          Recommended during Exabytes NS propagation
                        </span>
                      </span>
                    </label>

                    <label className="flex items-start gap-2 rounded-lg bg-[var(--dd-surface)] border border-[var(--dd-border)] p-2.5 text-xs cursor-pointer">
                      <input
                        type="checkbox"
                        checked={rewriteEnvUrls}
                        onChange={(e) => setRewriteEnvUrls(e.target.checked)}
                        className="mt-0.5 accent-[var(--dd-accent)] shrink-0"
                      />
                      <span>
                        <span className="font-medium text-[var(--dd-ink)] block">
                          Rewrite matching app URL env vars
                        </span>
                        <span className="text-[11px] text-[var(--dd-muted)]">
                          Skips keys like *_SECRET, *_TOKEN, DATABASE_URL
                        </span>
                      </span>
                    </label>
                  </div>

                  <div className="space-y-1.5">
                    <label className="text-xs font-medium text-[var(--dd-ink)] flex items-center gap-1.5">
                      <Cloud className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                      <span>Optional: One-Time Cloudflare API Token</span>
                    </label>
                    <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-surface)] border border-dashed border-[var(--dd-border-strong)] px-3 py-2 focus-within:border-[var(--dd-accent)]">
                      <KeyRound className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                      <input
                        type="password"
                        value={cloudflareToken}
                        onChange={(e) => setCloudflareToken(e.target.value)}
                        placeholder="Leave blank for copy-paste Exabytes/DNS checklist"
                        autoComplete="off"
                        className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                      />
                    </div>
                  </div>
                </div>
              )}

              <div className="space-y-1.5">
                <label className="text-xs font-medium text-[var(--dd-ink)]">
                  Optional: One-Time Tailscale Auth Key
                </label>
                <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-well)] border border-dashed border-[var(--dd-border-strong)] px-3 py-2 focus-within:border-[var(--dd-accent)]">
                  <Lock className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                  <input
                    type="password"
                    value={tailscaleAuthKey}
                    onChange={(e) => setTailscaleAuthKey(e.target.value)}
                    placeholder="tskey-auth-... (leave blank to get SSH/login command)"
                    autoComplete="off"
                    className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                  />
                </div>
              </div>
            </div>

            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 pt-2">
              <span className="text-[11px] text-[var(--dd-muted)]">
                Nothing on this server stops during Step 2 preflight checks.
              </span>
              <button
                type="button"
                disabled={!step1Valid || runningPreflight || !helperReady}
                onClick={handleRunPreflight}
                className="w-full sm:w-auto inline-flex items-center justify-center gap-2 px-4 py-2 rounded-lg text-xs font-semibold bg-[var(--dd-accent)] text-white shadow-[0_1px_2px_rgba(15,23,42,0.22),inset_0_1px_0_rgba(255,255,255,0.16)] active:scale-[0.99] transition-all cursor-pointer disabled:bg-zinc-200 disabled:text-zinc-400 disabled:border-zinc-300/80 disabled:shadow-none disabled:cursor-not-allowed dark:disabled:bg-zinc-700/60 dark:disabled:text-zinc-500"
              >
                {runningPreflight ? (
                  <>
                    <Loader2 className="h-3.5 w-3.5 animate-spin shrink-0" />
                    Checking Target VPS...
                  </>
                ) : (
                  <>
                    Run Preflight &amp; Scan
                    <ArrowRight className="h-3.5 w-3.5 shrink-0" />
                  </>
                )}
              </button>
            </div>
          </div>

          <div className="lg:col-span-5 rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border)] p-4 sm:p-5 space-y-3">
            <h2 className="text-sm font-semibold text-[var(--dd-ink)] flex items-center gap-2">
              <HardDrive className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
              <span>What This Migration Protects</span>
            </h2>
            <div className="space-y-2.5 text-xs text-[var(--dd-soft)]">
              <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3">
                <div className="font-semibold text-[var(--dd-ink)]">1. Zero-Copy Streaming</div>
                <p className="mt-0.5 text-[11px] leading-relaxed">
                  Streams apps, DB volumes, local <code className="font-mono">dockdeck/*</code>{" "}
                  images, and Hermes Agent directly over SSH without filling up your old disk.
                </p>
              </div>
              <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3">
                <div className="font-semibold text-[var(--dd-ink)]">
                  2. Clean Consistent Cutover
                </div>
                <p className="mt-0.5 text-[11px] leading-relaxed">
                  Pre-pulls images while your old server stays online, then pauses old watchers,
                  stops DBs &amp; <code className="font-mono">cloudflared</code> cleanly, snapshots
                  SQLite via <code className="font-mono">VACUUM INTO</code>, and verifies target
                  health before finalizing.
                </p>
              </div>
              <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3">
                <div className="font-semibold text-[var(--dd-ink)]">
                  3. Split-Brain Safe Fence
                </div>
                <p className="mt-0.5 text-[11px] leading-relaxed">
                  Never deletes old files or volumes. If SSH drops after target services start, it
                  halts in <code className="font-mono">manual_intervention_required</code> instead
                  of blindly restarting both servers.
                </p>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* STEP 2 — Scan & Preflight */}
      {step === 2 && (
        <div className="space-y-4">
          {preflight && (
            <div
              className={`rounded-xl bg-[var(--dd-surface)] border border-l-[3px] p-4 space-y-3 ${
                preflight.ok
                  ? "border-[#10b981]/35 border-l-[#10b981]"
                  : "border-[var(--dd-crimson)]/40 border-l-[var(--dd-crimson)]"
              }`}
            >
              <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                <div className="flex items-center gap-2 min-w-0">
                  {preflight.ok ? (
                    <CheckCircle2 className="h-4 w-4 text-[var(--dd-emerald)] shrink-0" />
                  ) : (
                    <XCircle className="h-4 w-4 text-[var(--dd-crimson)] shrink-0" />
                  )}
                  <span className="text-sm font-semibold text-[var(--dd-ink)] truncate">
                    Target {targetHost} — {preflight.ok ? "Ready for Migration" : "Needs Attention"}
                  </span>
                </div>
                <div className="flex flex-wrap gap-1.5 tabular-nums">
                  {preflight.os_name && <LedgerTag variant="slate">{preflight.os_name}</LedgerTag>}
                  {preflight.arch && <LedgerTag variant="cyan">{preflight.arch}</LedgerTag>}
                  {preflight.ram_total_mb > 0 && (
                    <LedgerTag variant="slate">{preflight.ram_total_mb} MB RAM</LedgerTag>
                  )}
                  {preflight.disk_free_bytes > 0 && (
                    <LedgerTag variant={preflight.ok ? "emerald" : "crimson"}>
                      {formatBytes(preflight.disk_free_bytes)} free
                    </LedgerTag>
                  )}
                </div>
              </div>

              {preflight.host_fingerprint && (
                <div className="text-[11px] font-mono text-[var(--dd-muted)] break-all">
                  SSH fingerprint: {preflight.host_fingerprint}
                </div>
              )}

              {preflight.warnings.length > 0 && (
                <ul className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3 space-y-1 text-xs text-[var(--dd-amber)]">
                  {preflight.warnings.map((w, idx) => (
                    <li key={idx}>• {w}</li>
                  ))}
                </ul>
              )}
            </div>
          )}

          <div className="rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border)] p-4 sm:p-5 space-y-4">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold text-[var(--dd-ink)]">
                  Auto-Discovered Server Inventory
                </h2>
                <p className="text-xs text-[var(--dd-muted)] tabular-nums">
                  Estimated transfer: {formatBytes(selectedBytes)} (recommended target disk:{" "}
                  {formatBytes(Math.ceil(selectedBytes * 1.5) + 2 * 1024 ** 3)})
                </p>
              </div>
              <button
                type="button"
                onClick={rescanInventory}
                className="inline-flex items-center justify-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-[var(--dd-border-strong)] bg-[var(--dd-well)] text-[var(--dd-ink)] hover:opacity-90 cursor-pointer"
              >
                <RefreshCw className="h-3.5 w-3.5 shrink-0" />
                Rescan
              </button>
            </div>

            <div className="space-y-4">
              {groupedItems.map(([cat, list]) => (
                <div key={cat} className="space-y-1.5">
                  <div className="text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                    {CATEGORY_TITLES[cat] || cat}
                  </div>
                  <div className="divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)]/50 overflow-hidden">
                    {list.map((item) => {
                      const checked = item.locked || selectedIds.has(item.id);
                      return (
                        <label
                          key={item.id}
                          className={`flex items-start sm:items-center justify-between gap-3 px-3.5 py-2.5 text-xs ${
                            item.locked ? "opacity-95" : "cursor-pointer hover:bg-[var(--dd-well)]"
                          }`}
                        >
                          <div className="flex items-start gap-2.5 min-w-0">
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={item.locked}
                              onChange={() => toggleItem(item.id, item.locked)}
                              className="mt-0.5 accent-[var(--dd-accent)] shrink-0"
                            />
                            <div className="min-w-0">
                              <div className="font-medium text-[var(--dd-ink)] break-words">
                                {item.label}
                                {item.locked && (
                                  <span className="ml-2 text-[10px] font-mono text-[var(--dd-accent)]">
                                    REQUIRED
                                  </span>
                                )}
                              </div>
                              <div className="text-[11px] text-[var(--dd-muted)] break-words">
                                {item.detail}
                              </div>
                            </div>
                          </div>
                          <span className="font-mono text-[11px] text-[var(--dd-soft)] tabular-nums shrink-0">
                            {item.size_bytes > 0 ? formatBytes(item.size_bytes) : "Auto"}
                          </span>
                        </label>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>

            {scanData && scanData.excluded_auto.length > 0 && (
              <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3 space-y-1">
                <div className="text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                  Automatically Excluded (Safe Defaults)
                </div>
                <ul className="text-[11px] text-[var(--dd-soft)] space-y-0.5">
                  {scanData.excluded_auto.map((e, i) => (
                    <li key={i}>⊘ {e}</li>
                  ))}
                </ul>
              </div>
            )}

            <div className="flex flex-col-reverse sm:flex-row sm:items-center justify-between gap-2.5 pt-2 border-t border-[var(--dd-border)]">
              <button
                type="button"
                onClick={() => setStep(1)}
                className="w-full sm:w-auto inline-flex items-center justify-center gap-1.5 px-3.5 py-2 rounded-lg text-xs font-medium border border-[var(--dd-border-strong)] bg-[var(--dd-surface)] text-[var(--dd-ink)] hover:bg-[var(--dd-well)] cursor-pointer"
              >
                <ArrowLeft className="h-3.5 w-3.5 shrink-0" />
                Back
              </button>
              <button
                type="button"
                disabled={!preflight?.ok || starting}
                onClick={() => setConfirmStartOpen(true)}
                className="w-full sm:w-auto inline-flex items-center justify-center gap-2 px-4 py-2 rounded-lg text-xs font-semibold bg-[#047857] hover:bg-[#065f46] text-white shadow-[0_1px_2px_rgba(15,23,42,0.22),inset_0_1px_0_rgba(255,255,255,0.16)] active:scale-[0.99] transition-all cursor-pointer disabled:bg-zinc-200 disabled:text-zinc-400 disabled:border-zinc-300/80 disabled:shadow-none disabled:cursor-not-allowed dark:disabled:bg-zinc-700/60 dark:disabled:text-zinc-500"
              >
                Start Full Migration &amp; Cut Over
                <ArrowRight className="h-3.5 w-3.5 shrink-0" />
              </button>
            </div>
          </div>
        </div>
      )}

      {/* STEP 3 — Live Cutover Pipeline */}
      {step === 3 && status && (
        <div className="space-y-4">
          {status.status === "manual_intervention_required" && (
            <div className="rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-crimson)]/50 border-l-[3px] border-l-[var(--dd-crimson)] p-4 space-y-3">
              <div className="flex items-start gap-2.5">
                <ShieldAlert className="h-5 w-5 text-[var(--dd-crimson)] shrink-0 mt-0.5" />
                <div className="min-w-0">
                  <h2 className="text-sm font-semibold text-[var(--dd-ink)]">
                    Safe Fence Active — Manual Verification Required
                  </h2>
                  <p className="mt-1 text-xs text-[var(--dd-soft)] leading-relaxed">
                    {status.error ||
                      "SSH to the target VPS dropped after services started. DockDeck did NOT automatically restart this old server so your databases, cloudflared tunnel, and Hermes bot won't split-brain."}
                  </p>
                </div>
              </div>
              <div className="flex flex-col sm:flex-row gap-2">
                <button
                  type="button"
                  onClick={() => setConfirmForceRollbackOpen(true)}
                  className="inline-flex items-center justify-center gap-1.5 px-3.5 py-2 rounded-lg text-xs font-semibold bg-[#b91c1c] hover:bg-[#991b1b] text-white cursor-pointer"
                >
                  <RotateCcw className="h-3.5 w-3.5 shrink-0" />
                  Force Restart This Old Server
                </button>
              </div>
            </div>
          )}

          <div className="rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border)] p-4 sm:p-5 space-y-4">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold text-[var(--dd-ink)] flex items-center gap-2">
                  {status.status === "running" && (
                    <Loader2 className="h-4 w-4 text-[var(--dd-accent)] animate-spin shrink-0" />
                  )}
                  <span>
                    Migrating to{" "}
                    <span className="font-mono">{status.target_host || "target VPS"}</span>
                  </span>
                </h2>
                <div className="mt-0.5 text-xs font-mono text-[var(--dd-muted)] tabular-nums">
                  Elapsed: {formatDuration(status.started_at)} · State:{" "}
                  {MIGRATION_STATE_LABELS[status.status] || status.status}
                </div>
              </div>
              {status.status === "running" && (
                <button
                  type="button"
                  onClick={() => setConfirmCancelOpen(true)}
                  className="inline-flex items-center justify-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-semibold border border-[#b45309]/50 text-[var(--dd-amber)] hover:bg-[#b45309]/15 cursor-pointer"
                >
                  Cancel Migration
                </button>
              )}
              {status.status === "completed" && (
                <button
                  type="button"
                  onClick={() => setStep(4)}
                  className="inline-flex items-center justify-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-semibold bg-[#047857] text-white cursor-pointer"
                >
                  View Finish &amp; DNS
                  <ArrowRight className="h-3.5 w-3.5 shrink-0" />
                </button>
              )}
            </div>

            <div className="divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] overflow-hidden">
              {status.stages.map((st) => {
                const meta = STAGE_LABEL_STATUS[st.status] ?? STAGE_LABEL_STATUS.pending;
                return (
                  <div
                    key={st.id}
                    className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 px-3.5 py-2.5 bg-[var(--dd-well)]/40"
                  >
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-[var(--dd-ink)]">{st.label}</div>
                      {st.detail && (
                        <div className="text-[11px] font-mono text-[var(--dd-muted)] break-words">
                          {st.detail}
                        </div>
                      )}
                    </div>
                    <LedgerTag variant={meta.variant}>{meta.label}</LedgerTag>
                  </div>
                );
              })}
            </div>

            <div className="space-y-1.5">
              <div className="text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)] flex items-center gap-1.5">
                <Terminal className="h-3.5 w-3.5 shrink-0" />
                Live Worker Log (secrets redacted)
              </div>
              <pre className="max-h-72 overflow-auto rounded-lg bg-[#16161b] border border-white/10 p-3 text-[11px] font-mono leading-relaxed text-[#d4d1cc] whitespace-pre-wrap break-words">
                {status.log_tail || "Waiting for worker output..."}
              </pre>
            </div>

            {(status.status === "failed" || status.status === "rolled_back") && (
              <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-2 border-t border-[var(--dd-border)]">
                <span className="text-xs text-[var(--dd-soft)]">
                  {status.error || "Migration stopped cleanly."}
                </span>
                <button
                  type="button"
                  onClick={() => setStep(1)}
                  className="inline-flex items-center justify-center gap-1.5 px-3.5 py-2 rounded-lg text-xs font-medium border border-[var(--dd-border-strong)] bg-[var(--dd-well)] text-[var(--dd-ink)] cursor-pointer"
                >
                  <ArrowLeft className="h-3.5 w-3.5 shrink-0" />
                  Start Over
                </button>
              </div>
            )}
          </div>
        </div>
      )}

      {/* STEP 4 — Finish & Exabytes/DNS */}
      {step === 4 && status && (
        <div className="space-y-4">
          <div className="rounded-xl bg-[var(--dd-surface)] border border-[#10b981]/40 border-l-[3px] border-l-[#10b981] p-5 space-y-3">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <CheckCircle2 className="h-5 w-5 text-[var(--dd-emerald)] shrink-0" />
                <h2 className="text-base font-semibold text-[var(--dd-ink)]">
                  Cutover Complete — New VPS Is Live
                </h2>
              </div>
              <LedgerTag variant="emerald">Source in standby</LedgerTag>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 text-xs">
              <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3 space-y-1.5">
                <div className="text-[10px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                  New DockDeck Panel
                </div>
                <div className="font-mono text-[var(--dd-ink)] break-all">
                  {status.target_panel_url || "http://127.0.0.1:9000"}
                </div>
                {status.tailscale_login_hint && (
                  <div className="flex flex-col gap-1 pt-1">
                    <span className="text-[11px] text-[var(--dd-muted)]">
                      Connect Tailscale securely over SSH tunnel:
                    </span>
                    <div className="flex items-center justify-between gap-2 rounded bg-[#16161b] border border-white/10 px-2.5 py-1.5">
                      <code className="text-[11px] font-mono text-[#d4d1cc] break-all">
                        {status.tailscale_login_hint}
                      </code>
                      <button
                        type="button"
                        onClick={() => {
                          navigator.clipboard?.writeText(status.tailscale_login_hint);
                          pushToast("SSH tunnel command copied", "success");
                        }}
                        className="p-1 text-[#a39e98] hover:text-white shrink-0 cursor-pointer"
                        aria-label="Copy SSH tunnel command"
                      >
                        <Copy className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                )}
              </div>

              <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3 space-y-1.5">
                <div className="text-[10px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                  Verification Summary
                </div>
                {(status.health_summary.length > 0
                  ? status.health_summary
                  : ["Target DockDeck & services verified running"]
                ).map((h, i) => (
                  <div key={i} className="text-[var(--dd-emerald)] font-mono text-[11px]">
                    ✓ {h}
                  </div>
                ))}
                {status.changed_env_keys.length > 0 && (
                  <div className="text-[11px] text-[var(--dd-soft)] pt-1">
                    Updated URL env keys:{" "}
                    <span className="font-mono">{status.changed_env_keys.join(", ")}</span>
                  </div>
                )}
              </div>
            </div>
          </div>

          {/* Exabytes / Cloudflare DNS Helper */}
          {status.dns && status.dns.mode !== "keep" && (
            <div className="rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border)] border-l-[3px] border-l-[var(--dd-accent)] p-5 space-y-3">
              <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                <div>
                  <h3 className="text-sm font-semibold text-[var(--dd-ink)] flex items-center gap-2">
                    <Globe className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
                    <span>Exabytes / Cloudflare Domain ({status.dns.domain})</span>
                  </h3>
                  <p className="mt-0.5 text-xs text-[var(--dd-soft)]">
                    {status.dns.message}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => setSyncDnsModalOpen(true)}
                  className="w-full sm:w-auto inline-flex items-center justify-center gap-1.5 px-3.5 py-2 rounded-lg text-xs font-semibold bg-[var(--dd-accent)] text-white cursor-pointer"
                >
                  <RefreshCw className="h-3.5 w-3.5 shrink-0" />
                  Re-check / Sync DNS
                </button>
              </div>

              {status.dns.nameservers.length > 0 && (
                <div className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3.5 space-y-2">
                  <div className="text-[11px] font-mono uppercase tracking-wider text-[var(--dd-accent)]">
                    Paste these 2 nameservers in Exabytes Client Area
                  </div>
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                    {status.dns.nameservers.map((ns) => (
                      <div
                        key={ns}
                        className="flex items-center justify-between gap-2 rounded bg-[var(--dd-surface)] border border-[var(--dd-border)] px-3 py-2"
                      >
                        <code className="text-xs font-mono text-[var(--dd-ink)] break-all">
                          {ns}
                        </code>
                        <CopyChip value={ns} label="Copy" />
                      </div>
                    ))}
                  </div>
                </div>
              )}

              {status.dns.host_mappings.length > 0 && (
                <div className="space-y-1.5">
                  <div className="text-[11px] font-mono uppercase tracking-wider text-[var(--dd-muted)]">
                    Migrated Hostnames{" "}
                    {status.dns.dual_host ? "(Old domain kept active alongside new)" : ""}
                  </div>
                  <div className="divide-y divide-[var(--dd-border)] rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)]/40 text-xs font-mono">
                    {status.dns.host_mappings.map(([oldH, newH]) => {
                      const synced = status.dns?.updated_records.includes(newH);
                      return (
                        <div
                          key={`${oldH}->${newH}`}
                          className="flex flex-col sm:flex-row sm:items-center justify-between gap-1 px-3 py-2"
                        >
                          <span className="break-all text-[var(--dd-ink)]">
                            {oldH} → <span className="text-[var(--dd-accent)]">{newH}</span>
                          </span>
                          <LedgerTag variant={synced ? "emerald" : "slate"}>
                            {synced
                              ? "CNAME synced"
                              : status.dns?.tunnel_id
                                ? `${status.dns.tunnel_id.slice(0, 8)}...cfargotunnel.com`
                                : "Point to tunnel"}
                          </LedgerTag>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Cold Backup & Manual Rollback */}
          <div className="rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border)] p-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
            <div>
              <div className="text-xs font-semibold text-[var(--dd-ink)]">
                Old Server Preserved as Cold Backup
              </div>
              <div className="text-[11px] text-[var(--dd-soft)]">
                All files, Docker volumes, and <code className="font-mono">dockdeck.db</code> remain
                intact here with watchers paused.
              </div>
            </div>
            <button
              type="button"
              onClick={() => setConfirmRollbackOpen(true)}
              className="w-full sm:w-auto inline-flex items-center justify-center gap-1.5 px-3.5 py-2 rounded-lg text-xs font-semibold border border-[#b91c1c]/40 text-[var(--dd-crimson)] hover:bg-[#b91c1c]/15 cursor-pointer"
            >
              <RotateCcw className="h-3.5 w-3.5 shrink-0" />
              Rollback to This Server
            </button>
          </div>
        </div>
      )}

      {/* Custom In-Page Modals (Zero window.alert / confirm / prompt) */}
      <MigrationModal
        open={confirmStartOpen}
        tone="success"
        title={`Start full migration to ${targetHost}?`}
        description="Images will pre-pull while your current server stays live. Afterward, DockDeck pauses watchers, stops old apps/DBs/cloudflared cleanly, streams everything over encrypted SSH, and verifies the new VPS before finalizing."
        details={[
          `Target: ${sshUser}@${targetHost}:${parsedPort}`,
          `Estimated transfer: ${formatBytes(selectedBytes)} (${selectedIds.size} item(s))`,
          domainMode === "new"
            ? `Domain: ${currentDomain} -> ${newDomain} (${dualHost ? "dual-host continuity" : "replace immediately"})`
            : `Domain: Keep ${currentDomain} unchanged`,
          preflight?.dockdeck_exists
            ? "Warning: Existing DockDeck detected on target will be overwritten."
            : "Fresh target VPS detected.",
        ]}
        confirmCheckLabel={`I understand my current apps will briefly stop while cutting over to ${targetHost}.`}
        confirmLabel="Start Migration"
        loading={starting}
        onConfirm={handleStartConfirmed}
        onClose={() => setConfirmStartOpen(false)}
      />

      <MigrationModal
        open={confirmCancelOpen}
        tone="warning"
        title="Cancel active migration?"
        description={
          status?.past_downtime
            ? "Downtime has already started. Cancelling will attempt to stop the target safely and restart this old server (or halt in safe-fence mode if target state is uncertain)."
            : "This stops the migration before downtime begins. Your current server stays untouched."
        }
        confirmLabel="Yes, Cancel Migration"
        loading={busyAction}
        onConfirm={handleCancelConfirmed}
        onClose={() => setConfirmCancelOpen(false)}
      />

      <MigrationModal
        open={confirmRollbackOpen}
        tone="danger"
        title="Rollback and reactivate this old server?"
        description="Stop the new VPS's cloudflared tunnel, Hermes Agent, and databases FIRST to avoid split-brain writes or duplicate Telegram alerts."
        confirmCheckLabel="I have stopped the new VPS and want to resume this server as primary."
        confirmLabel="Rollback to This Server"
        loading={busyAction}
        onConfirm={() => handleRollbackConfirmed(false)}
        onClose={() => setConfirmRollbackOpen(false)}
      />

      <MigrationModal
        open={confirmForceRollbackOpen}
        tone="danger"
        title="Force restart this old server?"
        description="The worker could not verify that the target VPS stopped. Only force rollback after confirming the new VPS is powered off or disconnected from Cloudflare/Telegram."
        confirmCheckLabel="I confirmed the target VPS is stopped and accept responsibility for restarting this server."
        confirmLabel="Force Restart Old Server"
        loading={busyAction}
        onConfirm={() => handleRollbackConfirmed(true)}
        onClose={() => setConfirmForceRollbackOpen(false)}
      />

      <MigrationModal
        open={syncDnsModalOpen}
        tone="default"
        title="Re-check & Sync Cloudflare DNS"
        description="Enter a one-time Cloudflare API token (Zone:Read/Edit, DNS:Edit, Cloudflare Tunnel:Edit). It is used strictly in memory and never stored."
        inputLabel="Cloudflare API Token"
        inputPlaceholder="Paste one-time token..."
        inputType="password"
        inputRequired
        inputHint="If your Exabytes nameservers are still propagating, DockDeck will show the 2 required nameservers again without breaking your live VPS."
        confirmLabel="Check & Sync DNS"
        loading={busyAction}
        onConfirm={handleSyncDnsSubmit}
        onClose={() => setSyncDnsModalOpen(false)}
      />
    </div>
  );
}
