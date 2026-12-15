-- DockDeck — Migration 0006: Fast Local BuildKit Engine, Drag & Drop Deploys, Webhooks & Duration Tracking

ALTER TABLE projects ADD COLUMN build_mode TEXT NOT NULL DEFAULT 'local_buildkit';
ALTER TABLE projects ADD COLUMN github_webhook_id INTEGER;

UPDATE projects
SET build_mode = CASE
    WHEN trim(github_owner) != '' AND github_auto_wired = 1 THEN 'github_actions'
    WHEN trim(github_owner) = '' THEN 'prebuilt_image'
    ELSE 'local_buildkit'
END;

ALTER TABLE deployments ADD COLUMN build_mode TEXT NOT NULL DEFAULT 'local_buildkit';
ALTER TABLE deployments ADD COLUMN duration_ms INTEGER;
