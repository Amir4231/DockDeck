# Storage Watcher & Hermes Agent Integration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build per-app and per-container storage watching with capacity %, sudden flood anomaly detection, safe auto-stop protection, HMAC-signed Hermes/Telegram webhooks, a scoped `/api/agent/v1/*` API, a dedicated `/storage` UI page, and Settings integration.

**Architecture:** Extend SQLite with `storage_policies`, `storage_samples`, and `storage_incidents` tables (`0007_storage_watcher.sql`), add narrow read-only size checks to `deploy/dockdeck-sysctl-helper.sh`, and run a background `StorageWatcherService` that performs 60s fast scans (writable layer + JSON log) and 5m deep scans (named volumes + bind mounts), evaluates capacity/flood rules with median baselines and shared-mount safety, auto-stops non-protected runaway containers (active immediately on first boot), and dispatches HMAC-SHA256 webhooks to Hermes Agent → Telegram. Expose operator controls under `/api/v1/storage/*` and `/api/v1/settings/*`, and isolate Hermes Agent under a dedicated `/api/agent/v1/*` router with mandatory constant-time Bearer token auth.

**Tech Stack:** Rust 2024 (Axum 0.8, SQLx SQLite WAL, Bollard 0.18, Sysinfo 0.33, Reqwest 0.12, HMAC/SHA2/Subtle/Hex/Rand — zero new crates), Bash (`deploy/dockdeck-sysctl-helper.sh`), React + TypeScript + Vite + Tailwind v4 (`web/`).

**Spec:** [docs/superpowers/specs/2026-12-27-storage-watcher-design.md](../specs/2026-12-27-storage-watcher-design.md)

## Global Constraints

- **Zero new Cargo or npm dependencies:** Use existing crates (`hmac`, `sha2`, `subtle`, `hex`, `rand`, `reqwest`, `bollard`, `sysinfo`, `sqlx`).
- **No accidental DB/system/agent shutdown:** Never auto-stop — and never allow `/api/agent/v1/*` to stop or restart — containers matching `managed_databases.container_name` (note: `sqlite` has no container), Compose/standalone DB heuristics, `dockdeck`/`homelab-panel`/`traefik`/`cloudflared`/`tailscaled`, `hermes`, or manual `is_protected = 1`.
- **Auto-stop active immediately on first boot:** Default `storage_watcher_config.enabled = true`, `auto_stop_global_enabled = true`, `auto_stop_enabled = 1` on non-protected containers, `default_emergency_stop_percent = 95`.
- **Helper safety:** `deploy/dockdeck-sysctl-helper.sh` new subcommands (`container-log-size`, `dir-size`) are strictly read-only, validate container IDs (`^[0-9a-f]{12,64}$`), canonicalize paths, reject symlinks/traversal, allow only `/srv/apps/` and `/var/lib/docker/volumes/`, and bound `du` with `timeout 5`.
- **Auth boundary:** `/api/agent/v1/*` ALWAYS enforces Bearer token authentication (even when panel `auth_enabled = false`), returns `503` when no token exists and `401` on invalid/missing tokens, and is never granted access to `/api/v1/*`.
- **Webhook safety:** Allow `http://` and `https://` including `http://127.0.0.1:8644/...` and LAN/Tailscale hosts; reject non-HTTP schemes, empty hosts, and control characters.
- **UI design fidelity:** Follow `DESIGN.md` and `.agents/rules/design-golden-rules.md` (Warm Graphite dark mode / toned neutral light mode, single-row `h-14` header, `.dd-stage-frame` pins, left-bar ledger tags, `tabular-nums`, dual-layout desktop table + mobile 3-tier feed at `< 768px`, flex `.nf-input-group` icon inputs, custom CSS inside `@layer components`).
- **Git hygiene:** Check `git config user.name` and `git config user.email` before any commit; stop and ask if missing or untrusted.

## Review Focus

1. **Docker container name with leading `/` or duplicate container ID prefix after recreate:** Docker API returns names like `"/media-api"` — normalizing by stripping leading `'/'` ensures `storage_policies` and `managed_databases.container_name` match cleanly across container recreates. *(Test in Task 1)*
2. **Symlink escape or path traversal passed to `dir-size` / `container-log-size`:** A path like `/srv/apps/../etc` or a symlink pointing outside `/srv/apps/` must be rejected before `du`/`stat` runs. *(Test in Task 2)*
3. **Quiet container noise & missing baseline on first boot:** A container with only 2 samples jumping from `0.1 MB/min` to `0.6 MB/min` must NOT trigger `flood_anomaly`, while a genuine `>= 100 MB/min` hard burst MUST still trigger immediately even without 6 baseline samples. *(Test in Task 1)*
4. **Already-stopped container spamming Telegram webhooks:** Once a `flood_anomaly` or `capacity_emergency` triggers `action_taken = "auto_stopped"` and the container stays stopped, `should_send_webhook` must return `false` on subsequent polls even after `alert_cooldown_mins` elapses. *(Test in Task 3)*
5. **Agent API called with valid token when panel `auth_enabled = false`, vs. missing token, vs. protected container:** Missing token returns `401` even when panel login is off; valid token stopping a DB/Hermes/DockDeck container returns `403` and leaves the container running. *(Test in Task 4)*

---

### Task 1: Schema Migration & Pure Storage Watcher Logic

**Files:**
- Create: `migrations/0007_storage_watcher.sql`
- Create: `src/services/storage_watcher.rs` (types, config defaults/clamping, container name normalization, protection classifier, pure flood/capacity evaluator, shared-mount exclusion, webhook URL validator, HMAC-SHA256 signer, Agent token generator & constant-time verifier)
- Modify: `src/services/mod.rs` (export `pub mod storage_watcher;`)

**Interfaces:**
- Produces in `src/services/storage_watcher.rs`:
  - `pub const STORAGE_WATCHER_CONFIG_KEY: &str = "storage_watcher_config";`
  - `pub const ALERT_WEBHOOK_URL_KEY: &str = "alert_webhook_url";`
  - `pub const ALERT_WEBHOOK_SECRET_KEY: &str = "alert_webhook_secret";`
  - `pub const ALERT_WEBHOOK_ENABLED_KEY: &str = "alert_webhook_enabled";`
  - `pub const AGENT_TOKEN_HASH_KEY: &str = "agent_api_token_hash";`
  - `pub const AGENT_TOKEN_PREFIX_KEY: &str = "agent_api_token_prefix";`
  - `pub const AGENT_TOKEN_CREATED_KEY: &str = "agent_api_token_created_at";`
  - `pub struct StorageWatcherConfig` (`enabled: bool`, `auto_stop_global_enabled: bool`, `sample_interval_secs: u64`, `deep_scan_interval_secs: u64`, `default_emergency_stop_percent: u8`, `default_burst_mb_per_min: u64`, `flood_baseline_multiplier: f64`, `flood_min_delta_mb: f64`, `alert_cooldown_mins: u64`) with `Default` and `pub fn normalized(&self) -> Self`
  - `pub struct StoragePolicyRow` (mirrors `storage_policies` table, `#[derive(FromRow, Serialize, Deserialize, Clone)]`)
  - `pub struct StorageSamplePoint` (`recorded_at: String`, `total_bytes: i64`, `eligible_bytes: i64`)
  - `pub enum ProtectionReason { Manual, ManagedDb, DatabaseHeuristic, System, Agent }` with `pub fn label(&self) -> &'static str`
  - `pub fn normalize_container_name(raw: &str) -> String`
  - `pub fn classify_protection(name: &str, image: &str, labels: &HashMap<String, String>, managed_db_names: &HashSet<String>, manual_protected: bool) -> Option<ProtectionReason>`
  - `pub struct GrowthMetrics { pub growth_mb_per_min: f64, pub delta_mb: f64, pub baseline_mb_per_min: f64, pub has_baseline: bool }`
  - `pub fn compute_growth_metrics(samples: &[StorageSamplePoint], now_bytes: i64, now_rfc3339: &str) -> GrowthMetrics`
  - `pub struct RuleEvaluation { pub capacity_rule: Option<&'static str>, pub flood_triggered: bool, pub capacity_percent: f64, pub should_auto_stop: bool, pub resolve_capacity: bool, pub calm_for_flood_resolve: bool }`
  - `pub fn evaluate_container_rules(cfg: &StorageWatcherConfig, policy: &StoragePolicyRow, total_bytes: i64, eligible_bytes: i64, host_total_bytes: i64, growth: &GrowthMetrics, is_running: bool, is_protected: bool, in_grace_window: bool) -> RuleEvaluation`
  - `pub fn validate_webhook_url(url: &str) -> AppResult<String>`
  - `pub fn compute_webhook_signatures(secret: &str, timestamp_secs: i64, raw_body: &str) -> (String, String)` (returns `(dockdeck_sig, hub_sig)` both prefixed with `sha256=`)
  - `pub fn generate_agent_token() -> (String, String, String)` (returns `(raw_token, sha256_hex, prefix)` where `raw_token` starts with `dd_ag_`)
  - `pub fn verify_agent_token(presented: &str, expected_hash_hex: &str) -> bool` (constant-time `subtle::ConstantTimeEq`)

- [ ] **Step 1: Create `migrations/0007_storage_watcher.sql`**

  Define `storage_policies`, `storage_samples`, `storage_incidents` and indexes exactly as specified in Spec §4.1 (including `emergency_stop_percent INTEGER NOT NULL DEFAULT 95`, `grace_until TEXT`, and `rule_kind IN ('capacity_warn', 'capacity_critical', 'capacity_emergency', 'flood_anomaly')`).

- [ ] **Step 2: Write unit tests in `src/services/storage_watcher.rs`**

  Cover:
  - `test_normalize_container_name_strips_leading_slash` (`"/media-api"` → `"media-api"`)
  - `test_classify_protection_covers_db_system_hermes_and_manual` (asserts `managed_databases` name, Compose `postgres:16-alpine` image, `dockdeck`/`traefik`/`cloudflared`/`tailscaled`, `hermes-agent`, manual flag return `Some(...)`, while `portfolio-web` returns `None`)
  - `test_growth_and_flood_hard_burst_without_baseline` (2 samples with `+350 MB` over 3 min triggers `flood_triggered = true` and `should_auto_stop = true` on non-protected container)
  - `test_growth_noise_suppression_low_delta` (`0.1 → 0.6 MB/min` with only `1.5 MB` delta and `flood_min_delta_mb = 150.0` returns `flood_triggered = false`)
  - `test_median_baseline_resists_prior_spike` (trailing 1h with one `500 MB/min` outlier and mostly `5 MB/min` keeps `baseline_mb_per_min` near `5.0`)
  - `test_capacity_emergency_auto_stops_and_grace_window_blocks_stop` (`96%` on non-protected running container sets `capacity_rule = Some("capacity_emergency")` and `should_auto_stop = true`; same input with `in_grace_window = true` sets `should_auto_stop = false`)
  - `test_protected_container_never_auto_stops` (both `flood_triggered` and `capacity_emergency` yield `should_auto_stop = false`)
  - `test_shared_protected_mount_excluded_from_eligible_bytes` (display `capacity_percent` uses `total_bytes`, flood/auto-stop evaluation uses `eligible_bytes`)
  - `test_capacity_hysteresis_auto_resolve` (`76%` with `warn_percent = 80` sets `resolve_capacity = true`; `78%` stays `false`)
  - `test_validate_webhook_url` (accepts `http://127.0.0.1:8644/webhooks/dockdeck-storage` and `https://example.com/hook`; rejects `file:///etc/passwd`, `""`, `"http://host\nheader"`)
  - `test_webhook_hmac_signatures_deterministic` (matches known HMAC-SHA256 hex for `<ts>.<body>` and `<body>`)
  - `test_agent_token_generate_and_constant_time_verify` (starts with `dd_ag_`, valid verifies `true`, wrong char verifies `false`, empty verifies `false`)
  - `test_migration_0007_in_memory_sqlite` (runs `sqlx::migrate!("./migrations")` on `sqlite::memory:`, inserts/reads policy, sample, incident)

- [ ] **Step 3: Run `cargo test storage_watcher` to verify failure before implementation**

  Expected: compile error / missing module `storage_watcher`.

- [ ] **Step 4: Implement migration + pure functions in `src/services/storage_watcher.rs` and export in `src/services/mod.rs`**

  Clamp config fields inside `normalized()`: `sample_interval_secs` `30..=300`, `deep_scan_interval_secs` `120..=1800`, `default_emergency_stop_percent` `85..=99`, `default_burst_mb_per_min` `10..=5000`, `flood_baseline_multiplier` `2.0..=50.0`, `flood_min_delta_mb` `10.0..=5000.0`, `alert_cooldown_mins` `1..=1440`.

- [ ] **Step 5: Run `cargo test storage_watcher`**

  Expected: PASS (all Task 1 tests green).

- [ ] **Step 6: Check git identity and commit Task 1** (only if git identity is valid; otherwise leave uncommitted and note it).

---

### Task 2: Read-Only Root Helper Subcommands & Docker Size Inspection

**Files:**
- Modify: `deploy/dockdeck-sysctl-helper.sh` (add `container-log-size` and `dir-size` subcommands at end of `case "$CMD" in`)
- Modify: `src/services/system_control.rs` (add `measure_container_log_size(&self, container_id: &str) -> Option<u64>` and `measure_dir_size(&self, path: &str) -> Option<u64>`)
- Modify: `src/services/docker.rs` (add `ContainerMountInfo`, `ContainerStorageRaw`, `list_containers_with_sizes(&self) -> Result<Vec<ContainerStorageRaw>>`, `volume_sizes_map(&self) -> HashMap<String, u64>`)

**Interfaces:**
- Consumes: `SystemControlService::run_helper` in `src/services/system_control.rs`
- Produces:
  - Helper CLI:
    - `dockdeck-sysctl-helper container-log-size <id>` — validates `^[0-9a-f]{12,64}$`, finds exact matching container dir under `/var/lib/docker/containers/`, verifies `<dir>/<id>-json.log` is a regular non-symlink file, prints `stat -c %s`.
    - `dockdeck-sysctl-helper dir-size <path>` — uses `realpath -e -- "$PATH_ARG"` to resolve symlinks, checks resolved path starts with `/srv/apps/` or `/var/lib/docker/volumes/` (rejects `/`, `/proc`, `/sys`, `/dev`, traversal), runs `timeout 5 du -sx --block-size=1 -- "$RESOLVED" | cut -f1`.
  - `src/services/system_control.rs`:
    - `pub async fn measure_container_log_size(&self, container_id: &str) -> Option<u64>`
    - `pub async fn measure_dir_size(&self, path: &str) -> Option<u64>`
    - `pub fn validate_container_id_hex(id: &str) -> AppResult<()>`
    - `pub fn validate_allowlisted_dir_path(path: &str) -> AppResult<()>`
  - `src/services/docker.rs`:
    - `pub struct ContainerMountInfo { pub mount_type: String, pub name: String, pub source: String, pub destination: String }`
    - `pub struct ContainerStorageRaw { pub id: String, pub name: String, pub image: String, pub project_slug: String, pub state: String, pub is_running: bool, pub labels: HashMap<String, String>, pub writable_bytes: u64, pub log_path: Option<String>, pub mounts: Vec<ContainerMountInfo> }`
    - `pub async fn list_containers_with_sizes(&self) -> Result<Vec<ContainerStorageRaw>>`
    - `pub async fn volume_sizes_map(&self) -> HashMap<String, u64>`
    - `pub fn parse_docker_volume_df_lines(stdout: &str) -> HashMap<String, u64>` (pure parser for `docker system df -v --format '{{json .}}'` `Volumes` array or line-delimited JSON + human size parser like `"1.25GB"`, `"412MB"`, `"0B"`)

- [ ] **Step 1: Write unit tests for validators and Docker volume size parser**

  In `src/services/system_control.rs` tests:
  - `test_validate_container_id_hex` (accepts 12 & 64 lowercase hex chars; rejects `../`, uppercase/spaces, short strings)
  - `test_validate_allowlisted_dir_path` (accepts `/srv/apps/_databases/pg/data` and `/var/lib/docker/volumes/myvol/_data`; rejects `/srv/apps/../etc`, `/home/amir/data`, `/`, `/proc/1`, empty)
  In `src/services/docker.rs` tests:
  - `test_parse_docker_volume_df_lines` (parses JSON output with `B`, `kB`/`KB`, `MB`, `GB`, `GiB` suffixes accurately into byte counts)

- [ ] **Step 2: Run targeted tests to verify failure**

  Run: `cargo test validate_container_id_hex validate_allowlisted_dir_path parse_docker_volume_df_lines`
  Expected: FAIL (functions not defined).

- [ ] **Step 3: Implement helper subcommands in `deploy/dockdeck-sysctl-helper.sh`**

  Add `container-log-size` and `dir-size` cases with strict regex, symlink rejection (`! -L`), `realpath -e`, prefix check against `/srv/apps/` and `/var/lib/docker/volumes/`, and `timeout 5 du -sx --block-size=1`. Validate shell syntax with `bash -n deploy/dockdeck-sysctl-helper.sh` (using Git Bash on Windows).

- [ ] **Step 4: Implement Rust validators, `SystemControlService::measure_*` helpers, and `DockerService::list_containers_with_sizes` + `volume_sizes_map`**

  Note: `list_containers_with_sizes` calls Bollard `list_containers` with `all: true, size: true`, normalizes container names by stripping leading `'/'`, and calls `inspect_container` (cached by container ID in Task 3 or directly) to retrieve `log_path` and `mounts`. Returns `0` / `None` cleanly on non-Linux or older helper versions without failing the scan.

- [ ] **Step 5: Run tests and helper syntax check**

  Run: `cargo test validate_container_id_hex validate_allowlisted_dir_path parse_docker_volume_df_lines`
  And: `& "C:\Program Files\Git\bin\bash.exe" -n deploy/dockdeck-sysctl-helper.sh`
  Expected: PASS.

- [ ] **Step 6: Commit Task 2**

---

### Task 3: Watcher Runtime, Auto-Stop, Incident Lifecycle, Webhook Dispatcher & Activity/Anomaly Integration

**Files:**
- Modify: `src/services/storage_watcher.rs` (add `StorageWatcherService`, DB load/save helpers, `run_scan(&self, force_deep: bool)`, `should_send_webhook`, `dispatch_webhook`, `build_hermes_config_snippet`, `build_agent_api_guide`, `spawn_storage_watcher`)
- Modify: `src/services/activity.rs` (add human-readable labels for `storage_auto_stop`, `storage_alert`, `storage_policy_update`, `storage_incident_ack`, `storage_incident_resolve`, `agent_stop`, `agent_restart`, `webhook_test`, `agent_token_rotate`, `agent_token_revoke`, and actor `"hermes-agent"` → `"Hermes Agent"`)
- Modify: `src/services/anomaly.rs` (accept open storage incidents via `append_storage_anomalies` helper so existing callers don't break)

**Interfaces:**
- Consumes: Task 1 pure functions + Task 2 `DockerService` & `SystemControlService` methods
- Produces in `src/services/storage_watcher.rs`:
  - `#[derive(Clone)] pub struct StorageWatcherService`
  - `pub fn new(pool: SqlitePool, crypto: CryptoService, docker: DockerService, sysctl: SystemControlService) -> Self`
  - `pub async fn load_config(&self) -> StorageWatcherConfig`
  - `pub async fn save_config(&self, cfg: &StorageWatcherConfig) -> AppResult<StorageWatcherConfig>`
  - `pub async fn run_scan(&self, force_deep: bool) -> AppResult<StorageOverviewResponse>`
  - `pub async fn build_overview(&self) -> StorageOverviewResponse`
  - `pub async fn get_container_detail(&self, name_or_id: &str, hours: i64) -> AppResult<ContainerStorageDetail>`
  - `pub async fn list_incidents(&self, status_filter: Option<&str>) -> Vec<StorageIncidentRow>`
  - `pub async fn upsert_policy(&self, container_name: &str, payload: UpdatePolicyPayload) -> AppResult<StoragePolicyRow>`
  - `pub async fn acknowledge_incident(&self, id: i64) -> AppResult<()>`
  - `pub async fn resolve_incident(&self, id: i64) -> AppResult<()>`
  - `pub async fn grant_grace_window(&self, container_name: &str, minutes: i64) -> AppResult<()>`
  - `pub async fn send_test_webhook(&self) -> AppResult<WebhookDeliveryResult>`
  - `pub fn should_send_webhook(rule_kind: &str, action_taken: &str, container_is_running: bool, is_new: bool, escalated: bool, just_auto_stopped: bool, last_notified_at: Option<&str>, cooldown_mins: u64, now: DateTime<Utc>) -> bool`
  - `pub fn spawn_storage_watcher(service: StorageWatcherService)`
  - `pub fn build_hermes_config_snippet(webhook_url: &str) -> String`
  - `pub fn build_agent_api_guide(panel_url: &str) -> String`

- [ ] **Step 1: Write unit tests for `should_send_webhook` and incident lifecycle**

  Add tests in `src/services/storage_watcher.rs`:
  - `test_should_send_webhook_stops_spam_after_auto_stop` (new `auto_stopped` returns `true`; subsequent poll with `container_is_running = false`, `action_taken = "auto_stopped"` past cooldown returns `false`)
  - `test_should_send_webhook_cooldown_and_escalation` (ongoing running incident suppresses inside cooldown, fires after cooldown, fires immediately on escalation `warning` → `critical`)
  - `test_activity_labels_for_storage_and_hermes` in `src/services/activity.rs` (verifies `storage_auto_stop` → `"Storage Auto-Stop"` and actor `"hermes-agent"` → `"Hermes Agent"`)
  - `test_storage_incidents_surface_in_anomaly_list` in `src/services/anomaly.rs`

- [ ] **Step 2: Run targeted tests to verify failure**

  Run: `cargo test should_send_webhook test_activity_labels_for_storage test_storage_incidents_surface`
  Expected: FAIL.

- [ ] **Step 3: Implement `StorageWatcherService`, background loop, webhook dispatcher (10s timeout + 1 retry after 2s on 5xx/network error), shared-mount tracking, and 7-day sample pruning**

  Also expose `helper_storage_supported: bool` in `StorageOverviewResponse` so the UI shows a gentle notice if `container-log-size` isn't available yet on the host helper, and `webhook_configured: bool` so the UI reminds the operator to wire Hermes/Telegram if missing.

- [ ] **Step 4: Run tests**

  Run: `cargo test storage_watcher activity anomaly`
  Expected: PASS.

- [ ] **Step 5: Commit Task 3**

---

### Task 4: Operator Routes, Scoped Agent API (`/api/agent/v1/*`) & App Wiring

**Files:**
- Create: `src/routes/storage.rs` (operator `/api/v1/storage/*` + `/api/v1/settings/alerts*` + `/api/v1/settings/agent-token*`)
- Create: `src/routes/agent.rs` (isolated `/api/agent/v1/*` router + mandatory Bearer-token middleware + rate limiting)
- Modify: `src/routes/mod.rs` (export `storage`, `agent`; mount operator routes inside `standard_routes`; mount `/api/agent/v1/*` on top-level router with `agent::require_agent_token`)
- Modify: `src/state.rs` (add `pub storage_watcher: StorageWatcherService`)
- Modify: `src/main.rs` (call `services::storage_watcher::spawn_storage_watcher(state.storage_watcher.clone());`)
- Modify: `src/routes/containers.rs` / `src/routes/telemetry.rs` (grant 5m grace window on manual `start`/`restart` of a previously auto-stopped container; surface open storage incidents in `GET /api/v1/telemetry`)

**Interfaces:**
- Consumes: `StorageWatcherService` from Task 3
- Produces HTTP endpoints:
  - Operator (protected by panel `require_auth`):
    - `GET /api/v1/storage`
    - `POST /api/v1/storage/scan`
    - `PUT /api/v1/storage/config`
    - `PUT /api/v1/storage/policies/{container_name}`
    - `GET /api/v1/storage/containers/{container_name}/history`
    - `POST /api/v1/storage/incidents/{id}/acknowledge`
    - `POST /api/v1/storage/incidents/{id}/resolve`
    - `GET /api/v1/settings/alerts` / `PUT /api/v1/settings/alerts`
    - `POST /api/v1/settings/alerts/test-webhook`
    - `POST /api/v1/settings/agent-token/rotate`
    - `DELETE /api/v1/settings/agent-token`
  - Scoped Agent API (ALWAYS requires `Authorization: Bearer dd_ag_...`, rate limited 60 req/min):
    - `GET /api/agent/v1/storage`
    - `GET /api/agent/v1/storage/containers/{name_or_id}`
    - `GET /api/agent/v1/storage/incidents`
    - `GET /api/agent/v1/containers/{name_or_id}/logs` (`tail` clamped `1..=500`)
    - `POST /api/agent/v1/containers/{name_or_id}/stop` (403 if effectively protected; logs `actor = "hermes-agent"`)
    - `POST /api/agent/v1/containers/{name_or_id}/restart` (403 if effectively protected; grants 5m grace window; logs `actor = "hermes-agent"`)

- [ ] **Step 1: Write Axum handler/middleware tests in `src/routes/agent.rs`**

  Using `tower::ServiceExt::oneshot` against `build_router(state)` with in-memory SQLite and `auth_enabled = false`:
  - `test_agent_api_returns_503_when_no_token_configured`
  - `test_agent_api_returns_401_on_missing_or_wrong_bearer_token_even_when_panel_auth_disabled`
  - `test_agent_api_rejects_access_to_admin_routes` (Bearer token on `/api/v1/settings` does not bypass panel auth when `auth_enabled = true`)
  - `test_agent_api_blocks_stop_on_protected_container_with_403` (for `dockdeck` / `hermes-agent` / `postgres` returns 403 JSON with clear protection reason)

- [ ] **Step 2: Run tests to verify failure**

  Run: `cargo test routes::agent`
  Expected: FAIL.

- [ ] **Step 3: Implement `src/routes/storage.rs`, `src/routes/agent.rs`, and wire `state.rs`, `main.rs`, `routes/mod.rs`, `telemetry.rs`, `containers.rs`**

- [ ] **Step 4: Run full Rust test suite & check build**

  Run: `cargo test`
  Expected: PASS (all unit + integration tests green, zero errors).

- [ ] **Step 5: Commit Task 4**

---

### Task 5: Dedicated `/storage` Frontend Page & Sidebar Navigation

**Files:**
- Modify: `web/src/lib/api.ts` (add TS interfaces for `StorageOverviewResponse`, `ContainerStorageItem`, `StorageIncident`, `StoragePolicy`, `StorageWatcherConfig`, `AlertSettings`, `AgentTokenRotateResponse`, `formatBytes`)
- Modify: `web/src/components/AppShell.tsx` (add **Storage** nav item with `HardDrive` icon right below Telemetry and optional critical incident badge)
- Modify: `web/src/App.tsx` (add `<Route path="/storage" element={<StoragePage />} />`, pass open critical storage alert count to `AppShell`)
- Create: `web/src/pages/StoragePage.tsx` (KPI strip with `.dd-stage-frame` pins, webhook-not-configured notice & helper-update notice when applicable, active flood/emergency alert banners with `Inspect Logs` / `Acknowledge` / `Resume`, search via `.nf-input-group`, sliding segmented filter tabs `All | Alerts | Protected | Auto-Stop On`, dual-layout desktop table + mobile 3-tier feed, per-container `Limit` modal with capacity cap/warn/crit/emergency/burst/protected/auto-stop controls and 24h inline SVG history chart respecting band separation, collapsible Global Watcher Policy panel)

**Interfaces:**
- Consumes: Task 4 `/api/v1/storage*` endpoints

- [ ] **Step 1: Add TypeScript API types & byte-formatting helper in `web/src/lib/api.ts`**
- [ ] **Step 2: Implement `web/src/pages/StoragePage.tsx` adhering strictly to `DESIGN.md` and `.agents/rules/design-golden-rules.md`**
- [ ] **Step 3: Wire `/storage` route and sidebar item in `AppShell.tsx` and `App.tsx`**
- [ ] **Step 4: Build frontend to verify zero TypeScript/Vite errors**

  Run: `cd web && npm run build`
  Expected: PASS with clean bundle output.

- [ ] **Step 5: Commit Task 5**

---

### Task 6: Settings "Hermes Agent & Telegram Alerts" Panel & Final Verification

**Files:**
- Modify: `web/src/pages/SettingsPage.tsx` (add **Hermes Agent & Telegram Alerts** section with two Tier 2 recessed wells: Alert Webhook config/save/test/Copy Hermes Config, and Scoped Agent API Token status/rotate/revoke/Copy API Guide; show freshly rotated token once with explicit copy-now notice)

**Interfaces:**
- Consumes: Task 4 `/api/v1/settings/alerts*` and `/api/v1/settings/agent-token*` endpoints

- [ ] **Step 1: Add Hermes Agent & Telegram Alerts section to `web/src/pages/SettingsPage.tsx`**
- [ ] **Step 2: Build frontend and Rust release check**

  Run: `cd web && npm run build; Set-Location ..; cargo test`
  Expected: PASS with zero errors.

- [ ] **Step 3: Final verification against design golden rules**

  Verify `/storage` and `/settings` render cleanly (Light & Dark modes, desktop + `375px` mobile, zero unlayered CSS issues, `shrink-0` icons, custom `<select>` chevron, `tabular-nums`, semantic button colors).

- [ ] **Step 4: Commit Task 6**
