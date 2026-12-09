<div align="center">

<img src="static/favicon.svg" width="72" height="72" alt="DockDeck Logo" />

# DockDeck

**A lightweight, single-binary, self-hosted deployment and operations control panel for personal Linux homelabs.**

Built in Rust for **Docker Compose + Traefik v3 + Cloudflare Tunnel + Tailscale** — idling under ~30 MB RAM with zero Node.js runtime on your server.

[![Rust](https://img.shields.io/badge/Rust-Edition_2024-000000?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Axum](https://img.shields.io/badge/Axum-0.8-2563EB?style=flat-square)](https://github.com/tokio-rs/axum)
[![SQLite](https://img.shields.io/badge/SQLite-WAL_Mode-003B57?style=flat-square&logo=sqlite&logoColor=white)](https://www.sqlite.org/)
[![Docker](https://img.shields.io/badge/Docker-Compose_v2_+_Bollard-2496ED?style=flat-square&logo=docker&logoColor=white)](https://www.docker.com/)
[![Traefik](https://img.shields.io/badge/Traefik-v3_Routing-24A1C1?style=flat-square&logo=traefikproxy&logoColor=white)](https://traefik.io/)
[![Release](https://img.shields.io/github/actions/workflow/status/Amir4231/DockDeck/release.yml?branch=main&style=flat-square&label=Release_Build)](https://github.com/Amir4231/DockDeck/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-10B981?style=flat-square)](LICENSE)

[Features](#features) • [Architecture](#architecture) • [Tech Stack](#tech-stack) • [Quick Start](#quick-start-local-development) • [Production](#production-deployment-debian--ubuntu--systemd) • [Configuration](#configuration-reference) • [Security](#security-design)

</div>

---

## Why DockDeck?

Most self-hosted PaaS panels pull in heavy runtimes, background workers, and hundreds of megabytes of idle memory. **DockDeck** compiles to a single static binary with embedded templates and assets (`rust-embed`), giving you a fast, tactile operations console over Tailscale:

| Metric | DockDeck |
| :--- | :--- |
| **Runtime Footprint** | Single Rust binary, ~30 MB idle RAM, zero Node.js / Python / JVM on host |
| **Storage** | Embedded SQLite in WAL mode with automatic migrations (`sqlx`) |
| **Host Awareness** | Auto-detects host hardware model, OS, all Docker containers, thermals, and `BAT0` battery |
| **Anomaly Detection** | Real-time Z-score CPU spikes, RAM climb/leak trends, and crash-loop container detection |
| **Secret Security** | AES-256-GCM encryption at rest + atomic `0600` `.env` rendering |
| **Deploy Pipeline** | Offload heavy builds to GitHub Actions + GHCR, zero-secrets pull auto-deploy, or on-demand digest check |
| **Live Feedback** | Real-time SSE deploy & container log streaming + plain-English error hints |

---

## Features

<table>
<tr>
<td width="50%" valign="top">

### Operations Deck & Anomaly Detection
- **Automatic Hardware & OS Detection:** Detects your machine model and OS automatically (via Linux DMI sysfs or Windows BIOS registry), with an optional custom Node Display Name override in `/settings`.
- **Operations Deck (`/`):** Live dark-carbon command center with a **Host Container Health Matrix** pip strip, **Dual-Line 1h CPU & RAM Trend Chart**, 2×2 hardware vitals, and a **Recent Activity** rail.
- **Real-Time Anomaly Engine:** Flags statistical CPU spikes (`Z-score ≥ 2.5σ`), sustained RAM growth/leak trends, crash-looping/unhealthy/exited containers, high thermals (`≥ 82°C`), disk pressure (`≥ 80%/90%`), and discharging laptop battery (`BAT0`).
- **Persistent-Shell Navigation:** Smooth gliding sidebar indicator without full-page reloads, `Ctrl+K` Quick Command Palette, and visibility-aware polling (pauses when tab is hidden).

</td>
<td width="50%" valign="top">

### Full Control Over Every Container & Project
- **All-Host Container Discovery:** Discovers **every** Docker container on the machine (both DockDeck-managed apps and pre-existing stacks like `traefik`), showing live CPU/RAM bars with direct **Start**, **Stop**, **Restart**, and **Live Logs** (`/containers/{id}/logs`).
- **Managed Projects Fleet:** 1-click **Deploy**, **Check Update**, **Restart**, **Stop**, **Logs**, and **Env** controls with live search, status filter, natural alphanumeric sorting, and dual-layout desktop/mobile views.
- **Automatic Traefik v3 Routing:** Generates `/srv/apps/<slug>/compose.yml` attached to your configured external proxy network with unique router & service labels (supports multiple subdomains per project, e.g. `app.example.com` + `ws.example.com`), plus **Custom Compose YAML** mode.
- **Container Resource Limits & Presets:** Configure per-project `mem_limit` and `cpus` caps with 1-click presets (`256 MB–2 GB`, `0.5–2.0 CPU`), plus 1-click public templates for **Uptime Kuma**, **Vaultwarden**, **n8n**, and **Stirling-PDF**.

</td>
</tr>
<tr>
<td width="50%" valign="top">

### Zero-Secrets CI/CD & Multi-Registry Control
- **Zero-Secrets Pull Auto-Deploy:** Opt-in background watcher inspects remote registry manifests (`docker manifest inspect`) on a configurable interval (`60s / 2m / 5m / 15m`) and redeploys automatically—**0 GitHub repo secrets required**.
- **On-Demand Check for Update:** Leave 24/7 polling off and click **Check for Update** anytime; DockDeck checks the remote digest and only pulls/restarts if a newer image exists.
- **GitHub Workflow Generator (`/projects/{slug}/workflow`):** Generates copy-ready `.github/workflows/deploy.yml` files (**Generic Dockerfile**, **Laravel + Vite/Reverb**, **Rust**, **Node.js**, **Static Site**) for both **Zero-Secrets (Auto-Poll)** and **Instant Tailscale Webhook** modes.
- **Domain, Registry & Ingress Center (`/settings`):** Supports `ghcr.io`, `docker.io`, `registry.gitlab.com`, or custom registries with **Test Registry Login**, configurable `proxy_network` & `traefik_entrypoint` (`web` / `websecure`), 1-click **Create Network**, editable Panel URL, and live **Infrastructure Preflight Check**.

</td>
<td width="50%" valign="top">

### Secrets, Live Logs & Deep Telemetry
- **Encrypted `.env` Manager (`/projects/{slug}/env`):** AES-256-GCM encryption at rest in SQLite with random 96-bit nonces, masked UI display with reveal toggle, raw `.env` bulk paste import, `is_build_arg` tagging (e.g. `VITE_*`), and atomic `0600` `.env` rendering on deploy.
- **Live Deploy Console (SSE) & Error Translator:** Streams `docker compose pull` / `up -d` live and translates cryptic Docker/GHCR errors (`denied`, `manifest unknown`, missing `proxy` network, disk full, port conflicts) into plain-English `[HINT]` fixes.
- **Full Node Telemetry (`/telemetry`):** Live 3-second refresh of per-core CPU bars & MHz, RAM & Swap, disks, thermals, network RX/TX, per-container Docker stats, and interactive hover-scrubbing SVG trend charts (`1h / 6h / 24h`, 30s history with 7-day retention).
- **Activity Audit Log (`/activity`):** Searchable, filterable ledger of deployments, webhooks, container actions, and settings updates.

</td>
</tr>
</table>

---

## Architecture

DockDeck separates **public application traffic** (routed through Cloudflare Tunnel and Traefik v3) from your **private control plane** (bound exclusively to your Tailscale mesh or `127.0.0.1`).

```mermaid
flowchart TB
    subgraph Public["Public Ingress"]
        Internet["Internet Users"] --> CF["Cloudflare Tunnel"]
        CF --> Traefik["Traefik v3\n127.0.0.1:80 (proxy network)"]
        Traefik --> Apps["Managed Containers\n/srv/apps/&lt;slug&gt;"]
    end

    subgraph Private["Private Control Plane (Tailscale Mesh)"]
        Operator["Operator Browser\n100.x.x.x:9000 / .ts.net"] --> DockDeck["DockDeck Binary\nAxum 0.8 + Askama + HTMX"]
        GHA["GitHub Actions / Registry"] -- "Zero-Secrets Poll / Signed Webhook" --> DockDeck
    end

    subgraph Host["Host Runtime (Debian / Linux)"]
        DockDeck --> SQLite[("SQLite (WAL)\nAES-256-GCM Secrets + Telemetry")]
        DockDeck --> DockerAPI["Docker Engine API\n/var/run/docker.sock (bollard)"]
        DockDeck --> Compose["docker compose\npull / up -d --remove-orphans"]
        Compose --> Apps
        DockerAPI --> Apps
        DockerAPI --> HostCtrs["Pre-existing Host Containers\n(e.g. traefik)"]
    end
```

---

## Tech Stack

| Layer | Technologies |
| :--- | :--- |
| **Core & Web** | Rust (Edition 2024), Axum 0.8, Tokio, Tower / Tower-HTTP |
| **UI & Assets** | Askama 0.13 (compile-time templates), HTMX, `rust-embed`, persistent-shell JS router |
| **Database** | SQLite (WAL mode) via SQLx 0.8 with embedded migrations (`0001..0004`) |
| **Containers & Host** | `bollard` (Docker Engine API), Docker Compose v2, `sysinfo`, Linux DMI / Windows BIOS detection |
| **Cryptography** | `aes-gcm` (AES-256-GCM), `hmac`, `sha2`, `subtle` (constant-time comparison) |
| **Release Profile** | Size-optimized (`opt-level = "z"`, LTO, single codegen unit, stripped) |

<details>
<summary><strong>Project Structure</strong> (click to expand)</summary>

```text
DockDeck/
├── .github/workflows/release.yml   # Builds optimized x86_64-unknown-linux-gnu binary
├── deploy/homelab-panel.service    # Production systemd unit file
├── migrations/                     # Embedded SQLx SQLite migrations (0001..0004)
├── src/
│   ├── main.rs                     # Server bootstrap, telemetry sampler & auto-deploy watcher
│   ├── config.rs / db.rs / state.rs
│   ├── routes/                     # Dashboard, projects, containers, telemetry, activity, settings, API
│   └── services/                   # Compose/workflow gen, crypto, deploy, docker, telemetry, anomaly, error translator
├── static/                         # Embedded CSS, JS (shell router, Ctrl+K palette, scrubbers), SVG favicon
└── templates/                      # Askama HTML templates & HTMX partials
```

</details>

---

## Quick Start (Local Development)

```bash
git clone https://github.com/Amir4231/DockDeck.git
cd DockDeck
cp .env.example .env
cargo run
```

Open `http://127.0.0.1:9000` in your browser.

Run the test suite:

```bash
cargo test
```

---

## Production Deployment (Debian / Ubuntu + systemd)

DockDeck includes a GitHub Actions workflow ([`.github/workflows/release.yml`](.github/workflows/release.yml)) that compiles an optimized `x86_64-unknown-linux-gnu` release binary so your homelab server never has to compile Rust locally.

### 1. Prerequisites on the Server

- Docker Engine + Docker Compose v2
- Existing external Docker network named `proxy` (`docker network create proxy` — or create it in 1 click from `/settings`)
- Existing reverse proxy (Traefik v3) listening on `proxy`
- Tailscale installed and connected

### 2. Prepare Directories & `.env`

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

> [!IMPORTANT]
> Back up your `MASTER_KEY` securely. All encrypted `.env` variables, registry tokens, and project webhook secrets in SQLite depend on it.

### 3. Install Binary & systemd Service

```bash
cd /tmp
curl -fLO https://github.com/Amir4231/DockDeck/releases/latest/download/dockdeck-linux-x86_64
curl -fLO https://github.com/Amir4231/DockDeck/releases/latest/download/homelab-panel.service
sudo install -m 0755 dockdeck-linux-x86_64 /usr/local/bin/dockdeck
sudo install -m 0644 homelab-panel.service /etc/systemd/system/homelab-panel.service
# Edit User= in /etc/systemd/system/homelab-panel.service if your username is not `amir`
sudo systemctl daemon-reload
sudo systemctl enable --now homelab-panel
sudo systemctl status homelab-panel
```

### 4. Upgrading to a New Release

```bash
curl -fL https://github.com/Amir4231/DockDeck/releases/latest/download/dockdeck-linux-x86_64 -o /tmp/dockdeck
sudo install -m 0755 /tmp/dockdeck /usr/local/bin/dockdeck
sudo systemctl restart homelab-panel
```

### 5. Clean Private Access (No `:9000` Port)

- **Tailscale Serve (Recommended — Automatic HTTPS, private to your tailnet):**
  ```bash
  sudo tailscale serve --bg http://127.0.0.1:9000
  ```
- **Tailscale-Only Custom Domain on Port 80 (e.g. `http://cloud.amirdevs.org`):**
  1. Point a DNS-only (grey cloud) `A` record to your server's Tailscale IP (`100.x.x.x`).
  2. Add `AmbientCapabilities=CAP_NET_BIND_SERVICE` under `[Service]` in `/etc/systemd/system/homelab-panel.service`.
  3. Set `BIND_ADDR=100.x.x.x:80` in `/srv/dockdeck/.env`, then `sudo systemctl daemon-reload && sudo systemctl restart homelab-panel`.

---

## Configuration Reference

| Variable | Required | Default | Description |
| :--- | :---: | :--- | :--- |
| `BIND_ADDR` | No | `127.0.0.1:9000` | Listen address. Set to your Tailscale IPv4 (`100.x.x.x:9000` or `:80`) in production. |
| `DATABASE_URL` | No | `sqlite:dockdeck.db?mode=rwc` | SQLite database connection string (parent folders are created automatically). |
| `APPS_DIR` | No | `/srv/apps` | Root directory where managed project folders (`compose.yml`, `.env`) are written. |
| `PANEL_TAILSCALE_URL` | No | `http://<BIND_ADDR>` | Default base URL for generated webhooks (can be overridden anytime in `/settings`). |
| `DEFAULT_BASE_DOMAIN` | No | `amirdevs.org` | Default wildcard base domain (can be updated anytime in `/settings`). |
| `MASTER_KEY` | **Yes** | — | 32-byte AES-256-GCM encryption key (64 hex chars or 32-byte base64). Generate with `openssl rand -hex 32`. |
| `RUST_LOG` | No | `dockdeck=info,tower_http=info` | Tracing log filter. |

---

## Security Design

- **Private by default:** Bind strictly to your Tailscale IP or `127.0.0.1`; never expose DockDeck through Cloudflare Tunnel without an identity layer (such as Cloudflare Zero Trust Access).
- **At-rest encryption:** `.env` values, registry PATs, and project webhook tokens are encrypted with AES-256-GCM using a random 96-bit nonce per secret.
- **Input validation:** Slugs and subdomains are strictly validated against `^[a-z0-9-]+$` to prevent path traversal and Traefik label injection.
- **Constant-time webhook auth:** `POST /api/hooks/deploy/<slug>` verifies `Authorization: Bearer <token>` or HMAC-SHA256 signatures in constant time.
- **Secret hygiene:** `.env` files are written atomically with `0600` permissions on Unix, registry logins use `--password-stdin`, and secret values are never logged in deployment output.
- **Concurrency safety:** Per-project async deploy locks prevent overlapping deployments of the same application.

---

## License

Released under the [MIT License](LICENSE).
