# NanoPanel MCP tools

Generated from the panel's code (`crates/web-api/src/mcp/tools.rs`); do not edit by hand.

Scopes: `read` < `operate` < `full`. A key sees and may call only the tools of its scope and below.

## Read (look only)

### `server_status`

CPU, memory, disk, load and uptime of the server right now.

No arguments.

### `server_services`

State of the panel's system services (Nginx, OpenLiteSpeed, MariaDB, PostgreSQL, Redis, Fail2ban, NanoPanel).

No arguments.

### `server_metrics`

CPU, memory, disk and network history of the server for a time range.

- `range` (`1h` \| `6h` \| `24h` \| `7d` \| `30d`): Time range. Default 1h.

### `server_software`

Which web stack parts are installed (Nginx, OpenLiteSpeed, PHP and Node versions, Python) and the server's public IPs.

No arguments.

### `firewall_status`

Current firewall rules: who may reach the panel port, Tailscale, extra open ports.

No arguments.

### `audit_log`

Recent entries of the panel's audit log (who did what, when).

- `limit` (integer): How many entries. Default 50.

### `bandwidth`

Bandwidth of the current billing month: the server's received and sent bytes per day, its monthly quota (if the owner entered one) and reset day, the port speed if the card reports it, and every project's sent bytes with its monthly limit and whether it is paused.

No arguments.

### `list_projects`

All website, app and bot projects (static, WordPress, Laravel, Node.js, Python, Rust, bots) with domains and state.

No arguments.

### `get_project`

Details of one project: kind, domains, SSL, app settings.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `app_status`

Whether a Node.js, Python, Rust or bot project is running, its live release, port, memory and worker/scheduler state.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `app_logs`

The last lines of a Node.js, Python or bot project's output (systemd journal).

- `lines` (integer): How many lines. Default 200.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `project_metrics`

CPU and memory history of one project.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `range` (`1h` \| `6h` \| `24h` \| `7d` \| `30d`): Time range. Default 1h.

### `list_releases`

Deploy history (releases) of an app project; one is live.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `deploy_status`

State ('running', 'ok' or 'failed') and build log of one deploy. Give wait_secs to wait until it ends.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `release` (string, required): Release id returned by the deploy.
- `wait_secs` (integer): Seconds to wait for the deploy to finish (0 = do not wait). Default 0. If it is still running then, call deploy_status with wait_secs.

### `git_status`

The GitHub repository and branch a project deploys from, and its latest commit.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `ssl_status`

Whether a project has an SSL certificate, when it expires, and which domains are missing.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `list_backups`

Local backups of a project.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `list_databases`

All MySQL/MariaDB and PostgreSQL databases (per project and standalone). No passwords.

No arguments.

### `site_log`

Last lines of a project's web server logs: nginx_access, nginx_error, php_error (WordPress, Laravel), php_access, or app (same as app_logs). Use 'filter' to keep only lines that contain a text, e.g. ' 500 ' or 'Fatal'.

- `filter` (string): Optional text a line must contain.
- `lines` (integer): How many lines. Default 200.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `source` (`nginx_access` \| `nginx_error` \| `php_error` \| `php_access` \| `app`, required): Which log.

### `list_files`

Files and folders in a project's folder (or a sub-folder of it). Node.js, Python and bot projects keep each deploy in releases/<release id>/ (see list_releases); the 'current' link is not followed.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `path` (string): Folder inside the project, e.g. 'public' or 'wp-content/plugins'. Empty for the top.

### `list_cron`

Scheduled (cron) jobs of a project, with their schedule, command and last run.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `panel_overview`

Start here. One summary of the panel: version, your key's scope, server load, installed software, every project and container project with domains, and whether GitHub and Podman are ready.

No arguments.

### `nanopanel_guide`

How NanoPanel works and how to do common jobs with these tools: topic 'overview' (concepts and rules), 'workflows' (step-by-step recipes), 'troubleshooting' (symptom -> tool), 'tools' (every tool and its arguments). Read 'workflows' before a job you have not done here before.

- `topic` (`overview` \| `workflows` \| `stacks` \| `troubleshooting` \| `tools`): overview: concepts and rules; workflows: step-by-step jobs; stacks: exact settings per framework (Next.js, Django, Laravel, bots...); troubleshooting: error messages and fixes; tools: every tool. Default overview.

### `dns_check`

Whether each domain of a project points at this server (A/AAAA records), and the server's addresses. Run it before issue_ssl.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `resource_usage`

A project's memory, CPU, processes and disk use now, against its limits.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `get_limits`

A project's resource limits (RAM, CPU, processes, disk, build limits), the presets, and how much room the server has.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `project_databases`

Databases of one project (names, users, sizes). No passwords; see database_password.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `database_tables`

Tables of a database with row counts and sizes. Give 'name' for a project's database, leave it out for a standalone one.

- `database` (string, required): Database name.
- `name` (string): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `backups_overview`

Backup storage (local, S3, Google Drive), schedules and the latest backup of every project.

No arguments.

### `remote_backups`

Backups of a project kept on the remote storage (S3 or Google Drive).

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `github_repos`

Repositories the panel's GitHub connection can deploy from (owner/repo, default branch).

No arguments.

### `github_branches`

Branches of one repository.

- `repo` (string, required): owner/repo

### `container_runtime`

Whether Podman (rootless containers) is installed and ready.

No arguments.

### `list_containers`

All container projects (Compose apps and AI agents) with state and domains.

No arguments.

### `get_container`

Details of one container project.

- `name` (string, required): Container project name as list_containers shows it.

### `container_status`

State of each service (container) of a container project.

- `name` (string, required): Container project name as list_containers shows it.

### `container_logs`

Last lines of one service's log in a container project.

- `lines` (integer): How many lines, at least 10. Default 200.
- `name` (string, required): Container project name as list_containers shows it.
- `service` (string, required): Service name from compose.yml (see container_status).

### `container_templates`

The AI-agent templates (Hermes Agent, OpenClaw, n8n) with the settings and secrets each one needs. Read this before container_create with mode 'agent'.

No arguments.

### `container_catalog`

Ready Compose app templates (databases, tools, apps) that can be created with container_create.

No arguments.

### `container_catalog_compose`

The compose.yml and .env of one catalog template, ready to pass to container_create.

- `domain` (string): Optional domain to fill in.
- `id` (string, required): Template id from container_catalog.

## Operate (create, deploy, change; no deleting)

### `create_project`

Create a website, app or bot project. kind: static, wordpress, laravel, node, python, rust or bot. Node/Python/Rust/bot need 'app' with start_cmd (bots: set node for a Node.js bot, leave it out for Python). Rust (Laravel for Rust) is a compiled Linux program: upload a zip built for Linux (start_cmd like './laravel-store serve --port {port}'), or set build_cmd 'cargo install --path . --root . --locked' with start_cmd './bin/<program> serve --port {port}' to build from GitHub on the server (needs ~2 GB free RAM). worker_cmd and scheduler_cmd run a queue worker / scheduler as their own services. Point the domain's DNS A record at the server first (dns_check), then issue_ssl. Deploy code with deploy_zip or git_connect + git_deploy; static and WordPress files go in with write_file.

- `app` (object): Node.js, Python, Rust and bot projects.
- `bot_platform` (`telegram` \| `discord`): Bots only.
- `display_name` (string): Optional display name.
- `domain` (string): Main domain, e.g. shop.example.com. Empty for bots, or with temp_domain.
- `folder` (string): Optional folder name to put the project in.
- `kind` (`static` \| `wordpress` \| `laravel` \| `node` \| `python` \| `rust` \| `bot`, required): Project kind.
- `name` (string, required): Short name: 3-20 lowercase letters and digits, starting with a letter, e.g. 'shop'. Becomes the Linux user np_<name>; cannot be changed later.
- `php` (`7.4` \| `8.0` \| `8.1` \| `8.2` \| `8.3` \| `8.4`): PHP version (WordPress, Laravel).
- `temp_domain` (boolean): Use a free temporary domain <name>.<server-ip>.sslip.io instead of 'domain' (works at once, no DNS; HTTPS is set up by itself). Add the real domain later with add_domain.
- `www_redirect` (boolean): Redirect www to the main domain. Default true.

### `update_app_settings`

Change the Node version and install, build and start commands of an app or bot project. Takes effect at the next deploy.

- `build_cmd` (string): Build command.
- `health_path` (string): Health check path.
- `install_cmd` (string): Install command.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `node` (`18` \| `20` \| `22` \| `24`): Node.js major version.
- `scheduler_cmd` (string): Optional scheduler command (its own service).
- `start_cmd` (string, required): Start command.
- `worker_cmd` (string): Optional queue worker command (its own service).

### `deploy_zip`

Deploy code to a Laravel, Node.js, Python, Rust or bot project from a .zip file (base64, at most 25 MB; one top folder is stripped; leave out node_modules, venv and .git). Waits for the build and health check and returns the result with the end of the build log. If it fails the old release stays live. For bigger projects use git_connect + git_deploy.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `wait_secs` (integer): Seconds to wait for the deploy to finish (0 = do not wait). Default 50. If it is still running then, call deploy_status with wait_secs.
- `zip_base64` (string, required): The .zip file, base64-encoded.

### `git_connect`

Set the GitHub repository and branch an app project deploys from. GitHub must be connected in the panel's Settings first.

- `branch` (string, required): Branch, e.g. main.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `repo` (string, required): owner/repo

### `git_deploy`

Deploy the latest commit of the connected branch (or a given commit; see git_status). Waits like deploy_zip and returns the result with the end of the build log.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `sha` (string): Optional full or short commit SHA.
- `wait_secs` (integer): Seconds to wait for the deploy to finish (0 = do not wait). Default 50. If it is still running then, call deploy_status with wait_secs.

### `app_control`

Start, stop or restart a Node.js, Python, Rust or bot project (its worker and scheduler follow).

- `action` (`start` \| `stop` \| `restart`, required): What to do.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `get_env`

Environment variables of an app or bot project, with their values (they can be secrets).

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `set_env`

Add or change environment variables of an app or bot project; other variables stay. 'unset' removes names. Restart the app (app_control) or deploy for it to see the change.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `set` (object): Variables to add or change, NAME: value.
- `unset` (array): Names to remove.

### `read_file`

Text of one file in a project's folder (up to the panel's editor limit). Config files can hold secrets. For Node.js, Python and bot projects read releases/<release id>/<file>, not current/<file> (links are not followed).

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `path` (string, required): File inside the project, e.g. 'package.json' or 'wp-config.php'.

### `create_cron`

Add a scheduled job that runs as the project's own Linux user. schedule is a 5-field cron line, e.g. '*/15 * * * *'.

- `command` (string, required): Command, run in the project folder as the project user.
- `enabled` (boolean): Default true.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `schedule` (string, required): Cron schedule, 5 fields, e.g. '0 3 * * *'.
- `timeout_secs` (integer): Stop the job after this long. Default 3600.

### `set_bandwidth_limit`

Set a project's monthly bandwidth limit in GB (0 removes it). Alerts go out at 80% and 100%. stop true pauses the project when the limit is reached (its website shows a 'limit reached' page, a bot or container project stops) until the next billing month or until the limit is raised.

- `container` (boolean): true for a container project. Default false.
- `monthly_gb` (integer, required): GB per billing month; 0 = no limit.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `stop` (boolean): Pause the project when the limit is reached. Default false.

### `rollback_release`

Make an earlier release of an app project live again.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `release` (string, required): Release id from list_releases.

### `add_domain`

Add another domain to a project.

- `domain` (string, required): e.g. www2.example.com
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `add_temp_domain`

Give a project a free temporary domain <name>.<server-ip>.sslip.io (one per project; works without DNS). Remove it later with remove_domain.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `issue_ssl`

Get a free Let's Encrypt certificate for a project's domains. method 'http' needs the domains to point at this server; 'cloudflare' needs a Cloudflare token in Settings.

- `method` (`http` \| `cloudflare`): Default http.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `skip_dns_check` (boolean): Skip the check that domains point here.

### `create_backup`

Make a backup of a project now (files and databases).

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `create_database`

Create a MySQL/MariaDB database and user for a project. The name becomes <project>_<suffix>. Returns the password once.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `suffix` (string, required): Short suffix, e.g. 'main'.

### `create_standalone_database`

Create a database that belongs to no project. Returns the password once.

- `engine` (`mysql` \| `postgres`): Default mysql (MariaDB).
- `name` (string, required): Database name.

### `install_node`

Install a Node.js major version on the server.

- `version` (`18` \| `20` \| `22` \| `24`, required): Major version.

### `service_restart`

Restart or reload one of the panel's system services.

- `action` (`restart` \| `reload`): Default restart.
- `service` (`nginx` \| `open_lite_speed` \| `mariadb` \| `postgresql` \| `redis` \| `fail2ban` \| `clamav`, required): Service.

### `write_file`

Create or replace one file in a project's folder (runs as the project's user). Give 'content' for text or 'content_base64' for any file, at most 5 MB. Saving a Laravel .env refreshes Laravel's cached settings. Node.js/Python/bot code changes need a deploy instead (files under releases/ are replaced by the next deploy).

- `content` (string): New text of the file.
- `content_base64` (string): New bytes, base64.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `path` (string, required): File inside the project, e.g. 'public/index.html', or 'app/.env' for Laravel.

### `file_op`

Change files in a project's folder (as the project's user): mkdir, create (empty file), rename (from -> to), chmod (mode like '644'), zip (paths -> dest .zip), unzip (path -> dest folder; existing files are replaced). Deleting is delete_files.

- `dest` (string): zip: the new .zip file; unzip: the folder to extract into.
- `from` (string): rename: old path.
- `mode` (string): chmod: octal permission bits, e.g. '644' or '755'.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `op` (`mkdir` \| `create` \| `rename` \| `chmod` \| `zip` \| `unzip`, required): What to do.
- `path` (string): mkdir, create, chmod, unzip: the path.
- `paths` (array): zip: files and folders to put in the zip.
- `to` (string): rename: new path.

### `clear_cache`

Laravel: clear and rebuild config, route and view caches. WordPress: flush its cache. Then reload PHP. Use after changing settings or code on these sites.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `update_project_settings`

Website settings: www redirect, PHP version, and for PHP sites the upload size, max run time and memory.

- `max_exec_secs` (integer): PHP max run time, seconds.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `php` (`7.4` \| `8.0` \| `8.1` \| `8.2` \| `8.3` \| `8.4`): PHP version.
- `php_memory_mb` (integer): PHP memory limit, MB.
- `upload_mb` (integer): PHP upload limit, MB.
- `www_redirect` (boolean, required): Redirect www to the main domain.

### `make_primary_domain`

Make one of a project's domains its main domain.

- `domain` (string, required): A domain the project already has.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `set_limits`

Change a project's resource limits. Give a preset (tiny, small, medium, large, unlimited), or single values (the rest stay as they are). See get_limits first.

- `build_memory_mb` (integer): RAM for install/build steps, MB.
- `build_timeout_secs` (integer): Time for install/build steps.
- `cpu_percent` (integer): 100 = one CPU core (0 = none).
- `disk_mb` (integer): Disk alert size, MB (0 = none).
- `memory_mb` (integer): RAM limit, MB (0 = none).
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `preset` (`tiny` \| `small` \| `medium` \| `large` \| `unlimited`): Use a preset's values.
- `tasks` (integer): Max processes (0 = none).

### `cron_job`

update: replace a job's schedule, command, timeout and on/off. run: run a job once now. See list_cron for job ids.

- `action` (`update` \| `run`, required): What to do.
- `command` (string): update: command.
- `enabled` (boolean): update: on or off.
- `job` (integer, required): Job id from list_cron.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `schedule` (string): update: 5-field cron schedule.
- `timeout_secs` (integer): update: time limit.

### `database_password`

The password of a database user (a secret; give it only to the app that needs it). Give 'name' for a project's database, leave it out for a standalone one.

- `database` (string, required): Database name.
- `name` (string): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `connect_database`

Put a standalone database's connection settings into a Node.js, Python, Rust or bot project's environment (DATABASE_URL and friends). Restart or deploy the app afterwards.

- `database` (string, required): Standalone database name.
- `project` (string, required): App project name.

### `enable_redis`

Give a project its own Redis user and password (Redis must be installed: server_software).

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `wordpress`

WordPress maintenance with WP-CLI: info (version), list_admins, core_update, plugin_update_all, search_replace (from -> to in the database; dry_run true by default, set false to change). Make a backup first (create_backup) before updates.

- `action` (`info` \| `list_admins` \| `core_update` \| `plugin_update_all` \| `search_replace`, required): What to do.
- `dry_run` (boolean): search_replace: only count. Default true.
- `from` (string): search_replace: old text.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `to` (string): search_replace: new text.

### `wordpress_install`

Install WordPress on an empty WordPress project (downloads it, makes the database, sets the admin). Use a strong random admin password and tell the owner.

- `admin_email` (string, required): Admin email.
- `admin_password` (string, required): Admin password, at least 12 characters.
- `admin_user` (string, required): Admin user name.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `title` (string, required): Site title.

### `create_staging`

Copy a project (files and databases) to a new staging project to try changes safely. Later push_staging copies it back over the live one.

- `domain` (string): Optional domain for the copy.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `clone_project`

Copy a project (files and databases) to a new project with its own name and domain.

- `domain` (string, required): Domain of the copy.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `new_name` (string, required): Name of the copy.

### `container_install_runtime`

Install Podman (rootless containers) so container projects can run.

No arguments.

### `container_create`

Create a Compose app (mode 'compose', give compose.yml and optional .env; see container_catalog) or an AI agent (mode 'agent', give template and its settings/secrets; see container_templates). The compose file is checked: no privileged mode, host mounts or host network. Set start true to start it right away.

- `compose` (string): compose.yml text (mode 'compose').
- `dashboard_password` (string): Optional dashboard password for agents that have one.
- `display_name` (string): Optional display name.
- `domain` (string): Optional domain.
- `env` (string): .env text (mode 'compose'). Optional.
- `folder` (string): Optional folder name.
- `mode` (`compose` \| `agent`, required): Compose app or AI agent.
- `name` (string, required): Short name: 3-20 lowercase letters and digits, starting with a letter.
- `port` (integer): Local port the domain points to. Optional.
- `preset` (`tiny` \| `small` \| `medium` \| `large` \| `unlimited`): Resource limits preset.
- `secrets` (object): Agent secrets (API keys), NAME: value. Stored encrypted.
- `settings` (object): Agent settings, NAME: value.
- `start` (boolean): Start after creating. Default false.
- `temp_domain` (boolean): Use a free temporary domain <name>.<server-ip>.sslip.io instead of 'domain' (works at once, no DNS; HTTPS is set up by itself).
- `template` (`hermes` \| `openclaw` \| `n8n`): AI agent template (mode 'agent').

### `container_get_compose`

The compose.yml and .env of a Compose app (the .env can hold secrets).

- `name` (string, required): Container project name as list_containers shows it.

### `container_update_compose`

Replace the compose.yml (and .env) of a Compose app. Checked like on create. Restart it (container_action) to apply.

- `compose` (string, required): compose.yml text.
- `env` (string): .env text.
- `name` (string, required): Container project name as list_containers shows it.
- `port` (integer): Local port the domain points to.

### `container_set_agent`

Change the settings and secrets of an AI agent project. Secrets not given stay as they are.

- `dashboard_password` (string): New dashboard password.
- `name` (string, required): Container project name as list_containers shows it.
- `secrets` (object): Secrets to set, NAME: value.
- `settings` (object): Settings, NAME: value (replaces all settings).

### `container_set_domains`

Set the domains of a container project (replaces the list; an empty list removes the website).

- `domains` (array, required): 
- `name` (string, required): Container project name as list_containers shows it.
- `www_redirect` (boolean): Redirect www. Default false.

### `container_add_temp_domain`

Give a container project a free temporary domain <name>.<server-ip>.sslip.io (one per project; works without DNS; HTTPS is set up by itself). Remove it later with container_set_domains.

- `name` (string, required): Container project name as list_containers shows it.

### `container_action`

up: start (and at every boot). down: stop. restart. pull: download images again and restart. rebuild: build and restart. update: backup, newer images, health check, roll back on failure.

- `action` (`up` \| `down` \| `restart` \| `pull` \| `rebuild` \| `update`, required): What to do.
- `name` (string, required): Container project name as list_containers shows it.
- `wait` (boolean): Wait until done. Default true.

### `container_issue_ssl`

Get a Let's Encrypt certificate for a container project's domains.

- `cloudflare` (boolean): Use the Cloudflare DNS check. Default false.
- `name` (string, required): Container project name as list_containers shows it.

## Full (delete, restore, firewall)

### `delete_project`

Delete a project with its files, databases, Linux user and website config. Cannot be undone. 'confirm' must repeat the project name.

- `confirm` (string, required): Type the project name again, exactly, to confirm. The same check as the panel's delete dialog.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `delete_container`

Delete a container project with its containers, images and data. Cannot be undone. 'confirm' must repeat the name.

- `confirm` (string, required): Type the project name again, exactly, to confirm. The same check as the panel's delete dialog.
- `name` (string, required): Container project name as list_containers shows it.

### `delete_database`

Delete a project's database and its user. 'confirm' must repeat the database name.

- `confirm` (string, required): Type the database name again, exactly, to confirm. The same check as the panel's delete dialog.
- `database` (string, required): Database name.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `delete_standalone_database`

Delete a standalone database. 'confirm' must repeat the database name.

- `confirm` (string, required): Type the database name again, exactly, to confirm. The same check as the panel's delete dialog.
- `database` (string, required): Database name.

### `restore_backup`

Replace a project's files and databases with a local backup (see list_backups).

- `file` (string, required): Backup file name from list_backups.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `remove_domain`

Remove a domain from a project (also the main one: the next domain becomes main). The last domain cannot be removed.

- `domain` (string, required): Domain to remove.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `delete_cron`

Delete one scheduled job of a project (see list_cron for the id).

- `job` (integer, required): Job id from list_cron.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `delete_files`

Delete files or folders in a project's folder. Cannot be undone; make a backup first (create_backup).

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `paths` (array, required): Files and folders to delete.

### `push_staging`

Copy a staging project's files and databases over its live project (a backup of the live one is taken first). 'confirm' must repeat the LIVE project's name.

- `confirm` (string, required): Type the live project name again, exactly, to confirm. The same check as the panel's delete dialog.
- `name` (string, required): The staging project's name.

### `restore_remote_backup`

Replace a project's files and databases with a backup from the remote storage (see remote_backups).

- `file` (string, required): File name from remote_backups.
- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).

### `delete_release`

Delete an old (not live) release of an app project.

- `name` (string, required): Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).
- `release` (string, required): Release id.

### `service_start_stop`

Start (and enable) or stop (and disable) one of the panel's system services. Stopping Nginx takes every website offline.

- `action` (`start` \| `stop`, required): What to do.
- `service` (`nginx` \| `open_lite_speed` \| `mariadb` \| `postgresql` \| `redis` \| `fail2ban` \| `clamav`, required): Service.

### `set_firewall`

Replace the firewall rules: who may reach the panel port (IPs/CIDRs), Tailscale, and extra open ports. A mistake can lock you out of the panel.

- `extra` (array): Extra open ports, as firewall_status shows them.
- `panel_from` (array): IPs or CIDRs allowed to reach the panel port.
- `tailscale` (boolean): Allow the panel over Tailscale.
