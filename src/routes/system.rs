use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sysinfo::System;

use crate::error::{AppError, AppResult};
use crate::services::activity::record_activity;
use crate::services::github::get_setting;
use crate::services::system_control::{
    HostProcessItem, PowerAutomationConfig, SystemOverview, SystemServiceItem, save_power_automation,
    validate_backlight_device, validate_battery_name, validate_pid, validate_thresholds,
    validate_unit_name,
};
use crate::services::telemetry_history::{TelemetrySampleRow, fetch_recent_samples};
use crate::services::updater::{
    SnapshotManifest, UpdateStateFile, UpdateStatusResponse, is_newer_version,
    validate_snapshot_id,
};
use crate::state::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct OverviewQuery {
    #[serde(default)]
    pub refresh_probe: bool,
}

#[derive(Serialize)]
pub struct SystemOverviewResponse {
    pub overview: SystemOverview,
    pub battery_samples: Vec<TelemetrySampleRow>,
}

#[derive(Serialize)]
pub struct SystemActionResponse {
    pub ok: bool,
    pub message: String,
    pub overview: SystemOverview,
}

#[derive(Deserialize)]
pub struct BatteryThresholdsPayload {
    pub battery_name: Option<String>,
    pub start_threshold: Option<u8>,
    pub end_threshold: Option<u8>,
    pub conservation_mode: Option<bool>,
}

#[derive(Deserialize)]
pub struct LidPolicyPayload {
    pub policy: String,
}

#[derive(Deserialize)]
pub struct BacklightPayload {
    pub device: String,
    pub percent: u8,
}

#[derive(Deserialize)]
pub struct PowerProfilePayload {
    pub profile: String,
}

#[derive(Deserialize)]
pub struct CpuTuningPayload {
    pub governor: Option<String>,
    pub turbo_enabled: Option<bool>,
}

#[derive(Deserialize)]
pub struct FanLevelPayload {
    pub level: String,
}

#[derive(Deserialize)]
pub struct RadioTogglePayload {
    pub kind: String,
    pub blocked: bool,
}

#[derive(Debug, Deserialize, Default)]
pub struct ServicesQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Deserialize, Default)]
pub struct JournalQuery {
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub lines: Option<u16>,
}

#[derive(Debug, Deserialize, Default)]
pub struct ProcessesQuery {
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub q: String,
}

#[derive(Deserialize)]
pub struct ProcessSignalPayload {
    pub signal: String,
}

#[derive(Deserialize, Default)]
pub struct JournalVacuumPayload {
    pub size_mb: Option<u16>,
}

#[derive(Deserialize)]
pub struct HostPowerPayload {
    pub action: String,
    #[serde(default)]
    pub confirm_hostname: String,
}

async fn current_overview(state: &AppState, force_probe: bool) -> SystemOverview {
    let thermals = state.telemetry.thermals_snapshot();
    state
        .system_control
        .build_overview(
            &state.pool,
            &state.crypto,
            &state.docker,
            thermals,
            force_probe,
        )
        .await
}

pub async fn get_overview(
    State(state): State<AppState>,
    Query(q): Query<OverviewQuery>,
) -> AppResult<Json<SystemOverviewResponse>> {
    let overview = current_overview(&state, q.refresh_probe).await;
    let battery_samples = fetch_recent_samples(&state.pool, 6).await;
    Ok(Json(SystemOverviewResponse {
        overview,
        battery_samples,
    }))
}

pub async fn set_battery_thresholds(
    State(state): State<AppState>,
    Json(payload): Json<BatteryThresholdsPayload>,
) -> AppResult<Json<SystemActionResponse>> {
    let msg = if let Some(conservation) = payload.conservation_mode {
        let arg = if conservation { "1" } else { "0" };
        let out = state
            .system_control
            .run_helper(&["conservation-mode", arg])
            .await?;
        record_activity(
            &state.pool,
            "host",
            "system_battery_thresholds",
            "panel",
            &format!(
                "Battery conservation mode {}",
                if conservation { "enabled" } else { "disabled" }
            ),
            "ok",
        )
        .await;
        if out.is_empty() {
            "Updated Lenovo conservation mode".to_string()
        } else {
            out
        }
    } else {
        let bat = payload.battery_name.unwrap_or_else(|| "BAT0".to_string());
        let start = payload
            .start_threshold
            .ok_or_else(|| AppError::Validation("Missing start_threshold".into()))?;
        let end = payload
            .end_threshold
            .ok_or_else(|| AppError::Validation("Missing end_threshold".into()))?;
        validate_battery_name(&bat)?;
        validate_thresholds(start, end)?;

        let s_str = start.to_string();
        let e_str = end.to_string();
        let out = state
            .system_control
            .run_helper(&["battery-thresholds", &bat, &s_str, &e_str])
            .await?;
        record_activity(
            &state.pool,
            "host",
            "system_battery_thresholds",
            "panel",
            &format!("{} charge thresholds set to {}%–{}%", bat, start, end),
            "ok",
        )
        .await;
        if out.is_empty() {
            format!("Applied {} thresholds ({}%–{}%)", bat, start, end)
        } else {
            out
        }
    };

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: msg,
        overview,
    }))
}

pub async fn set_lid_policy(
    State(state): State<AppState>,
    Json(payload): Json<LidPolicyPayload>,
) -> AppResult<Json<SystemActionResponse>> {
    let policy = payload.policy.trim().to_ascii_lowercase();
    if policy != "ignore" && policy != "suspend" {
        return Err(AppError::Validation(
            "Lid policy must be 'ignore' or 'suspend'".into(),
        ));
    }

    let out = state
        .system_control
        .run_helper(&["lid-policy", &policy])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_lid_policy",
        "panel",
        &format!("Laptop lid-close policy set to {}", policy),
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: if out.is_empty() {
            format!("Lid switch policy set to {}", policy)
        } else {
            out
        },
        overview,
    }))
}

pub async fn set_backlight(
    State(state): State<AppState>,
    Json(payload): Json<BacklightPayload>,
) -> AppResult<Json<SystemActionResponse>> {
    validate_backlight_device(&payload.device)?;
    if payload.percent > 100 {
        return Err(AppError::Validation(
            "Backlight percent must be 0..100".into(),
        ));
    }

    let pct_str = payload.percent.to_string();
    let out = state
        .system_control
        .run_helper(&["backlight", &payload.device, &pct_str])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_backlight",
        "panel",
        &format!("Backlight {} set to {}%", payload.device, payload.percent),
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn set_power_profile(
    State(state): State<AppState>,
    Json(payload): Json<PowerProfilePayload>,
) -> AppResult<Json<SystemActionResponse>> {
    let profile = payload.profile.trim().to_ascii_lowercase();
    if !matches!(
        profile.as_str(),
        "power-saver" | "balanced" | "performance"
    ) {
        return Err(AppError::Validation(
            "Power profile must be power-saver, balanced, or performance".into(),
        ));
    }

    let out = state
        .system_control
        .run_helper(&["power-profile", &profile])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_power_profile",
        "panel",
        &format!("Power profile switched to {}", profile),
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn set_cpu_tuning(
    State(state): State<AppState>,
    Json(payload): Json<CpuTuningPayload>,
) -> AppResult<Json<SystemActionResponse>> {
    if payload.governor.is_none() && payload.turbo_enabled.is_none() {
        return Err(AppError::Validation(
            "Provide governor and/or turbo_enabled".into(),
        ));
    }

    let mut messages = Vec::new();

    if let Some(ref gov) = payload.governor {
        let g = gov.trim().to_ascii_lowercase();
        if !matches!(
            g.as_str(),
            "powersave" | "performance" | "schedutil" | "ondemand" | "conservative" | "userspace"
        ) {
            return Err(AppError::Validation(format!(
                "Unsupported CPU governor '{}'",
                g
            )));
        }
        let out = state
            .system_control
            .run_helper(&["cpu-governor", &g])
            .await?;
        messages.push(out);
    }

    if let Some(turbo) = payload.turbo_enabled {
        let arg = if turbo { "1" } else { "0" };
        let out = state
            .system_control
            .run_helper(&["turbo-boost", arg])
            .await?;
        messages.push(out);
    }

    let summary = messages.join(" · ");
    record_activity(
        &state.pool,
        "host",
        "system_cpu_tuning",
        "panel",
        &summary,
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: summary,
        overview,
    }))
}

pub async fn set_fan_level(
    State(state): State<AppState>,
    Json(payload): Json<FanLevelPayload>,
) -> AppResult<Json<SystemActionResponse>> {
    let level = payload.level.trim().to_ascii_lowercase();
    if !matches!(
        level.as_str(),
        "auto" | "full-speed" | "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7"
    ) {
        return Err(AppError::Validation(
            "Fan level must be auto, full-speed, or 0..7".into(),
        ));
    }

    let out = state
        .system_control
        .run_helper(&["fan-level", &level])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_fan_level",
        "panel",
        &format!("Fan level set to {}", level),
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn toggle_radio(
    State(state): State<AppState>,
    Json(payload): Json<RadioTogglePayload>,
) -> AppResult<Json<SystemActionResponse>> {
    let kind = payload.kind.trim().to_ascii_lowercase();
    if kind != "wifi" && kind != "bluetooth" {
        return Err(AppError::Validation(
            "Radio kind must be 'wifi' or 'bluetooth'".into(),
        ));
    }
    let action = if payload.blocked { "block" } else { "unblock" };

    let out = state
        .system_control
        .run_helper(&["rfkill", &kind, action])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_radio_toggle",
        "panel",
        &format!("{} {}", kind, if payload.blocked { "disabled" } else { "enabled" }),
        if kind == "wifi" && payload.blocked {
            "warn"
        } else {
            "ok"
        },
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn save_automation(
    State(state): State<AppState>,
    Json(payload): Json<PowerAutomationConfig>,
) -> AppResult<Json<SystemActionResponse>> {
    let saved = save_power_automation(&state.pool, &state.crypto, &payload).await?;
    record_activity(
        &state.pool,
        "host",
        "system_automation",
        "panel",
        &format!(
            "Power automation saved (AC-loss saver: {}, critical shutdown: {} @ {}%)",
            saved.ac_loss_power_saver,
            saved.critical_battery_shutdown,
            saved.critical_battery_percent
        ),
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: "Power automation rules saved".to_string(),
        overview,
    }))
}

pub async fn list_services(
    State(state): State<AppState>,
    Query(q): Query<ServicesQuery>,
) -> AppResult<Json<Vec<SystemServiceItem>>> {
    let items = state.system_control.list_services(&q.q, q.all).await;
    Ok(Json(items))
}

pub async fn control_service(
    State(state): State<AppState>,
    Path((unit, action)): Path<(String, String)>,
) -> AppResult<Json<serde_json::Value>> {
    validate_unit_name(&unit)?;
    let act = action.trim().to_ascii_lowercase();
    if !matches!(act.as_str(), "start" | "stop" | "restart" | "reload") {
        return Err(AppError::Validation(
            "Service action must be start, stop, restart, or reload".into(),
        ));
    }

    let out = state
        .system_control
        .run_helper(&["service", &act, &unit])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_service_action",
        "panel",
        &format!("systemd: {} {}", act, unit),
        if act == "stop" { "warn" } else { "ok" },
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": if out.is_empty() { format!("{} {} completed", act, unit) } else { out }
    })))
}

pub async fn get_journal(
    State(state): State<AppState>,
    Query(q): Query<JournalQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let target = if q.unit.trim().is_empty() || q.unit.trim() == "system" {
        "system".to_string()
    } else {
        let u = q.unit.trim().to_string();
        validate_unit_name(&u)?;
        u
    };
    let lines = q.lines.unwrap_or(120).clamp(20, 300).to_string();
    let logs = state
        .system_control
        .run_helper(&["journal", &target, &lines])
        .await?;

    Ok(Json(serde_json::json!({
        "unit": target,
        "logs": logs
    })))
}

pub async fn list_processes(
    State(state): State<AppState>,
    Query(q): Query<ProcessesQuery>,
) -> AppResult<Json<Vec<HostProcessItem>>> {
    let sort = if q.sort == "mem" { "mem" } else { "cpu" };
    let items = state.system_control.list_processes(sort, &q.q);
    Ok(Json(items))
}

pub async fn signal_process(
    State(state): State<AppState>,
    Path(pid): Path<u32>,
    Json(payload): Json<ProcessSignalPayload>,
) -> AppResult<Json<serde_json::Value>> {
    validate_pid(pid)?;
    let sig = payload.signal.trim().to_ascii_uppercase();
    if sig != "TERM" && sig != "KILL" {
        return Err(AppError::Validation(
            "Signal must be TERM or KILL".into(),
        ));
    }

    let pid_str = pid.to_string();
    let out = state
        .system_control
        .run_helper(&["kill-proc", &pid_str, &sig])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_process_signal",
        "panel",
        &format!("Sent SIG{} to PID {}", sig, pid),
        "warn",
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": out
    })))
}

pub async fn docker_prune(State(state): State<AppState>) -> AppResult<Json<SystemActionResponse>> {
    let out = state
        .docker
        .safe_system_prune()
        .await
        .map_err(|e| AppError::BadGateway(e.to_string()))?;

    record_activity(
        &state.pool,
        "host",
        "system_maintenance",
        "panel",
        "Ran safe Docker prune (dangling images, stopped containers, build cache)",
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn journal_vacuum(
    State(state): State<AppState>,
    payload: Option<Json<JournalVacuumPayload>>,
) -> AppResult<Json<SystemActionResponse>> {
    let size_mb = payload
        .and_then(|p| p.0.size_mb)
        .unwrap_or(200)
        .clamp(50, 2000)
        .to_string();
    let out = state
        .system_control
        .run_helper(&["journal-vacuum", &size_mb])
        .await?;

    record_activity(
        &state.pool,
        "host",
        "system_maintenance",
        "panel",
        &format!("Vacuumed systemd journal to {} MB", size_mb),
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn drop_caches(State(state): State<AppState>) -> AppResult<Json<SystemActionResponse>> {
    let out = state.system_control.run_helper(&["drop-caches"]).await?;
    record_activity(
        &state.pool,
        "host",
        "system_maintenance",
        "panel",
        "Dropped Linux page/dentry/inode caches",
        "ok",
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: out,
        overview,
    }))
}

pub async fn host_power(
    State(state): State<AppState>,
    Json(payload): Json<HostPowerPayload>,
) -> AppResult<Json<SystemActionResponse>> {
    let act = payload.action.trim().to_ascii_lowercase();
    if !matches!(
        act.as_str(),
        "reboot" | "poweroff" | "suspend" | "cancel" | "reboot-now" | "poweroff-now"
    ) {
        return Err(AppError::Validation("Invalid host power action".into()));
    }

    if matches!(
        act.as_str(),
        "reboot" | "poweroff" | "reboot-now" | "poweroff-now"
    ) {
        let host = System::host_name().unwrap_or_else(|| "homelab".to_string());
        if payload.confirm_hostname.trim() != host {
            return Err(AppError::Validation(format!(
                "Type exact hostname '{}' to confirm {}",
                host, act
            )));
        }
    }

    let out = state
        .system_control
        .run_helper(&["host-power", &act])
        .await?;
    record_activity(
        &state.pool,
        "host",
        "system_host_power",
        "panel",
        &format!("Host power action: {}", act),
        if act == "cancel" { "ok" } else { "warn" },
    )
    .await;

    let overview = current_overview(&state, false).await;
    Ok(Json(SystemActionResponse {
        ok: true,
        message: if out.is_empty() {
            format!("Executed host power action: {}", act)
        } else {
            out
        },
        overview,
    }))
}

// ============================================================================
// Health, Self-Update, Snapshot Backups & Rollback
// ============================================================================

#[derive(Debug, Deserialize, Default)]
pub struct UpdateStatusQuery {
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, Default)]
pub struct CreateSnapshotPayload {
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Deserialize)]
pub struct RollbackPayload {
    pub snapshot_id: String,
    #[serde(default)]
    pub binary_only: bool,
}

pub async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let db_ok = sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .is_ok();

    let status = if db_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (
        status,
        Json(serde_json::json!({
            "ok": db_ok,
            "version": env!("CARGO_PKG_VERSION"),
            "db_ok": db_ok,
        })),
    )
}

fn local_health_url(bind_addr: &str) -> String {
    let trimmed = bind_addr.trim();
    if let Some(rest) = trimmed.strip_prefix("0.0.0.0:") {
        format!("http://127.0.0.1:{}/api/v1/health", rest)
    } else {
        format!("http://{}/api/v1/health", trimmed)
    }
}

pub async fn get_update_status(
    State(state): State<AppState>,
    Query(q): Query<UpdateStatusQuery>,
) -> AppResult<Json<UpdateStatusResponse>> {
    let gh_token = get_setting(&state.pool, &state.crypto, "github_token")
        .await
        .ok()
        .flatten();
    let current_version = env!("CARGO_PKG_VERSION").to_string();

    let (latest_release, check_error, checked_at) = state
        .updater
        .check_latest_release(&state.config.update_repo, gh_token.as_deref(), q.force)
        .await;

    let update_available = latest_release
        .as_ref()
        .map(|r| is_newer_version(&current_version, &r.version))
        .unwrap_or(false);

    let (helper_installed, _) = state.system_control.check_helper(false).await;
    let can_self_update = cfg!(target_os = "linux") && helper_installed;
    let update_state = state.updater.read_update_state(&state.config);
    let last_log = state.updater.read_last_log(&state.config);
    let snapshots = state.updater.list_snapshots(&state.config);
    let diagnostics = state
        .updater
        .run_diagnostics(&state.pool, &state.config, helper_installed)
        .await;

    Ok(Json(UpdateStatusResponse {
        current_version,
        repo: state.config.update_repo.clone(),
        update_available,
        latest_release,
        check_error,
        checked_at,
        can_self_update,
        state: update_state,
        last_log,
        snapshots,
        diagnostics,
    }))
}

pub async fn apply_self_update(
    State(state): State<AppState>,
) -> AppResult<Json<serde_json::Value>> {
    if !cfg!(target_os = "linux") {
        return Err(AppError::Validation(
            "Self-update is only supported on Linux deployments (use Backup Snapshots locally).".into(),
        ));
    }

    let (helper_ok, _) = state.system_control.check_helper(false).await;
    if !helper_ok {
        return Err(AppError::BadGateway(
            "System Control root helper is not installed yet.".into(),
        ));
    }

    let gh_token = get_setting(&state.pool, &state.crypto, "github_token")
        .await
        .ok()
        .flatten();
    let (latest_opt, check_err, _) = state
        .updater
        .check_latest_release(&state.config.update_repo, gh_token.as_deref(), true)
        .await;

    let release = latest_opt.ok_or_else(|| {
        AppError::BadGateway(
            check_err.unwrap_or_else(|| "No release available to install.".into()),
        )
    })?;

    let current_version = env!("CARGO_PKG_VERSION").to_string();
    if !is_newer_version(&current_version, &release.version) {
        return Err(AppError::Conflict(format!(
            "Already running latest version v{}",
            current_version
        )));
    }

    let staged_bin = state
        .updater
        .stage_update_assets(&state.config, &release, gh_token.as_deref())
        .await?;

    let snapshot = state
        .updater
        .create_snapshot(&state.pool, &state.config, "pre-update")
        .await?;

    state.updater.write_update_state(
        &state.config,
        &UpdateStateFile {
            status: "applying".to_string(),
            from_version: current_version.clone(),
            to_version: release.version.clone(),
            snapshot_id: snapshot.snapshot_id.clone(),
            message: format!(
                "Applying update v{} -> v{} (auto-rollback armed with snapshot {})",
                current_version, release.version, snapshot.snapshot_id
            ),
            updated_at: Utc::now().to_rfc3339(),
            failure_tail: None,
        },
    );

    let staged_str = staged_bin.to_string_lossy().to_string();
    let health_url = local_health_url(&state.config.bind_addr);

    if let Err(err) = state
        .system_control
        .run_helper(&["self-update", &staged_str, &snapshot.snapshot_id, &health_url])
        .await
    {
        state.updater.write_update_state(
            &state.config,
            &UpdateStateFile {
                status: "failed".to_string(),
                from_version: current_version,
                to_version: release.version.clone(),
                snapshot_id: snapshot.snapshot_id.clone(),
                message: format!("Preflight failed before restart: {}", err),
                updated_at: Utc::now().to_rfc3339(),
                failure_tail: None,
            },
        );
        return Err(err);
    }

    record_activity(
        &state.pool,
        "host",
        "system_self_update",
        "panel",
        &format!(
            "Initiated DockDeck update to v{} (snapshot {})",
            release.version, snapshot.snapshot_id
        ),
        "ok",
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "snapshot_id": snapshot.snapshot_id,
        "target_version": release.version,
        "message": format!(
            "Update to v{} started. DockDeck will restart and verify health with automatic rollback if anything fails.",
            release.version
        )
    })))
}

pub async fn create_backup_snapshot(
    State(state): State<AppState>,
    payload: Option<Json<CreateSnapshotPayload>>,
) -> AppResult<Json<SnapshotManifest>> {
    let reason = payload
        .map(|p| p.0.reason)
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "manual".to_string());

    let manifest = state
        .updater
        .create_snapshot(&state.pool, &state.config, &reason)
        .await?;

    record_activity(
        &state.pool,
        "host",
        "system_snapshot",
        "panel",
        &format!(
            "Created backup snapshot {} (v{})",
            manifest.snapshot_id, manifest.version
        ),
        "ok",
    )
    .await;

    Ok(Json(manifest))
}

pub async fn delete_backup_snapshot(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    state.updater.delete_snapshot(&state.config, &id)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "deleted": id
    })))
}

pub async fn rollback_snapshot(
    State(state): State<AppState>,
    Json(payload): Json<RollbackPayload>,
) -> AppResult<Json<serde_json::Value>> {
    validate_snapshot_id(&payload.snapshot_id)?;
    if !cfg!(target_os = "linux") {
        return Err(AppError::Validation(
            "Live binary/service rollback runs on Linux deployments; use `dockdeck-doctor rollback` on Linux.".into(),
        ));
    }

    let snapshots = state.updater.list_snapshots(&state.config);
    if !snapshots.iter().any(|s| s.snapshot_id == payload.snapshot_id) {
        return Err(AppError::NotFound(format!(
            "Snapshot '{}' not found",
            payload.snapshot_id
        )));
    }

    let _ = state
        .updater
        .create_snapshot(&state.pool, &state.config, "pre-rollback")
        .await;

    let mode = if payload.binary_only {
        "binary-only"
    } else {
        "full"
    };
    let health_url = local_health_url(&state.config.bind_addr);

    state
        .system_control
        .run_helper(&["self-rollback", &payload.snapshot_id, mode, &health_url])
        .await?;

    record_activity(
        &state.pool,
        "host",
        "system_self_rollback",
        "panel",
        &format!(
            "Triggered {} rollback to snapshot {}",
            mode, payload.snapshot_id
        ),
        "warn",
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": format!("Rollback to {} ({}) initiated. DockDeck is restarting.", payload.snapshot_id, mode)
    })))
}
