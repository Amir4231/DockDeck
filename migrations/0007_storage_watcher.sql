-- DockDeck — Migration 0007: Per-Container Storage Watcher, Policies & Flood Incidents

CREATE TABLE IF NOT EXISTS storage_policies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    container_name TEXT NOT NULL UNIQUE,
    project_slug TEXT NOT NULL DEFAULT '',
    limit_bytes INTEGER,
    warn_percent INTEGER NOT NULL DEFAULT 80,
    critical_percent INTEGER NOT NULL DEFAULT 90,
    emergency_stop_percent INTEGER NOT NULL DEFAULT 95,
    burst_mb_per_min INTEGER,
    is_protected INTEGER NOT NULL DEFAULT 0,
    auto_stop_enabled INTEGER NOT NULL DEFAULT 1,
    grace_until TEXT,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS storage_samples (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    recorded_at TEXT NOT NULL,
    container_name TEXT NOT NULL,
    container_id TEXT NOT NULL,
    project_slug TEXT NOT NULL DEFAULT '',
    writable_bytes INTEGER NOT NULL DEFAULT 0,
    volumes_bytes INTEGER NOT NULL DEFAULT 0,
    bind_mounts_bytes INTEGER NOT NULL DEFAULT 0,
    log_bytes INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER NOT NULL DEFAULT 0,
    eligible_bytes INTEGER NOT NULL DEFAULT 0,
    host_total_bytes INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_storage_samples_container_time
    ON storage_samples(container_name, recorded_at DESC);

CREATE TABLE IF NOT EXISTS storage_incidents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    container_name TEXT NOT NULL,
    container_id TEXT NOT NULL DEFAULT '',
    project_slug TEXT NOT NULL DEFAULT '',
    rule_kind TEXT NOT NULL CHECK (rule_kind IN ('capacity_warn', 'capacity_critical', 'capacity_emergency', 'flood_anomaly')),
    severity TEXT NOT NULL CHECK (severity IN ('warning', 'critical')),
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'acknowledged', 'resolved')),
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    total_bytes INTEGER NOT NULL,
    limit_bytes INTEGER NOT NULL,
    capacity_percent REAL NOT NULL,
    growth_mb_per_min REAL NOT NULL DEFAULT 0,
    baseline_mb_per_min REAL NOT NULL DEFAULT 0,
    action_taken TEXT NOT NULL DEFAULT 'alert_only',
    webhook_status TEXT NOT NULL DEFAULT 'not_sent',
    last_notified_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_storage_incidents_status_created
    ON storage_incidents(status, created_at DESC);
