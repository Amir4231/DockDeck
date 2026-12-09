<div align="center">

<img src="static/favicon.svg" width="72" height="72" alt="DockDeck Logo" />

# DockDeck

**A lightweight, single-binary, self-hosted deployment control panel for personal Linux homelabs.**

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

Most self-hosted PaaS panels pull in heavy runtimes, background workers, and hundreds of megabytes of idle memory. **DockDeck** compiles to a single static binary with embedded templates and assets (`rust-embed`), giving you a fast, tactile control plane over Tailscale:

| Metric | DockDeck |
| :--- | :--- |
| **Runtime Footprint** | Single Rust binary, ~30 MB idle RAM, zero Node.js / Python / JVM on host |
| **Storage** | Embedded SQLite in WAL mode with automatic migrations (`sqlx`) |
| **Secret Security** | AES-256-GCM encryption at rest + atomic `0600` `.env` rendering |
| **Deploy Pipeline** | Offload heavy builds to GitHub Actions + GHCR, or use pull-based auto-deploy |
| **Live Feedback** | Real-time SSE deploy & container log streaming + plain-English error hints |

---

## Features

<table>
<tr>
<td width="50%" valign="top">

### Deployment & Routing
- **Automatic Traefik v3 Routing:** Generates `/srv/apps/<slug>/compose.yml` attached to your external `proxy` network with unique router & service labels (supports multiple subdomains per project, e.g. `app.example.com` + `ws.example.com`).
- **Custom Compose YAML Mode:** Switch any project to full custom `compose.yml` editing for multi-container stacks.
- **Container Resource Limits:** Configure per-project `mem_limit` and `cpus` caps directly from the UI without SSHing into the host.
- **1-Click Public App Presets:** Pre-configured templates for **Uptime Kuma**, **Vaultwarden**, **n8n**, and **Stirling-PDF** (no GHCR token required).

</td>
<td width="50%" valign="top">

### CI/CD & Auto-Deploy
- **GitHub Actions + GHCR Offload:** Generates copy-ready `.github/workflows/deploy.yml` files (**Generic Dockerfile**, **Laravel + Vite/Reverb**, **Rust**, **Node.js**, **Static Site**) so heavy builds run on GitHub's runners and push to `ghcr.io`.
- **Signed Webhook Trigger:** Triggers homelab deploys over Tailscale via `POST /api/hooks/deploy/<slug>` with constant-time Bearer or HMAC-SHA256 verification.
- **Zero-Secrets Pull Auto-Deploy:** Optional background image-digest polling (`auto_deploy`) to automatically redeploy when upstream container digests change.

</td>
</tr>
<tr>
<td width="50%" valign="top">

### Secrets & Security
- **Encrypted `.env` Manager:** AES-256-GCM encryption at rest in SQLite with a random 96-bit nonce per secret and masked UI display.
- **Bulk Import & Build Args:** Paste raw `.env` blocks directly, tag variables with `is_build_arg` for Docker build args (e.g. `VITE_*`), and render atomically with `0600` permissions on deploy.
- **Per-Project Deploy Locks:** Async locks prevent overlapping deployments of the same application.

</td>
<td width="50%" valign="top">

### Observability & Operations
- **Live Deploy & Container Logs (SSE):** Stream `docker compose pull` / `up -d` output live with plain-English error hints, or tail container stdout/stderr via `bollard`.
- **Full Node Telemetry (`/telemetry`):** 3-second live refresh of CPU %, per-core utilization, RAM/Swap, disks, thermal sensors, ThinkPad `BAT0` battery status (gracefully hidden when absent), per-container Docker CPU/RAM stats, 30-second history with `1h / 6h / 24h` SVG trend charts, and threshold alerts.
- **Activity Audit Log (`/activity`):** Searchable ledger of deployments, webhooks, container actions, and settings changes.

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
        Operator["Operator Browser\n100.x.x.x:9000"] --> DockDeck["DockDeck Binary\nAxum 0.8 + Askama + HTMX"]
        GHA["GitHub Actions / GHCR"] -- "Signed Webhook / Digest Poll" --> DockDeck
    end

    subgraph Host["Host Runtime (Debian / Linux)"]
        DockDeck --> SQLite[("SQLite (WAL)\nAES-256-GCM Secrets")]
        DockDeck --> DockerAPI["Docker Engine API\n/var/run/docker.sock (bollard)"]
        DockDeck --> Compose["docker compose\npull / up -d --remove-orphans"]
        Compose --> Apps
        DockerAPI --> Apps
    end
```

---

## Tech Stack

| Layer | Technologies |
| :--- | :--- |
| **Core & Web** | Rust (Edition 2024), Axum 0.8, Tokio, Tower / Tower-HTTP |
| **UI & Assets** | Askama 0.13 (compile-time templates), HTMX, `rust-embed` |
| **Database** | SQLite (WAL mode) via SQLx 0.8 with embedded migrations |
| **Containers & Host** | `bollard` (Docker Engine API), Docker Compose v2, `sysinfo` |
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
│   ├── main.rs                     # Server bootstrap, embedded assets, background tasks
│   ├── config.rs / db.rs / state.rs
│   ├── routes/                     # Dashboard, projects, containers, telemetry, activity, settings, API
│   └── services/                   # Compose/workflow gen, crypto, deploy, docker, telemetry, anomaly
├── static/                         # Embedded CSS, JS, and SVG favicon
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
- Existing external Docker network named `proxy` (`docker network create proxy`)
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
> Back up your `MASTER_KEY` securely. All encrypted `.env` variables, GHCR tokens, and project webhook secrets in SQLite depend on it.

### 3. Install Binary & systemd Service

Download `dockdeck-linux-x86_64` and `homelab-panel.service` from your GitHub Actions artifact or Release, then:

```bash
sudo install -m 0755 dockdeck-linux-x86_64 /usr/local/bin/dockdeck
sudo install -m 0644 deploy/homelab-panel.service /etc/systemd/system/homelab-panel.service
# Edit User= in /etc/systemd/system/homelab-panel.service if your username is not `amir`
sudo systemctl daemon-reload
sudo systemctl enable --now homelab-panel
sudo systemctl status homelab-panel
```

Access DockDeck privately at `http://<your-tailscale-ip>:9000`.

---

## Configuration Reference

| Variable | Required | Default | Description |
| :--- | :---: | :--- | :--- |
| `BIND_ADDR` | No | `127.0.0.1:9000` | Listen address. Set to your Tailscale IPv4 (`100.x.x.x:9000`) in production. |
| `DATABASE_URL` | No | `sqlite:dockdeck.db?mode=rwc` | SQLite database connection string (parent folders are created automatically). |
| `APPS_DIR` | No | `/srv/apps` | Root directory where managed project folders (`compose.yml`, `.env`) are written. |
| `PANEL_TAILSCALE_URL` | No | `http://<BIND_ADDR>` | Base URL used when generating GitHub Actions deploy webhooks. |
| `DEFAULT_BASE_DOMAIN` | No | `amirdevs.org` | Default wildcard base domain (can be updated anytime in `/settings`). |
| `MASTER_KEY` | **Yes** | — | 32-byte AES-256-GCM encryption key (64 hex chars or 32-byte base64). Generate with `openssl rand -hex 32`. |
| `RUST_LOG` | No | `dockdeck=info,tower_http=info` | Tracing log filter. |

---

## Security Design

- **Private by default:** Bind strictly to your Tailscale IP or `127.0.0.1`; never expose DockDeck through Cloudflare Tunnel.
- **At-rest encryption:** `.env` values, GHCR PATs, and project webhook tokens are encrypted with AES-256-GCM using a random 96-bit nonce per secret.
- **Input validation:** Slugs and subdomains are strictly validated against `^[a-z0-9-]+$` to prevent path traversal and Traefik label injection.
- **Constant-time webhook auth:** `POST /api/hooks/deploy/<slug>` verifies `Authorization: Bearer <token>` or HMAC-SHA256 signatures in constant time.
- **Secret hygiene:** `.env` files are written atomically with `0600` permissions on Unix and secret values are never logged in deployment output.
- **Concurrency safety:** Per-project async deploy locks prevent overlapping deployments of the same application.

---

## License

Released under the [MIT License](LICENSE).
