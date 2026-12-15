import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router-dom";
import {
  Database,
  Download,
  ExternalLink,
  Eye,
  EyeOff,
  GitBranch,
  Pause,
  Play,
  Plus,
  RotateCcw,
  RotateCw,
  Square,
  Trash2,
  Upload,
} from "lucide-react";
import {
  apiFetch,
  apiUpload,
  EnvVarItem,
  ManagedDatabaseView,
  ProjectDetailResponse,
} from "../lib/api";
import { PackedDrop } from "../lib/tarPacker";
import { DropDeployZone } from "../components/DropDeployZone";
import {
  Button,
  CopyChip,
  Frame,
  LedgerTag,
  ledgerVariantFromClass,
  SlidingTabs,
  useToast,
} from "../components/InkPrimitives";
import { TerminalView } from "../components/TerminalView";
import { LiveDeployPipelineCard } from "../components/DeployPipelineVisualizer";

type TabId = "deployments" | "logs" | "env" | "terminal" | "settings";

interface StageJob {
  id: number;
  name: string;
  status: string;
  conclusion: string | null;
  steps: { name: string; status: string; conclusion: string | null; number: number }[];
}

export function ProjectDetailPage({ onRefreshShell }: { onRefreshShell: () => void }) {
  const { slug = "" } = useParams();
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const { pushToast } = useToast();

  const initialTab = (searchParams.get("tab") as TabId) || "deployments";
  const [tab, setTab] = useState<TabId>(initialTab);
  const [data, setData] = useState<ProjectDetailResponse | null>(null);
  const [loading, setLoading] = useState(true);

  // Live Deploy SSE
  const [watchDeployId, setWatchDeployId] = useState<number | null>(() => {
    const q = searchParams.get("deploy_id");
    return q ? Number(q) : null;
  });
  const [deployStage, setDeployStage] = useState<string>("building");
  const [deployJobs, setDeployJobs] = useState<StageJob[]>([]);
  const [deployLogs, setDeployLogs] = useState<string[]>([]);
  const [deployDoneStatus, setDeployDoneStatus] = useState<string | null>(null);
  const deployLogEndRef = useRef<HTMLDivElement>(null);

  // Runtime Logs SSE
  const [runtimeLogs, setRuntimeLogs] = useState<string[]>([]);
  const [runtimePaused, setRuntimePaused] = useState(false);
  const [runtimeFilter, setRuntimeFilter] = useState("");
  const [selectedContainerId, setSelectedContainerId] = useState<string>(
    searchParams.get("cid") || ""
  );

  // Env Vars + Link DB
  const [envList, setEnvList] = useState<EnvVarItem[]>([]);
  const [revealedValues, setRevealedValues] = useState<Record<number, string>>({});
  const [newEnvKey, setNewEnvKey] = useState("");
  const [newEnvVal, setNewEnvVal] = useState("");
  const [newEnvBuildArg, setNewEnvBuildArg] = useState(false);
  const [bulkText, setBulkText] = useState("");
  const [bulkOpen, setBulkOpen] = useState(false);
  const [databases, setDatabases] = useState<ManagedDatabaseView[]>([]);
  const [linkDbSlug, setLinkDbSlug] = useState("");
  const [linkEnvKey, setLinkEnvKey] = useState("");

  // Settings & Workflow Preview
  const [editName, setEditName] = useState("");
  const [editBranch, setEditBranch] = useState("");
  const [editRootDir, setEditRootDir] = useState("");
  const [editImage, setEditImage] = useState("");
  const [editMem, setEditMem] = useState("");
  const [editCpu, setEditCpu] = useState("");
  const [editAutoDeploy, setEditAutoDeploy] = useState(false);
  const [editBuildMode, setEditBuildMode] = useState("local_buildkit");
  const [dropOpen, setDropOpen] = useState(false);
  const [dropUploading, setDropUploading] = useState(false);
  const [editComposeMode, setEditComposeMode] = useState<"simple_image" | "custom_compose">("simple_image");
  const [editCustomYaml, setEditCustomYaml] = useState("");
  const [editRoutes, setEditRoutes] = useState<
    { subdomain: string; container_service: string; internal_port: number }[]
  >([]);
  const [workflowYaml, setWorkflowYaml] = useState("");
  const [dockerfilePreview, setDockerfilePreview] = useState<string | null>(null);
  const [savingSettings, setSavingSettings] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);

  const loadProject = useCallback(async () => {
    if (!slug) return;
    try {
      const res = await apiFetch<ProjectDetailResponse>(`/api/v1/projects/${slug}`);
      setData(res);
      setEditName(res.project.name);
      setEditBranch(res.project.github_branch);
      setEditRootDir(res.project.root_dir);
      setEditImage(res.project.image_ref);
      setEditMem(res.project.memory_limit_mb ? String(res.project.memory_limit_mb) : "");
      setEditCpu(res.project.cpu_limit);
      setEditAutoDeploy(res.project.auto_deploy === 1);
      setEditBuildMode(res.project.build_mode || "local_buildkit");
      setEditComposeMode(
        res.project.compose_mode === "custom_compose" ? "custom_compose" : "simple_image"
      );
      setEditCustomYaml(res.project.custom_compose_yaml);
      setEditRoutes(
        res.routes.map((r) => ({
          subdomain: r.subdomain,
          container_service: r.container_service,
          internal_port: r.internal_port,
        }))
      );
      if (!selectedContainerId && res.containers.length > 0) {
        setSelectedContainerId(res.containers[0].id);
      }
      if (res.active_deploy_id && !watchDeployId) {
        setWatchDeployId(res.active_deploy_id);
      }
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load project", "error");
    } finally {
      setLoading(false);
    }
  }, [slug, pushToast, selectedContainerId, watchDeployId]);

  const loadEnvAndDbs = useCallback(async () => {
    if (!slug) return;
    try {
      const [envs, dbs] = await Promise.all([
        apiFetch<EnvVarItem[]>(`/api/v1/projects/${slug}/env`),
        apiFetch<ManagedDatabaseView[]>("/api/v1/databases"),
      ]);
      setEnvList(envs);
      setDatabases(dbs);
      if (dbs.length > 0 && !linkDbSlug) {
        setLinkDbSlug(dbs[0].slug);
        setLinkEnvKey(dbs[0].default_env_key);
      }
    } catch {
      // ignore
    }
  }, [slug, linkDbSlug]);

  useEffect(() => {
    loadProject();
    loadEnvAndDbs();
  }, [loadProject, loadEnvAndDbs]);

  useEffect(() => {
    const qTab = searchParams.get("tab") as TabId | null;
    if (qTab) setTab(qTab);
    const qDid = searchParams.get("deploy_id");
    if (qDid) setWatchDeployId(Number(qDid));
  }, [searchParams]);

  // Live Deploy SSE Subscription
  useEffect(() => {
    if (!watchDeployId) return;
    setDeployLogs([]);
    setDeployJobs([]);
    setDeployDoneStatus(null);
    setDeployStage("wiring");

    const es = new EventSource(`/api/deployments/${watchDeployId}/stream`);
    es.addEventListener("log", (ev) => {
      setDeployLogs((prev) => [...prev, ev.data]);
    });
    es.addEventListener("stage", (ev) => {
      try {
        const parsed = JSON.parse(ev.data) as { stage?: string; jobs?: StageJob[] };
        if (parsed.stage) setDeployStage(parsed.stage);
        if (parsed.jobs) setDeployJobs(parsed.jobs);
      } catch {
        // ignore
      }
    });
    es.addEventListener("done", (ev) => {
      setDeployDoneStatus(ev.data);
      es.close();
      loadProject();
      onRefreshShell();
    });
    es.onerror = () => {
      es.close();
    };
    return () => es.close();
  }, [watchDeployId, loadProject, onRefreshShell]);

  useEffect(() => {
    deployLogEndRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }, [deployLogs]);

  // Runtime Container Logs SSE
  useEffect(() => {
    if (tab !== "logs" || !slug || runtimePaused) return;
    setRuntimeLogs([]);
    const cidParam = selectedContainerId
      ? `?container_id=${encodeURIComponent(selectedContainerId)}`
      : "";
    const es = new EventSource(`/api/projects/${slug}/logs/stream${cidParam}`);
    es.addEventListener("log", (ev) => {
      setRuntimeLogs((prev) => [...prev.slice(-800), ev.data]);
    });
    es.addEventListener("status", (ev) => {
      setRuntimeLogs((prev) => [...prev, ev.data]);
    });
    return () => es.close();
  }, [tab, slug, selectedContainerId, runtimePaused]);

  // Workflow preview when Settings tab opens
  useEffect(() => {
    if (tab !== "settings" || !slug) return;
    apiFetch<{ dockdeck_workflow_yaml: string; generated_dockerfile: string | null }>(
      `/api/v1/projects/${slug}/workflow-preview`
    )
      .then((res) => {
        setWorkflowYaml(res.dockdeck_workflow_yaml);
        setDockerfilePreview(res.generated_dockerfile);
      })
      .catch(() => {});
  }, [tab, slug]);

  const triggerDeploy = async (mode?: "local_buildkit" | "github_actions" | "github" | "pull", wireFiles = false) => {
    setBusyAction("deploy");
    try {
      const res = await apiFetch<{ deployment_id: number }>(`/api/v1/projects/${slug}/deploy`, {
        method: "POST",
        body: JSON.stringify({
          mode: mode ?? "",
          wire_files: wireFiles,
          auto_dockerfile: true,
        }),
      });
      setWatchDeployId(res.deployment_id);
      setSearchParams({ deploy_id: String(res.deployment_id) });
      pushToast(`Deployment #${res.deployment_id} started`);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to trigger deploy", "error");
    } finally {
      setBusyAction(null);
    }
  };

  const handleCancelDeploy = async () => {
    setBusyAction("cancel");
    try {
      await apiFetch(`/api/v1/projects/${slug}/deployments/cancel`, { method: "POST" });
      pushToast("Cancellation requested");
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to cancel deployment", "error");
    } finally {
      setBusyAction(null);
    }
  };

  const handleDropUpload = async (packed: PackedDrop) => {
    setDropUploading(true);
    try {
      const res = await apiUpload<{ deployment_id: number }>(
        `/api/v1/projects/${slug}/deploy/upload`,
        packed.blob,
        { "X-DockDeck-Label": encodeURIComponent(packed.filename) }
      );
      setDropOpen(false);
      setWatchDeployId(res.deployment_id);
      setSearchParams({ deploy_id: String(res.deployment_id) });
      pushToast(`Uploaded ${packed.filename} — BuildKit deployment #${res.deployment_id} started`);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Drop upload failed", "error");
    } finally {
      setDropUploading(false);
    }
  };

  const handleRollback = async (depId: number) => {
    setBusyAction(`rollback:${depId}`);
    try {
      const res = await apiFetch<{ deployment_id: number; image_tag: string }>(
        `/api/v1/projects/${slug}/deployments/${depId}/rollback`,
        { method: "POST" }
      );
      setWatchDeployId(res.deployment_id);
      pushToast(`Rolling back to ${res.image_tag} (deploy #${res.deployment_id})`);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Rollback failed", "error");
    } finally {
      setBusyAction(null);
    }
  };

  const handleStackAction = async (action: "start" | "stop" | "restart") => {
    setBusyAction(action);
    try {
      await apiFetch(`/api/v1/projects/${slug}/${action}`, { method: "POST" });
      pushToast(`Stack ${action} completed`);
      await loadProject();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : `Failed to ${action} stack`, "error");
    } finally {
      setBusyAction(null);
    }
  };

  const handleUpsertEnv = async () => {
    if (!newEnvKey.trim()) return;
    try {
      await apiFetch(`/api/v1/projects/${slug}/env`, {
        method: "POST",
        body: JSON.stringify({
          key: newEnvKey.trim(),
          value: newEnvVal,
          is_build_arg: newEnvBuildArg,
        }),
      });
      setNewEnvKey("");
      setNewEnvVal("");
      setNewEnvBuildArg(false);
      pushToast("Environment variable saved");
      await loadEnvAndDbs();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to save variable", "error");
    }
  };

  const handleBulkEnv = async () => {
    if (!bulkText.trim()) return;
    try {
      const res = await apiFetch<{ imported: number }>(`/api/v1/projects/${slug}/env/bulk`, {
        method: "POST",
        body: JSON.stringify({ raw_env: bulkText, is_build_arg: false }),
      });
      setBulkText("");
      setBulkOpen(false);
      pushToast(`Imported ${res.imported} variable(s)`);
      await loadEnvAndDbs();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Bulk import failed", "error");
    }
  };

  const handleRevealEnv = async (id: number) => {
    if (revealedValues[id] !== undefined) {
      const next = { ...revealedValues };
      delete next[id];
      setRevealedValues(next);
      return;
    }
    try {
      const res = await apiFetch<{ value: string }>(`/api/v1/projects/${slug}/env/${id}/reveal`);
      setRevealedValues((prev) => ({ ...prev, [id]: res.value }));
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to reveal variable", "error");
    }
  };

  const handleDeleteEnv = async (id: number) => {
    try {
      await apiFetch(`/api/v1/projects/${slug}/env/${id}`, { method: "DELETE" });
      pushToast("Environment variable removed");
      await loadEnvAndDbs();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to delete variable", "error");
    }
  };

  const handleLinkDatabase = async () => {
    if (!linkDbSlug) return;
    try {
      const res = await apiFetch<{ env_key: string }>(`/api/v1/databases/${linkDbSlug}/link`, {
        method: "POST",
        body: JSON.stringify({ project_slug: slug, env_key: linkEnvKey }),
      });
      pushToast(`Linked database as ${res.env_key}. Redeploy to apply.`);
      await loadEnvAndDbs();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to link database", "error");
    }
  };

  const handleSaveSettings = async () => {
    setSavingSettings(true);
    try {
      await apiFetch(`/api/v1/projects/${slug}`, {
        method: "PATCH",
        body: JSON.stringify({
          name: editName,
          github_branch: editBranch,
          root_dir: editRootDir,
          image_ref: editImage,
          compose_mode: editComposeMode,
          custom_compose_yaml: editCustomYaml,
          memory_limit_mb: editMem.trim() ? Number(editMem) : null,
          cpu_limit: editCpu,
          auto_deploy: editAutoDeploy,
          auto_deploy_interval_secs: 60,
          build_mode: editBuildMode,
          routes: editRoutes.map((r) => {
            const sub = r.subdomain.trim().toLowerCase();
            return {
              ...r,
              subdomain: sub === "@" ? "" : sub,
            };
          }),
        }),
      });
      pushToast("Project settings saved");
      await loadProject();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to save settings", "error");
    } finally {
      setSavingSettings(false);
    }
  };

  const handleDeleteProject = async () => {
    if (!window.confirm(`Delete project '${slug}' and stop its containers?`)) return;
    try {
      await apiFetch(`/api/v1/projects/${slug}?remove_files=true`, { method: "DELETE" });
      pushToast(`Deleted project ${slug}`);
      onRefreshShell();
      navigate("/");
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to delete project", "error");
    }
  };

  if (loading && !data) {
    return <div className="h-48 nf-paper animate-pulse" />;
  }
  if (!data) return null;

  const { project } = data;
  const isGithubLinked = Boolean(project.github_owner && project.github_repo);
  const activeDep = data.deployments.find((d) => d.id === watchDeployId);
  const activeBuildMode = activeDep?.build_mode || project.build_mode || "local_buildkit";
  const engineMeta =
    project.build_mode === "local_buildkit"
      ? { label: "Local BuildKit", variant: "teal" as const }
      : project.build_mode === "upload"
        ? { label: "Drag & Drop", variant: "cyan" as const }
        : project.build_mode === "github_actions"
          ? { label: "GitHub Actions", variant: "slate" as const }
          : { label: "Docker Image", variant: "slate" as const };

  return (
    <div className="space-y-6">
      {/* Header */}
      <div className="flex flex-col gap-3 lg:flex-row lg:items-end lg:justify-between">
        <div className="space-y-1.5 min-w-0">
          <div className="flex flex-wrap items-center gap-2.5">
            <h1 className="text-2xl font-semibold tracking-tight text-[var(--nf-ink)]">
              {project.name}
            </h1>
            <LedgerTag variant={ledgerVariantFromClass(data.container_status_class)} dot>
              {data.container_status_label}
            </LedgerTag>
            <LedgerTag variant={engineMeta.variant}>{engineMeta.label}</LedgerTag>
            {isGithubLinked && (
              <LedgerTag variant="cyan">
                <GitBranch size={11} />
                <span>
                  {project.github_owner}/{project.github_repo}@{project.github_branch}
                </span>
              </LedgerTag>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-3 font-mono text-xs text-[var(--nf-muted)]">
            {data.routes.map((r) => (
              <a
                key={r.fqdn}
                href={r.url}
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-[var(--nf-accent)] hover:underline"
              >
                <span>{r.fqdn}</span>
                <ExternalLink size={11} />
              </a>
            ))}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="primary"
            size="sm"
            disabled={busyAction === "deploy" || project.build_mode === "upload"}
            onClick={() => triggerDeploy(undefined, false)}
          >
            <RotateCw size={13} className={data.is_deploying ? "animate-spin" : ""} />
            <span>
              {project.build_mode === "upload"
                ? "Drop Build Below"
                : isGithubLinked
                  ? "Build & Deploy"
                  : "Deploy Latest"}
            </span>
          </Button>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              setTab("deployments");
              setDropOpen((v) => !v);
            }}
          >
            <Upload size={12} className="text-[var(--dd-accent)]" />
            <span>Drop Build</span>
          </Button>
          {data.running_count > 0 ? (
            <>
              <Button variant="warning" size="sm" disabled={busyAction !== null} onClick={() => handleStackAction("restart")}>
                <RotateCw size={12} />
                <span>Restart</span>
              </Button>
              <Button variant="danger" size="sm" disabled={busyAction !== null} onClick={() => handleStackAction("stop")}>
                <Square size={12} />
                <span>Stop</span>
              </Button>
            </>
          ) : (
            <Button variant="success" size="sm" disabled={busyAction !== null} onClick={() => handleStackAction("start")}>
              <Play size={12} />
              <span>Start</span>
            </Button>
          )}
        </div>
      </div>

      {/* Live Deploy Console */}
      {watchDeployId && (
        <Frame stageFrame className="p-4 sm:p-5 space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-xs font-semibold text-[var(--nf-ink)] tabular-nums">
                Deployment #{watchDeployId}
              </span>
              <LedgerTag
                variant={
                  deployDoneStatus === "success"
                    ? "emerald"
                    : deployDoneStatus === "failed"
                      ? "crimson"
                      : deployDoneStatus === "cancelled"
                        ? "slate"
                        : "amber"
                }
                dot
              >
                {deployDoneStatus === "success"
                  ? "Succeeded"
                  : deployDoneStatus === "failed"
                    ? "Failed"
                    : deployDoneStatus === "cancelled"
                      ? "Cancelled"
                      : "In Progress"}
              </LedgerTag>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <CopyChip
                value={deployLogs.join("\n")}
                label={deployDoneStatus === "failed" ? "Copy Error Logs" : "Copy Logs"}
                disabled={deployLogs.length === 0}
              />
              {deployDoneStatus && (
                <Button size="sm" onClick={() => setWatchDeployId(null)}>
                  Close Console
                </Button>
              )}
            </div>
          </div>

          {/* 21st.dev Live 4-Stage Pipeline Visualizer */}
          <LiveDeployPipelineCard
            deployId={watchDeployId}
            stage={deployStage}
            doneStatus={deployDoneStatus}
            branch={project.github_branch}
            latestLogLine={deployLogs[deployLogs.length - 1]}
            slug={slug}
            buildMode={activeBuildMode}
            onCancel={!deployDoneStatus ? handleCancelDeploy : undefined}
            cancelling={busyAction === "cancel"}
          />

          {/* GitHub Actions Job Steps */}
          {deployJobs.length > 0 && (
            <div className="nf-card p-3 space-y-2">
              <div className="font-mono text-[11px] uppercase tracking-wider text-[var(--nf-muted)]">
                GitHub Actions Steps
              </div>
              <div className="grid gap-1 sm:grid-cols-2">
                {deployJobs[0].steps.map((s) => (
                  <div key={s.number} className="flex items-center gap-2 font-mono text-xs">
                    <span
                      className={
                        s.conclusion === "success"
                          ? "text-[var(--nf-accent-live)]"
                          : s.conclusion === "failure"
                            ? "text-[var(--nf-crimson)]"
                            : s.status === "in_progress"
                              ? "text-[var(--nf-accent)]"
                              : "text-[var(--nf-faint)]"
                      }
                    >
                      {s.conclusion === "success"
                        ? "✓"
                        : s.conclusion === "failure"
                          ? "✗"
                          : s.status === "in_progress"
                            ? "▸"
                            : "·"}
                    </span>
                    <span className="text-[var(--nf-soft)] truncate">{s.name}</span>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* Live Terminal Output */}
          <div className="rounded-lg border border-[var(--dd-border-strong)] bg-[#16161b] p-3 font-mono text-xs leading-relaxed max-h-72 overflow-y-auto space-y-0.5">
            {deployLogs.map((line, i) => (
              <div
                key={i}
                className={
                  line.startsWith("[ERROR]")
                    ? "text-rose-300"
                    : line.startsWith("[HINT]")
                      ? "text-amber-300"
                      : line.startsWith("==>")
                        ? "text-sky-300 font-semibold"
                        : "text-zinc-200"
                }
              >
                {line}
              </div>
            ))}
            <div ref={deployLogEndRef} />
          </div>
        </Frame>
      )}

      {/* Navigation Tabs */}
      <SlidingTabs
        tabs={[
          { id: "deployments", label: "Deployments", badge: data.deployments.length },
          { id: "logs", label: "Runtime Logs" },
          { id: "env", label: "Environment", badge: envList.length },
          { id: "terminal", label: "Shell" },
          { id: "settings", label: "Settings" },
        ]}
        active={tab}
        onChange={(next) => {
          setTab(next);
          setSearchParams({ tab: next });
        }}
      />

      {/* TAB 1: Deployments & Rollback */}
      {tab === "deployments" && (
        <div className="space-y-4">
          {(project.build_mode === "upload" || dropOpen) && (
            <Frame className="p-4">
              <DropDeployZone
                compact
                label={`Drop new bundle to redeploy ${project.name}`}
                busy={dropUploading}
                onPacked={handleDropUpload}
                onError={(msg) => pushToast(msg, "error")}
              />
            </Frame>
          )}
          <Frame className="p-4 sm:p-5 space-y-3">
            {data.deployments.length === 0 ? (
              <div className="surface-well p-6 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
                <div className="space-y-1">
                  <div className="text-xs font-semibold text-[var(--dd-ink)]">
                    Ready for first deployment
                  </div>
                  <p className="text-xs text-[var(--nf-muted)]">
                    Trigger a build with {engineMeta.label} or drop a local folder above.
                  </p>
                </div>
                {project.build_mode !== "upload" && (
                  <Button variant="primary" size="sm" onClick={() => triggerDeploy(undefined, false)}>
                    Build & Deploy
                  </Button>
                )}
              </div>
            ) : (
              <div className="divide-y divide-[var(--nf-line)] rounded-lg overflow-hidden border border-[var(--nf-line)]">
                {data.deployments.map((d) => (
                  <div key={d.id} className="p-3.5 bg-[var(--nf-card)] space-y-2">
                    <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
                      <div className="flex flex-wrap items-center gap-2">
                        <LedgerTag variant={ledgerVariantFromClass(d.status_class)} dot>
                          {d.status_label}
                        </LedgerTag>
                        <span className="text-xs font-semibold text-[var(--nf-ink)] tabular-nums">
                          #{d.id}
                        </span>
                        <span className="font-mono text-xs text-[var(--nf-soft)]">{d.image_tag}</span>
                        <span className="text-xs text-[var(--nf-muted)]">
                          {d.trigger_label}
                        </span>
                        {d.duration_label && (
                          <span className="px-1.5 py-0.5 rounded-[3px] border border-[var(--dd-border)] bg-[var(--dd-well)] text-[11px] font-medium tabular-nums text-[var(--dd-teal)]">
                            {d.duration_label}
                          </span>
                        )}
                      </div>
                      <div className="flex flex-wrap items-center gap-2">
                        {d.github_run_url && (
                          <a
                            href={d.github_run_url}
                            target="_blank"
                            rel="noreferrer"
                            className="nf-btn nf-btn-secondary nf-btn-sm"
                          >
                            <span>Actions Run</span>
                            <ExternalLink size={11} />
                          </a>
                        )}
                        <Button size="sm" onClick={() => setWatchDeployId(d.id)}>
                          View Logs
                        </Button>
                        <CopyChip
                          value={d.logs}
                          label={d.status === "failed" ? "Copy Error" : "Copy Logs"}
                          disabled={!d.logs}
                        />
                        {d.status === "success" && (
                          <Button
                            size="sm"
                            disabled={busyAction === `rollback:${d.id}`}
                            onClick={() => handleRollback(d.id)}
                          >
                            <RotateCcw size={11} />
                            <span>Rollback</span>
                          </Button>
                        )}
                      </div>
                    </div>
                    {(d.commit_message || d.commit_sha) && (
                      <div className="text-xs text-[var(--nf-muted)] flex flex-wrap gap-2">
                        {d.commit_sha && (
                          <span className="font-mono text-[var(--nf-accent)]">{d.commit_sha.slice(0, 7)}</span>
                        )}
                        {d.commit_message && <span className="text-[var(--nf-soft)]">{d.commit_message}</span>}
                        {d.commit_author && <span>by {d.commit_author}</span>}
                      </div>
                    )}
                    <div className="text-[11px] text-[var(--nf-faint)] tabular-nums">
                      Started {d.started_at} — Finished {d.finished_at}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </Frame>
        </div>
      )}

      {/* TAB 2: Runtime Container Logs */}
      {tab === "logs" && (
        <Frame className="p-4 sm:p-5 space-y-3">
          <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex flex-wrap items-center gap-2">
              {data.containers.length > 0 && (
                <select
                  value={selectedContainerId}
                  onChange={(e) => setSelectedContainerId(e.target.value)}
                >
                  {data.containers.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.name} ({c.short_id})
                    </option>
                  ))}
                </select>
              )}
              <input
                type="text"
                value={runtimeFilter}
                onChange={(e) => setRuntimeFilter(e.target.value)}
                placeholder="Filter logs..."
                className="nf-input w-full sm:w-56 font-mono text-xs"
              />
            </div>
            <div className="flex flex-wrap gap-2">
              <Button size="sm" onClick={() => setRuntimePaused((p) => !p)}>
                {runtimePaused ? <Play size={12} /> : <Pause size={12} />}
                <span>{runtimePaused ? "Resume" : "Pause"}</span>
              </Button>
              <CopyChip
                value={runtimeLogs.join("\n")}
                label="Copy Logs"
                disabled={runtimeLogs.length === 0}
              />
              <Button
                size="sm"
                onClick={() => {
                  const blob = new Blob([runtimeLogs.join("\n")], { type: "text/plain" });
                  const a = document.createElement("a");
                  a.href = URL.createObjectURL(blob);
                  a.download = `${slug}-runtime.log`;
                  a.click();
                }}
              >
                <Download size={12} />
                <span>Export</span>
              </Button>
            </div>
          </div>

          <div className="rounded-lg border border-[var(--nf-line)] bg-[#16161b] p-3 font-mono text-xs h-[400px] overflow-y-auto space-y-0.5">
            {runtimeLogs
              .filter(
                (l) => !runtimeFilter.trim() || l.toLowerCase().includes(runtimeFilter.toLowerCase())
              )
              .map((line, i) => (
                <div key={i} className="text-zinc-300 break-all">
                  {line}
                </div>
              ))}
          </div>
        </Frame>
      )}

      {/* TAB 3: Environment Variables + Link Database */}
      {tab === "env" && (
        <div className="space-y-5">
          {databases.length > 0 && (
            <Frame className="p-4 sm:p-5 space-y-3">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--nf-ink)]">
                <Database size={15} className="text-[var(--nf-accent)]" />
                <span>Link Managed Database</span>
              </div>
              <div className="flex flex-col sm:flex-row gap-2.5">
                <select
                  value={linkDbSlug}
                  onChange={(e) => {
                    const s = e.target.value;
                    setLinkDbSlug(s);
                    const found = databases.find((d) => d.slug === s);
                    if (found) setLinkEnvKey(found.default_env_key);
                  }}
                  className="sm:w-64"
                >
                  {databases.map((d) => (
                    <option key={d.slug} value={d.slug}>
                      {d.name} ({d.engine_label})
                    </option>
                  ))}
                </select>
                <input
                  type="text"
                  value={linkEnvKey}
                  onChange={(e) => setLinkEnvKey(e.target.value)}
                  placeholder="DATABASE_URL"
                  className="nf-input font-mono flex-1"
                />
                <Button variant="primary" onClick={handleLinkDatabase}>
                  Inject Connection URI
                </Button>
              </div>
            </Frame>
          )}

          <Frame className="p-4 sm:p-5 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h3 className="text-sm font-semibold text-[var(--nf-ink)]">
                  Encrypted Environment Variables
                </h3>
                <p className="text-xs text-[var(--nf-muted)]">
                  Written atomically to <span className="font-mono">.env</span> (0600) on deploy.
                </p>
              </div>
              <Button size="sm" onClick={() => setBulkOpen((v) => !v)}>
                Bulk Paste .env
              </Button>
            </div>

            {bulkOpen && (
              <div className="nf-card p-3 space-y-2.5">
                <textarea
                  rows={5}
                  value={bulkText}
                  onChange={(e) => setBulkText(e.target.value)}
                  placeholder="KEY=value"
                  className="nf-input w-full font-mono text-xs"
                />
                <div className="flex justify-end gap-2">
                  <Button size="sm" onClick={() => setBulkOpen(false)}>
                    Cancel
                  </Button>
                  <Button variant="primary" size="sm" onClick={handleBulkEnv}>
                    Import
                  </Button>
                </div>
              </div>
            )}

            <div className="grid grid-cols-1 sm:grid-cols-12 gap-2 items-center">
              <input
                type="text"
                value={newEnvKey}
                onChange={(e) => setNewEnvKey(e.target.value)}
                placeholder="NEW_KEY"
                className="nf-input sm:col-span-4 font-mono text-xs"
              />
              <input
                type="text"
                value={newEnvVal}
                onChange={(e) => setNewEnvVal(e.target.value)}
                placeholder="value"
                className="nf-input sm:col-span-5 font-mono text-xs"
              />
              <label className="sm:col-span-2 flex items-center gap-1.5 font-mono text-[11px] text-[var(--nf-muted)] cursor-pointer">
                <input
                  type="checkbox"
                  checked={newEnvBuildArg}
                  onChange={(e) => setNewEnvBuildArg(e.target.checked)}
                />
                <span>Build Arg</span>
              </label>
              <Button
                variant="primary"
                size="sm"
                disabled={!newEnvKey.trim()}
                onClick={handleUpsertEnv}
                className="sm:col-span-1"
              >
                <Plus size={12} />
                <span>Add</span>
              </Button>
            </div>

            <div className="divide-y divide-[var(--nf-line)] border border-[var(--nf-line)]">
              {envList.map((ev) => (
                <div
                  key={ev.id}
                  className="p-3 bg-[var(--nf-card)] flex flex-col sm:flex-row sm:items-center justify-between gap-2"
                >
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex items-center gap-2">
                      <span className="font-mono text-xs font-semibold text-[var(--nf-ink)]">
                        {ev.key}
                      </span>
                      {ev.is_build_arg && <LedgerTag variant="cyan">Build Arg</LedgerTag>}
                    </div>
                    <div className="font-mono text-xs text-[var(--nf-muted)] break-all">
                      {revealedValues[ev.id] !== undefined ? revealedValues[ev.id] : ev.masked_value}
                    </div>
                  </div>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <Button size="sm" onClick={() => handleRevealEnv(ev.id)}>
                      {revealedValues[ev.id] !== undefined ? <EyeOff size={12} /> : <Eye size={12} />}
                      <span>{revealedValues[ev.id] !== undefined ? "Hide" : "Reveal"}</span>
                    </Button>
                    <Button variant="danger" size="sm" onClick={() => handleDeleteEnv(ev.id)}>
                      <Trash2 size={12} />
                    </Button>
                  </div>
                </div>
              ))}
              {envList.length === 0 && (
                <div className="p-5 text-center text-xs text-[var(--nf-muted)]">
                  No environment variables configured yet.
                </div>
              )}
            </div>
          </Frame>
        </div>
      )}

      {/* TAB 4: Embedded Web Terminal */}
      {tab === "terminal" && (
        <Frame className="p-4 sm:p-5 space-y-3">
          {data.containers.length === 0 ? (
            <div className="nf-card p-6 text-center text-xs text-[var(--nf-muted)]">
              Deploy and start a container before opening an interactive shell.
            </div>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <select
                  value={selectedContainerId}
                  onChange={(e) => setSelectedContainerId(e.target.value)}
                >
                  {data.containers.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.name} ({c.short_id})
                    </option>
                  ))}
                </select>
                <span className="font-mono text-[11px] text-[var(--nf-muted)]">
                  Attached directly via Docker Engine exec PTY
                </span>
              </div>
              <TerminalView
                containerId={selectedContainerId}
                containerName={
                  data.containers.find((c) => c.id === selectedContainerId)?.name
                }
              />
            </>
          )}
        </Frame>
      )}

      {/* TAB 5: Settings & Workflow Preview */}
      {tab === "settings" && (
        <div className="space-y-5">
          <Frame className="p-5 space-y-4">
            <h3 className="text-base font-semibold text-[var(--nf-ink)]">Project Settings</h3>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
              <div>
                <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                  Project Name
                </label>
                <input
                  type="text"
                  value={editName}
                  onChange={(e) => setEditName(e.target.value)}
                  className="nf-input w-full"
                />
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                  Image Ref
                </label>
                <input
                  type="text"
                  value={editImage}
                  onChange={(e) => setEditImage(e.target.value)}
                  className="nf-input w-full font-mono"
                />
              </div>
              {isGithubLinked && (
                <>
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      GitHub Branch
                    </label>
                    <input
                      type="text"
                      value={editBranch}
                      onChange={(e) => setEditBranch(e.target.value)}
                      className="nf-input w-full font-mono"
                    />
                  </div>
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      Root Directory
                    </label>
                    <input
                      type="text"
                      value={editRootDir}
                      onChange={(e) => setEditRootDir(e.target.value)}
                      className="nf-input w-full font-mono"
                    />
                  </div>
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      Build Engine
                    </label>
                    <select
                      value={editBuildMode}
                      onChange={(e) => setEditBuildMode(e.target.value)}
                      className="w-full"
                    >
                      <option value="local_buildkit">Fast Local BuildKit (Default)</option>
                      <option value="github_actions">GitHub Actions CI (GHCR)</option>
                    </select>
                  </div>
                </>
              )}
              <div>
                <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                  Memory Limit (MB)
                </label>
                <input
                  type="number"
                  value={editMem}
                  onChange={(e) => setEditMem(e.target.value)}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                  CPU Limit
                </label>
                <input
                  type="text"
                  value={editCpu}
                  onChange={(e) => setEditCpu(e.target.value)}
                  className="nf-input w-full font-mono tabular-nums"
                />
              </div>
            </div>

            <div className="space-y-2 pt-2 border-t border-[var(--nf-line)]">
              <div className="flex items-center justify-between">
                <span className="text-xs font-semibold text-[var(--nf-ink)]">Subdomain Routes</span>
                <Button
                  size="sm"
                  onClick={() =>
                    setEditRoutes([
                      ...editRoutes,
                      { subdomain: "", container_service: "app", internal_port: 3000 },
                    ])
                  }
                >
                  <Plus size={12} />
                  <span>Add Route</span>
                </Button>
              </div>
              {editRoutes.map((r, idx) => (
                <div key={idx} className="grid grid-cols-1 sm:grid-cols-12 gap-2 items-center">
                  <input
                    type="text"
                    value={r.subdomain}
                    onChange={(e) => {
                      const next = [...editRoutes];
                      next[idx].subdomain = e.target.value.toLowerCase();
                      setEditRoutes(next);
                    }}
                    placeholder={`blank = ${data.base_domain}`}
                    className="nf-input sm:col-span-5 font-mono text-xs"
                  />
                  <input
                    type="text"
                    value={r.container_service}
                    onChange={(e) => {
                      const next = [...editRoutes];
                      next[idx].container_service = e.target.value;
                      setEditRoutes(next);
                    }}
                    className="nf-input sm:col-span-4 font-mono text-xs"
                  />
                  <input
                    type="number"
                    value={r.internal_port}
                    onChange={(e) => {
                      const next = [...editRoutes];
                      next[idx].internal_port = Number(e.target.value);
                      setEditRoutes(next);
                    }}
                    className="nf-input sm:col-span-2 font-mono text-xs tabular-nums"
                  />
                  <button
                    type="button"
                    disabled={editRoutes.length <= 1}
                    onClick={() => setEditRoutes(editRoutes.filter((_, i) => i !== idx))}
                    className="sm:col-span-1 text-[var(--nf-muted)] hover:text-[var(--nf-crimson)] disabled:opacity-30 cursor-pointer"
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              ))}
            </div>

            <label className="flex items-center gap-2 text-xs cursor-pointer">
              <input
                type="checkbox"
                checked={editAutoDeploy}
                onChange={(e) => setEditAutoDeploy(e.target.checked)}
              />
              <span className="text-[var(--nf-ink)] font-medium">
                Enable Auto-Deploy on GitHub pushes / image updates
              </span>
            </label>

            <div className="flex flex-wrap items-center justify-between gap-3 pt-3 border-t border-[var(--nf-line)]">
              <Button variant="danger" size="sm" onClick={handleDeleteProject}>
                <Trash2 size={12} />
                <span>Delete Project</span>
              </Button>
              <div className="flex gap-2">
                {isGithubLinked && (
                  <Button
                    size="sm"
                    onClick={() => triggerDeploy("github", true)}
                  >
                    Re-sync GitHub Workflow
                  </Button>
                )}
                <Button variant="primary" disabled={savingSettings} onClick={handleSaveSettings}>
                  {savingSettings ? "Saving..." : "Save Changes"}
                </Button>
              </div>
            </div>
          </Frame>

          {workflowYaml && (
            <Frame className="p-5 space-y-3">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-sm font-semibold text-[var(--nf-ink)]">
                  Generated .github/workflows/dockdeck.yml
                </h3>
                <CopyChip value={workflowYaml} />
              </div>
              <pre className="nf-well p-3 font-mono text-[11px] overflow-x-auto text-[var(--nf-soft)]">
                {workflowYaml}
              </pre>
              {dockerfilePreview && (
                <>
                  <div className="flex items-center justify-between gap-2 pt-2">
                    <h4 className="text-sm font-semibold text-[var(--nf-ink)]">
                      Fallback Dockerfile Template
                    </h4>
                    <CopyChip value={dockerfilePreview} />
                  </div>
                  <pre className="nf-well p-3 font-mono text-[11px] overflow-x-auto text-[var(--nf-soft)]">
                    {dockerfilePreview}
                  </pre>
                </>
              )}
            </Frame>
          )}
        </div>
      )}
    </div>
  );
}
