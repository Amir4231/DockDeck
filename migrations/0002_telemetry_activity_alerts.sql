-- DockDeck — Migration 0002: Historical Telemetry Samples & Activity Audit Log

CREATE TABLE IF NOT EXISTS telemetry_samples (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    recorded_at TEXT NOT NULL,
    cpu_percent REAL NOT NULL,
    ram_percent INTEGER NOT NULL,
    disk_used_percent INTEGER NOT NULL,
    battery_percent INTEGER
);

CREATE INDEX IF NOT EXISTS idx_telemetry_samples_recorded_at
    ON telemetry_samples(recorded_at DESC);

CREATE TABLE IF NOT EXISTS activity_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_slug TEXT NOT NULL DEFAULT '',
    action TEXT NOT NULL,
    actor TEXT NOT NULL DEFAULT 'panel',
    summary TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok', 'warn', 'error')),
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_activity_logs_created_at
    ON activity_logs(created_at DESC);
