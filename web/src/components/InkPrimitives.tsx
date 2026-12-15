import React, { createContext, useCallback, useContext, useLayoutEffect, useRef, useState } from "react";
import { Copy, X } from "lucide-react";

function InlineCheckIcon({ className = "" }: { className?: string }) {
  return (
    <svg
      className={className}
      width="13"
      height="13"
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

type TopAccent = "cobalt" | "copper" | "teal" | "navy" | "blue" | "emerald" | "amber" | "crimson";

const ACCENT_TOP: Record<TopAccent, string> = {
  cobalt: "border-t-[3px] border-t-[var(--dd-accent)]",
  copper: "border-t-[3px] border-t-[var(--dd-accent)]",
  teal: "border-t-[3px] border-t-[var(--dd-teal)]",
  navy: "border-t-[3px] border-t-[var(--dd-accent)]",
  blue: "border-t-[3px] border-t-[var(--dd-accent)]",
  emerald: "border-t-[3px] border-t-[var(--dd-emerald)]",
  amber: "border-t-[3px] border-t-[var(--dd-amber)]",
  crimson: "border-t-[3px] border-t-[var(--dd-crimson)]",
};

export function Frame({
  children,
  className = "",
  topAccent,
  stageFrame = false,
}: {
  children: React.ReactNode;
  className?: string;
  brackets?: boolean;
  topAccent?: TopAccent;
  stageFrame?: boolean;
}) {
  const accentCls = topAccent ? ACCENT_TOP[topAccent] : "";
  const stageCls = stageFrame ? "dd-stage-frame" : "";
  return <div className={`surface-card ${accentCls} ${stageCls} ${className}`}>{children}</div>;
}

export function LedgerTag({
  children,
  variant = "slate",
  className = "",
  dot = false,
}: {
  children: React.ReactNode;
  variant?: "emerald" | "amber" | "crimson" | "cyan" | "teal" | "slate";
  className?: string;
  dot?: boolean;
}) {
  return (
    <span className={`ledger-tag ledger-tag-${variant} ${className}`}>
      {dot && (
        <span
          className="inline-block h-1.5 w-1.5 rounded-[1px]"
          style={{
            backgroundColor:
              variant === "emerald"
                ? "var(--dd-emerald)"
                : variant === "amber"
                  ? "var(--dd-amber)"
                  : variant === "crimson"
                    ? "var(--dd-crimson)"
                    : variant === "teal"
                      ? "var(--dd-teal)"
                      : variant === "cyan"
                        ? "var(--dd-accent)"
                        : "var(--dd-muted)",
          }}
        />
      )}
      {children}
    </span>
  );
}

export function ledgerVariantFromClass(cls: string): "emerald" | "amber" | "crimson" | "cyan" | "teal" | "slate" {
  if (cls.includes("emerald")) return "emerald";
  if (cls.includes("amber")) return "amber";
  if (cls.includes("crimson")) return "crimson";
  if (cls.includes("teal")) return "teal";
  if (cls.includes("cyan")) return "cyan";
  return "slate";
}

export function Button({
  children,
  variant = "secondary",
  size = "md",
  className = "",
  ...rest
}: React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "accent" | "secondary" | "success" | "warning" | "danger";
  size?: "sm" | "md";
}) {
  const v =
    variant === "primary"
      ? "nf-btn-primary"
      : variant === "accent"
        ? "nf-btn-accent"
        : variant === "success"
          ? "nf-btn-success"
          : variant === "warning"
            ? "nf-btn-warning"
            : variant === "danger"
              ? "nf-btn-danger"
              : "nf-btn-secondary";
  const s = size === "sm" ? "nf-btn-sm" : "";
  return (
    <button type={rest.type ?? "button"} className={`nf-btn ${v} ${s} ${className}`} {...rest}>
      {children}
    </button>
  );
}

export function SlidingTabs<T extends string>({
  tabs,
  active,
  onChange,
}: {
  tabs: { id: T; label: string; badge?: string | number }[];
  active: T;
  onChange: (id: T) => void;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const btnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const [pill, setPill] = useState({ left: 0, width: 0, ready: false });

  useLayoutEffect(() => {
    const el = btnRefs.current[active];
    const container = containerRef.current;
    if (el && container) {
      setPill({ left: el.offsetLeft, width: el.offsetWidth, ready: true });
    }
  }, [active, tabs]);

  return (
    <div
      ref={containerRef}
      className="relative inline-flex max-w-full overflow-x-auto no-scrollbar items-center rounded-lg border border-[var(--dd-border)] bg-[var(--dd-well)] p-1"
    >
      {pill.ready && (
        <span
          aria-hidden="true"
          className="pointer-events-none absolute top-1 bottom-1 rounded-md bg-[var(--dd-surface)] border border-[var(--dd-border)] shadow-xs transition-all duration-200"
          style={{
            left: `${pill.left}px`,
            width: `${pill.width}px`,
            transitionTimingFunction: "cubic-bezier(0.16, 1, 0.3, 1)",
          }}
        />
      )}
      {tabs.map((t) => {
        const isActive = t.id === active;
        return (
          <button
            key={t.id}
            ref={(node) => {
              btnRefs.current[t.id] = node;
            }}
            type="button"
            data-tab-id={t.id}
            onClick={() => onChange(t.id)}
            className={`relative z-10 flex items-center gap-1.5 rounded-md whitespace-nowrap shrink-0 px-3 py-1.5 text-xs font-medium transition-colors cursor-pointer ${
              isActive ? "text-[var(--dd-ink)] font-semibold" : "text-[var(--dd-muted)] hover:text-[var(--dd-ink)]"
            }`}
          >
            <span>{t.label}</span>
            {t.badge !== undefined && (
              <span
                className={`rounded-[3px] px-1.5 py-0.5 text-[10px] font-semibold tabular-nums ${
                  isActive
                    ? "bg-[var(--dd-accent)]/12 text-[var(--dd-accent)]"
                    : "bg-[var(--dd-surface)]/80 text-[var(--dd-muted)] border border-[var(--dd-border)]"
                }`}
              >
                {t.badge}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

export function CopyChip({
  value,
  label = "Copy",
  disabled = false,
  className = "",
}: {
  value: string;
  label?: string;
  disabled?: boolean;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    if (!value || disabled) return;
    let ok = false;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(value);
        ok = true;
      }
    } catch {
      ok = false;
    }

    if (!ok) {
      // Fallback for plain HTTP Tailscale URLs (100.x.x.x) where navigator.clipboard is blocked
      try {
        const ta = document.createElement("textarea");
        ta.value = value;
        ta.setAttribute("readonly", "");
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        ok = document.execCommand("copy");
        document.body.removeChild(ta);
      } catch {
        ok = false;
      }
    }

    if (ok) {
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    }
  };

  return (
    <button
      type="button"
      disabled={disabled || !value}
      onClick={handleCopy}
      className={`nf-btn nf-btn-secondary nf-btn-sm font-mono ${className}`}
    >
      {copied ? (
        <>
          <InlineCheckIcon className="text-[var(--dd-emerald)] shrink-0" />
          <span>Copied</span>
        </>
      ) : (
        <>
          <Copy size={13} className="text-[var(--dd-muted)] shrink-0" />
          <span>{label}</span>
        </>
      )}
    </button>
  );
}

interface ToastItem {
  id: number;
  message: string;
  kind: "success" | "error";
}

const ToastContext = createContext<{
  pushToast: (message: string, kind?: "success" | "error") => void;
}>({
  pushToast: () => {},
});

export function ToastProvider({ children }: { children: React.ReactNode }) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);

  const pushToast = useCallback((message: string, kind: "success" | "error" = "success") => {
    const id = Date.now() + Math.floor(Math.random() * 1000);
    setToasts((prev) => [...prev, { id, message, kind }]);
    setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 4200);
  }, []);

  return (
    <ToastContext.Provider value={{ pushToast }}>
      {children}
      <div className="fixed bottom-4 right-4 z-50 flex flex-col gap-2 max-w-sm w-[calc(100vw-2rem)] pointer-events-none">
        {toasts.map((t) => (
          <div
            key={t.id}
            className={`ux-toast-in pointer-events-auto flex items-start justify-between gap-2.5 px-3.5 py-2.5 border border-l-[3px] bg-[var(--dd-surface)] shadow-lg rounded-lg text-xs ${
              t.kind === "error"
                ? "border-[var(--dd-border-strong)] border-l-[var(--dd-crimson)] text-[var(--dd-ink)] ux-shake"
                : "border-[var(--dd-border-strong)] border-l-[var(--dd-emerald)] text-[var(--dd-ink)]"
            }`}
          >
            <div className="flex items-start gap-2 min-w-0">
              {t.kind === "success" && (
                <svg
                  className="ux-check-draw h-4 w-4 shrink-0 text-[var(--dd-emerald)] mt-0.5"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <path d="M5 13l4 4L19 7" />
                </svg>
              )}
              <span className="leading-relaxed break-words">{t.message}</span>
            </div>
            <button
              type="button"
              onClick={() => setToasts((prev) => prev.filter((x) => x.id !== t.id))}
              className="text-[var(--dd-muted)] hover:text-[var(--dd-ink)] shrink-0 cursor-pointer"
              aria-label="Dismiss notification"
            >
              <X size={14} />
            </button>
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  );
}

export function useToast() {
  return useContext(ToastContext);
}
