# NanoPanel workflows

Step-by-step recipes for jobs on a NanoPanel server, using its MCP tools. Each step names the tool and the arguments that matter. Check the result of every step before the next one.

For the exact commands of a framework (Next.js, Nuxt, NestJS, Flask, FastAPI, Django, Streamlit, bots, Laravel) see `stacks.md` (MCP: `nanopanel_guide` topic `stacks`).

## Before any job

1. `panel_overview`: get exact project names, your key's scope, what is installed and whether GitHub and Podman are ready.
2. If the job needs a domain, the owner must point its DNS **A record** (and AAAA, if they use IPv6) at the server. The addresses are in `panel_overview` → `software.server_ips`. NanoPanel is not a DNS server. `dns_check` tells you when the records are right.

## Deploy a Node.js web app

1. `server_software`: is the Node.js major version you need in `stack.node`? If not, run `install_node` with that `version`.
2. `create_project`:
   - `name`: 3-20 lowercase letters and digits.
   - `kind`: `node`.
   - `domain`: for example `app.example.com`.
   - `app`: `{ node: "22", install_cmd: "npm ci", build_cmd: "npm run build" (only if there is a build step), start_cmd: "node server.js", health_path: "/" }`.

   The app must listen on `127.0.0.1` and on the port in the `PORT` environment variable. You can also write `{port}` in `start_cmd`, for example `npx next start -H 127.0.0.1 -p {port}`.
3. `set_env` with the app's variables in `set`, for example `{ "NODE_ENV": "production", "DATABASE_URL": "..." }`. Never set `PORT`, `HOST`, `PATH` or `HOME`.
4. Ship the code with one of these:
   - From GitHub: `git_connect` (`repo: "owner/name"`, `branch`), then `git_deploy`. GitHub must be connected in the panel's Settings first; `github_repos` lists what it can see.
   - From local files: zip the project without `node_modules`, `.git` or build output, base64-encode it, then call `deploy_zip`. At most 25 MB.
5. The deploy tool waits and returns `state`:
   - `ok`: done.
   - `failed`: read `log_tail`, fix the cause, deploy again.
   - `running`: call `deploy_status` with `wait_secs: 50` until it ends.
6. Check the app: `app_status` should say `active`. `app_logs` shows its output.
7. Run `dns_check`. When every domain points here, run `issue_ssl` (method `http`).

## Deploy a Python web app

Same as Node.js, with these differences:

1. In `server_software`, check that `stack.python` is true.
2. In `create_project`, use `kind: "python"` and `app: { install_cmd: "pip install -r requirements.txt", start_cmd: "gunicorn -b 127.0.0.1:{port} app:app" }`. Each release gets its own virtualenv; `pip` and `python` in commands use it. FastAPI example: `uvicorn main:app --host 127.0.0.1 --port {port}`.
3. Keep SQLite files and uploads in `data/`. That folder survives redeploys; the rest of the release folder is replaced each time.

## Deploy a Rust app (Laravel for Rust)

A Rust project is one compiled Linux program behind Nginx. Pick the route by where the code is:

**A. The owner has a Linux build (zip).**
1. `create_project` with `kind: "rust"`, a `domain` (or `temp_domain: true`) and `app: { start_cmd: "./laravel-store serve --port {port}", health_path: "/up", worker_cmd: "./laravel-store queue:work" }`. Use the real program name instead of `laravel-store`. `worker_cmd` and `scheduler_cmd` (for example `./laravel-store schedule:work`) are optional and each run as their own service.
2. `set_env` for the app's settings (APP_KEY, APP_ENV, DATABASE_URL and so on). `SERVER_HOST` and `SERVER_PORT` are set by the panel and are refused. For a database use `connect_database`: it writes a `mariadb://` DATABASE_URL.
3. `deploy_zip` (zip up to 25 MB: the program, `public/`, `resources/`, `storage/`; no `.env`, `.git`, `target/`). A bigger zip: tell the owner to upload it in the panel's Deploy tab. A Windows or macOS build is refused with a plain message.
4. `app_status` must show the app and the worker running; `app_logs` if not.

**B. Build from GitHub on the server.**
1. `create_project` as above, but `app: { build_cmd: "cargo install --path . --root . --locked", start_cmd: "./bin/laravel-store serve --port {port}", health_path: "/up", worker_cmd: "./bin/laravel-store queue:work" }`.
2. `git_connect`, then `git_deploy`. The first deploy installs Rust and builds for several minutes; wait with the deploy status. The repo must already contain `public/build` (no Node.js build runs on the server).
3. The server needs about 2 GB of free memory and a C compiler; the deploy stops early with a clear message if not. Then offer route A.

## Deploy a Telegram or Discord bot

1. `create_project`:
   - `kind: "bot"`, `bot_platform: "telegram"` or `"discord"`, no domain.
   - Python bot: `app: { install_cmd: "pip install -r requirements.txt", start_cmd: "python bot.py" }`.
   - Node.js bot: `app: { node: "22", install_cmd: "npm ci", start_cmd: "node bot.js" }`.
2. `set_env` with the bot token, for example `{ "BOT_TOKEN": "..." }`. The owner gives you the token. Do not repeat it back.
3. `deploy_zip` or `git_connect` + `git_deploy`.
4. `app_status` should say `active`. Then check `app_logs`: no tracebacks, and a "started" or "logged in" line.

## Create a WordPress site

1. `create_project` with `kind: "wordpress"`, `domain`, and optionally `php: "8.3"`.
2. `dns_check`. When the domain points here, run `issue_ssl`. Do this before installing, so WordPress saves an `https://` address.
3. `wordpress_install` with `title`, `admin_user`, `admin_email` and a long random `admin_password`. Give the password to the owner. The panel makes the database `<name>_wp` by itself.
4. Later maintenance:
   - Run `create_backup` first.
   - Then `wordpress` with `action: "core_update"` or `"plugin_update_all"`.
   - Afterwards, `clear_cache`.
5. To move a site to a new domain or to https:
   - `add_domain`, then `make_primary_domain`.
   - `wordpress` `search_replace` from the old URL to the new one: first with `dry_run: true`, then with `dry_run: false`.
   - `clear_cache`.

## Create a Laravel site

1. `create_project` with `kind: "laravel"`, `domain` and `php` (the version your `composer.json` needs).
2. `create_database` with `suffix: "main"`. This makes the database `<name>_main`. Get its password with `database_password`.
3. `write_file`, path `app/.env`, with the app's settings: `APP_KEY`, `APP_URL`, and `DB_CONNECTION=mysql`, `DB_HOST=127.0.0.1`, `DB_DATABASE=<name>_main`, `DB_USERNAME`, `DB_PASSWORD`. A deploy refuses to run while the site has no `.env`.
4. `deploy_zip` or `git_connect` + `git_deploy`. A deploy:
   - runs `composer install`,
   - backs up the database,
   - runs `php artisan migrate`,
   - only then swaps the code in.

   `storage/` is kept across deploys.
5. `clear_cache`, then `site_log` with `source: "php_error"` if anything is wrong.
6. `issue_ssl` once `dns_check` is green.
7. Scheduled tasks: `create_cron` with `schedule: "* * * * *"` and `command: "php artisan schedule:run"`.

## Create a static site

1. `create_project` with `kind: "static"` and `domain`.
2. Put the files in `public/`:
   - One file at a time: `write_file`, for example path `public/index.html`.
   - Many files: `write_file` a zip to `public/site.zip`, run `file_op` with `op: "unzip"`, `path: "public/site.zip"`, `dest: "public"`, then remove the zip with `delete_files` (needs a `full` key) or leave it.
3. `dns_check`, then `issue_ssl`.

## Run an AI agent (Hermes Agent, OpenClaw, n8n)

1. `container_runtime`. If Podman is not installed, run `container_install_runtime`.
2. `container_templates`: read the template's required settings and secrets, for example model provider API keys.
3. `container_create`:
   - `mode: "agent"`, `template: "hermes" | "openclaw" | "n8n"`, `name`.
   - Optionally `domain`.
   - `settings` and `secrets` as `{ NAME: value }`.
   - `dashboard_password` if the template has a dashboard.
   - `start: true`.
4. `container_status`: every service should be running. `container_logs` shows each service's output.
5. With a domain: `container_issue_ssl` after the DNS points here.
6. To change keys or settings: `container_set_agent`, then `container_action` with `action: "restart"`.

## Run a Compose app

1. `container_runtime`. Install Podman if it is missing.
2. Get the compose file:
   - From a catalog app: `container_catalog`, then `container_catalog_compose` with `id` (and `domain`).
   - Or write your own `compose.yml`. Rules: images from a registry with a pinned tag; no `privileged`, `cap_add` of dangerous capabilities, host network or host-folder mounts (use named volumes); publish the web port to a local port.
3. `container_create`:
   - `mode: "compose"`, `name`.
   - `compose`, and `env` for the `.env` text.
   - `port`: the local port the domain proxies to.
   - `domain`, `start: true`.
4. `container_status` and `container_logs`.
5. Changes later:
   - Edit the file: `container_update_compose`, then `container_action` with `action: "restart"`.
   - Newer images, with an automatic backup and rollback: `container_action` with `action: "update"`.

## Ship new code to an existing app

1. `get_project` and `list_releases`: what is live now.
2. If env vars changed in the code, `set_env` first.
3. GitHub projects: `git_deploy` (it takes the branch's latest commit; `git_status` shows which). Zip projects: `deploy_zip` with the new zip.
4. `ok`: check `app_status` and open the domain. `failed`: the old release is still live; read `log_tail`, fix, deploy again.
5. If the new release misbehaves after going live: `rollback_release` to the previous `release` id.

## Add a domain to a project

1. The owner points the new domain's A record at the server (`panel_overview` → `software.server_ips`).
2. `add_domain` with `domain`. `dns_check` until it points here.
3. `issue_ssl` again: the certificate is re-issued with every domain.
4. To make it the main address: `make_primary_domain`. WordPress also needs `wordpress` `search_replace` from the old URL to the new one.

## Move an app from another host

1. Get the code (GitHub repo, or a zip from the owner) and the list of env vars from the old host.
2. Create the project and settings for its stack (`stacks.md`), `set_env`, deploy.
3. Data: SQLite files and uploads go into `data/` (`write_file` / `file_op` `unzip` into `shared/data`). For MySQL or PostgreSQL, the owner imports the dump on the panel's Databases page.
4. Test on a temporary domain if the owner has one, then switch DNS of the real domain (`add_domain`, `dns_check`, `issue_ssl`).

## Databases for an app

- Project database: `create_database` (`name`, `suffix`). It returns the password once; `database_password` shows it again later. Host `127.0.0.1`. Port 3306 for MySQL/MariaDB, 5432 for PostgreSQL.
- Standalone database: `create_standalone_database` (`name`, `engine: "mysql" | "postgres"`). Then `connect_database` (`database`, `project`) writes the connection into the app's env. Then `app_control` with `action: "restart"`.
- Inspect a database: `database_tables`.

## Change env vars or settings

- App env: `set_env` merges your changes (`set`, `unset`) into the existing variables. Then `app_control` with `action: "restart"`.
- App commands or Node version: `update_app_settings`, then deploy again.
- PHP site settings (PHP version, upload size, memory, run time): `update_project_settings`.
- RAM or CPU limits: `get_limits` (also shows free capacity), then `set_limits` with a `preset` or single values.

## Backups and restores

- `create_backup` before risky changes. `list_backups` and `remote_backups` show what exists.
- Restores need a `full` key and the owner's clear yes:
  - `restore_backup` uses a local file.
  - `restore_remote_backup` uses a file from S3 or Google Drive.

  The panel takes a fresh backup before restoring.

## Staging

1. `create_staging` copies a project, files and databases, to a new staging project.
2. Change and test the copy.
3. `push_staging` copies it over the live project. It needs a `full` key, the owner's yes, and `confirm` set to the **live** project's name. The live project is backed up first.

## Roll back a bad deploy

1. `list_releases` shows the earlier releases.
2. `rollback_release` with the `release` id makes that one live again.
3. Check with `app_status` and `app_logs`.

## Health check of the whole server

1. `panel_overview`, then `server_status` for CPU, RAM, disk and load.
2. `server_metrics` with `range: "24h"` for trends, and `bandwidth` for this month's traffic.
3. `server_services`: anything failed? `service_restart` restarts a service (operate). Stopping or starting one needs a `full` key.
4. For each busy project: `resource_usage` and `project_metrics`.
5. `audit_log`: what changed recently.
