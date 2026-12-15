import { useCallback, useEffect, useMemo, useState } from "react";
import { apiFetch, HostTelemetry } from "../lib/api";
import { Frame, LedgerTag, SlidingTabs, useToast } from "../components/InkPrimitives";
import { ProgressMetricCard } from "../components/ProgressMetricCard";

interface TelemetrySample {
  recorded_at: string;
  cpu_percent: number;
  ram_percent: number;
}

interface TelemetryFullResponse {
  range: string;
  samples: TelemetrySample[];
  full: {
    summary: HostTelemetry;
    hostname: string;
    os_name: string;
    kernel_version: string;
    cpu_brand: string;
    physical_cores: number;
    logical_cores: number;
    uptime_human: string;
    load_1m: number;
    load_5m: number;
    load_15m: number;
    swap_used_gb: number;
    swap_total_gb: number;
    swap_percent: number;
    cores: { name: string; usage_percent: number; frequency_mhz: number }[];
    disks: {
      name: string;
      mount_point: string;
      fs_type: string;
      used_gb: number;
      free_gb: number;
      total_gb: number;
      used_percent: number;
    }[];
    thermals: { label: string; temp_c: number }[];
    networks: { interface: string; rx_mb: number; tx_mb: number }[];
    containers: {
      name: string;
      project_slug: string;
      cpu_percent: number;
      mem_used_mb: number;
      mem_limit_mb: number;
      mem_percent: number;
    }[];
  };
}

function thresholdColor(pct: number, baseVar: string): string {
  if (pct >= 90) return "var(--dd-crimson)";
  if (pct >= 72) return "var(--dd-amber)";
  return baseVar;
}

export function TelemetryPage() {
  const { pushToast } = useToast();
  const [range, setRange] = useState<"1h" | "6h" | "24h">("1h");
  const [data, setData] = useState<TelemetryFullResponse | null>(null);

  const load = useCallback(async () => {
    try {
      const res = await apiFetch<TelemetryFullResponse>(`/api/v1/telemetry?range=${range}`);
      setData(res);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load telemetry", "error");
    }
  }, [range, pushToast]);

  useEffect(() => {
    load();
    const timer = setInterval(() => {
      if (!document.hidden) load();
    }, 3000);
    return () => clearInterval(timer);
  }, [load]);

  const cpuSeries = useMemo(() => {
    if (!data) return [];
    const pts = data.samples.map((s) => ({ value: s.cpu_percent, date: s.recorded_at }));
    pts.push({ value: data.full.summary.cpu_percent, date: "Live" });
    return pts;
  }, [data]);

  const ramSeries = useMemo(() => {
    if (!data) return [];
    const pts = data.samples.map((s) => ({ value: s.ram_percent, date: s.recorded_at }));
    pts.push({ value: data.full.summary.ram_percent, date: "Live" });
    return pts;
  }, [data]);

  if (!data) {
    return <div className="h-56 nf-paper animate-pulse" />;
  }

  const { full } = data;

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <p className="text-xs text-[var(--nf-muted)] break-words">
          <span className="font-mono text-[var(--nf-ink)]">{full.hostname}</span> — {full.cpu_brand}{" "}
          ({full.physical_cores}C/{full.logical_cores}T), uptime {full.uptime_human}
        </p>
        <SlidingTabs
          tabs={[
            { id: "1h", label: "1 Hour" },
            { id: "6h", label: "6 Hours" },
            { id: "24h", label: "24 Hours" },
          ]}
          active={range}
          onChange={(r) => setRange(r)}
        />
      </div>

      {/* Historical Trend Cards (21st.dev ProgressMetricCard) */}
      <div className="grid gap-4 lg:grid-cols-2">
        <ProgressMetricCard
          title="CPU Utilization"
          headline={`${full.summary.cpu_percent.toFixed(1)}%`}
          subtitle={`Load ${full.load_1m.toFixed(2)} / ${full.load_5m.toFixed(2)} / ${full.load_15m.toFixed(2)}`}
          unit="%"
          accent="vermilion"
          data={cpuSeries}
          fallbackValue={full.summary.cpu_percent}
          deltaLabel={`in ${range} range`}
        />
        <ProgressMetricCard
          title="Memory Utilization"
          headline={`${full.summary.ram_percent}%`}
          subtitle={`${full.summary.ram_used_gb.toFixed(1)} / ${full.summary.ram_total_gb.toFixed(1)} GB (Swap ${full.swap_percent}%)`}
          unit="%"
          accent="teal"
          data={ramSeries}
          fallbackValue={full.summary.ram_percent}
          deltaLabel={`in ${range} range`}
        />
      </div>

      {/* Per-Core CPU + Load */}
      <div className="grid gap-5 lg:grid-cols-2">
        <Frame className="p-4 sm:p-5 space-y-3 min-w-0">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-sm font-semibold text-[var(--nf-ink)]">CPU Cores</h2>
            <span className="font-mono text-xs tabular-nums text-[var(--nf-muted)]">
              Load {full.load_1m.toFixed(2)} / {full.load_5m.toFixed(2)} / {full.load_15m.toFixed(2)}
            </span>
          </div>
          <div className="grid grid-cols-2 gap-2.5">
            {full.cores.map((c) => (
              <div key={c.name} className="nf-card p-2.5 space-y-1.5 min-w-0">
                <div className="flex justify-between font-mono text-[11px] tabular-nums">
                  <span className="text-[var(--nf-soft)] truncate">{c.name}</span>
                  <span className="text-[var(--nf-ink)]">{c.usage_percent.toFixed(0)}%</span>
                </div>
                <div className="h-1.5 rounded-full bg-[var(--dd-well)] overflow-hidden">
                  <div
                    className="h-full transition-all duration-300"
                    style={{
                      width: `${Math.min(100, c.usage_percent)}%`,
                      backgroundColor: thresholdColor(c.usage_percent, "var(--dd-accent)"),
                    }}
                  />
                </div>
              </div>
            ))}
          </div>
        </Frame>

        <Frame className="p-4 sm:p-5 space-y-4 min-w-0">
          <h2 className="text-sm font-semibold text-[var(--nf-ink)]">Disks & Thermals</h2>
          <div className="space-y-2">
            {full.disks.slice(0, 4).map((d) => (
              <div key={d.mount_point} className="nf-card p-3 space-y-1.5 min-w-0">
                <div className="flex items-center justify-between gap-2 font-mono text-xs tabular-nums">
                  <span className="text-[var(--nf-ink)] truncate">
                    {d.mount_point} ({d.fs_type})
                  </span>
                  <span className="text-[var(--nf-muted)] shrink-0">
                    {d.used_gb.toFixed(1)} / {d.total_gb.toFixed(1)} GB ({d.used_percent}%)
                  </span>
                </div>
                <div className="h-1.5 rounded-full bg-[var(--dd-well)] overflow-hidden">
                  <div
                    className="h-full transition-all duration-300"
                    style={{
                      width: `${d.used_percent}%`,
                      backgroundColor: thresholdColor(d.used_percent, "var(--dd-teal)"),
                    }}
                  />
                </div>
              </div>
            ))}
          </div>

          {full.thermals.length > 0 && (
            <div className="flex flex-wrap gap-2 pt-2 border-t border-[var(--nf-line)]">
              {full.thermals.map((t) => (
                <LedgerTag key={t.label} variant={t.temp_c >= 82 ? "amber" : "slate"}>
                  {t.label}: {t.temp_c.toFixed(0)}°C
                </LedgerTag>
              ))}
            </div>
          )}
        </Frame>
      </div>

      {/* Container Compute Breakdown */}
      <Frame className="p-4 sm:p-5 space-y-3">
        <h2 className="text-sm font-semibold text-[var(--nf-ink)]">Container Resource Usage</h2>
        {full.containers.length === 0 ? (
          <div className="text-xs text-[var(--nf-muted)]">No running containers.</div>
        ) : (
          <div className="divide-y divide-[var(--nf-line)] rounded-lg overflow-hidden border border-[var(--nf-line)]">
            {full.containers.map((c) => (
              <div
                key={c.name}
                className="p-3 bg-[var(--nf-card)] flex flex-col sm:flex-row sm:items-center justify-between gap-2 font-mono text-xs tabular-nums"
              >
                <span className="text-[var(--nf-ink)] font-semibold truncate">{c.name}</span>
                <div className="flex flex-wrap gap-4 text-[var(--nf-muted)]">
                  <span>CPU {c.cpu_percent.toFixed(2)}%</span>
                  <span>
                    RAM {c.mem_used_mb.toFixed(0)} / {c.mem_limit_mb.toFixed(0)} MB ({c.mem_percent}%)
                  </span>
                </div>
              </div>
            ))}
          </div>
        )}
      </Frame>
    </div>
  );
}
