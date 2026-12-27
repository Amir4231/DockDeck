# Traffic / Rate Limit & DDoS Watcher Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build Cloudflare Tunnel + Traefik v3 traffic watching, per-app rate limiting keyed on `CF-Connecting-IP` (including `custom_compose` override injection), automatic temporary pure-Traefik `403` IP bans, Hermes/Telegram alerting on the shared webhook URL, scoped Agent API ban/unban endpoints, a dedicated `/traffic` UI page, and an updated `README.md`.

**Architecture:** Add migration `0008_traffic_watcher.sql` (`traffic_policies`, `ip_bans`, `traffic_allowlist`, `traffic_incidents`, `traffic_samples`), create `src/services/traffic_watcher.rs` with pure IP extraction, protected-IP/CIDR guards, pure-Traefik `403` YAML generator, access log parser, and sliding-window detection loop (plus Docker network RX/TX deltas), extend `compose_gen.rs` and `deploy.rs` to inject native Traefik v3 `rateLimit` labels across all compose modes, wire operator `/api/v1/traffic/*` and Agent `/api/agent/v1/traffic/*` routes, build `web/src/pages/TrafficPage.tsx`, and document both Storage Watcher and Traffic Watcher (+ Hermes Agent) in `README.md`.

**Tech Stack:** Rust 2024 (Axum 0.8, SQLx SQLite WAL, Bollard 0.18, Reqwest 0.12 — zero new crates), Traefik v3, React + TypeScript + Vite + Tailwind v4 (`web/`).

**Spec:** [docs/superpowers/specs/2026-12-27-traffic-watcher-design.md](../specs/2026-12-27-traffic-watcher-design.md)

## Global Constraints

- **Zero new Cargo or npm dependencies:** Use `std::net::IpAddr`, existing `sqlx`, `bollard`, `reqwest`, `serde_json`, `chrono`.
- **Cloudflare Tunnel real IP safety:** Always prefer `CF-Connecting-IP` → leftmost valid `X-Forwarded-For` → `ClientHost`. Never use `iptables`/`ufw`/`nftables`.
- **Never-ban safety:** Never auto-ban or allow UI/Agent banning of loopback (`127.0.0.0/8`, `::1`), RFC1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), link-local (`169.254.0.0/16`, `fe80::/10`), Tailscale CGNAT (`100.64.0.0/10`), IPv6 ULA (`fc00::/7`), unspecified/multicast, IPv4-mapped IPv6 equivalents (`::ffff:127.0.0.1`), invalid strings, or operator allowlist entries.
- **Pure Traefik v3 blocking:** Render `/srv/dockdeck/traefik/dockdeck-bans.yml` atomically (`.tmp` + rename) using configured `traefik_entrypoint` (default `"web"`), canonical `IpAddr` strings only, `ipAllowList: 192.0.2.255/32`, and `service: noop@internal` (zero hop back to DockDeck).
- **Aligned thresholds:** Default per-app `rate_limit_avg = 20` req/s, `rate_limit_burst = 60`; default `default_ip_ban_threshold_per_min = 600` non-static req/min OR `default_ip_ban_429_threshold_per_min = 100` `429` req/min.
- **Shared webhook URL:** Reuse `alert_webhook_url` and update `build_hermes_config_snippet` to use `{__raw__}` so both storage and traffic alerts work on the same Hermes route.
- **Custom Compose support:** Auto-inject rate-limit labels on `custom_compose` deploys via generated `dockdeck.ratelimit.override.yml`, preserving existing middlewares and leaving user YAML untouched.
- **UI design fidelity:** Follow `DESIGN.md` and `.agents/rules/design-golden-rules.md` (single padding layer inside `AppShell`, left-bar ledger tags, `tabular-nums`, dual-layout desktop table + mobile 3-tier feed, flex `.nf-input-group`).

## Review Focus

1. **Spoofed or malformed `CF-Connecting-IP` containing Traefik rule quotes/backticks/parens (e.g., ``1.2.3.4`) || Host(`*``):** Must be rejected by `IpAddr::from_str` before aggregation or YAML rendering so rule injection is impossible. *(Test in Task 1)*
2. **IPv4-mapped IPv6 protected address (e.g., `::ffff:127.0.0.1`, `::ffff:100.64.0.5`):** Must unwrap to IPv4 and be blocked as protected so it can never be banned. *(Test in Task 1)*
3. **Log rotation / truncation or huge backlog on first attach:** Seeking to EOF on first attach avoids banning IPs from yesterday's logs; detecting `file_len < offset` resets offset to `0` so rotated logs continue being tailed cleanly. *(Test in Task 2)*
4. **`custom_compose` router already has `middlewares: auth@file`:** Override injection must append `<router>-rl` (`auth@file,<router>-rl`) instead of overwriting existing middlewares. *(Test in Task 3)*
5. **Agent API banning a protected/Tailscale/allowlisted IP or issuing an unban:** Protected/allowlisted IPs return `403` and write nothing to `ip_bans` or YAML; valid RFC 5737 public IP (`203.0.113.42`) creates an active ban and unban lifts it cleanly. *(Test in Task 4)*

---

### Task 1: Schema Migration & Pure Traffic Security/Traefik Logic

**Files:**
- Create: `migrations/0008_traffic_watcher.sql`
- Create: `src/services/traffic_watcher.rs` (types, config defaults/clamping, real IP extractor, `is_protected_ip`, CIDR matcher, static asset filter, Traefik JSON access log parser, `render_traefik_bans_yaml`, `build_traefik_setup_snippet`)
- Modify: `src/services/mod.rs` (export `pub mod traffic_watcher;`)
- Modify: `src/services/storage_watcher.rs` (update `build_hermes_config_snippet` to use universal `{__raw__}` prompt for both storage and traffic alerts)

**Interfaces:**
- Produces in `src/services/traffic_watcher.rs`:
  - `pub const TRAFFIC_WATCHER_CONFIG_KEY: &str = "traffic_watcher_config";`
  - `pub struct TrafficWatcherConfig` (with `Default` + `pub fn normalized(&self) -> Self`)
  - `pub struct ParsedAccessLogEntry { pub client_ip: String, pub router_name: String, pub host: String, pub path: String, pub status: u16, pub is_static: bool, pub bytes_sent: u64 }`
  - `pub fn parse_cidr_match(ip: IpAddr, entry: &str) -> bool`
  - `pub fn is_protected_ip(ip: IpAddr, allowlist: &[String]) -> bool`
  - `pub fn extract_real_client_ip(val: &serde_json::Value) -> Option<IpAddr>`
  - `pub fn is_static_asset_path(path: &str) -> bool`
  - `pub fn parse_traefik_access_log_line(line: &str) -> Option<ParsedAccessLogEntry>`
  - `pub fn render_traefik_bans_yaml(active_ips: &[String], entrypoint: &str, allowlist: &[String]) -> String`
  - `pub fn build_traefik_setup_snippet(access_log_path: &str, bans_file_path: &str, entrypoint: &str) -> String`

- [ ] **Step 1: Create `migrations/0008_traffic_watcher.sql`** with all 5 tables and indexes per Spec §4.1 (`rate_limit_avg = 20`, `rate_limit_burst = 60`, `ip_ban_429_threshold_per_min`).
- [ ] **Step 2: Write failing unit tests in `src/services/traffic_watcher.rs`** covering:
  - `test_extract_real_client_ip_precedence_and_injection_rejection`
  - `test_is_protected_ip_ipv4_ipv6_mapped_and_cidr`
  - `test_is_static_asset_path_and_access_log_parser` (ignores `dockdeck-ip-bans@file`)
  - `test_render_traefik_bans_yaml_pure_403_and_sanitization` (empty `http: {}`, valid IP uses `ipAllowList: 192.0.2.255/32` + `noop@internal` + configured entrypoint, rejects injection & protected IPs)
  - `test_migration_0008_in_memory_sqlite`
- [ ] **Step 3: Run `cargo test traffic_watcher` (verify RED)**
- [ ] **Step 4: Implement pure logic + update `build_hermes_config_snippet` to universal `{__raw__}` prompt**
- [ ] **Step 5: Run `cargo test traffic_watcher build_hermes_config_snippet` (verify GREEN)**
- [ ] **Step 6: Commit Task 1**

---

### Task 2: TrafficWatcherService Runtime, Log Tailer, Network I/O Watcher & Ban Sync

**Files:**
- Modify: `src/services/traffic_watcher.rs` (add `TrafficWatcherService`, `LogTailState`, `TrafficWindowStats`, `TrafficPolicyRow`, `IpBanRow`, `AllowlistRow`, `TrafficIncidentRow`, `TrafficOverviewResponse`, `sync_traefik_bans_file`, `create_ban`, `lift_ban`, `spawn_traffic_watcher`)
- Modify: `src/services/activity.rs` (add labels for `traffic_ip_ban`, `traffic_ip_unban`, `traffic_policy_update`, `traffic_allowlist_add`, `traffic_allowlist_remove`, `traffic_incident_ack`, `traffic_incident_resolve`)
- Modify: `src/services/anomaly.rs` (add `append_traffic_anomalies`)
- Modify: `src/services/docker.rs` (add `container_network_bytes(&self) -> Vec<(String, String, u64, u64)>` using one-shot Bollard stats)

**Interfaces:**
- Consumes: Task 1 pure helpers + `StorageWatcherService::dispatch_webhook` for shared Hermes/Telegram webhook alerts
- Produces:
  - `TrafficWatcherService::new(pool, crypto, docker, storage_watcher)`
  - `load_config`, `save_config`, `build_overview`, `list_incidents`, `list_bans`, `list_allowlist`, `add_allowlist`, `remove_allowlist`, `upsert_policy`, `load_project_rate_limit`, `create_ban`, `lift_ban`, `acknowledge_incident`, `resolve_incident`, `get_app_history`, `sync_traefik_bans_file`, `expire_elapsed_bans`, `process_log_lines`, `spawn_traffic_watcher`

- [ ] **Step 1: Write failing unit tests** for log rotation offset reset, IP flood ban (`>= 600` non-static req/min and `>= 100` `429`/min), static asset exclusion, protected IP skip, `activity` labels, and `anomaly` traffic incidents.
- [ ] **Step 2: Run targeted tests (verify RED)**
- [ ] **Step 3: Implement `TrafficWatcherService`, atomic `.tmp` + rename YAML writer, Docker network RX/TX delta tracker, and background loop (15s tick, hourly 7d prune)**
- [ ] **Step 4: Run `cargo test traffic_watcher activity anomaly` (verify GREEN)**
- [ ] **Step 5: Commit Task 2**

---

### Task 3: Traefik v3 `rateLimit` Labels & `custom_compose` Override Injection

**Files:**
- Modify: `src/services/compose_gen.rs` (add `RateLimitOptions` on `ResourceLimits` with `enabled`, `avg`, `burst`; emit `CF-Connecting-IP` keyed Traefik v3 `rateLimit` labels; add `generate_ratelimit_override_yaml(compose_yaml, rate_limit)`)
- Modify: `src/services/deploy.rs` (load project's `traffic_policies` before generating compose/override; for `custom_compose` write `dockdeck.ratelimit.override.yml` and pass it alongside the compose file)

**Interfaces:**
- Produces:
  - `pub struct RateLimitOptions { pub enabled: bool, pub avg: u32, pub burst: u32 }`
  - `pub fn generate_ratelimit_override_yaml(compose_yaml: &str, rl: &RateLimitOptions) -> Option<String>`

- [ ] **Step 1: Write failing unit tests in `src/services/compose_gen.rs`** covering `simple_image` rate-limit labels with `sourcecriterion.requestheadername=CF-Connecting-IP` and `generate_ratelimit_override_yaml` preserving existing `auth@file` middleware (`auth@file,<router>-rl`).
- [ ] **Step 2: Run `cargo test compose_gen` (verify RED)**
- [ ] **Step 3: Implement `RateLimitOptions` label emission and `custom_compose` override injection in `compose_gen.rs` and `deploy.rs`**
- [ ] **Step 4: Run `cargo test compose_gen` (verify GREEN)**
- [ ] **Step 5: Commit Task 3**

---

### Task 4: Operator `/api/v1/traffic/*` Routes, Agent `/api/agent/v1/traffic/*` Routes & Wiring

**Files:**
- Create: `src/routes/traffic.rs` (operator routes under panel `require_auth`)
- Modify: `src/routes/agent.rs` (add `GET /api/agent/v1/traffic`, `GET /api/agent/v1/traffic/incidents`, `POST /api/agent/v1/traffic/bans`, `DELETE /api/agent/v1/traffic/bans/{ip}` with strict `403` on protected/allowlisted IPs)
- Modify: `src/routes/mod.rs`, `src/state.rs`, `src/main.rs`, `src/routes/telemetry.rs` (wire `TrafficWatcherService`, spawn background watcher, append open traffic incidents in `/api/v1/telemetry`)

- [ ] **Step 1: Write failing Axum tests in `src/routes/agent.rs`** covering `403` when banning loopback/Tailscale/allowlisted IP, valid ban + unban lifecycle for `203.0.113.42`, and `401` on bad token.
- [ ] **Step 2: Run `cargo test routes::agent` (verify RED)**
- [ ] **Step 3: Implement `src/routes/traffic.rs`, extend `src/routes/agent.rs`, and wire `state.rs`/`main.rs`/`routes/mod.rs`/`telemetry.rs`**
- [ ] **Step 4: Run full `cargo test` (verify GREEN, 0 warnings)**
- [ ] **Step 5: Commit Task 4**

---

### Task 5: Dedicated `/traffic` UI Page, Sidebar Nav & Settings Scope Update

**Files:**
- Modify: `web/src/lib/api.ts` (add TS interfaces for Traffic Watcher, IP bans, allowlist, policies, incidents)
- Modify: `web/src/components/AppShell.tsx` (add **Traffic & Limits** nav item with `ShieldAlert` icon and crimson critical badge)
- Modify: `web/src/App.tsx` (mount `<Route path="/traffic" ... />`, pass `active_critical_count` to `AppShell`)
- Create: `web/src/pages/TrafficPage.tsx` (single padding layer inside `AppShell`, setup banner with Copy Traefik Config + tunnel-only spoofing warning, 4 KPI cards with `.dd-stage-frame`, active incident banners, sliding tabs `Live IPs | Active Bans | App Rate Limits | Allowlist`, dual-layout desktop table + mobile 3-tier feed, per-app rate-limit modal with RPM sparkline, collapsible Global Traffic Policy panel)
- Modify: `web/src/pages/SettingsPage.tsx` (add `traffic:read/ban` scope `LedgerTag` on the Scoped Agent API Token card)

- [ ] **Step 1: Add TS types and create `TrafficPage.tsx`**
- [ ] **Step 2: Wire `/traffic` in `AppShell.tsx`, `App.tsx`, and update `SettingsPage.tsx` scope chip**
- [ ] **Step 3: Run `cd web && npm run build` (verify clean TS + Vite build)**
- [ ] **Step 4: Commit Task 5**

---

### Task 6: Update `README.md` & Final Verification

**Files:**
- Modify: `README.md` (document Storage Watcher, Traffic / Rate Limit & DDoS Watcher behind Cloudflare Tunnel + Traefik v3, Hermes Agent → Telegram webhook setup, scoped `/api/agent/v1/*` API, updated `dockdeck-sysctl-helper` read-only size checks, and shared `/srv/dockdeck/traefik/` volume setup)

- [ ] **Step 1: Update `README.md` accurately reflecting shipped features**
- [ ] **Step 2: Run full verification (`cargo test` and `cd web && npm run build`)**
- [ ] **Step 3: Commit Task 6**
