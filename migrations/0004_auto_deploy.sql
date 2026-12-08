-- DockDeck — Migration 0004: Zero-Secrets Pull-Based Auto-Deploy

ALTER TABLE projects ADD COLUMN auto_deploy INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN auto_deploy_interval_secs INTEGER NOT NULL DEFAULT 60;
ALTER TABLE projects ADD COLUMN last_image_digest TEXT NOT NULL DEFAULT '';
