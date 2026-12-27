<div align="center">

<img src="web/public/favicon.svg" width="72" height="72" alt="DockDeck Logo" />

# DockDeck

**Self-hosted Vercel & Railway control plane in a single Rust binary.**

Built for **Docker Compose v2 + Traefik v3 + Cloudflare Tunnel + Tailscale** — embedding the full React 19 UI directly inside a lightweight ~30 MB idle-RAM binary with zero Node.js runtime on your server.

[![Rust](https://img.shields.io/badge/Rust-Edition_2024-121113?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Axum](https://img.shields.io/badge/Axum-0.8-E78A53?style=flat-square)](https://github.com/tokio-rs/axum)
[![React](https://img.shields.io/badge/React_19_+_Tailwind_v4-5F8787?style=flat-square&logo=react&logoColor=white)](https://react.dev/)
[![SQLite](https://img.shields.io/badge/SQLite-WAL_Mode-003B57?style=flat-square&logo=sqlite&logoColor=white)](https://www.sqlite.org/)
[![Docker](https://img.shields.io/badge/Docker-Compose_v2_+_Bollard-2496ED?style=flat-square&logo=docker&logoColor=white)](https://www.docker.com/)
[![Traefik](https://img.shields.io/badge/Traefik-v3_Routing-24A1C1?style=flat-square&logo=traefikproxy&logoColor=white)](https://traefik.io/)
[![Release](https://img.shields.io/github/actions/workflow/status/Amir4231/DockDeck/release.yml?branch=main&style=flat-square&label=Release_Build)](https://github.com/Amir4231/DockDeck/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-10B981?style=flat-square)](LICENSE)

[Why DockDeck](#why-dockdeck) · [Features](#features) · [How Deployment Works](#how-deployment-works) · [Architecture](#architecture) · [Tech Stack](#tech-stack) · [Quick Start](#quick-start-local-development) · [Production](#production-deployment-debian--ubuntu--systemd) · [Configuration](#configuration-reference) · [Security](#security-design)

</div>

---

## Why DockDeck?

Most self-hosted PaaS dashboards drag along Node.js, Redis, message queues, and hundreds of megabytes of background overhead. **DockDeck** compiles to one native executable (`rust-embed` bundles the compiled Vite/React SPA into the Rust server) so your homelab stays fast while still giving you a **Vercel + Railway** developer workflow over Tailscale:

| Capability | What DockDeck Delivers |
| :--- | :--- |
| **Single-Binary Footprint** | Compiled Rust binary (~30 MB idle RAM) with embedded SQLite WAL and zero Node.js or external DB required on your host |
| **GitHub Connect & Deploy** | Link GitHub (OAuth App or PAT) → pick a repo → auto-detect framework/port/`.env.example` → auto-wire Actions & deploy |
| **Root & Subdomain Routing** | Serve on your main domain (`example.com`, leaving subdomain blank or `@`) or subdomains (`app.example.com`) via Traefik v3 with duplicate `409 Conflict` guards |
| **Managed Databases** | 1-click isolated PostgreSQL, MariaDB, MySQL, MongoDB, Redis, and SQLite instances with persistent volumes & `.env` linking |
| **Live Container Terminal** | In-browser `xterm.js` interactive shell bridged over WebSocket directly to Docker Engine `exec` |
| **System Control & Battery Guardrails** | Monitor & control laptop battery health/charge limits, lid policy, backlight, power profiles, CPU governor/Turbo, ThinkPad fans, Wi-Fi/Bluetooth, systemd units, processes & host power |
| **Storage Watcher (`/storage`)** | Per-app/container capacity %, writable-layer/volume/bind/log breakdown, flood anomaly detection, and safe auto-stop (DBs, system infra & Hermes Agent are always protected) |
| **Traffic & DDoS Watcher (`/traffic`)** | Cloudflare Tunnel (`CF-Connecting-IP`) real-IP tracking, per-app Traefik v3 `rateLimit` labels (including `custom_compose`), and pure-Traefik `403` temporary IP bans |
| **Hermes Agent & Telegram Integration** | HMAC-SHA256 alert webhooks to Hermes → Telegram plus an isolated, Bearer-token-protected `/api/agent/v1/*` API for safe inspection, non-protected container stop/restart, and public IP ban/unban |
| **Safe Self-Update & `dockdeck-doctor`** | Detects GitHub Releases updates, captures hot SQLite + binary snapshots (`VACUUM INTO`), auto-rolls back on failed health checks, and ships `dockdeck-doctor` for SSH rescue |
| **Darkmatter Control Plane** | High-contrast Darkmatter Dark (default) & Warm Stone Light themes, `Ctrl+B` collapsible gliding sidebar, and `Ctrl+K` quick jump |

---

## Features

<table>
<tr>
<td width="50%" valign="top">

### Git-to-Live CI/CD & Container Fleet
- **Vercel-Style GitHub Import (`/new`):** Connect via GitHub OAuth or PAT, search repositories, and automatically detect **Next.js**, **Vite**, **Node.js**, **Rust**, **Go**, **Python**, **Laravel/PHP**, **Static**, or **Dockerfile** projects.
- **Auto-Wired GitHub Actions:** Commits `.github/workflows/dockdeck.yml` (and generates a multi-stage `Dockerfile` if missing), streams live job step progress (`[BUILD] ✓ ...`), pulls `ghcr.io/<owner>/<repo>:sha-<short>`, and supports **1-click rollback** to any past build.
- **Automatic Push-to-Deploy Watcher:** Background `actions_watcher` polls GitHub Actions for new commits on tracked branches and rolls out updates hands-free.
- **Docker Images & 1-Click Presets:** Deploy custom registry images, custom Compose YAML stacks, or built-in templates (**Uptime Kuma**, **Vaultwarden**, **n8n Automation**, **Stirling-PDF**), plus manage **every** Docker container on the host with color-coded **Start** / **Restart** / **Stop** controls.

</td>
<td width="50%" valign="top">

### Managed Databases & Encrypted Secrets
- **1-Click Stateful Databases (`/databases`):** Provision isolated **PostgreSQL**, **MariaDB**, **MySQL**, **MongoDB**, **Redis**, or **SQLite** containers with auto-generated credentials and volume persistence.
- **Instant App Linking:** Inject `DATABASE_URL` / `REDIS_URL` (or custom env keys) into any application with 1 click.
- **AES-256-GCM Secret Vault:** All `.env` values, registry PATs, GitHub tokens, and webhook secrets are encrypted at rest in SQLite with random 96-bit nonces.
- **Build Args & Bulk Import:** Paste raw `.env` blocks, mark `VITE_*` / `NEXT_PUBLIC_*` build arguments, reveal/mask values safely, and render atomic `0600` `.env` files at deploy time.

</td>
</tr>
<tr>
<td width="50%" valign="top">

### Operations Deck & Deep Telemetry
- **Interactive Metric Cards (`/` & `/telemetry`):** Dot-matrix `ProgressMetricCard` visualizations for host CPU & Memory with smooth curve/bar switching, `15m / 30m / All` windows, hover inspection crosshairs, and `peak · low · avg` readouts.
- **Live Delivery Pipeline Visualizer:** Animated real-time pipeline tracing `GitHub Repo → Actions CI → DockDeck Engine → Apps / Databases / Host Fleet` alongside a live activity ticker.
- **Statistical Anomaly Engine:** Surfaces CPU spikes (`Z-score ≥ 2.5σ`), sustained RAM growth, crash-looping/unhealthy containers, thermals (`≥ 82°C`), disk pressure (`≥ 80% / 90%`), and discharging laptop battery alerts.
- **Full Hardware Metrics:** Per-core CPU usage & load averages, memory/swap pressure, disk mounts, network interfaces, per-container Docker stats, and `1h / 6h / 24h` historical charts (7-day SQLite retention).
- **System Control (`/system`):** Watch battery charge/wattage/health/cycles and enforce **Charge Limit Guardrails** (40–80%, 50–60%, custom, or Lenovo conservation mode), toggle **Lid-Close Keep-Awake** and screen backlight, switch **Power Profiles / CPU Governor / Turbo Boost**, adjust **ThinkPad Fan Levels** & Wi-Fi/Bluetooth `rfkill`, manage **systemd services + journald logs**, inspect/signal host processes, run **Safe Docker Prune** / journal vacuum / cache drops, enable **AC-loss power automation**, and trigger confirmed host reboot/shutdown.

</td>
<td width="50%" valign="top">

### Web Shell, Ingress & Platform Security
- **Embedded `xterm.js` Shell:** Open a live PTY shell inside any running container directly from `/projects/:slug?tab=terminal` over `/api/projects/:slug/terminal/ws`.
- **Traefik Ingress & Preflight (`/settings`):** Configure `DEFAULT_BASE_DOMAIN`, external `proxy` Docker network, and Traefik entrypoint (`web` / `websecure`) with 1-click network creation and live host preflight diagnostics.
- **Error Translator & SSE Streaming:** Streams `docker compose pull` / `up -d` logs live and turns cryptic registry or Docker failures into actionable `[HINT]` guidance.
- **Opt-In Operator Login Gate:** Keep DockDeck open inside your private Tailscale tailnet by default, or enable `scrypt` password hashing + sliding-window IP rate limiting in `/settings`.

</td>
</tr>
</table>

---

## How Deployment Works

Every deployment runs real Docker / GitHub Actions workloads — DockDeck never spawns empty placeholder containers:

- **GitHub Repository Mode:** Saves your encrypted project config → commits `.github/workflows/dockdeck.yml` (and an auto-generated `Dockerfile` if needed) → watches GitHub Actions build & push `ghcr.io/<owner>/<repo>:sha-<short>` → renders `compose.yml` + `0600` `.env` in `/srv/apps/<slug>/` → runs `docker compose pull && docker compose up -d --remove-orphans`.
- **Docker Image / Preset Mode:** Saves config → authenticates with the registry if configured → generates Traefik v3 `compose.yml` + `0600` `.env` → pulls the real image (such as `n8nio/n8n:latest`) and starts the container on your external `proxy` network.

> [!TIP]
> **URL Slug vs. Subdomain**
> - **URL Slug** is the internal project ID used by DockDeck (`/projects/<slug>`), host folders (`/srv/apps/<slug>/`), and Docker container names (`<slug>-app`).
> - **Subdomain** is the public hostname prefix routed by Traefik (`n8n` → `https://n8n.amirdevs.org`), or leave it **blank / `@`** to serve directly on the main root domain (`https://amirdevs.org`).

---

## Architecture

DockDeck separates **public app traffic** (Cloudflare Tunnel → Traefik v3) from your **private operator control plane** (Tailscale mesh or `127.0.0.1`).

```mermaid
flowchart TB
    subgraph Public["Public Ingress"]
        Internet["Internet Users"] --> CF["Cloudflare Tunnel"]
        CF --> Traefik["Traefik v3\nExternal Network (proxy)"]
        Traefik --> Apps["Managed Containers\n/srv/apps/&lt;slug&gt;"]
    end

    subgraph Private["Private Control Plane (Tailscale Mesh)"]
        Operator["Operator Browser\n100.x.x.x:9000 / .ts.net"] --> DockDeck["DockDeck Binary\nAxum 0.8 + Embedded React 19 SPA"]
        GHA["GitHub Actions / GHCR"] -- "Actions Watcher / Bearer & HMAC Webhook" --> DockDeck
    end

    subgraph Host["Host Runtime (Linux / Windows Dev)"]
        DockDeck --> SQLite[("SQLite WAL\nAES-256-GCM Vault + Telemetry")]
        DockDeck --> DockerAPI["Docker Engine (Bollard)\nExec WebSocket + Live Stats"]
        DockDeck --> Compose["docker compose\npull / up -d --remove-orphans"]
        Compose --> Apps
        DockerAPI --> Apps
        DockerAPI --> ManagedDBs["Managed Databases\n(Postgres / MariaDB / MySQL / Mongo / Redis)"]
        DockerAPI --> HostCtrs["Existing Host Containers\n(e.g. traefik)"]
        DockDeck --> SysCtl["Allowlisted System Helper\n(sysfs · systemd · logind · rfkill)"]
    end
```

---

## Tech Stack

| Layer | Technologies |
| :--- | :--- |
| **Backend & HTTP** | Rust (Edition 2024), Axum 0.8 (`ws`, `macros`), Tokio, Tower / Tower-HTTP (`compression-gzip`, `trace`), `reqwest` (`rustls-tls`) |
| **Frontend & Embedding** | React 19, TypeScript, Tailwind CSS v4, Vite 6, `lucide-react`, `@xterm/xterm`, bundled via `rust-embed 8` |
| **Database** | SQLite (WAL mode) via SQLx 0.8 with embedded migrations (`0001..0006`) |
| **Docker & Telemetry** | `bollard 0.18` (Docker Engine API & exec WebSocket), Docker Compose v2 CLI, `sysinfo 0.33` |
| **Security & Crypto** | `aes-gcm` (AES-256-GCM), `scrypt`, `hmac`, `sha2`, `subtle` (constant-time comparisons), `regex` |
| **Release Binary** | Size-optimized release profile (`opt-level = "z"`, LTO, `codegen-units = 1`, `strip = true`) |

<details>
<summary><strong>Project Structure</strong> (click to expand)</summary>

```text
DockDeck/
├── .github/workflows/release.yml   # Builds web SPA + optimized x86_64-unknown-linux-gnu binary
├── deploy/
│   ├── install.sh                  # Universal 1-command Linux installer
│   ├── dockdeck-sysctl-helper.sh   # Allowlisted root helper for hardware/systemd controls & safe self-updates
│   ├── install-sysctl-helper.sh    # Standalone sudoers helper setup for existing installs
│   ├── dockdeck-doctor.sh          # Standalone SSH rescue, DB check & rollback CLI (`/usr/local/bin/dockdeck-doctor`)
│   └── homelab-panel.service       # Production systemd unit file
├── migrations/                     # Embedded SQLx SQLite migrations (0001..0006)
├── src/
│   ├── main.rs                     # Axum server bootstrap, telemetry sampler & background watchers
│   ├── config.rs / db.rs / state.rs / models.rs / error.rs
│   ├── routes/                     # auth, github, projects_api, databases, terminal, containers, telemetry, system, activity, settings
│   └── services/                   # actions_watcher, anomaly, auto_deploy, compose_gen, crypto, databases, deploy, docker, error_translator, framework_detect, github, system_control, telemetry, telemetry_history, updater, validation, workflow_gen
├── web/
│   ├── public/favicon.svg
│   └── src/
│       ├── components/             # AppShell, ProgressMetricCard, DeployPipelineVisualizer, InkPrimitives, TerminalView
│       └── pages/                  # OverviewPage, NewProjectPage, ProjectDetailPage, DatabasesPage, TelemetryPage, SystemControlPage, ActivityPage, SettingsPage, LoginPage
└── DESIGN.md                       # Darkmatter design system tokens & component reference
```

</details>

---

## Quick Start (Local Development)

> [!NOTE]
> `rust-embed` bundles `web/dist/` into the Rust binary at compile time, so build the frontend before running `cargo build` or `cargo run`.

```bash
git clone https://github.com/Amir4231/DockDeck.git
cd DockDeck

# 1. Build embedded React SPA
cd web
npm ci
npm run build
cd ..

# 2. Configure env & start DockDeck
cp .env.example .env
cargo run
```

Open `http://127.0.0.1:9000` in your browser.

For live frontend HMR during UI work, run `cargo run` in one terminal and `cd web && npm run dev` (`http://127.0.0.1:5173`, proxying `/api` and WebSockets to `:9000`) in another.

Run the unit test suite:

```bash
cargo test
```

---

## Production Deployment (Debian / Ubuntu + systemd)

The release workflow ([`.github/workflows/release.yml`](.github/workflows/release.yml)) compiles the frontend and builds a static-linked `x86_64-unknown-linux-gnu` release binary so your server never needs Rust or Node.js installed.

### 1. Prerequisites on the Server

- Docker Engine + Docker Compose v2
- External Docker network named `proxy` (`docker network create proxy`, or create it in 1 click from `/settings`)
- Reverse proxy (Traefik v3) attached to `proxy`
- Tailscale installed and connected

### 2. Quick 1-Command Install (Recommended)

Run on any Debian/Ubuntu `x86_64` host as a user with `sudo` access:

```bash
curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install.sh | sudo bash
```

What this automatically handles for you:
- Auto-detects your non-root Linux user (override with `--user <name>`), creates `/srv/dockdeck` and `/srv/apps`, and adds your user to `docker` and `systemd-journal`.
- Auto-detects your Tailscale IP (`tailscale ip -4`) or falls back to `127.0.0.1:9000`, and generates `/srv/dockdeck/.env` with a fresh `MASTER_KEY` (preserving any existing `.env` on re-runs).
- Downloads & SHA-256 verifies the latest `dockdeck-linux-x86_64` binary, creates the `proxy` Docker network if Docker is running, installs `homelab-panel.service`, and sets up `/usr/local/sbin/dockdeck-sysctl-helper` with `visudo`-checked `/etc/sudoers.d/dockdeck-sysctl`.

Optional installer flags:

```bash
curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install.sh | \
  sudo bash -s -- --user amir --domain example.com --bind 100.64.0.10:9000
```

Pass `--no-sysctl` to keep **System Control** in read-only mode without installing the sudoers helper.

> [!IMPORTANT]
> Back up `MASTER_KEY` from `/srv/dockdeck/.env` securely. All encrypted `.env` variables, registry PATs, GitHub OAuth credentials, and database passwords stored in SQLite depend on it.

<details>
<summary><strong>Manual Step-by-Step Installation</strong> (if you prefer installing without the script)</summary>

#### Prepare Directories & `.env`

```bash
sudo mkdir -p /srv/dockdeck /srv/apps
sudo chown -R $USER:docker /srv/dockdeck /srv/apps

MASTER_KEY=$(openssl rand -hex 32)
TS_IP=$(tailscale ip -4 | head -n1)

cat <<EOF > /srv/dockdeck/.env
BIND_ADDR=${TS_IP}:9000
DATABASE_URL=sqlite:/srv/dockdeck/dockdeck.db?mode=rwc
APPS_DIR=/srv/apps
PANEL_TAILSCALE_URL=http://${TS_IP}:9000
DEFAULT_BASE_DOMAIN=amirdevs.org
MASTER_KEY=${MASTER_KEY}
RUST_LOG=dockdeck=info,tower_http=info
EOF

chmod 600 /srv/dockdeck/.env
```

#### Install Binary & systemd Service

```bash
cd /tmp
curl -fLO https://github.com/Amir4231/DockDeck/releases/latest/download/dockdeck-linux-x86_64
curl -fLO https://github.com/Amir4231/DockDeck/releases/latest/download/homelab-panel.service
sudo install -m 0755 dockdeck-linux-x86_64 /usr/local/bin/dockdeck
sudo install -m 0644 homelab-panel.service /etc/systemd/system/homelab-panel.service
# Edit User= in /etc/systemd/system/homelab-panel.service if your Linux username differs
sudo systemctl daemon-reload
sudo systemctl enable --now homelab-panel
sudo systemctl status homelab-panel
```

</details>

### 3. Enable System Control on an Existing Install

If you already had DockDeck running before System Control was added, enable hardware/systemd write controls with:

```bash
curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install-sysctl-helper.sh | sudo bash
```

### 4. Upgrading & Emergency Recovery (`dockdeck-doctor`)

- **1-Click Self-Update from the UI (`/system?tab=updates`):** DockDeck checks GitHub Releases automatically, highlights when a newer version is available, and provides a **Backup & Update** button. Before swapping the binary, it takes a hot SQLite (`VACUUM INTO`) + binary + `.env` snapshot, verifies SHA-256 + `--version`, restarts `homelab-panel` via a detached `systemd-run` watchdog, and **instantly rolls back** both binary and database if `/api/v1/health` fails after restart.
- **Re-run the CLI installer at any time:**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install.sh | sudo bash
  ```
- **SSH Rescue Tool (`dockdeck-doctor`)** — always available on your server even if an update or schema change stops the web UI from booting:
  ```bash
  sudo dockdeck-doctor status                    # Inspect binary, systemd, /api/v1/health, SQLite & helper
  sudo dockdeck-doctor backup pre-experiment     # Take a manual hot snapshot before testing changes
  sudo dockdeck-doctor snapshots                 # List all saved recovery snapshots
  sudo dockdeck-doctor rollback latest           # Instant full rollback (binary + SQLite DB)
  sudo dockdeck-doctor verify-db --checkpoint    # Run PRAGMA integrity_check & view applied migrations
  sudo dockdeck-doctor bundle                    # Export secret-redacted logs & diagnostics tarball
  ```

### 5. Clean Private Access (No `:9000` Port)

- **Tailscale Serve (Recommended — Automatic HTTPS, private to your tailnet):**
  ```bash
  sudo tailscale serve --bg http://127.0.0.1:9000
  ```
- **Tailscale-Only Custom Domain on Port 80:**
  1. Point a DNS-only `A` record to your server's Tailscale IP (`100.x.x.x`).
  2. Add `AmbientCapabilities=CAP_NET_BIND_SERVICE` under `[Service]` in `/etc/systemd/system/homelab-panel.service`.
  3. Set `BIND_ADDR=100.x.x.x:80` in `/srv/dockdeck/.env`, then reload and restart `homelab-panel`.

---

## Configuration Reference

| Variable | Required | Default | Description |
| :--- | :---: | :--- | :--- |
| `BIND_ADDR` | No | `127.0.0.1:9000` | Listen address. Use your Tailscale IPv4 (`100.x.x.x:9000` or `:80`) in production. |
| `DATABASE_URL` | No | `sqlite:dockdeck.db?mode=rwc` | SQLite database connection string (parent folders are created automatically). |
| `APPS_DIR` | No | `/srv/apps` | Root directory where per-project `compose.yml` and `.env` files are rendered. |
| `PANEL_TAILSCALE_URL` | No | `http://<BIND_ADDR>` | Base URL used for GitHub OAuth callbacks and webhook endpoints. |
| `PUBLIC_URL` | No | — | Optional public URL if accessing DockDeck behind an authenticated reverse proxy/tunnel. |
| `GITHUB_CLIENT_ID` | No | — | Optional GitHub OAuth App Client ID (can also be configured in `/settings`). |
| `GITHUB_CLIENT_SECRET` | No | — | Optional GitHub OAuth App Client Secret (can also be configured in `/settings`). |
| `DEFAULT_BASE_DOMAIN` | No | `amirdevs.org` | Default root/wildcard domain routed through Traefik v3 (editable in `/settings`). |
| `MASTER_KEY` | **Yes** | — | 32-byte AES-256-GCM encryption key (64 hex chars or 32-byte base64). Generate via `openssl rand -hex 32`. |
| `DOCKDECK_UPDATE_REPO` | No | `Amir4231/DockDeck` | GitHub `owner/repo` checked by the built-in self-updater in `/system?tab=updates`. |
| `RUST_LOG` | No | `dockdeck=info,tower_http=info` | Structured tracing log filter. |

---

## Security Design

- **Private-first networking:** Bind to your Tailscale IP or `127.0.0.1`; keep DockDeck behind your tailnet or an identity-enforcing Zero Trust gateway.
- **Opt-in `scrypt` authentication:** Session cookie login gate with sliding-window IP rate limiting, toggleable from **Platform Settings**.
- **At-rest AES-256-GCM encryption:** Environment variables, registry credentials, GitHub tokens, managed database passwords, and webhook tokens use per-secret random 96-bit nonces.
- **Strict input & route validation:** Slugs and subdomains are validated against `^[a-z0-9-]+$` (with `@`/blank explicitly scoped to root domain) to block path traversal and Traefik label injection, backed by `409 Conflict` uniqueness checks.
- **Constant-time webhooks & safe secret files:** Webhook calls verify Bearer tokens or HMAC-SHA256 signatures in constant time, `.env` files are written atomically with `0600` permissions on Unix, registry auth streams over `--password-stdin`, and per-project deploy locks prevent overlapping deployments.
- **Privilege-separated System Control:** DockDeck continues running as an unprivileged user (`ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`); hardware and systemd write actions execute exclusively through `/usr/local/sbin/dockdeck-sysctl-helper` via a `visudo`-validated `/etc/sudoers.d/dockdeck-sysctl` allowlist with typed-hostname confirmation required for reboot/shutdown.

---

## Watchers & Hermes Agent Integration

DockDeck includes two built-in protection watchers wired to a shared **Hermes Agent → Telegram** webhook and an isolated, token-scoped **Agent API** (`/api/agent/v1/*`) so your AI agent can investigate incidents safely without scraping the UI or touching container internals.

### 1. Storage Watcher (`/storage`)
- Samples every Docker container on a fast pass (`60s`: writable layer + JSON log size) and deep pass (`5m`: named volumes + bind mounts under `/srv/apps/` and `/var/lib/docker/volumes/`).
- Detects **capacity creep** (`80%` warn / `90%` critical / `95%` emergency auto-stop) and **sudden write floods** (`100 MB/min` hard burst or `5×` median baseline with `150 MB` minimum delta floor).
- Auto-stop is **active immediately** for non-protected containers. **Managed databases, Compose/standalone DBs, DockDeck/system containers (`traefik`, `cloudflared`, `tailscaled`), Hermes Agent, and manually protected containers are strictly alert-only.**
- Resuming or restarting grants a **5-minute auto-stop grace window** (still alerts) to prevent instant stop/restart loops.
- On Linux, re-run `deploy/install-sysctl-helper.sh` after upgrading so the updated `dockdeck-sysctl-helper` enables read-only `container-log-size` and `dir-size` checks under non-root `User=amir`.

### 2. Traffic / Rate Limit & DDoS Watcher (`/traffic`)
- Designed for **Cloudflare Tunnel (`cloudflared`) → Traefik v3** deployments — extracts real visitor IPs from `CF-Connecting-IP` (falling back to `X-Forwarded-For` → `ClientHost`) and tracks container RX/TX network bursts even before access logging is enabled.
- Emits native Traefik v3 `rateLimit` middleware labels keyed on `sourcecriterion.requestheadername=CF-Connecting-IP` (default **`20 req/s`, burst `60`** per visitor) for both Simple Image and Compose stacks — including `custom_compose` projects via an auto-generated `dockdeck.ratelimit.override.yml` that preserves existing middlewares.
- Automatically and temporarily bans offending **public** IPs (`600` non-static req/min or `100` `429`/min, default `30 min`) by atomically writing `/srv/dockdeck/traefik/dockdeck-bans.yml` with a pure Traefik **`403 Forbidden`** rule (`ipAllowList: 192.0.2.255/32` + `service: noop@internal`, zero hop back to DockDeck).
- Never bans loopback (`127.0.0.0/8`, `::1`), RFC1918/Docker bridges (`10/8`, `172.16/12`, `192.168/16`), link-local, Tailscale (`100.64.0.0/10`), IPv6 ULA/link-local, or operator allowlist entries.

> [!IMPORTANT]
> **Cloudflare Tunnel-Only Ingress:** Ensure Traefik's public entrypoint (default `web`) only accepts traffic via `cloudflared` (never direct untrusted internet ports), otherwise external callers could spoof `CF-Connecting-IP`.
> Mount `/srv/dockdeck/traefik:/etc/traefik/dockdeck` into your Traefik v3 container and copy the full `accessLog` + `providers.file` YAML snippet directly from **`/traffic` → Traefik Setup**.

### 3. Hermes Agent & Telegram Alerts (`/settings`)
- **Shared Webhook URL:** Configure your Hermes webhook URL (e.g., `http://127.0.0.1:8644/webhooks/dockdeck-alerts`) + optional HMAC-SHA256 secret in **Settings → Hermes Agent & Telegram Alerts**. Click **Copy Hermes Config** for a ready-to-paste `{__raw__}` prompt that delivers both Storage and Traffic summaries straight to Telegram.
- **Scoped Agent API (`/api/agent/v1/*`):** Generate a `dd_ag_...` Bearer token in Settings (shown once; stored as SHA-256 hash). Authentication is **always enforced** even when the human Panel Access Lock is disabled, and the token cannot access `/api/v1/*` operator routes.

| Method & Endpoint | Permission / Safety Guard |
| :--- | :--- |
| `GET /api/agent/v1/storage` | Read-only host disk + all watched containers & capacity % |
| `GET /api/agent/v1/storage/containers/{name_or_id}` | Read-only container breakdown, 24h samples & incidents |
| `GET /api/agent/v1/storage/incidents` | Read-only storage incidents (`?status=open`) |
| `GET /api/agent/v1/containers/{name_or_id}/logs` | Read-only log tail (`?tail=1..500`) |
| `POST /api/agent/v1/containers/{name_or_id}/stop` | Non-protected containers only (`403` on DB/system/agent/manual protected) |
| `POST /api/agent/v1/containers/{name_or_id}/restart` | Non-protected containers only; grants 5m auto-stop grace window |
| `GET /api/agent/v1/traffic` | Read-only live RPM, top IPs, active bans, per-app metrics & RX/TX |
| `GET /api/agent/v1/traffic/incidents` | Read-only traffic incidents (`?status=open`) |
| `POST /api/agent/v1/traffic/bans` | Ban a public IP only (`403` on loopback/LAN/Docker/Tailscale/allowlist) |
| `DELETE /api/agent/v1/traffic/bans/{ip}` | Lift an active IP ban and resync Traefik dynamic YAML |

---

## License

Released under the [MIT License](LICENSE).
