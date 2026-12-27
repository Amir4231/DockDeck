import { useEffect, useState } from "react";
import { AlertTriangle, KeyRound, ShieldAlert, X } from "lucide-react";

interface MigrationModalProps {
  open: boolean;
  title: string;
  description: string;
  tone?: "default" | "warning" | "danger" | "success";
  confirmLabel: string;
  cancelLabel?: string;
  loading?: boolean;
  inputLabel?: string;
  inputPlaceholder?: string;
  inputType?: "text" | "password";
  inputRequired?: boolean;
  inputHint?: string;
  confirmCheckLabel?: string;
  details?: string[];
  onConfirm: (inputValue: string) => void | Promise<void>;
  onClose: () => void;
}

export function MigrationModal({
  open,
  title,
  description,
  tone = "default",
  confirmLabel,
  cancelLabel = "Cancel",
  loading = false,
  inputLabel,
  inputPlaceholder,
  inputType = "password",
  inputRequired = false,
  inputHint,
  confirmCheckLabel,
  details,
  onConfirm,
  onClose,
}: MigrationModalProps) {
  const [inputVal, setInputVal] = useState("");
  const [checked, setChecked] = useState(false);

  useEffect(() => {
    if (open) {
      setInputVal("");
      setChecked(false);
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !loading) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, loading, onClose]);

  if (!open) return null;

  const canSubmit =
    !loading &&
    (!inputRequired || inputVal.trim().length > 0) &&
    (!confirmCheckLabel || checked);

  const stripeColor =
    tone === "danger"
      ? "border-t-[var(--dd-crimson)]"
      : tone === "warning"
        ? "border-t-[var(--dd-amber)]"
        : tone === "success"
          ? "border-t-[var(--dd-emerald)]"
          : "border-t-[var(--dd-accent)]";

  const confirmBtnClass =
    tone === "danger"
      ? "bg-[#b91c1c] hover:bg-[#991b1b] text-white border border-[#991b1b]/60"
      : tone === "warning"
        ? "bg-[#b45309] hover:bg-[#92400e] text-white border border-[#92400e]/60"
        : tone === "success"
          ? "bg-[#047857] hover:bg-[#065f46] text-white border border-[#065f46]/60"
          : "bg-[var(--dd-accent)] hover:opacity-95 text-white border border-black/15";

  const Icon =
    tone === "danger" ? ShieldAlert : tone === "warning" ? AlertTriangle : KeyRound;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-[#141418]/65 backdrop-blur-xs"
      role="dialog"
      aria-modal="true"
      aria-labelledby="migration-modal-title"
      onClick={() => {
        if (!loading) onClose();
      }}
    >
      <div
        className={`w-full max-w-lg rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-border-strong)] border-t-[3px] ${stripeColor} shadow-2xl overflow-hidden`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-3 px-5 pt-4 pb-3 border-b border-[var(--dd-border)]">
          <div className="flex items-start gap-2.5 min-w-0">
            <Icon
              className={`h-4 w-4 mt-0.5 shrink-0 ${
                tone === "danger"
                  ? "text-[var(--dd-crimson)]"
                  : tone === "warning"
                    ? "text-[var(--dd-amber)]"
                    : tone === "success"
                      ? "text-[var(--dd-emerald)]"
                      : "text-[var(--dd-accent)]"
              }`}
            />
            <div className="min-w-0">
              <h3
                id="migration-modal-title"
                className="text-sm font-semibold text-[var(--dd-ink)] leading-snug"
              >
                {title}
              </h3>
              <p className="mt-1 text-xs text-[var(--dd-soft)] leading-relaxed">
                {description}
              </p>
            </div>
          </div>
          <button
            type="button"
            disabled={loading}
            onClick={onClose}
            aria-label="Close modal"
            className="p-1 rounded-md text-[var(--dd-muted)] hover:text-[var(--dd-ink)] hover:bg-[var(--dd-well)] transition-colors shrink-0 cursor-pointer disabled:opacity-40"
          >
            <X className="h-4 w-4 shrink-0" />
          </button>
        </div>

        <div className="px-5 py-4 space-y-3.5">
          {details && details.length > 0 && (
            <ul className="rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] p-3 space-y-1.5 text-xs text-[var(--dd-soft)] font-mono">
              {details.map((d, idx) => (
                <li key={idx} className="leading-snug break-words">
                  • {d}
                </li>
              ))}
            </ul>
          )}

          {inputLabel && (
            <div className="space-y-1.5">
              <label className="block text-xs font-medium text-[var(--dd-ink)]">
                {inputLabel}
              </label>
              <div className="flex items-center gap-2 rounded-lg bg-[var(--dd-well)] border border-[var(--dd-border)] px-3 py-2 focus-within:border-[var(--dd-accent)] focus-within:ring-1 focus-within:ring-[var(--dd-accent)]">
                <KeyRound className="h-3.5 w-3.5 text-[var(--dd-muted)] shrink-0" />
                <input
                  type={inputType}
                  value={inputVal}
                  onChange={(e) => setInputVal(e.target.value)}
                  placeholder={inputPlaceholder}
                  autoFocus
                  autoComplete="off"
                  className="flex-1 min-w-0 bg-transparent text-xs font-mono text-[var(--dd-ink)] placeholder:text-[var(--dd-muted)] focus:outline-none"
                />
              </div>
              {inputHint && (
                <p className="text-[11px] text-[var(--dd-muted)]">{inputHint}</p>
              )}
            </div>
          )}

          {confirmCheckLabel && (
            <label className="flex items-start gap-2.5 text-xs text-[var(--dd-soft)] cursor-pointer select-none">
              <input
                type="checkbox"
                checked={checked}
                onChange={(e) => setChecked(e.target.checked)}
                className="mt-0.5 accent-[var(--dd-accent)] shrink-0"
              />
              <span>{confirmCheckLabel}</span>
            </label>
          )}
        </div>

        <div className="flex flex-col-reverse sm:flex-row sm:justify-end gap-2 px-5 py-3.5 border-t border-[var(--dd-border)] bg-[var(--dd-well)]/50">
          <button
            type="button"
            disabled={loading}
            onClick={onClose}
            className="w-full sm:w-auto px-3.5 py-2 rounded-lg text-xs font-medium border border-[var(--dd-border-strong)] bg-[var(--dd-surface)] text-[var(--dd-ink)] hover:bg-[var(--dd-well)] transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {cancelLabel}
          </button>
          <button
            type="button"
            disabled={!canSubmit}
            onClick={() => onConfirm(inputVal.trim())}
            className={`w-full sm:w-auto px-4 py-2 rounded-lg text-xs font-semibold shadow-[0_1px_2px_rgba(15,23,42,0.22),inset_0_1px_0_rgba(255,255,255,0.16)] active:scale-[0.99] transition-all cursor-pointer disabled:bg-zinc-200 disabled:text-zinc-400 disabled:border-zinc-300/80 disabled:shadow-none disabled:cursor-not-allowed dark:disabled:bg-zinc-700/60 dark:disabled:text-zinc-500 ${confirmBtnClass}`}
          >
            {loading ? "Working..." : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
