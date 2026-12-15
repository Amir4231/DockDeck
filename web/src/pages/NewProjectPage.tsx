import { useCallback, useEffect, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import {
  ArrowLeft,
  ExternalLink,
  GitBranch,
  KeyRound,
  Layers,
  Lock,
  Plus,
  Search,
  Trash2,
  UploadCloud,
} from "lucide-react";
import {
  apiFetch,
  apiUpload,
  DropInspection,
  GitHubRepo,
  GitHubStatus,
  RepoInspection,
  SettingsResponse,
} from "../lib/api";
import { PackedDrop } from "../lib/tarPacker";
import { DropDeployZone } from "../components/DropDeployZone";
import { sanitizeSlugFromName } from "../lib/slug";
import {
  Button,
  Frame,
  LedgerTag,
  SlidingTabs,
  useToast,
} from "../components/InkPrimitives";

interface RouteRow {
  subdomain: string;
  container_service: string;
  internal_port: number;
}

interface EnvDraftRow {
  key: string;
  value: string;
  is_build_arg: boolean;
}

const PRESETS: Record<
  string,
  { name: string; slug: string; image: string; subdomain: string; port: number; envHint: string }
> = {
  "uptime-kuma": {
    name: "Uptime Kuma",
    slug: "uptime-kuma",
    image: "louislam/uptime-kuma:1",
    subdomain: "status",
    port: 3001,
    envHint: "Monitoring dashboard",
  },
  vaultwarden: {
    name: "Vaultwarden",
    slug: "vaultwarden",
    image: "vaultwarden/server:latest",
    subdomain: "vault",
    port: 80,
    envHint: "Self-hosted password manager",
  },
  n8n: {
    name: "n8n Automation",
    slug: "n8n",
    image: "n8nio/n8n:latest",
    subdomain: "n8n",
    port: 5678,
    envHint: "Workflow automation engine",
  },
  "stirling-pdf": {
    name: "Stirling-PDF",
    slug: "stirling-pdf",
    image: "stirlingtools/stirling-pdf:latest",
    subdomain: "pdf",
    port: 8080,
    envHint: "Local PDF toolkit",
  },
};

export function NewProjectPage({ onProjectCreated }: { onProjectCreated: () => void }) {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const { pushToast } = useToast();

  const [mode, setMode] = useState<"github" | "drop" | "docker">("github");
  const [buildEngine, setBuildEngine] = useState<"local_buildkit" | "github_actions">("local_buildkit");
  const [baseDomain, setBaseDomain] = useState("amirdevs.org");

  // Drag & Drop State
  const [packedDrop, setPackedDrop] = useState<PackedDrop | null>(null);
  const [dropInspecting, setDropInspecting] = useState(false);
  const [dropInspection, setDropInspection] = useState<DropInspection | null>(null);

  // GitHub Connection + Repo Picker
  const [ghStatus, setGhStatus] = useState<GitHubStatus | null>(null);
  const [patInput, setPatInput] = useState("");
  const [connectingPat, setConnectingPat] = useState(false);
  const [repos, setRepos] = useState<GitHubRepo[]>([]);
  const [reposLoading, setReposLoading] = useState(false);
  const [repoSearch, setRepoSearch] = useState("");
  const [selectedRepo, setSelectedRepo] = useState<GitHubRepo | null>(null);
  const [branches, setBranches] = useState<string[]>([]);
  const [inspecting, setInspecting] = useState(false);
  const [inspection, setInspection] = useState<RepoInspection | null>(null);

  // Configure & Deploy Form State
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const [branch, setBranch] = useState("main");
  const [rootDir, setRootDir] = useState("");
  const [framework, setFramework] = useState("docker");
  const [imageRef, setImageRef] = useState("");
  const [composeMode, setComposeMode] = useState<"simple_image" | "custom_compose">("simple_image");
  const [customComposeYaml, setCustomComposeYaml] = useState("");
  const [memLimitMb, setMemLimitMb] = useState("512");
  const [cpuLimit, setCpuLimit] = useState("1.0");
  const [autoDeploy, setAutoDeploy] = useState(true);
  const [wireGithub, setWireGithub] = useState(true);
  const [autoDockerfile, setAutoDockerfile] = useState(true);
  const [routes, setRoutes] = useState<RouteRow[]>([
    { subdomain: "", container_service: "app", internal_port: 3000 },
  ]);
  const [envVars, setEnvVars] = useState<EnvDraftRow[]>([]);
  const [bulkEnvOpen, setBulkEnvOpen] = useState(false);
  const [bulkEnvText, setBulkEnvText] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const loadInitial = useCallback(async () => {
    try {
      const [statusRes, settingsRes] = await Promise.all([
        apiFetch<GitHubStatus>("/api/v1/github/status"),
        apiFetch<SettingsResponse>("/api/v1/settings"),
      ]);
      setGhStatus(statusRes);
      setBaseDomain(settingsRes.settings.base_domain);

      if (statusRes.connected) {
        setReposLoading(true);
        const list = await apiFetch<GitHubRepo[]>("/api/v1/github/repos");
        setRepos(list);
        setReposLoading(false);
      }
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load GitHub status", "error");
      setReposLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    loadInitial();
    const ghMsg = searchParams.get("github");
    const ghErr = searchParams.get("github_error");
    if (ghMsg === "connected") {
      pushToast("GitHub account connected successfully");
    } else if (ghErr) {
      pushToast(ghErr, "error");
    }
  }, [loadInitial, searchParams, pushToast]);

  const handleConnectPat = async () => {
    if (!patInput.trim()) return;
    setConnectingPat(true);
    try {
      const res = await apiFetch<GitHubStatus>("/api/v1/github/connect-token", {
        method: "POST",
        body: JSON.stringify({ token: patInput.trim() }),
      });
      setGhStatus(res);
      setPatInput("");
      pushToast(`Connected GitHub @${res.username}`);
      setReposLoading(true);
      const list = await apiFetch<GitHubRepo[]>("/api/v1/github/repos");
      setRepos(list);
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Token connection failed", "error");
    } finally {
      setConnectingPat(false);
      setReposLoading(false);
    }
  };

  const inspectRepository = async (repo: GitHubRepo, targetBranch?: string, targetRoot?: string) => {
    setInspecting(true);
    try {
      const br = targetBranch ?? repo.default_branch ?? "main";
      const rd = targetRoot ?? "";
      const [branchList, insp] = await Promise.all([
        apiFetch<string[]>(`/api/v1/github/repos/${repo.owner_login}/${repo.name}/branches`),
        apiFetch<RepoInspection>(
          `/api/v1/github/repos/${repo.owner_login}/${repo.name}/inspect?branch=${encodeURIComponent(br)}&root_dir=${encodeURIComponent(rd)}`
        ),
      ]);
      setBranches(branchList.length > 0 ? branchList : [br]);
      setInspection(insp);
      setSelectedRepo(repo);
      setName(repo.name);
      setSlug(insp.suggested_slug);
      setBranch(insp.branch);
      setRootDir(insp.root_dir);
      setFramework(insp.framework);
      setImageRef(`ghcr.io/${repo.owner_login.toLowerCase()}/${repo.name.toLowerCase()}`);
      setRoutes([
        {
          subdomain: insp.suggested_slug,
          container_service: "app",
          internal_port: insp.detected_port,
        },
      ]);
      setEnvVars(
        insp.env_example_keys.map((k) => ({
          key: k,
          value: "",
          is_build_arg: k.startsWith("VITE_") || k.startsWith("NEXT_PUBLIC_"),
        }))
      );
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to inspect repository", "error");
    } finally {
      setInspecting(false);
    }
  };

  const applyPreset = (key: string) => {
    const p = PRESETS[key];
    if (!p) return;
    setName(p.name);
    setSlug(p.slug);
    setImageRef(p.image);
    setFramework("docker");
    setComposeMode("simple_image");
    setAutoDeploy(false);
    setRoutes([{ subdomain: p.subdomain, container_service: "app", internal_port: p.port }]);
    pushToast(`Loaded ${p.name} preset`);
  };

  const handleParseBulkEnv = () => {
    const next = [...envVars];
    for (const rawLine of bulkEnvText.split("\n")) {
      const line = rawLine.trim();
      if (!line || line.startsWith("#")) continue;
      const clean = line.startsWith("export ") ? line.slice(7).trim() : line;
      const eq = clean.indexOf("=");
      if (eq <= 0) continue;
      const k = clean.slice(0, eq).trim();
      let v = clean.slice(eq + 1).trim();
      if (
        (v.startsWith('"') && v.endsWith('"')) ||
        (v.startsWith("'") && v.endsWith("'"))
      ) {
        v = v.slice(1, -1);
      }
      const existing = next.findIndex((r) => r.key === k);
      if (existing >= 0) {
        next[existing].value = v;
      } else {
        next.push({
          key: k,
          value: v,
          is_build_arg: k.startsWith("VITE_") || k.startsWith("NEXT_PUBLIC_"),
        });
      }
    }
    setEnvVars(next);
    setBulkEnvText("");
    setBulkEnvOpen(false);
  };

  const handleDropPacked = async (packed: PackedDrop) => {
    setPackedDrop(packed);
    setDropInspecting(true);
    setRootDir("");
    try {
      const insp = await apiUpload<DropInspection>("/api/v1/projects/drop/inspect", packed.blob);
      setDropInspection(insp);
      const nextSlug = sanitizeSlugFromName(packed.rootName || "dropped-app");
      if (!name.trim()) setName(packed.rootName || "Dropped App");
      if (!slug.trim()) setSlug(nextSlug);

      const subApps = insp.sub_apps ?? [];
      if (!insp.has_dockerfile && insp.framework === "docker" && subApps.length === 1) {
        const sub = subApps[0];
        setRootDir(sub.path);
        setFramework(sub.framework);
        setRoutes([
          {
            subdomain: slug.trim() || nextSlug,
            container_service: "app",
            internal_port: sub.detected_port,
          },
        ]);
        pushToast(`Auto-selected ${sub.path}/ (${sub.framework_label}, ${insp.file_count} files)`);
      } else {
        setFramework(insp.framework);
        setRoutes([
          {
            subdomain: slug.trim() || nextSlug,
            container_service: "app",
            internal_port: insp.detected_port,
          },
        ]);
        if (!insp.has_dockerfile && insp.framework === "docker" && subApps.length > 1) {
          pushToast(
            "Monorepo detected — choose a sub-app folder below or add a root Dockerfile",
            "error"
          );
        } else {
          pushToast(`Inspected ${insp.framework_label} (${insp.package_manager}, ${insp.file_count} files)`);
        }
      }

      if (insp.env_example_keys.length > 0 && envVars.length === 0) {
        setEnvVars(
          insp.env_example_keys.map((k) => ({
            key: k,
            value: "",
            is_build_arg: k.startsWith("VITE_") || k.startsWith("NEXT_PUBLIC_"),
          }))
        );
      }
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to inspect dropped bundle", "error");
    } finally {
      setDropInspecting(false);
    }
  };

  const handleDeploy = async () => {
    setSubmitting(true);
    try {
      const cleanedEnv = envVars.filter((e) => e.key.trim() !== "");

      if (mode === "drop") {
        if (!packedDrop) {
          throw new Error("Drop a project folder or archive first");
        }
        const firstRoute = routes[0] ?? { subdomain: slug.trim(), internal_port: 3000 };
        const cleanSub = firstRoute.subdomain.trim().toLowerCase();
        const meta = {
          name: name.trim(),
          slug: slug.trim().toLowerCase(),
          subdomain: cleanSub === "@" ? "" : cleanSub,
          internal_port: Number(firstRoute.internal_port) || 3000,
          framework,
          root_dir: rootDir,
          memory_limit_mb: memLimitMb.trim() ? Number(memLimitMb) : null,
          cpu_limit: cpuLimit.trim(),
          env_vars: cleanedEnv,
          label: packedDrop.filename,
        };
        const res = await apiUpload<{ slug: string; deployment_id: number }>(
          "/api/v1/projects/drop",
          packedDrop.blob,
          { "X-DockDeck-Meta": encodeURIComponent(JSON.stringify(meta)) }
        );
        onProjectCreated();
        pushToast("Drop uploaded & BuildKit started!");
        navigate(`/projects/${res.slug}?deploy_id=${res.deployment_id}`);
        return;
      }

      const payload = {
        name: name.trim(),
        slug: slug.trim().toLowerCase(),
        github_owner: mode === "github" && selectedRepo ? selectedRepo.owner_login : "",
        github_repo: mode === "github" && selectedRepo ? selectedRepo.name : "",
        github_branch: branch,
        root_dir: rootDir,
        framework,
        image_ref: mode === "github" && buildEngine === "local_buildkit" ? "" : imageRef.trim(),
        compose_mode: composeMode,
        custom_compose_yaml: customComposeYaml,
        memory_limit_mb: memLimitMb.trim() ? Number(memLimitMb) : null,
        cpu_limit: cpuLimit.trim(),
        auto_deploy: autoDeploy,
        auto_deploy_interval_secs: 60,
        routes: routes.map((r) => {
          const cleanSub = r.subdomain.trim().toLowerCase();
          return {
            subdomain: cleanSub === "@" ? "" : cleanSub,
            container_service: r.container_service.trim() || "app",
            internal_port: Number(r.internal_port) || 3000,
          };
        }),
        env_vars: cleanedEnv,
        deploy_now: true,
        build_mode: mode === "github" ? buildEngine : "prebuilt_image",
        wire_github: mode === "github" && buildEngine === "github_actions" ? wireGithub : false,
        auto_dockerfile: mode === "github" && buildEngine === "github_actions" ? autoDockerfile : false,
        register_webhook: mode === "github" ? autoDeploy : false,
      };

      const res = await apiFetch<{ slug: string; deployment_id: number | null }>(
        "/api/v1/projects/import",
        {
          method: "POST",
          body: JSON.stringify(payload),
        }
      );

      onProjectCreated();
      pushToast("Deployment triggered! Streaming live progress...");
      navigate(
        res.deployment_id
          ? `/projects/${res.slug}?deploy_id=${res.deployment_id}`
          : `/projects/${res.slug}`
      );
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to deploy project", "error");
    } finally {
      setSubmitting(false);
    }
  };

  const filteredRepos = repos.filter(
    (r) =>
      !repoSearch.trim() ||
      r.full_name.toLowerCase().includes(repoSearch.toLowerCase()) ||
      (r.description ?? "").toLowerCase().includes(repoSearch.toLowerCase())
  );

  const dropNeedsTarget =
    mode === "drop" &&
    Boolean(dropInspection) &&
    !dropInspection!.has_dockerfile &&
    dropInspection!.framework === "docker" &&
    !rootDir.trim();

  const canDeploy =
    name.trim().length > 0 &&
    slug.trim().length > 0 &&
    routes.length > 0 &&
    routes.every((r) => r.internal_port > 0) &&
    (mode === "github"
      ? Boolean(selectedRepo)
      : mode === "drop"
        ? Boolean(packedDrop) && !dropInspecting && !dropNeedsTarget
        : imageRef.trim().length > 0 || composeMode === "custom_compose");

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="text-xs text-[var(--nf-muted)]">
          Deploy Engine:{" "}
          <span className="font-medium text-[var(--dd-teal)]">Local BuildKit Cache</span>,{" "}
          <span className="font-medium text-[var(--dd-accent)]">Drag & Drop</span>, or{" "}
          <span className="font-medium text-[var(--nf-ink)]">GitHub Actions</span>
        </div>
        <SlidingTabs
          tabs={[
            { id: "github", label: "GitHub Repo" },
            { id: "drop", label: "Drag & Drop" },
            { id: "docker", label: "Docker Image" },
          ]}
          active={mode}
          onChange={(next) => {
            setMode(next);
            if (next !== "github") {
              setSelectedRepo(null);
              setInspection(null);
            }
          }}
        />
      </div>

      {/* MODE A: GitHub Repo Flow */}
      {mode === "github" && !ghStatus?.connected && (
        <Frame className="p-5 sm:p-6 space-y-5">
          <div className="space-y-1">
            <h2 className="text-base font-semibold text-[var(--nf-ink)]">
              Step 1 — Connect Your GitHub Account
            </h2>
            <p className="text-xs text-[var(--nf-muted)] max-w-2xl">
              DockDeck uses your GitHub connection to list repositories, auto-detect frameworks, commit
              the build workflow, and pull private GHCR images without storing secrets inside your repos.
            </p>
          </div>

          <div className="grid gap-4 lg:grid-cols-2">
            <div className="nf-card p-4 space-y-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-sm font-semibold text-[var(--nf-ink)]">
                  Instant Personal Access Token
                </span>
                <LedgerTag variant="cyan">Recommended on Tailscale</LedgerTag>
              </div>
              <p className="text-xs text-[var(--nf-muted)] leading-relaxed">
                Generate a Classic PAT with{" "}
                <span className="font-mono text-[var(--nf-soft)]">
                  repo, workflow, read:packages, write:packages
                </span>{" "}
                scopes. Works immediately on private Tailscale URLs.
              </p>
              <a
                href="https://github.com/settings/tokens/new?description=DockDeck&scopes=repo,workflow,read:packages,write:packages"
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1.5 text-xs font-mono text-[var(--nf-accent)] hover:underline"
              >
                <span>Open pre-filled GitHub token page</span>
                <ExternalLink size={11} />
              </a>
              <div className="flex flex-col sm:flex-row gap-2 pt-1">
                <input
                  type="password"
                  value={patInput}
                  onChange={(e) => setPatInput(e.target.value)}
                  placeholder="ghp_xxxxxxxxxxxxxxxxxxxx"
                  className="nf-input flex-1 font-mono"
                />
                <Button
                  variant="primary"
                  disabled={!patInput.trim() || connectingPat}
                  onClick={handleConnectPat}
                >
                  <KeyRound size={13} />
                  <span>{connectingPat ? "Verifying..." : "Connect GitHub"}</span>
                </Button>
              </div>
            </div>

            <div className="nf-card p-4 space-y-3 flex flex-col justify-between">
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-semibold text-[var(--nf-ink)]">
                    1-Click GitHub OAuth App
                  </span>
                  <LedgerTag variant={ghStatus?.oauth_configured ? "emerald" : "slate"}>
                    {ghStatus?.oauth_configured ? "Configured" : "Not Configured"}
                  </LedgerTag>
                </div>
                <p className="text-xs text-[var(--nf-muted)] leading-relaxed">
                  {ghStatus?.oauth_configured
                    ? "Your GitHub OAuth App is ready. Authorize DockDeck in one click."
                    : "Configure GITHUB_CLIENT_ID and GITHUB_CLIENT_SECRET in Settings to enable 1-click OAuth."}
                </p>
              </div>
              <div className="flex flex-wrap gap-2">
                {ghStatus?.oauth_configured ? (
                  <a href="/api/v1/github/oauth/start" className="nf-btn nf-btn-primary">
                    <GitBranch size={14} />
                    <span>Continue with GitHub OAuth</span>
                  </a>
                ) : (
                  <Link to="/settings" className="nf-btn nf-btn-secondary">
                    Configure OAuth in Settings
                  </Link>
                )}
              </div>
            </div>
          </div>
        </Frame>
      )}

      {/* Repo Picker */}
      {mode === "github" && ghStatus?.connected && !selectedRepo && (
        <Frame className="p-4 sm:p-5 space-y-4">
          <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex items-center gap-2.5">
              <h2 className="text-base font-semibold text-[var(--nf-ink)]">
                Select Repository
              </h2>
              <LedgerTag variant="emerald" dot>
                @{ghStatus.username}
              </LedgerTag>
            </div>
            <div className="nf-input-group w-full sm:w-72">
              <Search size={14} className="shrink-0 text-[var(--dd-muted)]" />
              <input
                type="text"
                value={repoSearch}
                onChange={(e) => setRepoSearch(e.target.value)}
                placeholder="Search repositories..."
                className="flex-1 min-w-0 bg-transparent text-[13px] text-[var(--dd-ink)] placeholder:text-[var(--dd-faint)] focus:outline-none"
              />
            </div>
          </div>

          {reposLoading ? (
            <div className="grid gap-2 sm:grid-cols-2">
              {[1, 2, 3, 4].map((i) => (
                <div key={i} className="h-20 nf-card animate-pulse" />
              ))}
            </div>
          ) : (
            <div className="grid gap-2 sm:grid-cols-2">
              {filteredRepos.slice(0, 30).map((repo) => (
                <div
                  key={repo.id}
                  className="nf-card p-3.5 flex items-center justify-between gap-3 hover:border-[var(--nf-line-strong)] transition-colors"
                >
                  <div className="min-w-0 space-y-1">
                    <div className="flex items-center gap-2">
                      <span className="text-sm font-semibold text-[var(--nf-ink)] truncate">
                        {repo.full_name}
                      </span>
                      {repo.private && <Lock size={11} className="text-[var(--nf-muted)] shrink-0" />}
                    </div>
                    <div className="flex items-center gap-2 font-mono text-[11px] text-[var(--nf-muted)]">
                      <span>{repo.default_branch}</span>
                      {repo.language && <span>· {repo.language}</span>}
                    </div>
                  </div>
                  <Button
                    variant="primary"
                    size="sm"
                    disabled={inspecting}
                    onClick={() => inspectRepository(repo)}
                  >
                    {inspecting ? "Inspecting..." : "Import"}
                  </Button>
                </div>
              ))}
              {filteredRepos.length === 0 && (
                <div className="col-span-full nf-card p-6 text-center text-xs text-[var(--nf-muted)]">
                  No matching repositories found.
                </div>
              )}
            </div>
          )}
        </Frame>
      )}

      {/* MODE B: Drag & Drop Source Zone */}
      {mode === "drop" && (
        <Frame stageFrame className="p-4 sm:p-5 space-y-4">
          <DropDeployZone
            onPacked={handleDropPacked}
            onError={(msg) => pushToast(msg, "error")}
            busy={dropInspecting}
          />
          {dropInspection && (
            <div className="space-y-3">
              <div className="surface-well p-3 flex flex-wrap items-center justify-between gap-2 text-xs">
                <div className="flex flex-wrap items-center gap-2">
                  <LedgerTag variant="cyan">{dropInspection.framework_label}</LedgerTag>
                  <LedgerTag variant="teal">{dropInspection.package_manager}</LedgerTag>
                  <LedgerTag variant={dropInspection.has_dockerfile ? "emerald" : "amber"}>
                    {dropInspection.has_dockerfile ? "Custom Dockerfile" : "BuildKit Auto-Recipe"}
                  </LedgerTag>
                </div>
                <span className="text-xs text-[var(--dd-muted)] tabular-nums">
                  {dropInspection.file_count} files on port{" "}
                  <span className="font-mono text-[var(--dd-ink)]">{dropInspection.detected_port}</span>
                </span>
              </div>

              {!dropInspection.has_dockerfile && dropInspection.framework === "docker" && (
                <div className="surface-well p-3.5 border-[var(--dd-amber)]/40 space-y-2.5 text-xs">
                  {(dropInspection.sub_apps?.length ?? 0) > 0 ? (
                    <>
                      <div className="font-semibold text-[var(--dd-ink)]">
                        Monorepo / nested project detected — select a sub-app Root Directory to deploy:
                      </div>
                      <div className="flex flex-wrap gap-2">
                        {dropInspection.sub_apps!.map((sub) => {
                          const selected = rootDir.trim() === sub.path;
                          return (
                            <Button
                              key={sub.path}
                              size="sm"
                              variant={selected ? "primary" : "secondary"}
                              onClick={() => {
                                setRootDir(sub.path);
                                setFramework(sub.framework);
                                setRoutes((prev) =>
                                  prev.map((r, i) =>
                                    i === 0 ? { ...r, internal_port: sub.detected_port } : r
                                  )
                                );
                              }}
                            >
                              <span className="font-mono">{sub.path}/</span>
                              <span className="opacity-80">· {sub.framework_label}</span>
                            </Button>
                          );
                        })}
                      </div>
                      <p className="text-[11px] text-[var(--dd-muted)]">
                        Or add a root <code className="font-mono">Dockerfile</code> to build the full workspace together.
                      </p>
                    </>
                  ) : (
                    <>
                      <div className="font-semibold text-[var(--dd-crimson)]">
                        No Dockerfile or supported framework manifest found at the bundle root.
                      </div>
                      {(dropInspection.top_level_entries?.length ?? 0) > 0 && (
                        <div className="font-mono text-[11px] text-[var(--dd-muted)] break-all">
                          Root entries: {dropInspection.top_level_entries!.join(", ")}
                        </div>
                      )}
                    </>
                  )}
                </div>
              )}
            </div>
          )}
        </Frame>
      )}

      {/* MODE C: Quick Presets Bar */}
      {mode === "docker" && (
        <Frame className="p-4 space-y-3">
          <div className="text-xs font-semibold text-[var(--nf-muted)]">
            One-click self-hosted templates
          </div>
          <div className="flex flex-wrap gap-2">
            {Object.entries(PRESETS).map(([k, p]) => (
              <Button key={k} size="sm" onClick={() => applyPreset(k)}>
                <Layers size={12} className="text-[var(--nf-accent)]" />
                <span>{p.name}</span>
              </Button>
            ))}
          </div>
        </Frame>
      )}

      {/* Configure & Deploy Panel */}
      {(mode === "docker" || (mode === "drop" && packedDrop) || selectedRepo) && (
        <div className="grid grid-cols-1 gap-5 lg:grid-cols-12 items-start">
          <div className="lg:col-span-7 space-y-5">
            {selectedRepo && inspection && (
              <Frame stageFrame className="p-4 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                <div className="space-y-1 min-w-0">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="font-mono text-sm font-semibold text-[var(--nf-ink)]">
                      {selectedRepo.full_name}
                    </span>
                    <LedgerTag variant="cyan">{inspection.framework_label}</LedgerTag>
                    <LedgerTag variant={inspection.has_dockerfile ? "emerald" : "amber"}>
                      {inspection.has_dockerfile ? "Dockerfile detected" : "Auto-Dockerfile ready"}
                    </LedgerTag>
                  </div>
                  <div className="text-xs text-[var(--nf-muted)] tabular-nums">
                    Detected port{" "}
                    <span className="font-mono text-[var(--nf-ink)]">{inspection.detected_port}</span>,{" "}
                    {inspection.env_example_keys.length} example env keys
                  </div>
                </div>
                <Button
                  size="sm"
                  onClick={() => {
                    setSelectedRepo(null);
                    setInspection(null);
                  }}
                >
                  <ArrowLeft size={12} />
                  <span>Change Repo</span>
                </Button>
              </Frame>
            )}

            <Frame className="p-5 space-y-4">
              <h2 className="text-base font-semibold text-[var(--nf-ink)]">
                Project Configuration
              </h2>

              <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
                <div>
                  <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                    Project Name
                  </label>
                  <input
                    type="text"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="My App"
                    className="nf-input w-full"
                  />
                </div>
                <div>
                  <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                    URL Slug
                  </label>
                  <input
                    type="text"
                    value={slug}
                    onChange={(e) => setSlug(e.target.value.toLowerCase())}
                    placeholder="my-app"
                    className="nf-input w-full font-mono"
                  />
                </div>
              </div>

              {mode === "github" && selectedRepo ? (
                <div className="space-y-4">
                  <div className="grid grid-cols-1 sm:grid-cols-3 gap-4">
                    <div>
                      <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                        Branch
                      </label>
                      <select
                        value={branch}
                        onChange={(e) => {
                          const b = e.target.value;
                          setBranch(b);
                          inspectRepository(selectedRepo, b, rootDir);
                        }}
                        className="w-full"
                      >
                        {branches.map((b) => (
                          <option key={b} value={b}>
                            {b}
                          </option>
                        ))}
                      </select>
                    </div>
                    <div>
                      <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                        Root Directory
                      </label>
                      <input
                        type="text"
                        value={rootDir}
                        onChange={(e) => setRootDir(e.target.value)}
                        onBlur={() => inspectRepository(selectedRepo, branch, rootDir)}
                        placeholder="./ (repo root)"
                        className="nf-input w-full font-mono"
                      />
                    </div>
                    <div>
                      <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                        Framework Preset
                      </label>
                      <select
                        value={framework}
                        onChange={(e) => setFramework(e.target.value)}
                        className="w-full"
                      >
                        <option value="nextjs">Next.js</option>
                        <option value="vite">Vite SPA</option>
                        <option value="node">Node.js</option>
                        <option value="rust">Rust</option>
                        <option value="laravel">Laravel / PHP</option>
                        <option value="python">Python</option>
                        <option value="go">Go</option>
                        <option value="static">Static HTML</option>
                        <option value="docker">Dockerfile</option>
                      </select>
                    </div>
                  </div>

                  {/* Build Engine Selector */}
                  <div className="space-y-2">
                    <label className="block text-xs font-medium text-[var(--nf-soft)]">
                      Build Engine
                    </label>
                    <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                      <button
                        type="button"
                        onClick={() => setBuildEngine("local_buildkit")}
                        className={`text-left rounded-lg border p-3 transition-colors cursor-pointer ${
                          buildEngine === "local_buildkit"
                            ? "border-[var(--dd-teal)] bg-[var(--dd-teal)]/10"
                            : "border-[var(--dd-border)] bg-[var(--dd-surface-hover)] hover:border-[var(--dd-border-strong)]"
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-xs font-semibold text-[var(--dd-ink)]">
                            Fast Local BuildKit
                          </span>
                          <LedgerTag variant="teal">Default (~10s)</LedgerTag>
                        </div>
                        <p className="mt-1 text-[11px] text-[var(--dd-muted)] leading-relaxed">
                          Builds directly on host with persistent cache mounts. Zero repo commits, zero GHCR push/pull lag.
                        </p>
                      </button>

                      <button
                        type="button"
                        onClick={() => setBuildEngine("github_actions")}
                        className={`text-left rounded-lg border p-3 transition-colors cursor-pointer ${
                          buildEngine === "github_actions"
                            ? "border-[var(--dd-accent)] bg-[var(--dd-accent)]/10"
                            : "border-[var(--dd-border)] bg-[var(--dd-surface-hover)] hover:border-[var(--dd-border-strong)]"
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-xs font-semibold text-[var(--dd-ink)]">
                            GitHub Actions CI
                          </span>
                          <LedgerTag variant="slate">Remote Runner</LedgerTag>
                        </div>
                        <p className="mt-1 text-[11px] text-[var(--dd-muted)] leading-relaxed">
                          Offloads build to GitHub runners & GHCR. Best when host RAM is constrained.
                        </p>
                      </button>
                    </div>
                  </div>
                </div>
              ) : mode === "drop" ? (
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      Framework Preset
                    </label>
                    <select
                      value={framework}
                      onChange={(e) => setFramework(e.target.value)}
                      className="w-full"
                    >
                      <option value="nextjs">Next.js</option>
                      <option value="vite">Vite SPA</option>
                      <option value="node">Node.js</option>
                      <option value="rust">Rust</option>
                      <option value="laravel">Laravel</option>
                      <option value="php">PHP</option>
                      <option value="python">Python</option>
                      <option value="go">Go</option>
                      <option value="static">Static HTML</option>
                      <option value="docker">Dockerfile</option>
                    </select>
                  </div>
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      Subdirectory (Optional)
                    </label>
                    <input
                      type="text"
                      value={rootDir}
                      onChange={(e) => setRootDir(e.target.value)}
                      placeholder="./ (bundle root)"
                      className="nf-input w-full font-mono"
                    />
                  </div>
                </div>
              ) : (
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      Container Image Ref
                    </label>
                    <input
                      type="text"
                      value={imageRef}
                      onChange={(e) => setImageRef(e.target.value)}
                      placeholder="ghcr.io/owner/repo"
                      className="nf-input w-full font-mono"
                    />
                  </div>
                  <div>
                    <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                      Compose Mode
                    </label>
                    <select
                      value={composeMode}
                      onChange={(e) =>
                        setComposeMode(e.target.value as "simple_image" | "custom_compose")
                      }
                      className="w-full"
                    >
                      <option value="simple_image">Simple Image (Auto Traefik)</option>
                      <option value="custom_compose">Custom Compose YAML</option>
                    </select>
                  </div>
                </div>
              )}

              {composeMode === "custom_compose" && (
                <div>
                  <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                    Custom compose.yml
                  </label>
                  <textarea
                    rows={8}
                    value={customComposeYaml}
                    onChange={(e) => setCustomComposeYaml(e.target.value)}
                    className="nf-input w-full font-mono text-xs"
                  />
                </div>
              )}

              {/* Resource Limits */}
              <div className="pt-3 border-t border-[var(--nf-line)] grid grid-cols-1 sm:grid-cols-2 gap-4">
                <div>
                  <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                    Memory Limit (MB)
                  </label>
                  <input
                    type="number"
                    value={memLimitMb}
                    onChange={(e) => setMemLimitMb(e.target.value)}
                    placeholder="512"
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
                <div>
                  <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1.5">
                    CPU Cores Cap
                  </label>
                  <input
                    type="text"
                    value={cpuLimit}
                    onChange={(e) => setCpuLimit(e.target.value)}
                    placeholder="1.0"
                    className="nf-input w-full font-mono tabular-nums"
                  />
                </div>
              </div>

              {/* Automation toggles */}
              {mode !== "drop" && (
                <div className="pt-3 border-t border-[var(--nf-line)] space-y-2.5">
                  <label className="flex items-start gap-2.5 cursor-pointer text-xs">
                    <input
                      type="checkbox"
                      checked={autoDeploy}
                      onChange={(e) => setAutoDeploy(e.target.checked)}
                      className="mt-0.5"
                    />
                    <span>
                      <span className="font-semibold text-[var(--nf-ink)] block">
                        Auto-Deploy on Git Push
                      </span>
                      <span className="text-[var(--nf-muted)]">
                        {mode === "github"
                          ? buildEngine === "local_buildkit"
                            ? "Registers GitHub webhook (with 10s ETag fallback) and builds immediately on push."
                            : "Watch GitHub Actions runs on this branch and redeploy every push automatically."
                          : "Poll container registry manifest every 60s for new image digests."}
                      </span>
                    </span>
                  </label>

                  {mode === "github" && buildEngine === "github_actions" && (
                    <>
                      <label className="flex items-start gap-2.5 cursor-pointer text-xs">
                        <input
                          type="checkbox"
                          checked={wireGithub}
                          onChange={(e) => setWireGithub(e.target.checked)}
                          className="mt-0.5"
                        />
                        <span>
                          <span className="font-semibold text-[var(--nf-ink)] block">
                            Auto-wire .github/workflows/dockdeck.yml
                          </span>
                          <span className="text-[var(--nf-muted)]">
                            Commits the build & push workflow and syncs Build Args to GitHub Actions.
                          </span>
                        </span>
                      </label>
                      {!inspection?.has_dockerfile && (
                        <label className="flex items-start gap-2.5 cursor-pointer text-xs">
                          <input
                            type="checkbox"
                            checked={autoDockerfile}
                            onChange={(e) => setAutoDockerfile(e.target.checked)}
                            className="mt-0.5"
                          />
                          <span>
                            <span className="font-semibold text-[var(--nf-ink)] block">
                              Generate optimized {inspection?.framework_label ?? ""} Dockerfile
                            </span>
                            <span className="text-[var(--nf-muted)]">
                              No Dockerfile found in this directory—DockDeck will commit one for you.
                            </span>
                          </span>
                        </label>
                      )}
                    </>
                  )}
                </div>
              )}
            </Frame>

            {/* Inline Environment Variables */}
            <Frame className="p-5 space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h2 className="text-base font-semibold text-[var(--nf-ink)]">
                    Environment Variables
                  </h2>
                  <p className="text-xs text-[var(--nf-muted)]">
                    Encrypted at rest with AES-256-GCM. Mark VITE_* / NEXT_PUBLIC_* as Build Args.
                  </p>
                </div>
                <div className="flex gap-2">
                  <Button size="sm" onClick={() => setBulkEnvOpen((v) => !v)}>
                    Paste .env
                  </Button>
                  <Button
                    size="sm"
                    onClick={() =>
                      setEnvVars([...envVars, { key: "", value: "", is_build_arg: false }])
                    }
                  >
                    <Plus size={12} />
                    <span>Add Variable</span>
                  </Button>
                </div>
              </div>

              {bulkEnvOpen && (
                <div className="nf-card p-3 space-y-2.5">
                  <textarea
                    rows={5}
                    value={bulkEnvText}
                    onChange={(e) => setBulkEnvText(e.target.value)}
                    placeholder={"DATABASE_URL=postgres://...\nAPI_KEY=secret"}
                    className="nf-input w-full font-mono text-xs"
                  />
                  <div className="flex justify-end gap-2">
                    <Button size="sm" onClick={() => setBulkEnvOpen(false)}>
                      Cancel
                    </Button>
                    <Button variant="primary" size="sm" onClick={handleParseBulkEnv}>
                      <span>Import Keys</span>
                    </Button>
                  </div>
                </div>
              )}

              {envVars.length === 0 ? (
                <div className="nf-well p-3 text-xs text-[var(--nf-muted)]">
                  No environment variables added yet. You can add them now or after deployment.
                </div>
              ) : (
                <div className="space-y-2">
                  {envVars.map((ev, idx) => (
                    <div key={idx} className="grid grid-cols-1 sm:grid-cols-12 gap-2 items-center">
                      <input
                        type="text"
                        value={ev.key}
                        onChange={(e) => {
                          const next = [...envVars];
                          next[idx].key = e.target.value;
                          setEnvVars(next);
                        }}
                        placeholder="KEY"
                        className="nf-input sm:col-span-4 font-mono text-xs"
                      />
                      <input
                        type="text"
                        value={ev.value}
                        onChange={(e) => {
                          const next = [...envVars];
                          next[idx].value = e.target.value;
                          setEnvVars(next);
                        }}
                        placeholder="value"
                        className="nf-input sm:col-span-5 font-mono text-xs"
                      />
                      <label className="sm:col-span-2 flex items-center gap-1.5 text-[11px] font-mono text-[var(--nf-muted)] cursor-pointer">
                        <input
                          type="checkbox"
                          checked={ev.is_build_arg}
                          onChange={(e) => {
                            const next = [...envVars];
                            next[idx].is_build_arg = e.target.checked;
                            setEnvVars(next);
                          }}
                        />
                        <span>Build Arg</span>
                      </label>
                      <button
                        type="button"
                        onClick={() => setEnvVars(envVars.filter((_, i) => i !== idx))}
                        className="sm:col-span-1 p-1.5 text-[var(--nf-muted)] hover:text-[var(--nf-crimson)] cursor-pointer"
                        aria-label="Remove variable"
                      >
                        <Trash2 size={14} />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </Frame>
          </div>

          {/* Right Column: Sticky Subdomain Routes + Deploy Trigger */}
          <div className="lg:col-span-5 space-y-5 lg:sticky lg:top-20">
            <Frame className="p-5 space-y-4">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <h2 className="text-base font-semibold text-[var(--nf-ink)]">Domain Routes</h2>
                  <p className="text-xs text-[var(--nf-muted)]">
                    Leave subdomain blank to deploy on <span className="font-mono">{baseDomain}</span>, or add a prefix.
                  </p>
                </div>
                <Button
                  size="sm"
                  onClick={() =>
                    setRoutes([
                      ...routes,
                      { subdomain: "", container_service: "app", internal_port: 3000 },
                    ])
                  }
                >
                  <Plus size={12} />
                  <span>Route</span>
                </Button>
              </div>

              <div className="space-y-3">
                {routes.map((r, idx) => {
                  const sub = r.subdomain.trim().toLowerCase();
                  const isRoot = sub === "" || sub === "@";
                  const previewHost = isRoot ? baseDomain : `${sub}.${baseDomain}`;
                  return (
                    <div key={idx} className="nf-card p-3 space-y-2.5">
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          <span className="font-mono text-[11px] text-[var(--nf-accent)] truncate">
                            https://{previewHost}
                          </span>
                          {isRoot && <LedgerTag variant="cyan">Root Domain</LedgerTag>}
                        </div>
                        {routes.length > 1 && (
                          <button
                            type="button"
                            onClick={() => setRoutes(routes.filter((_, i) => i !== idx))}
                            className="text-[var(--nf-muted)] hover:text-[var(--nf-crimson)] cursor-pointer shrink-0"
                          >
                            <Trash2 size={13} />
                          </button>
                        )}
                      </div>
                      <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
                        <input
                          type="text"
                          value={r.subdomain}
                          onChange={(e) => {
                            const next = [...routes];
                            next[idx].subdomain = e.target.value.toLowerCase();
                            setRoutes(next);
                          }}
                          placeholder="blank = main domain"
                          className="nf-input font-mono text-xs"
                        />
                      <input
                        type="text"
                        value={r.container_service}
                        onChange={(e) => {
                          const next = [...routes];
                          next[idx].container_service = e.target.value;
                          setRoutes(next);
                        }}
                        placeholder="service"
                        className="nf-input font-mono text-xs"
                      />
                      <input
                        type="number"
                        value={r.internal_port}
                        onChange={(e) => {
                          const next = [...routes];
                          next[idx].internal_port = Number(e.target.value);
                          setRoutes(next);
                        }}
                        placeholder="port"
                        className="nf-input font-mono text-xs tabular-nums"
                      />
                    </div>
                  </div>
                  );
                })}
              </div>

              <div className="pt-3 border-t border-[var(--nf-line)] space-y-2.5">
                <Button
                  variant="primary"
                  disabled={!canDeploy || submitting}
                  onClick={handleDeploy}
                  className="w-full py-2.5"
                >
                  <UploadCloud size={15} />
                  <span>
                    {submitting
                      ? "Launching Deployment..."
                      : mode === "drop"
                        ? "Deploy Drop Now"
                        : "Deploy Project"}
                  </span>
                </Button>
                <p className="text-[11px] text-[var(--nf-faint)] text-center">
                  {mode === "drop"
                    ? "Uploads compressed bundle, builds with cached BuildKit & swaps traffic zero-downtime."
                    : mode === "github"
                      ? buildEngine === "local_buildkit"
                        ? "Fetches GitHub tarball, builds on-host with BuildKit cache & swaps zero-downtime."
                        : "Commits workflow if needed, watches GitHub Actions, pulls GHCR image & swaps container."
                      : "Pulls image, writes encrypted .env (0600), and starts Traefik container."}
                </p>
              </div>
            </Frame>
          </div>
        </div>
      )}
    </div>
  );
}
