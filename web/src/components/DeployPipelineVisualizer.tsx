import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import {
  Box,
  Check,
  ChevronRight,
  Cpu,
  Database,
  Download,
  FileCode2,
  GitBranch,
  Globe,
  Layers,
  Server,
} from "lucide-react";
import { ActivityView } from "../lib/api";

function PipelineConnector({
  active = true,
  delay = "0s",
}: {
  active?: boolean;
  delay?: string;
}) {
  return (
    <div className="hidden lg:flex items-center justify-center w-9 shrink-0" aria-hidden="true">
      <div className="relative w-full h-[2px] bg-[var(--dd-border-strong)] overflow-hidden rounded-full">
        {active && (
          <span
            className="dd-beam absolute inset-y-0 left-0 w-4 rounded-full bg-gradient-to-r from-transparent via-[var(--dd-accent)] to-[var(--dd-accent-soft)]"
            style={{ animationDelay: delay }}
          />
        )}
      </div>
      <ChevronRight className="h-3.5 w-3.5 -ml-1 text-[var(--dd-accent)] shrink-0" />
    </div>
  );
}

/**
 * Adapted from 21st.dev "AI Agent Pipeline" (@monolythdev, id 20802)
 * into a crisp, theme-aware Darkmatter GitHub -> Actions -> DockDeck -> Fleet pipeline.
 */
export function OverviewPipelineCard({
  baseDomain,
  totalProjects,
  runningProjects,
  managedDatabasesCount,
  hostRunningContainers,
  hostTotalContainers,
  hostHealthPercent,
  dockerConnected,
  githubConnected,
  githubUsername,
  recentEvents,
}: {
  baseDomain: string;
  totalProjects: number;
  runningProjects: number;
  managedDatabasesCount: number;
  hostRunningContainers: number;
  hostTotalContainers: number;
  hostHealthPercent: number;
  dockerConnected: boolean;
  githubConnected: boolean;
  githubUsername: string;
  recentEvents: ActivityView[];
}) {
  const tickerItems = useMemo(() => {
    if (recentEvents.length > 0) {
      return recentEvents.slice(0, 6).map(
        (ev) =>
          `${ev.action_label} · ${ev.project_slug || "platform"} → ${ev.summary} (${ev.created_at})`
      );
    }
    return [
      `GitHub runner pipeline ready — push to tracked branch to auto-build via GHCR.`,
      `Traefik v3 wildcard ingress listening on *.${baseDomain}.`,
      `Host Fleet: ${hostRunningContainers}/${hostTotalContainers} containers active (${hostHealthPercent.toFixed(0)}% healthy).`,
      `Managed Databases: ${managedDatabasesCount} stateful volume-backed service(s) running.`,
    ];
  }, [
    recentEvents,
    baseDomain,
    hostRunningContainers,
    hostTotalContainers,
    hostHealthPercent,
    managedDatabasesCount,
  ]);

  const [msgIdx, setMsgIdx] = useState(0);

  useEffect(() => {
    const id = setInterval(() => {
      setMsgIdx((prev) => (prev + 1) % tickerItems.length);
    }, 3400);
    return () => clearInterval(id);
  }, [tickerItems.length]);

  return (
    <div className="surface-card overflow-hidden">
      {/* Header */}
      <div className="px-4 py-2.5 border-b border-[var(--dd-border)] bg-[var(--dd-well)]/65 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <span
            className={`h-2 w-2 rounded-[2px] shrink-0 dd-pulse-soft ${
              dockerConnected ? "bg-[var(--dd-emerald)]" : "bg-[var(--dd-crimson)]"
            }`}
          />
          <span className="font-mono text-[10px] font-semibold tracking-[0.12em] uppercase text-[var(--dd-soft)]">
            DELIVERY PIPELINE · LIVE
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2 font-mono text-[10px] text-[var(--dd-muted)] tabular-nums">
          <span className="px-1.5 py-0.5 rounded-[3px] border border-[var(--dd-border)] bg-[var(--dd-surface)]">
            {githubConnected ? `github:@${githubUsername}` : "github:unlinked"}
          </span>
          <span className="px-1.5 py-0.5 rounded-[3px] border border-[var(--dd-border)] bg-[var(--dd-surface)]">
            *.{baseDomain}
          </span>
        </div>
      </div>

      {/* Architectural Node Pipeline Stage */}
      <div className="bg-[var(--dd-canvas)]/55 bg-canvas-dots px-4 sm:px-5 py-5">
        <div className="grid grid-cols-1 lg:grid-cols-[1fr_auto_1fr_auto_1.15fr_auto_1.25fr] items-center gap-3 lg:gap-1.5">
          {/* Node 1: GitHub Repo */}
          <Link
            to="/new"
            className="group rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] hover:border-[var(--dd-border-strong)] p-3 transition-colors min-w-0"
          >
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <span className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">
                SOURCE
              </span>
              <span className="h-6 w-6 rounded-md bg-[var(--dd-well)] border border-[var(--dd-border)] flex items-center justify-center shrink-0">
                <GitBranch className="h-3.5 w-3.5 text-[var(--dd-soft)] group-hover:text-[var(--dd-accent)] transition-colors" />
              </span>
            </div>
            <div className="text-sm font-semibold text-[var(--dd-ink)] truncate">GitHub Repo</div>
            <div className="mt-0.5 font-mono text-[10px] text-[var(--dd-muted)] truncate">
              {githubConnected ? `@${githubUsername} · push` : "push-to-deploy"}
            </div>
          </Link>

          <PipelineConnector active delay="0s" />

          {/* Node 2: Actions CI */}
          <div className="rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] p-3 min-w-0">
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <span className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">
                ACTIONS CI
              </span>
              <span className="h-6 w-6 rounded-md bg-[var(--dd-well)] border border-[var(--dd-border)] flex items-center justify-center shrink-0">
                <Cpu className="h-3.5 w-3.5 text-[var(--dd-soft)]" />
              </span>
            </div>
            <div className="text-sm font-semibold text-[var(--dd-ink)] truncate">Build & Push</div>
            <div className="mt-0.5 font-mono text-[10px] text-[var(--dd-muted)] truncate">
              ghcr.io/sha-*
            </div>
          </div>

          <PipelineConnector active delay="0.45s" />

          {/* Node 3: Hero DockDeck Control Plane */}
          <div className="relative rounded-xl border border-[var(--dd-accent)]/60 bg-[var(--dd-surface)] p-3.5 shadow-[0_2px_14px_-8px_rgba(231,138,83,0.45)] min-w-0 overflow-hidden">
            <div
              aria-hidden="true"
              className="absolute inset-x-4 top-0 h-[2px] rounded-full bg-[var(--dd-accent)]"
            />
            <div className="flex items-center justify-between gap-2 mb-1.5">
              <span className="font-mono text-[9px] font-semibold uppercase tracking-wider text-[var(--dd-accent)]">
                CONTROL PLANE
              </span>
              <span className="h-6 w-6 rounded-md bg-[var(--dd-accent)]/12 border border-[var(--dd-accent)]/30 flex items-center justify-center shrink-0">
                <Server className="h-3.5 w-3.5 text-[var(--dd-accent)]" />
              </span>
            </div>
            <div className="text-sm font-bold text-[var(--dd-ink)] truncate">DockDeck Engine</div>
            <div className="mt-1 flex items-center justify-between gap-2">
              <span className="font-mono text-[10px] text-[var(--dd-soft)] truncate">
                compose + traefik
              </span>
              {/* Level horizontal status lights (opacity-only pulse, zero transform drift) */}
              <span className="inline-flex items-center gap-1 shrink-0" aria-hidden="true">
                <span className="h-1.5 w-1.5 rounded-[1px] bg-[var(--dd-accent)] dd-pulse-soft" />
                <span
                  className="h-1.5 w-1.5 rounded-[1px] bg-[var(--dd-teal)] dd-pulse-soft"
                  style={{ animationDelay: "0.35s" }}
                />
                <span
                  className="h-1.5 w-1.5 rounded-[1px] bg-[var(--dd-emerald)] dd-pulse-soft"
                  style={{ animationDelay: "0.7s" }}
                />
              </span>
            </div>
          </div>

          {/* Fan-out Branch Connector (Desktop) */}
          <div className="hidden lg:flex items-center justify-center w-8 h-[116px] shrink-0" aria-hidden="true">
            <svg viewBox="0 0 32 116" className="w-8 h-[116px] overflow-visible">
              <path
                d="M 0 58 C 14 58, 16 18, 32 18"
                fill="none"
                stroke="var(--dd-border-strong)"
                strokeWidth="1.5"
                strokeDasharray="3 3"
              />
              <path
                d="M 0 58 L 32 58"
                fill="none"
                stroke="var(--dd-border-strong)"
                strokeWidth="1.5"
                strokeDasharray="3 3"
              />
              <path
                d="M 0 58 C 14 58, 16 98, 32 98"
                fill="none"
                stroke="var(--dd-border-strong)"
                strokeWidth="1.5"
                strokeDasharray="3 3"
              />
              <circle cx="30" cy="18" r="2.2" fill="var(--dd-accent)" />
              <circle cx="30" cy="58" r="2.2" fill="var(--dd-teal)" />
              <circle
                cx="30"
                cy="98"
                r="2.2"
                fill={dockerConnected ? "var(--dd-emerald)" : "var(--dd-crimson)"}
              />
            </svg>
          </div>

          {/* Right Fan-out Target Stack */}
          <div className="space-y-2 min-w-0">
            <Link
              to="/"
              className="flex items-center justify-between gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] hover:border-[var(--dd-border-strong)] px-3 py-2 text-xs transition-colors"
            >
              <span className="flex items-center gap-2 min-w-0">
                <Layers className="h-3.5 w-3.5 text-[var(--dd-accent)] shrink-0" />
                <span className="font-medium text-[var(--dd-ink)] truncate">Apps</span>
              </span>
              <span className="flex items-center gap-2 font-mono text-[11px] tabular-nums text-[var(--dd-muted)] shrink-0">
                <span>
                  {runningProjects}/{totalProjects} live
                </span>
                <span
                  className={`h-2 w-2 rounded-[2px] ${
                    runningProjects > 0 ? "bg-[var(--dd-emerald)]" : "bg-[var(--dd-faint)]"
                  }`}
                />
              </span>
            </Link>

            <Link
              to="/databases"
              className="flex items-center justify-between gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] hover:border-[var(--dd-border-strong)] px-3 py-2 text-xs transition-colors"
            >
              <span className="flex items-center gap-2 min-w-0">
                <Database className="h-3.5 w-3.5 text-[var(--dd-teal)] shrink-0" />
                <span className="font-medium text-[var(--dd-ink)] truncate">Databases</span>
              </span>
              <span className="flex items-center gap-2 font-mono text-[11px] tabular-nums text-[var(--dd-muted)] shrink-0">
                <span>{managedDatabasesCount} svc</span>
                <span className="h-2 w-2 rounded-[2px] bg-[var(--dd-teal)]" />
              </span>
            </Link>

            <Link
              to="/telemetry"
              className="flex items-center justify-between gap-2 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)] hover:border-[var(--dd-border-strong)] px-3 py-2 text-xs transition-colors"
            >
              <span className="flex items-center gap-2 min-w-0">
                <Box className="h-3.5 w-3.5 text-[var(--dd-soft)] shrink-0" />
                <span className="font-medium text-[var(--dd-ink)] truncate">Host Fleet</span>
              </span>
              <span className="flex items-center gap-2 font-mono text-[11px] tabular-nums text-[var(--dd-muted)] shrink-0">
                <span>
                  {hostRunningContainers}/{hostTotalContainers} up
                </span>
                <span
                  className={`h-2 w-2 rounded-[2px] ${
                    dockerConnected ? "bg-[var(--dd-emerald)]" : "bg-[var(--dd-crimson)]"
                  }`}
                />
              </span>
            </Link>
          </div>
        </div>
      </div>

      {/* Live Execution / Event Ticker */}
      <div className="border-t border-[var(--dd-border)] bg-[var(--dd-surface)] px-4 py-2.5">
        <div className="flex items-center gap-2 min-h-[20px]">
          <span className="font-mono text-xs font-semibold text-[var(--dd-accent)] shrink-0">›</span>
          <div
            key={msgIdx}
            className="dd-ticker-in font-mono text-[11px] text-[var(--dd-soft)] leading-relaxed truncate"
          >
            {tickerItems[msgIdx]}
          </div>
        </div>
      </div>

      {/* Bottom Metric Strip */}
      <div className="border-t border-[var(--dd-border)] bg-[var(--dd-well)]/70 px-4 py-2.5 flex flex-wrap items-center gap-x-6 gap-y-2">
        <div>
          <div className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">APPS</div>
          <div className="font-mono text-sm font-semibold tabular-nums text-[var(--dd-ink)]">
            {runningProjects}/{totalProjects}
          </div>
        </div>
        <div>
          <div className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">
            CONTAINERS
          </div>
          <div className="font-mono text-sm font-semibold tabular-nums text-[var(--dd-ink)]">
            {hostRunningContainers}/{hostTotalContainers}
          </div>
        </div>
        <div>
          <div className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">
            DATABASES
          </div>
          <div className="font-mono text-sm font-semibold tabular-nums text-[var(--dd-ink)]">
            {managedDatabasesCount}
          </div>
        </div>
        <div>
          <div className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">
            FLEET HEALTH
          </div>
          <div className="font-mono text-sm font-semibold tabular-nums text-[var(--dd-accent)]">
            {hostHealthPercent.toFixed(0)}%
          </div>
        </div>
        <div className="ml-auto text-right hidden sm:block">
          <div className="font-mono text-[9px] uppercase tracking-wider text-[var(--dd-muted)]">STACK</div>
          <div className="font-mono text-[11px] text-[var(--dd-soft)]">
            GitHub Actions · GHCR · Traefik v3
          </div>
        </div>
      </div>
    </div>
  );
}

/** Live 4-stage pipeline for an active deployment in ProjectDetailPage. */
export function LiveDeployPipelineCard({
  deployId,
  stage,
  doneStatus,
  branch,
  latestLogLine,
  slug,
}: {
  deployId: number;
  stage: string;
  doneStatus: string | null;
  branch: string;
  latestLogLine?: string;
  slug: string;
}) {
  const stageList = [
    { key: "wiring", label: "Wire Workflow", sub: ".github/workflows", icon: FileCode2 },
    { key: "building", label: "Actions Build", sub: "GHCR image", icon: Cpu },
    { key: "pulling", label: "Pull & Inspect", sub: "docker compose", icon: Download },
    { key: "live", label: "Traefik Live", sub: "HTTPS ingress", icon: Globe },
  ];

  const mappedIdx =
    stage === "starting" ? 2 : stage === "live" ? 3 : stageList.findIndex((s) => s.key === stage);
  const currentIdx = mappedIdx === -1 ? 0 : mappedIdx;

  return (
    <div className="surface-card overflow-hidden">
      <div className="px-4 py-2 border-b border-[var(--dd-border)] bg-[var(--dd-well)]/65 flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 font-mono text-[10px] uppercase tracking-[0.1em] text-[var(--dd-soft)]">
          <span
            className={`h-2 w-2 rounded-[2px] shrink-0 ${
              doneStatus === "success"
                ? "bg-[var(--dd-emerald)]"
                : doneStatus === "failed"
                  ? "bg-[var(--dd-crimson)]"
                  : "bg-[var(--dd-accent)] dd-pulse-soft"
            }`}
          />
          <span>
            DEPLOY #{deployId} · {slug}
          </span>
        </div>
        <span className="font-mono text-[10px] text-[var(--dd-muted)]">branch:{branch || "main"}</span>
      </div>

      <div className="bg-[var(--dd-canvas)]/55 bg-canvas-dots px-4 py-4">
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-[1fr_auto_1fr_auto_1fr_auto_1fr] items-center gap-2.5 lg:gap-1.5">
          {stageList.map((st, idx) => {
            const Icon = st.icon;
            const failedHere = doneStatus === "failed" && idx === currentIdx;
            const completed = doneStatus === "success" || (!failedHere && currentIdx > idx);
            const active = !doneStatus && currentIdx === idx;

            const cardCls = failedHere
              ? "border-[var(--dd-crimson)]/60 bg-[var(--dd-crimson)]/[0.08]"
              : completed
                ? "border-[var(--dd-emerald)]/45 bg-[var(--dd-surface)]"
                : active
                  ? "border-[var(--dd-accent)] bg-[var(--dd-surface)] shadow-[0_2px_12px_-6px_rgba(231,138,83,0.45)]"
                  : "border-[var(--dd-border)] bg-[var(--dd-surface)] opacity-75";

            const statusLabel = failedHere
              ? "FAILED"
              : completed
                ? "DONE"
                : active
                  ? "RUNNING"
                  : "QUEUED";

            const statusColor = failedHere
              ? "text-[var(--dd-crimson)]"
              : completed
                ? "text-[var(--dd-emerald)]"
                : active
                  ? "text-[var(--dd-accent)]"
                  : "text-[var(--dd-faint)]";

            return (
              <div key={st.key} className="contents">
                <div className={`rounded-lg border p-3 min-w-0 transition-colors ${cardCls}`}>
                  <div className="flex items-center justify-between gap-2 mb-1">
                    <span className={`font-mono text-[9px] font-semibold uppercase tracking-wider ${statusColor}`}>
                      {statusLabel}
                    </span>
                    {completed ? (
                      <Check className="h-3.5 w-3.5 text-[var(--dd-emerald)] shrink-0" />
                    ) : (
                      <Icon className={`h-3.5 w-3.5 shrink-0 ${statusColor}`} />
                    )}
                  </div>
                  <div className="text-xs font-semibold text-[var(--dd-ink)] truncate">{st.label}</div>
                  <div className="mt-0.5 font-mono text-[10px] text-[var(--dd-muted)] truncate">{st.sub}</div>
                </div>
                {idx < stageList.length - 1 && (
                  <PipelineConnector active={!doneStatus && idx <= currentIdx} delay={`${idx * 0.25}s`} />
                )}
              </div>
            );
          })}
        </div>
      </div>

      <div className="border-t border-[var(--dd-border)] bg-[var(--dd-surface)] px-4 py-2 flex items-center gap-2">
        <span className="font-mono text-xs text-[var(--dd-accent)] shrink-0">›</span>
        <span className="font-mono text-[11px] text-[var(--dd-soft)] truncate">
          {latestLogLine || "Streaming deployment events from runner..."}
        </span>
      </div>
    </div>
  );
}
