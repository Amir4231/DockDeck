# DockDeck v2 — Self-Hosted Vercel + Railway Control Panel Design Spec

**Date:** 2026-12-10  
**Project:** DockDeck (`c:\Users\secur\OneDrive\Desktop\myvps`)  
**Status:** Approved & In Execution

---

## 1. Objective
Transform DockDeck into a self-hosted **Vercel + Railway** deployment and infrastructure control panel on a single Debian homelab server while keeping its ultra-lightweight **~30 MB idle RAM** single-binary Rust footprint and offloading heavy builds to GitHub Actions + GHCR.

## 2. Core User Flows
1. **Connect GitHub → Select Repo → Deploy (Vercel Flow):**
   - Connect GitHub via **OAuth App** (when `GITHUB_CLIENT_ID`/`GITHUB_CLIENT_SECRET` are set in `.env` or Settings) or instant **Personal Access Token** (`repo`, `workflow`, `read:packages`, `write:packages`). Connecting GitHub automatically configures GHCR pull credentials.
   - Search and browse personal & organization GitHub repositories, pick a repo + branch + optional monorepo root directory.
   - DockDeck inspects the repository via GitHub REST API, auto-detects the framework (`Next.js`, `Vite`, `Node`, `Rust`, `Laravel`, `Python`, `Go`, `Static`, or existing `Dockerfile`), extracts exposed `PORT` and `.env.example` keys, pre-fills `<repo>.<base_domain>`, and lets the user paste secrets + build args inline before clicking **Deploy Project**.
   - Behind the scenes, DockDeck commits an optimized `Dockerfile` (only if missing and enabled) + `.github/workflows/dockdeck.yml`, syncs `is_build_arg` GitHub Actions repository variables, watches the GitHub Actions run and job steps live, pulls `ghcr.io/<owner>/<repo>:sha-<short>`, and brings up the Traefik v3 container with live line-by-line SSE logs.
   - A lightweight background `actions_watcher` polls GitHub Actions workflow runs for auto-deploy-enabled projects every 20s so subsequent `git push` events redeploy automatically with commit SHA, message, and author recorded—zero Tailscale OAuth secrets required inside GitHub Actions.
   - 1-click **Rollback** redeploys any previous `sha-<short>` image tag from deployment history.
2. **Railway-Style 1-Click Managed Databases:**
   - Provision isolated containers for **PostgreSQL**, **MariaDB**, **MySQL**, **MongoDB**, **Redis**, or embedded **SQLite** with random cryptographically generated passwords encrypted at rest (`AES-256-GCM`).
   - Reveal/copy internal Docker network URIs and optional host-mapped URIs on demand.
   - 1-click **Link to Project** injects `DATABASE_URL` / `REDIS_URL` straight into a project's encrypted `.env`.
3. **Interactive Container Web Terminal:**
   - Embedded `xterm.js` terminal bridged via Axum WebSocket to Bollard `docker exec` (`sh`/`bash` PTY with terminal resize support) for any running app, database, or host container.
4. **Opt-in Auth & Security Hardening:**
   - Optional lock gate (disabled by default for Tailscale-only single-operator access) toggleable in Settings with `scrypt` password hashing, `HttpOnly; SameSite=Lax` SQLite-backed sessions, and IP sliding-window rate limiting (`5 attempts / 5 min`).
5. **Ink Orbit Design System:**
   - Unified dark/light architectural design language ported from `AmirDevs Cloud` (`DESIGN.md`): matte carbon surfaces (`#0b0b0b`/`#121212`/`#181818`), 135° hatched canvas, 1px hairline borders, 12px corner registration brackets, sharp architectural left-bar ledger tags, cyan (`#06b6d4`) and emerald (`#22c55e`) telemetry accents, zero generic `rounded-full` status pills, and full 375px mobile responsiveness.

## 3. Tech Stack
- **Backend:** Rust (Edition 2024), Axum 0.8 (`macros`, `ws`), Tokio 1, SQLx 0.8 (SQLite WAL), Bollard 0.18, `reqwest` (`rustls-tls`), `scrypt`, `aes-gcm`, `sysinfo`, `rust-embed`.
- **Frontend:** Vite + React 19 + TypeScript + Tailwind CSS v4 + `lucide-react` + `@xterm/xterm` + `@xterm/addon-fit` + `react-router-dom`, compiled to `web/dist/` and embedded into the single Rust binary via `rust-embed`.
