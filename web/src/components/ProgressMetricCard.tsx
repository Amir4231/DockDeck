import { useId, useMemo, useState } from "react";
import { ArrowDown, ArrowRight, ArrowUp, BarChart3, TrendingUp } from "lucide-react";

export interface SeriesPoint {
  value: number;
  date: string;
}

export interface PeriodOption {
  label: string;
  points?: number;
}

export type MetricAccent = "copper" | "teal" | "emerald" | "amber" | "crimson";
export type ChartView = "curve" | "bars";

const ACCENT_STYLES: Record<MetricAccent, { stroke: string; text: string; glow: string }> = {
  copper: { stroke: "#e78a53", text: "var(--dd-accent)", glow: "rgba(231, 138, 83, 0.22)" },
  teal: { stroke: "#5f8787", text: "var(--dd-teal)", glow: "rgba(95, 135, 135, 0.24)" },
  emerald: { stroke: "#34d399", text: "var(--dd-emerald)", glow: "rgba(52, 211, 153, 0.20)" },
  amber: { stroke: "#f59e0b", text: "var(--dd-amber)", glow: "rgba(245, 158, 11, 0.20)" },
  crimson: { stroke: "#f87171", text: "var(--dd-crimson)", glow: "rgba(248, 113, 113, 0.20)" },
};

const DEFAULT_PERIODS: PeriodOption[] = [
  { label: "15m", points: 12 },
  { label: "30m", points: 24 },
  { label: "All" },
];

/** Build a smooth cubic bezier SVG path string with Y strictly clamped inside [minY, maxY]. */
function buildSmoothPath(
  pts: { x: number; y: number }[],
  minY: number,
  maxY: number
): string {
  if (pts.length === 0) return "";
  if (pts.length === 1) return `M ${pts[0].x} ${pts[0].y}`;
  const clampY = (y: number) => Math.max(minY, Math.min(maxY, y));
  let d = `M ${pts[0].x.toFixed(1)} ${pts[0].y.toFixed(1)}`;
  for (let i = 0; i < pts.length - 1; i++) {
    const p0 = pts[i === 0 ? i : i - 1];
    const p1 = pts[i];
    const p2 = pts[i + 1];
    const p3 = pts[i + 2 < pts.length ? i + 2 : i + 1];
    const cp1x = p1.x + (p2.x - p0.x) / 6;
    const cp1y = clampY(p1.y + (p2.y - p0.y) / 6);
    const cp2x = p2.x - (p3.x - p1.x) / 6;
    const cp2y = clampY(p2.y - (p3.y - p1.y) / 6);
    d += ` C ${cp1x.toFixed(1)} ${cp1y.toFixed(1)}, ${cp2x.toFixed(1)} ${cp2y.toFixed(1)}, ${p2.x.toFixed(1)} ${p2.y.toFixed(1)}`;
  }
  return d;
}

function formatPointLabel(raw: string): string {
  if (!raw) return "";
  const match = raw.match(/(\d{2}:\d{2})/);
  if (match) return match[1];
  return raw.slice(0, 14);
}

/**
 * Adapted from 21st.dev "Progress Metric Card" (@makviesainte, id 15024)
 * structured into 3 strict non-overlapping vertical bands:
 * 1) Header controls band  2) Dot-matrix chart + headline band  3) Opaque footer stats band
 */
export function ProgressMetricCard({
  title,
  headline,
  subtitle,
  unit = "%",
  accent = "copper",
  data,
  fallbackValue = 0,
  deltaLabel = "vs window",
  defaultView = "curve",
  periodOptions = DEFAULT_PERIODS,
  showStats = true,
  className = "",
}: {
  title: string;
  headline: string;
  subtitle?: string;
  unit?: string;
  accent?: MetricAccent;
  data: SeriesPoint[];
  fallbackValue?: number;
  deltaLabel?: string;
  defaultView?: ChartView;
  periodOptions?: PeriodOption[];
  showStats?: boolean;
  className?: string;
}) {
  const uid = useId().replace(/:/g, "");
  const gridId = `dd-grid-${uid}`;
  const gradId = `dd-area-${uid}`;
  const [view, setView] = useState<ChartView>(defaultView);
  const [selectedPeriod, setSelectedPeriod] = useState(
    periodOptions[periodOptions.length - 1]?.label ?? "All"
  );
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const normalizedSeries = useMemo(() => {
    const clean = data.filter((p) => Number.isFinite(p.value));
    if (clean.length >= 2) {
      return clean;
    }
    const base = clean.length === 1 ? clean[0].value : fallbackValue;
    return [
      { value: Math.max(0, base), date: "Init" },
      { value: Math.max(0, base), date: "Live" },
    ];
  }, [data, fallbackValue]);

  const activePeriodObj =
    periodOptions.find((p) => p.label === selectedPeriod) ?? periodOptions[periodOptions.length - 1];

  const visibleData = useMemo(() => {
    const count = activePeriodObj?.points;
    let slice =
      count && count < normalizedSeries.length ? normalizedSeries.slice(-count) : normalizedSeries;
    if (slice.length > 44) {
      const step = Math.ceil(slice.length / 44);
      slice = slice.filter((_, idx) => idx % step === 0 || idx === slice.length - 1);
    }
    return slice;
  }, [normalizedSeries, activePeriodObj]);

  const stats = useMemo(() => {
    const vals = visibleData.map((d) => d.value);
    const first = vals[0] ?? 0;
    const last = vals[vals.length - 1] ?? 0;
    const net = last - first;
    const sum = vals.reduce((acc, v) => acc + v, 0);
    return {
      net,
      peak: vals.length ? Math.max(...vals) : 0,
      low: vals.length ? Math.min(...vals) : 0,
      avg: vals.length ? sum / vals.length : 0,
    };
  }, [visibleData]);

  const color = ACCENT_STYLES[accent];
  const trendState: "up" | "down" | "flat" =
    Math.abs(stats.net) < 0.35 ? "flat" : stats.net > 0 ? "up" : "down";
  const TrendIcon = trendState === "flat" ? ArrowRight : trendState === "up" ? ArrowUp : ArrowDown;

  // Chart stage SVG projection (Band 2 only; top 30px is reserved runway for the hover badge)
  const W = 380;
  const H = 128;
  const PAD_X = 12;
  const PAD_TOP = 30;
  const PAD_BOT = 8;

  const points = useMemo(() => {
    const vals = visibleData.map((d) => d.value);
    const rawMin = Math.min(...vals);
    const rawMax = Math.max(...vals);
    const span = Math.max(6, rawMax - rawMin);
    const min = Math.max(0, rawMin - span * 0.2);
    const max = unit === "%" ? Math.min(100, rawMax + span * 0.22) : rawMax + span * 0.22;
    const range = Math.max(1, max - min);

    return visibleData.map((d, i) => {
      const x =
        visibleData.length === 1
          ? W / 2
          : PAD_X + (i / (visibleData.length - 1)) * (W - PAD_X * 2);
      const y = H - PAD_BOT - ((d.value - min) / range) * (H - PAD_TOP - PAD_BOT);
      return { x, y, value: d.value, date: d.date };
    });
  }, [visibleData, unit]);

  const curvePath = useMemo(() => buildSmoothPath(points, PAD_TOP, H - PAD_BOT), [points]);
  const areaPath = useMemo(() => {
    if (points.length < 2) return "";
    const first = points[0];
    const last = points[points.length - 1];
    return `${curvePath} L ${last.x.toFixed(1)} ${H} L ${first.x.toFixed(1)} ${H} Z`;
  }, [curvePath, points]);

  const activeIdx = hoverIdx !== null && points[hoverIdx] ? hoverIdx : null;
  const hoveredPt = activeIdx !== null ? points[activeIdx] : null;
  const netSign = stats.net >= 0 ? "+" : "−";

  return (
    <div
      className={`relative flex w-full min-w-0 flex-col overflow-hidden rounded-xl border border-[var(--dd-border)] bg-[var(--dd-surface)] shadow-[var(--dd-shadow-card)] ${className}`}
    >
      {/* Top 2.5px warm accent rule */}
      <div
        className="h-[2.5px] w-full shrink-0"
        style={{
          background: `linear-gradient(90deg, ${color.stroke}, transparent 85%)`,
        }}
      />

      {/* BAND 1: Normal-flow Header Controls (strictly above chart & hover chip) */}
      <div className="relative z-10 flex flex-wrap items-center justify-between gap-2 px-4 sm:px-5 pt-3.5 pb-2">
        <div className="flex items-center gap-2">
          <h3 className="font-mono text-xs font-semibold uppercase tracking-wider text-[var(--dd-soft)]">
            {title}
          </h3>
          <div className="inline-flex items-center rounded-md border border-[var(--dd-border)] bg-[var(--dd-well)]/90 p-0.5">
            <button
              type="button"
              onClick={() => setView("curve")}
              title="Smooth curve view"
              aria-label="Smooth curve view"
              className={`rounded-[4px] p-1 transition-colors cursor-pointer ${
                view === "curve"
                  ? "bg-[var(--dd-surface)] text-[var(--dd-ink)] shadow-xs"
                  : "text-[var(--dd-muted)] hover:text-[var(--dd-ink)]"
              }`}
            >
              <TrendingUp size={12} />
            </button>
            <button
              type="button"
              onClick={() => setView("bars")}
              title="Bar view"
              aria-label="Bar view"
              className={`rounded-[4px] p-1 transition-colors cursor-pointer ${
                view === "bars"
                  ? "bg-[var(--dd-surface)] text-[var(--dd-ink)] shadow-xs"
                  : "text-[var(--dd-muted)] hover:text-[var(--dd-ink)]"
              }`}
            >
              <BarChart3 size={12} />
            </button>
          </div>
        </div>

        <div className="flex items-center gap-2 text-xs">
          <span
            className="inline-flex items-center gap-0.5 font-mono text-[11px] font-medium tabular-nums"
            style={{ color: color.text }}
          >
            <TrendIcon size={12} strokeWidth={2.4} />
            <span>
              {Math.abs(stats.net).toFixed(1)}
              {unit}
            </span>
          </span>
          <div className="inline-flex items-center rounded-md border border-[var(--dd-border)] bg-[var(--dd-well)]/85 p-0.5 font-mono text-[10px]">
            {periodOptions.map((opt) => (
              <button
                key={opt.label}
                type="button"
                onClick={() => setSelectedPeriod(opt.label)}
                className={`rounded-[4px] px-1.5 py-0.5 transition-colors cursor-pointer ${
                  selectedPeriod === opt.label
                    ? "bg-[var(--dd-surface)] text-[var(--dd-ink)] font-semibold shadow-xs"
                    : "text-[var(--dd-muted)] hover:text-[var(--dd-ink)]"
                }`}
              >
                {opt.label}
              </button>
            ))}
          </div>
        </div>
      </div>

      {/* BAND 2: Dedicated Chart + Headline Stage */}
      <div
        className="relative flex-1 min-h-[128px] flex items-end px-4 sm:px-5 pb-4 pt-7 overflow-hidden"
        onMouseLeave={() => setHoverIdx(null)}
        onMouseMove={(e) => {
          if (points.length === 0) return;
          const rect = e.currentTarget.getBoundingClientRect();
          const chartStart = rect.left + rect.width * 0.36;
          const chartWidth = Math.max(1, rect.width * 0.64);
          const relX = Math.max(0, Math.min(1, (e.clientX - chartStart) / chartWidth));
          const idx = Math.round(relX * (points.length - 1));
          setHoverIdx(idx);
        }}
      >
        {/* Right-aligned Dot-Matrix + Chart Plot */}
        <div className="pointer-events-none absolute inset-y-0 right-0 w-[68%] sm:w-[62%] z-0 select-none">
          <div
            className="absolute inset-0"
            style={{
              background: `linear-gradient(to left, ${color.glow}, transparent 78%)`,
            }}
          />
          <div
            className="absolute inset-0 text-[var(--dd-ink)]/[0.14]"
            style={{
              WebkitMaskImage: "linear-gradient(to right, transparent, black 55%)",
              maskImage: "linear-gradient(to right, transparent, black 55%)",
            }}
          >
            <svg className="h-full w-full" aria-hidden="true">
              <defs>
                <pattern id={gridId} width="14" height="14" patternUnits="userSpaceOnUse">
                  <circle cx="1.2" cy="1.2" r="1" fill="currentColor" />
                </pattern>
              </defs>
              <rect width="100%" height="100%" fill={`url(#${gridId})`} />
            </svg>
          </div>

          <svg
            viewBox={`0 0 ${W} ${H}`}
            preserveAspectRatio="none"
            className="relative z-10 h-full w-full"
            aria-hidden="true"
          >
            <defs>
              <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor={color.stroke} stopOpacity="0.34" />
                <stop offset="100%" stopColor={color.stroke} stopOpacity="0.01" />
              </linearGradient>
            </defs>

            {view === "curve" ? (
              <>
                {areaPath && <path d={areaPath} fill={`url(#${gradId})`} />}
                {curvePath && (
                  <path
                    d={curvePath}
                    fill="none"
                    stroke={color.stroke}
                    strokeWidth="2.4"
                    strokeLinecap="round"
                  />
                )}
                {hoveredPt ? (
                  <>
                    <line
                      x1={hoveredPt.x}
                      y1={PAD_TOP - 6}
                      x2={hoveredPt.x}
                      y2={H}
                      stroke={color.stroke}
                      strokeOpacity="0.45"
                      strokeDasharray="3 3"
                    />
                    <circle cx={hoveredPt.x} cy={hoveredPt.y} r="7" fill={color.stroke} opacity="0.22" />
                    <circle
                      cx={hoveredPt.x}
                      cy={hoveredPt.y}
                      r="3.6"
                      fill={color.stroke}
                      stroke="var(--dd-surface)"
                      strokeWidth="1.5"
                    />
                  </>
                ) : (
                  points.length > 0 && (
                    <>
                      <circle
                        cx={points[points.length - 1].x}
                        cy={points[points.length - 1].y}
                        r="6.5"
                        fill={color.stroke}
                        opacity="0.2"
                      />
                      <circle
                        cx={points[points.length - 1].x}
                        cy={points[points.length - 1].y}
                        r="3.2"
                        fill={color.stroke}
                      />
                    </>
                  )
                )}
              </>
            ) : (
              points.map((pt, idx) => {
                const slot = (W - PAD_X * 2) / Math.max(1, points.length);
                const barW = Math.max(3, Math.min(14, slot * 0.68));
                const barH = Math.max(4, H - PAD_BOT - pt.y);
                const isActive = activeIdx === idx || (activeIdx === null && idx === points.length - 1);
                return (
                  <rect
                    key={idx}
                    x={pt.x - barW / 2}
                    y={H - barH}
                    width={barW}
                    height={barH}
                    rx="2.5"
                    fill={color.stroke}
                    fillOpacity={isActive ? 0.95 : 0.42}
                  />
                );
              })
            )}
          </svg>
        </div>

        {/* Left legibility scrim so sharp spikes never cross behind numbers */}
        <div
          className="pointer-events-none absolute inset-y-0 left-0 w-[62%] sm:w-[54%] z-[5]"
          style={{
            background: "linear-gradient(to right, var(--dd-surface) 58%, transparent 100%)",
          }}
        />

        {/* Hover inspect badge lives cleanly in Band 2's reserved top runway */}
        {hoveredPt && (
          <div className="pointer-events-none absolute top-1.5 right-4 z-20 rounded-[4px] border border-[var(--dd-border-strong)] bg-[var(--dd-surface)]/95 px-2 py-0.5 font-mono text-[11px] tabular-nums text-[var(--dd-ink)] shadow-sm">
            {hoveredPt.value.toFixed(1)}
            {unit}{" "}
            <span className="text-[var(--dd-muted)]">· {formatPointLabel(hoveredPt.date)}</span>
          </div>
        )}

        {/* Headline Metric & Subtitle */}
        <div className="pointer-events-none relative z-10 max-w-[65%] sm:max-w-[54%]">
          <div className="text-3xl sm:text-[42px] font-semibold leading-none tracking-tight tabular-nums text-[var(--dd-ink)]">
            {headline}
          </div>
          {subtitle && (
            <div className="mt-1.5 font-mono text-[11px] text-[var(--dd-muted)] truncate">
              {subtitle}
            </div>
          )}
        </div>
      </div>

      {/* BAND 3: Opaque Footer Stats Bar */}
      <div className="relative z-10 flex flex-wrap items-center justify-between gap-2 border-t border-[var(--dd-border)] bg-[var(--dd-well)]/75 px-4 sm:px-5 py-2.5 text-xs">
        <div className="font-mono text-[11px] tabular-nums">
          <span className="font-semibold" style={{ color: color.text }}>
            {netSign}
            {Math.abs(stats.net).toFixed(1)}
            {unit}
          </span>{" "}
          <span className="text-[var(--dd-muted)]">{deltaLabel}</span>
        </div>
        {showStats && (
          <div className="flex items-center gap-2 font-mono text-[11px] tabular-nums text-[var(--dd-muted)]">
            <span>
              <strong className="font-medium text-[var(--dd-ink)]">
                {stats.peak.toFixed(0)}
                {unit}
              </strong>{" "}
              peak
            </span>
            <span className="opacity-40">·</span>
            <span>
              <strong className="font-medium text-[var(--dd-ink)]">
                {stats.low.toFixed(0)}
                {unit}
              </strong>{" "}
              low
            </span>
            <span className="opacity-40">·</span>
            <span>
              <strong className="font-medium text-[var(--dd-ink)]">
                {stats.avg.toFixed(0)}
                {unit}
              </strong>{" "}
              avg
            </span>
          </div>
        )}
      </div>
    </div>
  );
}
