# Storage Watcher & Hermes Agent Integration — Design Spec

**Date:** 2026-12-27
**Status:** Approved
**Scope:** Project 1 of 2 (Rate Limit / DDoS Watcher is a separate follow-up design).

---

## 1. Intent & Why

The operator runs multiple apps and containers on a single VPS via DockDeck and is worried about running out of disk space — especially from a **sudden flood of writes** caused by an app bug or an exploit.

At the same time, the operator uses **Hermes Agent** over **Telegram**, and has seen the agent struggle to navigate DockDeck's UI and accidentally risk corrupting containers when investigating issues.

This feature gives DockDeck:
1. Per-app and per-container storage monitoring with capacity percentages and breakdown (writable layer, named volumes, bind mounts, JSON log file).
2. Automatic detection of both slow capacity creep (80% / 90% thresholds) and sudden flood anomalies (rapid write growth vs. baseline or hard burst limit).
3. Safe automatic protection that stops runaway **non-protected** containers before the disk hits 100%, while keeping managed databases, DockDeck itself, and operator-marked protected containers strictly alert-only.
4. Signed outbound webhook alerts wired directly to Hermes Agent (which forwards reports to Telegram) plus a dedicated, scoped Agent API so Hermes can inspect storage, incidents, and logs — and stop/restart only non-protected containers — without scraping DockDeck's UI or touching container internals.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- Track storage usage for every Docker container on the host (DockDeck-managed apps, managed databases, and standalone containers).
- Display capacity percentage against a per-container/app quota limit (falling back to host disk total when no custom limit is set).
- Show storage breakdown per container: writable layer, named volumes, bind mounts, and log file size.
- Detect and record two classes of storage incidents:
  - **Capacity thresholds:** Warning at 80%, Critical at 90% (configurable per policy).
  - **Sudden flood anomalies:** Write growth rate exceeding both a minimum burst floor and a multiple of the container's recent rolling baseline (or breaching a hard burst MB/min limit).
- Automatically stop runaway non-protected containers when a Critical flood rule triggers (with a global kill-switch and per-container toggle).
- Never auto-stop (and never let the Agent API stop/restart) managed databases, DockDeck itself, or containers marked Protected.
- Deliver HMAC-SHA256-signed JSON webhook alerts compatible with Hermes Agent's built-in webhook adapter (`POST /webhooks/<route>` → Telegram delivery), plus copy-paste Hermes config instructions in Settings.
- Expose a dedicated, Bearer-token-authenticated `/api/agent/v1/*` API scoped strictly to storage/incident/log reads and `stop`/`restart` on non-protected containers.
- Provide a dedicated **Storage** page in the DockDeck sidebar matching DockDeck's existing **Achromatic Carbon & Registration Hairline** design system (`DESIGN.md` and `.agents/rules/design-golden-rules.md`).

### Non-Goals
- Rate limiting, HTTP traffic inspection, or DDoS mitigation (separate follow-up project).
- Enforcing hard kernel/filesystem disk quotas (`overlay2` `pquota` / XFS project quotas) — DockDeck measures and reacts via Docker without requiring host filesystem reformatting.
- Automatic file deletion, volume pruning, or container log truncation inside running containers (risks data loss).
- Allowing Hermes Agent to execute arbitrary shell commands, `docker exec`, file writes, container removal, or env var mutation via the Agent API.
- Multi-user RBAC or multiple independent Agent tokens in v1 (single active scoped token with rotate/revoke support).

### Anti-Goals (Failure even if technically working)
- **Corrupting a database or locking out the operator:** Auto-stopping Postgres/MariaDB/MySQL/MongoDB/Redis/SQLite containers, `dockdeck` itself, or anything marked Protected — or allowing Hermes Agent to stop/restart them via API — is a critical failure.
- **Disk I/O storms from watching:** Running deep `du` scans across huge bind mounts every few seconds and slowing down the VPS.
- **Alert spam:** Firing a webhook to Telegram every 60 seconds for the same ongoing incident without deduplication/cooldown.
- **Broken auth boundary:** Leaving `/api/agent/v1/*` accessible when panel login auth is disabled, or letting the Agent token access `/api/v1/*` admin endpoints.

---

## 3. User-Confirmed Decisions

| Decision | Choice |
|---|---|
| Core metrics | Per-app/container **capacity %** and **sudden flood anomaly detection** |
| Response mode | **Both** alert and step in to protect the server |
| Protected containers | Certain containers (managed DBs, Compose/standalone DBs, DockDeck/system infra, Hermes Agent, user-marked Protected) must never be auto-stopped without asking |
| Privileged size checks | **Extend `dockdeck-sysctl-helper`** with narrow read-only size checks so JSON logs and `0700` DB/app bind mounts are measured under non-root `User=amir` |
| Auto-stop on first boot | **Active immediately** for non-protected containers, with alerts wired to Hermes/Telegram |
| Slow climb past emergency cap | **Also auto-stop** non-protected containers that quietly climb past the emergency capacity threshold (default `95%`) |
| Scope split | Storage Watcher first; Rate Limit / DDoS Watcher is a separate follow-up design |
| Alert & agent channel | Wire up to **Hermes Agent** via webhook → **Telegram** |
| Agent API permissions | Read-only inspection (storage, incidents, logs) **plus** `stop`/`restart` on **non-protected** containers only |
| Navigation placement | **Dedicated "Storage" sidebar page** (Option A selected in visual mockup) |

---

## 4. Technical Design (Builder Calls Marked)

### 4.1 Database Schema (`migrations/0007_storage_watcher.sql`)

Three new tables + indexes following existing SQLite WAL conventions:

1. **`storage_policies`** — per-container configuration overrides (keyed by stable container name so policies survive container recreate/redeploy; `container_name` is `UNIQUE NOT NULL`):
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `container_name TEXT NOT NULL UNIQUE`
   - `project_slug TEXT NOT NULL DEFAULT ''`
   - `limit_bytes INTEGER` *(nullable — NULL falls back to host disk total)*
   - `warn_percent INTEGER NOT NULL DEFAULT 80`
   - `critical_percent INTEGER NOT NULL DEFAULT 90`
   - `emergency_stop_percent INTEGER NOT NULL DEFAULT 95` *(auto-stops non-protected container on slow climb)*
   - `burst_mb_per_min INTEGER` *(nullable — NULL falls back to global default)*
   - `is_protected INTEGER NOT NULL DEFAULT 0` *(effective protection = `is_protected == 1 || is_auto_protected`)*
   - `auto_stop_enabled INTEGER NOT NULL DEFAULT 1` *(ignored whenever effectively protected)*
   - `grace_until TEXT` *(nullable RFC 3339 — 5-minute auto-stop grace window after manual Resume or Agent restart)*
   - `updated_at TEXT NOT NULL`

2. **`storage_samples`** — time-series storage snapshots for baseline & flood detection (7-day retention, pruned hourly like `telemetry_samples`):
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `recorded_at TEXT NOT NULL`
   - `container_name TEXT NOT NULL`
   - `container_id TEXT NOT NULL`
   - `project_slug TEXT NOT NULL DEFAULT ''`
   - `writable_bytes INTEGER NOT NULL DEFAULT 0`
   - `volumes_bytes INTEGER NOT NULL DEFAULT 0`
   - `bind_mounts_bytes INTEGER NOT NULL DEFAULT 0`
   - `log_bytes INTEGER NOT NULL DEFAULT 0`
   - `total_bytes INTEGER NOT NULL DEFAULT 0`
   - `host_total_bytes INTEGER NOT NULL DEFAULT 0`
   - Index: `idx_storage_samples_container_time (container_name, recorded_at DESC)`

3. **`storage_incidents`** — open/resolved alert & auto-stop records (deduplicated per container + rule):
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `container_name TEXT NOT NULL`
   - `container_id TEXT NOT NULL DEFAULT ''`
   - `project_slug TEXT NOT NULL DEFAULT ''`
   - `rule_kind TEXT NOT NULL CHECK (rule_kind IN ('capacity_warn', 'capacity_critical', 'capacity_emergency', 'flood_anomaly'))`
   - `severity TEXT NOT NULL CHECK (severity IN ('warning', 'critical'))`
   - `status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'acknowledged', 'resolved'))`
   - `title TEXT NOT NULL`
   - `detail TEXT NOT NULL`
   - `total_bytes INTEGER NOT NULL`
   - `limit_bytes INTEGER NOT NULL`
   - `capacity_percent REAL NOT NULL`
   - `growth_mb_per_min REAL NOT NULL DEFAULT 0`
   - `baseline_mb_per_min REAL NOT NULL DEFAULT 0`
   - `action_taken TEXT NOT NULL DEFAULT 'alert_only'` *(e.g., `'alert_only'`, `'auto_stopped'`, `'auto_stop_skipped_protected'`, `'auto_stop_failed'`)*
   - `webhook_status TEXT NOT NULL DEFAULT 'not_sent'` *(e.g., `'not_sent'`, `'delivered'`, `'failed'`, `'disabled'`)*
   - `last_notified_at TEXT`
   - `created_at TEXT NOT NULL`
   - `updated_at TEXT NOT NULL`
   - `resolved_at TEXT`
   - Index: `idx_storage_incidents_status_created (status, created_at DESC)`

Global watcher config, alert webhook URL/secret, and Agent API token hash live in the existing encrypted `settings` table (via `get_setting` / `upsert_setting`):
- `storage_watcher_config` (JSON: `enabled`, `auto_stop_global_enabled`, `sample_interval_secs`, `deep_scan_interval_secs`, `default_burst_mb_per_min`, `flood_baseline_multiplier`, `flood_min_delta_mb`, `alert_cooldown_mins`)
- `alert_webhook_url` (string, encrypted in `settings`)
- `alert_webhook_secret` (string, encrypted in `settings`)
- `alert_webhook_enabled` (`"true"` / `"false"`)
- `agent_api_token_hash` (SHA-256 hex digest — raw token shown only once on creation/rotation, never stored in plaintext)
- `agent_api_token_prefix` (first 10 chars for UI identification, e.g., `dd_ag_a1b2`)
- `agent_api_token_created_at` (RFC 3339 timestamp)

### 4.2 Storage Measurement Strategy (with Read-Only Root Helper)

DockDeck runs in production as `User=amir`, `Group=docker` with `ProtectSystem=strict` and `ProtectHome=true` (`deploy/homelab-panel.service`). To avoid silently returning `0` on `/var/lib/docker/containers/<id>/<id>-json.log` and `0700` database folders under `/srv/apps/_databases/<slug>/data`, DockDeck extends its existing allowlisted root helper (`deploy/dockdeck-sysctl-helper.sh`) with **read-only size-measurement subcommands**:
- `container-log-size <container_id>` — validates 12–64 hex chars, resolves `/var/lib/docker/containers/<id>/<id>-json.log` (rejecting symlinks/traversal), prints byte count via `stat -c %s`.
- `dir-size <path>` — canonicalizes path, restricts strictly to allowlisted roots (`/srv/apps/`, `/var/lib/docker/volumes/`), rejects `/`, `/proc`, `/sys`, `/dev`, and runs bounded `timeout 5 du -sx --block-size=1 -- <path>`.
- `install-sysctl-helper.sh` updates the sudoers allowlist if needed (it already permits invoking `dockdeck-sysctl-helper`).
- **Graceful degradation:** If running on a non-Linux dev host or if the helper is older/missing these subcommands, DockDeck falls back cleanly to non-root measurements (`writable_bytes` + `docker system df -v`) and shows a subtle notice on `/storage` prompting the operator to update the helper.

Fast vs. deep measurement avoids disk I/O storms:
- **Fast pass (default every `60s`):**
  - Uses Bollard `list_containers(all=true, size=true)` to read each container's `size_rw` (writable layer bytes) and inspect metadata (`mounts`, `log_path`, labels, image).
  - Reads JSON log file size via helper `container-log-size <id>` (falls back to direct `std::fs::metadata` if readable).
- **Deep mount/volume pass (default every `5 min`, or immediately on manual "Scan Now"):**
  - Measures attached Docker named volumes via `docker system df -v --format '{{json .}}'` (with helper `dir-size` fallback for `/var/lib/docker/volumes/<vol>/_data`).
  - Measures bind mounts via helper `dir-size` (bounded `5s` timeout, skipping `/proc`, `/sys`, `/dev`, `/var/run/docker.sock`, and `/`; paths under `/home/*` outside allowlisted roots are marked unreadable rather than silently misreported as `0`).
  - Cached deep sizes are reused between deep passes so `total_bytes = writable_bytes + cached_volumes_bytes + cached_bind_mounts_bytes + log_bytes`.
- **Shared volumes / bind mounts *(Builder Call)*:**
  - When multiple containers reference the same named volume or bind mount, each container's **display** total includes the full mount size and flags the mount as `shared` (never dividing the size, which would hide a single runaway writer).
  - When evaluating **auto-stop** on a non-protected container, mounts shared with any **effectively protected** container are excluded so a protected DB's write spike never causes DockDeck to kill an app container sharing that mount.
- **Host disk total:** Read via `sysinfo::Disks` (matching `TelemetryService`) so `limit_bytes` defaults to host primary disk total when no custom per-container limit is configured.
- **Dev host / non-Docker safety:** If Docker is disconnected, watcher skips sampling cleanly without crashing or generating spurious incidents.

### 4.3 Effective Protection Classification

A container is **effectively protected** if any of the following is true:
1. Operator explicitly set `is_protected = 1` in `storage_policies` (`Protected · Manual`).
2. It matches a managed database container name in `managed_databases.container_name` (note: `sqlite` entries are file-only with no Docker container) (`Protected · Managed DB`).
3. *(Builder Call)* It matches a Compose-bundled or standalone database heuristic on image/name (`postgres`, `postgresql`, `mariadb`, `mysql`, `mongo`, `mongodb`, `redis`, `valkey`, `clickhouse`, `elasticsearch`, `opensearch`, `influxdb`, `timescaledb`, `cockroachdb`) (`Protected · Database`).
4. It is DockDeck itself (`dockdeck`, `homelab-panel`, or self hostname/cgroup ID when containerized) or core infrastructure (`traefik`, `cloudflared`, `tailscaled`) (`Protected · System`).
5. *(Builder Call)* It is **Hermes Agent** (name/image/label containing `hermes`) so DockDeck never stops the alerting/recovery channel itself (`Protected · Agent`).

UI displays the exact protection reason and blocks disabling built-in protection on DB/system/agent containers from both UI and Agent API *(UI still lets the operator set capacity caps and receive alerts on them)*.

### 4.4 Detection Rules & Auto-Stop Logic

Default global parameters (all editable from Storage Watcher policy panel):
- `enabled`: `true`
- `auto_stop_global_enabled`: `true` *(active immediately on first boot for non-protected containers)*
- `sample_interval_secs`: `60` (clamped `30..=300`)
- `deep_scan_interval_secs`: `300` (clamped `120..=1800`)
- `default_emergency_stop_percent`: `95` (clamped `85..=99`)
- `default_burst_mb_per_min`: `100` (clamped `10..=5000`)
- `flood_baseline_multiplier`: `5.0` (clamped `2.0..=50.0`)
- `flood_min_delta_mb`: `150` (minimum total delta over the recent window before baseline ratio can trigger, preventing false alarms when a quiet container jumps from `0.1 MB/min` to `0.6 MB/min`)
- `alert_cooldown_mins`: `15` (minimum time between repeat webhook notifications while a container is still running and breaching)

Evaluation order per container on each sample:
1. **Capacity %:** `capacity_percent = (total_bytes as f64 / effective_limit_bytes as f64) * 100.0`.
   - `>= emergency_stop_percent` (default `95%`): open/update `capacity_emergency` incident (`critical`) and run the **auto-stop decision** below (also using exclusive-only size when shared protected mounts exist).
   - `>= critical_percent` (default `90%`): open/update `capacity_critical` incident (`critical`).
   - `>= warn_percent` (default `80%`): open/update `capacity_warn` incident (`warning`).
   - `< warn_percent - 3%` (hysteresis): auto-resolve open capacity incidents.
2. **Sudden flood anomaly** (only checked on running containers):
   - Compute `growth_mb_per_min` and `delta_mb` over the last ~3 minutes using **auto-stop-eligible bytes** (writable layer + log + non-protected-shared mounts).
   - Compute `baseline_mb_per_min` as the median (robust against prior spikes) positive growth rate across the trailing 1-hour window (excluding the last 3 minutes; requires >= 6 baseline samples).
   - A flood anomaly triggers if **either**:
     - **Hard burst rule:** `growth_mb_per_min >= effective_burst_mb_per_min` (per-container override or `default_burst_mb_per_min`), **OR**
     - **Baseline spike rule:** `delta_mb >= flood_min_delta_mb` AND `growth_mb_per_min >= max(baseline_mb_per_min * flood_baseline_multiplier, 10.0)`.
   - Flood anomaly opens/updates `flood_anomaly` (`critical`) and runs the **auto-stop decision** below.
3. **Auto-stop decision** (when `flood_anomaly` or `capacity_emergency` triggers on a running container):
   - If `grace_until` is in the future (within 5 min after manual `Resume` or Agent `/restart`): keep running, set `action_taken = "alert_only_grace_window"`, still send webhook alert *(Builder Call — prevents instant stop/restart loops)*.
   - Else if `auto_stop_global_enabled && policy.auto_stop_enabled && !effectively_protected`: call `docker.stop_container(&container_id)`, set `action_taken = "auto_stopped"`, log to `activity_logs` with `status = "warn"`.
   - Else if `effectively_protected`: keep running, set `action_taken = "auto_stop_skipped_protected"`.
   - Else (disabled by global or per-container toggle): keep running, set `action_taken = "alert_only"`.
4. **Incident resolution & anti-spam *(Builder Call)*:**
   - Repeat webhooks (`alert_cooldown_mins = 15m`) fire **only** while the container is still running and still breaching. Once an incident reaches `action_taken = "auto_stopped"` and the container stays stopped, repeat webhooks pause automatically so Telegram isn't spammed every 15 minutes.
   - `flood_anomaly` auto-resolves after **15 minutes** of calm growth (neither burst nor baseline rule triggering) while running.
   - Clicking `Resume` in UI or calling Agent `POST /api/agent/v1/containers/{name_or_id}/restart` sets `grace_until = now + 5 min` so operators/Hermes can inspect logs and apply fixes without immediate re-stop.
   - If the alert webhook is not configured yet, `/storage` shows a clear top notice prompting the operator to wire up Hermes Agent / Telegram in Settings (while local protection remains active).

Also feed open storage incidents into `src/services/anomaly.rs` (`detect_anomalies`) so they appear in existing Overview/Telemetry anomaly banners seamlessly.

### 4.5 Outbound Alert Webhook (Hermes Agent → Telegram) *(Builder Call)*

- Uses `reqwest` with a `10s` timeout (single retry on transient 5xx/network error after `2s`).
- Headers:
  - `Content-Type: application/json`
  - `User-Agent: DockDeck-StorageWatcher/1.0`
  - `X-DockDeck-Event: storage.<rule_kind>` (or `storage.test`)
  - `X-DockDeck-Timestamp: <unix_seconds>`
  - `X-DockDeck-Signature-256: sha256=<hex>` — HMAC-SHA256 of `<timestamp>.<raw_json_body>` using `alert_webhook_secret` (when secret is set). Also includes `X-Hub-Signature-256: sha256=<hex>` over raw body for drop-in compatibility with standard HMAC verifiers including Hermes Agent's webhook adapter.
- Payload JSON:
  ```json
  {
    "event": "storage.flood_anomaly",
    "incident_id": 42,
    "severity": "critical",
    "container_name": "media-api",
    "container_id": "abc123def456",
    "project_slug": "media-api",
    "is_protected": false,
    "action_taken": "auto_stopped",
    "storage": {
      "total_bytes": 4939212390,
      "limit_bytes": 5368709120,
      "capacity_percent": 92.0,
      "writable_bytes": 125829120,
      "volumes_bytes": 4519362560,
      "bind_mounts_bytes": 0,
      "log_bytes": 294019072,
      "growth_mb_per_min": 137.4,
      "baseline_mb_per_min": 14.6
    },
    "title": "media-api auto-stopped after sudden write spike",
    "detail": "Grew +412 MB in 3 min (9.4x baseline) — hit 92% of its 5.0 GB cap.",
    "agent_api": {
      "inspect_url": "/api/agent/v1/storage/containers/media-api",
      "logs_url": "/api/agent/v1/containers/media-api/logs?tail=120"
    },
    "occurred_at": "2026-12-27T04:40:00Z"
  }
  ```
- **Security check on webhook URL:** Reject non-`http://`/`https://` schemes, empty hosts, and control characters (note: **do** allow `http://127.0.0.1:8644/...` and private LAN/Tailscale IPs since Hermes Agent normally runs locally on the same VPS!).

### 4.6 Scoped Agent API (`/api/agent/v1/*`) *(Builder Call)*

Separate router group with its **own mandatory Bearer-token middleware** (`Authorization: Bearer dd_ag_...`), verified using constant-time SHA-256 comparison against `agent_api_token_hash` (always enforced even if panel `auth_enabled = false`; returns `401` if missing/invalid, `503` if no token has been generated yet). Rate-limited via existing `state.rate_limiter` (e.g., 60 req/min).

Endpoints:
- `GET /api/agent/v1/storage` — host disk summary + all watched containers with capacity %, breakdown, growth rate, baseline, protection flags, and open incident counts.
- `GET /api/agent/v1/storage/containers/{name_or_id}` — single container storage summary, recent 24h storage samples, policy, and open/recent incidents.
- `GET /api/agent/v1/storage/incidents?status=open` — active/recent storage incidents.
- `GET /api/agent/v1/containers/{name_or_id}/logs?tail=100` — read-only JSON tail of container logs (clamped `1..=500` lines; uses existing `docker.tail_container_logs`).
- `POST /api/agent/v1/containers/{name_or_id}/stop` — stops container **only if not effectively protected** (returns `403` with clear reason if protected); records `actor = "hermes-agent"` in `activity_logs`.
- `POST /api/agent/v1/containers/{name_or_id}/restart` — restarts container **only if not effectively protected** (returns `403` if protected); records `actor = "hermes-agent"` in `activity_logs`.

Every other endpoint (settings, env vars, deploy, delete, exec/terminal, databases, system power, policy changes) is **unreachable** with the Agent token.

### 4.7 Operator API (`/api/v1/storage/*` & `/api/v1/settings/*`)

Protected by existing panel `require_auth`:
- `GET /api/v1/storage` — full storage watcher overview (host disk summary, watcher config, webhook status, container list grouped/labeled by project, open incidents, recent history summary).
- `POST /api/v1/storage/scan` — triggers an immediate fast + deep scan (rate-limited to avoid spam) and returns fresh snapshot.
- `PUT /api/v1/storage/config` — updates global `storage_watcher_config`.
- `PUT /api/v1/storage/policies/{container_name}` — updates per-container limit (`limit_bytes`), `warn_percent`, `critical_percent`, `burst_mb_per_min`, `is_protected`, `auto_stop_enabled`.
- `GET /api/v1/storage/containers/{container_name}/history?hours=24` — time-series samples for trend chart.
- `POST /api/v1/storage/incidents/{id}/acknowledge` — marks an open incident as acknowledged.
- `POST /api/v1/storage/incidents/{id}/resolve` — marks an incident resolved.
- `GET /api/v1/settings/alerts` / `PUT /api/v1/settings/alerts` — read/save webhook URL, secret, enabled flag, plus token metadata (never returns raw token or secret).
- `POST /api/v1/settings/alerts/test-webhook` — sends a `storage.test` signed event and reports HTTP status / error.
- `POST /api/v1/settings/agent-token/rotate` — generates a new `dd_ag_...` token, stores only its SHA-256 hash, and returns the raw token **once**.
- `DELETE /api/v1/settings/agent-token` — revokes the Agent API token immediately.

### 4.8 UI Design (Dedicated `/storage` Route)

Matches `DESIGN.md` and `.agents/rules/design-golden-rules.md` (Warm Graphite dark mode / toned neutral light mode, single-row `h-14` sticky header, `.dd-stage-frame` Vermilion registration pins, sharp left-bar ledger tags, `tabular-nums`, dual-layout desktop table + mobile 3-tier stacked feed at `< 768px`, no bare text action links, custom `<select>` styling, zero overlap).

1. **Sidebar (`AppShell.tsx`):** New **Storage** nav item (`HardDrive` icon from `lucide-react`) right below Telemetry, with an active crimson badge count when open critical storage incidents > 0.
2. **Storage Page (`web/src/pages/StoragePage.tsx`):**
   - Header bar: breadcrumb `Infrastructure > Storage Watcher`, watcher status tag, Hermes webhook status tag (hidden on narrow mobile), and `Scan Now` primary button.
   - KPI strip (4 cards with `3px` top semantic accent rules): Host Disk Used %, Containers Watched (protected vs guarded), Active Flood Alerts, Auto-Stopped Today.
   - Active Incident Banner(s) when open incidents exist (showing container, delta vs baseline, action taken, webhook delivery status, `Inspect Logs` / `Acknowledge` / `Resume` buttons).
   - Filter bar (search via `.nf-input-group`, filter tabs via sliding segmented control: `All`, `Alerts`, `Protected`, `Auto-Stop On`).
   - Dual-layout container table (desktop `hidden md:block`, mobile `block md:hidden` 3-tier feed):
     - App / Container name, state, kind (`app`, `managed db`, `system`, `standalone`).
     - Capacity % readout + horizontal bar (`cyan` normal, `amber` >= warn, `crimson` >= critical).
     - Breakdown (`layer / volumes / logs`).
     - Growth Rate (`+X.X MB/min` vs baseline).
     - Protection tag (`Auto-Stop On`, `Protected · Managed DB`, `Protected · System`, `Protected · Manual`, `Alert Only`).
     - Actions: `Limit` (opens policy modal with limit GB, warn/crit %, burst MB/min, protected toggle, auto-stop toggle), plus semantic lifecycle `Start`/`Stop`/`Restart` as appropriate.
   - Collapsible **Global Watcher Policy** panel (master enable toggle, global auto-stop kill-switch, default burst MB/min, baseline multiplier, cooldown minutes).
3. **Settings Page (`web/src/pages/SettingsPage.tsx`):**
   - New **Hermes Agent & Telegram Alerts** section with two Tier 2 recessed wells:
     - **Alert Webhook:** URL input, optional HMAC secret input, enable toggle, `Save`, `Send Test Alert`, and a `Copy Hermes Config` button copying ready-to-paste `config.yaml` + `.env` snippet for `WEBHOOK_ENABLED=true`, port `8644`, and `deliver: "telegram"`.
     - **Scoped Agent API Token:** Shows active token prefix + created date, scope tags (`storage:read`, `logs:read`, `container:stop/restart (non-protected)`), `Generate / Rotate Token` (displays new token once with copy button), `Revoke`, and `Copy API Guide` (concise curl/endpoint guide Hermes can follow directly).

---

## 5. Module Layout (Backend & Host Helper)

- `migrations/0007_storage_watcher.sql`
- `deploy/dockdeck-sysctl-helper.sh` — add read-only allowlisted subcommands `container-log-size <id>` and `dir-size <path>` (restricted to `/srv/apps/` and `/var/lib/docker/volumes/`).
- `src/services/storage_watcher.rs` — core sampling (fast + deep), policy resolution, protection classification, flood/baseline math (pure unit-testable functions), incident lifecycle, webhook HMAC signer & dispatcher, background watcher loop.
- `src/routes/storage.rs` — operator `/api/v1/storage/*` routes + Settings alert/token routes.
- `src/routes/agent.rs` — dedicated `/api/agent/v1/*` router + mandatory Bearer-token middleware.
- `src/services/docker.rs` — add `list_containers_with_sizes()` (Bollard `size: true` + mounts + `log_path` inspect) and `volume_sizes_map()` helper.
- `src/services/anomaly.rs` — accept optional open `storage_incidents` slice to surface them alongside existing anomalies.
- `src/services/activity.rs` — human-readable labels for `storage_auto_stop`, `storage_alert`, `agent_stop`, `agent_restart`, `webhook_test`, `agent_token_rotate`.
- `src/state.rs`, `src/main.rs`, `src/routes/mod.rs` — wire `StorageWatcherService`, background task, and `/api/agent/v1/*` router.

## 6. Testing & Verification Plan

- **Unit tests (Rust):**
  - Flood detection math: hard burst trigger, baseline multiplier trigger, `flood_min_delta_mb` noise suppression, median baseline robustness against a prior spike, hysteresis auto-resolve.
  - Protection classification: managed DB match, system container match (`dockdeck`, `traefik`, `tailscaled`), manual `is_protected`.
  - HMAC-SHA256 webhook signature format and URL validator (accepting `http://127.0.0.1:8644/...`, rejecting `file://` / empty).
  - Agent Bearer token constant-time verification and scope enforcement (401 on missing/bad token, 403 on protected container stop/restart).
  - SQLite migration + CRUD + 7-day sample pruning against an in-memory SQLite pool.
- **Build & frontend checks:**
  - `cargo test`
  - `cd web && npm run build` (TypeScript + Vite bundle check)
  - Visual check of `/storage` and `/settings` in both Dark and Light modes at desktop and `375px` mobile widths.

---

## 7. Left to the Builder

- Exact container inspect caching duration to minimize Docker socket round-trips on hosts with many containers.
- Whether `volume_sizes_map` parses `docker system df -v --format '{{json .}}'` or falls back to `du -sb` when a mountpoint is accessible — both produce the same `volumes_bytes` field.
- Exact UI layout of the per-container `Limit` modal and inline SVG sparkline for 24h storage history (respecting `design-golden-rules.md` band separation).
- Exact copy of the Hermes `config.yaml` snippet and Agent API quick-reference markdown generated by the copy buttons.
