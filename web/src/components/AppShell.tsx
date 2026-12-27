import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import {
  Activity,
  ArrowRightLeft,
  ChevronRight,
  Command,
  Cpu,
  Database,
  GitBranch,
  HardDrive,
  History,
  LayoutDashboard,
  LogOut,
  Menu,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Search,
  Settings,
  ShieldAlert,
  Sliders,
  Sun,
  UploadCloud,
  X,
} from "lucide-react";
import { AuthMe, HostTelemetry, ProjectCardView, UpdateStatusResponse, apiFetch } from "../lib/api";
import { LedgerTag } from "./InkPrimitives";

interface NavItem {
  to: string;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
  end?: boolean;
  badge?: number | string;
  badgeTone?: "default" | "crimson";
}

interface NavGroup {
  heading: string;
  items: NavItem[];
}

const lastNavIndicator: { top: number; height: number; ready: boolean } = {
  top: 0,
  height: 0,
  ready: false,
};

function SlidingSidebarNav({
  groups,
  projects,
  collapsed,
  onNavigate,
}: {
  groups: NavGroup[];
  projects: ProjectCardView[];
  collapsed: boolean;
  onNavigate: () => void;
}) {
  const location = useLocation();
  const navRef = useRef<HTMLElement | null>(null);
  const [indicator, setIndicator] = useState<{ top: number; height: number; ready: boolean }>(() =>
    lastNavIndicator.ready ? { ...lastNavIndicator } : { top: 0, height: 0, ready: false }
  );
  const [animate, setAnimate] = useState(lastNavIndicator.ready);

  const measure = useCallback(() => {
    const nav = navRef.current;
    if (!nav) return;
    const activeEl = nav.querySelector<HTMLElement>('a[data-active="true"]');
    if (!activeEl) return;
    const navRect = nav.getBoundingClientRect();
    const activeRect = activeEl.getBoundingClientRect();
    if (activeRect.height === 0) return;
    const top = activeRect.top - navRect.top + nav.scrollTop;
    const height = activeRect.height;
    lastNavIndicator.top = top;
    lastNavIndicator.height = height;
    lastNavIndicator.ready = true;
    setIndicator((prev) => {
      if (prev.ready && Math.abs(prev.top - top) < 0.5 && Math.abs(prev.height - height) < 0.5) {
        return prev;
      }
      return { top, height, ready: true };
    });
  }, []);

  useLayoutEffect(() => {
    const id = requestAnimationFrame(() => measure());
    const timer = window.setTimeout(() => measure(), 260);
    return () => {
      cancelAnimationFrame(id);
      clearTimeout(timer);
    };
  }, [measure, location.pathname, projects.length, collapsed]);

  useEffect(() => {
    if (!indicator.ready) return;
    const id = requestAnimationFrame(() => setAnimate(true));
    return () => cancelAnimationFrame(id);
  }, [indicator.ready]);

  useEffect(() => {
    const nav = navRef.current;
    if (!nav || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => measure());
    ro.observe(nav);
    return () => ro.disconnect();
  }, [measure]);

  return (
    <nav
      ref={navRef}
      className={`relative flex-1 overflow-y-auto no-scrollbar py-4 space-y-5 ${
        collapsed ? "px-2" : "px-3"
      }`}
    >
      {/* Gliding Active Indicator Bar (Achromatic lift + 3px Signal Vermilion pip) */}
      <div
        aria-hidden="true"
        className={`pointer-events-none absolute top-0 rounded-lg bg-white/[0.08] border border-white/[0.12] z-0 flex items-center ${
          collapsed ? "left-2 right-2 pl-1" : "left-3 right-3 pl-2.5"
        } ${
          animate
            ? "transition-[transform,height,opacity] duration-250 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)] motion-reduce:transition-none"
            : ""
        }`}
        style={{
          height: indicator.ready ? `${indicator.height}px` : undefined,
          transform: indicator.ready ? `translateY(${indicator.top}px)` : undefined,
          opacity: indicator.ready ? 1 : 0,
        }}
      >
        <span className="w-[3px] h-4 bg-[var(--dd-accent)] rounded-[2px] shrink-0" />
      </div>

      {groups.map((group) => (
        <div key={group.heading} className="relative z-10">
          {!collapsed && (
            <div className="px-2.5 mb-1.5 text-[11px] font-medium text-[#8a8a93]">
              {group.heading}
            </div>
          )}
          <div className="space-y-0.5">
            {group.items.map((item) => {
              const Icon = item.icon;
              const isItemActive = item.end
                ? location.pathname === item.to
                : location.pathname === item.to || location.pathname.startsWith(`${item.to}/`);
              return (
                <Link
                  key={item.to}
                  to={item.to}
                  title={collapsed ? item.label : undefined}
                  aria-label={item.label}
                  onClick={onNavigate}
                  data-active={isItemActive ? "true" : undefined}
                  aria-current={isItemActive ? "page" : undefined}
                  className={`relative z-10 flex items-center rounded-lg py-2 text-xs transition-colors duration-150 ease-out focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--dd-accent)] ${
                    collapsed ? "justify-center px-0" : "justify-between gap-2 px-2.5"
                  } ${
                    isItemActive
                      ? "text-[#f4f4f5] font-semibold"
                      : "text-[#c8c8cd]/85 hover:bg-white/[0.06] hover:text-[#f4f4f5]"
                  }`}
                >
                  <span
                    className={`flex items-center gap-2.5 min-w-0 transition-[padding] duration-200 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)] ${
                      !collapsed && isItemActive ? "pl-3" : ""
                    }`}
                  >
                    <Icon
                      className={`h-4 w-4 shrink-0 transition-colors duration-150 ${
                        isItemActive ? "text-[var(--dd-accent)]" : "text-[#8a8a93]"
                      }`}
                    />
                    {!collapsed && <span className="truncate">{item.label}</span>}
                  </span>
                  {!collapsed && item.badge !== undefined && (
                    <span
                      className={`px-1.5 py-0.5 rounded text-[10px] font-medium tabular-nums shrink-0 ${
                        item.badgeTone === "crimson"
                          ? "bg-[var(--dd-crimson)]/20 text-[#fda4af] border border-[var(--dd-crimson)]/40"
                          : isItemActive
                            ? "bg-white/[0.12] text-[#f4f4f5] border border-white/[0.18]"
                            : typeof item.badge === "string"
                              ? "bg-[var(--dd-accent)]/20 text-[#fda492] border border-[var(--dd-accent)]/30"
                              : "bg-white/[0.05] text-[#a1a1aa] border border-white/10"
                      }`}
                    >
                      {item.badge}
                    </span>
                  )}
                </Link>
              );
            })}
          </div>
        </div>
      ))}

      {projects.length > 0 && (
        <div className="relative z-10">
          {!collapsed && (
            <div className="px-2.5 mb-1.5 text-[11px] font-medium text-[#8a8a93]">
              Deployments ({projects.length})
            </div>
          )}
          <div className="space-y-0.5">
            {projects.slice(0, 10).map((p) => {
              const target = `/projects/${p.slug}`;
              const isProjActive = location.pathname === target;
              return (
                <Link
                  key={p.slug}
                  to={target}
                  title={collapsed ? p.name : undefined}
                  aria-label={p.name}
                  onClick={onNavigate}
                  data-active={isProjActive ? "true" : undefined}
                  aria-current={isProjActive ? "page" : undefined}
                  className={`relative z-10 flex items-center rounded-lg py-2 text-xs transition-colors duration-150 ease-out focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--dd-accent)] ${
                    collapsed ? "justify-center px-0" : "justify-between gap-2 px-2.5"
                  } ${
                    isProjActive
                      ? "text-[#f4f4f5] font-semibold"
                      : "text-[#c8c8cd]/85 hover:bg-white/[0.06] hover:text-[#f4f4f5]"
                  }`}
                >
                  <span
                    className={`flex items-center gap-2.5 min-w-0 transition-[padding] duration-200 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)] ${
                      !collapsed && isProjActive ? "pl-3" : ""
                    }`}
                  >
                    <span
                      className="h-2 w-2 rounded-[2px] shrink-0"
                      style={{
                        backgroundColor:
                          p.container_filter_key === "running"
                            ? "#2ec27e"
                            : p.container_filter_key === "degraded"
                              ? "#eab308"
                              : "#71717a",
                      }}
                    />
                    {!collapsed && <span className="truncate">{p.name}</span>}
                  </span>
                  {!collapsed && p.github_repo_full && (
                    <GitBranch className="h-3 w-3 text-[#71717a] shrink-0" />
                  )}
                </Link>
              );
            })}
          </div>
        </div>
      )}
    </nav>
  );
}

function resolveRouteHeader(pathname: string, projectName?: string): {
  section: string;
  title: string;
} {
  if (pathname === "/") {
    return { section: "Control Plane", title: "Operations Overview" };
  }
  if (pathname.startsWith("/new")) {
    return { section: "Workflow", title: "Deploy Repository" };
  }
  if (pathname.startsWith("/projects/")) {
    return { section: "Deployment", title: projectName || pathname.replace("/projects/", "") };
  }
  if (pathname.startsWith("/databases")) {
    return { section: "Data", title: "Managed Databases" };
  }
  if (pathname.startsWith("/telemetry")) {
    return { section: "Infrastructure", title: "Node Telemetry" };
  }
  if (pathname.startsWith("/storage")) {
    return { section: "Infrastructure", title: "Storage Watcher" };
  }
  if (pathname.startsWith("/traffic")) {
    return { section: "Infrastructure", title: "Traffic & Rate Limits" };
  }
  if (pathname.startsWith("/migrate")) {
    return { section: "Infrastructure", title: "VPS Migration" };
  }
  if (pathname.startsWith("/system")) {
    return { section: "Infrastructure", title: "System Control" };
  }
  if (pathname.startsWith("/activity")) {
    return { section: "Governance", title: "Activity Audit Log" };
  }
  return { section: "System", title: "Platform Settings" };
}

export function AppShell({
  children,
  auth,
  telemetry,
  projects,
  databasesCount = 0,
  storageAlertsCount = 0,
  trafficAlertsCount = 0,
  standbyActive = false,
  onLogout,
}: {
  children: React.ReactNode;
  auth: AuthMe | null;
  telemetry: HostTelemetry | null;
  projects: ProjectCardView[];
  databasesCount?: number;
  storageAlertsCount?: number;
  trafficAlertsCount?: number;
  standbyActive?: boolean;
  onLogout: () => void;
}) {
  const location = useLocation();
  const navigate = useNavigate();
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [scrolled, setScrolled] = useState(false);
  const [collapsed, setCollapsed] = useState<boolean>(() => {
    try {
      return localStorage.getItem("dockdeck_sidebar_collapsed") === "true";
    } catch {
      return false;
    }
  });
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [paletteQuery, setPaletteQuery] = useState("");
  const [theme, setTheme] = useState<"light" | "dark">(() =>
    document.documentElement.getAttribute("data-theme") === "dark" ? "dark" : "light"
  );
  const [updateAvailable, setUpdateAvailable] = useState(false);

  useEffect(() => {
    if (!auth?.authenticated) return;
    let active = true;
    apiFetch<UpdateStatusResponse>("/api/v1/system/update/status")
      .then((res) => {
        if (active) setUpdateAvailable(Boolean(res.update_available));
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [auth?.authenticated]);

  const toggleCollapse = useCallback(() => {
    setCollapsed((prev) => {
      const next = !prev;
      try {
        localStorage.setItem("dockdeck_sidebar_collapsed", String(next));
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  useEffect(() => {
    const onScroll = () => setScrolled(window.scrollY > 10);
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, []);

  useEffect(() => {
    setDrawerOpen(false);
  }, [location.pathname]);

  useEffect(() => {
    if (!drawerOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setDrawerOpen(false);
    };
    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.body.style.overflow = prevOverflow;
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [drawerOpen]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        setPaletteQuery("");
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleCollapse();
      } else if (e.key === "Escape") {
        setPaletteOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [toggleCollapse]);

  const toggleTheme = () => {
    const next = theme === "light" ? "dark" : "light";
    setTheme(next);
    if (next === "dark") {
      document.documentElement.setAttribute("data-theme", "dark");
      localStorage.setItem("dockdeck_theme", "dark");
    } else {
      document.documentElement.removeAttribute("data-theme");
      localStorage.setItem("dockdeck_theme", "light");
    }
  };

  const navGroups: NavGroup[] = [
    {
      heading: "Workspace",
      items: [
        { to: "/", label: "Overview", icon: LayoutDashboard, end: true, badge: projects.length },
        { to: "/new", label: "New Deployment", icon: UploadCloud },
        { to: "/databases", label: "Databases", icon: Database, badge: databasesCount },
      ],
    },
    {
      heading: "Infrastructure",
      items: [
        { to: "/telemetry", label: "Node Telemetry", icon: Activity },
        {
          to: "/storage",
          label: "Storage Watcher",
          icon: HardDrive,
          badge: storageAlertsCount > 0 ? storageAlertsCount : undefined,
          badgeTone: storageAlertsCount > 0 ? "crimson" : "default",
        },
        {
          to: "/traffic",
          label: "Traffic & Limits",
          icon: ShieldAlert,
          badge: trafficAlertsCount > 0 ? trafficAlertsCount : undefined,
          badgeTone: trafficAlertsCount > 0 ? "crimson" : "default",
        },
        {
          to: "/system",
          label: "System Control",
          icon: Sliders,
          badge: updateAvailable ? "New" : undefined,
        },
        { to: "/migrate", label: "VPS Migration", icon: ArrowRightLeft },
        { to: "/activity", label: "Activity Ledger", icon: History },
        { to: "/settings", label: "Platform Settings", icon: Settings },
      ],
    },
  ];

  const activeProject = location.pathname.startsWith("/projects/")
    ? projects.find((p) => `/projects/${p.slug}` === location.pathname)?.name
    : undefined;
  const headerMeta = resolveRouteHeader(location.pathname, activeProject);

  const paletteMatches = [
    ...navGroups.flatMap((g) => g.items.map((n) => ({ label: n.label, sub: n.to, to: n.to }))),
    ...projects.map((p) => ({
      label: p.name,
      sub: p.primary_host || p.slug,
      to: `/projects/${p.slug}`,
    })),
  ].filter(
    (item) =>
      !paletteQuery.trim() ||
      item.label.toLowerCase().includes(paletteQuery.toLowerCase()) ||
      item.sub.toLowerCase().includes(paletteQuery.toLowerCase())
  );

  const renderSidebarContent = (isCollapsed: boolean) => (
    <div className="flex h-full flex-col bg-[var(--dd-rail)] text-[#f4f4f5]">
      {/* Brand Header */}
      <div className={`border-b border-white/[0.08] ${isCollapsed ? "px-2 py-4" : "px-4 py-4"}`}>
        <div className={`flex items-center gap-2 ${isCollapsed ? "justify-center" : "justify-between"}`}>
          <Link to="/" className="flex items-center gap-2.5 min-w-0" title="DockDeck Overview">
            <div className="h-9 w-9 rounded-lg bg-white/[0.05] border border-white/[0.11] flex items-center justify-center p-1.5 shrink-0">
              <svg className="h-5 w-5" viewBox="0 0 32 32" fill="none" aria-hidden="true">
                <rect x="2" y="3" width="28" height="7" rx="1.5" stroke="#e4e4e7" strokeWidth="1.9" />
                <rect x="2" y="12.5" width="28" height="7" rx="1.5" stroke="#e4e4e7" strokeWidth="1.9" />
                <rect x="2" y="22" width="28" height="7" rx="1.5" stroke="#71717a" strokeWidth="1.9" />
                <circle cx="7" cy="6.5" r="2" fill="#f25438" />
                <circle cx="7" cy="16" r="1.8" fill="#2ec27e" />
                <line x1="12" y1="6.5" x2="25" y2="6.5" stroke="#e4e4e7" strokeWidth="1.7" strokeLinecap="round" />
                <line x1="12" y1="16" x2="22" y2="16" stroke="#71717a" strokeWidth="1.7" strokeLinecap="round" />
              </svg>
            </div>
            {!isCollapsed && (
              <div className="min-w-0">
                <div className="text-sm font-semibold tracking-tight text-[#f4f4f5] truncate">
                  DockDeck
                </div>
                <div className="text-[11px] text-[#8a8a93] truncate">
                  {telemetry ? telemetry.machine_model : "Homelab Cloud"}
                </div>
              </div>
            )}
          </Link>
          {!isCollapsed && (
            <button
              type="button"
              onClick={() => setDrawerOpen(false)}
              className="lg:hidden rounded-md p-1.5 text-[#c8c4be] hover:bg-white/10 cursor-pointer shrink-0"
              aria-label="Close menu"
            >
              <X className="h-4 w-4" />
            </button>
          )}
        </div>

        {/* Quick Search Trigger */}
        <button
          type="button"
          title={isCollapsed ? "Quick jump (Ctrl+K)" : undefined}
          onClick={() => {
            setPaletteOpen(true);
            setPaletteQuery("");
          }}
          className={`mt-3 w-full flex items-center rounded-lg bg-white/[0.05] border border-white/[0.08] hover:bg-white/[0.1] text-xs text-[#c8c4be] transition-colors cursor-pointer ${
            isCollapsed ? "justify-center p-2" : "justify-between gap-2 px-2.5 py-1.5"
          }`}
        >
          <span className="flex items-center gap-2">
            <Search className="h-3.5 w-3.5 text-[#8f8a84] shrink-0" />
            {!isCollapsed && <span>Quick jump...</span>}
          </span>
          {!isCollapsed && (
            <kbd className="font-mono text-[10px] px-1.5 py-0.5 rounded bg-black/50 border border-white/10 text-[#8f8a84]">
              Ctrl K
            </kbd>
          )}
        </button>
      </div>

      {/* Dynamic Gliding Navigation */}
      <SlidingSidebarNav
        groups={navGroups}
        projects={projects}
        collapsed={isCollapsed}
        onNavigate={() => setDrawerOpen(false)}
      />

      {/* Footer: Host Runtime & GitHub Status */}
      <div className={`border-t border-white/[0.08] space-y-2.5 ${isCollapsed ? "p-2" : "p-3"}`}>
        {isCollapsed ? (
          telemetry && (
            <Link
              to="/telemetry"
              title={`CPU ${telemetry.cpu_percent.toFixed(0)}% | RAM ${telemetry.ram_percent}%${
                telemetry.battery_percent !== null ? ` | BAT ${telemetry.battery_percent}%` : ""
              }`}
              className="block rounded-lg bg-white/[0.04] border border-white/[0.08] p-2 space-y-1.5"
            >
              <div className="h-1 rounded-full bg-white/10 overflow-hidden">
                <div
                  className="h-full bg-[#f25438]"
                  style={{ width: `${Math.min(100, telemetry.cpu_percent)}%` }}
                />
              </div>
              <div className="h-1 rounded-full bg-white/10 overflow-hidden">
                <div
                  className="h-full bg-[#38bdf8]"
                  style={{ width: `${Math.min(100, telemetry.ram_percent)}%` }}
                />
              </div>
              {telemetry.battery_percent !== null && (
                <div className="h-1 rounded-full bg-white/10 overflow-hidden">
                  <div
                    className="h-full"
                    style={{
                      width: `${Math.min(100, telemetry.battery_percent)}%`,
                      backgroundColor:
                        telemetry.battery_percent <= 20
                          ? "#fb7185"
                          : telemetry.battery_percent <= 45
                            ? "#eab308"
                            : "#2ec27e",
                    }}
                  />
                </div>
              )}
            </Link>
          )
        ) : (
          <div className="rounded-lg bg-white/[0.04] border border-white/[0.08] p-3 space-y-2">
            <div className="flex items-center justify-between gap-2 text-[11px] font-medium text-[#f4f4f5]">
              <span className="flex items-center gap-1.5 min-w-0">
                <Cpu className="h-3.5 w-3.5 text-[#f25438] shrink-0" />
                <span className="truncate">Host Compute</span>
              </span>
              {auth?.github_connected ? (
                <span className="text-[11px] font-medium text-[#2ec27e] truncate">
                  @{auth.github_username}
                </span>
              ) : (
                <Link to="/new" className="text-[11px] font-medium text-[#f25438] hover:underline">
                  Link GitHub
                </Link>
              )}
            </div>

            {telemetry && (
              <div className="space-y-1.5 pt-1 border-t border-white/[0.08] text-[11px] tabular-nums">
                <div className="space-y-0.5">
                  <div className="flex justify-between text-[#c8c8cd]">
                    <span>CPU</span>
                    <span>{telemetry.cpu_percent.toFixed(0)}%</span>
                  </div>
                  <div className="h-1 rounded-full bg-white/10 overflow-hidden">
                    <div
                      className="h-full bg-[#f25438] transition-all duration-300 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)]"
                      style={{ width: `${Math.min(100, telemetry.cpu_percent)}%` }}
                    />
                  </div>
                </div>
                <div className="space-y-0.5">
                  <div className="flex justify-between text-[#c8c8cd]">
                    <span>RAM</span>
                    <span>{telemetry.ram_percent}%</span>
                  </div>
                  <div className="h-1 rounded-full bg-white/10 overflow-hidden">
                    <div
                      className="h-full bg-[#38bdf8] transition-all duration-300 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)]"
                      style={{ width: `${Math.min(100, telemetry.ram_percent)}%` }}
                    />
                  </div>
                </div>
                {telemetry.battery_percent !== null && (
                  <Link to="/system" className="block space-y-0.5 pt-0.5 hover:opacity-90">
                    <div className="flex justify-between text-[#c8c8cd]">
                      <span>Battery</span>
                      <span>
                        {telemetry.battery_percent}%
                        {telemetry.battery_status ? ` · ${telemetry.battery_status}` : ""}
                      </span>
                    </div>
                    <div className="h-1 rounded-full bg-white/10 overflow-hidden">
                      <div
                        className="h-full transition-all duration-300 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)]"
                        style={{
                          width: `${Math.min(100, telemetry.battery_percent)}%`,
                          backgroundColor:
                            telemetry.battery_percent <= 20
                              ? "#fb7185"
                              : telemetry.battery_percent <= 45
                                ? "#eab308"
                                : "#2ec27e",
                        }}
                      />
                    </div>
                  </Link>
                )}
              </div>
            )}
          </div>
        )}

        {auth?.auth_enabled && (
          <div
            className={`rounded-lg bg-white/[0.06] border border-white/[0.1] flex items-center gap-2 ${
              isCollapsed ? "justify-center p-2" : "justify-between p-2.5"
            }`}
          >
            {!isCollapsed && (
              <span className="font-mono text-[11px] text-[#f1efed] truncate">{auth.username}</span>
            )}
            <button
              type="button"
              onClick={onLogout}
              title="Sign Out"
              className="inline-flex items-center gap-1 px-2 py-1 rounded-md bg-white/10 hover:bg-white/20 text-[11px] font-medium text-[#f1efed] cursor-pointer"
            >
              <LogOut className="h-3 w-3 shrink-0" />
              {!isCollapsed && <span>Sign Out</span>}
            </button>
          </div>
        )}
      </div>
    </div>
  );

  return (
    <div className="min-h-screen bg-[var(--dd-canvas)] text-[var(--dd-ink)] flex flex-col lg:flex-row">
      {/* Desktop Sticky Collapsible Sidebar Rail */}
      <aside
        className={`hidden lg:block shrink-0 sticky top-0 h-screen transition-[width] duration-250 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)] ${
          collapsed ? "w-[68px]" : "w-64"
        }`}
      >
        {renderSidebarContent(collapsed)}
      </aside>

      {/* Always-Mounted Mobile Slide-Over Drawer (smooth translate-x + backdrop fade) */}
      <div
        aria-hidden={!drawerOpen}
        className={`fixed inset-0 z-50 lg:hidden transition-opacity duration-200 ${
          drawerOpen ? "opacity-100 pointer-events-auto" : "opacity-0 pointer-events-none"
        }`}
      >
        <div
          className="absolute inset-0 bg-black/60"
          onClick={() => setDrawerOpen(false)}
        />
        <div
          className={`absolute inset-y-0 left-0 w-72 max-w-[85vw] shadow-2xl transition-transform duration-220 [transition-timing-function:cubic-bezier(0.16,1,0.3,1)] ${
            drawerOpen ? "translate-x-0" : "-translate-x-full"
          }`}
        >
          {renderSidebarContent(false)}
        </div>
      </div>

      {/* Main Workspace Column */}
      <div className="flex-1 min-w-0 flex flex-col bg-[var(--dd-canvas)] lg:border-l lg:border-[var(--dd-border)] overflow-x-clip">
        {/* Clean Single-Row Scroll-Blur Sticky Header (21st.dev @shaban/components/header-3 style) */}
        <header
          className={`sticky top-0 z-30 h-14 px-4 sm:px-6 flex items-center justify-between gap-3 border-b transition-[background-color,border-color,box-shadow] duration-200 ${
            scrolled
              ? "bg-[var(--dd-surface)]/88 backdrop-blur-md border-[var(--dd-border-strong)] shadow-[0_6px_22px_-16px_rgba(0,0,0,0.5)]"
              : "bg-[var(--dd-canvas)]/78 backdrop-blur-sm border-[var(--dd-border)]/70"
          }`}
        >
          {/* Left: Sidebar Trigger + Clean Inline Breadcrumb */}
          <div className="flex items-center gap-2.5 min-w-0">
            <button
              type="button"
              onClick={() => setDrawerOpen(true)}
              className="lg:hidden w-8 h-8 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)]/80 hover:bg-[var(--dd-surface-hover)] text-[var(--dd-ink)] flex items-center justify-center active:scale-95 transition-all shrink-0 cursor-pointer"
              aria-label="Open menu"
              aria-expanded={drawerOpen}
            >
              <Menu className="h-4 w-4 shrink-0" />
            </button>
            <button
              type="button"
              onClick={toggleCollapse}
              title={collapsed ? "Expand sidebar (Ctrl+B)" : "Collapse sidebar (Ctrl+B)"}
              aria-label="Toggle sidebar collapse"
              className="hidden lg:inline-flex w-8 h-8 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)]/70 hover:bg-[var(--dd-surface-hover)] text-[var(--dd-soft)] items-center justify-center shrink-0 cursor-pointer transition-colors"
            >
              {collapsed ? (
                <PanelLeftOpen className="h-4 w-4 shrink-0" />
              ) : (
                <PanelLeftClose className="h-4 w-4 shrink-0" />
              )}
            </button>

            <span className="h-4 w-px bg-[var(--dd-border-strong)] shrink-0" aria-hidden="true" />

            <div className="flex items-center gap-1.5 min-w-0">
              <span className="hidden sm:inline-flex items-center gap-1.5 text-xs text-[var(--dd-muted)] whitespace-nowrap shrink-0">
                <span>{headerMeta.section}</span>
                <ChevronRight className="h-3.5 w-3.5 text-[var(--dd-faint)] shrink-0" />
              </span>
              <h1 className="text-sm font-semibold tracking-tight text-[var(--dd-ink)] truncate">
                {headerMeta.title}
              </h1>
            </div>
          </div>

          {/* Right: Quiet Utilities + Single Crisp Primary Action */}
          <div className="flex items-center gap-2 shrink-0">
            <span className="hidden md:inline-flex">
              <LedgerTag variant={telemetry?.docker_connected ? "emerald" : "crimson"} dot>
                {telemetry?.docker_connected ? "Docker online" : "Docker offline"}
              </LedgerTag>
            </span>

            <button
              type="button"
              onClick={toggleTheme}
              className="w-8 h-8 rounded-lg border border-[var(--dd-border)] bg-[var(--dd-surface)]/70 hover:bg-[var(--dd-surface-hover)] text-[var(--dd-soft)] flex items-center justify-center shrink-0 cursor-pointer transition-colors"
              title={`Switch to ${theme === "light" ? "dark" : "light"} theme`}
              aria-label="Toggle theme"
            >
              {theme === "light" ? (
                <Moon className="h-3.5 w-3.5 shrink-0" />
              ) : (
                <Sun className="h-3.5 w-3.5 shrink-0" />
              )}
            </button>

            <span className="hidden sm:block h-4 w-px bg-[var(--dd-border)] shrink-0" aria-hidden="true" />

            <Link to="/new" className="nf-btn nf-btn-primary nf-btn-sm">
              <Plus className="h-3.5 w-3.5 shrink-0" />
              <span className="sm:hidden">Deploy</span>
              <span className="hidden sm:inline">Deploy Repo</span>
            </Link>
          </div>
        </header>

        {/* Main Content with staggered entrance on route switch */}
        <main
          key={location.pathname}
          className="flex-1 px-4 sm:px-6 lg:px-8 py-4 sm:py-6 max-w-7xl w-full mx-auto ux-stagger"
        >
          {standbyActive && (
            <div className="mb-4 rounded-xl bg-[var(--dd-surface)] border border-[var(--dd-amber)]/45 border-l-[3px] border-l-[var(--dd-amber)] px-4 py-3 flex flex-col sm:flex-row sm:items-center justify-between gap-2">
              <div className="text-xs text-[var(--dd-ink)]">
                <span className="font-semibold text-[var(--dd-amber)]">Standby Mode:</span> This server is
                paused after VPS migration cutover (watchers &amp; deploy webhooks disabled).
              </div>
              <Link
                to="/migrate"
                className="nf-btn nf-btn-sm border border-[var(--dd-border-strong)] bg-[var(--dd-well)] text-[var(--dd-ink)] whitespace-nowrap shrink-0"
              >
                Open Migration Status →
              </Link>
            </div>
          )}
          {children}
        </main>
      </div>

      {/* Ctrl+K Quick Command Palette */}
      {paletteOpen && (
        <div className="fixed inset-0 z-50 flex items-start justify-center pt-20 px-4 bg-black/60">
          <div className="ux-popover-in w-full max-w-lg rounded-xl border border-[var(--dd-border-strong)] bg-[var(--dd-surface)] shadow-2xl overflow-hidden">
            <div className="flex items-center gap-2 px-3.5 py-2.5 border-b border-[var(--dd-border)]">
              <Command className="h-4 w-4 text-[var(--dd-accent)] shrink-0" />
              <input
                autoFocus
                type="text"
                value={paletteQuery}
                onChange={(e) => setPaletteQuery(e.target.value)}
                placeholder="Jump to a project, database, or route..."
                className="flex-1 min-w-0 bg-transparent text-sm text-[var(--dd-ink)] focus:outline-none"
              />
              <button
                type="button"
                onClick={() => setPaletteOpen(false)}
                className="text-[var(--dd-muted)] hover:text-[var(--dd-ink)] cursor-pointer shrink-0"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="max-h-72 overflow-y-auto divide-y divide-[var(--dd-border)]">
              {paletteMatches.map((m) => (
                <button
                  key={m.to + m.label}
                  type="button"
                  onClick={() => {
                    setPaletteOpen(false);
                    navigate(m.to);
                  }}
                  className="w-full px-3.5 py-2.5 flex items-center justify-between gap-3 text-left hover:bg-[var(--dd-surface-hover)] cursor-pointer"
                >
                  <span className="text-xs font-medium text-[var(--dd-ink)]">{m.label}</span>
                  <span className="font-mono text-[11px] text-[var(--dd-muted)] truncate">{m.sub}</span>
                </button>
              ))}
              {paletteMatches.length === 0 && (
                <div className="px-4 py-6 text-center text-xs text-[var(--dd-muted)]">
                  No matching projects or pages.
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
