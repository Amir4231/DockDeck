import { useEffect, useMemo, useState } from "react";
import { Cpu, Download, FileCode2, Globe, Layers, Server } from "lucide-react";

function StepDoneIcon({ className = "" }: { className?: string }) {
  return (
    <svg
      className={className}
      width="14"
      height="14"
      viewBox="0 0 20 20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M4.5 10.5l3.5 3.5 7.5-8" />
    </svg>
  );
}

/** Live 4-stage horizontal hairline pipeline for an active deployment in ProjectDetailPage. */
export function LiveDeployPipelineCard({
  deployId,
  stage,
  doneStatus,
  branch,
  latestLogLine,
  slug,
  buildMode = "local_buildkit",
  onCancel,
  cancelling = false,
}: {
  deployId: number;
  stage: string;
  doneStatus: string | null;
  branch: string;
  latestLogLine?: string;
  slug: string;
  buildMode?: string;
  onCancel?: () => void;
  cancelling?: boolean;
}) {
  const stageList = useMemo(() => {
    if (buildMode === "github_actions") {
      return [
        { key: "wiring", label: "Wire Workflow", sub: ".github/workflows", icon: FileCode2 },
        { key: "building", label: "Actions Build", sub: "GHCR image", icon: Cpu },
        { key: "pulling", label: "Pull & Swap", sub: "Zero-downtime", icon: Download },
        { key: "live", label: "Traefik Live", sub: "HTTPS ingress", icon: Globe },
      ];
    }
    if (buildMode === "upload") {
      return [
        { key: "cloning", label: "Extract Drop", sub: "Source bundle", icon: FileCode2 },
        { key: "building", label: "BuildKit Cache", sub: "On-host layers", icon: Cpu },
        { key: "healthcheck", label: "Blue/Green Swap", sub: "Healthcheck", icon: Layers },
        { key: "live", label: "Traefik Live", sub: "HTTPS ingress", icon: Globe },
      ];
    }
    if (buildMode === "prebuilt_image") {
      return [
        { key: "pulling", label: "Pull Image", sub: "Registry check", icon: Download },
        { key: "starting", label: "Start Slot", sub: "Compose up", icon: Server },
        { key: "healthcheck", label: "Healthcheck", sub: "Readiness gate", icon: Layers },
        { key: "live", label: "Traefik Live", sub: "HTTPS ingress", icon: Globe },
      ];
    }
    return [
      { key: "cloning", label: "Fetch Source", sub: "Tarball archive", icon: FileCode2 },
      { key: "building", label: "BuildKit Cache", sub: "On-host layers", icon: Cpu },
      { key: "healthcheck", label: "Blue/Green Swap", sub: "Zero-downtime", icon: Layers },
      { key: "live", label: "Traefik Live", sub: "HTTPS ingress", icon: Globe },
    ];
  }, [buildMode]);

  const [elapsedSec, setElapsedSec] = useState(0);
  useEffect(() => {
    if (doneStatus) return;
    setElapsedSec(0);
    const id = setInterval(() => {
      setElapsedSec((prev) => prev + 1);
    }, 1000);
    return () => clearInterval(id);
  }, [deployId, doneStatus]);

  const currentIdx = useMemo(() => {
    if (buildMode === "github_actions") {
      if (stage === "starting" || stage === "healthcheck") return 2;
      if (stage === "live") return 3;
      const idx = stageList.findIndex((s) => s.key === stage);
      return idx === -1 ? 0 : idx;
    }
    if (buildMode === "prebuilt_image") {
      if (stage === "live") return 3;
      const idx = stageList.findIndex((s) => s.key === stage);
      return idx === -1 ? 0 : idx;
    }
    if (stage === "starting") return 2;
    if (stage === "live") return 3;
    const idx = stageList.findIndex((s) => s.key === stage);
    return idx === -1 ? 0 : idx;
  }, [buildMode, stage, stageList]);

  const isCancelled = doneStatus === "cancelled";

  return (
    <div className="surface-card overflow-hidden">
      {/* Top hairline header */}
      <div className="px-4 py-2.5 border-b border-[var(--dd-border)] bg-[var(--dd-well)]/70 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2.5 text-xs font-medium text-[var(--dd-soft)]">
          <span
            className={`h-2 w-2 rounded-[2px] shrink-0 ${
              doneStatus === "success"
                ? "bg-[var(--dd-emerald)]"
                : doneStatus === "failed"
                  ? "bg-[var(--dd-crimson)]"
                  : isCancelled
                    ? "bg-[var(--dd-muted)]"
                    : "bg-[var(--dd-amber)] dd-pulse-soft"
            }`}
          />
          <span className="font-semibold text-[var(--dd-ink)]">
            Deployment #{deployId}
          </span>
          <span className="font-mono text-[11px] text-[var(--dd-muted)]">{slug}</span>
          {!doneStatus && (
            <span className="px-1.5 py-0.5 rounded-[3px] border border-[var(--dd-border)] bg-[var(--dd-surface)] text-[11px] font-medium text-[var(--dd-amber)] tabular-nums">
              {elapsedSec}s
            </span>
          )}
        </div>
        <div className="flex items-center gap-2.5">
          <span className="font-mono text-[11px] text-[var(--dd-muted)]">
            {buildMode === "upload" ? "drag-drop" : branch || "main"}
          </span>
          {!doneStatus && onCancel && (
            <button
              type="button"
              disabled={cancelling}
              onClick={onCancel}
              className="nf-btn nf-btn-danger nf-btn-sm py-0.5 px-2 text-[11px]"
            >
              {cancelling ? "Cancelling..." : "Cancel"}
            </button>
          )}
        </div>
      </div>

      {/* 4-column hairline-divided stage strip */}
      <div className="grid grid-cols-2 lg:grid-cols-4 divide-y lg:divide-y-0 lg:divide-x divide-[var(--dd-border)] bg-[var(--dd-surface)]">
        {stageList.map((st, idx) => {
          const Icon = st.icon;
          const failedHere = doneStatus === "failed" && idx === currentIdx;
          const cancelledHere = isCancelled && idx === currentIdx;
          const completed =
            doneStatus === "success" || (!failedHere && !cancelledHere && currentIdx > idx);
          const active = !doneStatus && currentIdx === idx;

          const topRuleColor = failedHere
            ? "bg-[var(--dd-crimson)]"
            : cancelledHere
              ? "bg-[var(--dd-muted)]"
              : completed
                ? "bg-[var(--dd-emerald)]"
                : active
                  ? "bg-[var(--dd-amber)]"
                  : "bg-transparent";

          const statusLabel = failedHere
            ? "Failed"
            : cancelledHere
              ? "Cancelled"
              : completed
                ? "Done"
                : active
                  ? "Running"
                  : "Queued";

          const statusColor = failedHere
            ? "text-[var(--dd-crimson)]"
            : cancelledHere
              ? "text-[var(--dd-muted)]"
              : completed
                ? "text-[var(--dd-emerald)]"
                : active
                  ? "text-[var(--dd-amber)]"
                  : "text-[var(--dd-muted)]";

          return (
            <div
              key={st.key}
              className={`relative p-3.5 min-w-0 transition-colors ${
                active ? "bg-[var(--dd-surface-hover)]" : ""
              }`}
            >
              <div className={`absolute inset-x-0 top-0 h-[2px] ${topRuleColor}`} />
              <div className="flex items-center justify-between gap-2 mb-1.5">
                <span className={`text-[11px] font-semibold ${statusColor}`}>
                  {statusLabel}
                </span>
                {completed ? (
                  <StepDoneIcon className="text-[var(--dd-emerald)] shrink-0" />
                ) : (
                  <Icon className={`h-3.5 w-3.5 shrink-0 ${statusColor}`} />
                )}
              </div>
              <div className="text-xs font-semibold text-[var(--dd-ink)] truncate">{st.label}</div>
              <div className="mt-0.5 text-[11px] text-[var(--dd-muted)] truncate">{st.sub}</div>
            </div>
          );
        })}
      </div>

      {/* Live stream tail */}
      <div className="border-t border-[var(--dd-border)] bg-[var(--dd-well)]/50 px-4 py-2 flex items-center gap-2">
        <span className="font-mono text-xs text-[var(--dd-accent)] shrink-0">&gt;</span>
        <span className="font-mono text-[11px] text-[var(--dd-soft)] truncate">
          {latestLogLine || "Streaming deployment events..."}
        </span>
      </div>
    </div>
  );
}
