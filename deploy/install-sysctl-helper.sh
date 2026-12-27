#!/usr/bin/env bash
set -euo pipefail

# One-command installer for DockDeck's allowlisted System Control helper.
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/Amir4231/DockDeck/main/deploy/install-sysctl-helper.sh | sudo bash
#   sudo bash deploy/install-sysctl-helper.sh [--user <linux-user>]

REPO_RAW_BASE="${DOCKDECK_RAW_BASE:-https://raw.githubusercontent.com/Amir4231/DockDeck/main}"
HELPER_DST="/usr/local/sbin/dockdeck-sysctl-helper"
SUDOERS_FILE="/etc/sudoers.d/dockdeck-sysctl"
SERVICE_FILE="/etc/systemd/system/homelab-panel.service"

TARGET_USER="${DOCKDECK_USER:-}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user)
      TARGET_USER="${2:-}"
      shift 2
      ;;
    -h|--help)
      echo "Usage: sudo bash install-sysctl-helper.sh [--user <username>]"
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if [[ "${EUID}" -ne 0 ]]; then
  echo "Please run as root (for example with sudo)." >&2
  exit 1
fi

if [[ -z "$TARGET_USER" && -f "$SERVICE_FILE" ]]; then
  TARGET_USER="$(awk -F= '/^User=/{print $2; exit}' "$SERVICE_FILE" | tr -d '[:space:]')"
fi

if [[ -z "$TARGET_USER" && -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
  TARGET_USER="${SUDO_USER}"
fi

if [[ -z "$TARGET_USER" ]]; then
  echo "Could not auto-detect DockDeck Linux user. Pass --user <username>." >&2
  exit 1
fi

if ! id "$TARGET_USER" >/dev/null 2>&1; then
  echo "User '${TARGET_USER}' does not exist on this system." >&2
  exit 1
fi

echo "==> Installing DockDeck System Control helper for user '${TARGET_USER}'"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd || true)"
TMP_HELPER="$(mktemp)"
trap 'rm -f "$TMP_HELPER"' EXIT

if [[ -n "$SCRIPT_DIR" && -f "${SCRIPT_DIR}/dockdeck-sysctl-helper.sh" ]]; then
  cp "${SCRIPT_DIR}/dockdeck-sysctl-helper.sh" "$TMP_HELPER"
else
  curl -fsSL "${REPO_RAW_BASE}/deploy/dockdeck-sysctl-helper.sh" -o "$TMP_HELPER"
fi

sed -i 's/\r$//' "$TMP_HELPER"
install -d -m 0755 /usr/local/sbin /usr/local/bin
install -o root -g root -m 0755 "$TMP_HELPER" "$HELPER_DST"

TMP_DOCTOR="$(mktemp)"
if [[ -n "$SCRIPT_DIR" && -f "${SCRIPT_DIR}/dockdeck-doctor.sh" ]]; then
  cp "${SCRIPT_DIR}/dockdeck-doctor.sh" "$TMP_DOCTOR"
else
  curl -fsSL "${REPO_RAW_BASE}/deploy/dockdeck-doctor.sh" -o "$TMP_DOCTOR" || true
fi
if [[ -s "$TMP_DOCTOR" ]]; then
  sed -i 's/\r$//' "$TMP_DOCTOR"
  install -o root -g root -m 0755 "$TMP_DOCTOR" /usr/local/bin/dockdeck-doctor
fi
rm -f "$TMP_DOCTOR"

TMP_WORKER="$(mktemp)"
if [[ -n "$SCRIPT_DIR" && -f "${SCRIPT_DIR}/dockdeck-migrate-worker.sh" ]]; then
  cp "${SCRIPT_DIR}/dockdeck-migrate-worker.sh" "$TMP_WORKER"
else
  curl -fsSL "${REPO_RAW_BASE}/deploy/dockdeck-migrate-worker.sh" -o "$TMP_WORKER"
fi
if [[ ! -s "$TMP_WORKER" ]]; then
  rm -f "$TMP_WORKER"
  echo "Failed to obtain dockdeck-migrate-worker.sh; aborting." >&2
  exit 1
fi
sed -i 's/\r$//' "$TMP_WORKER"
install -o root -g root -m 0755 "$TMP_WORKER" /usr/local/sbin/dockdeck-migrate-worker
rm -f "$TMP_WORKER"

TMP_SUDOERS="$(mktemp)"
cat >"$TMP_SUDOERS" <<EOF
# Allow DockDeck (${TARGET_USER}) to invoke ONLY the allowlisted system control helper.
Defaults:${TARGET_USER} !requiretty
${TARGET_USER} ALL=(root) NOPASSWD: ${HELPER_DST} *
EOF

if ! visudo -cf "$TMP_SUDOERS" >/dev/null; then
  rm -f "$TMP_SUDOERS"
  echo "visudo syntax validation failed; aborting without touching ${SUDOERS_FILE}" >&2
  exit 1
fi

install -o root -g root -m 0440 "$TMP_SUDOERS" "$SUDOERS_FILE"
rm -f "$TMP_SUDOERS"

if getent group systemd-journal >/dev/null 2>&1; then
  usermod -aG systemd-journal "$TARGET_USER" || true
fi

install -d -m 0755 /etc/systemd/logind.conf.d

if [[ -f "$SERVICE_FILE" ]]; then
  NEEDS_RELOAD="false"
  if grep -q '^NoNewPrivileges=true' "$SERVICE_FILE"; then
    sed -i 's/^NoNewPrivileges=true/NoNewPrivileges=false/' "$SERVICE_FILE"
    NEEDS_RELOAD="true"
  fi
  if grep -q '^ReadWritePaths=' "$SERVICE_FILE" && ! grep -q '/etc/systemd/system' "$SERVICE_FILE"; then
    sed -i 's|^ReadWritePaths=.*|ReadWritePaths=/srv/dockdeck /srv/apps /var/run/docker.sock -/etc/systemd/system -/etc/systemd/logind.conf.d|' "$SERVICE_FILE"
    NEEDS_RELOAD="true"
  fi
  if [[ "$NEEDS_RELOAD" == "true" ]]; then
    systemctl daemon-reload
    if systemctl is-active --quiet homelab-panel.service; then
      echo "==> Restarting homelab-panel.service to apply updated privilege scope"
      systemctl restart homelab-panel.service
    fi
  fi
fi

PROBE_OUT="$(sudo -u "$TARGET_USER" sudo -n "$HELPER_DST" probe 2>&1 || true)"
if [[ "$PROBE_OUT" == "ok" ]]; then
  echo "==> Verified: ${TARGET_USER} can invoke ${HELPER_DST} cleanly."
else
  echo "Warning: probe check returned '${PROBE_OUT}'." >&2
  exit 1
fi
