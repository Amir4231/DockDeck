-- DockDeck — Migration 0008: Traffic / Rate Limit & DDoS Watcher (Cloudflare Tunnel + Traefik v3)

CREATE TABLE IF NOT EXISTS traffic_policies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_slug TEXT NOT NULL UNIQUE,
    rate_limit_enabled INTEGER NOT NULL DEFAULT 1,
    rate_limit_avg INTEGER NOT NULL DEFAULT 20,
    rate_limit_burst INTEGER NOT NULL DEFAULT 60,
    ip_ban_threshold_per_min INTEGER,
    ip_ban_429_threshold_per_min INTEGER,
    error_spike_percent REAL,
    auto_ban_enabled INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ip_bans (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ip TEXT NOT NULL,
    reason TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('auto_flood', 'auto_error_spike', 'operator', 'hermes_agent')),
    project_slug TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'expired', 'lifted')),
    requests_observed INTEGER NOT NULL DEFAULT 0,
    expires_at TEXT,
    created_at TEXT NOT NULL,
    lifted_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_ip_bans_status_ip
    ON ip_bans(status, ip);

CREATE TABLE IF NOT EXISTS traffic_allowlist (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    cidr_or_ip TEXT NOT NULL UNIQUE,
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS traffic_incidents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_slug TEXT NOT NULL DEFAULT '',
    container_name TEXT NOT NULL DEFAULT '',
    client_ip TEXT NOT NULL DEFAULT '',
    rule_kind TEXT NOT NULL CHECK (rule_kind IN ('ip_flood', 'route_spike', 'error_spike', 'net_io_spike')),
    severity TEXT NOT NULL CHECK (severity IN ('warning', 'critical')),
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'acknowledged', 'resolved')),
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    metric_value REAL NOT NULL DEFAULT 0,
    baseline_value REAL NOT NULL DEFAULT 0,
    action_taken TEXT NOT NULL DEFAULT 'alert_only',
    webhook_status TEXT NOT NULL DEFAULT 'not_sent',
    last_notified_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_traffic_incidents_status_created
    ON traffic_incidents(status, created_at DESC);

CREATE TABLE IF NOT EXISTS traffic_samples (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    recorded_at TEXT NOT NULL,
    scope TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('http_route', 'container_net')),
    requests_per_min INTEGER NOT NULL DEFAULT 0,
    errors_4xx INTEGER NOT NULL DEFAULT 0,
    errors_5xx INTEGER NOT NULL DEFAULT 0,
    rate_limited_429 INTEGER NOT NULL DEFAULT 0,
    rx_bytes_per_sec REAL NOT NULL DEFAULT 0,
    tx_bytes_per_sec REAL NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_traffic_samples_scope_time
    ON traffic_samples(scope, recorded_at DESC);
