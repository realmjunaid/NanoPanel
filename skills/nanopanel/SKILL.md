---
name: nanopanel
description: Manage a NanoPanel hosting panel (one Linux VPS) through its MCP server. Deploy and fix websites (static, WordPress, Laravel), Node.js and Python apps, Telegram/Discord bots, Compose container projects and AI agents (Hermes Agent, OpenClaw, n8n), plus databases, domains, SSL, env vars, cron, backups, logs and server health. Use when the user mentions NanoPanel, "my panel", or asks to deploy, debug, inspect or change a site, app, bot or container on their NanoPanel server.
license: AGPL-3.0-only
metadata:
  homepage: https://github.com/realmjunaid/NanoPanel
  repository: https://github.com/realmjunaid/NanoPanel-Skill
---

# NanoPanel

NanoPanel is a small, self-hosted hosting panel for ONE owner on ONE Ubuntu VPS (like a light cPanel or Dokploy). You drive it through its MCP server: every MCP tool runs the same code, checks and audit log as the panel's web UI.

## 1. Connect first

The panel serves MCP (Streamable HTTP) at `https://<panel address>/mcp`. The owner makes an **AI key** in the panel (sidebar: **AI access**) and gives it to you; it goes in the `Authorization: Bearer npk_...` header.

- Claude Code: `claude mcp add --transport http nanopanel https://<panel>/mcp --header "Authorization: Bearer <key>"`
- Other clients (Cursor, Codex, OpenCode, Hermes Agent, Antigravity and so on): the AI access page has a ready snippet for each one.

If the `nanopanel` tools (`panel_overview`, `list_projects`, ...) are not available, ask the owner to connect the MCP server. Never ask for their panel password: AI keys are the only way in.

This skill lives at https://github.com/realmjunaid/NanoPanel-Skill (mirror: https://gitlab.com/realmjunaid/NanoPanel-Skill). Update it with `npx skills update`. The panel's MCP server also serves this guide (`nanopanel_guide`), and that copy always matches the panel's version.

## 2. Rules

1. **Start with `panel_overview`.** It shows the panel version, your key's scope, server load, installed software, and every project and container project with exact names. Use those names; do not guess.
2. **Look before you change.** Read status, logs and settings first (`get_project`, `app_status`, `app_logs`, `site_log`, `container_status`). Change one thing at a time, then check it worked.
3. **Your key has a scope**, and the panel enforces it:
   - `read`: look only, and no secrets.
   - `operate`: also create, deploy, restart, env vars, files, SSL, backups, databases and containers up/down. No deleting.
   - `full`: also delete, restore, firewall and service start/stop.

   A "Refused ... scope" answer means: stop, and tell the owner what you wanted to do. Do not work around it.
4. **Destructive actions need the owner's clear "yes" in this conversation**: delete anything, restore a backup, push staging to live, change the firewall, stop a service. Make a backup first (`create_backup`). Delete tools need `confirm` set to the exact name, the same check as the panel's dialog.
5. **Secrets.** `get_env`, `database_password`, `read_file` and `container_get_compose` can return secrets. Use them for the job, but do not paste them into chat, code or commits unless the owner asks.
6. **Deploys wait for you.** `deploy_zip` and `git_deploy` wait up to `wait_secs` (default 50) and return `ok`, `failed` (with the end of the build log) or `running`. If it is still `running`, call `deploy_status` with `wait_secs`. A failed deploy leaves the old release live.
7. **Commands run without a shell.** `start_cmd`, `install_cmd`, `build_cmd` and cron commands take one program and its arguments: no `&&`, `|`, `>`, `$()`. Put more steps in a script in the code and run that.
8. Everything you do is written to the panel's audit log as `ai:<key name>`.

## 3. How the panel is built (what you are working with)

- **Projects** (`list_projects`) are of kind `static`, `wordpress`, `laravel`, `node`, `python`, `rust` (a compiled Linux program, for example Laravel for Rust) or `bot` (`telegram`/`discord`, Node.js or Python).
  - Names are 3-20 lowercase letters and digits, starting with a letter (`shop`, `api2`). A name cannot be changed later.
  - Each project runs as its own Linux user `np_<name>` with home `/home/np_<name>`. File tools use paths relative to that folder.
- **Web traffic**: Nginx on ports 80/443 with free Let's Encrypt SSL.
  - WordPress and Laravel run PHP through OpenLiteSpeed behind Nginx.
  - Node.js and Python web apps run under systemd on `127.0.0.1:$PORT`, and Nginx proxies to them.
  - Bots have no web server.
- **App projects** (Node.js, Python, bots, and Laravel code deploys) deploy into `releases/<id>/`; `current` points at the live release.
  - Each deploy runs install → build → start → health check. The switch is blue/green, so a failed deploy changes nothing.
  - Env vars live in `shared/.env`. Files the app must keep across deploys go in `data/` (stored in `shared/data`). SQLite files belong there.
  - Python apps get their own venv; Node.js versions are 18, 20, 22 and 24 (`install_node`).
- **Container projects** (`list_containers`) use rootless Podman.
  - Mode `compose` runs your own `compose.yml`, or one from `container_catalog`.
  - Mode `agent` runs a fixed AI-agent template (`hermes`, `openclaw`, `n8n`; see `container_templates`).
  - Compose files are checked: no privileged mode, host network or host folders. Ports bind to 127.0.0.1, and a domain is proxied to `port`.
- **Databases**: MySQL/MariaDB (default) and PostgreSQL. A database belongs to a project (`<project>_<suffix>`) or stands alone (`connect_database` puts its URL into an app's env).
- **Backups**: local, plus S3 or Google Drive if the owner set it up. Restores take a fresh backup first.
- **Not in NanoPanel**: email hosting, a DNS server (the owner sets DNS records at their registrar or Cloudflare), multiple users, phpMyAdmin.

## 4. Common jobs (short form)

| Job | Tools, in order |
|---|---|
| New Node.js/Python app from GitHub | `server_software` (runtime installed?) → `create_project` (kind, domain, `app.start_cmd`) → `git_connect` → `set_env` → `git_deploy` → `dns_check` → `issue_ssl` |
| New app from local code | same, but `deploy_zip` with the zipped code (≤ 25 MB, no `node_modules`/`venv`/`.git`) |
| New bot | `create_project` kind `bot` (+ `app.node` for Node.js) → `set_env` (token) → `deploy_zip`/`git_deploy` → `app_logs` |
| WordPress site | `create_project` kind `wordpress` → `dns_check` → `issue_ssl` → `wordpress_install` (SSL first, so WordPress saves an https address) |
| Laravel site | `create_project` kind `laravel` → `create_database` + `database_password` → `write_file` `app/.env` → `deploy_zip`/`git_deploy` (runs composer and migrations) → `clear_cache` |
| Static site | `create_project` kind `static` → `write_file` into `public/` (or `file_op unzip`) |
| AI agent or Compose app | `container_runtime` (install if needed) → `container_templates` / `container_catalog` → `container_create` (`start: true`) → `container_status` → `container_logs` |
| "My site is down" | `get_project` → `app_status` → `app_logs` / `site_log` (`nginx_error`, `php_error`) → `resource_usage` → fix → check again |
| Update env and restart | `set_env` → `app_control restart` → `app_logs` |

## 5. Before you deploy someone's code

Read the code first, then pick the kind and commands. Exact settings for each framework are in `references/stacks.md` (MCP: `nanopanel_guide` topic `stacks`).

| The code has | Kind | Typical `app` settings |
|---|---|---|
| Express / Fastify / Hono server | `node` | `install_cmd: "npm ci"`, `start_cmd: "node server.js"` |
| Next.js | `node` | `build_cmd: "npm run build"`, `start_cmd: "next start -H 127.0.0.1 -p {port}"` |
| Vite / React / Vue front end only | `static` | build on your side, upload `dist/` into `public/` |
| Flask | `python` | `install_cmd: "pip install -r requirements.txt"`, `start_cmd: "gunicorn -w 2 -b 127.0.0.1:{port} app:app"` |
| FastAPI | `python` | `start_cmd: "uvicorn main:app --host 127.0.0.1 --port {port}"` |
| Django | `python` | `build_cmd: "bash build.sh"` (collectstatic + migrate), `start_cmd: "gunicorn -w 2 -b 127.0.0.1:{port} mysite.wsgi:application"` |
| Laravel for Rust, Axum, Actix (compiled Linux program) | `rust` | zip of a Linux build: `start_cmd: "./laravel-store serve --port {port}"`, `health_path: "/up"`, optional `worker_cmd`/`scheduler_cmd`. Or from GitHub: `build_cmd: "cargo install --path . --root . --locked"`, `start_cmd: "./bin/laravel-store serve --port {port}"` (see stacks.md, section 7b) |
| Telegram / Discord bot (polling) | `bot` | `start_cmd: "python bot.py"` or `"node index.js"` with `node` set |
| Laravel (`artisan`) | `laravel` | no `app`; write `app/.env`, build Vite assets on your side |
| WordPress | `wordpress` | no `app`; `wordpress_install` after `issue_ssl` |

Check these in the code before the first deploy; they cause most failed deploys:

1. **Port and host**: a web app must listen on the `PORT` env var (or `{port}`) and `127.0.0.1`. Never a fixed port like 3000 or 8000.
2. **One command each**: install, build and start are single commands without a shell. Several steps: a script in the code, run with `bash script.sh`.
3. **Production server**: `next start`, `gunicorn`, `uvicorn`, `node dist/main.js`; not `npm run dev`, `nodemon` or `flask run`.
4. **Env vars**: everything the code reads from the environment is set with `set_env` before the deploy (build-time variables such as `NEXT_PUBLIC_*` too).
5. **Files that must survive a deploy** (SQLite, uploads, bot state) live in `data/`. Everything else in the release is replaced.
6. **The health check** (`health_path`, default `/`) must answer below 500 within 60 seconds of start.
7. **Clean zip**: no `node_modules`, venv, `.git` or `.env`; at most 25 MB (`git archive --format=zip -o app.zip HEAD` is a good way to make one). Bigger: `git_connect` + `git_deploy`.

## 6. Where to read more

| Need | File | MCP |
|---|---|---|
| Step-by-step jobs (new app incl. Rust, WordPress, Laravel, AI agent, Compose, databases, backups, staging, rollback) | `references/workflows.md` | `nanopanel_guide` topic `workflows` |
| Exact settings, env vars and traps per framework; what a deploy does step by step | `references/stacks.md` | topic `stacks` |
| Exact error messages, symptoms, causes and fixes | `references/troubleshooting.md` | topic `troubleshooting` |
| Every tool with its arguments and key level | `references/tools.md` | topic `tools` |

## 7. Reporting back

The panel owner may not read code. When you finish, say in plain words what you changed, what you checked (for example "the site answers on https://..."), and anything they must do themselves (DNS records, a stronger key scope, a GitHub connection in Settings).
