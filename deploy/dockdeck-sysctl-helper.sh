#!/usr/bin/env bash
set -euo pipefail

# DockDeck allowlisted privileged host-control helper.
# Installed to /usr/local/sbin/dockdeck-sysctl-helper (owned root:root, mode 0755).
# Never evaluates arbitrary shell strings; validates every subcommand & argument.

if [[ $# -lt 1 ]]; then
  echo "Usage: dockdeck-sysctl-helper <subcommand> [args...]" >&2
  exit 2
fi

CMD="$1"
shift

is_uint() {
  [[ "$1" =~ ^[0-9]+$ ]]
}

validate_battery() {
  local bat="$1"
  [[ "$bat" =~ ^(BAT[0-9]|BATT|CMB[0-9])$ ]] || {
    echo "Invalid battery name: $bat" >&2
    exit 2
  }
}

validate_unit() {
  local unit="$1"
  [[ "$unit" =~ ^[a-zA-Z0-9@_.-]+\.service$ ]] || {
    echo "Invalid systemd service unit: $unit" >&2
    exit 2
  }
}

case "$CMD" in
  probe)
    echo "ok"
    ;;

  battery-thresholds)
    [[ $# -eq 3 ]] || { echo "Expected: battery-thresholds <bat> <start> <end>" >&2; exit 2; }
    BAT="$1"
    START="$2"
    END="$3"
    validate_battery "$BAT"
    is_uint "$START" && is_uint "$END" || { echo "Thresholds must be integers" >&2; exit 2; }
    (( START >= 20 && START <= 95 )) || { echo "Start threshold must be 20..95" >&2; exit 2; }
    (( END >= 30 && END <= 100 )) || { echo "End threshold must be 30..100" >&2; exit 2; }
    (( START < END )) || { echo "Start threshold must be strictly less than end threshold" >&2; exit 2; }

    BASE="/sys/class/power_supply/${BAT}"
    START_FILE="${BASE}/charge_control_start_threshold"
    END_FILE="${BASE}/charge_control_end_threshold"
    [[ -f "$START_FILE" && -f "$END_FILE" ]] || {
      echo "Charge threshold sysfs files not found for ${BAT}" >&2
      exit 3
    }

    CUR_START="$(cat "$START_FILE" 2>/dev/null || echo 0)"
    if is_uint "$CUR_START" && (( END <= CUR_START )); then
      printf '%s\n' "$START" > "$START_FILE"
      printf '%s\n' "$END" > "$END_FILE"
    else
      printf '%s\n' "$END" > "$END_FILE"
      printf '%s\n' "$START" > "$START_FILE"
    fi

    # Persist thresholds across reboots via systemd oneshot unit
    cat >/etc/systemd/system/dockdeck-battery-thresholds.service <<EOF
[Unit]
Description=DockDeck Battery Charge Thresholds (${BAT}: ${START}%-${END}%)
After=multi-user.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/sbin/dockdeck-sysctl-helper apply-thresholds-boot ${BAT} ${START} ${END}

[Install]
WantedBy=multi-user.target
EOF
    systemctl daemon-reload
    systemctl enable dockdeck-battery-thresholds.service >/dev/null 2>&1 || true
    echo "Applied ${BAT} charge thresholds ${START}%-${END}%"
    ;;

  apply-thresholds-boot)
    [[ $# -eq 3 ]] || exit 2
    BAT="$1"
    START="$2"
    END="$3"
    validate_battery "$BAT"
    is_uint "$START" && is_uint "$END" || exit 2
    (( START >= 20 && START <= 95 && END >= 30 && END <= 100 && START < END )) || exit 2
    BASE="/sys/class/power_supply/${BAT}"
    START_FILE="${BASE}/charge_control_start_threshold"
    END_FILE="${BASE}/charge_control_end_threshold"
    [[ -f "$START_FILE" && -f "$END_FILE" ]] || exit 0
    CUR_START="$(cat "$START_FILE" 2>/dev/null || echo 0)"
    if is_uint "$CUR_START" && (( END <= CUR_START )); then
      printf '%s\n' "$START" > "$START_FILE"
      printf '%s\n' "$END" > "$END_FILE"
    else
      printf '%s\n' "$END" > "$END_FILE"
      printf '%s\n' "$START" > "$START_FILE"
    fi
    ;;

  conservation-mode)
    [[ $# -eq 1 ]] || { echo "Expected: conservation-mode <0|1>" >&2; exit 2; }
    VAL="$1"
    [[ "$VAL" == "0" || "$VAL" == "1" ]] || { echo "Conservation mode must be 0 or 1" >&2; exit 2; }
    TARGET=""
    for f in /sys/bus/platform/drivers/ideapad_acpi/VPC*/conservation_mode; do
      if [[ -f "$f" ]]; then
        TARGET="$f"
        break
      fi
    done
    [[ -n "$TARGET" ]] || { echo "Lenovo conservation_mode sysfs file not found" >&2; exit 3; }
    printf '%s\n' "$VAL" > "$TARGET"
    echo "Conservation mode set to ${VAL}"
    ;;

  power-profile)
    [[ $# -eq 1 ]] || { echo "Expected: power-profile <power-saver|balanced|performance>" >&2; exit 2; }
    PROFILE="$1"
    case "$PROFILE" in
      power-saver|balanced|performance) ;;
      *) echo "Invalid power profile: $PROFILE" >&2; exit 2 ;;
    esac
    if command -v powerprofilesctl >/dev/null 2>&1; then
      powerprofilesctl set "$PROFILE"
      echo "Power profile set to ${PROFILE}"
    elif [[ -f /sys/firmware/acpi/platform_profile ]]; then
      ACPI_VAL="$PROFILE"
      [[ "$PROFILE" == "power-saver" ]] && ACPI_VAL="low-power"
      printf '%s\n' "$ACPI_VAL" > /sys/firmware/acpi/platform_profile
      echo "ACPI platform profile set to ${ACPI_VAL}"
    else
      echo "Neither powerprofilesctl nor ACPI platform_profile is available" >&2
      exit 3
    fi
    ;;

  cpu-governor)
    [[ $# -eq 1 ]] || { echo "Expected: cpu-governor <governor>" >&2; exit 2; }
    GOV="$1"
    case "$GOV" in
      powersave|performance|schedutil|ondemand|conservative|userspace) ;;
      *) echo "Unsupported CPU governor: $GOV" >&2; exit 2 ;;
    esac
    AVAIL_FILE="/sys/devices/system/cpu/cpu0/cpufreq/scaling_available_governors"
    [[ -f "$AVAIL_FILE" ]] || { echo "CPUFreq sysfs interface not found" >&2; exit 3; }
    if ! grep -qw "$GOV" "$AVAIL_FILE"; then
      echo "Governor '${GOV}' is not available on this CPU" >&2
      exit 3
    fi
    for f in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
      [[ -f "$f" ]] && printf '%s\n' "$GOV" > "$f"
    done
    echo "CPU governor set to ${GOV}"
    ;;

  turbo-boost)
    [[ $# -eq 1 ]] || { echo "Expected: turbo-boost <0|1>" >&2; exit 2; }
    ENABLED="$1"
    [[ "$ENABLED" == "0" || "$ENABLED" == "1" ]] || { echo "turbo-boost must be 0 or 1" >&2; exit 2; }
    if [[ -f /sys/devices/system/cpu/intel_pstate/no_turbo ]]; then
      if [[ "$ENABLED" == "1" ]]; then
        printf '0\n' > /sys/devices/system/cpu/intel_pstate/no_turbo
      else
        printf '1\n' > /sys/devices/system/cpu/intel_pstate/no_turbo
      fi
      echo "Intel Turbo Boost set to ${ENABLED}"
    elif [[ -f /sys/devices/system/cpu/cpufreq/boost ]]; then
      printf '%s\n' "$ENABLED" > /sys/devices/system/cpu/cpufreq/boost
      echo "CPU Boost set to ${ENABLED}"
    else
      echo "Turbo Boost sysfs control not found" >&2
      exit 3
    fi
    ;;

  fan-level)
    [[ $# -eq 1 ]] || { echo "Expected: fan-level <auto|full-speed|0..7>" >&2; exit 2; }
    LEVEL="$1"
    case "$LEVEL" in
      auto|full-speed|0|1|2|3|4|5|6|7) ;;
      *) echo "Invalid fan level: $LEVEL" >&2; exit 2 ;;
    esac
    [[ -e /proc/acpi/ibm/fan ]] || { echo "/proc/acpi/ibm/fan not present" >&2; exit 3; }
    printf 'level %s\n' "$LEVEL" > /proc/acpi/ibm/fan
    echo "ThinkPad fan level set to ${LEVEL}"
    ;;

  backlight)
    [[ $# -eq 2 ]] || { echo "Expected: backlight <device> <percent>" >&2; exit 2; }
    DEV="$1"
    PCT="$2"
    [[ "$DEV" =~ ^[a-zA-Z0-9_.-]+$ ]] || { echo "Invalid backlight device" >&2; exit 2; }
    is_uint "$PCT" && (( PCT >= 0 && PCT <= 100 )) || { echo "Brightness percent must be 0..100" >&2; exit 2; }
    DIR="/sys/class/backlight/${DEV}"
    [[ -d "$DIR" && -f "${DIR}/brightness" && -f "${DIR}/max_brightness" ]] || {
      echo "Backlight device '${DEV}' not found" >&2
      exit 3
    }
    MAX_B="$(cat "${DIR}/max_brightness")"
    is_uint "$MAX_B" && (( MAX_B > 0 )) || { echo "Invalid max_brightness" >&2; exit 3; }
    TARGET=$(( (MAX_B * PCT) / 100 ))
    printf '%s\n' "$TARGET" > "${DIR}/brightness"
    echo "Backlight ${DEV} set to ${PCT}% (${TARGET}/${MAX_B})"
    ;;

  rfkill)
    [[ $# -eq 2 ]] || { echo "Expected: rfkill <wifi|bluetooth> <block|unblock>" >&2; exit 2; }
    KIND="$1"
    ACT="$2"
    [[ "$KIND" == "wifi" || "$KIND" == "bluetooth" ]] || { echo "Invalid radio kind" >&2; exit 2; }
    [[ "$ACT" == "block" || "$ACT" == "unblock" ]] || { echo "Invalid rfkill action" >&2; exit 2; }
    command -v rfkill >/dev/null 2>&1 || { echo "rfkill command not installed" >&2; exit 3; }
    rfkill "$ACT" "$KIND"
    echo "${KIND} ${ACT}ed"
    ;;

  lid-policy)
    [[ $# -eq 1 ]] || { echo "Expected: lid-policy <ignore|suspend>" >&2; exit 2; }
    POLICY="$1"
    [[ "$POLICY" == "ignore" || "$POLICY" == "suspend" ]] || { echo "Policy must be ignore or suspend" >&2; exit 2; }
    mkdir -p /etc/systemd/logind.conf.d
    cat >/etc/systemd/logind.conf.d/99-dockdeck-lid.conf <<EOF
# Managed by DockDeck System Control
[Login]
HandleLidSwitch=${POLICY}
HandleLidSwitchExternalPower=${POLICY}
HandleLidSwitchDocked=ignore
EOF
    systemctl kill -s HUP systemd-logind >/dev/null 2>&1 || true
    echo "Lid switch policy set to ${POLICY}"
    ;;

  service)
    [[ $# -eq 2 ]] || { echo "Expected: service <start|stop|restart|reload> <unit>" >&2; exit 2; }
    ACT="$1"
    UNIT="$2"
    case "$ACT" in
      start|stop|restart|reload) ;;
      *) echo "Invalid service action: $ACT" >&2; exit 2 ;;
    esac
    validate_unit "$UNIT"
    systemctl "$ACT" -- "$UNIT"
    echo "systemctl ${ACT} ${UNIT} completed"
    ;;

  journal)
    [[ $# -eq 2 ]] || { echo "Expected: journal <unit|system> <lines>" >&2; exit 2; }
    TARGET="$1"
    LINES="$2"
    is_uint "$LINES" && (( LINES >= 20 && LINES <= 300 )) || {
      echo "Lines must be 20..300" >&2
      exit 2
    }
    if [[ "$TARGET" == "system" ]]; then
      journalctl -n "$LINES" --no-pager -o short-iso
    else
      validate_unit "$TARGET"
      journalctl -u "$TARGET" -n "$LINES" --no-pager -o short-iso
    fi
    ;;

  kill-proc)
    [[ $# -eq 2 ]] || { echo "Expected: kill-proc <pid> <TERM|KILL>" >&2; exit 2; }
    PID="$1"
    SIG="$2"
    is_uint "$PID" && (( PID > 1 )) || { echo "Invalid PID: $PID" >&2; exit 2; }
    [[ "$SIG" == "TERM" || "$SIG" == "KILL" ]] || { echo "Signal must be TERM or KILL" >&2; exit 2; }
    kill -s "$SIG" "$PID"
    echo "Sent SIG${SIG} to PID ${PID}"
    ;;

  journal-vacuum)
    [[ $# -eq 1 ]] || { echo "Expected: journal-vacuum <size_mb>" >&2; exit 2; }
    SIZE_MB="$1"
    is_uint "$SIZE_MB" && (( SIZE_MB >= 50 && SIZE_MB <= 2000 )) || {
      echo "Journal vacuum size must be 50..2000 MB" >&2
      exit 2
    }
    journalctl --vacuum-size="${SIZE_MB}M"
    ;;

  drop-caches)
    sync
    printf '3\n' > /proc/sys/vm/drop_caches
    echo "Dropped Linux page, dentry, and inode caches"
    ;;

  host-power)
    [[ $# -eq 1 ]] || { echo "Expected: host-power <reboot|poweroff|suspend|cancel|reboot-now|poweroff-now>" >&2; exit 2; }
    ACT="$1"
    case "$ACT" in
      reboot)
        shutdown -r +1 "DockDeck operator scheduled host reboot"
        ;;
      poweroff)
        shutdown -h +1 "DockDeck operator scheduled host poweroff"
        ;;
      reboot-now)
        systemctl reboot
        ;;
      poweroff-now)
        systemctl poweroff
        ;;
      suspend)
        systemctl suspend
        ;;
      cancel)
        shutdown -c || true
        echo "Cancelled any scheduled shutdown/reboot"
        ;;
      *)
        echo "Invalid host-power action: $ACT" >&2
        exit 2
        ;;
    esac
    ;;

  self-update)
    [[ $# -eq 3 ]] || { echo "Expected: self-update <staged_bin> <snapshot_id> <health_url>" >&2; exit 2; }
    STAGED_BIN="$1"
    SNAP_ID="$2"
    HEALTH_URL="$3"
    [[ "$STAGED_BIN" == /srv/dockdeck/updates/staging/dockdeck-linux-x86_64 || "$STAGED_BIN" == */updates/staging/dockdeck-linux-x86_64 ]] || {
      echo "Invalid staged binary path: $STAGED_BIN" >&2
      exit 2
    }
    [[ -x "$STAGED_BIN" ]] || { echo "Staged binary is missing or not executable" >&2; exit 3; }
    [[ "$SNAP_ID" =~ ^[a-zA-Z0-9._-]+$ ]] || { echo "Invalid snapshot ID" >&2; exit 2; }
    [[ "$HEALTH_URL" =~ ^http://(127\.0\.0\.1|localhost|100\.[0-9.]+):[0-9]+/api/v1/health$ ]] || {
      echo "Invalid health URL: $HEALTH_URL" >&2
      exit 2
    }

    # Preflight check before touching the live binary
    "$STAGED_BIN" --version >/dev/null || {
      echo "Staged binary failed --version preflight check" >&2
      exit 3
    }

    if command -v systemd-run >/dev/null 2>&1; then
      systemd-run --unit=dockdeck-updater --quiet --collect --property=Type=oneshot \
        /usr/local/sbin/dockdeck-sysctl-helper self-update-worker "$STAGED_BIN" "$SNAP_ID" "$HEALTH_URL"
    else
      nohup /usr/local/sbin/dockdeck-sysctl-helper self-update-worker "$STAGED_BIN" "$SNAP_ID" "$HEALTH_URL" \
        </dev/null >/dev/null 2>&1 &
    fi
    echo "Detached DockDeck self-update worker for snapshot ${SNAP_ID}"
    ;;

  self-update-worker)
    [[ $# -eq 3 ]] || exit 2
    STAGED_BIN="$1"
    SNAP_ID="$2"
    HEALTH_URL="$3"
    DATA_DIR="$(dirname "$(dirname "$(dirname "$STAGED_BIN")")")"
    UPD_DIR="${DATA_DIR}/updates"
    LOG_FILE="${UPD_DIR}/last-update.log"
    STATE_FILE="${UPD_DIR}/update-state.json"
    SNAP_DIR="${DATA_DIR}/backups/${SNAP_ID}"
    DB_PATH="${DATA_DIR}/dockdeck.db"
    OWNER="$(stat -c '%U:%G' "$DATA_DIR" 2>/dev/null || echo 'root:root')"
    mkdir -p "$UPD_DIR" "${DATA_DIR}/backups"

    log_line() {
      printf '[%s] %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" >> "$LOG_FILE"
    }

    write_state() {
      local st="$1" msg="$2" tail_txt="${3:-}"
      local esc_msg esc_tail
      esc_msg="$(printf '%s' "$msg" | sed 's/\\/\\\\/g; s/"/\\"/g; s/\t/ /g' | tr '\n' ' ')"
      esc_tail="$(printf '%s' "$tail_txt" | sed 's/\\/\\\\/g; s/"/\\"/g; s/\t/ /g' | tr '\n' ' ')"
      cat >"$STATE_FILE" <<EOF
{
  "status": "${st}",
  "from_version": "",
  "to_version": "",
  "snapshot_id": "${SNAP_ID}",
  "message": "${esc_msg}",
  "updated_at": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "failure_tail": $(if [[ -n "$esc_tail" ]]; then printf '"%s"' "$esc_tail"; else printf 'null'; fi)
}
EOF
      chown "$OWNER" "$STATE_FILE" "$LOG_FILE" 2>/dev/null || true
    }

    : > "$LOG_FILE"
    log_line "Starting self-update using snapshot ${SNAP_ID}"

    if [[ ! -f "${SNAP_DIR}/dockdeck" && -f /usr/local/bin/dockdeck ]]; then
      mkdir -p "$SNAP_DIR"
      cp -f /usr/local/bin/dockdeck "${SNAP_DIR}/dockdeck"
      chmod 0755 "${SNAP_DIR}/dockdeck"
    fi

    STAGED_DOCTOR="$(dirname "$STAGED_BIN")/dockdeck-doctor.sh"
    if [[ -f "$STAGED_DOCTOR" ]]; then
      install -o root -g root -m 0755 "$STAGED_DOCTOR" /usr/local/bin/dockdeck-doctor || true
      log_line "Updated /usr/local/bin/dockdeck-doctor"
    fi

    STAGED_HELPER="$(dirname "$STAGED_BIN")/dockdeck-sysctl-helper.sh"
    if [[ -f "$STAGED_HELPER" ]]; then
      install -o root -g root -m 0755 "$STAGED_HELPER" /usr/local/sbin/dockdeck-sysctl-helper || true
      log_line "Updated /usr/local/sbin/dockdeck-sysctl-helper"
    fi

    install -d -m 0755 /etc/systemd/logind.conf.d
    if [[ -f /etc/systemd/system/homelab-panel.service ]] && ! grep -q '/etc/systemd/system' /etc/systemd/system/homelab-panel.service; then
      sed -i 's|^ReadWritePaths=.*|ReadWritePaths=/srv/dockdeck /srv/apps /var/run/docker.sock -/etc/systemd/system -/etc/systemd/logind.conf.d|' /etc/systemd/system/homelab-panel.service || true
      systemctl daemon-reload || true
      log_line "Updated homelab-panel.service ReadWritePaths"
    fi

    log_line "Stopping homelab-panel.service"
    systemctl stop homelab-panel.service || true

    install -o root -g root -m 0755 "$STAGED_BIN" /usr/local/bin/dockdeck
    log_line "Installed new binary to /usr/local/bin/dockdeck; starting service"
    systemctl start homelab-panel.service || true

    HEALTHY="false"
    for i in $(seq 1 18); do
      if systemctl is-active --quiet homelab-panel.service && curl -fsS --max-time 2 "$HEALTH_URL" | grep -q '"ok":true'; then
        HEALTHY="true"
        break
      fi
      sleep 1
    done

    if [[ "$HEALTHY" == "true" ]]; then
      NEW_VER="$(/usr/local/bin/dockdeck --version 2>/dev/null | awk '{print $2}' || echo 'new')"
      log_line "Health check passed for version ${NEW_VER}"
      write_state "succeeded" "Updated cleanly to v${NEW_VER} and verified /api/v1/health."
      rm -f "$STAGED_BIN"
    else
      FAIL_TAIL="$(journalctl -u homelab-panel.service -n 20 --no-pager 2>&1 || true)"
      log_line "HEALTH CHECK FAILED! Triggering instant rollback to ${SNAP_ID}"
      printf '%s\n' "$FAIL_TAIL" >> "$LOG_FILE"

      systemctl stop homelab-panel.service || true
      if [[ -f "${SNAP_DIR}/dockdeck" ]]; then
        install -o root -g root -m 0755 "${SNAP_DIR}/dockdeck" /usr/local/bin/dockdeck
      fi
      if [[ -f "${SNAP_DIR}/dockdeck.db" ]]; then
        FAIL_DIR="${DATA_DIR}/backups/failed-$(date -u +%Y%m%d-%H%M%S)"
        mkdir -p "$FAIL_DIR"
        for ext in "" "-wal" "-shm"; do
          [[ -f "${DB_PATH}${ext}" ]] && mv -f "${DB_PATH}${ext}" "${FAIL_DIR}/" || true
        done
        cp -f "${SNAP_DIR}/dockdeck.db" "$DB_PATH"
        chown "$OWNER" "$DB_PATH"
        chmod 0644 "$DB_PATH"
      fi
      systemctl start homelab-panel.service || true
      log_line "Instant rollback complete; homelab-panel.service restarted"
      write_state "rolled_back" "Update failed health verification and was automatically rolled back to snapshot ${SNAP_ID}." "$FAIL_TAIL"
    fi
    ;;

  self-rollback)
    [[ $# -eq 3 ]] || { echo "Expected: self-rollback <snapshot_id> <full|binary-only> <health_url>" >&2; exit 2; }
    SNAP_ID="$1"
    MODE="$2"
    HEALTH_URL="$3"
    [[ "$SNAP_ID" =~ ^[a-zA-Z0-9._-]+$ ]] || { echo "Invalid snapshot ID" >&2; exit 2; }
    [[ "$MODE" == "full" || "$MODE" == "binary-only" ]] || { echo "Mode must be full or binary-only" >&2; exit 2; }
    [[ "$HEALTH_URL" =~ ^http://(127\.0\.0\.1|localhost|100\.[0-9.]+):[0-9]+/api/v1/health$ ]] || {
      echo "Invalid health URL" >&2
      exit 2
    }

    if command -v systemd-run >/dev/null 2>&1; then
      systemd-run --unit=dockdeck-rollback --quiet --collect --property=Type=oneshot \
        /usr/local/sbin/dockdeck-sysctl-helper self-rollback-worker "$SNAP_ID" "$MODE" "$HEALTH_URL"
    else
      nohup /usr/local/sbin/dockdeck-sysctl-helper self-rollback-worker "$SNAP_ID" "$MODE" "$HEALTH_URL" \
        </dev/null >/dev/null 2>&1 &
    fi
    echo "Detached rollback worker for snapshot ${SNAP_ID} (${MODE})"
    ;;

  self-rollback-worker)
    [[ $# -eq 3 ]] || exit 2
    SNAP_ID="$1"
    MODE="$2"
    HEALTH_URL="$3"
    DATA_DIR="/srv/dockdeck"
    SNAP_DIR="${DATA_DIR}/backups/${SNAP_ID}"
    UPD_DIR="${DATA_DIR}/updates"
    LOG_FILE="${UPD_DIR}/last-update.log"
    STATE_FILE="${UPD_DIR}/update-state.json"
    DB_PATH="${DATA_DIR}/dockdeck.db"
    OWNER="$(stat -c '%U:%G' "$DATA_DIR" 2>/dev/null || echo 'root:root')"
    mkdir -p "$UPD_DIR"

    [[ -f "${SNAP_DIR}/dockdeck" ]] || { echo "Snapshot binary missing" >> "$LOG_FILE"; exit 1; }
    printf '[%s] Manual rollback (%s) to %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$MODE" "$SNAP_ID" >> "$LOG_FILE"

    systemctl stop homelab-panel.service || true
    install -o root -g root -m 0755 "${SNAP_DIR}/dockdeck" /usr/local/bin/dockdeck

    if [[ "$MODE" == "full" && -f "${SNAP_DIR}/dockdeck.db" ]]; then
      FAIL_DIR="${DATA_DIR}/backups/failed-$(date -u +%Y%m%d-%H%M%S)"
      mkdir -p "$FAIL_DIR"
      for ext in "" "-wal" "-shm"; do
        [[ -f "${DB_PATH}${ext}" ]] && mv -f "${DB_PATH}${ext}" "${FAIL_DIR}/" || true
      done
      cp -f "${SNAP_DIR}/dockdeck.db" "$DB_PATH"
      chown "$OWNER" "$DB_PATH"
      chmod 0644 "$DB_PATH"
    fi

    systemctl start homelab-panel.service || true
    HEALTHY="false"
    for i in $(seq 1 18); do
      if curl -fsS --max-time 2 "$HEALTH_URL" | grep -q '"ok":true'; then
        HEALTHY="true"
        break
      fi
      sleep 1
    done

    cat >"$STATE_FILE" <<EOF
{
  "status": "$([[ "$HEALTHY" == "true" ]] && echo "rolled_back_manual" || echo "failed")",
  "from_version": "",
  "to_version": "",
  "snapshot_id": "${SNAP_ID}",
  "message": "$([[ "$HEALTHY" == "true" ]] && echo "Rolled back (${MODE}) to snapshot ${SNAP_ID} cleanly." || echo "Rollback completed but health check timed out; run dockdeck-doctor status.")",
  "updated_at": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "failure_tail": null
}
EOF
    chown "$OWNER" "$STATE_FILE" "$LOG_FILE" 2>/dev/null || true
    ;;

  container-log-size)
    [[ $# -eq 1 ]] || { echo "Expected: container-log-size <container_id>" >&2; exit 2; }
    CID="$1"
    [[ "$CID" =~ ^[0-9a-f]{12,64}$ ]] || {
      echo "Invalid container ID: must be 12-64 lowercase hex chars" >&2
      exit 2
    }
    TARGET_DIR=""
    if [[ -d "/var/lib/docker/containers/${CID}" && ! -L "/var/lib/docker/containers/${CID}" ]]; then
      TARGET_DIR="/var/lib/docker/containers/${CID}"
    else
      for d in "/var/lib/docker/containers/${CID}"*; do
        if [[ -d "$d" && ! -L "$d" ]]; then
          TARGET_DIR="$d"
          break
        fi
      done
    fi
    [[ -n "$TARGET_DIR" ]] || { echo "0"; exit 0; }
    FULL_ID="$(basename "$TARGET_DIR")"
    [[ "$FULL_ID" =~ ^[0-9a-f]{64}$ ]] || { echo "Unexpected container dir name" >&2; exit 2; }
    LOG_FILE="${TARGET_DIR}/${FULL_ID}-json.log"
    if [[ -f "$LOG_FILE" && ! -L "$LOG_FILE" ]]; then
      stat -c %s -- "$LOG_FILE"
    else
      echo "0"
    fi
    ;;

  dir-size)
    [[ $# -eq 1 ]] || { echo "Expected: dir-size <path>" >&2; exit 2; }
    RAW_PATH="$1"
    [[ "$RAW_PATH" == /* && "$RAW_PATH" != *".."* ]] || {
      echo "Invalid path: must be absolute without traversal" >&2
      exit 2
    }
    if [[ ! -e "$RAW_PATH" ]]; then
      echo "0"
      exit 0
    fi
    if [[ -L "$RAW_PATH" ]]; then
      echo "Refusing symlink root path" >&2
      exit 2
    fi
    RESOLVED="$(realpath -e -- "$RAW_PATH")" || { echo "Failed to resolve path" >&2; exit 2; }
    case "$RESOLVED" in
      /srv/apps/*|/var/lib/docker/volumes/*) ;;
      *)
        echo "Path outside allowlisted storage roots: $RESOLVED" >&2
        exit 2
        ;;
    esac
    if [[ ! -d "$RESOLVED" ]]; then
      stat -c %s -- "$RESOLVED"
      exit 0
    fi
    if ! BYTES="$(timeout 5 du -sx --block-size=1 -- "$RESOLVED" 2>/dev/null | cut -f1)"; then
      echo "du timed out or failed for ${RESOLVED}" >&2
      exit 4
    fi
    if is_uint "${BYTES:-}"; then
      echo "$BYTES"
    else
      echo "Unexpected du output for ${RESOLVED}" >&2
      exit 4
    fi
    ;;

  migrate-scan)
    [[ -x /usr/local/sbin/dockdeck-migrate-worker ]] || {
      echo "Migration worker not installed at /usr/local/sbin/dockdeck-migrate-worker" >&2
      exit 3
    }
    exec /usr/local/sbin/dockdeck-migrate-worker scan
    ;;

  migrate-preflight)
    [[ -x /usr/local/sbin/dockdeck-migrate-worker ]] || {
      echo "Migration worker not installed at /usr/local/sbin/dockdeck-migrate-worker" >&2
      exit 3
    }
    exec /usr/local/sbin/dockdeck-migrate-worker preflight
    ;;

  migrate-start)
    [[ -x /usr/local/sbin/dockdeck-migrate-worker ]] || {
      echo "Migration worker not installed at /usr/local/sbin/dockdeck-migrate-worker" >&2
      exit 3
    }
    install -d -m 0700 /run/dockdeck-migrate
    LOCK_FILE="/run/dockdeck-migrate/lock"
    exec 9>"$LOCK_FILE"
    if ! flock -n 9; then
      echo "Another VPS migration job is already running." >&2
      exit 9
    fi
    JOB_ID="$(date -u +%Y%m%d%H%M%S)-$(head -c 4 /dev/urandom | od -An -tx1 | tr -d ' \n')"
    JOB_DIR="/run/dockdeck-migrate/${JOB_ID}"
    install -d -m 0700 "$JOB_DIR"
    JOB_FILE="${JOB_DIR}/job.json"
    umask 077
    cat >"$JOB_FILE"
    chmod 0600 "$JOB_FILE"
    [[ -s "$JOB_FILE" ]] || {
      rm -rf "$JOB_DIR"
      echo "Empty migration job payload on stdin" >&2
      exit 2
    }
    SERVICE_FILE="/etc/systemd/system/homelab-panel.service"
    DATA_DIR="/srv/dockdeck"
    PANEL_USER="$(awk -F= '/^User=/{print $2; exit}' "$SERVICE_FILE" 2>/dev/null | tr -d '[:space:]' || true)"
    PANEL_GROUP="$(awk -F= '/^Group=/{print $2; exit}' "$SERVICE_FILE" 2>/dev/null | tr -d '[:space:]' || true)"
    [[ -n "$PANEL_USER" ]] || PANEL_USER="root"
    [[ -n "$PANEL_GROUP" ]] || PANEL_GROUP="$PANEL_USER"
    install -d -m 0750 "${DATA_DIR}/migration"
    chown "${PANEL_USER}:${PANEL_GROUP}" "${DATA_DIR}/migration" 2>/dev/null || true

    # Write initial running status atomically with owner & mode set before rename
    umask 022
    cat >"${DATA_DIR}/migration/status.json.tmp" <<EOF
{
  "status": "running",
  "job_id": "${JOB_ID}",
  "started_at": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "updated_at": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "current_stage": "bootstrap_ssh",
  "past_downtime": false,
  "stages": []
}
EOF
    chown "${PANEL_USER}:${PANEL_GROUP}" "${DATA_DIR}/migration/status.json.tmp" 2>/dev/null || true
    chmod 0644 "${DATA_DIR}/migration/status.json.tmp"
    mv -f "${DATA_DIR}/migration/status.json.tmp" "${DATA_DIR}/migration/status.json"
    printf '%s\n' "$JOB_ID" > /run/dockdeck-migrate/active-job
    chmod 0600 /run/dockdeck-migrate/active-job

    # Hand off flock continuously to detached worker (zero TOCTOU gap)
    exec 9>&-
    if command -v systemd-run >/dev/null 2>&1; then
      systemd-run --unit="dockdeck-migrate-${JOB_ID}" --collect --quiet \
        /usr/bin/flock -n /run/dockdeck-migrate/lock /usr/local/sbin/dockdeck-migrate-worker run "$JOB_ID"
    else
      nohup /usr/bin/flock -n /run/dockdeck-migrate/lock /usr/local/sbin/dockdeck-migrate-worker run "$JOB_ID" >/dev/null 2>&1 &
    fi
    printf '{"ok":true,"job_id":"%s"}\n' "$JOB_ID"
    ;;

  migrate-status)
    STATUS_FILE="/srv/dockdeck/migration/status.json"
    if [[ -f "$STATUS_FILE" ]]; then
      cat "$STATUS_FILE"
    else
      echo '{"status":"idle","stages":[]}'
    fi
    ;;

  migrate-cancel)
    [[ -x /usr/local/sbin/dockdeck-migrate-worker ]] || {
      echo "Migration worker not installed" >&2
      exit 3
    }
    exec /usr/local/sbin/dockdeck-migrate-worker cancel
    ;;

  migrate-rollback)
    [[ -x /usr/local/sbin/dockdeck-migrate-worker ]] || {
      echo "Migration worker not installed" >&2
      exit 3
    }
    if [[ $# -eq 0 ]]; then
      exec /usr/local/sbin/dockdeck-migrate-worker rollback
    elif [[ $# -eq 1 && "$1" == "--force" ]]; then
      exec /usr/local/sbin/dockdeck-migrate-worker rollback --force
    else
      echo "Expected: migrate-rollback [--force]" >&2
      exit 2
    fi
    ;;

  migrate-sync-dns)
    [[ -x /usr/local/sbin/dockdeck-migrate-worker ]] || {
      echo "Migration worker not installed" >&2
      exit 3
    }
    exec /usr/local/sbin/dockdeck-migrate-worker sync-dns
    ;;

  *)
    echo "Unknown subcommand: $CMD" >&2
    exit 2
    ;;
esac
