import { useCallback, useEffect, useState } from "react";
import { Navigate, Route, Routes } from "react-router-dom";
import {
  apiFetch,
  AuthMe,
  getMigrationStatus,
  OverviewResponse,
  StorageOverviewResponse,
  TrafficOverviewResponse,
} from "./lib/api";
import { ToastProvider } from "./components/InkPrimitives";
import { AppShell } from "./components/AppShell";
import { OverviewPage } from "./pages/OverviewPage";
import { NewProjectPage } from "./pages/NewProjectPage";
import { ProjectDetailPage } from "./pages/ProjectDetailPage";
import { DatabasesPage } from "./pages/DatabasesPage";
import { TelemetryPage } from "./pages/TelemetryPage";
import { StoragePage } from "./pages/StoragePage";
import { TrafficPage } from "./pages/TrafficPage";
import { SystemControlPage } from "./pages/SystemControlPage";
import { MigratePage } from "./pages/MigratePage";
import { ActivityPage } from "./pages/ActivityPage";
import { SettingsPage } from "./pages/SettingsPage";
import { LoginPage } from "./pages/LoginPage";

function AppInner() {
  const [auth, setAuth] = useState<AuthMe | null>(null);
  const [shellOverview, setShellOverview] = useState<OverviewResponse | null>(null);
  const [storageAlertsCount, setStorageAlertsCount] = useState(0);
  const [trafficAlertsCount, setTrafficAlertsCount] = useState(0);
  const [standbyActive, setStandbyActive] = useState(false);
  const [checking, setChecking] = useState(true);

  const refreshShell = useCallback(async () => {
    try {
      const me = await apiFetch<AuthMe>("/api/v1/auth/me");
      setAuth(me);
      if (me.authenticated) {
        const [ov, st, tr, mg] = await Promise.all([
          apiFetch<OverviewResponse>("/api/v1/overview"),
          apiFetch<StorageOverviewResponse>("/api/v1/storage").catch(() => null),
          apiFetch<TrafficOverviewResponse>("/api/v1/traffic").catch(() => null),
          getMigrationStatus().catch(() => null),
        ]);
        setShellOverview(ov);
        if (st) setStorageAlertsCount(st.active_critical_count);
        if (tr) setTrafficAlertsCount(tr.active_critical_count);
        if (mg) setStandbyActive(Boolean(mg.standby_active));
      }
    } catch {
      // ignore
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    refreshShell();
  }, [refreshShell]);

  const handleLogout = async () => {
    await fetch("/api/v1/auth/logout", { method: "POST", credentials: "same-origin" });
    await refreshShell();
  };

  if (checking) {
    return (
      <div className="min-h-screen bg-[var(--dd-rail)] flex items-center justify-center font-mono text-xs text-[var(--dd-muted)]">
        INITIALIZING DOCKDECK CONTROL PLANE...
      </div>
    );
  }

  if (auth?.auth_enabled && !auth.authenticated) {
    return <LoginPage onSuccess={refreshShell} />;
  }

  return (
    <AppShell
      auth={auth}
      telemetry={shellOverview?.telemetry ?? null}
      projects={shellOverview?.projects ?? []}
      databasesCount={shellOverview?.managed_databases_count ?? 0}
      storageAlertsCount={storageAlertsCount}
      trafficAlertsCount={trafficAlertsCount}
      standbyActive={standbyActive}
      onLogout={handleLogout}
    >
      <Routes>
        <Route path="/" element={<OverviewPage auth={auth} onRefreshShell={refreshShell} />} />
        <Route path="/new" element={<NewProjectPage onProjectCreated={refreshShell} />} />
        <Route path="/projects/new" element={<Navigate to="/new" replace />} />
        <Route path="/projects/:slug" element={<ProjectDetailPage onRefreshShell={refreshShell} />} />
        <Route path="/databases" element={<DatabasesPage onRefreshShell={refreshShell} />} />
        <Route path="/telemetry" element={<TelemetryPage />} />
        <Route path="/storage" element={<StoragePage onRefreshShell={refreshShell} />} />
        <Route path="/traffic" element={<TrafficPage onRefreshShell={refreshShell} />} />
        <Route path="/system" element={<SystemControlPage />} />
        <Route path="/migrate" element={<MigratePage onRefreshShell={refreshShell} />} />
        <Route path="/activity" element={<ActivityPage />} />
        <Route path="/settings" element={<SettingsPage onRefreshShell={refreshShell} />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </AppShell>
  );
}

export default function App() {
  return (
    <ToastProvider>
      <AppInner />
    </ToastProvider>
  );
}
