# NanoPanel troubleshooting

Symptom → where to look → usual fixes. Read before you change. Fix one cause, then check again.

## Where the logs are

| What | Tool |
|---|---|
| Node.js / Python / bot output (stdout, stderr, crashes) | `app_logs` |
| Nginx errors (502, 504, SSL, upstream refused) | `site_log` with `source: "nginx_error"` |
| Who requested what, status codes | `site_log` with `source: "nginx_access"`, `filter: " 500 "` |
| PHP errors (WordPress, Laravel) | `site_log` with `source: "php_error"` |
| A build or deploy | `deploy_status` (`log`) or the `log_tail` a deploy returns |
| Container services | `container_status`, then `container_logs` with `service` |
| What changed recently, and who changed it | `audit_log` |

## 502 Bad Gateway on a Node.js or Python app

The app is not listening where Nginx expects.

1. Run `app_status`. If the state is not `active`, the app crashed: read `app_logs`.
2. If it is `active`, the app probably listens on the wrong port or address. It must listen on `127.0.0.1` and on `$PORT`, or `{port}` in `start_cmd`.
   - Hard-coded ports such as 3000 or 8000 do not work.
   - Fix the code, or the start command with `update_app_settings`, then deploy again.
3. A slow start can fail the health check. Make `health_path` a cheap route that answers 200.

## Deploy failed

Read the `log_tail` the deploy returned, or call `deploy_status`. The old release is still live.

- **Install step** (`npm ci`, `pip install`): a lock file is missing or does not match, or a package needs a newer runtime.
  - Use `npm install` if there is no `package-lock.json`.
  - Change the Node version: `update_app_settings` with `node`, plus `install_node` if that version is missing.
- **Build step**: the build script failed. Fix the code, or check that the build has its env vars (`set_env`).
- **"is not allowed: commands run without a shell"**: the command has `&&`, `|`, `>`, `$()` or similar. Use one program, or put the steps in a script in the code (for example `npm run start:prod`).
- **Health check failed**: the app did not answer on `health_path` in time. Read `app_logs` for the crash or the port it bound.
- **Out of memory during build**: `get_limits`, then `set_limits` with a higher `build_memory_mb`.
- **Laravel "has no .env"**: `write_file` path `app/.env` first.
- **Laravel "DB_DATABASE ... must be a database of this panel"**: point `.env` at a database made with `create_database`.

## Bot does not answer

1. Run `app_status`. If it is not `active`, read `app_logs`.
2. A wrong or missing token shows as an auth error in `app_logs`. Check that the variable name the code reads matches `get_env` (needs an `operate` key). Fix it with `set_env`, then `app_control` with `action: "restart"`.
3. Telegram: only one process may poll per token. If another server or your own laptop runs the same bot, stop it.

## Site shows the wrong site, a default page, or no HTTPS

1. `dns_check`: every domain must point at this server. NanoPanel cannot change DNS; tell the owner which record to set.
2. `ssl_status`:
   - No certificate: `issue_ssl`.
   - `missing` lists domains without one: fix their DNS, then `issue_ssl` again.
3. "domain already used": another project has the domain. `list_projects` shows which one.

## SSL certificate will not issue

- `http` method: port 80 must reach the server and every domain must point here (`dns_check`). Cloudflare's orange-cloud proxy is fine for HTTP-01 if it does not force a redirect loop. If it does, use method `cloudflare`.
- `cloudflare` method: the owner must save a Cloudflare API token in Settings → SSL certificates.
- Let's Encrypt rate limits: after many failed tries, wait an hour.

## WordPress problems

- White screen or 500: `site_log` with `source: "php_error"`. A broken plugin is the usual cause.
  - To switch a plugin off: `file_op` `rename` of `public/wp-content/plugins/<plugin>` to `<plugin>.off`.
  - Afterwards: `clear_cache`.
- Wrong URL after a domain change: `wordpress` `search_replace` (dry run first), then `clear_cache`.
- Upload too large: `update_project_settings` with `upload_mb`.
- Admin locked out: tell the owner to use the panel's WordPress tab ("log in as admin") or to reset a password there.

## Laravel problems

- 500 with no detail: `site_log` with `source: "php_error"`, and `read_file` `app/storage/logs/laravel.log`.
- Settings changes not seen: `clear_cache`, which rebuilds the config, route and view caches.
- Migrations: they run on each deploy, after an automatic database backup.

## Container project problems

- `container_status` shows a service restarting or exited: read `container_logs` for that `service`.
- "port already used": pick another `port` (`container_update_compose`).
- The compose file was refused: the error names the rule. Typical causes are privileged mode, `cap_add`, `network_mode: host`, a host path in `volumes`, or an unpinned image.
- Out of memory: the server is full (`server_status`). Ask the owner before stopping other projects.

## Server is slow or full

1. `server_status`, then `server_metrics` with `range: "24h"`: is it CPU, RAM, disk or load?
2. For each project: `resource_usage`, `project_metrics`. `bandwidth` shows traffic.
3. Disk full: `list_backups` (old local backups), and app `releases` (`list_releases`; only 5 are kept). Deleting anything needs a `full` key and the owner's yes.
4. A runaway app: `app_control` with `action: "restart"`. To prevent it, `set_limits`.

## A tool says "Refused ... scope"

Your AI key's scope does not allow it. Do not try other tools to do the same thing. Tell the owner what you need and why. They can make a key with a wider scope in the panel's AI access page.

## A tool says "Not found"

The name is wrong or the project is the other type:

- Websites, apps and bots are in `list_projects`.
- Compose apps and AI agents are in `list_containers`.
- Names are lowercase letters and digits.
