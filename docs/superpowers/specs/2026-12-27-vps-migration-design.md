# Full-VPS Migration (`/migrate`) Design Spec

**Date:** 2026-12-27
**Status:** Draft (builder-check completed — ready for user approval)

## 1. Intent & Why

DockDeck operators often start on a spare laptop/homelab machine (e.g. a ThinkPad running Debian/Ubuntu, Docker Compose, Traefik v3, Cloudflare Tunnel, managed DBs, and Hermes Agent) and later purchase a fresh blank VPS. Manually migrating means tracking down `MASTER_KEY`, SQLite WAL files, `/srv/apps`, Docker named volumes, standalone containers, Traefik dynamic rules, `cloudflared` credentials, Hermes Agent, crontabs, and domain/DNS rewrites without corrupting databases or causing prolonged downtime.

This feature lets the operator open **`/migrate`** in DockDeck, enter the **brand-new VPS's IP, SSH port, username, and password** (plus optionally swap to a **new domain**, including domains bought on **Exabytes**), review the auto-discovered inventory, and run a **safe, automated, full-server cutover with automatic rollback on failure**.

## 2. Goals

1. **Zero pre-configuration on the target VPS:** Only requires a fresh Debian/Ubuntu VPS reachable over SSH with a root/sudo-capable password (or key). No pre-installed Docker, Tailscale, `cloudflared`, or DockDeck needed.
2. **True "everything" discovery & transfer:**
   - DockDeck core: `/srv/dockdeck/.env` (preserving `MASTER_KEY`), hot-consistent SQLite copy (`VACUUM INTO`), `/srv/dockdeck/traefik/` dynamic rules & IP bans, DockDeck binary, `homelab-panel.service`, `/usr/local/bin/dockdeck-doctor`, and `/usr/local/sbin/dockdeck-sysctl-helper` (+ sudoers).
   - All DockDeck-managed apps (`/srv/apps/`), managed databases, and **all Docker named volumes & host bind mounts**.
   - All **standalone / non-DockDeck Docker containers** (including **Traefik** and **`cloudflared`**) by capturing Compose project files when present or reconstructing run specs from `docker inspect`.
   - **Hermes Agent** (when detected under `~/.hermes/`, plus its venv/binary, gateway/webhook config, and systemd unit).
   - **Auto-detected host extras** (user & root crontabs, custom `/srv/*` and `/opt/*` directories outside DockDeck/system dirs, custom non-OS/non-hardware systemd units).
3. **Consistent cutover with automatic rollback:**
   - Cleanly stops old apps, databases, and `cloudflared` before streaming mutable volumes/DB files so there is zero corruption.
   - Only marks cutover complete after target health checks pass.
   - If any step fails before cutover succeeds, automatically restarts the old stack and leaves the old server serving traffic.
4. **Cloudflare Tunnel continuity:** Moves the existing `cloudflared` setup to the new VPS so existing domains switch instantaneously with **zero DNS changes**, preserving `CF-Connecting-IP` for the Traffic & DDoS Watcher.
5. **Existing or New Domain (including Exabytes):**
   - Defaults to **dual-host continuity** (keeping the old domain active alongside the new domain so zero downtime occurs while Exabytes nameservers propagate to Cloudflare), with an easy toggle in Step 1 to switch to **replace immediately** if preferred.
   - Rewrites `DEFAULT_BASE_DOMAIN`, encrypted `settings.base_domain` / `PUBLIC_URL`, and safe exact-match app URL env vars via a `MASTER_KEY`-aware DockDeck subcommand, plus updates Traefik/`cloudflared` host rules.
   - **Optionally** accepts a one-time, RAM-only **Cloudflare API token** to check/create the zone (returning the exact 2 Cloudflare nameservers to paste into Exabytes Client Area if pending), update Cloudflare Tunnel ingress rules, and create/update proxied DNS `CNAME` records automatically.
   - Includes a live **Re-check / Sync DNS** action on Step 4 (re-prompting for the RAM-only Cloudflare token inside a modal) so pending Exabytes domains can be synced effortlessly once nameservers go live.
6. **Zero secret persistence & custom UI modals:** Target SSH password, optional Cloudflare API token, and optional Tailscale auth key are strictly RAM-only for that run — never stored in SQLite, `.env`, logs, or CLI arguments. All confirmations and prompts in `/migrate` use styled in-page React modal dialogs (never browser `window.alert`, `window.confirm`, or `window.prompt`).
7. **Low-disk & sandbox safety:** Streams archives directly over encrypted SSH (`tar | gzip/zstd | ssh`) with no full intermediate tarball on the source disk, and runs via a detached transient root unit invoked through the allowlisted `dockdeck-sysctl-helper` so it escapes DockDeck's `ProtectHome=true`, `ProtectSystem=strict`, and `MemoryMax=256M` constraints.

## 3. Non-Goals

- Cloning the host OS kernel, bootloader, network interfaces, SSH host keys, or hardware-specific laptop units (e.g., ThinkPad battery thresholds, lid policy, backlight, fan control).
- Copying the old server's Tailscale node identity key (instead installs Tailscale fresh on the target and joins via optional one-time auth key or shows the login link at completion).
- Direct public port 80/443 Let's Encrypt ACME ingress mode (out of scope for v1 — ingress moves via Cloudflare Tunnel as chosen).
- Migrating to non-Debian/Ubuntu Linux distros or non-`x86_64` VPS architectures without explicit preflight failure messaging (arm64 flagged in preflight unless a matching binary exists).
- Ongoing two-way active-active replication / cluster sync after cutover.
- Storing saved VPS credentials for repeat runs.

## 4. Anti-Goals (Would Be a Failure Even If It Technically Works)

- Leaving the operator's **old server stopped and broken** when migration fails before cutover.
- Allowing **both** old and new `cloudflared` / databases / Telegram Hermes polling bots to stay running simultaneously after cutover (split-brain / duplicate alerts / corrupted DBs).
- Leaking the SSH password, `MASTER_KEY`, Cloudflare API token, or Tailscale auth key into `ps aux`, systemd journals, `migrate.log`, or SQLite.
- Exhausting the source ThinkPad's disk by staging gigabytes of `.tar.gz` archives locally before sending.
- OOM-killing DockDeck (`MemoryMax=256M`) or hitting `ProtectHome=true` while copying `/home/<user>/.hermes` or streaming Docker volumes.
- Automatically overwriting an already-populated VPS without an explicit preflight warning & user confirmation.

## 5. Architecture & Key Decisions

### 5.1 Execution Model: Detached Root Worker via `dockdeck-sysctl-helper`

Because `homelab-panel.service` runs as a non-root user with `ProtectHome=true`, `ProtectSystem=strict`, `MemoryMax=256M`, and `TasksMax=128`:
- Extend `deploy/dockdeck-sysctl-helper.sh` with tightly scoped migration subcommands:
  - `migrate-scan` — read-only discovery returning JSON inventory (DockDeck DB/env size, `/srv/apps`, Docker containers/volumes/networks/bind-mounts, `cloudflared`, Traefik, `~/.hermes`, crontabs, `/srv/*`, `/opt/*`, custom systemd units, excluded ThinkPad/hardware units, total estimated bytes).
  - `migrate-preflight` — reads target connection JSON **from stdin** (never CLI args), verifies SSH login, OS (Debian/Ubuntu), architecture, sudo/root privileges, free disk space (require `>= 1.5x` selected transfer bytes + 2 GB headroom), RAM, existing DockDeck/Docker conflicts, and outbound connectivity on target.
  - `migrate-start` — reads full migration job JSON (connection details, RAM-only secrets, selected inventory IDs, domain options) **from stdin**, writes non-secret job state to `/srv/dockdeck/migration/status.json`, creates a root-only `0700` runtime directory `/run/dockdeck-migrate/<job_id>/`, writes secrets to a `0600` tmpfs file (deleted immediately on helper exit / `trap EXIT` after bootstrap), and spawns a detached transient systemd unit (`systemd-run --unit=dockdeck-migrate-<id>`) executing `/usr/local/sbin/dockdeck-migrate-worker`.
  - `migrate-status` — prints `/srv/dockdeck/migration/status.json` plus bounded tail of `/srv/dockdeck/migration/migrate.log`.
  - `migrate-rollback` — manually triggers restoring/starting old services and clearing persisted source standby mode if a post-cutover operator chooses to revert to the paused old server (supports `--force` only after explicit modal confirmation when target status was `manual_intervention_required`).
  - `migrate-cancel` — requests cancellation (safe only before the cutover phase; if already stopped during snapshot/transfer, triggers automatic rollback to restart the old server unless target services were already started and fenced).
  - `migrate-sync-dns` — reads `{ new_domain, old_domain, dual_host, cloudflare_token, hostnames[] }` **from stdin** (RAM-only), checks Cloudflare zone status, returns pending Exabytes nameservers if not active yet, or merges/upserts tunnel ingress routes & proxied DNS `CNAME` records when active.
- The worker script is installed alongside `dockdeck-sysctl-helper` at `/usr/local/sbin/dockdeck-migrate-worker` (owned `root:root`, mode `0755`) by `deploy/install-sysctl-helper.sh` and `deploy/install.sh`.

### 5.1.1 Source Standby Mode (Preventing Split-Brain Watchers & Webhooks)

Keeping the source `homelab-panel.service` online lets the operator watch live progress and trigger rollback, **but** DockDeck runs autonomous background loops (`auto_deploy`, `actions_watcher`, `storage_watcher`, `traffic_watcher`, and deploy webhooks `/api/hooks/deploy/{slug}`). To prevent the old server from rebuilding/restarting containers or sending duplicate Telegram alerts:
- Introduce a lightweight persisted standby marker file (`/srv/dockdeck/migration/standby.flag`) checked by a shared helper `is_migration_standby(&AppConfig) -> bool`.
- Entering `stop_and_snapshot` writes `standby.flag`; `completed` keeps it active; clean `rollback` removes it.
- While `standby.flag` exists:
  - `auto_deploy`, `actions_watcher`, `storage_watcher`, and `traffic_watcher` skip ticks (no container restarts, no bans rewritten, no duplicate Hermes webhooks).
  - `/api/hooks/deploy/{slug}` returns `503 Service Unavailable` with a clear `"Server migrated to standby"` message.
  - Power-automation alerts check standby mode before emitting webhook alerts (keeping host safety shutdown intact if battery truly hits critical on a plugged-in ThinkPad).
  - The DockDeck UI shows a crisp persistent banner linking to `/migrate` so the operator always knows this server is paused in standby.

### 5.2 SSH Transport & Temporary Key Lifecycle

- **Zero new heavy Rust SSH dependencies** (preserves small static binary and Windows dev compilation).
- Worker uses standard host OpenSSH (`ssh`) plus a small inline Python 3 `pty` helper (standard on Debian/Ubuntu) solely to feed the one-time SSH password during initial key bootstrap — never passing the password in argv, env vars visible to others, or logs.
- **Bootstrap:** Generates a fresh temporary Ed25519 keypair in `/run/dockdeck-migrate/<job_id>/id_ed25519` (`0600`), installs its public key into the target user's `~/.ssh/authorized_keys` tagged with `# dockdeck-migrate-<job_id>`, and verifies passwordless key auth (and `sudo -n` if non-root user; if non-root sudo requires a password, keeps it in the `0600` tmpfs file and pipes to `sudo -S` only).
- **Host key handling:** Uses `StrictHostKeyChecking=accept-new` with an isolated `UserKnownHostsFile=/run/dockdeck-migrate/<job_id>/known_hosts` and records the target fingerprint in `status.json` for visibility.
- **Teardown (`trap EXIT`):** Removes the `# dockdeck-migrate-<job_id>` line from target `authorized_keys`, shreds/deletes `/run/dockdeck-migrate/<job_id>/` (keypair + tmpfs secrets), regardless of success, failure, or rollback.

### 5.3 Inventory Discovery Rules

`migrate-scan` produces categorized items with stable IDs, byte estimates, and `selected_by_default` flags:
1. **`dockdeck_core` (locked ON, always required):** `/srv/dockdeck/.env` (`MASTER_KEY`), `dockdeck.db` (snapshotted via `VACUUM INTO` at transfer time), `/srv/dockdeck/traefik/` (dynamic YAML, bans, middleware files), `/usr/local/bin/dockdeck`, `/etc/systemd/system/homelab-panel.service`, `/usr/local/bin/dockdeck-doctor`, `/usr/local/sbin/dockdeck-sysctl-helper`, `/usr/local/sbin/dockdeck-migrate-worker`, `/etc/sudoers.d/dockdeck-sysctl`.
2. **`dockdeck_apps` (ON by default):** `/srv/apps/` (all compose stacks, `.env` files, bind-mounted app data, `.docker/`).
3. **`docker_volumes` (ON by default):** Every non-anonymous Docker named volume (plus any anonymous volume mounted by a selected container), with size & attached container list. Managed database volumes are tagged explicitly.
4. **`standalone_containers` (ON by default):** Every Docker container not owned by a DockDeck app slug — prominently highlighting `traefik` and `cloudflared`. Captures:
   - Compose working dir / config files (`com.docker.compose.project.working_dir`, `com.docker.compose.project.config_files`) when deployed via Compose.
   - Full `docker inspect` metadata fallback (image, env, ports, mounts/binds, networks, restart policy, labels, entrypoint/cmd, user) for pure `docker run` containers.
   - Extra host bind-mount paths outside `/srv/apps` (deduplicated & size-estimated).
5. **`hermes_agent` (auto-detected, ON by default if present):** Detects `/home/<user>/.hermes/` (and `/root/.hermes/`), Hermes systemd system or user service units, and webhook config. Ensures `~/.hermes/.env` & `config.yaml` transfer cleanly with matching ownership.
6. **`host_extras` (auto-detected, selectable checkboxes):**
   - Non-empty user crontabs (`/var/spool/cron/crontabs/*`) and custom `/etc/cron.d/*` entries.
   - Custom directories under `/srv/*` (excluding `/srv/dockdeck`, `/srv/apps`) and `/opt/*` (excluding `/opt/containerd`).
   - Custom systemd `.service`/`.timer` units under `/etc/systemd/system/` (excluding distro defaults, `homelab-panel.service`, `dockdeck-battery-thresholds.service`, and any unit referencing `dockdeck-sysctl-helper` laptop hardware actions).
7. **`excluded_auto` (read-only informational list):** ThinkPad/laptop-only units (`dockdeck-battery-thresholds.service`, lid/backlight configs), OS kernel/network configs, SSH host keys, and Tailscale node state key (`/var/lib/tailscale`).

### 5.4 Step-by-Step Cutover Pipeline & Rollback State Machine

Stages streamed into `/srv/dockdeck/migration/status.json` (`stages[]` with `pending | running | done | failed | skipped`):

1. **`bootstrap_ssh`** — Generate temp Ed25519 key, install on target, verify SSH & root/sudo, verify `apt-get`/Debian/Ubuntu/disk/RAM.
2. **`install_base`** — On target (while old server is **still 100% live!**): create target DockDeck Linux user (matching source username, adding to `docker` and `systemd-journal` groups), install Docker Engine + Compose v2 (`curl -fsSL https://get.docker.com | sh` if missing), `cloudflared` (if source uses it and not containerized), `tailscale` (if not installed), base packages (`curl`, `tar`, `gzip`, `zstd`, `sqlite3`, `jq`, `rsync`, `ca-certificates`), create Docker `proxy` network (plus any extra user-defined Docker bridge networks found on source).
3. **`preseed_images`** — Prepare **all** container images on the target **before stopping the old server** (cuts real downtime down to seconds/minutes!):
   - Pull registry-hosted images (`docker pull`) on target.
   - Detect **local-only images** (including `dockdeck/<slug>:*` built via `local_buildkit` / drop-upload projects, and any standalone container image not pullable from a registry) and stream them directly via `docker save <images> | (zstd -T0 || gzip -1) | ssh ... '...| docker load'`. Include local-only image sizes in `migrate-scan` and preflight disk headroom calculations (`>= 1.5x` total transfer bytes + 2 GB).
4. **`stop_and_snapshot`** — *Point of downtime begins.*
   - Write `/srv/dockdeck/migration/standby.flag` so source watchers/auto-deploy/webhooks pause immediately.
   - Record exact list of currently running containers, `homelab-panel.service` state, Hermes service state, and host `cloudflared` service state in `/srv/dockdeck/migration/rollback-state.json`.
   - Stop `cloudflared` (container or systemd) first so no new writes arrive.
   - Stop Hermes Agent so it doesn't poll Telegram simultaneously with the target.
   - Stop DockDeck-managed app containers, standalone containers (excluding stopped-only), and managed databases cleanly (`docker stop -t 30`).
   - Run `sqlite3 /srv/dockdeck/dockdeck.db "VACUUM INTO '/run/dockdeck-migrate/<job_id>/dockdeck-snapshot.db'"` and verify `PRAGMA integrity_check == ok`.
   - Leave source container restart policies untouched until cutover passes so rollback restores cleanly.
5. **`stream_transfer`** — Stream directly from source to target over the temp Ed25519 SSH connection (`tar --numeric-owner -cf - ... | (zstd -T0 || gzip -1) | ssh ... '...| tar --numeric-owner -xpf - -C /'`):
   - DockDeck core files + verified `dockdeck-snapshot.db` (placed as `/srv/dockdeck/dockdeck.db`) + `.env` (preserving `MASTER_KEY`, updating `BIND_ADDR`/`PANEL_TAILSCALE_URL` for target, keeping port `9000`).
   - `/srv/apps/` and extra bind-mount directories.
   - Docker named volumes (recreated with original names & labels, streamed directly into their mountpoints on target).
   - Standalone Compose files (and reconstructed `docker-compose.yml` for pure `docker run` containers under `/srv/dockdeck/migrated-standalone/`).
   - Hermes Agent (`~/.hermes/`, service unit, ownership preserved for target user).
   - Selected crontabs, `/srv/*`, `/opt/*`, custom systemd units.
6. **`apply_domain_and_tailscale`** —
   - **If keeping existing domain:** Verify `DEFAULT_BASE_DOMAIN`, `settings.base_domain`, and tunnel config unchanged.
   - **If switching to a new domain (including Exabytes):**
     - Supports `dual_host: true` (**default** — keeps old domain routes active alongside the new domain so there is zero downtime while Exabytes nameservers propagate) or `dual_host: false` (replaces old domain immediately).
     - Update `DEFAULT_BASE_DOMAIN` (and `PUBLIC_URL` when it matches the old domain) in target `/srv/dockdeck/.env`.
     - Invoke a small DockDeck CLI subcommand on the target (or staged snapshot before start), `dockdeck migrate-rewrite-domain --db ... --old ... --new ... [--dual-host]`, which loads `MASTER_KEY` from `/srv/dockdeck/.env` to cleanly decrypt & re-encrypt:
       - `settings.value_encrypted` keys `base_domain` and `public_url` (when present & matching old domain).
       - `projects.custom_compose_yaml` Traefik `Host(...)` rules (merging ``Host(`new`) || Host(`old`)`` in dual-host mode, or replacing in replace mode).
       - Exact-URL / exact-host matches in `env_vars.value_encrypted` **only** when the operator opts in to "Rewrite app URL env vars" (default ON, strictly skipping secret-like keys matching `*_KEY`, `*_SECRET`, `*_TOKEN`, `*_PASSWORD`, `*_HASH`, `DATABASE_URL`, `REDIS_URL`, and recording changed key names — never values — in `status.json`).
     - Update target `/srv/apps/*/compose.yml`, Traefik dynamic YAML files, and local `cloudflared` ingress rules (preserving old hostnames alongside new ones when `dual_host: true`).
     - Record every rewritten host mapping (`old.example.com` → `new.my`) in `status.json` for the Step 4 checklist.
     - **If a one-time Cloudflare API token was supplied:**
       - Call Cloudflare v4 API to locate the zone for `new_domain` (or create it if missing and token has Zone:Edit permission).
       - If zone status is `pending` (typical for a brand-new Exabytes domain not yet pointed to Cloudflare): capture the assigned `name_servers` (2 nameservers) and save them in `status.json` with an **Exabytes Setup Required** status — do **not** fail the VPS cutover!
       - If zone is `active` and tunnel ID is detectable: merge tunnel ingress rules (preserving old hostnames if `dual_host: true`) and upsert proxied `CNAME` records (`<tunnel_id>.cfargotunnel.com`) for each migrated hostname.
   - **Tailscale:** If a one-time Tailscale auth key was provided, run `tailscale up --authkey=... --ssh=false` and capture the new Tailscale IPv4 to update target `BIND_ADDR` / `PANEL_TAILSCALE_URL`. Otherwise bind target DockDeck temporarily to `127.0.0.1:9000` (plus leave instructions + run `tailscale up` hint) so the panel is never accidentally exposed publicly on `0.0.0.0:9000`.
7. **`start_and_verify`** —
   - On target: recreate & start systemd units (`homelab-panel.service`, Hermes if enabled), start Docker stacks in order (networks → databases → Traefik → apps & standalone containers → `cloudflared`).
   - Run automated health checks on target:
     - `http://127.0.0.1:9000/api/v1/health` (or target Tailscale IP) returns `{"ok":true}`.
     - Every previously-running database container is `running` (and healthy if it defines a Docker healthcheck).
     - Every previously-running app/standalone container is `running`.
     - `cloudflared` is `running` and connected.
     - If Hermes was enabled, verify its systemd unit is `active`.
   - **Rollback & Safe-Fence Policy:**
     - If target failed **before** any target app/`cloudflared`/Hermes service was started (e.g., bootstrap/transfer/preseed failure): automatically roll back source, clear `standby.flag`, and restart old services.
     - If target health check failed **and SSH is reachable** so the worker successfully stops target `cloudflared`, Hermes, DBs, and apps (verified stopped): automatically roll back source, clear `standby.flag`, and restart old services (`status: "rolled_back"`).
     - If SSH to target drops/times out **after** target services started (cannot confirm target stopped): **safe fence** — do **not** blindly restart the source (prevents split-brain DBs/bots/tunnels). Mark `status: "manual_intervention_required"`, show exact diagnostics, and offer a confirmation modal allowing the operator to either retry verification or force-restart the old server after confirming the new VPS is offline.
8. **`finalize_cutover`** —
   - Only after target passes health checks:
     - Save target success metadata (new Tailscale IP or login link, migrated hostname list, Exabytes/Cloudflare nameserver or DNS status, skipped ThinkPad units, original rollback snapshot info) in `status.json`.
     - On source: update previously-running Docker containers to `--restart=no`, disable auto-start on source Hermes/`cloudflared` (never deleting any files or volumes on source so it remains a safe cold backup!), mark `status: "completed"`.
     - Clean up temp Ed25519 key from target `authorized_keys` and wipe `/run/dockdeck-migrate/<job_id>/` on source.

### 5.5 Reconnecting & Viewing Final Status During/After Cutover

- Source DockDeck's web UI **does not stop** during migration — `homelab-panel.service` stays running on the source (read-only snapshot via `VACUUM INTO` does not require stopping DockDeck itself!) so the operator watches the live Step 3 progress bar, log stream, and Step 4 completion summary right in their open browser tab!
- Step 4 displays:
  - Target DockDeck URL (Tailscale IP `:9000` if joined, or SSH port-forward + `sudo tailscale up` command if no auth key was supplied).
  - Exact Exabytes → Cloudflare status card:
    - If automated via Cloudflare token & active: green verification badges for every hostname CNAME + tunnel route.
    - If pending nameservers on Exabytes: the exact **2 Cloudflare nameservers** with copy buttons + step-by-step Exabytes Client Area reminder + a **Re-check / Sync DNS** note.
    - If no Cloudflare token was supplied: copy-paste table of every migrated hostname (`app.newdomain.my` → `http://traefik:80` / CNAME `<tunnel-id>.cfargotunnel.com`).
  - Manual **"Rollback to This Server"** button in case the operator ever wants to power the old server back up as primary (warns clearly to stop the new VPS first to avoid split-brain).

### 5.6 Backend API & Frontend UI

#### Rust Backend
- **New service:** `src/services/migration.rs` (wraps `dockdeck-sysctl-helper` migration subcommands, validates IP/hostname/port/username/domain/token inputs strictly against injection, handles optional Cloudflare zone lookup helper if checking DNS outside worker).
- **New routes:** `src/routes/migration.rs` registered in `src/routes/mod.rs`:
  - `GET /api/v1/migration/scan` — returns discovered inventory + current migration status (also detects whether helper supports `migrate-*` subcommands).
  - `POST /api/v1/migration/preflight` — validates SSH connectivity & target specs using RAM-only credentials.
  - `POST /api/v1/migration/start` — validates payload & starts detached root migration job.
  - `GET /api/v1/migration/status` — live progress JSON + bounded log tail (polled every 1.5s while running).
  - `POST /api/v1/migration/cancel` — requests safe cancel (triggers rollback if already past `stop_and_snapshot`).
  - `POST /api/v1/migration/rollback` — triggers manual restore/restart of paused source services and clears `standby.flag` (accepts `{ force: bool }` for `manual_intervention_required` after modal confirmation).
  - `POST /api/v1/migration/sync-dns` — accepts RAM-only Cloudflare API token + domain mode to re-check pending Exabytes nameservers and sync tunnel routes + proxied `CNAME` records live from Step 4.
- **CLI subcommand on DockDeck binary:** `dockdeck migrate-rewrite-domain` (runs offline using `MASTER_KEY` from `.env` so encrypted `settings.value_encrypted` and safe `env_vars.value_encrypted` values are decrypted/re-encrypted cleanly without leaving SQLite inconsistent).
- **No database migration required** for v1! Live state lives in `/srv/dockdeck/migration/status.json` and standby state in `/srv/dockdeck/migration/standby.flag` (survives restarts, zero DB lock contention during `VACUUM INTO`). Optional summary events are logged to DockDeck's existing activity log when `scan` / `start` / `complete` / `rollback` occurs (never logging secrets).

#### Frontend UI (Option A — Dedicated `/migrate` 4-Step Wizard)
- Add **`VPS Migration`** sidebar item in `web/src/components/AppShell.tsx` under the System/Operations group, routing to `/migrate` (`web/src/pages/MigratePage.tsx`), plus a persistent standby notice banner when `standby.flag` is active.
- **Zero native browser popups (`window.alert` / `window.confirm` / `window.prompt`):** Ship a clean in-page confirmation & token-prompt modal component (`MigrationModal`) styled with DockDeck's Warm Graphite / Warm Stone 3-tier surfaces, keyboard Escape handling, backdrop dismiss, and semantic action button colors.
- Follows `.agents/rules/design-golden-rules.md` (3-tier Warm Graphite Dark / Warm Stone Light surface ladder, crisp single-row header, sharp architectural left-bar ledger tags, flex icon-input wrappers, tabular numerals, responsive 375px mobile layout):
  - **Step 1 — Target & Domain:** IP/host, SSH port (`22`), username (`root`), password (masked, labeled `RAM-ONLY SECRET`), segmented toggle `Keep <current_domain>` vs `New domain (Exabytes / Cloudflare)`, easy domain-cutover toggle (`Keep old domain active alongside new one` [default] vs `Replace old domain immediately`), toggle for `Rewrite matching app URL env vars` (default ON, skips secret-named keys), optional one-time Cloudflare API token, optional one-time Tailscale auth key.
  - **Step 2 — Scan & Preflight:** Target readiness badges (OS, arch, CPU/RAM, free disk vs required bytes incl. local-only `dockdeck/*` images, Docker/existing DockDeck conflict warning) + checkbox inventory groups with size estimates + read-only excluded ThinkPad hardware list + **Start Migration** button opening a crisp **in-page confirmation modal** summarizing downtime & target IP before running.
  - **Step 3 — Live Cutover Pipeline:** 8-stage progress tracker (`pending / running / done / failed / skipped`), live tabular elapsed timer, streaming log tail, safe Cancel button (opening confirmation modal when past downtime point), and `manual_intervention_required` safe-fence warning card with Force Rollback modal.
  - **Step 4 — Finish & Exabytes/DNS:** New DockDeck URL / Tailscale join instructions, Exabytes nameserver card (when pending) with **Re-check / Sync DNS** modal button (prompts for RAM-only Cloudflare token), copy-paste Cloudflare hostname checklist, container health verification summary, and **Rollback to This Server** button (guarded by confirmation modal).
- If a migration is already running or completed when the user refreshes `/migrate`, auto-hydrate straight into Step 3 or Step 4 from `/api/v1/migration/status`!

## 6. Security & Error-Handling Constraints

- **Strict input validation** in Rust before invoking helper: IP/hostname regex (reject leading `-`, whitespace, shell metacharacters), port `1..=65535`, Unix username regex, domain regex, base64/JSON passed strictly via stdin.
- **No secrets in argv/logs/DB:** SSH password, sudo password, Cloudflare API token, and Tailscale auth key travel exclusively via HTTP body → helper stdin → `0600` tmpfs file under `/run/dockdeck-migrate/<job_id>/` (deleted via `trap EXIT`). Redact token/key/password patterns in `migrate.log`.
- **Same-origin / Auth gate:** All `/api/v1/migration/*` endpoints sit behind DockDeck's existing operator auth middleware (when enabled) and reject unauthenticated requests.
- **Single-flight lock:** Only one migration job can run at a time (flock on `/run/dockdeck-migrate/lock`), returning `409 Conflict` if already active.
- **No `rm -rf` on source:** Source server data, volumes, and `dockdeck.db` are **never** deleted during migration or cutover — only stopped and set to `--restart=no` so rollback remains possible.

## 7. Calls Made by Us (Please Review)

- **Detached root worker via `dockdeck-sysctl-helper` + `systemd-run`** instead of running SSH/tar inside DockDeck's Rust process (avoids `ProtectHome=true`, `MemoryMax=256M`, and heavy Rust SSH dependencies).
- **Keeping source `homelab-panel.service` running** during snapshot & cutover (`VACUUM INTO` hot SQLite backup) so the operator can watch progress live in their browser tab without disconnecting.
- **Installing Tailscale fresh** on the target (instead of copying `/var/lib/tailscale`) to avoid duplicate-node conflicts; optional one-time auth key or printed login command at the end.
- **Pre-pulling Docker images** on the target *before* stopping the old server to minimize real downtime.
- **Binding target DockDeck to `127.0.0.1:9000`** when no Tailscale auth key is supplied (never exposing DockDeck unencrypted on public `0.0.0.0:9000`).
- **Disabling `--restart=always` on source containers only after target health checks pass**, while leaving all source files and volumes intact as a cold backup.
- **No new SQLite schema migration** in v1 — live migration state is stored in `/srv/dockdeck/migration/status.json` and standby state in `/srv/dockdeck/migration/standby.flag`.
- **Safe fence on unreachable target (`manual_intervention_required`):** When SSH drops after target services started, the worker never blindly restarts the source (preventing split-brain DBs/bots/tunnels), and instead requires explicit operator confirmation via an in-page modal.
- **Persisted source standby mode (`standby.flag`):** Pauses `auto_deploy`, `actions_watcher`, `storage_watcher`, `traffic_watcher`, and deploy webhooks on the source server while cutover is active or completed, cleared cleanly on rollback.
- **Dual-host domain cutover default:** Keeps the old domain active alongside the new domain during Exabytes → Cloudflare nameserver propagation, with a 1-click toggle in Step 1 to replace immediately if preferred.
- **Offline `dockdeck migrate-rewrite-domain` CLI subcommand:** Safely decrypts/re-encrypts `settings.base_domain` / `public_url` and opt-in non-secret app URL `env_vars` using `MASTER_KEY` without corrupting secrets.
- **Local-only Docker image streaming (`docker save | zstd | ssh docker load`):** Handles `dockdeck/<slug>:*` (`local_buildkit` / drop-upload) images during `preseed_images` before downtime begins.
- **Live Step 4 `POST /api/v1/migration/sync-dns` endpoint:** Re-prompts for the RAM-only Cloudflare token inside a modal so pending Exabytes domains can be synced right after nameservers propagate.
- **Styled in-page confirmation modals everywhere:** Never uses native `window.alert`, `window.confirm`, or `window.prompt`.
- **Exabytes domain handling** uses Cloudflare's DNS/Tunnel model: detects pending zones and surfaces the 2 exact Cloudflare nameservers to set in Exabytes Client Area without blocking VPS cutover.

## 8. What's Left to the Builder (Implementation Plan)

- Exact shell implementation of `deploy/dockdeck-migrate-worker.sh` (including `docker inspect` → `docker-compose.yml` reconstruction for pure `docker run` containers and `zstd`/`gzip` fallback detection).
- Exact Python 3 `pty` helper for one-time SSH password bootstrap (supporting OpenSSH 7.x–9.x).
- Cloudflare API client calls (zone lookup/create, tunnel ingress merge/update, proxied CNAME upsert) — cleanly separated into helper or Python module so errors are legible and never block cutover on pending Exabytes NS propagation.
- Exact domain-rewrite matching rules (avoid corrupting unrelated strings, binary blobs, or passwords — rewrite only exact domain/subdomain boundary matches inside config keys, Traefik labels, `cloudflared` ingress, and `DEFAULT_BASE_DOMAIN`).
- Comprehensive Rust unit tests (input validation, inventory parsing, status deserialization, domain rewrite logic, error/conflict states) + shell syntax checks (`bash -n`) + frontend `npm run build` and UI polish.
