<div align="center">

# NanoPanel

**A fast, secure, open-source hosting panel for your own server.**

Host WordPress, Laravel, Node.js, Python and Rust apps, bots, static sites, Docker Compose apps
and AI agents on one Ubuntu VPS, from one clean dashboard.

[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
[![Latest release](https://img.shields.io/github/v/release/realmjunaid/NanoPanel?label=release)](https://github.com/realmjunaid/NanoPanel/releases/latest)
![Ubuntu 24.04](https://img.shields.io/badge/Ubuntu-24.04_LTS-E95420?logo=ubuntu&logoColor=white)
![Rust](https://img.shields.io/badge/built_with-Rust-000000?logo=rust)
![Idle RAM under 50 MB](https://img.shields.io/badge/idle_RAM-%3C50_MB-2ea44f)

[Quick start](#-quick-start) · [Features](#-features) · [Guides](#-guides) · [Screenshots](#-screenshots) · [Updating](#-updating) · [Security](#-security) · [Troubleshooting](#-troubleshooting) · [FAQ](#-faq)

</div>

![NanoPanel dashboard](docs/screenshots/desktop-home.png)

NanoPanel is a lightweight control panel in the spirit of cPanel and Dokploy, made for
**one admin on one server**. The whole panel is a single Rust program with the web
interface built in, plus a small root helper that only accepts a fixed list of safe
commands. It uses well under 50 MB of RAM when idle, so your server's memory goes to
your sites, not to the panel.

**Who is it for?** Freelancers, agencies and developers who run their own sites and apps
on a VPS and want a clean panel instead of SSH and config files. It is not a reseller
or multi-user hosting platform: there is one admin account.

## Contents

- [Quick start](#-quick-start)
- [Features](#-features)
- [Guides](#-guides): [WordPress](#guide-create-a-wordpress-site) · [Laravel](#guide-deploy-a-laravel-site) · [Node.js and Python](#guide-deploy-a-nodejs-or-python-app) · [Rust (Laravel for Rust)](#guide-deploy-a-rust-app-laravel-for-rust) · [Bots](#guide-run-a-telegram-or-discord-bot) · [Domains and SSL](#guide-domains-and-ssl) · [Databases](#guide-databases) · [Containers and AI agents](#guide-containers-and-ai-agents) · [Backups](#guide-backups) · [Security](#guide-harden-the-server) · [AI agents (MCP)](#guide-manage-the-panel-with-an-ai-agent-mcp)
- [Screenshots](#-screenshots) · [Updating](#-updating) · [Security](#-security) · [Troubleshooting](#-troubleshooting) · [FAQ](#-faq)
- [Build from source](#-build-from-source) · [Contributing](#-contributing) · [License](#-license)

---

## 🚀 Quick start

You need a fresh **Ubuntu 24.04** server (x86_64) with root or sudo access, and ports
**80** and **443** open.

### 1. Connect to your server

```bash
ssh root@YOUR_SERVER_IP
```

### 2. Install NanoPanel with one command

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash
```

Want PHP (for WordPress / Laravel) and MariaDB right away? Use this instead:

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash -s -- --with-ols --php "83" --with-mariadb
```

> Not sure yet? Skip the options. You can install OpenLiteSpeed, PHP, MariaDB,
> PostgreSQL, Redis, Node.js, Python, Fail2ban and ClamAV later with one click on the
> **Services** page, and Podman (for containers) on the **Containers** page.

### 3. Copy the address and setup token

When the installer finishes, it prints something like this:

```
==> NanoPanel is running.
  Open:        https://203.0.113.10:8443  (accept the self-signed certificate)
  Setup token: 4f1c...e9
```

### 4. Create your admin account

Open the address in your browser and accept the certificate warning (the panel
makes its own certificate until you give it a domain). Paste the **setup token**,
then choose your admin user name and password.

### 5. Turn on two-factor sign-in

Go to **Settings** and turn on **two-factor sign-in** with Google Authenticator,
Authy, 1Password or any other authenticator app.

**Done!** Create your first site from **Projects → New Project**, or start a container
app from **Containers**.

> 🔐 **Keep the panel port private.** Allow only your own IP (`--allow-ip`) or use
> [Tailscale](https://tailscale.com). Ports 80 and 443 serve your sites; the panel
> port is only for you. You can also give the panel its own domain (Settings) and
> close the port to the internet.

### Installer options

| Option | What it does |
|---|---|
| `--port 8443` | Panel port (default 8443) |
| `--allow-ip 1.2.3.4` | Only this IP (or range) may open the panel. Repeat for more. Tailscale: `--allow-ip 100.64.0.0/10` |
| `--with-ols` | Install OpenLiteSpeed for PHP sites |
| `--php "74 82 83"` | PHP versions to install with `--with-ols` |
| `--with-mariadb` | Install MariaDB (listens on 127.0.0.1 only) |

### Server requirements

| | Minimum | Recommended |
|---|---|---|
| OS | Ubuntu 24.04 LTS (x86_64) | Ubuntu 24.04 LTS |
| RAM | 1 GB | 2 GB or more (4 GB for container apps and AI agents, 8 GB if you also build Rust apps or run ClamAV) |
| Disk | 10 GB | 25 GB or more |
| Access | root / sudo, ports 80 and 443 open | plus Tailscale for the panel port |

### Uninstall

```bash
sudo ./scripts/uninstall.sh            # removes the services and programs, keeps your data
sudo ./scripts/uninstall.sh --purge    # also deletes /var/lib/nanopanel and /etc/nanopanel (asks first)
```

Your sites and databases stay on the server unless you delete them in the panel.

---

## ✨ Features

### Websites and apps

| | |
|---|---|
| **Project types** | WordPress, Laravel, Node.js, Python, **Rust** (Laravel for Rust), Python and Node.js bots (Telegram, Discord) and static sites. Pick the type in **New Project**. |
| **Isolation** | Every project runs as its own Linux user with its own memory and CPU limits and its own folder. One project cannot read another. |
| **WordPress** | One-click install (database, `wp-config` and admin account included), **one-click login to WP Admin** without a password, admin password reset, core and plugin updates, search and replace, LiteSpeed Cache, Redis object cache, **Clear cache & reload**. |
| **Laravel** | Deploy from GitHub or a zip, Composer install, `.env` editor that applies at once, `artisan` caches rebuilt on deploy, **Clear cache & reload**, database backup before every deploy, one-click admin sign-in. |
| **Node.js and Python** | Pick the Node.js version (18, 20, 22, 24) or a Python virtualenv per release. Install, build and start commands, health check, environment variables, logs, **zero-downtime blue/green deploys** and one-click rollback. |
| **Rust (Laravel for Rust)** | Run a compiled Linux program (for example a Laravel for Rust app) behind Nginx. Upload a zip built for Linux, or build from GitHub on the server. Optional **queue worker** and **scheduler** as their own services. See the [Rust guide](#guide-deploy-a-rust-app-laravel-for-rust). |
| **Bots** | Telegram and Discord bots in Python or Node.js, run by systemd with restart on crash, logs and env vars. No domain needed. |
| **Static sites** | Upload files or a zip, served by Nginx with HTTPS. |
| **Deploys** | Upload a zip or connect GitHub once with a GitHub App (like Dokploy). Zero-downtime switch, a health check before traffic moves, automatic rollback when a deploy fails, one-click rollback to an earlier release, and manual cleanup of old releases. |
| **Environment variables** | Edit them in the panel. Stored encrypted, written as `.env` with mode 600, applied on the next start. |
| **Staging** | Copy a site to a staging copy, test your changes, then push it back to live. |
| **Cron jobs** | Scheduled jobs per project, run as the project's user (systemd timers). |
| **File manager** | Browse, edit, upload, unzip and delete files, confined to the project's folder. Also for container projects. |
| **Folders** | Group projects in folders (one card per client or product). |
| **Live logs** | Nginx access and error logs, PHP logs, app output and worker output. |
| **Admin sign-in** | One-click admin sign-in and password reset for WordPress, Laravel, Node.js and Python apps. |

### Domains and SSL

| | |
|---|---|
| **Several domains** | Add as many domains as you want per project, set the primary one, optional `www` redirect. |
| **Free HTTPS** | Let's Encrypt certificates with automatic renewal (HTTP check, or Cloudflare DNS). Expiry alerts. |
| **DNS check** | Tells you what to fix. Works behind Cloudflare's orange cloud with a real test request. |
| **Temporary domains** | No domain yet? Get a free `<name>.<your-server-ip>.sslip.io` address with HTTPS, works at once with no DNS. Add your real domain later. |

### Databases

| | |
|---|---|
| **MariaDB / MySQL and PostgreSQL** | Create databases and users, import, export, table viewer. Standalone databases you can connect to any project (the panel writes `DATABASE_URL` for you). |
| **Database server pages** | Click the MariaDB or PostgreSQL card to see **live status** (connections, slow queries, cache hit rate, size per database, longest query) and change **settings** safely (max connections, memory, timeouts, slow query log) with range checks, warnings, automatic rollback if the server refuses a setting, and a restart button. |
| **Connection limits** | A limit per database, so one site cannot use all connections. |
| **Redis** | Redis cache with a private user per project. |
| **Everything private** | Databases, Redis and apps listen on `127.0.0.1` only. |

### Containers and AI agents

| | |
|---|---|
| **Compose apps** | Paste a `docker-compose.yml` or start from a ready-made template, edit it, and deploy. Containers run with rootless **Podman**, one Linux user per project, ports on 127.0.0.1 only. Unsafe compose files (host network, privileged mode, server-wide mounts) are refused. |
| **Templates** | Uptime Kuma, WordPress with MariaDB, Gitea, **Rakazo**, **nanobot**, **Manifest** and **TierGates**. Templates install the newest release and follow each app's official setup guide. |
| **AI agents** | One-click **n8n**, **Hermes Agent** and **OpenClaw**, hardened by default: read-only system, no extra privileges, secrets generated and stored encrypted. You can view and edit their compose before deploying. |
| **Smart domains** | Add a domain later and the app's address updates by itself (`${NP_DOMAIN}` and `${NP_URL}` in your compose file). Free temporary domains work here too. |
| **Honest numbers** | Container cards show real memory use, CPU and state, with start, stop, restart, pull, rebuild and update buttons. |

### Manage the panel with AI (MCP)

| | |
|---|---|
| **Built-in MCP server** | AI agents such as **Claude Code**, **Cursor**, **Codex**, **OpenCode**, **Antigravity** and **Hermes Agent** can run the panel for you: create sites (including Rust), deploy apps and bots, set env vars, read logs, start containers, add domains and more. |
| **Scoped AI keys** | The **AI access** page makes a key with one of three levels: `read` (look only), `operate` (create, deploy, restart) or `full` (also delete). A key is shown once, can expire, and can be revoked at any time. Every AI action is in the audit log. |
| **Same safety checks** | The AI goes through the same checks as you: name and path whitelists, compose file checks, and the same confirmation word for deletes. |
| **Agent skill** | The [`nanopanel` skill](https://github.com/realmjunaid/NanoPanel-Skill) teaches an agent your panel: concepts, rules, step-by-step recipes for every kind of project, and troubleshooting. |

### Backups, monitoring and server

| | |
|---|---|
| **Backups** | Local and encrypted off-server backups (S3, Cloudflare R2, Google Drive, a mounted disk), schedules, restore tests. A database backup is taken before risky actions such as deploys and deletes. |
| **Monitoring** | CPU, memory, disk and traffic charts for the server and each project, with crash and downtime alerts on Telegram. |
| **Bandwidth** | This month's bandwidth for the server and every site, app, bot and container, with daily bars. Enter your provider's monthly quota to see what is left. Give a project a monthly limit: alerts at 80% and 100%, and optionally pause it until next month. |
| **Resource limits** | Memory, CPU and disk limits per project, with presets. |
| **Services** | See what's running and install, start, stop or remove OpenLiteSpeed, PHP, Node.js, Python, MariaDB, PostgreSQL, Redis, Fail2ban and ClamAV with one click. Podman installs from the Containers page. |
| **Server tools** | Swap, OS security updates, journal logs, service restarts. |
| **Updates** | One-click panel update from GitHub releases, with automatic rollback if the new version fails to start. |
| **Audit log** | Every change (by you, an AI key or the system) is recorded with who, what and when. |
| **Phone friendly** | The whole panel works on a phone, with a command palette (<kbd>Ctrl</kbd> + <kbd>K</kbd>) on desktop, light and dark mode and your own theme colour. |

### Security

| | |
|---|---|
| **Security page** | One page with a checklist score for firewall, Fail2ban, SSH keys, SSH port, rate limits, Cloudflare real IP and WAF. |
| **Firewall** | UFW rules from the panel. |
| **Brute-force protection** | Fail2ban with your own limits, a never-ban list ("Add my IP"), repeat-offender bans, a banned-now list with Unban, jails for SSH, the panel, wp-login, floods and scans. |
| **Web protection** | Cloudflare real visitor IP, per-IP rate limits with burst, a stricter limit on login pages, and blocking of attack tools by user agent. |
| **SSH** | Change the SSH port with an automatic safety net (the old port comes back if you do not confirm in 10 minutes), keys-only login, manage root's SSH keys. |
| **WAF** | ModSecurity with the OWASP Core Rule Set per site: Off, Watch (log only) or Block. |
| **Antivirus** | **ClamAV**: manual scans of any project, automatic scans on a schedule per project, infected files named in the result. |
| **Alerts** | Telegram messages for SSH logins, bans, crashes, downtime and certificate expiry. |
| **Panel sign-in** | Argon2 passwords, two-factor sign-in, rate-limited login, optional IP allowlist. |

---

## 📚 Guides

Each guide starts in the panel's web interface. Names in **bold** are buttons and tabs.

### Guide: create a WordPress site

1. Install OpenLiteSpeed, PHP and MariaDB (**Services**), or use the installer options in the [Quick start](#-quick-start).
2. **Projects → New Project → PHP → WordPress**.
3. Choose **My own domain** (point its DNS A record at your server first) or **Temporary domain** (works at once, no DNS).
4. Fill in the site title, admin user and email. Press **Generate** for a strong password and copy it.
5. Press **Create project**. When it is ready, open the project and press **Log in to WP Admin** to sign in with one click.
6. If you used a temporary domain, add your real domain later in the project's **Domains** tab. HTTPS is set up for you.

Useful: **Clear cache & reload** on the Overview tab, **Backups**, **Staging** and the WordPress tools (updates, search and replace, admin password reset).

### Guide: deploy a Laravel site

1. **New Project → PHP → Laravel**, pick the PHP version and a domain.
2. Open the project's **Deploy** tab. Either **connect a GitHub repository and branch** (see [Connect GitHub](#connect-github-for-private-repositories)) or **upload a `.zip`** of your project (without `vendor/` and `node_modules/`).
3. Set your settings in the **Environment** tab (`APP_KEY`, `APP_ENV`, `DB_*`). Create a database in **Databases** and connect it to the project.
4. Press **Deploy**. The panel unpacks the release, runs `composer install --no-dev --optimize-autoloader` as the site user, backs up the database, runs `artisan` caches, then switches. If a step fails, the live site is not touched.
5. Build your front end before you deploy (commit `public/build`), because no Node.js build runs for PHP sites.

Tips: saving `.env` re-caches the config at once. The live `.env` is never replaced by the one in your code. **Roll back** from the Deploy tab if a release is bad.

### Guide: deploy a Node.js or Python app

1. **New Project → Node.js** (or **Python**). Choose a framework preset or write your own commands.
2. Set the commands (each is one program and its arguments, no shell, so no `&&` or `|`):

   | Field | Node.js example | Python example |
   |---|---|---|
   | Install | `npm ci` | `pip install -r requirements.txt` |
   | Build (optional) | `npm run build` | |
   | Start | `node server.js` | `gunicorn -b 127.0.0.1:{port} app:app` |

   Your app must listen on `127.0.0.1` and the port in `$PORT` (or write `{port}` in the start command). Put more steps in a script (`./build.sh`).
3. Choose the Node.js version (18 to 24). Python apps use the server's Python 3 in a fresh virtualenv per release.
4. Deploy from **GitHub** or upload a **zip** in the **Deploy** tab (leave out `node_modules`, `venv` and `.git`).
5. The panel builds the new release next to the old one, starts it on a second port, checks the **health path** (default `/`), then switches Nginx. If the check fails, the old release keeps running. **Roll back** any time.

Keep SQLite files and uploads in `data/`: that folder survives every deploy.

### Guide: deploy a Rust app (Laravel for Rust)

NanoPanel runs a **compiled Linux program** behind Nginx. For a Laravel for Rust app that program is your single binary, for example `laravel-store`. **Nothing Rust-related is installed on the server for the zip route**: the program is already built.

**1. Create the project**

**New Project → Rust → Laravel Rust.** The form is filled in for you:

| Field | Default | Meaning |
|---|---|---|
| Start command | `./laravel-store serve --port {port}` | The program and its arguments. `{port}` is replaced by the panel. |
| Queue worker command | `./laravel-store queue:work` | Optional. Runs as its **own service** (jobs, mail, events). Leave empty for no worker. |
| Scheduler command | `./laravel-store schedule:work` | Optional. Runs your scheduled tasks as its **own service**. |
| Health check path | `/up` | Must answer before traffic switches. |

The panel sets `SERVER_HOST=127.0.0.1` and `SERVER_PORT` for you (Laravel for Rust reads them), so the app is only reachable through Nginx.

**2. Choose how the code gets to the server**

| | Route A: upload a Linux build (zip) | Route B: build on the server (GitHub) |
|---|---|---|
| Switch **Build from source on the server** | off | on |
| What you do | Build on your PC or WSL, upload the zip in the **Deploy** tab | Connect the GitHub repo, press **Deploy** |
| Server needs | Nothing extra | About **2 GB of free memory**, a C compiler, several minutes for the first build |
| Update | Build and upload again | Push to GitHub, press **Deploy** (one click) |
| Best for | Small servers, simple setups | Servers with enough RAM, one-click updates |

**Route A: build the zip for Linux**

The program must be built **for Linux x86_64** (a Windows `.exe` or macOS build is refused with a clear message). On Windows use WSL (Ubuntu 24.04). The repository includes a helper that builds and packs everything:

```bash
# inside WSL / Ubuntu, with Rust installed
scripts/build-laravel-rust.sh "/path/to/your-project"
```

It copies your source (without `target/`, `.env`, `.git`, `node_modules`), runs `cargo build --release --locked`, and writes `<project>-linux-x86_64.zip` with the program (executable), `public/`, `resources/` and an empty `storage/` skeleton. Then:

1. Open the project → **Deploy** → upload the zip.
2. Open **Environment** and add your settings (`APP_KEY`, `APP_ENV`, `DATABASE_URL`, ...). `SERVER_HOST` and `SERVER_PORT` are set by the panel.
3. Press **Deploy**. The panel checks that the start program is a Linux program for this CPU, starts it on a free port, checks the health path, then switches.

**Route B: build from GitHub on the server**

1. Turn on **Build from source on the server**. The commands change to `cargo install --path . --root . --locked` (build) and `./bin/<program> serve --port {port}` (start).
2. Commit `public/build` (your front-end build) to the repository, because no Node.js build runs here.
3. Connect GitHub ([how](#connect-github-for-private-repositories)) and press **Deploy**.
4. The **first deploy installs the Rust toolchain** once into the panel's shared runtime folder (checked against its published SHA-256) and builds as the site's own user. The compiled files are cached in the site's home, so later deploys are much faster.
5. If the server has less than about 2 GB of free memory or no C compiler, the deploy stops early and tells you why. The live release keeps running if a build fails.

**3. Connect a database**

In **Databases**, create a MariaDB or PostgreSQL database and press **Connect to project**. For Rust projects the panel writes `DATABASE_URL` with the `mariadb://` scheme that Laravel for Rust expects. Restart or deploy afterwards.

**4. Run the worker and scheduler**

The project's **Overview** shows the app, the worker and the scheduler with their own state. **Start**, **Stop** and **Restart** act on all three. They restart on every deploy and rollback, and their output is in **Logs**. Empty a command in **Settings** to remove that service.

**Good to know**

- Commands run **without a shell**: one program and its arguments. Paths like `./bin/app` are allowed, `..` and absolute paths are not.
- Each release lives in its own folder; **Roll back** switches to the previous one.
- Keep uploads and data in `storage/` (kept across deploys).
- Your `.env` is never uploaded in the zip; set variables in the panel.

### Guide: run a Telegram or Discord bot

1. **New Project → Python** (or **Node.js**) and choose **Bot** with **Telegram** or **Discord**. No domain is needed.
2. Set the start command (`python bot.py` or `node index.js`), and your token as an environment variable.
3. Deploy from GitHub or a zip. The bot runs under systemd, restarts if it crashes, and its output is in **Logs**.

### Guide: domains and SSL

1. In the project's **Domains** tab, add your domain.
2. At your DNS provider, add an **A record** pointing to your server's IP (the panel shows the exact record and checks it for you). Behind Cloudflare's orange cloud the check works too.
3. Press **Enable HTTPS** (or **Get certificate**). Certificates renew by themselves.
4. No domain yet? Press **Get temporary domain** for `<name>.<server-ip>.sslip.io` with HTTPS, then add your own later. Domains can be removed, and the next one becomes primary.

### Guide: databases

1. **Databases → New database**: choose **MariaDB** or **PostgreSQL**, a name and a user.
2. **Connect to project** writes the connection settings into the project's environment.
3. Import or export a dump, browse tables, or delete the database (a backup is taken first).
4. Open the **MariaDB** or **PostgreSQL** card for live status and server settings. Changes ask for confirmation, are checked against your server's RAM, and roll back automatically if the server refuses them.
5. Database servers listen on `127.0.0.1` only. Use the panel (or an SSH tunnel) to reach them.

### Guide: containers and AI agents

1. **Containers → Install Podman** (once). Containers then run without root.
2. **Containers → New**: choose a template (Uptime Kuma, WordPress, Gitea, Rakazo, nanobot, Manifest, TierGates, n8n, Hermes Agent, OpenClaw) or **Your own compose**.
3. Review and edit the compose file, add a domain or a temporary domain, set the secrets the template asks for, and create the project.
4. Use **Up**, **Down**, **Restart**, **Pull**, **Rebuild** and **Update**. The **Files** tab edits the project's files.
5. Apps with their own database (for example Manifest and TierGates) run **their own PostgreSQL inside the project**. It is separate from the panel's PostgreSQL and is not shown on the Databases page.

### Guide: backups

1. **Backups → Set up storage**: Local, S3, Cloudflare R2, Google Drive or a mounted disk. Off-server copies are encrypted.
2. Set a **schedule** per project or for everything, and how many copies to keep.
3. **Restore** a backup, or run a restore test to be sure it works.
4. Deleting a project removes its files, database, user, certificate, logs and local backups. Copies in your off-server storage stay there.

### Guide: harden the server

Open **Security** and work down the checklist:

1. Turn on the **firewall** and keep the panel port restricted to your IP or Tailscale.
2. Turn on **brute-force protection** and press **Add my IP** to the never-ban list.
3. Add your **SSH key**, then switch to **keys-only login**. Change the SSH port only with the safety net (confirm from the panel within 10 minutes).
4. Turn on **Cloudflare real IP** if your sites are behind Cloudflare, plus **rate limits** and **attack-tool blocking**.
5. Set a **WAF** per site (start with **Watch**, then **Block**).
6. Install **ClamAV** on the **Services** page (needs about 1 GB of free RAM), run **Scan now** and set an automatic schedule.
7. Set up **Telegram alerts** in Settings.

### Guide: manage the panel with an AI agent (MCP)

1. In the panel, open **AI access** (sidebar), give the key a name, pick a level (`read`, `operate` or `full`), press **Create key**, and copy it.
2. On your computer, run the command the page shows, for example for Claude Code:
   ```bash
   claude mcp add --transport http nanopanel https://panel.example.com/mcp --header "Authorization: Bearer npk_..."
   ```
3. Ask your agent: *"List my NanoPanel projects"*, or *"Create a Rust project called shop and deploy it from GitHub"*.

The page also shows ready setup for Cursor, Codex, OpenCode, Antigravity and Hermes Agent. Over SSH you can make a key with
`sudo -u nanopanel nanopanel ai-key create --name laptop --scope operate`.
Agents can read the built-in guide with the `nanopanel_guide` tool. For the best results, install the skill:

```bash
npx skills add realmjunaid/NanoPanel-Skill -g
```

> Keep the panel port private (Tailscale or an IP allowlist) and give each AI its own key with the lowest level it needs.
> The skill's source is [`skills/nanopanel`](skills/nanopanel/SKILL.md) in this repo ([skill repo](https://github.com/realmjunaid/NanoPanel-Skill), [GitLab mirror](https://gitlab.com/realmjunaid/NanoPanel-Skill)).

#### Connect GitHub for private repositories

Open **Settings** and press **Connect GitHub**, then follow the steps to create and install a GitHub App for your account. Afterwards every project's **Deploy** tab can pick a repository and branch (private ones too). The panel passes the token to Git without putting it in commands, URLs or logs.

---

## 📸 Screenshots

<table>
<tr>
<td><img src="docs/screenshots/desktop-projects.png" alt="Projects"><br><sub><b>Projects</b>: every site and app at a glance</sub></td>
<td><img src="docs/screenshots/desktop-project.png" alt="A project"><br><sub><b>A project</b>: domains, SSL, deploys, files, logs</sub></td>
</tr>
<tr>
<td><img src="docs/screenshots/desktop-templates.png" alt="Container templates"><br><sub><b>Container templates</b>: compose apps and AI agents</sub></td>
<td><img src="docs/screenshots/desktop-containers.png" alt="Containers"><br><sub><b>Containers</b>: runtime status and container projects</sub></td>
</tr>
<tr>
<td><img src="docs/screenshots/desktop-monitoring.png" alt="Monitoring"><br><sub><b>Monitoring</b>: server and project charts</sub></td>
<td align="center"><img src="docs/screenshots/phone-home.png" alt="Phone" width="220"><br><sub><b>On a phone</b></sub></td>
</tr>
</table>

---

## 🔄 Updating

Open **Settings → Panel updates** and press **Update**. The panel:

1. downloads the newest release from this repository's GitHub releases,
2. checks its SHA-256 checksum (panel and root helper),
3. backs itself up first,
4. swaps in the new version and restarts,
5. goes back to the old version by itself if the new one does not start within 2 minutes.

You can also press **Go back** later to return to the previous version. Your sites,
data and settings are kept. Database changes only ever add, so the older panel still runs
on the newer database.

To update from the command line instead (same result):

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash
```

---

## 🔒 Security

- The web panel never runs as root. Privileged work goes through a small root helper on a Unix socket that only accepts fixed, typed commands. No shell strings anywhere.
- Every site, app and container project runs as its own Linux user with memory and CPU limits.
- Databases, Redis, apps and containers listen on 127.0.0.1 only; Nginx is the only public door.
- Secrets are encrypted at rest and never written to logs or command lines. Git tokens reach Git through `GIT_ASKPASS`.
- Every path is checked and kept inside the project's folder; symlinks are blocked; zip files are checked against Zip Slip and size limits.
- Config changes are written to a temporary file, tested (`nginx -t`), swapped in atomically and rolled back on failure.
- Deletes take an automatic backup and are written to the audit log.
- Two-factor sign-in, rate-limited login, audit log and an optional IP allowlist.
- One-click sign-in links work once and expire after 60 seconds.

Details: [docs/SECURITY.md](docs/SECURITY.md) and the review in [docs/SECURITY-REVIEW.md](docs/SECURITY-REVIEW.md).
Found a security problem? Please report it privately through
[GitHub security advisories](https://github.com/realmjunaid/NanoPanel/security/advisories/new)
instead of a public issue.

---

## 🛟 Troubleshooting

**Forgot the admin password or lost your 2FA phone**

```bash
sudo -u nanopanel nanopanel reset-admin
```

This prints a new password, turns 2FA off and signs out every session. More in
[docs/RECOVERY.md](docs/RECOVERY.md).

**The panel does not open**

```bash
sudo systemctl status nanopanel nanopanel-agent
sudo journalctl -u nanopanel -u nanopanel-agent -n 100
sudo ufw status            # is the panel port allowed for your IP?
```

**Check that everything works**

```bash
sudo /opt/nanopanel/source/scripts/smoke.sh
```

**A deploy failed.** Open the deploy's log in the **Deploy** tab. The old release keeps running. The most common causes: the app does not listen on `127.0.0.1:{port}`, the health path does not answer, a command uses `&&` or `|` (put it in a script), or the server ran out of memory during a build.

**A Rust deploy is refused.** "Windows program" or "not a Linux program" means the upload was built on the wrong system: rebuild in WSL or Linux. "Built for another CPU" means the server's CPU differs from the build. "Not enough free memory" on a server build: free some memory (for example turn off ClamAV for the build) or use the zip route.

**The site shows 502.** The app is not running or not answering. Check **Logs**, then **Restart**.

**An AI agent does not see a feature.** Update the panel to the newest version, reconnect the MCP client, and update the skill with `npx skills add realmjunaid/NanoPanel-Skill -g`.

---

## ❓ FAQ

**Does the server need Node.js, Python or Rust installed?**
Node.js and Python apps need their runtime, and the panel installs it for you (Services page, or on the first deploy). A **Rust app does not need Rust on the server** when you upload a Linux build. Rust is only installed (once, shared) if you choose to build from GitHub on the server.

**Do container apps use the panel's PostgreSQL or MariaDB?**
No. A container project runs the databases in its own compose file, separate from the panel's database servers.

**Can I run it next to other things on my VPS?**
Use a fresh server for the best result. The panel manages Nginx, OpenLiteSpeed and the firewall, and existing hand-made configs can conflict.

**Is there more than one admin?**
No. NanoPanel is built for one admin on one server.

**Which distros are supported?**
Ubuntu 24.04 LTS on x86_64.

**Where is my data?**
Sites in `/home/np_<name>/`, the panel's database and keys in `/var/lib/nanopanel`, config in `/etc/nanopanel`.

---

## 🛠 Build from source

```bash
sudo apt-get install -y build-essential curl git openssl
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
curl -fsSL https://deb.nodesource.com/setup_22.x | sudo bash - && sudo apt-get install -y nodejs
git clone https://github.com/realmjunaid/NanoPanel.git nanopanel && cd nanopanel
make release
sudo ./scripts/install.sh --allow-ip <your-ip> --with-ols --php "83"
```

Development:

```bash
make test     # Rust unit + integration tests, TypeScript check
make e2e      # Playwright end-to-end tests (desktop + phone)
```

| Folder | What's inside |
|---|---|
| `crates/core` | Shared types, validators, the compose checker, the agent protocol |
| `crates/web-api` | The panel (binary `nanopanel`) and its MCP server |
| `crates/root-agent` | The root helper (binary `nanopanel-agent`) |
| `frontend/` | React + Vite + TypeScript + Tailwind web interface |
| `skills/nanopanel` | The agent skill (source of the skill repo) |
| `templates/`, `scripts/`, `docs/` | Config templates, installer and build scripts, documentation |

Release notes: [docs/PROGRESS.md](docs/PROGRESS.md) and
[GitHub Releases](https://github.com/realmjunaid/NanoPanel/releases).

---

## 🤝 Contributing

Issues and pull requests are welcome. Please keep to the project's ground rules:
no shell strings, strict validation of every input, one Linux user per project, and a
test for every change. Read [AGENTS.md](AGENTS.md) for the full rules.

---

## 📄 License

NanoPanel is free and open-source software under the
[GNU Affero General Public License v3.0](LICENSE). You may use, study, change and share
it. If you run a changed version as a service for others, you must publish your changes
under the same license.

Brand logos come from [Simple Icons](https://simpleicons.org) (CC0), the Rust logo
(Rust Foundation), and the Hermes Agent, OpenClaw, nanobot, Manifest and TierGates (MIT)
and Rakazo (Apache-2.0) projects. The marks belong to their owners.
