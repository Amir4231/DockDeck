# DockDeck

**DockDeck** is a lightweight, single-binary, self-hosted deployment control panel written in Rust for personal Linux homelabs (built for a Debian 13 ThinkPad L490 running Docker Compose + Traefik v3 + Cloudflare Tunnel + Tailscale).

It gives you a clean web UI to deploy any containerized stack, bind subdomains under a wildcard domain, manage AES-256-GCM encrypted `.env` secrets, configure container CPU/RAM limits, monitor live & historical node telemetry, stream container/deploy logs over SSE, and generate GitHub Actions CI/CD workflows—while idling under ~30 MB RAM with zero Node.js runtime on your server.

---

## Features

- **Single-Binary Rust Backend:** Built with Rust (Edition 2024), Axum 0.8, Tokio, SQLx (SQLite WAL mode with embedded migrations), Askama templates, HTMX, and `rust-embed`.
- **Automatic Traefik v3 Routing:** Generates `/srv/apps/<slug>/compose.yml` attached to your existing external `proxy` Docker network with globally unique Traefik v3 router & service labels (supports multiple subdomains per project, e.g. `app.example.com` + `ws.example.com`), or switch to **Custom Compose YAML** mode for multi-container stacks.
- **Container Resource Limits:** Set per-project memory (`mem_limit`) and CPU (`cpus`) caps directly from the UI without SSHing into the host.
- **Encrypted `.env` Manager:** AES-256-GCM encryption at rest in SQLite, masked UI display, bulk `.env` paste import, `is_build_arg` tagging for Docker build arguments (e.g. `VITE_*`), and atomic `0600` `.env` rendering on deploy.
- **GitHub Actions + GHCR Offload:** Generates copy-ready `.github/workflows/deploy.yml` files (Generic Dockerfile, Laravel + Vite/Reverb, Rust, Node.js, Static Site) so heavy builds run on GitHub's runners, push to `ghcr.io`, and trigger your homelab over Tailscale via a signed webhook.
- **1-Click Public App Presets:** Pre-configured templates for Uptime Kuma, Vaultwarden, n8n, and Stirling-PDF (no GHCR token needed).
- **Live Deploy & Container Logs (SSE):** Watch `docker compose pull` / `up -d` live with plain-English error hints, or stream live container stdout/stderr via `bollard`.
- **Full Node Telemetry (`/telemetry`):** Live 3-second refresh of CPU %, per-core utilization, RAM/Swap, disks, thermal sensors, ThinkPad `BAT0` battery status (gracefully hidden when absent), per-container Docker CPU/RAM stats, 30-second background history with `1h / 6h / 24h` SVG trend charts, and threshold alerts.
- **Activity Audit Log (`/activity`):** Searchable ledger of deployments, webhooks, container actions, and settings changes.

---

## Architecture

```
Internet ──► Cloudflare Tunnel ──► Traefik v3 (127.0.0.1:80, network: proxy) ──► Managed Apps (/srv/apps/<slug>)

Tailscale Private Network ──► DockDeck (100.x.x.x:9000, systemd)
                               ├── SQLite (WAL mode, AES-256-GCM secrets)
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

MIT
