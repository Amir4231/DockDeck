# Full-VPS Migration (`/migrate`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the `/migrate` 4-step Full-VPS Migration wizard allowing operators to enter a blank Debian/Ubuntu VPS's IP and SSH password, auto-discover and stream the entire server (DockDeck, DBs, volumes, standalone containers, Traefik, Cloudflare Tunnel, Hermes Agent, host extras), handle existing or Exabytes/Cloudflare domains with dual-host continuity and live DNS sync, pause the source in standby mode, and safely fence or roll back on failure — with custom in-page modals everywhere.

**Architecture:** DockDeck's Rust backend exposes `/api/v1/migration/*` endpoints behind operator auth, validates all inputs strictly, manages `standby.flag` to prevent split-brain watchers/webhooks on the source, and delegates privileged host scanning/SSH/streaming/cutover to a detached transient root unit (`/usr/local/sbin/dockdeck-migrate-worker`) launched via `dockdeck-sysctl-helper` + `systemd-run`. Secrets travel exclusively via HTTP body → helper stdin → `0600` tmpfs file deleted in `trap EXIT`, while an offline `dockdeck migrate-rewrite-domain` CLI subcommand safely re-encrypts `MASTER_KEY`-protected SQLite settings and opt-in non-secret app URL env vars. The React 19 frontend adds a dedicated `/migrate` 4-step wizard with custom in-page modals (zero native `alert`/`confirm`/`prompt`) and a persistent standby banner.

**Tech Stack:** Rust (Edition 2024, Axum 0.8, Tokio, SQLx SQLite, AES-256-GCM), Bash + Python 3 stdlib (`pty`, `urllib`, `json`) on Linux Debian/Ubuntu, OpenSSH, Docker Compose v2, React 19 + TypeScript + Tailwind CSS v4.

**Spec:** [docs/superpowers/specs/2026-12-27-vps-migration-design.md](../specs/2026-12-27-vps-migration-design.md)

## Global Constraints

- **Zero new heavy Rust SSH dependencies** — keep static Linux release binary and Windows dev compilation working cleanly.
- **No new SQLite schema migration** in v1 — live state lives in `/srv/dockdeck/migration/status.json` and standby state in `/srv/dockdeck/migration/standby.flag`.
- **Zero secret persistence or argv leakage** — SSH password, sudo password, Cloudflare API token, and Tailscale auth key travel via HTTP body → stdin → `0600` tmpfs under `/run/dockdeck-migrate/<job_id>/` (deleted via `trap EXIT`), and are redacted from `migrate.log`.
- **No `rm -rf` on source** — source data, volumes, and `dockdeck.db` are never deleted during cutover (only stopped and set to `--restart=no` after target health checks pass).
- **Safe fence on unreachable target** — never blindly restart source if SSH drops after target services started (`manual_intervention_required`).
- **Dual-host domain cutover defaults ON** (`dual_host: true`), with a 1-click Step 1 toggle to replace immediately.
- **Zero native browser popups** — no `window.alert`, `window.confirm`, or `window.prompt` anywhere in `/migrate`.
- **UI Golden Rules** (`.agents/rules/design-golden-rules.md`): 3-tier Warm Graphite Dark / Warm Stone Light ladder, flush single-row header, sharp left-bar ledger tags (`rounded-[3px] border-l-[3px]`), flex icon-input wrappers, `tabular-nums`, dual desktop/mobile responsiveness (`375px`), custom CSS inside `@layer components`.

## Review Focus

1. **Domain-boundary substring corruption:** Rewriting `app.org` → `new.my` must NOT corrupt `my-app.org.example.com`, `notapp.org`, or secrets containing similar text — pinned by boundary-matching tests in Task 1.
2. **Secret-key env var protection:** `rewrite_env_vars` must NEVER modify `API_KEY`, `WEBHOOK_SECRET`, `ACCESS_TOKEN`, `DB_PASSWORD`, `DATABASE_URL`, `REDIS_URL`, or `JWT_HASH` even when their value contains the old domain — pinned by secret-skip tests in Task 1.
3. **Command/argument injection via VPS fields:** Leading `-` hostnames (`-oProxyCommand=...`), whitespace, semicolons, backticks, invalid ports (`0`, `70000`), bad usernames, or malformed domains must be rejected in Rust before spawning the helper — pinned by validation tests in Task 2.
4. **Concurrent migration start (`409 Conflict`) & auth enforcement:** Calling `/api/v1/migration/start` while status is `running` must return `409 Conflict`, and all migration endpoints must stay behind `auth::require_auth` — pinned by route tests in Task 3.
5. **Malformed/partial `status.json` & standby flag recovery:** If `/srv/dockdeck/migration/status.json` is missing or unreadable on a fresh host, `/api/v1/migration/status` returns clean `idle` state rather than `500`, and deleting `standby.flag` immediately unpauses watchers — pinned by state/standby tests in Tasks 1 & 2.

---

## File Structure

- Create: `src/services/migration_domain.rs` — standby marker helpers (`standby_flag_path`, `is_migration_standby`, `set_migration_standby`) + pure domain-rewrite helpers + offline `run_rewrite_domain_cli`.
- Create: `src/services/migration.rs` — migration DTOs, strict input validators, `dockdeck-sysctl-helper` stdin JSON runner, safe log/status reader.
- Create: `src/routes/migration.rs` — `/api/v1/migration/{scan,preflight,start,status,cancel,rollback,sync-dns}` handlers.
- Create: `deploy/dockdeck-migrate-worker.sh` — detached root worker implementing scan, preflight, temp Ed25519 bootstrap (Python 3 `pty`), OS bootstrap, image preseed + local `docker save`, clean stop + `VACUUM INTO`, streaming SSH transfer, domain/Cloudflare/Exabytes/Tailscale apply, health verification, safe-fence/rollback, and `sync-dns`.
- Create: `web/src/components/MigrationModal.tsx` — reusable styled in-page confirmation & Cloudflare token prompt modal (zero native popups).
- Create: `web/src/pages/MigratePage.tsx` — dedicated `/migrate` 4-step wizard (`Target & Domain` → `Scan & Preflight` → `Live Cutover Pipeline` → `Finish & Exabytes/DNS`).
- Modify: `src/services/mod.rs` — expose `migration` and `migration_domain`.
- Modify: `src/main.rs` — handle `migrate-rewrite-domain` CLI subcommand before starting HTTP server; pass `config.data_dir()` / standby check into watchers (`auto_deploy`, `actions_watcher`, `storage_watcher`, `traffic_watcher`, `power_automation`).
- Modify: `src/services/auto_deploy.rs`, `src/services/actions_watcher.rs`, `src/services/storage_watcher.rs`, `src/services/traffic_watcher.rs`, `src/services/system_control.rs`, `src/routes/api.rs` — skip autonomous restarts/alerts and return `503` on deploy webhook when `standby.flag` exists.
- Modify: `src/routes/mod.rs` — mount `/api/v1/migration/*` routes inside `standard_routes` (auth-protected).
- Modify: `deploy/dockdeck-sysctl-helper.sh`, `deploy/install-sysctl-helper.sh`, `deploy/install.sh` — add allowlisted `migrate-*` subcommands with stdin forwarding + `flock`, install `/usr/local/sbin/dockdeck-migrate-worker`.
- Modify: `web/src/lib/api.ts`, `web/src/components/AppShell.tsx`, `web/src/App.tsx` — API types/helpers, sidebar `VPS Migration` entry, persistent standby banner, `/migrate` route.

---

### Task 1: Standby Mode & Safe `MASTER_KEY` Domain Rewriter

**Files:**
- Create: `src/services/migration_domain.rs`
- Modify: `src/services/mod.rs`
- Modify: `src/main.rs`
- Modify: `src/services/auto_deploy.rs`
- Modify: `src/services/actions_watcher.rs`
- Modify: `src/services/storage_watcher.rs`
- Modify: `src/services/traffic_watcher.rs`
- Modify: `src/services/system_control.rs`
- Modify: `src/routes/api.rs`

**Interfaces:**
- Produces:
  - `pub fn migration_dir(data_dir: &Path) -> PathBuf`
  - `pub fn standby_flag_path(data_dir: &Path) -> PathBuf`
  - `pub fn is_migration_standby(data_dir: &Path) -> bool`
  - `pub fn set_migration_standby(data_dir: &Path, active: bool, reason: &str) -> anyhow::Result<()>`
  - `pub fn is_secret_like_env_key(key: &str) -> bool`
  - `pub fn rewrite_domain_in_text(input: &str, old_domain: &str, new_domain: &str) -> (String, bool)`
  - `pub fn rewrite_traefik_hosts_yaml(yaml: &str, old_domain: &str, new_domain: &str, dual_host: bool) -> (String, Vec<(String, String)>)`
  - `pub async fn rewrite_db_domain(db_path: &Path, master_key: [u8; 32], old_domain: &str, new_domain: &str, dual_host: bool, rewrite_env_urls: bool) -> anyhow::Result<DomainRewriteReport>`
  - `pub async fn run_rewrite_domain_cli(args: &[String]) -> anyhow::Result<()>` (prints JSON `DomainRewriteReport`)

- [ ] **Step 1: Write failing unit tests in `src/services/migration_domain.rs`**

Cover:
- `test_standby_flag_roundtrip`: create temp dir, verify `is_migration_standby == false`, call `set_migration_standby(true, "cutover")`, verify `true`, call `set_migration_standby(false, "rollback")`, verify `false`.
- `test_rewrite_domain_boundaries`: `"https://api.amirdevs.org/v1"` → `"https://api.newsite.my/v1"` (changed=true); `"https://notamirdevs.org"` unchanged (changed=false); `"https://amirdevs.org.evil.com"` unchanged (changed=false); `"amirdevs.org"` → `"newsite.my"`.
- `test_secret_env_key_detection`: `API_KEY`, `WEBHOOK_SECRET`, `CF_TOKEN`, `DB_PASSWORD`, `DATABASE_URL`, `REDIS_URL`, `PWD_HASH` all return `true`; `APP_URL`, `NEXT_PUBLIC_SITE_URL`, `CORS_ORIGIN`, `FRONTEND_DOMAIN` return `false`.
- `test_rewrite_traefik_dual_host`: ``Host(`n8n.amirdevs.org`)`` with `dual_host=true` becomes ``Host(`n8n.newsite.my`) || Host(`n8n.amirdevs.org`)`` and records `("n8n.amirdevs.org", "n8n.newsite.my")`; idempotent if run twice; with `dual_host=false` becomes ``Host(`n8n.newsite.my`)``.
- `test_rewrite_db_domain_encrypted_settings_and_env`: temp SQLite with migrations, AES-256-GCM encrypted `settings` (`base_domain`, `public_url`), `projects.custom_compose_yaml`, `env_vars` (`APP_URL` rewritten, `API_SECRET` untouched even though its value contains old domain). Assert decrypted values match expectations and `report.changed_env_keys == vec!["APP_URL"]`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test migration_domain`
Expected: FAIL (module not defined).

- [ ] **Step 3: Implement `src/services/migration_domain.rs`, wire `src/services/mod.rs` and `migrate-rewrite-domain` CLI in `src/main.rs`**

Parse CLI flags `--db <path> --env <path> --old <domain> --new <domain> [--dual-host] [--rewrite-env-urls]` in `run_rewrite_domain_cli`, reading `MASTER_KEY` from `--env` (never argv). Use regex with strict ASCII domain boundary assertions (`(?<![A-Za-z0-9-])` before subdomain/domain and `(?![A-Za-z0-9.-])` after TLD) and case-insensitive matching.

- [ ] **Step 4: Gate watchers & deploy webhook on `is_migration_standby`**

Check `is_migration_standby(&data_dir)` at the top of each loop iteration in `auto_deploy`, `actions_watcher`, `storage_watcher`, `traffic_watcher`, and before emitting webhook alerts in `system_control::spawn_power_automation_watcher` (do NOT block critical battery shutdown safety action). In `src/routes/api.rs::webhook_deploy`, return `AppError::ServiceUnavailable` (or `503` — add variant to `src/error.rs` if missing) with `"Server migrated to standby mode"` when `is_migration_standby(&state.config.data_dir())` is true.

- [ ] **Step 5: Verify tests pass**

Run: `cargo test migration_domain`
Expected: PASS (5/5 tests green).

- [ ] **Step 6: Commit**

```bash
git add src/services/migration_domain.rs src/services/mod.rs src/main.rs src/error.rs src/routes/api.rs src/services/auto_deploy.rs src/services/actions_watcher.rs src/services/storage_watcher.rs src/services/traffic_watcher.rs src/services/system_control.rs
git commit -m "feat(migration): add standby mode and MASTER_KEY domain rewriter"
```

---

### Task 2: Migration Service, Validation & Helper Bridge

**Files:**
- Create: `src/services/migration.rs`
- Modify: `src/services/mod.rs`
- Modify: `src/state.rs` (optional; or construct helpers directly using `config.data_dir()` + `HELPER_PATH`)

**Interfaces:**
- Consumes: `crate::services::migration_domain::{is_migration_standby, migration_dir}`, `crate::services::system_control::HELPER_PATH`
- Produces:
  - Types (`Serialize`, `Deserialize`): `MigrationScanResponse`, `MigrationInventoryItem`, `MigrationPreflightRequest`, `MigrationPreflightResponse`, `MigrationStartRequest`, `MigrationStageStatus`, `MigrationDnsStatus`, `MigrationStatusResponse`, `MigrationSyncDnsRequest`, `MigrationSyncDnsResponse`, `MigrationRollbackRequest`
  - Validators: `validate_target_host(host: &str) -> AppResult<String>`, `validate_ssh_port(port: u16) -> AppResult<u16>`, `validate_ssh_user(user: &str) -> AppResult<String>`, `validate_domain(domain: &str) -> AppResult<String>`, `validate_job_selection(ids: &[String]) -> AppResult<Vec<String>>`
  - `MigrationService`: `new(data_dir: PathBuf)`, `scan(&self) -> AppResult<MigrationScanResponse>`, `preflight(&self, req: MigrationPreflightRequest) -> AppResult<MigrationPreflightResponse>`, `start(&self, req: MigrationStartRequest) -> AppResult<MigrationStatusResponse>`, `status(&self) -> MigrationStatusResponse`, `cancel(&self) -> AppResult<MigrationStatusResponse>`, `rollback(&self, force: bool) -> AppResult<MigrationStatusResponse>`, `sync_dns(&self, req: MigrationSyncDnsRequest) -> AppResult<MigrationSyncDnsResponse>`

- [ ] **Step 1: Write failing unit tests in `src/services/migration.rs`**

Cover:
- `test_validate_target_host_rejects_injection`: rejects `"-oProxyCommand=id"`, `"1.2.3.4;rm"`, `"host name"`, `""`, `"a..b"`; accepts `"103.24.10.5"`, `"2001:db8::1"`, `"vps.example.com"`.
- `test_validate_ssh_port_bounds`: rejects `0`, accepts `22`, `2222`, `65535`.
- `test_validate_ssh_user_rules`: accepts `"root"`, `"amir"`, `"ubuntu_1"`; rejects `"-root"`, `"root;id"`, `""`, `"a b"`.
- `test_validate_domain_rules`: accepts `"amirdevs.org"`, `"mynewsite.my"`; rejects `"https://foo.com"`, `"foo/bar"`, `"-bad.com"`, `"localhost"`.
- `test_status_defaults_to_idle_when_missing_or_corrupt`: missing file and invalid JSON both return `status == "idle"` with empty `stages` and `standby_active == false` without panicking/erroring.
- `test_start_conflict_guard`: helper check `is_status_active("running") == true`, `is_status_active("completed") == false`, `is_status_active("idle") == false`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test services::migration`
Expected: FAIL (module not defined).

- [ ] **Step 3: Implement `src/services/migration.rs` and register in `src/services/mod.rs`**

Pass sensitive request JSON payloads strictly to `sudo -n /usr/local/sbin/dockdeck-sysctl-helper migrate-<cmd>` over `stdin` (`Stdio::piped()`), never via CLI args. Check `helper_supports_migration()` (`grep -q 'migrate-scan' /usr/local/sbin/dockdeck-sysctl-helper` on Linux) so UI shows an exact upgrade command if the operator hasn't updated their helper yet. Ensure `status()` reads `/srv/dockdeck/migration/status.json` directly with graceful fallback to `idle`, bounds `log_tail` to last 120 lines / 16 KB, and attaches `standby_active: is_migration_standby(&self.data_dir)`.

- [ ] **Step 4: Verify tests pass**

Run: `cargo test services::migration`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/services/migration.rs src/services/mod.rs
git commit -m "feat(migration): add MigrationService validation and helper bridge"
```

---

### Task 3: Migration HTTP Routes & Auth Gate Verification

**Files:**
- Create: `src/routes/migration.rs`
- Modify: `src/routes/mod.rs`
- Modify: `src/error.rs` (if `ServiceUnavailable` variant added in Task 1, reuse it)

**Interfaces:**
- Consumes: `crate::services::migration::MigrationService`, `crate::services::activity::record_activity`
- Produces HTTP endpoints (all inside `standard_routes`, behind `auth::require_auth`):
  - `GET  /api/v1/migration/scan`
  - `POST /api/v1/migration/preflight`
  - `POST /api/v1/migration/start`
  - `GET  /api/v1/migration/status`
  - `POST /api/v1/migration/cancel`
  - `POST /api/v1/migration/rollback`
  - `POST /api/v1/migration/sync-dns`

- [ ] **Step 1: Write failing integration/unit tests in `src/routes/migration.rs`**

Cover:
- `test_migration_status_returns_idle`: calling handler on fresh temp `data_dir` returns `200 OK` JSON with `status: "idle"`.
- `test_migration_start_rejects_bad_host`: posting `target_host: "-oProxyCommand=whoami"` returns `400 Bad Request`.
- `test_migration_start_returns_409_when_active`: pre-writing `status.json` with `status: "running"` makes `start` return `409 Conflict` without invoking the helper.
- `test_migration_routes_require_auth`: when auth is enabled in settings, unauthenticated `GET /api/v1/migration/status` returns `401 Unauthorized`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test routes::migration`
Expected: FAIL.

- [ ] **Step 3: Implement `src/routes/migration.rs` and mount routes in `src/routes/mod.rs`**

Record non-secret activity events (`migration.started`, `migration.cancelled`, `migration.rollback`, `migration.dns_synced`) using `record_activity` — never log passwords, Cloudflare API tokens, or Tailscale auth keys.

- [ ] **Step 4: Verify tests pass**

Run: `cargo test routes::migration`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/routes/migration.rs src/routes/mod.rs
git commit -m "feat(migration): expose auth-gated /api/v1/migration/* endpoints"
```

---

### Task 4: Root Helper Subcommands & Installer Wiring

**Files:**
- Modify: `deploy/dockdeck-sysctl-helper.sh`
- Modify: `deploy/install-sysctl-helper.sh`
- Modify: `deploy/install.sh`

**Interfaces:**
- Consumes: `/usr/local/sbin/dockdeck-migrate-worker` (implemented in Task 5)
- Produces allowlisted `dockdeck-sysctl-helper` subcommands:
  - `migrate-scan`
  - `migrate-preflight` (JSON on stdin)
  - `migrate-start` (JSON on stdin; launches detached `systemd-run --unit=dockdeck-migrate-<id>` with `flock`)
  - `migrate-status`
  - `migrate-cancel`
  - `migrate-rollback` (optional `--force` flag only)
  - `migrate-sync-dns` (JSON on stdin)

- [ ] **Step 1: Add the 7 `migrate-*` cases to `deploy/dockdeck-sysctl-helper.sh`**

Rules:
- Validate `--force` is the only allowed flag on `migrate-rollback`.
- Read stdin payloads safely without printing them to stdout/stderr/journald.
- Use `flock -n /run/dockdeck-migrate/lock` on `migrate-start` to enforce single-flight execution (exit code `9` mapped to `409 Conflict` by Rust).
- Create `/run/dockdeck-migrate/<job_id>` with mode `0700`, write job stdin JSON to `job.json` (`0600`), ensure `/srv/dockdeck/migration` exists owned by DockDeck service user, and spawn `/usr/local/sbin/dockdeck-migrate-worker run <job_id>` via `systemd-run --unit="dockdeck-migrate-${JOB_ID}" --collect --quiet`.
- Ensure `deploy/dockdeck-sysctl-helper.sh` uses LF line endings.

- [ ] **Step 2: Update `deploy/install-sysctl-helper.sh` and `deploy/install.sh`**

Install `deploy/dockdeck-migrate-worker.sh` to `/usr/local/sbin/dockdeck-migrate-worker` (strip `\r`, owned `root:root`, mode `0755`), mirroring how `dockdeck-doctor` and `dockdeck-sysctl-helper` are fetched/installed locally or from GitHub raw URL.

- [ ] **Step 3: Syntax check all shell scripts**

Run: `bash -n deploy/dockdeck-sysctl-helper.sh deploy/install-sysctl-helper.sh deploy/install.sh` (or via Git Bash `C:\Program Files\Git\bin\bash.exe -n ...`)
Expected: exit 0 with zero errors.

- [ ] **Step 4: Commit**

```bash
git add deploy/dockdeck-sysctl-helper.sh deploy/install-sysctl-helper.sh deploy/install.sh
git commit -m "feat(migration): wire migrate-* subcommands in sysctl helper and installers"
```

---

### Task 5: Detached Root Migration Worker (`deploy/dockdeck-migrate-worker.sh`)

**Files:**
- Create: `deploy/dockdeck-migrate-worker.sh`

**Interfaces:**
- Produces CLI subcommands called strictly by `dockdeck-sysctl-helper`:
  - `scan` → JSON `MigrationScanResponse`
  - `preflight` (stdin JSON) → JSON `MigrationPreflightResponse`
  - `run <job_id>` (reads `/run/dockdeck-migrate/<job_id>/job.json`, writes `/srv/dockdeck/migration/status.json` & `migrate.log`)
  - `cancel`
  - `rollback [--force]`
  - `sync-dns` (stdin JSON) → JSON `MigrationSyncDnsResponse`

- [ ] **Step 1: Write `deploy/dockdeck-migrate-worker.sh` with clean Python 3 helpers embedded for JSON, PTY SSH bootstrap, `docker inspect` → Compose reconstruction, and Cloudflare v4 API**

Implementation checklist matching Spec Sections 5.2–5.5:
- `trap cleanup EXIT` removes `# dockdeck-migrate-<job_id>` from target `authorized_keys` (when SSH key was installed) and deletes `/run/dockdeck-migrate/<job_id>/` (keypair, `known_hosts`, `job.json`, secrets).
- Log redaction helper strips password, Cloudflare API token, and Tailscale auth key before appending to `/srv/dockdeck/migration/migrate.log`.
- `scan`:
  - `dockdeck_core` (locked ON, includes `/srv/dockdeck/.env`, `dockdeck.db`, `/srv/dockdeck/traefik/`, binary, systemd, doctor, helper, worker, sudoers).
  - `dockdeck_apps` (`/srv/apps/`).
  - `docker_volumes` (all non-anonymous volumes + anonymous mounted by selected containers; tags managed DB volumes).
  - `standalone_containers` (all non-DockDeck containers, highlighting `traefik` and `cloudflared`; captures Compose dir/files or `docker inspect` metadata + external bind mounts).
  - `local_images` (detects `dockdeck/*` and non-pullable local images, sums sizes for disk preflight).
  - `hermes_agent` (checks `/home/*/.hermes` and `/root/.hermes` + systemd system/user unit).
  - `host_extras` (non-empty crontabs, `/etc/cron.d/*` custom, `/srv/*` excl. dockdeck/apps, `/opt/*` excl. containerd, custom systemd units excl. distro/ThinkPad hardware).
  - `excluded_auto` (read-only list: `dockdeck-battery-thresholds.service`, lid/backlight configs, OS/SSH host keys, `/var/lib/tailscale`).
- `preflight`:
  - Python 3 `pty` SSH password bootstrap (works OpenSSH 7.x–9.x, zero password in argv), checks `/etc/os-release` (Debian/Ubuntu), `uname -m`, free disk vs `1.5 * selected_bytes + 2 GiB`, RAM, existing DockDeck/Docker conflict, outbound internet.
- `run <job_id>` executing all 8 stages with atomic `status.json` updates (`tmp` + `mv`):
  1. `bootstrap_ssh`
  2. `install_base` (user, `docker`, `cloudflared` if host-installed, `tailscale`, `zstd`/`gzip`/`sqlite3`/`jq`/`rsync`, Docker `proxy` + custom bridge networks)
  3. `preseed_images` (`docker pull` registry images + `docker save | zstd/gzip | ssh docker load` for local-only `dockdeck/*` images)
  4. `stop_and_snapshot` (write `standby.flag`, record `rollback-state.json`, stop `cloudflared` → Hermes → apps/standalone → DBs, run `VACUUM INTO` + `PRAGMA integrity_check`)
  5. `stream_transfer` (stream DockDeck core + snapshot DB + `.env` + `/srv/apps` + extra binds + named volumes + standalone compose/reconstructed YAML + Hermes + selected extras over SSH with zero local staging tarball)
  6. `apply_domain_and_tailscale` (update `.env`, invoke target `/usr/local/bin/dockdeck migrate-rewrite-domain`, update compose/Traefik/`cloudflared` honoring `dual_host`, optional Cloudflare v4 zone/NS/tunnel ingress/CNAME sync, optional Tailscale auth-key join else bind target DockDeck to `127.0.0.1:9000`)
  7. `start_and_verify` (start in order DBs → Traefik → apps/standalone → DockDeck → Hermes → `cloudflared`; verify health checks; on failure while SSH reachable stop target services and auto-rollback source + clear `standby.flag`; if SSH lost after target started, set `status: "manual_intervention_required"` without restarting source!)
  8. `finalize_cutover` (set source previously-running containers `--restart=no`, disable source Hermes/`cloudflared` autostart, keep `standby.flag` & all source files untouched, mark `status: "completed"`).
- `sync-dns`: Cloudflare v4 API helper returning `{ zone_status: "active" | "pending" | "error", nameservers: [...], updated_records: [...], tunnel_updated: bool, message: string }` — never fails cutover if Exabytes NS is still `pending`.
- `rollback`: if `status == "manual_intervention_required"` and `--force` not passed, refuse with clear error; otherwise restart recorded source services/containers in reverse order and delete `standby.flag`.

- [ ] **Step 2: Validate shell & embedded Python syntax**

Run: `bash -n deploy/dockdeck-migrate-worker.sh` and extract/compile-check embedded Python blocks with `python3 -m py_compile` (or `python -m py_compile` if available).
Expected: exit 0 with zero syntax errors.

- [ ] **Step 3: Commit**

```bash
git add deploy/dockdeck-migrate-worker.sh
git commit -m "feat(migration): add detached root VPS migration worker"
```

---

### Task 6: Frontend `/migrate` 4-Step Wizard, Custom Modals & Standby Banner

**Files:**
- Modify: `web/src/lib/api.ts`
- Create: `web/src/components/MigrationModal.tsx`
- Create: `web/src/pages/MigratePage.tsx`
- Modify: `web/src/components/AppShell.tsx`
- Modify: `web/src/App.tsx`

**Interfaces:**
- Consumes: `/api/v1/migration/{scan,preflight,start,status,cancel,rollback,sync-dns}`
- Produces:
  - Route `/migrate` with sidebar nav item `VPS Migration` (`Server` / `ArrowRightLeft` icon)
  - Persistent standby notice banner in `AppShell` when `standbyActive === true`
  - `MigrationModal` component supporting both confirmation actions and RAM-only Cloudflare token input (zero native `alert`/`confirm`/`prompt`)

- [ ] **Step 1: Add migration TypeScript interfaces and API helpers in `web/src/lib/api.ts`**

Add typed wrappers: `scanMigration`, `preflightMigration`, `startMigration`, `getMigrationStatus`, `cancelMigration`, `rollbackMigration`, `syncMigrationDns`.

- [ ] **Step 2: Create `web/src/components/MigrationModal.tsx`**

Reusable accessible dialog (Warm Graphite / Warm Stone theme tokens, `backdrop-blur-sm`, Escape close, `shrink-0` icons, semantic action color buttons: emerald start, amber warning, crimson danger/rollback, disabled state when required input empty).

- [ ] **Step 3: Create `web/src/pages/MigratePage.tsx` (4-Step Wizard)**

- **Step 1 — Target & Domain:** IP/host, SSH port (`22`), username (`root`), password (`RAM-ONLY SECRET` ledger tag), segmented toggle `Keep <current_domain>` vs `New domain (Exabytes / Cloudflare)`, easy toggle `Keep old domain active alongside new one` (default ON) vs `Replace old domain immediately`, toggle `Rewrite matching app URL env vars` (default ON, skips secret-named keys), optional one-time Cloudflare API token, optional one-time Tailscale auth key. All icon inputs use flex wrappers (never `absolute` icons).
- **Step 2 — Scan & Preflight:** Live target readiness badges (OS, arch, CPU/RAM, free disk vs required incl. local-only `dockdeck/*` images, existing DockDeck conflict alert), grouped inventory checkboxes with tabular size estimates, read-only excluded ThinkPad hardware list, and **Start Migration** button opening `MigrationModal` confirmation popup (target IP, downtime notice, dual-host status).
- **Step 3 — Live Cutover Pipeline:** 8-stage progress tracker (`pending / running / done / failed / skipped`), tabular elapsed timer, streaming log tail pane, **Cancel Migration** button (opens `MigrationModal` warning if past downtime), and `manual_intervention_required` safe-fence warning card with **Force Restart Old Server** modal confirmation.
- **Step 4 — Finish & Exabytes/DNS:** New DockDeck URL / Tailscale join instructions, **Exabytes Nameservers** card (2 copyable nameservers when zone is `pending`) + **Re-check / Sync DNS** button opening `MigrationModal` to enter the RAM-only Cloudflare token, copy-paste Cloudflare hostname checklist, health check summary, and **Rollback to This Server** button (opens `MigrationModal` warning to stop new VPS first).
- Auto-hydrate directly into Step 3 or Step 4 on page load/refresh whenever `/api/v1/migration/status` shows an active, fenced, rolled-back, or completed migration.
- Show clear helper-upgrade command banner when `helper_ready === false`.

- [ ] **Step 4: Wire `/migrate`, sidebar entry, and standby banner in `web/src/components/AppShell.tsx` & `web/src/App.tsx`**

Poll `/api/v1/migration/status` lightly on shell init (alongside `storage`/`traffic`) so the persistent `Standby Mode — Server Migrated` banner renders across all pages whenever `standby_active === true` with a direct link to `/migrate`.

- [ ] **Step 5: Build & verify zero TypeScript/Vite/native-popup errors**

Run: `cd web && npm run build` and verify no `window.alert` / `window.confirm` / `window.prompt` calls exist in `web/src/pages/MigratePage.tsx` or `web/src/components/MigrationModal.tsx`.
Expected: `npm run build` exits 0 cleanly.

- [ ] **Step 6: Commit**

```bash
git add web/src/lib/api.ts web/src/components/MigrationModal.tsx web/src/pages/MigratePage.tsx web/src/components/AppShell.tsx web/src/App.tsx
git commit -m "feat(migration): add /migrate 4-step wizard, modals, and standby banner"
```

---

## Self-Review Check

1. **Spec coverage:** Standby mode (`standby.flag`), `MASTER_KEY` domain rewrite + dual-host default, local-only Docker image streaming, temp Ed25519 SSH bootstrap + `trap EXIT` cleanup, Cloudflare/Exabytes zone + NS + live `sync-dns`, safe-fence `manual_intervention_required`, 8-stage pipeline, auth-gated endpoints, single-flight lock, and `/migrate` 4-step wizard with custom modals — every spec requirement maps to a concrete task.
2. **Type consistency:** `MigrationService`, `MigrationScanResponse`, `MigrationPreflightRequest`, `MigrationStartRequest`, `MigrationStatusResponse`, `MigrationSyncDnsRequest`, `MigrationSyncDnsResponse`, `is_migration_standby`, `rewrite_db_domain`, and `migrate-*` helper subcommands match identically across Tasks 1–6.
3. **Review Focus:** All 5 high-risk failure modes have dedicated tests pinned directly inside Tasks 1, 2, and 3.
4. **Proportion:** Concise task plan with explicit signatures, exact test assertions, and zero bloated code transcripts.
