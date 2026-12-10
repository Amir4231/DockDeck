import { useCallback, useEffect, useState } from "react";
import { Check, GitBranch, KeyRound, Shield, Unlink, Wrench } from "lucide-react";
import { apiFetch, SettingsResponse } from "../lib/api";
import { Button, CopyChip, Frame, LedgerTag, useToast } from "../components/InkPrimitives";

interface PreflightItem {
  label: string;
  ok: boolean;
  status_label: string;
}

export function SettingsPage({ onRefreshShell }: { onRefreshShell: () => void }) {
  const { pushToast } = useToast();
  const [data, setData] = useState<SettingsResponse | null>(null);
  const [preflight, setPreflight] = useState<PreflightItem[]>([]);
  const [saving, setSaving] = useState(false);

  // Settings fields
  const [baseDomain, setBaseDomain] = useState("");
  const [registryHost, setRegistryHost] = useState("ghcr.io");
  const [ghcrUsername, setGhcrUsername] = useState("");
  const [ghcrToken, setGhcrToken] = useState("");
  const [proxyNetwork, setProxyNetwork] = useState("proxy");
  const [traefikEntrypoint, setTraefikEntrypoint] = useState("web");
  const [panelUrl, setPanelUrl] = useState("");
  const [nodeName, setNodeName] = useState("");
  const [oauthClientId, setOauthClientId] = useState("");
  const [oauthClientSecret, setOauthClientSecret] = useState("");

  // Quick PAT
  const [ghPat, setGhPat] = useState("");

  // Auth Gate
  const [authEnabled, setAuthEnabled] = useState(false);
  const [authUsername, setAuthUsername] = useState("admin");
  const [authPassword, setAuthPassword] = useState("");

  const load = useCallback(async () => {
    try {
      const [res, pf] = await Promise.all([
        apiFetch<SettingsResponse>("/api/v1/settings"),
        apiFetch<PreflightItem[]>("/api/v1/settings/preflight", { method: "POST" }),
      ]);
      setData(res);
      setPreflight(pf);
      const s = res.settings;
      setBaseDomain(s.base_domain);
      setRegistryHost(s.registry_host);
      setGhcrUsername(s.ghcr_username);
      setProxyNetwork(s.proxy_network);
      setTraefikEntrypoint(s.traefik_entrypoint);
      setPanelUrl(s.panel_tailscale_url);
      setNodeName(s.node_display_name);
      setOauthClientId(s.github_oauth_client_id);
      setAuthEnabled(s.auth_enabled);
      setAuthUsername(s.auth_username || "admin");
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to load settings", "error");
    }
  }, [pushToast]);

  useEffect(() => {
    load();
  }, [load]);

  const handleSave = async () => {
    setSaving(true);
    try {
      await apiFetch("/api/v1/settings", {
        method: "PUT",
        body: JSON.stringify({
          base_domain: baseDomain,
          registry_host: registryHost,
          ghcr_username: ghcrUsername,
          ghcr_token: ghcrToken,
          clear_ghcr_token: false,
          proxy_network: proxyNetwork,
          traefik_entrypoint: traefikEntrypoint,
          panel_tailscale_url: panelUrl,
          node_display_name: nodeName,
          github_oauth_client_id: oauthClientId,
          github_oauth_client_secret: oauthClientSecret,
        }),
      });
      setGhcrToken("");
      setOauthClientSecret("");
      pushToast("Settings saved");
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to save settings", "error");
    } finally {
      setSaving(false);
    }
  };

  const handleConnectGitHubPat = async () => {
    if (!ghPat.trim()) return;
    try {
      await apiFetch("/api/v1/github/connect-token", {
        method: "POST",
        body: JSON.stringify({ token: ghPat.trim() }),
      });
      setGhPat("");
      pushToast("GitHub connected");
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "GitHub token failed", "error");
    }
  };

  const handleDisconnectGitHub = async () => {
    try {
      await apiFetch("/api/v1/github/disconnect", { method: "POST" });
      pushToast("Disconnected GitHub");
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Disconnect failed", "error");
    }
  };

  const handleTestRegistry = async () => {
    try {
      const res = await apiFetch<{ ok: boolean; message: string }>(
        "/api/v1/settings/test-registry",
        { method: "POST" }
      );
      pushToast(res.message, res.ok ? "success" : "error");
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Registry test failed", "error");
    }
  };

  const handleCreateNetwork = async () => {
    try {
      const res = await apiFetch<{ message: string }>("/api/v1/settings/create-network", {
        method: "POST",
      });
      pushToast(res.message);
      await load();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Network creation failed", "error");
    }
  };

  const handleSaveAuth = async () => {
    try {
      await apiFetch("/api/v1/auth/config", {
        method: "POST",
        body: JSON.stringify({
          auth_enabled: authEnabled,
          username: authUsername,
          password: authPassword,
        }),
      });
      setAuthPassword("");
      pushToast(`Login Gate ${authEnabled ? "enabled" : "disabled"}`);
      await load();
      onRefreshShell();
    } catch (e: unknown) {
      pushToast(e instanceof Error ? e.message : "Failed to update auth config", "error");
    }
  };

  if (!data) return <div className="h-56 nf-paper animate-pulse" />;

  return (
    <div className="space-y-6">
      {/* Infrastructure Preflight */}
      <Frame topAccent="navy" className="p-4 sm:p-5 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-sm font-semibold text-[var(--nf-ink)]">
            <Wrench size={15} className="text-[var(--nf-accent)]" />
            <span>Infrastructure Preflight</span>
          </div>
          {!data.network_exists && (
            <Button size="sm" variant="primary" onClick={handleCreateNetwork}>
              Create '{proxyNetwork}' Network
            </Button>
          )}
        </div>
        <div className="grid gap-2 sm:grid-cols-2">
          {preflight.map((p) => (
            <div
              key={p.label}
              className="nf-card p-3 flex flex-wrap sm:flex-nowrap items-center justify-between gap-2 min-w-0"
            >
              <span className="font-mono text-xs text-[var(--nf-soft)] min-w-0 break-all sm:truncate">
                {p.label}
              </span>
              <LedgerTag variant={p.ok ? "emerald" : "crimson"} dot className="shrink-0">
                {p.status_label}
              </LedgerTag>
            </div>
          ))}
        </div>
      </Frame>

      {/* GitHub Integration & OAuth */}
      <Frame className="p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-base font-semibold text-[var(--nf-ink)]">
            <GitBranch size={16} className="text-[var(--nf-accent)]" />
            <span>GitHub Integration</span>
          </div>
          {data.settings.github_connected ? (
            <div className="flex items-center gap-2">
              <LedgerTag variant="emerald" dot>
                Connected as @{data.settings.github_username}
              </LedgerTag>
              <Button size="sm" variant="danger" onClick={handleDisconnectGitHub}>
                <Unlink size={12} />
                <span>Disconnect</span>
              </Button>
            </div>
          ) : (
            <LedgerTag variant="slate">Not connected</LedgerTag>
          )}
        </div>

        <div className="flex flex-col sm:flex-row gap-2">
          <input
            type="password"
            value={ghPat}
            onChange={(e) => setGhPat(e.target.value)}
            placeholder="Paste GitHub PAT (repo, workflow, read:packages, write:packages)"
            className="nf-input flex-1 font-mono"
          />
          <Button variant="primary" disabled={!ghPat.trim()} onClick={handleConnectGitHubPat}>
            <KeyRound size={13} />
            <span>Connect via Token</span>
          </Button>
        </div>

        <div className="pt-3 border-t border-[var(--nf-line)] space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-semibold text-[var(--nf-soft)]">
              Optional GitHub OAuth App (1-Click Sign-In)
            </span>
            <CopyChip value={data.settings.github_oauth_callback_url} label="Copy Callback URL" />
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <input
              type="text"
              value={oauthClientId}
              onChange={(e) => setOauthClientId(e.target.value)}
              placeholder="OAuth Client ID"
              className="nf-input font-mono"
            />
            <input
              type="password"
              value={oauthClientSecret}
              onChange={(e) => setOauthClientSecret(e.target.value)}
              placeholder="OAuth Client Secret (leave blank to keep)"
              className="nf-input font-mono"
            />
          </div>
        </div>
      </Frame>

      {/* Domain, Traefik & Registry */}
      <Frame className="p-5 space-y-4">
        <h2 className="text-base font-semibold text-[var(--nf-ink)]">
          Domain, Traefik & Registry
        </h2>
        <div className="grid gap-4 sm:grid-cols-2">
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Wildcard Base Domain
            </label>
            <input
              type="text"
              value={baseDomain}
              onChange={(e) => setBaseDomain(e.target.value)}
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Node Display Name (Detected: {data.detected_model})
            </label>
            <input
              type="text"
              value={nodeName}
              onChange={(e) => setNodeName(e.target.value)}
              placeholder="ThinkPad L490 Homelab"
              className="nf-input w-full"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Traefik External Network
            </label>
            <input
              type="text"
              value={proxyNetwork}
              onChange={(e) => setProxyNetwork(e.target.value)}
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Traefik Entrypoint
            </label>
            <input
              type="text"
              value={traefikEntrypoint}
              onChange={(e) => setTraefikEntrypoint(e.target.value)}
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Panel URL
            </label>
            <input
              type="text"
              value={panelUrl}
              onChange={(e) => setPanelUrl(e.target.value)}
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Container Registry Host
            </label>
            <input
              type="text"
              value={registryHost}
              onChange={(e) => setRegistryHost(e.target.value)}
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Registry Username
            </label>
            <input
              type="text"
              value={ghcrUsername}
              onChange={(e) => setGhcrUsername(e.target.value)}
              className="nf-input w-full font-mono"
            />
          </div>
          <div>
            <label className="block text-xs font-medium text-[var(--nf-soft)] mb-1">
              Registry Token ({data.settings.ghcr_token_set ? "Stored" : "Not set"})
            </label>
            <input
              type="password"
              value={ghcrToken}
              onChange={(e) => setGhcrToken(e.target.value)}
              placeholder="Leave blank to keep existing token"
              className="nf-input w-full font-mono"
            />
          </div>
        </div>
        <div className="flex flex-wrap justify-between gap-2 pt-2 border-t border-[var(--nf-line)]">
          <Button onClick={handleTestRegistry}>Test Registry Login</Button>
          <Button variant="primary" disabled={saving} onClick={handleSave}>
            <Check size={14} />
            <span>{saving ? "Saving..." : "Save Settings"}</span>
          </Button>
        </div>
      </Frame>

      {/* Optional Login Gate */}
      <Frame className="p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-base font-semibold text-[var(--nf-ink)] min-w-0">
            <Shield size={16} className="text-[var(--nf-accent)] shrink-0" />
            <span>Panel Access Lock (Opt-in Authentication)</span>
          </div>
          <LedgerTag variant={authEnabled ? "emerald" : "slate"} dot>
            {authEnabled ? "Protected" : "Tailscale Open"}
          </LedgerTag>
        </div>
        <p className="text-xs text-[var(--nf-muted)]">
          Disabled by default when bound to a private Tailscale IP. Enable scrypt session authentication
          with IP rate limiting if exposing DockDeck over a domain or shared network.
        </p>
        <div className="grid gap-3 sm:grid-cols-3 items-center">
          <label className="flex items-center gap-2 text-xs font-medium text-[var(--nf-ink)] cursor-pointer">
            <input
              type="checkbox"
              checked={authEnabled}
              onChange={(e) => setAuthEnabled(e.target.checked)}
            />
            <span>Require Sign-In</span>
          </label>
          <input
            type="text"
            value={authUsername}
            onChange={(e) => setAuthUsername(e.target.value)}
            placeholder="Username"
            className="nf-input font-mono"
          />
          <input
            type="password"
            value={authPassword}
            onChange={(e) => setAuthPassword(e.target.value)}
            placeholder="New password (min 8 chars)"
            className="nf-input font-mono"
          />
        </div>
        <div className="flex justify-end">
          <Button variant="primary" onClick={handleSaveAuth}>
            Update Access Gate
          </Button>
        </div>
      </Frame>
    </div>
  );
}
