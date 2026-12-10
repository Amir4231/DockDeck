import { useCallback, useEffect, useState } from "react";
import { ActivityView, apiFetch } from "../lib/api";
import { Frame, LedgerTag, ledgerVariantFromClass, useToast } from "../components/InkPrimitives";

export function ActivityPage() {
  const { pushToast } = useToast();
  const [events, setEvents] = useState<ActivityView[]>([]);
  const [q, setQ] = useState("");
  const [status, setStatus] = useState("all");

  const load = useCallback(async () => {
    try {
      const params = new URLSearchParams();
      if (q.trim()) params.set("q", q.trim());
      if (status !== "all") params.set("status", status);
      const res = await apiFetch<ActivityView[]>(`/api/v1/activity?${params.toString()}`);
      setEvents(res);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load activity", "error");
    }
  }, [q, status, pushToast]);

  useEffect(() => {
    load();
  }, [load]);

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="font-mono text-xs text-[var(--nf-muted)]">
          Showing {events.length} recent audit event(s)
        </div>
        <div className="flex flex-col sm:flex-row gap-2">
          <input
            type="text"
            value={q}
            onChange={(e) => setQ(e.target.value)}
            placeholder="Search events..."
            className="nf-input w-full sm:w-56"
          />
          <select value={status} onChange={(e) => setStatus(e.target.value)}>
            <option value="all">All events</option>
            <option value="ok">Recorded</option>
            <option value="warn">Warnings</option>
            <option value="error">Failures</option>
          </select>
        </div>
      </div>

      <Frame className="p-4 sm:p-5">
        {events.length === 0 ? (
          <div className="nf-card p-6 text-center text-xs text-[var(--nf-muted)]">
            No matching activity events.
          </div>
        ) : (
          <div className="divide-y divide-[var(--nf-line)] border border-[var(--nf-line)]">
            {events.map((ev) => (
              <div
                key={ev.id}
                className="p-3.5 bg-[var(--nf-card)] flex flex-col gap-1.5 sm:flex-row sm:items-center sm:justify-between"
              >
                <div className="space-y-1 min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <LedgerTag variant={ledgerVariantFromClass(ev.status_class)}>
                      {ev.status_label}
                    </LedgerTag>
                    <span className="text-xs font-semibold text-[var(--nf-ink)]">
                      {ev.action_label}
                    </span>
                    {ev.project_slug && (
                      <span className="font-mono text-[11px] text-[var(--nf-accent)]">
                        /{ev.project_slug}
                      </span>
                    )}
                  </div>
                  <p className="text-xs text-[var(--nf-soft)] break-words">{ev.summary}</p>
                </div>
                <div className="font-mono text-[11px] text-[var(--nf-faint)] shrink-0 tabular-nums">
                  {ev.actor_label} · {ev.created_at}
                </div>
              </div>
            ))}
          </div>
        )}
      </Frame>
    </div>
  );
}
