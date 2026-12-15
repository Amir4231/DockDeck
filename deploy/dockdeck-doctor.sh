#!/usr/bin/env bash
set -euo pipefail

# dockdeck-doctor — Standalone CLI rescue, diagnostics & snapshot rollback tool for DockDeck.
# Installed to /usr/local/bin/dockdeck-doctor (mode 0755).
# Safe to run over SSH even when homelab-panel.service or the Web UI is down.

DATA_DIR="${DOCKDECK_DATA_DIR:-/srv/dockdeck}"
BIN_PATH="${DOCKDECK_BIN:-/usr/local/bin/dockdeck}"
SERVICE_NAME="${DOCKDECK_SERVICE:-homelab-panel.service}"
HELPER_PATH="${DOCKDECK_HELPER:-/usr/local/sbin/dockdeck-sysctl-helper}"
BACKUPS_DIR="${DATA_DIR}/backups"
UPDATES_DIR="${DATA_DIR}/updates"
DB_PATH="${DATA_DIR}/dockdeck.db"
ENV_PATH="${DATA_DIR}/.env"

usage() {
  cat <<'EOF'
dockdeck-doctor — DockDeck Rescue, Backup & Diagnostics CLI

Usage:
  dockdeck-doctor status                           Inspect binary, systemd, health endpoint, SQLite & helper
  dockdeck-doctor backup [label]                   Take a hot snapshot of binary, SQLite DB & .env
  dockdeck-doctor snapshots                        List saved recovery snapshots
  dockdeck-doctor rollback [snapshot_id|latest] [--binary-only]
                                                   Restore binary (+ SQLite DB unless --binary-only) and restart
  dockdeck-doctor verify-db [--checkpoint]         Run SQLite PRAGMA integrity_check & list migrations
  dockdeck-doctor logs [lines]                     Print recent systemd journal & self-updater logs
  dockdeck-doctor bundle [output_tar_gz]           Create a redacted diagnostics tarball for troubleshooting
EOF
}

require_root() {
  if [[ "${EUID}" -ne 0 ]]; then
    echo "This subcommand modifies system files/services. Re-run with sudo." >&2
    exit 1
  fi
}

detect_owner() {
  if [[ -d "$DATA_DIR" ]]; then
    stat -c '%U:%G' "$DATA_DIR" 2>/dev/null || echo "root:root"
  else
    echo "root:root"
  fi
}

resolve_health_url() {
  local bind="127.0.0.1:9000"
  if [[ -f "$ENV_PATH" ]]; then
    local val
    val="$(awk -F= '/^BIND_ADDR=/{print $2; exit}' "$ENV_PATH" | tr -d '[:space:]')"
    if [[ -n "$val" ]]; then
      bind="$val"
    fi
  fi
  bind="${bind/#0.0.0.0:/127.0.0.1:}"
  echo "http://${bind}/api/v1/health"
}

cmd_status() {
  echo "=== DockDeck Doctor Status ==="
  if [[ -x "$BIN_PATH" ]]; then
    local ver
    ver="$("$BIN_PATH" --version 2>&1 || echo "FAILED")"
    echo "Binary          : ${BIN_PATH} (${ver})"
    if command -v ldd >/dev/null 2>&1; then
      local missing
      missing="$(ldd "$BIN_PATH" 2>&1 | grep -i 'not found' || true)"
      if [[ -n "$missing" ]]; then
        echo "Shared Libs     : MISSING -> ${missing}"
      else
        echo "Shared Libs     : OK"
      fi
    fi
  else
    echo "Binary          : MISSING (${BIN_PATH})"
  fi

  if command -v systemctl >/dev/null 2>&1; then
    local svc_state
    svc_state="$(systemctl is-active "$SERVICE_NAME" 2>/dev/null || true)"
    echo "Systemd Service : ${SERVICE_NAME} (${svc_state:-unknown})"
  fi

  local health_url
  health_url="$(resolve_health_url)"
  if command -v curl >/dev/null 2>&1; then
    local health_out
    if health_out="$(curl -fsS --max-time 3 "$health_url" 2>/dev/null)"; then
      echo "Health Endpoint : OK (${health_url}) -> ${health_out}"
    else
      echo "Health Endpoint : UNREACHABLE (${health_url})"
    fi
  fi

  if [[ -f "$DB_PATH" ]]; then
    local db_sz
    db_sz="$(du -h "$DB_PATH" | awk '{print $1}')"
    if command -v sqlite3 >/dev/null 2>&1; then
      local integrity mig_count
      integrity="$(sqlite3 "$DB_PATH" 'PRAGMA integrity_check;' 2>&1 || echo "error")"
      mig_count="$(sqlite3 "$DB_PATH" 'SELECT COUNT(*) FROM _sqlx_migrations WHERE success = 1;' 2>/dev/null || echo "?")"
      echo "SQLite DB       : ${DB_PATH} (${db_sz}, integrity=${integrity}, migrations=${mig_count})"
    else
      echo "SQLite DB       : ${DB_PATH} (${db_sz}; install sqlite3 for integrity_check)"
    fi
  else
    echo "SQLite DB       : not found at ${DB_PATH}"
  fi

  if [[ -x "$HELPER_PATH" ]]; then
    local svc_user probe_res
    svc_user="$(awk -F= '/^User=/{print $2; exit}' "/etc/systemd/system/${SERVICE_NAME}" 2>/dev/null | tr -d '[:space:]' || true)"
    if [[ -n "$svc_user" && "${EUID}" -eq 0 ]]; then
      probe_res="$(sudo -u "$svc_user" sudo -n "$HELPER_PATH" probe 2>&1 || true)"
    else
      probe_res="installed"
    fi
    echo "Sysctl Helper   : ${HELPER_PATH} (${probe_res})"
  else
    echo "Sysctl Helper   : not installed"
  fi

  if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    local net_ok="missing"
    docker network inspect proxy >/dev/null 2>&1 && net_ok="ok"
    echo "Docker Engine   : connected (proxy network: ${net_ok})"
  else
    echo "Docker Engine   : disconnected or not installed"
  fi

  if [[ -f "${UPDATES_DIR}/update-state.json" ]]; then
    echo "Last Update     : $(tr -d '\n' < "${UPDATES_DIR}/update-state.json")"
  fi

  local snap_count=0
  if [[ -d "$BACKUPS_DIR" ]]; then
    snap_count="$(find "$BACKUPS_DIR" -mindepth 2 -maxdepth 2 -name manifest.json 2>/dev/null | wc -l | tr -d ' ')"
  fi
  echo "Snapshots       : ${snap_count} in ${BACKUPS_DIR}"
  echo "Disk Free       : $(df -h "$DATA_DIR" 2>/dev/null | awk 'NR==2 {print $4 " free / " $2 " total (" $5 " used)"}' || echo "unknown")"
}

cmd_backup() {
  require_root
  local label="${1:-manual}"
  [[ "$label" =~ ^[a-zA-Z0-9_-]+$ ]] || { echo "Invalid backup label: $label" >&2; exit 2; }

  local ver="unknown"
  if [[ -x "$BIN_PATH" ]]; then
    ver="$("$BIN_PATH" --version 2>/dev/null | awk '{print $2}' || echo "unknown")"
  fi
  local ts snap_id snap_dir owner
  ts="$(date -u +%Y%m%d-%H%M%S)"
  snap_id="${ts}-v${ver}-${label}"
  snap_dir="${BACKUPS_DIR}/${snap_id}"
  owner="$(detect_owner)"

  mkdir -p "$snap_dir"

  local bin_sz=0 bin_sha="" db_sz=0 db_sha="" has_db="false" has_env="false"
  if [[ -f "$BIN_PATH" ]]; then
    cp -f "$BIN_PATH" "${snap_dir}/dockdeck"
    chmod 0755 "${snap_dir}/dockdeck"
    bin_sz="$(stat -c '%s' "${snap_dir}/dockdeck")"
    bin_sha="$(sha256sum "${snap_dir}/dockdeck" | awk '{print $1}')"
  fi

  if [[ -f "$DB_PATH" ]]; then
    if command -v sqlite3 >/dev/null 2>&1; then
      sqlite3 "$DB_PATH" ".backup '${snap_dir}/dockdeck.db'"
    else
      cp -f "$DB_PATH" "${snap_dir}/dockdeck.db"
    fi
    has_db="true"
    db_sz="$(stat -c '%s' "${snap_dir}/dockdeck.db")"
    db_sha="$(sha256sum "${snap_dir}/dockdeck.db" | awk '{print $1}')"
  fi

  if [[ -f "$ENV_PATH" ]]; then
    cp -f "$ENV_PATH" "${snap_dir}/.env.bak"
    chmod 0600 "${snap_dir}/.env.bak"
    has_env="true"
  fi

  if [[ -f "/etc/systemd/system/${SERVICE_NAME}" ]]; then
    cp -f "/etc/systemd/system/${SERVICE_NAME}" "${snap_dir}/${SERVICE_NAME}.bak"
  fi

  cat >"${snap_dir}/manifest.json" <<EOF
{
  "snapshot_id": "${snap_id}",
  "created_at": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "version": "${ver}",
  "reason": "${label}",
  "binary_name": "dockdeck",
  "binary_size_bytes": ${bin_sz},
  "binary_sha256": "${bin_sha}",
  "db_size_bytes": ${db_sz},
  "db_sha256": "${db_sha}",
  "has_env": ${has_env},
  "has_db": ${has_db}
}
EOF
  chown -R "$owner" "$snap_dir" || true
  echo "Created snapshot: ${snap_id} (${snap_dir})"
}

cmd_snapshots() {
  if [[ ! -d "$BACKUPS_DIR" ]]; then
    echo "No backups directory at ${BACKUPS_DIR}."
    return 0
  fi
  printf "%-36s %-10s %-14s %-12s %s\n" "SNAPSHOT ID" "VERSION" "REASON" "BIN/DB" "CREATED"
  local found=0
  while IFS= read -r manifest; do
    found=1
    local id ver reason created bsz dsz
    id="$(basename "$(dirname "$manifest")")"
    ver="$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$manifest" | head -n1)"
    reason="$(sed -n 's/.*"reason": *"\([^"]*\)".*/\1/p' "$manifest" | head -n1)"
    created="$(sed -n 's/.*"created_at": *"\([^"]*\)".*/\1/p' "$manifest" | head -n1)"
    bsz="$(du -sh "$(dirname "$manifest")" 2>/dev/null | awk '{print $1}')"
    printf "%-36s %-10s %-14s %-12s %s\n" "$id" "${ver:-?}" "${reason:-?}" "${bsz:-?}" "${created:-?}"
  done < <(find "$BACKUPS_DIR" -mindepth 2 -maxdepth 2 -name manifest.json | sort -r)
  if [[ "$found" -eq 0 ]]; then
    echo "No snapshots found."
  fi
}

cmd_rollback() {
  require_root
  local target="${1:-latest}"
  local mode="full"
  shift || true
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --binary-only) mode="binary-only"; shift ;;
      *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
  done

  local snap_dir=""
  if [[ "$target" == "latest" ]]; then
    local latest_manifest
    latest_manifest="$(find "$BACKUPS_DIR" -mindepth 2 -maxdepth 2 -name manifest.json 2>/dev/null | sort -r | head -n1 || true)"
    [[ -n "$latest_manifest" ]] || { echo "No recovery snapshots found in ${BACKUPS_DIR}" >&2; exit 1; }
    snap_dir="$(dirname "$latest_manifest")"
  else
    [[ "$target" =~ ^[a-zA-Z0-9._-]+$ ]] || { echo "Invalid snapshot ID: $target" >&2; exit 2; }
    snap_dir="${BACKUPS_DIR}/${target}"
  fi

  [[ -d "$snap_dir" && -f "${snap_dir}/dockdeck" ]] || {
    echo "Snapshot '${snap_dir}' is missing dockdeck binary." >&2
    exit 1
  }

  local snap_id owner health_url
  snap_id="$(basename "$snap_dir")"
  owner="$(detect_owner)"
  health_url="$(resolve_health_url)"

  echo "==> Rolling back DockDeck to snapshot '${snap_id}' (${mode})"
  systemctl stop "$SERVICE_NAME" || true

  install -o root -g root -m 0755 "${snap_dir}/dockdeck" "$BIN_PATH"

  if [[ "$mode" == "full" && -f "${snap_dir}/dockdeck.db" ]]; then
    local ts failed_dir
    ts="$(date -u +%Y%m%d-%H%M%S)"
    failed_dir="${BACKUPS_DIR}/failed-${ts}"
    mkdir -p "$failed_dir"
    for ext in "" "-wal" "-shm"; do
      if [[ -f "${DB_PATH}${ext}" ]]; then
        mv -f "${DB_PATH}${ext}" "${failed_dir}/" || true
      fi
    done
    cp -f "${snap_dir}/dockdeck.db" "$DB_PATH"
    chown "$owner" "$DB_PATH"
    chmod 0644 "$DB_PATH"
    echo "==> Restored SQLite DB (previous DB archived in ${failed_dir})"
  fi

  systemctl start "$SERVICE_NAME"
  for _ in $(seq 1 18); do
    if command -v curl >/dev/null 2>&1 && curl -fsS --max-time 2 "$health_url" >/dev/null 2>&1; then
      echo "==> Rollback succeeded and health endpoint is OK (${health_url})."
      return 0
    fi
    sleep 1
  done

  echo "Warning: service restarted after rollback, but health endpoint did not respond in 18s." >&2
  systemctl status "$SERVICE_NAME" --no-pager || true
  exit 1
}

cmd_verify_db() {
  local do_ckpt="false"
  if [[ "${1:-}" == "--checkpoint" ]]; then
    do_ckpt="true"
  fi
  [[ -f "$DB_PATH" ]] || { echo "Database not found at ${DB_PATH}" >&2; exit 1; }
  command -v sqlite3 >/dev/null 2>&1 || { echo "sqlite3 CLI is required (apt install sqlite3)." >&2; exit 1; }
  if [[ "$do_ckpt" == "true" ]]; then
    echo "==> Running WAL checkpoint..."
    sqlite3 "$DB_PATH" 'PRAGMA wal_checkpoint(TRUNCATE);'
  fi
  echo "==> PRAGMA integrity_check:"
  sqlite3 "$DB_PATH" 'PRAGMA integrity_check;'
  echo "==> Applied _sqlx_migrations:"
  sqlite3 -column -header "$DB_PATH" 'SELECT version, description, success, installed_on FROM _sqlx_migrations ORDER BY version;'
}

cmd_logs() {
  local lines="${1:-80}"
  [[ "$lines" =~ ^[0-9]+$ ]] || lines=80
  if command -v journalctl >/dev/null 2>&1; then
    echo "=== journalctl -u ${SERVICE_NAME} (last ${lines}) ==="
    journalctl -u "$SERVICE_NAME" -n "$lines" --no-pager -o short-iso || true
  fi
  if [[ -f "${UPDATES_DIR}/last-update.log" ]]; then
    echo ""
    echo "=== ${UPDATES_DIR}/last-update.log ==="
    tail -n "$lines" "${UPDATES_DIR}/last-update.log" || true
  fi
}

cmd_bundle() {
  local out_file="${1:-/tmp/dockdeck-diag-$(date -u +%Y%m%d-%H%M%S).tar.gz}"
  local work_dir
  work_dir="$(mktemp -d)"

  cmd_status > "${work_dir}/status.txt" 2>&1 || true
  cmd_snapshots > "${work_dir}/snapshots.txt" 2>&1 || true
  if command -v journalctl >/dev/null 2>&1; then
    journalctl -u "$SERVICE_NAME" -n 250 --no-pager -o short-iso > "${work_dir}/journal.log" 2>&1 || true
  fi
  [[ -f "${UPDATES_DIR}/last-update.log" ]] && cp -f "${UPDATES_DIR}/last-update.log" "${work_dir}/last-update.log"
  [[ -f "${UPDATES_DIR}/update-state.json" ]] && cp -f "${UPDATES_DIR}/update-state.json" "${work_dir}/update-state.json"
  if [[ -f "$ENV_PATH" ]]; then
    sed -E 's/^([^#]*(KEY|SECRET|TOKEN|PASS|PASSWORD)[^=]*)=.*/\1=[REDACTED]/I' "$ENV_PATH" > "${work_dir}/env.redacted"
  fi

  tar -czf "$out_file" -C "$work_dir" .
  rm -rf "$work_dir"
  echo "Diagnostics bundle written to: ${out_file}"
}

SUB="${1:-status}"
shift || true

case "$SUB" in
  status) cmd_status "$@" ;;
  backup) cmd_backup "$@" ;;
  snapshots) cmd_snapshots "$@" ;;
  rollback) cmd_rollback "$@" ;;
  verify-db) cmd_verify_db "$@" ;;
  logs) cmd_logs "$@" ;;
  bundle) cmd_bundle "$@" ;;
  -h|--help|help) usage ;;
  *) echo "Unknown subcommand: $SUB" >&2; usage; exit 2 ;;
esac
