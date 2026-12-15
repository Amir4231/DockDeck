import { useCallback, useEffect, useState } from "react";
import {
  Database,
  Eye,
  EyeOff,
  Link2,
  Play,
  Plus,
  RotateCw,
  Square,
  Trash2,
} from "lucide-react";
import {
  apiFetch,
  DatabaseCredentials,
  ManagedDatabaseView,
  ProjectCardView,
} from "../lib/api";
import {
  Button,
  CopyChip,
  Frame,
  LedgerTag,
  ledgerVariantFromClass,
  useToast,
} from "../components/InkPrimitives";

export function DatabasesPage({ onRefreshShell }: { onRefreshShell: () => void }) {
  const { pushToast } = useToast();
  const [dbs, setDbs] = useState<ManagedDatabaseView[]>([]);
  const [projects, setProjects] = useState<ProjectCardView[]>([]);
  const [loading, setLoading] = useState(true);
  const [creating, setCreating] = useState(false);

  // Create form
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const [engine, setEngine] = useState("postgresql");
  const [hostPort, setHostPort] = useState("");
  const [memLimit, setMemLimit] = useState("512");

  // Revealed credentials & link modal
  const [credsMap, setCredsMap] = useState<Record<string, DatabaseCredentials>>({});
  const [linkTarget, setLinkTarget] = useState<{ db: ManagedDatabaseView; projectSlug: string; envKey: string } | null>(null);

  const load = useCallback(async () => {
    try {
      const [dbList, projList] = await Promise.all([
        apiFetch<ManagedDatabaseView[]>("/api/v1/databases"),
        apiFetch<ProjectCardView[]>("/api/v1/projects"),
      ]);
      setDbs(dbList);
      setProjects(projList);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load databases", "error");
    } finally {
      setLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    load();
  }, [load]);

  const handleCreate = async () => {
    setCreating(true);
    try {
      await apiFetch("/api/v1/databases", {
        method: "POST",
        body: JSON.stringify({
          name: name.trim(),
          slug: slug.trim().toLowerCase(),
          engine,
          host_port: hostPort.trim() ? Number(hostPort) : null,
          memory_limit_mb: memLimit.trim() ? Number(memLimit) : 512,
        }),
      });
      setName("");
      setSlug("");
      setHostPort("");
      pushToast("Database provisioned and started");
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Provisioning failed", "error");
    } finally {
      setCreating(false);
    }
  };

  const toggleCredentials = async (dbSlug: string) => {
    if (credsMap[dbSlug]) {
      const next = { ...credsMap };
      delete next[dbSlug];
      setCredsMap(next);
      return;
    }
    try {
      const creds = await apiFetch<DatabaseCredentials>(`/api/v1/databases/${dbSlug}/credentials`);
      setCredsMap((prev) => ({ ...prev, [dbSlug]: creds }));
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to fetch credentials", "error");
    }
  };

  const handleAction = async (dbSlug: string, action: "start" | "stop" | "restart") => {
    try {
      await apiFetch(`/api/v1/databases/${dbSlug}/${action}`, { method: "POST" });
      pushToast(`Database ${action} succeeded`);
      await load();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : `Database ${action} failed`, "error");
    }
  };

  const handleDelete = async (dbSlug: string) => {
    if (!window.confirm(`Delete database '${dbSlug}' and its container?`)) return;
    try {
      await apiFetch(`/api/v1/databases/${dbSlug}?remove_volumes=true`, { method: "DELETE" });
      pushToast(`Deleted database ${dbSlug}`);
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to delete database", "error");
    }
  };

  const handleLinkSubmit = async () => {
    if (!linkTarget) return;
    try {
      const res = await apiFetch<{ env_key: string }>(
        `/api/v1/databases/${linkTarget.db.slug}/link`,
        {
          method: "POST",
          body: JSON.stringify({
            project_slug: linkTarget.projectSlug,
            env_key: linkTarget.envKey,
          }),
        }
      );
      pushToast(`Injected ${res.env_key} into ${linkTarget.projectSlug}`);
      setLinkTarget(null);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Link failed", "error");
    }
  };

  return (
    <div className="space-y-6">
      {/* Provisioning Form */}
      <Frame topAccent="blue" className="p-4 sm:p-5 space-y-4">
        <div className="flex items-center gap-2 text-sm font-semibold text-[var(--nf-ink)]">
          <Database size={15} className="text-[var(--nf-accent)]" />
          <span>Provision New Database</span>
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-5 gap-3">
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">Engine</label>
            <select value={engine} onChange={(e) => setEngine(e.target.value)} className="w-full">
              <option value="postgresql">PostgreSQL 16</option>
              <option value="mariadb">MariaDB 11.4</option>
              <option value="mysql">MySQL 8.4</option>
              <option value="mongodb">MongoDB 7</option>
              <option value="redis">Redis 7.2</option>
              <option value="sqlite">SQLite File</option>
            </select>
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">Name</label>
            <input
              type="text"
              value={name}
              onChange={(e) => {
                const v = e.target.value;
                setName(v);
                if (!slug || slug === name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "")) {
                  setSlug(v.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, ""));
                }
              }}
              placeholder="Production PG"
              className="nf-input w-full"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">Slug</label>
            <input
              type="text"
              value={slug}
              onChange={(e) => setSlug(e.target.value.toLowerCase())}
              placeholder="prod-pg"
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Host Port (Optional)
            </label>
            <input
              type="number"
              value={hostPort}
              onChange={(e) => setHostPort(e.target.value)}
              placeholder="e.g. 54320"
              className="nf-input w-full font-mono tabular-nums"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Memory Cap (MB)
            </label>
            <input
              type="number"
              value={memLimit}
              onChange={(e) => setMemLimit(e.target.value)}
              className="nf-input w-full font-mono tabular-nums"
            />
          </div>
        </div>
        <div className="flex justify-end">
          <Button
            variant="primary"
            disabled={!name.trim() || !slug.trim() || creating}
            onClick={handleCreate}
          >
            <Plus size={14} />
            <span>{creating ? "Provisioning..." : "Create Database"}</span>
          </Button>
        </div>
      </Frame>

      {/* Fleet List */}
      <Frame className="p-4 sm:p-5 space-y-3">
        {loading && dbs.length === 0 ? (
          <div className="h-28 nf-card animate-pulse" />
        ) : dbs.length === 0 ? (
          <div className="nf-card p-6 text-center text-xs text-[var(--nf-muted)]">
            No managed databases provisioned yet.
          </div>
        ) : (
          <div className="space-y-3">
            {dbs.map((db) => {
              const creds = credsMap[db.slug];
              return (
                <div key={db.id} className="nf-card p-4 space-y-3">
                  <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
                    <div className="space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-sm font-semibold text-[var(--nf-ink)]">{db.name}</span>
                        <LedgerTag variant="cyan">{db.engine_label}</LedgerTag>
                        <LedgerTag variant={ledgerVariantFromClass(db.status_class)} dot>
                          {db.status_label}
                        </LedgerTag>
                      </div>
                      <div className="text-xs text-[var(--nf-muted)] flex flex-wrap gap-x-3 gap-y-0.5">
                        <span className="font-mono">{db.container_name}</span>
                        <span>db: <span className="font-mono text-[var(--nf-soft)]">{db.db_name}</span></span>
                        <span>user: <span className="font-mono text-[var(--nf-soft)]">{db.db_user}</span></span>
                        {db.host_port && <span className="font-mono">127.0.0.1:{db.host_port}</span>}
                      </div>
                    </div>

                    <div className="flex flex-wrap gap-1.5">
                      <Button size="sm" onClick={() => toggleCredentials(db.slug)}>
                        {creds ? <EyeOff size={12} /> : <Eye size={12} />}
                        <span>{creds ? "Hide URI" : "Connection URI"}</span>
                      </Button>
                      {projects.length > 0 && (
                        <Button
                          size="sm"
                          onClick={() =>
                            setLinkTarget({
                              db,
                              projectSlug: projects[0].slug,
                              envKey: db.default_env_key,
                            })
                          }
                        >
                          <Link2 size={12} />
                          <span>Link to App</span>
                        </Button>
                      )}
                      {db.engine !== "sqlite" && (
                        <>
                          {db.live_running ? (
                            <>
                              <Button variant="warning" size="sm" title="Restart database" onClick={() => handleAction(db.slug, "restart")}>
                                <RotateCw size={12} />
                              </Button>
                              <Button variant="danger" size="sm" title="Stop database" onClick={() => handleAction(db.slug, "stop")}>
                                <Square size={12} />
                              </Button>
                            </>
                          ) : (
                            <Button variant="success" size="sm" title="Start database" onClick={() => handleAction(db.slug, "start")}>
                              <Play size={12} />
                            </Button>
                          )}
                        </>
                      )}
                      <Button variant="danger" size="sm" onClick={() => handleDelete(db.slug)}>
                        <Trash2 size={12} />
                      </Button>
                    </div>
                  </div>

                  {creds && (
                    <div className="nf-well p-3 space-y-2">
                      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                        <div className="min-w-0">
                          <div className="text-[11px] font-medium text-[var(--nf-muted)]">
                            Internal Docker Network URI (Recommended for DockDeck Apps)
                          </div>
                          <div className="font-mono text-xs text-[var(--nf-ink)] break-all">
                            {creds.internal_uri}
                          </div>
                        </div>
                        <CopyChip value={creds.internal_uri} />
                      </div>
                      {creds.external_uri && (
                        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-2 border-t border-[var(--nf-line)]">
                          <div className="min-w-0">
                            <div className="text-[11px] font-medium text-[var(--nf-muted)]">
                              Host / Tailscale URI
                            </div>
                            <div className="font-mono text-xs text-[var(--nf-soft)] break-all">
                              {creds.external_uri}
                            </div>
                          </div>
                          <CopyChip value={creds.external_uri} />
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </Frame>

      {/* Link Modal */}
      {linkTarget && (
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/70">
          <Frame className="w-full max-w-md p-5 space-y-4">
            <h3 className="text-base font-semibold text-[var(--nf-ink)]">
              Link {linkTarget.db.name} to Application
            </h3>
            <div className="space-y-3">
              <div>
                <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
                  Target Application
                </label>
                <select
                  value={linkTarget.projectSlug}
                  onChange={(e) =>
                    setLinkTarget({ ...linkTarget, projectSlug: e.target.value })
                  }
                  className="w-full"
                >
                  {projects.map((p) => (
                    <option key={p.slug} value={p.slug}>
                      {p.name} ({p.slug})
                    </option>
                  ))}
                </select>
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
                  Environment Variable Key
                </label>
                <input
                  type="text"
                  value={linkTarget.envKey}
                  onChange={(e) => setLinkTarget({ ...linkTarget, envKey: e.target.value })}
                  className="nf-input w-full font-mono"
                />
              </div>
            </div>
            <div className="flex justify-end gap-2 pt-2">
              <Button onClick={() => setLinkTarget(null)}>Cancel</Button>
              <Button variant="primary" onClick={handleLinkSubmit}>
                Inject into .env
              </Button>
            </div>
          </Frame>
        </div>
      )}
    </div>
  );
}
