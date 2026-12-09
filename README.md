# DockDeck

**DockDeck** is a lightweight, single-binary, self-hosted deployment and operations control panel written in Rust for personal Linux homelabs (built for Debian + Docker Compose v2 + Traefik v3 + Cloudflare Tunnel + Tailscale).

It gives you full control over every project and Docker container on your machine—subdomain routing, encrypted `.env` secrets, container CPU/RAM limits, zero-secrets auto-deploy, real-time anomaly detection, live & historical compute telemetry, and SSE log streaming—while idling under ~30 MB RAM with zero Node.js runtime on your server.

---

## Features

### Operations Deck & Anomaly Detection (`/`)
- **Automatic Hardware & OS Detection:** Detects the host machine model and OS automatically (via Linux DMI sysfs on laptops/servers or BIOS registry on Windows) with an optional custom Node Display Name override in `/settings`.
- **Operations Deck:** Matte-carbon live overview featuring a **Host Container Health Matrix** pip strip, **Dual-Line 1h CPU & RAM Trend Chart**, 2×2 live hardware vitals (CPU radial gauge, RAM radial gauge, Disk Free, Thermal / `BAT0` battery), and a live **Recent Activity** rail.
- **Real-Time Anomaly Detection Engine:**
  - **CPU Spike Detection:** Statistical Z-score (`≥ 2.5σ`) against your 1-hour rolling baseline.
  - **Memory Leak / Climb Detection:** Flags sustained RAM growth trends before OOM kills happen.
  - **Container Health Anomalies:** Detects crash-looping (`restarting`), non-zero exited, dead, or `unhealthy` containers across the entire host with 1-click log links.
  - **Thermal, Disk & Power Alerts:** Monitors Linux thermal sensors, disk thresholds (`80% / 90%`), and laptop battery discharge (`BAT0`).

### Full Control Over Every Container & Project
- **All-Host Container Discovery:** Automatically discovers **every** Docker container on the host (both DockDeck-managed stacks and pre-existing containers like `traefik`), showing live CPU/RAM bars with direct **Start**, **Stop**, **Restart**, and **Live Logs** (`/containers/{id}/logs`).
- **Managed Projects Fleet:** Full 1-click controls (**Deploy**, **Check Update**, **Restart**, **Stop**, **Logs**, **Env**) with live search, status filter, natural alphanumeric sorting, and dual-layout responsive UI (desktop table + mobile stacked feed).
- **Automatic Traefik v3 Routing:** Generates `/srv/apps/<slug>/compose.yml` attached to your external proxy network with globally unique Traefik v3 router & service labels (supporting multiple subdomains per project, e.g. `app.example.com` + `ws.example.com`), or switch to **Custom Compose YAML** mode for multi-container stacks.
- **Container Resource Limits:** Configure per-project memory (`mem_limit`, 32 MB–64 GB) and CPU (`cpus`) caps directly in the UI with 1-click presets (`256 MB`, `512 MB`, `1 GB`, `2 GB`, `0.5–2.0 CPU`, `Unlimited`).
- **1-Click Public App Presets:** Pre-fills **Uptime Kuma**, **Vaultwarden**, **n8n**, and **Stirling-PDF** (public images, zero registry token required).

### Zero-Secrets CI/CD & On-Demand Updates
- **Zero-Secrets Auto-Deploy (Image Polling):** Opt-in background watcher checks remote registry manifests (`docker manifest inspect`) on a configurable interval (`60s / 2m / 5m / 15m`) and redeploys automatically when a new image is pushed—**0 GitHub repository secrets required**.
- **On-Demand Check for Update:** Leave 24/7 polling off and click **Check for Update** anytime; DockDeck checks the remote digest and only pulls/restarts if a newer image exists.
- **GitHub Actions Workflow Generator (`/projects/{slug}/workflow`):** Generates copy-ready `.github/workflows/deploy.yml` files for `Generic Dockerfile`, `Laravel + Vite / Reverb`, `Rust Binary`, `Node.js / Next.js`, and `Static Site`, supporting both **Zero-Secrets (Auto-Poll)** and **Instant Tailscale Webhook** modes.

### Domain, Registry & Ingress Control Center (`/settings`)
- **Multi-Registry Support:** Configure `ghcr.io`, `docker.io`, `registry.gitlab.com`, or any custom private registry with encrypted credentials and a live **Test Registry Login** button.
- **Traefik & Network Control:** Configure the external Docker `proxy_network` (default `proxy`) and `traefik_entrypoint` (`web` vs `websecure`), with a 1-click **Create Network** button if missing.
- **Infrastructure Preflight Check:** One-click verification of Docker socket connectivity, external network status, apps directory permissions, and registry auth.
- **Editable Panel URL & Node Identity:** Override `PANEL_TAILSCALE_URL` and node display name directly from the UI without SSHing to edit `.env`.

### Secrets, Live Logs, Telemetry & Audit Trail
- **Encrypted `.env` Manager (`/projects/{slug}/env`):** AES-256-GCM encryption at rest in SQLite, masked UI display with per-row reveal, raw `.env` bulk paste import, `is_build_arg` tagging for Docker build arguments (e.g. `VITE_*`), and atomic `0600` `.env` rendering on deploy.
- **Live Deploy Console (SSE) & Error Translator:** Streams `docker compose pull` / `up -d` output live on the project page and translates cryptic Docker/GHCR errors (`denied`, `manifest unknown`, missing `proxy` network, disk full, port conflicts) into plain-English `[HINT]` fixes.
- **Live Container Logs (SSE):** Streams container stdout/stderr via `bollard` with search filter, pause/resume, container switcher, and `.log` export.
- **Full Node Telemetry (`/telemetry`):** Live 3-second refresh (automatically paused when the browser tab is hidden) of per-core CPU bars & MHz, RAM & Swap, storage volumes, thermal sensors, network RX/TX, per-container Docker stats, and interactive hover-scrubbing SVG trend charts (`1h / 6h / 24h`, 30s background sampler with 7-day retention).
- **Activity Audit Log (`/activity`):** Searchable, filterable ledger of deployments, webhooks, container actions, and settings changes.
- **Responsive SPA-Like Shell:** Persistent sidebar & header with smooth gliding active indicator, `Ctrl+K` Quick Command Palette, and mobile slide-over drawer.

---

## Architecture

```
Internet ──► Cloudflare Tunnel ──► Traefik v3 (127.0.0.1:80, network: proxy) ──► Managed Apps (/srv/apps/<slug>)

Tailscale Private Network ──► DockDeck (Rust + Axum 0.8 + Askama + HTMX, systemd)
                               ├── SQLite (WAL mode, embedded migrations, AES-256-GCM secrets)
                               ├── Background Tasks (30s telemetry sampler + opt-in image watcher)
                               ├── Docker Engine API (/var/run/docker.sock via bollard)
                               └── docker compose pull / up -d --remove-orphans
```

---

## Quick Start (Local Development)

```bash
git clone https://github.com/Amir4231/DockDeck.git
cd DockDeck
cp .env.example .env
cargo run
```

Open `http://127.0.0.1:9000`.

Run unit tests:

```bash
cargo test
```

---

## Production Deployment (Debian / Ubuntu + systemd)

DockDeck includes a GitHub Actions release workflow ([`.github/workflows/release.yml`](.github/workflows/release.yml)) that compiles an optimized `x86_64-unknown-linux-gnu` binary so your homelab server never has to compile Rust locally.

### 1. First-Time Install on Your Server

```bash
# 1. Prepare directories & verify Docker proxy network
sudo mkdir -p /srv/dockdeck /srv/apps
sudo chown -R $USER:docker /srv/dockdeck /srv/apps
docker network inspect proxy >/dev/null 2>&1 || docker network create proxy

# 2. Download the latest Linux binary & systemd unit from GitHub Releases
cd /tmp
curl -fLO https://github.com/Amir4231/DockDeck/releases/latest/download/dockdeck-linux-x86_64
curl -fLO https://github.com/Amir4231/DockDeck/releases/latest/download/homelab-panel.service
sudo install -m 0755 dockdeck-linux-x86_64 /usr/local/bin/dockdeck
sudo install -m 0644 homelab-panel.service /etc/systemd/system/homelab-panel.service

# 3. Create production .env bound strictly to your Tailscale IP
TS_IP=$(tailscale ip -4 | head -n1)
MASTER_KEY=$(openssl rand -hex 32)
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

# 4. Enable & start DockDeck
# (Edit User= in /etc/systemd/system/homelab-panel.service if your username is not `amir`)
sudo systemctl daemon-reload
sudo systemctl enable --now homelab-panel
sudo systemctl status homelab-panel
```

### 2. Updating to a New Release

```bash
curl -fL https://github.com/Amir4231/DockDeck/releases/latest/download/dockdeck-linux-x86_64 -o /tmp/dockdeck
sudo install -m 0755 /tmp/dockdeck /usr/local/bin/dockdeck
sudo systemctl restart homelab-panel
```

Embedded SQLite migrations run automatically on startup.

### 3. Clean Private Access (No `:9000` Port)

- **Option A — Tailscale Serve (Automatic HTTPS, private to your tailnet):**
  ```bash
  sudo tailscale serve --bg http://127.0.0.1:9000
  ```
- **Option B — Tailscale-only custom domain on port 80 (e.g. `http://cloud.amirdevs.org`):**
  1. Point a DNS-only (grey cloud) `A` record to your server's Tailscale IP (`100.x.x.x`).
  2. Add `AmbientCapabilities=CAP_NET_BIND_SERVICE` under `[Service]` in `/etc/systemd/system/homelab-panel.service`.
  3. Set `BIND_ADDR=100.x.x.x:80` in `/srv/dockdeck/.env`, then `sudo systemctl daemon-reload && sudo systemctl restart homelab-panel`.

---

## Configuration Reference

| Variable | Required | Default | Description |
| :--- | :---: | :--- | :--- |
| `BIND_ADDR` | No | `127.0.0.1:9000` | Listen address. Set to your Tailscale IPv4 (`100.x.x.x:9000` or `:80`) in production. |
| `DATABASE_URL` | No | `sqlite:dockdeck.db?mode=rwc` | SQLite database connection string (parent directories are created automatically). |
| `APPS_DIR` | No | `/srv/apps` | Root directory where managed project folders (`compose.yml`, `.env`) are written. |
| `PANEL_TAILSCALE_URL` | No | `http://<BIND_ADDR>` | Default base URL for generated webhooks (can be overridden anytime in `/settings`). |
| `DEFAULT_BASE_DOMAIN` | No | `amirdevs.org` | Default wildcard base domain (can be updated anytime in `/settings`). |
| `MASTER_KEY` | **Yes** | — | 32-byte AES-256-GCM encryption key (64 hex chars or 32-byte base64). Generate with `openssl rand -hex 32`. |
| `RUST_LOG` | No | `dockdeck=info,tower_http=info` | Tracing log filter. |

---

## Security Design

- **Private by default:** Bind strictly to your Tailscale IP or `127.0.0.1`; never expose DockDeck directly to the public internet without an identity layer (like Cloudflare Zero Trust Access).
- **At-rest encryption:** `.env` values, registry PATs, and project webhook tokens are encrypted with AES-256-GCM using a random 96-bit nonce per secret.
- **Input validation:** Slugs and subdomains are strictly validated against `^[a-z0-9-]+$` to prevent path traversal and Traefik label injection.
- **Constant-time webhook auth:** `POST /api/hooks/deploy/<slug>` verifies `Authorization: Bearer <token>` or HMAC-SHA256 signatures in constant time.
- **Secret hygiene:** `.env` files are written atomically with `0600` permissions on Unix, registry logins use `--password-stdin`, and secret values are never logged in deployment output.
- **Concurrency safety:** Per-project async deploy locks prevent overlapping deployments of the same application.

---

## License

[MIT](LICENSE)
