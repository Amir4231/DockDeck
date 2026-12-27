use chrono::Utc;
use sqlx::{FromRow, SqlitePool};

use crate::models::format_timestamp_short;

#[derive(Debug, Clone, FromRow)]
pub struct ActivityRow {
    pub id: i64,
    pub project_slug: String,
    pub action: String,
    pub actor: String,
    pub summary: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ActivityView {
    pub id: i64,
    pub project_slug: String,
    pub action_label: String,
    pub actor_label: String,
    pub summary: String,
    pub status_label: String,
    pub status_class: String,
    pub created_at: String,
}

pub async fn record_activity(
    pool: &SqlitePool,
    project_slug: &str,
    action: &str,
    actor: &str,
    summary: &str,
    status: &str,
) {
    let now = Utc::now().to_rfc3339();
    let safe_status = match status {
        "warn" | "error" => status,
        _ => "ok",
    };
    let _ = sqlx::query(
        r#"
        INSERT INTO activity_logs (project_slug, action, actor, summary, status, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        "#,
    )
    .bind(project_slug)
    .bind(action)
    .bind(actor)
    .bind(summary)
    .bind(safe_status)
    .bind(&now)
    .execute(pool)
    .await;
}

pub fn to_activity_view(row: ActivityRow) -> ActivityView {
    let action_label = match row.action.as_str() {
        "project_create" => "Project Created",
        "project_update" => "Project Updated",
        "project_delete" => "Project Deleted",
        "deploy_start" => "Deploy Triggered",
        "deploy_success" => "Deploy Succeeded",
        "deploy_failed" => "Deploy Failed",
        "container_start" => "Stack Started",
        "container_stop" => "Stack Stopped",
        "container_restart" => "Stack Restarted",
        "env_update" => "Env Updated",
        "env_import" => "Env Imported",
        "env_delete" => "Env Deleted",
        "settings_save" => "Settings Saved",
        "webhook_rotate" => "Token Rotated",
        "github_connect" => "GitHub Connected",
        "github_disconnect" => "GitHub Disconnected",
        "db_create" => "Database Created",
        "db_provision_failed" => "Database Failed",
        "db_link" => "Database Linked",
        "db_delete" => "Database Deleted",
        "auth_update" => "Auth Config Updated",
        "system_battery_thresholds" => "Battery Thresholds",
        "system_lid_policy" => "Lid Switch Policy",
        "system_backlight" => "Display Backlight",
        "system_power_profile" => "Power Profile",
        "system_cpu_tuning" => "CPU Tuning",
        "system_fan_level" => "Fan Control",
        "system_radio_toggle" => "Radio Control",
        "system_automation" => "Power Automation",
        "system_service_action" => "Host Service",
        "system_process_signal" => "Process Signal",
        "system_maintenance" => "System Maintenance",
        "system_host_power" => "Host Power",
        "system_self_update" => "DockDeck Update",
        "system_self_rollback" => "DockDeck Rollback",
        "system_snapshot" => "Backup Snapshot",
        "storage_auto_stop" => "Storage Auto-Stop",
        "storage_alert" => "Storage Alert",
        "storage_policy_update" => "Storage Policy Updated",
        "storage_incident_ack" => "Incident Acknowledged",
        "storage_incident_resolve" => "Incident Resolved",
        "agent_stop" => "Agent Stopped Container",
        "agent_restart" => "Agent Restarted Container",
        "webhook_test" => "Alert Webhook Test",
        "agent_token_rotate" => "Agent Token Rotated",
        "agent_token_revoke" => "Agent Token Revoked",
        "traffic_ip_ban" => "IP Banned",
        "traffic_ip_unban" => "IP Unbanned",
        "traffic_policy_update" => "Rate Limit Updated",
        "traffic_allowlist_add" => "Allowlist Added",
        "traffic_allowlist_remove" => "Allowlist Removed",
        "traffic_incident_ack" => "Traffic Incident Acknowledged",
        "traffic_incident_resolve" => "Traffic Incident Resolved",
        _ => "System Event",
    }
    .to_string();

    let actor_label = match row.actor.as_str() {
        "webhook" => "GitHub Webhook",
        "github_push" => "GitHub Push",
        "import" => "Repo Import",
        "rollback" => "Rollback",
        "auto_poll" => "Auto-Deploy Poller",
        "hermes-agent" => "Hermes Agent",
        "system" => "System",
        _ => "Control Panel",
    }
    .to_string();

    let (status_label, status_class) = match row.status.as_str() {
        "error" => ("Failed", "ledger-tag-crimson"),
        "warn" => ("Warning", "ledger-tag-amber"),
        _ => ("Recorded", "ledger-tag-emerald"),
    };

    ActivityView {
        id: row.id,
        project_slug: row.project_slug,
        action_label,
        actor_label,
        summary: row.summary,
        status_label: status_label.to_string(),
        status_class: status_class.to_string(),
        created_at: format_timestamp_short(&row.created_at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_activity_labels_for_storage_and_hermes() {
        let view = to_activity_view(ActivityRow {
            id: 1,
            project_slug: "media-api".into(),
            action: "storage_auto_stop".into(),
            actor: "hermes-agent".into(),
            summary: "Auto-stopped".into(),
            status: "warn".into(),
            created_at: "2026-12-27T04:00:00Z".into(),
        });
        assert_eq!(view.action_label, "Storage Auto-Stop");
        assert_eq!(view.actor_label, "Hermes Agent");

        let ban_view = to_activity_view(ActivityRow {
            id: 2,
            project_slug: "portfolio".into(),
            action: "traffic_ip_ban".into(),
            actor: "hermes-agent".into(),
            summary: "Banned 203.0.113.42".into(),
            status: "warn".into(),
            created_at: "2026-12-27T06:00:00Z".into(),
        });
        assert_eq!(ban_view.action_label, "IP Banned");
    }
}
