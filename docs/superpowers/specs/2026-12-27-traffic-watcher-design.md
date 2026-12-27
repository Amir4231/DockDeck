# Traffic / Rate Limit & DDoS Watcher — Design Spec

**Date:** 2026-12-27
**Status:** Approved
**Scope:** Project 2 of 2 (follows Storage Watcher & Hermes Agent Integration).

---

## 1. Intent & Why

The operator runs apps on a single VPS exposed to the internet via **Cloudflare Tunnel (`cloudflared`)** → **Traefik v3** → Docker containers, with no WAF, Fail2ban, or extra proxy layer in front of Traefik.

They want to catch **unusual traffic** (sudden request floods, aggressive scraping, error storms, or volumetric container RX/TX spikes), **rate-limit per app** without slowing down normal users, **automatically and temporarily block offending public IPs**, receive alerts on **Hermes Agent → Telegram**, and let Hermes inspect traffic/bans and manually ban or unban public IPs when instructed on Telegram.

Because traffic enters through **Cloudflare Tunnel**, every packet arrives from `cloudflared` (localhost / Docker bridge IP). Kernel firewalls (`iptables`/`ufw`/`nftables`) cannot see real visitor IPs and would block the tunnel itself. Therefore, v1 operates strictly at the **Traefik v3 HTTP layer + Docker network stats layer**, extracting real visitor IPs from `CF-Connecting-IP` (falling back to `X-Forwarded-For` → `ClientHost`) and keeping everything local to Traefik + DockDeck (no Cloudflare API token in v1).

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- Track **real visitor IPs** from Traefik v3 JSON access logs (`CF-Connecting-IP` → `X-Forwarded-For` → `ClientHost`) to measure per-app req/s, per-IP request bursts, and `4xx`/`5xx`/`429` error spikes against a rolling median baseline.
- Track **per-container network I/O** (RX/TX bytes/sec) via Docker stats so volumetric spikes are still detected even before Traefik JSON access logging is configured.
- Generate native **Traefik v3 `rateLimit` middleware** labels keyed on `sourceCriterion.requestHeaderName=CF-Connecting-IP` in `compose_gen.rs` so each visitor gets an independent bucket per app (configurable avg req/s + burst).
- Automatically apply **temporary IP bans** (default `30 min`) by atomically writing a high-priority Traefik v3 dynamic YAML rule under `/srv/dockdeck/traefik/dockdeck-bans.yml` (already writable under `deploy/homelab-panel.service` `ReadWritePaths=/srv/dockdeck`) matching banned `CF-Connecting-IP` values → blocked natively inside Traefik with HTTP **`403 Forbidden`** (`ipAllowList: 192.0.2.255/32` + `service: noop@internal`, zero hop back to DockDeck, zero extra exposed ports).
- Provide strict **un-bannable safety guards** — never auto-ban and never allow the UI or Agent API to ban loopback (`127.0.0.0/8`, `::1`), RFC1918 private LAN (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), Tailscale CGNAT (`100.64.0.0/10`), IPv6 link-local/ULA (`fe80::/10`, `fc00::/7`), invalid/malformed strings, or operator-allowlisted IPs/CIDRs.
- Reuse the **same** Hermes Agent → Telegram HMAC webhook URL (`alert_webhook_url`, updating the Hermes config snippet to handle both storage and traffic alerts via `{__raw__}`) and **scoped `/api/agent/v1/*` Bearer token**, extending the Agent API with read-only traffic inspection plus `POST /api/agent/v1/traffic/bans` and `DELETE /api/agent/v1/traffic/bans/{ip}` (public IPs only, non-allowlisted).
- Provide a dedicated **Traffic & Rate Limit** (`/traffic`) sidebar page matching DockDeck's **Achromatic Carbon & Registration Hairline** design system (`DESIGN.md` and `.agents/rules/design-golden-rules.md`), with copy-paste Traefik static config snippets for enabling JSON access logs and the dynamic file provider.

### Non-Goals
- Cloudflare API / WAF edge blocking (deferred — v1 is strictly local to Traefik + DockDeck).
- Kernel firewall (`iptables` / `nftables` / `ufw`) blocking (incompatible with `cloudflared` source IPs).
- Deep HTTP body inspection / SQLi / XSS WAF signatures.
- GeoIP blocking or bot/CAPTCHA challenges.
- Modifying Traefik's static `traefik.yml` automatically on the host (DockDeck provides a clear copy-paste snippet + status check instead of risking breaking live routing).

### Anti-Goals (Failure even if technically working)
- **Locking out the operator or breaking the tunnel:** Banning `127.0.0.1`, `cloudflared`, Docker bridge IPs, Tailscale `100.64.0.0/10`, or an allowlisted IP would take down access.
- **Sharing one rate-limit bucket across all visitors:** Configuring Traefik `rateLimit` without `sourceCriterion.requestHeaderName=CF-Connecting-IP` would throttle every legitimate user through Cloudflare Tunnel when one attacker floods the app.
- **YAML / Traefik rule injection:** Writing an unvalidated `CF-Connecting-IP` header value directly into Traefik's dynamic YAML file could break all routing or inject arbitrary rules. Only canonical parsed `std::net::IpAddr` values may ever be written.
- **Alert spam:** Firing repeated Telegram webhooks for every single request or every poll while an IP is already banned.

---

## 3. User-Confirmed Decisions

| Decision | Choice |
|---|---|
| Upstream setup | **Cloudflare Tunnel (`cloudflared`)** → **Traefik v3** → Docker apps (no WAF/Fail2ban) |
| Primary goal | Catch **unusual traffic** |
| Response mode | **Rate-limit per app + alert on Hermes/Telegram + automatically temporarily block offending IPs** |
| Ban blocking mechanism | **Traefik-native `403 Forbidden`** (`ipAllowList` + `noop@internal`) with shared files under `/srv/dockdeck/traefik/` |
| Alert webhook URL | **Reuse the same** `alert_webhook_url` (universal `{__raw__}` Hermes prompt for storage + traffic alerts) |
| Custom Compose projects | **Auto-inject rate-limit labels on deploy** via generated override file (leaves hand-written compose untouched) |
| v1 scope | **Local to Traefik + DockDeck** (no Cloudflare API token in v1) |
| Hermes Agent permissions | Read traffic spikes & bans **plus** manually **ban and unban public IPs** via Telegram |

---

## 4. Technical Design (Builder Calls Marked)

### 4.1 Database Schema (`migrations/0008_traffic_watcher.sql`)

Four tables + indexes following SQLite WAL conventions:

1. **`traffic_policies`** — per-project rate-limit & anomaly overrides (`project_slug UNIQUE NOT NULL`):
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `project_slug TEXT NOT NULL UNIQUE`
   - `rate_limit_enabled INTEGER NOT NULL DEFAULT 1`
   - `rate_limit_avg INTEGER NOT NULL DEFAULT 20` *(avg requests/sec per `CF-Connecting-IP`)*
   - `rate_limit_burst INTEGER NOT NULL DEFAULT 60` *(burst allowance)*
   - `ip_ban_threshold_per_min INTEGER` *(nullable — falls back to global default)*
   - `ip_ban_429_threshold_per_min INTEGER` *(nullable — falls back to global default)*
   - `error_spike_percent REAL` *(nullable — falls back to global default)*
   - `auto_ban_enabled INTEGER NOT NULL DEFAULT 1`
   - `updated_at TEXT NOT NULL`

2. **`ip_bans`** — active, expired, and manually lifted IP bans:
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `ip TEXT NOT NULL` *(canonical `IpAddr::to_string()`)*
   - `reason TEXT NOT NULL`
   - `source TEXT NOT NULL CHECK (source IN ('auto_flood', 'auto_error_spike', 'operator', 'hermes_agent'))`
   - `project_slug TEXT NOT NULL DEFAULT ''`
   - `status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'expired', 'lifted'))`
   - `requests_observed INTEGER NOT NULL DEFAULT 0`
   - `expires_at TEXT` *(nullable only if permanent operator ban; default `now + 30 min`)*
   - `created_at TEXT NOT NULL`
   - `lifted_at TEXT`
   - Index: `idx_ip_bans_status_ip (status, ip)`

3. **`traffic_allowlist`** — operator-protected IPs or CIDRs that can never be banned:
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `cidr_or_ip TEXT NOT NULL UNIQUE`
   - `note TEXT NOT NULL DEFAULT ''`
   - `created_at TEXT NOT NULL`

4. **`traffic_incidents`** — deduplicated traffic anomaly & ban alert records:
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `project_slug TEXT NOT NULL DEFAULT ''`
   - `container_name TEXT NOT NULL DEFAULT ''`
   - `client_ip TEXT NOT NULL DEFAULT ''`
   - `rule_kind TEXT NOT NULL CHECK (rule_kind IN ('ip_flood', 'route_spike', 'error_spike', 'net_io_spike'))`
   - `severity TEXT NOT NULL CHECK (severity IN ('warning', 'critical'))`
   - `status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'acknowledged', 'resolved'))`
   - `title TEXT NOT NULL`
   - `detail TEXT NOT NULL`
   - `metric_value REAL NOT NULL DEFAULT 0`
   - `baseline_value REAL NOT NULL DEFAULT 0`
   - `action_taken TEXT NOT NULL DEFAULT 'alert_only'` *(`'alert_only'`, `'ip_banned'`, `'ban_skipped_protected'`, `'ban_write_failed'`)*
   - `webhook_status TEXT NOT NULL DEFAULT 'not_sent'`
   - `last_notified_at TEXT`
   - `created_at TEXT NOT NULL`
   - `updated_at TEXT NOT NULL`
   - `resolved_at TEXT`
   - Index: `idx_traffic_incidents_status_created (status, created_at DESC)`

5. **`traffic_samples`** — lightweight 1-minute rollup samples per app/container (7-day retention, pruned hourly):
   - `id INTEGER PRIMARY KEY AUTOINCREMENT`
   - `recorded_at TEXT NOT NULL`
   - `scope TEXT NOT NULL` *(project slug or container name)*
   - `kind TEXT NOT NULL CHECK (kind IN ('http_route', 'container_net'))`
   - `requests_per_min INTEGER NOT NULL DEFAULT 0`
   - `errors_4xx INTEGER NOT NULL DEFAULT 0`
   - `errors_5xx INTEGER NOT NULL DEFAULT 0`
   - `rate_limited_429 INTEGER NOT NULL DEFAULT 0`
   - `rx_bytes_per_sec REAL NOT NULL DEFAULT 0`
   - `tx_bytes_per_sec REAL NOT NULL DEFAULT 0`
   - Index: `idx_traffic_samples_scope_time (scope, recorded_at DESC)`

Global config lives in existing encrypted `settings` under `traffic_watcher_config` (JSON):
- `enabled: bool` (default `true`)
- `auto_ban_enabled: bool` (default `true` — only takes effect when `traefik_bans_file_path` is configured and writable)
- `traefik_access_log_path: String` (default `"/srv/dockdeck/traefik/access.log"`)
- `traefik_bans_file_path: String` (default `"/srv/dockdeck/traefik/dockdeck-bans.yml"`)
- `default_ip_ban_threshold_per_min: u32` (default `600` non-static req/min, clamped `60..=20000`)
- `default_ip_ban_429_threshold_per_min: u32` (default `100` `429` req/min, clamped `10..=5000`)
- `default_ban_duration_mins: u64` (default `30`, clamped `5..=1440`)
- `route_spike_multiplier: f64` (default `5.0`, clamped `2.0..=50.0`)
- `route_min_rpm_for_spike: u32` (default `120`)
- `error_spike_percent: f64` (default `40.0`, clamped `10.0..=95.0`)
- `error_spike_min_requests: u32` (default `50`)
- `net_rx_burst_mb_per_sec: f64` (default `25.0`, clamped `1.0..=500.0`)
- `alert_cooldown_mins: u64` (default `15`, clamped `1..=1440`)

### 4.2 Real Visitor IP Extraction & Safety Guards *(Builder Call)*

Given a Traefik v3 JSON access log line:
1. Check `request_Cf-Connecting-Ip` (Traefik JSON logs prefix captured request headers with `request_`), trimmed, validated strictly via `std::net::IpAddr::from_str`.
2. Fallback: first valid IP from `request_X-Forwarded-For` (comma-separated, leftmost public IP preferred, else leftmost valid IP).
3. Fallback: `ClientHost` parsed as `IpAddr`.
4. **Never-ban check (`is_protected_ip(ip, allowlist)`):**
   - IPv4: `127.0.0.0/8` (loopback), `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` (RFC1918), `169.254.0.0/16` (link-local), `100.64.0.0/10` (Tailscale CGNAT), `0.0.0.0/8`, `224.0.0.0/4` (multicast).
   - IPv6: `::1` (loopback), `::` (unspecified), `fe80::/10` (link-local), `fc00::/7` (ULA), `ff00::/8` (multicast), and IPv4-mapped IPv6 (`::ffff:a.b.c.d`) evaluated against the IPv4 rules above!
   - Any IP matching an operator entry in `traffic_allowlist` (exact IP or valid IPv4/IPv6 CIDR).

### 4.3 Traefik v3 Integration (Rate Limiting + Native `403` Dynamic IP Bans)

1. **Per-app `rateLimit` middleware (`src/services/compose_gen.rs` & `src/services/deploy.rs`):**
   - Extend `compose_gen` options with optional rate-limit settings (`enabled`, `avg`, `burst`) — preserving existing defaults & tests cleanly when omitted.
   - When enabled on a routed service (for `simple_image`, `compose_override`, **and `custom_compose`** projects via an auto-generated `dockdeck.ratelimit.override.yml` merged during `docker compose -f ... -f dockdeck.ratelimit.override.yml`, leaving the user's hand-written compose YAML intact), emit native Traefik v3 labels:
     - `traefik.http.middlewares.<router>-rl.ratelimit.average=<avg>`
     - `traefik.http.middlewares.<router>-rl.ratelimit.burst=<burst>`
     - `traefik.http.middlewares.<router>-rl.ratelimit.sourcecriterion.requestheadername=CF-Connecting-IP`
     - `traefik.http.routers.<router>.middlewares=<router>-rl`
   - For `custom_compose` projects, extract existing `traefik.http.routers.<router>` names from the YAML (appending `<router>-rl` to any existing `middlewares` list without clobbering existing middlewares!).
   - Re-deploying a project applies updated rate limits automatically.

2. **Dynamic IP ban file writer (`sync_traefik_bans_file`):**
   - Reads all `status = 'active'` rows from `ip_bans` whose `expires_at` is null or in the future.
   - Uses the configured `traefik_entrypoint` from DockDeck's `GlobalSettings` (default `"web"`) — never hardcodes `websecure`.
   - Validates every IP strictly via `IpAddr::from_str` (dropping/ignoring anything invalid or protected — defense in depth!).
   - If active bans exist, builds a deterministic pure Traefik v3 YAML string using canonical IPs only (returns `403 Forbidden` natively inside Traefik with zero hop to DockDeck and zero extra exposed port):
     ```yaml
     # Managed automatically by DockDeck Traffic Watcher — do not edit manually.
     http:
       middlewares:
         dockdeck-deny:
           ipAllowList:
             sourceRange:
               - "192.0.2.255/32" # RFC 5737 TEST-NET — blocks matched IPs with HTTP 403
       routers:
         dockdeck-ip-bans:
           rule: "Header(`CF-Connecting-IP`, `203.0.113.9`) || Header(`CF-Connecting-IP`, `198.51.100.4`)"
           entryPoints:
             - web
           priority: 10000
           middlewares:
             - dockdeck-deny
           service: noop@internal
     ```
   - If **zero** active bans exist, writes `http: {}` comment YAML so Traefik cleanly removes the router with no parse errors.
   - **Atomic write:** Write to `<path>.tmp`, fsync/close, and `rename` over `<path>` so Traefik's file watcher never reads a half-written file.
   - **Ingest safety notice:** The UI setup banner clearly documents that Traefik's public entrypoint should only accept traffic via `cloudflared` (otherwise direct internet clients could spoof `CF-Connecting-IP`).
   - **Fallback:** If `traefik_bans_file_path` is unwritable or parent directory does not exist (e.g., dev host), bans are still tracked in SQLite (`action_taken` notes `"ban_recorded_no_traefik_file"`) and UI shows a setup banner with copy-paste Traefik volume mount & static config snippets.

### 4.4 Detection Engine & Rolling Windows *(Builder Call)*

Background `TrafficWatcherService` runs every `15s`:
1. **Expire elapsed bans** (`UPDATE ip_bans SET status = 'expired', lifted_at = ?1 WHERE status = 'active' AND expires_at <= ?1`), and re-sync `traefik_bans_file_path` whenever the active set changes.
2. **Tail Traefik JSON access log** (tracks byte offset + file inode/length to handle log rotation cleanly; caps per-tick read to `4 MB` so huge bursts never OOM DockDeck; skips initial historical backlog on first attach by seeking to EOF; ignores lines whose `RouterName` is `dockdeck-ip-bans@file` so already-blocked requests don't skew app metrics):
   - Aggregates into a `60s` sliding in-memory window per `(router/host, client_ip)`: non-static request count (excluding `.js`, `.css`, `.png`, `.jpg`, `.jpeg`, `.webp`, `.svg`, `.woff`, `.woff2`, `.ico`, `.map` unless status is `429`/`5xx`), total requests, `4xx`, `5xx`, `429`, bytes sent, top paths (capped to avoid unbounded memory).
   - Evaluates **IP Flood**: if a non-protected public IP exceeds `default_ip_ban_threshold_per_min` (default `600` non-static req/min or project override) **OR** `default_ip_ban_429_threshold_per_min` (default `100` `429` req/min or project override) in the last `60s`:
     - If `auto_ban_enabled` (global & project): insert/extend active `ip_bans` row (`source = 'auto_flood'`, `expires_at = now + default_ban_duration_mins`), sync Traefik dynamic file, record `activity_logs` (`traffic_ip_ban`), open `traffic_incidents` (`ip_flood`), and dispatch the **same Hermes Agent → Telegram** webhook (`alert_webhook_url`, reusing `StorageWatcherService::dispatch_webhook`!).
     - Anti-spam: while that IP has an active ban, suppress repeat webhooks.
   - Evaluates **Route Spike** & **Error Spike** (every `60s` rollup persisted to `traffic_samples`):
     - `route_spike`: `rpm >= route_min_rpm_for_spike` AND `rpm >= max(median_1h_rpm * route_spike_multiplier, route_min_rpm_for_spike)`.
     - `error_spike`: `total_reqs >= error_spike_min_requests` AND `(4xx + 5xx) / total_reqs * 100 >= error_spike_percent`.
3. **Container network I/O delta** (every `30s` using Docker container stats / `networks` counters):
   - Computes `rx_bytes_per_sec` and `tx_bytes_per_sec` delta from previous sample.
   - Opens `net_io_spike` incident when `rx_bytes_per_sec >= net_rx_burst_mb_per_sec * 1_048_576`.
4. **Auto-resolve** route/error/net incidents after `10 min` of calm readings; prune `traffic_samples` older than 7 days hourly.
5. Feed open `traffic_incidents` into `src/services/anomaly.rs` alongside storage anomalies.

### 4.5 Scoped Agent API Additions (`/api/agent/v1/traffic/*`)

Uses the **exact same mandatory Bearer-token middleware & rate limiter** in `src/routes/agent.rs`:
- `GET /api/agent/v1/traffic` — overview, Traefik wiring status, top client IPs (60s window), active bans, per-app live RPM, container RX/TX, open incidents.
- `GET /api/agent/v1/traffic/incidents?status=open` — active/recent traffic incidents.
- `POST /api/agent/v1/traffic/bans` — body `{ ip, reason, duration_mins? }`:
  - Parses canonical `IpAddr`, rejects invalid/protected/allowlisted IPs with `403`, creates/extends ban (`source = 'hermes_agent'`), syncs Traefik dynamic ban file, logs `actor = "hermes-agent"` in `activity_logs`.
- `DELETE /api/agent/v1/traffic/bans/{ip}` — lifts an active ban (`status = 'lifted'`), syncs Traefik dynamic ban file, logs `actor = "hermes-agent"`.

### 4.6 Operator API (`/api/v1/traffic/*`)

Protected by panel `require_auth`:
- `GET /api/v1/traffic` — full overview (config, log/ban-file health, top IPs, active bans, per-app traffic & policies, open incidents, Traefik setup snippets).
- `PUT /api/v1/traffic/config` — saves global `traffic_watcher_config`.
- `PUT /api/v1/traffic/policies/{project_slug}` — updates per-app rate-limit (`avg`, `burst`, `enabled`), `ip_ban_threshold_per_min`, `error_spike_percent`, `auto_ban_enabled`.
- `POST /api/v1/traffic/bans` — manual operator ban (`source = 'operator'`; still blocks banning protected/allowlisted IPs).
- `DELETE /api/v1/traffic/bans/{ip}` — lifts an active ban.
- `GET /api/v1/traffic/allowlist` / `POST /api/v1/traffic/allowlist` / `DELETE /api/v1/traffic/allowlist/{id}` — manage allowlisted IPs/CIDRs.
- `POST /api/v1/traffic/incidents/{id}/acknowledge` / `POST /api/v1/traffic/incidents/{id}/resolve`.
- `GET /api/v1/traffic/apps/{project_slug}/history?hours=24` — time-series samples for chart.

### 4.7 UI Design (Dedicated `/traffic` Route)

Matches `DESIGN.md` and `.agents/rules/design-golden-rules.md` (Warm Graphite dark / toned neutral light, `.dd-stage-frame` Vermilion pins, sharp left-bar ledger tags, `tabular-nums`, dual-layout desktop table + mobile 3-tier stacked feed at `< 768px`, no bare text action links, custom `<select>` chevron, zero overlap).

- **Sidebar (`AppShell.tsx`):** New **Traffic & Limits** item (`ShieldAlert` icon from `lucide-react`) right below Storage Watcher, with crimson badge count when open critical traffic incidents > 0.
- **Traffic Page (`web/src/pages/TrafficPage.tsx`):**
  - Header status tags (`Access Log On/Off`, `Ban File Active/Unconfigured`, `Auto-Ban On/Off`) and setup drawer button.
  - Setup notice banner when `traefik_access_log_path` or `traefik_bans_file_path` isn't configured yet, with **Copy Traefik Config** button showing the exact `accessLog` (`fields.headers.names.Cf-Connecting-Ip: keep`) and `providers.file` YAML snippet!
  - KPI strip (4 cards with `3px` top accents): Live Requests/min, Active IP Bans, Open Flood Alerts, Peak Network RX.
  - Active Incident banners (`Acknowledge`, `Resolve`, `Ban IP` if not yet banned).
  - Sliding tabs (`Live IPs | Active Bans | App Rate Limits | Allowlist`) with search via `.nf-input-group`:
    - **Live IPs:** real IP (from `CF-Connecting-IP`), requests/60s, `4xx`/`5xx`/`429`, top route/app, protected badge, 1-click `Ban 30m` / `Allowlist`.
    - **Active Bans:** IP, reason, source (`Auto Flood`, `Error Spike`, `Operator`, `Hermes Agent`), expires countdown, `Unban`.
    - **App Rate Limits:** project/app, live RPM, avg/burst config, error %, RX/TX, `Configure` modal (saves policy + notes redeploy applies Traefik labels).
    - **Allowlist:** IP/CIDR entries with add/remove controls (noting built-in loopback/LAN/Docker/Tailscale protections).
  - Collapsible **Global Traffic Policy** panel (log path, bans file path, DockDeck internal URL, IP flood threshold, ban duration, spike multiplier, error %, RX burst MB/s, cooldown).
- **Settings Page (`web/src/pages/SettingsPage.tsx`):** Update scope tag chip on the existing **Scoped Agent API Token** card to include `traffic:read/ban` and mention the new endpoints in `build_agent_api_guide`.

---

## 5. Testing & Verification Plan

- **Unit tests (Rust):**
  - Real IP extraction (`CF-Connecting-IP` precedence, `X-Forwarded-For` fallback, `ClientHost` fallback, malformed header ignored).
  - `is_protected_ip` covering IPv4 loopback, RFC1918, Docker bridge, Tailscale `100.64.0.0/10`, link-local, IPv6 loopback/ULA/link-local, IPv4-mapped IPv6 (`::ffff:127.0.0.1`, `::ffff:100.64.0.5`), and operator CIDRs.
  - `render_traefik_bans_yaml` (deterministic pure-Traefik `403` YAML using configured `traefik_entrypoint`, `ipAllowList: 192.0.2.255/32`, `service: noop@internal`, canonical `IpAddr`-only filtering, empty safe config when no bans, injection strings rejected).
  - `compose_gen` native Traefik v3 `rateLimit` labels keyed on `CF-Connecting-IP` (including `custom_compose` override injection preserving existing middlewares).
  - Log line parser & sliding-window rotation/aggregation (`4xx`/`5xx`/`429`, RPM spike, error spike, IP flood, ban dedup).
  - SQLite migration `0008_traffic_watcher.sql` CRUD + 7-day sample pruning.
  - Agent API tests: `403` when banning loopback/Tailscale/allowlisted IP, valid ban/unban lifecycle on public test IP `203.0.113.42` (RFC 5737 TEST-NET), `401` on bad token.
- **Build & verification:**
  - `cargo test`
  - `cd web && npm run build`

---

## 6. Left to the Builder

- Exact in-memory ring-buffer / map pruning cap for tracking unique client IPs during extreme distributed floods (e.g., cap tracked IPs at `10,000` evicting lowest-count entries).
- Exact copy of the Traefik v3 static config snippet (`accessLog` + `providers.file`) shown in the setup drawer.
- Exact visual layout of the per-app rate-limit modal and inline SVG RPM sparkline (following `design-golden-rules.md` band separation).
