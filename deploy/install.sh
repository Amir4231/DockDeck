#!/usr/bin/env bash
set -euo pipefail

# DockDeck Universal One-Command Installer (Debian / Ubuntu + systemd)
#
# Quick install:
#   curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install.sh | sudo bash
#
# Options:
#   --user <name>       Linux user that runs DockDeck (auto-detected from SUDO_USER if omitted)
#   --domain <domain>   Default base domain for Traefik routes (default: example.com)
#   --bind <ip:port>    Bind address (default: <tailscale-ip>:9000 or 127.0.0.1:9000)
#   --binary <path>     Install from a local dockdeck binary instead of downloading GitHub Release
#   --version <tag>     GitHub Release tag (default: latest)
#   --no-sysctl         Skip installing the allowlisted System Control root helper

REPO="Amir4231/DockDeck"
RELEASE_BASE="https://github.com/${REPO}/releases"
RAW_BASE="https://raw.githubusercontent.com/${REPO}/main"

TARGET_USER="${DOCKDECK_USER:-}"
BASE_DOMAIN="${DEFAULT_BASE_DOMAIN:-}"
BIND_ADDR_ARG=""
LOCAL_BINARY=""
VERSION="latest"
INSTALL_SYSCTL="true"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user)
      TARGET_USER="${2:-}"
      shift 2
      ;;
    --domain)
      BASE_DOMAIN="${2:-}"
      shift 2
      ;;
    --bind)
      BIND_ADDR_ARG="${2:-}"
      shift 2
      ;;
    --binary)
      LOCAL_BINARY="${2:-}"
      shift 2
      ;;
    --version)
      VERSION="${2:-latest}"
      shift 2
      ;;
    --no-sysctl)
      INSTALL_SYSCTL="false"
      shift
      ;;
    -h|--help)
      sed -n '3,16p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

if [[ "${EUID}" -ne 0 ]]; then
  echo "Please run this installer as root (e.g. curl ... | sudo bash)." >&2
  exit 1
fi

ARCH="$(uname -m)"
if [[ "$ARCH" != "x86_64" && -z "$LOCAL_BINARY" ]]; then
  echo "Prebuilt release binaries target x86_64; detected ${ARCH}. Build from source and pass --binary <path>." >&2
  exit 1
fi

for cmd in curl openssl systemctl; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "Missing required command: ${cmd}" >&2
    exit 1
  fi
done

SERVICE_FILE="/etc/systemd/system/homelab-panel.service"

if [[ -z "$TARGET_USER" && -f "$SERVICE_FILE" ]]; then
  TARGET_USER="$(awk -F= '/^User=/{print $2; exit}' "$SERVICE_FILE" | tr -d '[:space:]')"
fi

if [[ -z "$TARGET_USER" && -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
  TARGET_USER="${SUDO_USER}"
fi

if [[ -z "$TARGET_USER" ]]; then
  echo "Could not auto-detect a non-root service user. Re-run with: sudo bash -s -- --user <your-user>" >&2
  exit 1
fi

if ! id "$TARGET_USER" >/dev/null 2>&1; then
  echo "Linux user '${TARGET_USER}' does not exist." >&2
  exit 1
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "Note: 'docker' was not found in PATH. Install Docker Engine + Compose v2 so DockDeck can deploy apps." >&2
fi

SERVICE_GROUP="$TARGET_USER"
if getent group docker >/dev/null 2>&1; then
  usermod -aG docker "$TARGET_USER" || true
  SERVICE_GROUP="docker"
fi

if getent group systemd-journal >/dev/null 2>&1; then
  usermod -aG systemd-journal "$TARGET_USER" || true
fi

echo "==> Preparing /srv/dockdeck and /srv/apps for ${TARGET_USER}:${SERVICE_GROUP}"
install -d -m 0755 /srv/dockdeck /srv/apps /srv/apps/.docker
chown -R "${TARGET_USER}:${SERVICE_GROUP}" /srv/dockdeck /srv/apps
chmod 0700 /srv/apps/.docker

TS_IP=""
if command -v tailscale >/dev/null 2>&1; then
  TS_IP="$(tailscale ip -4 2>/dev/null | head -n1 || true)"
fi

if [[ -n "$BIND_ADDR_ARG" ]]; then
  BIND_ADDR="$BIND_ADDR_ARG"
elif [[ -n "$TS_IP" ]]; then
  BIND_ADDR="${TS_IP}:9000"
else
  BIND_ADDR="127.0.0.1:9000"
fi

ENV_FILE="/srv/dockdeck/.env"
if [[ ! -f "$ENV_FILE" ]]; then
  MASTER_KEY="$(openssl rand -hex 32)"
  DOMAIN_VAL="${BASE_DOMAIN:-example.com}"
  HOST_VAL="${BIND_ADDR}"
  cat >"$ENV_FILE" <<EOF
BIND_ADDR=${BIND_ADDR}
DATABASE_URL=sqlite:/srv/dockdeck/dockdeck.db?mode=rwc
APPS_DIR=/srv/apps
PANEL_TAILSCALE_URL=http://${HOST_VAL}
DEFAULT_BASE_DOMAIN=${DOMAIN_VAL}
MASTER_KEY=${MASTER_KEY}
RUST_LOG=dockdeck=info,tower_http=info
EOF
  chown "${TARGET_USER}:${SERVICE_GROUP}" "$ENV_FILE"
  chmod 0600 "$ENV_FILE"
  echo "==> Created ${ENV_FILE} with freshly generated MASTER_KEY"
else
  echo "==> Keeping existing ${ENV_FILE}"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

if [[ -n "$LOCAL_BINARY" ]]; then
  [[ -f "$LOCAL_BINARY" ]] || { echo "Local binary not found: ${LOCAL_BINARY}" >&2; exit 1; }
  echo "==> Installing DockDeck binary from ${LOCAL_BINARY}"
  install -o root -g root -m 0755 "$LOCAL_BINARY" /usr/local/bin/dockdeck
else
  if [[ "$VERSION" == "latest" ]]; then
    DL_BASE="${RELEASE_BASE}/latest/download"
  else
    DL_BASE="${RELEASE_BASE}/download/${VERSION}"
  fi
  echo "==> Downloading DockDeck (${VERSION}) from ${DL_BASE}"
  curl -fL "${DL_BASE}/dockdeck-linux-x86_64" -o "${TMP_DIR}/dockdeck"
  if curl -fsSL "${DL_BASE}/dockdeck-linux-x86_64.sha256" -o "${TMP_DIR}/dockdeck.sha256"; then
    EXPECTED_SUM="$(awk '{print $1}' "${TMP_DIR}/dockdeck.sha256")"
    ACTUAL_SUM="$(sha256sum "${TMP_DIR}/dockdeck" | awk '{print $1}')"
    if [[ -n "$EXPECTED_SUM" && "$EXPECTED_SUM" != "$ACTUAL_SUM" ]]; then
      echo "Checksum verification failed! Expected ${EXPECTED_SUM}, got ${ACTUAL_SUM}" >&2
      exit 1
    fi
    echo "==> Verified SHA-256 checksum (${ACTUAL_SUM:0:12}...)"
  fi
  install -o root -g root -m 0755 "${TMP_DIR}/dockdeck" /usr/local/bin/dockdeck
fi

NO_NEW_PRIVS="false"
if [[ "$INSTALL_SYSCTL" != "true" ]]; then
  NO_NEW_PRIVS="true"
fi

# Preserve or auto-enable CAP_NET_BIND_SERVICE when BIND_ADDR uses a privileged port (< 1024)
ACTIVE_BIND_ADDR="$(awk -F= '/^BIND_ADDR=/{print $2; exit}' "$ENV_FILE" | tr -d '[:space:]')"
ACTIVE_PORT="${ACTIVE_BIND_ADDR##*:}"
CAP_LINE=""
if [[ "$ACTIVE_PORT" =~ ^[0-9]+$ ]] && (( ACTIVE_PORT < 1024 )); then
  CAP_LINE="AmbientCapabilities=CAP_NET_BIND_SERVICE"
elif [[ -f "$SERVICE_FILE" ]] && grep -q 'CAP_NET_BIND_SERVICE' "$SERVICE_FILE"; then
  CAP_LINE="AmbientCapabilities=CAP_NET_BIND_SERVICE"
fi

install -d -m 0755 /etc/systemd/logind.conf.d

cat >"$SERVICE_FILE" <<EOF
[Unit]
Description=DockDeck Homelab Control Panel
Documentation=https://github.com/${REPO}
After=network-online.target docker.service tailscaled.service
Wants=network-online.target docker.service tailscaled.service

[Service]
Type=simple
User=${TARGET_USER}
Group=${SERVICE_GROUP}
WorkingDirectory=/srv/dockdeck
EnvironmentFile=/srv/dockdeck/.env
Environment=DOCKER_CONFIG=/srv/apps/.docker
ExecStart=/usr/local/bin/dockdeck
Restart=always
RestartSec=3
${CAP_LINE}

# Hardening compatible with Docker socket, /srv/apps, and allowlisted sudoers helper
NoNewPrivileges=${NO_NEW_PRIVS}
PrivateTmp=true
ProtectSystem=strict
ReadWritePaths=/srv/dockdeck /srv/apps /var/run/docker.sock -/etc/systemd/system -/etc/systemd/logind.conf.d
ProtectHome=true

MemoryMax=256M
TasksMax=128

[Install]
WantedBy=multi-user.target
EOF

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd || true)"
TMP_DOCTOR="${TMP_DIR}/dockdeck-doctor.sh"
if [[ -n "$SCRIPT_DIR" && -f "${SCRIPT_DIR}/dockdeck-doctor.sh" ]]; then
  cp "${SCRIPT_DIR}/dockdeck-doctor.sh" "$TMP_DOCTOR"
else
  curl -fsSL "${RAW_BASE}/deploy/dockdeck-doctor.sh" -o "$TMP_DOCTOR" || true
fi
if [[ -s "$TMP_DOCTOR" ]]; then
  sed -i 's/\r$//' "$TMP_DOCTOR"
  install -o root -g root -m 0755 "$TMP_DOCTOR" /usr/local/bin/dockdeck-doctor
  echo "==> Installed rescue CLI: /usr/local/bin/dockdeck-doctor"
fi

if [[ "$INSTALL_SYSCTL" == "true" ]]; then
  if [[ -n "$SCRIPT_DIR" && -f "${SCRIPT_DIR}/install-sysctl-helper.sh" ]]; then
    bash "${SCRIPT_DIR}/install-sysctl-helper.sh" --user "$TARGET_USER"
  else
    curl -fsSL "${RAW_BASE}/deploy/install-sysctl-helper.sh" | bash -s -- --user "$TARGET_USER"
  fi
fi

if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
  if ! docker network inspect proxy >/dev/null 2>&1; then
    docker network create proxy >/dev/null 2>&1 || true
    echo "==> Created Docker external network 'proxy'"
  fi
fi

systemctl daemon-reload
systemctl enable homelab-panel.service >/dev/null
systemctl restart homelab-panel.service

PANEL_URL="$(awk -F= '/^PANEL_TAILSCALE_URL=/{print $2; exit}' "$ENV_FILE" | tr -d '[:space:]')"
echo ""
echo "================================================================"
echo " DockDeck is running!"
echo " Panel URL      : ${PANEL_URL:-http://${BIND_ADDR}}"
echo " Service status : sudo systemctl status homelab-panel"
echo " System Control : $([[ "$INSTALL_SYSCTL" == "true" ]] && echo "Enabled (/usr/local/sbin/dockdeck-sysctl-helper)" || echo "Read-only (--no-sysctl)")"
echo " Config & Key   : ${ENV_FILE} (back up MASTER_KEY securely!)"
echo "================================================================"
