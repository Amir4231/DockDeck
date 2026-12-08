-- DockDeck Homelab Control Panel — Initial SQLite Schema (WAL Mode)

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY NOT NULL,
    value_encrypted BLOB NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    repo_url TEXT NOT NULL DEFAULT '',
    image_ref TEXT NOT NULL DEFAULT '',
    compose_mode TEXT NOT NULL DEFAULT 'simple_image'
        CHECK (compose_mode IN ('simple_image', 'custom_compose')),
    custom_compose_yaml TEXT NOT NULL DEFAULT '',
    webhook_secret_hash TEXT NOT NULL,
    webhook_token_encrypted BLOB NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS project_routes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    subdomain TEXT NOT NULL UNIQUE,
    container_service TEXT NOT NULL DEFAULT 'app',
    internal_port INTEGER NOT NULL DEFAULT 8000
);

CREATE INDEX IF NOT EXISTS idx_project_routes_project_id ON project_routes(project_id);

CREATE TABLE IF NOT EXISTS env_vars (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value_encrypted BLOB NOT NULL,
    is_build_arg INTEGER NOT NULL DEFAULT 0,
    UNIQUE(project_id, key)
);

CREATE INDEX IF NOT EXISTS idx_env_vars_project_id ON env_vars(project_id);

CREATE TABLE IF NOT EXISTS deployments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    image_tag TEXT NOT NULL DEFAULT 'latest',
    trigger_source TEXT NOT NULL DEFAULT 'manual',
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'running', 'success', 'failed')),
    logs TEXT NOT NULL DEFAULT '',
    started_at TEXT NOT NULL,
    finished_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_deployments_project_id_started
    ON deployments(project_id, started_at DESC);
