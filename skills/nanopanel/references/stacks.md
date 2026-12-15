# NanoPanel stack guide: exact settings per framework

Use this when you have the owner's code and must choose the project kind and the commands. Each entry gives the `create_project` arguments that work, the env vars the code needs, and the traps that make deploys fail.

## 1. What the panel does with an app (read once)

These are fixed facts of every Node.js, Python and bot project. Plan the commands around them.

**The deploy, step by step** (`deploy_zip` or `git_deploy`):

1. **Unpack** the code into a new folder `releases/<id>/`. If the zip has one folder at the top (as GitHub downloads do), that folder is removed. At most 50,000 files.
2. **Runtime**: Node.js projects use the Node version in `node` (18, 20, 22 or 24). Python projects get a fresh virtualenv in `releases/<id>/.venv`, made with the server's `python3` (Ubuntu 24.04: Python 3.12). There is no other Python version.
3. **Install**: `install_cmd` runs in the release folder, as the project's user.
4. **Build**: `build_cmd` runs the same way.
   - Install and build get the project's env vars from `shared/.env`, plus `CI=true`. `NODE_ENV` is not set here, so `npm ci` also installs devDependencies, which most builds need.
   - Build limits by default: 1024 MB RAM, one CPU core, 15 minutes. Raise them with `set_limits` (`build_memory_mb`, `build_timeout_secs`) when a big build is killed.
5. **Persistent data**: the release's `data/` folder is linked to `shared/data/`, which survives deploys. On the very first deploy, a `data/` folder in the code seeds it; after that the shared copy wins.
6. **Start**: `start_cmd` runs under systemd as the project's user.
   - Web apps (`node`, `python`) get `PORT` and `HOST=127.0.0.1`; `{port}` in `start_cmd` is replaced with the same port. Ports are 20000-29999, and there are two (blue/green), so never hard-code a port.
   - Node.js apps get `NODE_ENV=production`; Python apps get `PYTHONUNBUFFERED=1`.
   - The project's env vars come from `shared/.env` (set with `set_env`).
7. **Health check**:
   - Web apps: a plain `GET <health_path>` to `127.0.0.1:<port>`, every half second for up to 60 seconds. Any answer below 500 passes, so redirects and 404 pass too. If the process exits, the deploy fails at once.
   - Bots: the process must still be running after 5 seconds. The old bot is stopped first, so a token is never polled twice.
8. **Switch**: Nginx moves to the new port, `current` points at the new release, and the old one stops. 5 good releases are kept for `rollback_release`.

If any step fails, nothing changes: the old release stays live. The deploy result has the last lines of the log.

**Commands run without a shell.** `install_cmd`, `build_cmd`, `start_cmd` and cron commands are split into words and run directly:

- Not allowed anywhere: `| & ; < > $ \` ( ) \ * ? ~ { }` (only `{port}` is allowed, and only in `start_cmd`). At most 300 characters.
- The program must be a plain name found on the PATH (`node`, `npm`, `npx`, `python`, `pip`, `gunicorn`, `bash`, ...) or `./something` in the code.
- PATH, in this order: the Node.js runtime (Node projects) or the release's `.venv/bin` (Python projects), then `node_modules/.bin`, then `/usr/local/bin:/usr/bin:/bin`. So `next`, `vite`, `tsx` and other package binaries work by name after `npm ci`.
- More than one step: put them in a script in the code and run it with `bash`, for example `build_cmd: "bash deploy/build.sh"`. Prefer `bash script.sh` over `./script.sh`: zips made on Windows lose the "executable" bit, and `./script.sh` then fails.
- Quotes work for arguments with spaces: `gunicorn 'app:create_app()' -w 2`.

**Where an app can write.** The app runs in a sandbox: it can write only inside its own home `/home/np_<name>`, and `/tmp` is private to it. Anything written inside the release folder is lost at the next deploy, except `data/`. So:

- SQLite files, uploads, caches you want to keep: put them in `data/` (for example `DATABASE_URL=sqlite:///data/app.db`, or the absolute path `/home/np_<name>/shared/data/app.db`).
- Logs: write to stdout/stderr. `app_logs` reads them from the journal.

**Web traffic.** Nginx proxies `https://<domain>` to the app with `Host`, `X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host` set, and WebSockets work. Requests time out after 300 seconds, and request bodies over the project's upload limit (64 MB by default) get `413`. Tell the framework it is behind a proxy (trust proxy, `ProxyFix`, `SECURE_PROXY_SSL_HEADER`), so it builds `https://` links.

## 2. Choose the kind from the code

| The code has | Kind | Notes |
|---|---|---|
| `package.json` with a server (`express`, `fastify`, `next`, `nuxt`, `@nestjs/core`, `hono`, SvelteKit or Astro with the node adapter, `remix`) | `node` | Section 3 |
| `package.json` for a front end only (Vite, React, Vue, Angular, plain HTML build) | `static` | Build it on your side and upload the output. Section 4 |
| `requirements.txt` or `pyproject.toml` with `flask`, `fastapi`, `django`, `streamlit`, `gradio` | `python` | Section 5 |
| A bot that polls (python-telegram-bot, aiogram, pyTelegramBotAPI, discord.py, telegraf, grammy, discord.js) | `bot` | Section 6. A bot that uses webhooks needs a domain: make it `node` or `python` instead. |
| `artisan` and `composer.json` | `laravel` | Section 7 |
| WordPress, or the owner wants a blog/shop | `wordpress` | Section 8 |
| `compose.yml` / `docker-compose.yml`, or a ready app (Uptime Kuma, Gitea, ...) | container, mode `compose` | `workflows.md`, "Run a Compose app" |
| Hermes Agent, OpenClaw, n8n | container, mode `agent` | `workflows.md`, "Run an AI agent" |
| Only HTML/CSS/JS files | `static` | Section 4 |

## 3. Node.js apps

Common to all: `kind: "node"`, `app.node` set to the version `package.json` `engines.node` asks for (default `"22"`). Check `server_software` → `stack.node` and run `install_node` if it is missing.

**Install command by lock file:**

| Lock file | `install_cmd` |
|---|---|
| `package-lock.json` | `npm ci` |
| no lock file | `npm install` |
| `pnpm-lock.yaml` | `npx --yes pnpm@9 install --frozen-lockfile` |
| `yarn.lock` (Yarn 1) | `npx --yes yarn@1 install --frozen-lockfile` |
| `bun.lockb` / `bun.lock` | not supported; convert to npm (`npm install` creates `package-lock.json`) |

Use the same tool in the build command (`npx --yes pnpm@9 run build`).

### Express, Fastify, Hono, Koa (plain server)

```json
{ "name": "api", "kind": "node", "domain": "api.example.com",
  "app": { "node": "22", "install_cmd": "npm ci", "build_cmd": "", "start_cmd": "node server.js", "health_path": "/" } }
```

- The code must listen on `process.env.PORT` and host `127.0.0.1` (or `process.env.HOST`). Express: `app.listen(process.env.PORT, process.env.HOST)`. Fastify: `fastify.listen({ port: Number(process.env.PORT), host: process.env.HOST })`.
- TypeScript: `build_cmd: "npm run build"`, `start_cmd: "node dist/server.js"`. Do not use `ts-node` or `tsx watch` in production.
- Express behind the proxy: `app.set("trust proxy", 1)`.

### Next.js

```json
{ "name": "web", "kind": "node", "domain": "example.com",
  "app": { "node": "22", "install_cmd": "npm ci", "build_cmd": "npm run build", "start_cmd": "next start -H 127.0.0.1 -p {port}", "health_path": "/" } }
```

- `NEXT_PUBLIC_*` variables are baked in at build time: `set_env` them **before** the deploy.
- Big builds can run out of the 1024 MB build memory ("JavaScript heap out of memory", or the log just stops): `set_limits` with `build_memory_mb: 2048`, and `NODE_OPTIONS=--max-old-space-size=1800` via `set_env`.
- `output: "standalone"` also works: `start_cmd: "node .next/standalone/server.js"`. Then the build script must copy `public` and `.next/static` into `.next/standalone`; use `bash build.sh` for that.
- Image optimisation works (`sharp` is installed by `npm ci`).

### Nuxt 3

`build_cmd: "npm run build"`, `start_cmd: "node .output/server/index.mjs"`. Nuxt reads `PORT` and `HOST` by itself (it also reads `NITRO_PORT` and `NITRO_HOST`).

### NestJS

`build_cmd: "npm run build"`, `start_cmd: "node dist/main.js"`. In `main.ts`: `await app.listen(process.env.PORT, process.env.HOST)`.

### SvelteKit, Astro, Remix (server mode)

- SvelteKit with `@sveltejs/adapter-node`: `start_cmd: "node build"`. It reads `PORT` and `HOST`. Set `ORIGIN=https://<domain>` with `set_env`, or form posts fail with "Cross-site POST form submissions are forbidden".
- Astro with `@astrojs/node` (`mode: "standalone"`): `start_cmd: "node dist/server/entry.mjs"`.
- Remix / React Router: `start_cmd: "npm run start"`. Check that its start script listens on `PORT`.
- If they are fully static (no server), use section 4 instead.

### A front end that needs client-side routing, served by Node

When a single-page app must answer deep links (`/dashboard/42`) and you do not want hash URLs, serve it from a `node` project:

- Add `serve` to `dependencies`.
- `build_cmd: "npm run build"`, `start_cmd: "serve -s dist -l tcp://127.0.0.1:{port}"` (`-s` sends unknown paths to `index.html`).

## 4. Static sites (and front-end builds)

A `static` project has no build step on the server: Nginx serves the files in `public/` as they are.

- Unknown paths are a 404; there is **no** fallback to `index.html`. A single-page app with client routes needs hash routing, or section 3's Node `serve` setup.
- Hidden files (`.env`, `.git`, `.htaccess`) are never served.

Steps:

1. `create_project` with `kind: "static"` and `domain`.
2. Build on your side (`npm run build`), giving the output folder (`dist`, `build`, `out`).
3. Upload it:
   - A few files: `write_file` for each, `path: "public/index.html"` and so on (≤ 5 MB each; `content_base64` for images and fonts).
   - Many files: zip the **contents** of the output folder, `write_file` `path: "public/site.zip"` with `content_base64`, then `file_op` with `op: "unzip"`, `path: "public/site.zip"`, `dest: "public"`. Then delete the zip with `delete_files` (needs a `full` key) or leave it.
4. `dns_check`, then `issue_ssl`.

To replace the site later, upload again; unzip replaces existing files but does not remove old ones.

## 5. Python web apps

Common to all: `kind: "python"`, no `node`. Check `server_software` → `stack.python`.

- `install_cmd`: `pip install -r requirements.txt`. With only `pyproject.toml`: `pip install .`.
- Pin a production server in `requirements.txt` (gunicorn, uvicorn). The Flask or Django dev server is not for production.
- Python is 3.12. Packages that need a newer Python, or that must compile C code with system libraries, fail at install: read the log and pick versions with wheels.

### Flask

```json
{ "name": "shop", "kind": "python", "domain": "shop.example.com",
  "app": { "install_cmd": "pip install -r requirements.txt", "build_cmd": "", "start_cmd": "gunicorn -w 2 -b 127.0.0.1:{port} app:app", "health_path": "/" } }
```

- `app:app` = file `app.py`, variable `app`. An app factory: `gunicorn -w 2 -b 127.0.0.1:{port} 'app:create_app()'`.
- Behind the proxy: `app.wsgi_app = ProxyFix(app.wsgi_app, x_for=1, x_proto=1, x_host=1)`.

### FastAPI / Starlette

`start_cmd: "uvicorn main:app --host 127.0.0.1 --port {port} --proxy-headers --forwarded-allow-ips 127.0.0.1"`. With more workers: `gunicorn -k uvicorn.workers.UvicornWorker -w 2 -b 127.0.0.1:{port} main:app`. `health_path` can be `/docs` or your own `/health`.

### Django

```json
{ "name": "blog", "kind": "python", "domain": "blog.example.com",
  "app": { "install_cmd": "pip install -r requirements.txt", "build_cmd": "bash build.sh", "start_cmd": "gunicorn -w 2 -b 127.0.0.1:{port} mysite.wsgi:application", "health_path": "/" } }
```

`build.sh` in the code:

```bash
#!/bin/bash
set -e
python manage.py collectstatic --noinput
python manage.py migrate --noinput
```

- Nginx does not serve `/static/` for Python apps: add `whitenoise` and its middleware, so Django serves its own static files.
- Settings from env vars (`set_env`): `DJANGO_SECRET_KEY`, `DJANGO_DEBUG=0`, `ALLOWED_HOSTS=blog.example.com`, `CSRF_TRUSTED_ORIGINS=https://blog.example.com`, and `DATABASE_URL`.
- In `settings.py`: `SECURE_PROXY_SSL_HEADER = ("HTTP_X_FORWARDED_PROTO", "https")`.
- User uploads (`MEDIA_ROOT`) and a SQLite database go in `data/`, for example `BASE_DIR / "data" / "db.sqlite3"`.
- The health check sends `Host: localhost`. Django answers 400 for a host outside `ALLOWED_HOSTS`, which still passes (below 500). A 500 fails it: read `app_logs`.

### Streamlit, Gradio

- Streamlit: `start_cmd: "streamlit run app.py --server.address 127.0.0.1 --server.port {port} --server.headless true"`.
- Gradio: in code, `demo.launch(server_name="127.0.0.1", server_port=int(os.environ["PORT"]))`; `start_cmd: "python app.py"`.

### Background workers (Celery, RQ, a queue consumer)

A web project runs one web process, plus an optional `worker_cmd` and `scheduler_cmd` (each its own service, restarted on every deploy; mainly for Rust projects). Otherwise run a worker as its own `bot` project (kind `bot`, Python) with the same code and env vars, `start_cmd: "celery -A proj worker -l info"`. For a Redis broker, `enable_redis` on the web project gives it a Redis user and password; put the same connection URL into both projects with `set_env`.

## 6. Bots (Telegram, Discord)

`kind: "bot"`, `bot_platform: "telegram"` or `"discord"`, no domain. Python bots leave `node` out; Node.js bots set it.

```json
{ "name": "helper", "kind": "bot", "bot_platform": "telegram",
  "app": { "install_cmd": "pip install -r requirements.txt", "build_cmd": "", "start_cmd": "python bot.py", "health_path": "/" } }
```

```json
{ "name": "modbot", "kind": "bot", "bot_platform": "discord",
  "app": { "node": "22", "install_cmd": "npm ci", "build_cmd": "", "start_cmd": "node index.js", "health_path": "/" } }
```

- Put the token in env vars with `set_env` (`BOT_TOKEN`, `DISCORD_TOKEN`, ...), the same name the code reads. Never in the code.
- The bot must keep running: polling (`application.run_polling()`, `dp.start_polling(bot)`, `bot.launch()`, `client.login(token)`). If it exits within 5 seconds the deploy fails and the old bot starts again.
- Keep the bot's own files (SQLite, JSON state) in `data/`.
- Only one copy may poll a Telegram token. Stop any copy on another machine first, or Telegram answers "Conflict: terminated by other getUpdates request".
- Discord bots that need privileged intents (members, message content) need them switched on in the Discord developer portal; the error is in `app_logs`.

## 7. Laravel

Laravel projects are different from Node/Python apps: PHP runs in OpenLiteSpeed, and the live code is in `app/` (web root `app/public`).

1. `create_project` with `kind: "laravel"`, `domain`, and `php` from `composer.json` `require.php` (`8.2`, `8.3` or `8.4` for Laravel 11-12).
2. `create_database` with `suffix: "main"` → database `<name>_main`. Note the user name and password it returns (`project_databases` shows the user, `database_password` the password again).
3. `write_file` `path: "app/.env"`:

   ```
   APP_NAME=Shop
   APP_ENV=production
   APP_KEY=base64:...   (php artisan key:generate --show on your side, or 32 random bytes, base64)
   APP_DEBUG=false
   APP_URL=https://shop.example.com
   DB_CONNECTION=mysql
   DB_HOST=127.0.0.1
   DB_PORT=3306
   DB_DATABASE=shop_main
   DB_USERNAME=(the user create_database returned)
   DB_PASSWORD=...
   ```

   The live `.env` always wins over one inside the uploaded code. `DB_DATABASE` must be a database of this panel: the deploy backs it up before migrating.
4. Front-end assets: the server runs `composer install --no-dev` but **not** `npm`. Run `npm run build` on your side and include `public/build` in the zip (or commit it).
5. `deploy_zip` or `git_deploy`. The deploy: unpack → check `artisan` exists → `composer install --no-dev --optimize-autoloader` → back up the database → `php artisan migrate --force` → swap the folders (`storage/` moves to the new code, so uploads and logs stay) → `public/storage` link → `php artisan optimize`.
6. `issue_ssl` after `dns_check`, then `clear_cache`.
7. Scheduler: `create_cron` with `schedule: "* * * * *"`, `command: "php artisan schedule:run"`. Cron jobs of a Laravel project run in `app/`, and `php` is the site's PHP version.
8. Queues: there is no long-running queue worker. Use `QUEUE_CONNECTION=database` (or `sync`) and a cron job every minute: `php artisan queue:work --stop-when-empty --max-time=55`.
9. After changing `.env` with `write_file`, the panel refreshes Laravel's cached config. If values still look old, `clear_cache`.

## 7b. Rust (Laravel for Rust)

`kind: "rust"`: one compiled Linux program behind Nginx, with systemd, two slots for zero-downtime deploys, rollback, env vars. Nothing is installed on the server for the zip route.

- Zip route: build for Linux first (`x86_64-unknown-linux-gnu`; a Windows or macOS build is refused). The zip holds the program, `public/`, `resources/`, `storage/`; leave out `.env`, `.git` and `target/`. `app: {"start_cmd": "./laravel-store serve --port {port}", "health_path": "/up", "worker_cmd": "./laravel-store queue:work"}`. The panel sets `SERVER_HOST=127.0.0.1` and `SERVER_PORT` itself (they cannot be set in env vars) and makes the program executable.
- Source route (`git_connect` + `git_deploy`): set `build_cmd` to `cargo install --path . --root . --locked` and `start_cmd` to `./bin/<program> serve --port {port}`. The panel installs Rust on the first deploy, builds as the project user with the cache in its home, and needs about 2 GB of free memory (it refuses early when there is less). The repo must contain `public/build` already, because no Node.js build runs there.
- `worker_cmd` (for example `./laravel-store queue:work`) and `scheduler_cmd` (for example `./laravel-store schedule:work`) run as their own services. Neither may use `{port}`.
- `connect_database` writes a `mariadb://` `DATABASE_URL` for Rust projects.

## 8. WordPress

1. `create_project` with `kind: "wordpress"`, `domain`, `php: "8.3"`.
2. `dns_check`, then `issue_ssl`: before the install, so WordPress stores `https://` addresses.
3. `wordpress_install` with `title`, `admin_user` (not `admin`), `admin_email`, and a long random `admin_password`. Tell the owner the user name and password once.
4. Files: `public/` is the WordPress folder (`public/wp-content/themes`, `public/wp-content/plugins`). Upload a theme or plugin zip with `write_file` + `file_op` `unzip`.
5. Maintenance: `create_backup` → `wordpress` `core_update` / `plugin_update_all` → `clear_cache` → open the site.
6. Who can log in: `wordpress` `list_admins`. A lost password: the owner resets it from the WordPress login page ("Lost your password?") or the panel's WordPress tab.
7. WP-CLI in cron: `command: "wp cron event run --due-now"` (runs in `public/` with the site's PHP).
8. Moving an existing WordPress site in: create the project, restore its files into `public/` (zip + unzip), import the database into `<name>_wp` (the panel's Databases page), fix `wp-config.php` database settings, then `wordpress` `search_replace` old URL → new URL (`dry_run: true` first).

## 9. Packaging code for `deploy_zip`

- Zip the project root. One folder at the top of the zip is fine (it is removed).
- Leave out `node_modules`, `.venv`/`venv`, `__pycache__`, `.git`, `.next`, `dist` (unless it is what you serve), and `.env` files (use `set_env`).
- At most 25 MB as a zip. Bigger code: push it to GitHub and use `git_connect` + `git_deploy`.
- From a git repo the cleanest zip is the committed code: `git archive --format=zip -o app.zip HEAD`.
- Then base64-encode the file and pass it as `zip_base64`.
- Linux is case-sensitive: `import "./Header"` must match `Header.tsx` exactly, even if it worked on Windows or macOS.
