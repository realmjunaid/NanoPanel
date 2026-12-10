# Personal Hosting Panel: Full Plan

A lightweight, fast, secure cPanel-style panel for one admin on a single VPS, built entirely with Claude Code. This file is the source of truth: copy the rules into `AGENTS.md` and build phase by phase.

## 1. Goals and scope

- **Personal use only.** One admin, no billing, no resellers, no multi-user, no email hosting, no own DNS server.
- **Priorities:** speed, low RAM, security.
- **Hosts:** WordPress, Laravel, Node.js, Python web apps, Python bots (Discord/Telegram), Docker/Podman Compose apps.
- The owner writes no code, so tests, logs and a final security review matter more than usual.

## 2. Final stack decisions

| Area | Decision |
| --- | --- |
| OS | Ubuntu 24.04 LTS |
| Panel backend | Rust (Axum, Tokio, SQLx, SQLite) |
| Panel frontend | React or Vue + Tailwind (served by the panel binary) |
| Panel own data | SQLite (encrypted secrets) |
| Front web server | Nginx on 80/443 (all SSL here) |
| PHP web server | OpenLiteSpeed on `127.0.0.1:8088` only (WordPress, Laravel) |
| PHP | `lsphp74` to `lsphp83` from the LiteSpeed repo |
| Node / Python web | Nginx reverse proxy to `127.0.0.1:PORT` + systemd |
| Python bots | systemd service only (polling mode needs no web server) |
| Containers | Podman (rootless preferred) with Compose, behind a `ContainerRuntime` trait so Docker can be swapped in |
| Site databases | MariaDB (shown as "MySQL/MariaDB" in UI, `DbEngine::Mysql`), PostgreSQL (optional), SQLite |
| SSL | Let's Encrypt via acme.sh or certbot, on Nginx only |
| Backups | Local + S3-compatible + Google Drive via `rclone`, encrypted with `age` |
| Alerts | Telegram bot |

Rejected: Apache (extra RAM, no benefit), phpMyAdmin and Adminer (replaced by own Database Manager), email hosting.

## 3. Architecture

```
Internet -> Nginx (80/443, SSL)
   |-- WordPress/Laravel -> OpenLiteSpeed 127.0.0.1:8088 (LSAPI, per-site user)
   |-- Node / Python web -> 127.0.0.1:PORT (systemd service)
   |-- Compose app       -> 127.0.0.1:PORT (Podman container)
Panel (own port, HTTPS, hidden behind Tailscale or IP allowlist)
   |-- web-api (non-root, Axum)  --Unix socket-->  root-agent (small, fixed command set)
```

- **Two processes:** `web-api` runs as a normal user and never touches root. `root-agent` runs as root, listens on a Unix socket, and accepts only a fixed list of typed commands. For a first version a single binary is acceptable, but keep all root-needed code in a separate module so it can be split later.
- **Panel is not public.** No webhooks, so the panel can sit fully behind Tailscale or an IP allowlist.
- **Config generation:** panel writes Nginx and OLS config from templates, runs `nginx -t`, then reloads. OLS reload via `lswsctrl reload`. Roll back the config file if the test fails.
- **Isolation:** every site/app/bot gets its own Linux user, its own folder, and its own systemd slice or service.

## 4. Site types and flows

### WordPress / Laravel

- Nginx proxies to OLS; OLS vhost per site, `suEXEC`/`setUIDMode` so PHP runs as the site user.
- Real client IP: Nginx sends `X-Forwarded-For` and `X-Forwarded-Proto`; OLS trusts only `127.0.0.1`. Avoid WordPress HTTPS redirect loops by honoring `X-Forwarded-Proto`.
- WordPress: LSCache plugin, no Nginx caching for these sites, one-click install (database, user, `wp-config.php` auto-created, charset `utf8mb4`).
- Laravel: document root `public/`, write access only for `storage/` and `bootstrap/cache/`, block web access to `.env`, queue worker and scheduler created as systemd service/cron. Octane (if used) is proxied through Nginx like Node.

### Node.js

- Deploy from GitHub (primary) or Zip upload (secondary).
- Per-site Node version (`fnm`), start command, port auto-assigned, app listens only on `127.0.0.1`.
- Release layout for zero downtime and rollback:

```
/home/site/
  releases/<timestamp>/
  current -> releases/<timestamp>   (symlink)
  shared/.env
```

- Deploy steps: fetch code, `npm ci`, optional build, start new release, health check, switch symlink; on failure keep the old release.
- `npm` install and build always run as the **site user**, with CPU/RAM/time limits, never as root.

### Python web app (Flask/FastAPI/Django)

- Gunicorn or Uvicorn in a per-site `venv`, systemd service, Nginx proxy. Same deploy flow as Node.

### Python bots

- Per-bot user, `venv`, `requirements.txt` install, `.env` with `chmod 600`.
- systemd service with `Restart=always`, `RestartSec=5`; start/stop/restart buttons; logs via `journalctl`.
- No Nginx unless it uses webhook mode or has a dashboard.

### Compose app (separate site type)

- Own folder and project name per site; upload/edit `compose.yml` and `.env`.
- Buttons: up, down, restart, pull, rebuild; container status, logs, CPU/RAM.
- Nginx proxies the domain to `127.0.0.1:PORT`.
- **Compose validator (warn-only for personal use, but keep the checks):** `privileged`, `network_mode: host`, `pid: host`, `cap_add`, socket mounts, and mounts outside the site folder.
- Ports must bind to `127.0.0.1` only, because container runtimes can bypass the firewall when bound to `0.0.0.0`.
- Separate network per site, log rotation (`max-size`) enforced.
- Test with 2-3 real apps (for example n8n, Nextcloud) on a test VPS and keep compatibility notes.
- Hide the Compose option and show an Install button if the runtime is not installed.

## 5. Deploy sources

- **GitHub:** fine-grained PAT (read-only `Contents` and `Metadata`), encrypted in the panel. Repo and branch list shown in the UI. Upgrade to a GitHub App later only if needed.
- **Manual deploy only:** a Deploy button fetches the latest commit and builds. No webhooks, no polling, no auto deploy.
- UI: deploy history, "update available" badge (commit compare on page load only), choose branch/commit, rollback button, live build log.
- Token passed through `GIT_ASKPASS`, never in the command line or the remote URL. Git URL must be `https://` or `git@` and validated.
- **Zip upload:** reject `../` and absolute paths (Zip Slip), block symlinks, apply size and file-count limits.

## 6. Resource limits (every site, app and bot)

Every site, app and bot has a **Resources** tab with editable limits, sensible defaults, and live usage next to each limit.

### Limits per type

| Limit | Node / Python / bot | Compose | PHP site (OLS) |
| --- | --- | --- | --- |
| CPU | `CPUQuota=` (e.g. 50% = half a core), `CPUWeight=` | `cpus:` | OLS/lsphp process limits + CPU priority |
| RAM | `MemoryMax=` (hard) and `MemoryHigh=` (soft) | `mem_limit:` | lsphp memory hard/soft limit + PHP `memory_limit` |
| Swap | `MemorySwapMax=` (default 0) | `memswap_limit:` | n/a |
| Processes | `TasksMax=` | `pids_limit:` | max lsphp children (`LSAPI_CHILDREN`) / process limit |
| Disk I/O | `IOWeight=`, optional `IOReadBandwidthMax=` / `IOWriteBandwidthMax=` | blkio options | `IOWeight` on site slice |
| Disk space | Soft quota per site folder (project quota if the filesystem supports it, otherwise a periodic size check with alert) | same, includes volumes | same |
| Open files | `LimitNOFILE=` | `ulimits:` | OLS limit |
| Request/exec time | n/a | n/a | `max_execution_time`, request timeout |
| Upload size | n/a | n/a | `upload_max_filesize`, `post_max_size` |
| Bandwidth | optional monthly counter from Nginx log, alert only | same | same |

### Behavior

- **Hard limit hit:** the kernel kills or throttles the process; the panel shows an "OOM killed" or "CPU throttled" event, and systemd restarts the service when `Restart=` allows.
- **Soft limit / 80% of any limit:** Telegram alert and a warning badge.
- **Presets:** Tiny, Small, Medium, Large, Unlimited, plus Custom. Defaults: bots Tiny (e.g. 256MB RAM, 25% CPU), Node/Python Small, WordPress Medium.
- **Build limits:** separate and stricter limits plus a timeout for `npm ci`, `npm run build`, `pip install` and image builds, so a build cannot starve the other sites.
- **Global guard:** keep a RAM and CPU reserve for the OS, MariaDB, Nginx and the panel itself. The panel refuses limits that oversubscribe RAM and warns on CPU oversubscription.
- **Validation:** all values are typed and range-checked (e.g. MemoryMax between 32MB and total RAM minus reserve). The values reach systemd only through the root agent, with no shell strings.

### Implementation notes

- Use cgroup v2. Apply limits with `systemctl set-property` or drop-in unit files, and read live usage from the same cgroup.
- **Caveat for PHP under OLS:** all sites share one OLS parent process, so a per-site cgroup does not apply automatically. Use OLS per-vhost external app limits (memory and process soft/hard limits, `LSAPI_CHILDREN`), PHP `memory_limit`, and `setrlimit`. If real hard isolation per WordPress site is needed later, run a dedicated lsphp or OLS instance per site in its own systemd service. Document this tradeoff in the UI.
- Compose limits are enforced in the generated override file, so a user compose file cannot remove them.

## 7. Database Manager (built in)

No phpMyAdmin or Adminer.

- **Phase 1:** create/delete database and user (own user per database, only that database), generated passwords, import (`.sql` / `.sql.gz`, via CLI, no PHP limits), export (`.sql.gz`), size and table list, row counts, automatic backup before every import, **WP-CLI search-replace** (with dry-run) for WordPress migration.
- **Phase 2 (later):** table structure, data browse with pagination and search, row edit, SQL runner (site-user only, read-only by default, query timeout, 1000 row limit).
- Engines behind a `DbEngine` trait: MariaDB, PostgreSQL, SQLite.
- MariaDB: service `mariadb`, client `mariadb` and `mariadb-dump`, listen on socket or `127.0.0.1` only, root via `unix_socket`, RAM tuning (`innodb_buffer_pool_size`) set automatically from VPS RAM at install. PostgreSQL: `shared_buffers` tuned likewise.
- Passwords via `--defaults-file`, never on the command line. Identifiers validated by whitelist `[a-z0-9_]`, quoted, values always bound as parameters.
- Install buttons for MariaDB and PostgreSQL so unused engines cost no RAM.

## 8. File Manager

- Confined to the site folder: canonicalize every path, reject anything outside, block symlinks.
- All operations run as the site user, never as root.
- Upload, download, code editor, rename, delete, zip/unzip (Zip Slip safe), permissions, `.env` editor.

## 9. Domains and SSL

- Multiple domains per site: one primary, aliases, `www` redirect.
- Check that DNS points at the server before requesting a certificate. DNS-01 support for Cloudflare and wildcard domains.
- One domain can belong to only one site.
- After every change: regenerate config, `nginx -t`, reload.
- Auto-renew SSL, alert on failure or on expiry within 14 days.

## 10. Backups

- **Contents:** site files, database dump, compose volumes and config. Exclude `node_modules`, caches, build output.
- **Modes:** automatic schedule per site (daily/weekly, own time, retention count) and manual Backup now / Restore / Download.
- **Local path:** `/var/backups/panel/<site>/`, owned by root, not readable or deletable by the site user.
- **Remote:** `BackupStorage` trait with Local, S3-compatible (R2, B2, AWS) and Google Drive, all through `rclone`. Build S3 first, Drive second.
- Encrypt with `age` before upload; credentials encrypted at rest.
- Backup status per site, failure alert, periodic **restore test**.
- Panel's own backup (SQLite database and config) runs on the same schedule.
- A backup kept only on the same VPS is not a real backup, so remote storage is required before relying on it.

## 11. Monitoring

- **Per site/app/bot:** CPU, RAM, disk, network, process count, uptime, restarts, request count and bandwidth from the Nginx log, and a usage-versus-limit bar from Section 6.
- **Source:** cgroup v2 for services and containers; per-user process sums for PHP sites.
- **Server dashboard:** whole-VPS CPU, RAM, swap, disk, load, and the status of Nginx, OLS, MariaDB, PostgreSQL, container runtime.
- **History:** sample every 15-30 seconds into SQLite; keep 24 hours of detail and 30 days of hourly averages, then purge. Disk size via `du` only a few times a day or on page open.
- **Alerts to Telegram:** site down, RAM or CPU near limit, disk at 90%, backup failed, SSL expiring, service crashed.

## 12. Must-have features

**Security**

- UFW manager (only 80, 443, SSH, panel port).
- Fail2ban for SSH, panel login and `wp-login`, with a banned-IP list and unban.
- Audit log (login, deploy, delete, restore, limit changes).
- Panel login with 2FA, Argon2 password hashing, session list, rate limiting, HttpOnly + Secure cookies.
- Panel on its own port behind Tailscale or an IP allowlist.

**Server**

- Cron job manager (runs as site user).
- Log viewer (Nginx/OLS, app, build) with live tail and search.
- Env variables manager per app.
- Swap setup and log rotation.
- Restart/reload buttons for each service.
- OS updates: `unattended-upgrades` on, pending updates shown in the panel.

**PHP and WordPress**

- Per-site PHP version and settings (`memory_limit`, `upload_max_filesize`, `post_max_size`, `max_execution_time`).
- One-click WordPress install; WP-CLI buttons (search-replace, plugin/core update, admin password reset).
- Optional Redis for object cache.
- Site clone and staging.

**Panel**

- Self-update with rollback.
- Telegram notifications and SSL auto-renew.

**Later (nice to have):** maintenance mode page, Podman image cleanup, site suspend/resume, basic rate limiting. Web terminal is deliberately skipped (use SSH).

## 13. Security rules for `AGENTS.md`

1. Never build shell strings. Always `Command::new("x").arg(...)` with separate arguments.
2. Validate every domain, username, path, database name and port with strict whitelists and length limits.
3. `web-api` never runs as root; privileged work goes only through the root agent's fixed, typed command set.
4. Every site/app/bot has its own Linux user. Builds and file operations run as that user.
5. Secrets (tokens, keys, DB and backup credentials) are encrypted at rest; `.env` files are `chmod 600`; no secrets in command lines, logs or URLs.
6. All file paths are canonicalized and confined; symlinks and Zip Slip are blocked.
7. Write config to a temp file, test it (`nginx -t`), then swap and reload; roll back on failure.
8. Apps and databases listen on `127.0.0.1` or a socket only.
9. Every destructive action (delete site, restore, import) takes an automatic backup first and is audit-logged.
10. For each feature, write tests, including abuse cases: path traversal, injection in names, malicious zip, malicious compose file.

## 14. Build phases

1. Auth, 2FA, panel skeleton, SQLite, audit log, root-agent socket.
2. Sites and users, domains, Nginx + OLS config generation.
3. SSL issuance and auto-renew.
4. Node, Python and bot deploy, systemd services, release/rollback.
5. **Resource limits** (systemd slices, OLS limits, presets, validation).
6. Databases (MariaDB, Phase 1 manager, WordPress one-click install, WP-CLI).
7. File manager, env manager, cron manager, log viewer.
8. GitHub PAT and manual deploy.
9. Compose site type with validator and enforced limits.
10. Monitoring and server dashboard.
11. Local backups, panel self-backup, then S3 and Google Drive.
12. Firewall, fail2ban, Telegram alerts, swap/log rotation, OS update status.
13. PHP per-site settings, Redis, clone/staging.
14. Panel self-update.
15. **Full security review** by Claude Code and, ideally, an experienced person, before exposing real sites.

Test every phase on a cheap test VPS or VM first, never on the production server.

## 15. Out of scope

Email hosting, own DNS server, billing, multi-user and resellers, webhooks and auto deploy, phpMyAdmin and Adminer, web terminal.

## 16. UI/UX design spec

The look and feel is inspired by modern deploy platforms such as OpenShip and Dokploy: clean, light, rounded, card-based, fast. Take the layout ideas only; do not copy any brand name, logo or asset. The owner uses the panel mostly from a phone, so mobile is a first-class target.

### Frontend stack

- React + Vite + TypeScript, Tailwind CSS, shadcn/ui (Radix) components, lucide icons, TanStack Query for data, TanStack Router for routes, Recharts for graphs, xterm.js for live logs, CodeMirror for the file editor.
- Built to static files and **embedded into the Rust binary** (`rust-embed`), so the panel is still one binary.
- Live data through Server-Sent Events or WebSocket: build logs, deploy progress, monitoring, log tail.

### Visual style

- Light and dark theme (follows system, toggle in the header). Neutral grays, one accent color, a single gradient only on the primary "New Project" button.
- Font: Inter (self-hosted, no external requests). Radius 12-16px, soft borders, subtle shadows, generous spacing.
- Every screen has designed **loading (skeleton), empty, error and success** states. Toasts for actions, confirm dialogs for destructive actions (type the site name to delete).
- Fully responsive: sidebar becomes a bottom bar or drawer on phones; tables become cards; all buttons at least 44px tall.

### Layout

- **Left sidebar.** Main: Home, Projects (all sites/apps/bots), Monitoring. Infrastructure: Server, Databases, Backups, Cron Jobs, Logs, Security (firewall, fail2ban, audit log). Bottom: **New Project** button, then account menu (2FA, sessions, settings, theme).
- **Home:** server health cards (CPU, RAM, disk, load), service status chips (Nginx, OLS, MariaDB, runtime), project list with status and quick actions, recent deploys, alerts.
- **Project page tabs:** Overview, Deploy, Domains, Files, Database, Env, Cron, Logs, Monitor, Backups, Resources, Settings.

### New Project wizard (modeled on the reference screenshot)

A 3-column page on desktop, stacked on mobile.

**Left and center column:**

1. **Type/Framework picker.** Top tabs: Frontend, Backend, Fullstack, Static, plus PHP, Bots and Compose. Grid of cards with logos: WordPress, Laravel, Next.js, Nuxt, SvelteKit, Remix, Express/NestJS, Django, Flask/FastAPI, Discord bot, Telegram bot, Static, Compose. A "Use detected" link auto-detects the framework from the repo.
2. **Deploy Configuration** (collapsible, defaults filled from the chosen framework): Build toggle, Start mode (Server / Worker / Static), Install command, Build command, Start command, Port, Node/Python/PHP version.
3. **Environment Variables** (collapsible): key/value rows, bulk paste from `.env`, secret masking.
4. **Resources** (collapsible): preset picker (Tiny, Small, Medium, Large, Custom) with CPU, RAM and process sliders from Section 6.

**Right column:**

1. **Source card:** GitHub repo picker (from the PAT), branch dropdown, or Zip upload tab.
2. **Domain card:** domain input, optional alias, "Add A and TXT record" helper with a **View records** dialog showing exactly what to set in DNS, a live DNS check, SSL status.
3. **Deploy button** (primary, black) with a **Deploy Summary** below (domain, framework, install/build/start, resources).

After pressing Deploy, show a full-screen live deploy view: steps (Clone, Install, Build, Start, Health check, Switch), streaming log, Cancel, and automatic rollback message on failure.

### Other key screens

- **Monitoring:** per-project CPU/RAM/disk/network charts with the limit drawn as a line, range picker (1h, 24h, 30d), restart and throttle events.
- **Files:** tree + editor tabs, drag-and-drop upload, breadcrumb, context menu.
- **Databases:** list with size, create wizard, import with progress bar, export, WordPress search-replace dialog with dry-run preview.
- **Backups:** timeline per project, Backup now, Restore (with preview and automatic pre-restore backup), destinations (Local, S3, Google Drive) with Test connection.
- **Logs:** live tail, search, level filter, download.
- **Security:** firewall rules, banned IPs, audit log with filters, sessions list.
- **Command palette** (Ctrl/Cmd+K): jump to any project, page or action.

## 17. "Every option works" quality bar

The owner cannot read code, so working behavior must be proven by tests, not by assumption.

1. **No dead UI.** Every button, toggle and field is wired to a real backend action. If a feature is not built yet, it is not shown (no placeholders or fake data).
2. **Definition of done** for each feature: backend endpoint, UI, input validation, error handling, audit log entry, unit tests, integration test, and an end-to-end browser test (Playwright) that clicks through the real flow.
3. **Idempotent and reversible actions.** Every config change is validated first (`nginx -t`), applied atomically, and rolled back on failure. Deploys keep the old release until the new one passes health check.
4. **Typed API contract.** Generate the TypeScript client from the Rust API types (OpenAPI via `utoipa`) so frontend and backend cannot drift.
5. **Clear errors.** Human-readable messages with the failing step and a suggested fix, never raw stack traces. Full detail goes to the log.
6. **Smoke test script.** `make smoke` on the test VPS creates one site of every type (WordPress, Laravel, Node, Python app, bot, Compose), deploys, checks HTTP 200, applies limits, takes a backup, restores it, then deletes everything. This must pass before each phase is called done.
7. **Performance targets:** idle panel under 50MB RAM, first page load under 1 second on a phone, UI actions respond within 200ms (long jobs run in the background with progress).

## 18. Repository layout

```
panel/
  AGENTS.md
  Cargo.toml                (workspace)
  crates/
    web-api/                Axum server, auth, REST + SSE, embeds frontend
    root-agent/             privileged daemon, Unix socket, fixed typed commands
    core/                   shared types, validators, config templates, errors
    runtime/                ContainerRuntime trait + Podman/Docker impls
    backup/                 BackupStorage trait + Local/S3/GDrive (rclone)
    db/                     DbEngine trait + MariaDB/PostgreSQL/SQLite
  frontend/                 React + Vite + TS + Tailwind + shadcn/ui
  templates/                nginx/, ols/, systemd/, compose/ (Tera templates)
  scripts/                  install.sh, smoke.sh, uninstall.sh
  tests/                    integration + e2e (Playwright)
  docs/                     PLAN.md (this document), SECURITY.md
```

## 19. AGENTS.md (paste-ready)

Copy the block below into `AGENTS.md` at the repository root.

```
# Project: Personal Hosting Panel

Goal: lightweight, fast, secure cPanel/Dokploy-style panel for ONE admin on ONE VPS.
Hosts WordPress, Laravel, Node, Python web apps, Python bots, Compose apps.
The owner does NOT read code. Prove behavior with tests; explain results in plain language.
Source of truth: docs/PLAN.md. If a request conflicts with it, ask first.

## Stack (fixed, do not change without asking)
- OS: Ubuntu 24.04 LTS. Backend: Rust (Axum, Tokio, SQLx, SQLite). Frontend: React+Vite+TS+Tailwind+shadcn/ui, embedded in the binary.
- Front web server: Nginx (80/443, all SSL). PHP: OpenLiteSpeed on 127.0.0.1:8088, lsphp from LiteSpeed repo.
- Node/Python web: Nginx -> 127.0.0.1:PORT + systemd. Bots: systemd only.
- Containers: Podman behind a ContainerRuntime trait (Docker swappable). Databases: MariaDB (UI label "MySQL/MariaDB", DbEngine::Mysql), PostgreSQL optional, SQLite.
- Backups: rclone + age to Local/S3/Google Drive. Alerts: Telegram.
- No email hosting, no DNS server, no billing, no multi-user, no webhooks, no phpMyAdmin/Adminer.

## Security rules (non-negotiable)
1. Never build shell strings. Use Command::new("x").arg(..) with separate args.
2. Validate every domain, username, path, DB name, port with strict whitelists + length limits.
3. web-api never runs as root. Root work goes only through root-agent (Unix socket, fixed typed commands).
4. One Linux user per site/app/bot. Builds, file operations and app processes run as that user.
5. Secrets encrypted at rest; .env files chmod 600; no secrets in args, logs, URLs. Git token via GIT_ASKPASS.
6. Canonicalize all paths and confine them to the site folder; block symlinks; prevent Zip Slip; limit zip size/count.
7. Config changes: write temp file -> validate (nginx -t) -> atomic swap -> reload; roll back on failure.
8. Apps and databases listen on 127.0.0.1 or sockets only. Container ports bind to 127.0.0.1.
9. Destructive actions take an automatic backup first and are written to the audit log.
10. Panel login: Argon2, 2FA, rate limiting, HttpOnly+Secure cookies. Panel on its own port behind Tailscale/IP allowlist.

## Engineering rules
- Work phase by phase from docs/PLAN.md Section 14. Do not start the next phase until the current one passes its tests and the smoke test.
- Every feature: endpoint + UI + validation + error handling + audit log + unit/integration tests + Playwright e2e. No dead buttons, no mock data.
- Each phase must include abuse-case tests: path traversal, injection in names, malicious zip, malicious compose file.
- Keep OS-specific code (apt, repos, paths) in one module so another distro can be supported later.
- Resource limits (systemd/cgroup v2, OLS limits, Compose limits) follow docs/PLAN.md Section 6.
- Idle panel RAM target < 50MB. Prefer small dependencies.
- Test only on the test VPS/VM, never on production.

## Communication
- Before coding a phase: show a short plan. After: summarize what works, what was tested, what is left, in plain language.
- If something is risky or ambiguous, ask one clear question instead of guessing.
```

## 20. First prompt for Claude Code (Phase 1)

```
Read AGENTS.md and docs/PLAN.md fully. Start Phase 1 only:
1. Create the Cargo workspace and the frontend project as in Section 18.
2. Build web-api with SQLite, first-run admin setup, Argon2 login, TOTP 2FA, session list, rate limiting, audit log.
3. Build root-agent with a Unix socket and ONE example typed command (service status) to prove the privilege split, with tests.
4. Build the frontend shell: login, 2FA setup, sidebar layout, Home page with real server stats (CPU, RAM, disk, load), light/dark theme, mobile layout, following Section 16.
5. Embed the frontend in the binary and write scripts/install.sh that installs the panel as two systemd services on Ubuntu 24.04, with the panel on its own HTTPS port.
6. Add unit, integration and Playwright tests, and a first version of scripts/smoke.sh.
Show me your plan before writing code. When finished, report what works, what you tested, and what remains.
```

## 21. Working method

1. Put this document at `docs/PLAN.md` (Docs can export it as Markdown) and the Section 19 block at `AGENTS.md`.
2. Create a private GitHub repo and a cheap Ubuntu 24.04 test VPS (2GB RAM or more).
3. Run the Phase 1 prompt. Review the plan Claude Code shows, then let it build.
4. At the end of each phase run `make smoke` on the test VPS and click through the UI yourself on your phone.
5. Commit after every phase and tag it, so you can roll back.
6. Before using the panel for real sites: run a dedicated security review prompt (command injection, privilege split, file confinement, secrets handling), apply the fixes, and if possible have an experienced person review it too.
7. Install on the production VPS only after a full smoke test and a successful backup-restore test.

## 22. Defaults chosen (change only if you want)

- Panel name: placeholder, decide later (shown in sidebar and login page).
- Container runtime: Podman with the trait for Docker.
- Panel access: own HTTPS port, restricted by Tailscale or IP allowlist.
- Google Drive backup is built after S3, because its OAuth is more complex.
- Phase 2 of the Database Manager (table browser, SQL runner) is built after the core phases.
- Older PHP versions (7.4, 8.0) are available on Ubuntu 24.04 through the LiteSpeed repo; verify each one on the test VPS in Phase 2.

## 23. Product name

The panel is named **NanoPanel**. This overrides the placeholder name in Section 22.

- Use "NanoPanel" in the sidebar header, login page, browser title, install script output and README.
- Repo name: `nanopanel`. Crates: `nanopanel-web-api`, `nanopanel-root-agent`, `nanopanel-core`. Binaries: `nanopanel` and `nanopanel-agent`. systemd units: `nanopanel.service`, `nanopanel-agent.service`. Config and data paths: `/etc/nanopanel/` and `/var/lib/nanopanel/`.
- Keep the name in one config constant (`PRODUCT_NAME`) so it can be changed later with a single edit.
- Before sharing the panel with anyone else, check the name: domain availability, GitHub, crates.io, and trademarks. Unrelated products named NanoPanel already exist in other industries (displays and medical imaging), so verify before any public release.

## 24. Decisions and review fixes (2026-12-09, overrides earlier sections)

**Web server rule:** PHP sites (WordPress, Laravel) run on OpenLiteSpeed behind Nginx. Everything else (Node, Python web, bots, static sites) is served by Nginx only. Nginx always owns 80/443 and SSL.

**Containers postponed:** the Compose site type (old Phase 9) moves to "Later". Keep the `ContainerRuntime` trait in `crates/runtime` as an empty interface, and hide Compose everywhere in the UI.

**Static site type:** Nginx serves `current/` (or `current/<output dir>`) directly. Same release/rollback layout as Node.

**Nginx + OLS consistency checks:**
- Nginx `client_max_body_size` >= PHP `upload_max_filesize`/`post_max_size`; Nginx `proxy_read_timeout` >= `max_execution_time`. One panel setting writes both.
- OLS trusts `X-Forwarded-*` only from `127.0.0.1`.
- OLS WebAdmin console (7080) bound to `127.0.0.1` or disabled.
- A domain change updates both configs; if either test fails, both roll back.

**Key management and recovery:**
- Master secret key lives at `/var/lib/nanopanel/master.key` (owned by the `nanopanel` service user, 0600, because web-api must decrypt secrets without root). `age` backup recipient key: the private key is shown once at install and must be stored offline (password manager). Without it, remote backups cannot be restored.
- Document a "restore everything onto a new VPS" procedure in `docs/RECOVERY.md`.
- `sudo -u nanopanel nanopanel reset-admin` (run over SSH) resets the admin password and 2FA.

**Root agent:** the command list is explicit in `crates/core` (`AgentCommand` enum). The socket is `0660 root:nanopanel`, and the agent also checks the peer UID with `SO_PEERCRED`.

**Redis:** per-site ACL user and key prefix; never one shared password.

**Self-update:** verify a SHA-256 checksum (and later a signature) before swapping the binary.

**Revised build phases (replaces Section 14):**
1. Auth, 2FA, panel skeleton, SQLite, audit log, root-agent socket, Telegram notifier, `reset-admin`.
2. Sites and Linux users, domains, Nginx + OLS config generation, static sites, **simple local backup** (files + DB dump) used before every destructive action.
3. SSL issuance and auto-renew, expiry alerts.
4. Node, Python and bot deploy (zip upload), systemd services, release/rollback.
5. Resource limits.
6. Databases (MariaDB, Phase 1 manager, WordPress one-click install, WP-CLI).
7. File manager, env manager, cron manager, log viewer.
8. GitHub PAT and manual deploy.
9. Monitoring and server dashboard.
10. Remote backups (S3, then Google Drive), panel self-backup, restore test.
11. Firewall, fail2ban, swap/log rotation, OS update status.
12. PHP per-site settings, Redis, clone/staging.
13. Panel self-update.
14. Full security review. A short security review also closes every phase.

**Smoke test is incremental:** `scripts/smoke.sh` tests only the features built so far; each phase adds its own steps.

**MVP:** Phases 1-4 plus the simple local backup are enough for first real use on a test VPS.
