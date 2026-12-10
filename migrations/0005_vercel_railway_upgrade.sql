-- DockDeck — Migration 0005: Vercel + Railway GitHub Deploy, Managed Databases & Auth Sessions

ALTER TABLE projects ADD COLUMN github_owner TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN github_repo TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN github_branch TEXT NOT NULL DEFAULT 'main';
ALTER TABLE projects ADD COLUMN root_dir TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN framework TEXT NOT NULL DEFAULT 'docker';
ALTER TABLE projects ADD COLUMN workflow_path TEXT NOT NULL DEFAULT '.github/workflows/dockdeck.yml';
ALTER TABLE projects ADD COLUMN last_workflow_run_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN github_auto_wired INTEGER NOT NULL DEFAULT 0;

ALTER TABLE deployments ADD COLUMN commit_sha TEXT NOT NULL DEFAULT '';
ALTER TABLE deployments ADD COLUMN commit_message TEXT NOT NULL DEFAULT '';
ALTER TABLE deployments ADD COLUMN commit_author TEXT NOT NULL DEFAULT '';
ALTER TABLE deployments ADD COLUMN github_run_id INTEGER;
ALTER TABLE deployments ADD COLUMN github_run_url TEXT NOT NULL DEFAULT '';
ALTER TABLE deployments ADD COLUMN stage TEXT NOT NULL DEFAULT 'deploying';

CREATE TABLE IF NOT EXISTS managed_databases (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    engine TEXT NOT NULL CHECK (engine IN ('postgresql', 'mariadb', 'mysql', 'mongodb', 'redis', 'sqlite')),
    version TEXT NOT NULL DEFAULT 'latest',
    container_name TEXT NOT NULL UNIQUE,
    db_name TEXT NOT NULL,
    db_user TEXT NOT NULL,
    password_encrypted BLOB NOT NULL,
    internal_port INTEGER NOT NULL,
    host_port INTEGER,
    memory_limit_mb INTEGER NOT NULL DEFAULT 512,
    status TEXT NOT NULL DEFAULT 'stopped',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS auth_sessions (
    token_hash TEXT PRIMARY KEY NOT NULL,
    username TEXT NOT NULL,
    provider TEXT NOT NULL DEFAULT 'password',
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_auth_sessions_expires ON auth_sessions(expires_at);
