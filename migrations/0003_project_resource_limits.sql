-- DockDeck — Migration 0003: Per-Project Container Memory & CPU Limits

ALTER TABLE projects ADD COLUMN memory_limit_mb INTEGER;
ALTER TABLE projects ADD COLUMN cpu_limit TEXT NOT NULL DEFAULT '';
