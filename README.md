<div align="center">

# NanoPanel

**A fast, secure, open-source hosting panel for your own server.**

Host WordPress, Laravel, Node.js and Python apps, bots, static sites, Docker Compose apps
and AI agents on one Ubuntu VPS, from one clean dashboard.

[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
[![Latest release](https://img.shields.io/github/v/release/realmjunaid/NanoPanel?label=release)](https://github.com/realmjunaid/NanoPanel/releases/latest)
![Ubuntu 24.04](https://img.shields.io/badge/Ubuntu-24.04_LTS-E95420?logo=ubuntu&logoColor=white)
![Rust](https://img.shields.io/badge/built_with-Rust-000000?logo=rust)
![Idle RAM under 50 MB](https://img.shields.io/badge/idle_RAM-%3C50_MB-2ea44f)

[Quick start](#-quick-start-in-5-steps) · [Features](#-features) · [Screenshots](#-screenshots) · [Updating](#-updating) · [Security](#-security) · [Help](#-troubleshooting)

</div>

![NanoPanel dashboard](docs/screenshots/desktop-home.png)

NanoPanel is a lightweight control panel in the spirit of cPanel and Dokploy, made for
**one admin on one server**. The whole panel is a single Rust program with the web
interface built in, plus a small root helper that only accepts a fixed list of safe
commands. It uses well under 50 MB of RAM when idle, so your server's memory goes to
your sites, not to the panel.

---

## 🚀 Quick start in 5 steps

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
> PostgreSQL, Redis, Node.js and Python later with one click on the **Services**
> page, and Podman (for containers) on the **Containers** page.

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
> port is only for you.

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
| RAM | 1 GB | 2 GB or more (4 GB for container apps and AI agents) |
| Disk | 10 GB | 25 GB or more |
| Access | root / sudo, ports 80 and 443 open | plus Tailscale for the panel port |

---

## ✨ Features

### Websites and apps

| | |
|---|---|
| **Projects** | WordPress, Laravel, Node.js, Python web apps, Python bots (Telegram, Discord) and static sites. Each project runs as its own Linux user with its own memory and CPU limits. Group projects in **folders**, one per client or product. |
| **WordPress** | One-click install, **one-click login to WP Admin** without a password, admin password reset, core and plugin updates, search and replace, LiteSpeed Cache. |
| **App admin** | One-click admin sign-in and password reset for Laravel, Node.js and Python apps. |
| **Deploys** | Upload a zip or connect GitHub once with a GitHub App (like Dokploy). Zero-downtime switch, one-click rollback to an earlier release, environment variables. |
| **Staging** | Copy a site to a staging copy, test your changes, then push it back to live. |

### Containers and AI agents

| | |
|---|---|
| **Compose apps** | Paste a `docker-compose.yml` or start from a ready-made template, edit it, and deploy. Containers run with rootless **Podman**, one Linux user per project, ports on 127.0.0.1 only. Unsafe compose files (host network, privileged mode, server sockets, host folders) are refused with a plain-language reason. |
| **Templates** | Uptime Kuma, WordPress with MariaDB, Gitea and **Rakazo**. Templates always install the newest release and follow each app's official setup guide. |
| **AI agents** | One-click **n8n**, **Hermes Agent** and **OpenClaw**, hardened by default: read-only system, no extra privileges, secrets generated and stored encrypted. You can view and edit their compose before deploying. |
| **Smart domains** | Add a domain later and the app's address updates by itself (`${NP_DOMAIN}` and `${NP_URL}` in your compose file). |

### Manage the panel with AI (MCP)

| | |
|---|---|
| **Built-in MCP server** | AI agents such as **Claude Code**, **Cursor**, **Codex**, **OpenCode** and **Hermes Agent** can run the panel for you: create sites, deploy Node.js and Python apps and bots, set env vars, read logs, start containers, add domains and SSL, make backups. |
| **Scoped AI keys** | **Settings → Manage AI keys** makes a key with one of three levels: `read` (look only), `operate` (create, deploy, restart) or `full` (also delete). A key is shown once, can expire, and can be revoked at any time. Every AI action is in the audit log as `ai:<key name>`. |
| **Same safety checks** | The AI goes through the same checks as you: name and path whitelists, compose file checks, and the same confirmation word for deletes. |

**Connect Claude Code in 3 steps**

1. In the panel, open **Settings → Manage AI keys**, give the key a name, pick a level, press **Create key**, and copy it.
2. On your computer, run the command the page shows, for example:
   ```bash
   claude mcp add --transport http nanopanel https://panel.example.com/mcp --header "Authorization: Bearer npk_..."
   ```
3. Ask Claude Code: *"List my NanoPanel projects"*.

The page also shows ready setup for Cursor, Codex, OpenCode and Hermes Agent. Over SSH you can make a key with
`sudo -u nanopanel nanopanel ai-key create --name laptop --scope operate`.

> Keep the panel port private (Tailscale or an IP allowlist) and give each AI its own key with the lowest level it needs.

**Teach your AI agent NanoPanel (the `nanopanel` skill)**

The [NanoPanel skill](https://github.com/realmjunaid/NanoPanel-Skill) ([GitLab mirror](https://gitlab.com/realmjunaid/NanoPanel-Skill)) explains NanoPanel to an AI: how projects, deploys and containers work, safe rules, step-by-step recipes and a troubleshooting map. Install it before you connect the MCP server. It works with Claude Code, Codex, Cursor, OpenCode, Gemini CLI, Antigravity, Hermes Agent and many other agents (needs Node.js 22.20 or later):

```bash
npx skills add realmjunaid/NanoPanel-Skill -g
```

The [skill's README](https://github.com/realmjunaid/NanoPanel-Skill#readme) has the command and folder for each agent, and a `git clone` way without Node.js. Agents without skills get the same guide from the MCP server itself (`nanopanel_guide` tool, `nanopanel://guide/...` resources and ready prompts such as `fix_site` and `deploy_app`).

The skill's source is [`skills/nanopanel`](skills/nanopanel/SKILL.md) in this repo; `scripts/sync-skill.sh` copies it into a checkout of the skill repo.

### Domains, data and backups

| | |
|---|---|
| **Domains & SSL** | Several domains per project and free Let's Encrypt certificates with auto-renew (HTTP or Cloudflare DNS). |
| **Databases** | MariaDB / MySQL and PostgreSQL databases and users, import, export, table view. Redis cache with a private user per project. |
| **Files, cron, logs** | File manager, scheduled jobs (systemd timers), live logs. |
| **Backups** | Local and encrypted off-server backups (S3, Cloudflare R2, Google Drive, a mounted disk), schedules and restore tests. |
| **Clean delete** | Deleting a project, container app or database removes everything it had from the server: files, databases, user, certificate, logs and local backups. Copies in your off-server backup storage stay there. |

### Server and security

| | |
|---|---|
| **Monitoring** | CPU, memory, disk and traffic charts for the server and each project, with crash and downtime alerts on Telegram. |
| **Bandwidth** | This month's bandwidth for the server and every site, app, bot and container, with daily bars. Enter your provider's monthly quota to see what is left. Give a project a monthly limit: alerts at 80% and 100%, and optionally pause it until next month. |
| **Services** | See what's running and install OpenLiteSpeed, PHP, Node.js, Python, MariaDB, PostgreSQL, Redis and Fail2ban with one click. Podman installs with one click on the Containers page. |
| **Server** | Swap, OS security updates, logs, service restarts. |
| **Security** | Firewall (UFW), brute-force protection (Fail2ban with your own limits, ban list, unban), web rate limits and bad-bot blocking, Cloudflare real IP, SSH port change with automatic rollback, SSH keys and keys-only login, a WAF per site (ModSecurity + OWASP CRS), Telegram alerts for SSH logins and bans, two-factor sign-in and the audit log. |
| **Updates** | One-click panel update from GitHub releases, with automatic rollback if the new version fails to start. |
| **Folders & themes** | Group projects in folders (one card per folder), light or dark mode and your own theme colour. |
| **Phone friendly** | The whole panel works on a phone, with a command palette (<kbd>Ctrl</kbd> + <kbd>K</kbd>) on desktop. |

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
data and settings are kept.

To update from the command line instead (same result):

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash
```

---

## 🔒 Security

- The web panel never runs as root. Privileged work goes through a small root helper on a Unix socket that only accepts fixed, typed commands. No shell strings anywhere.
- Every site, app and container project runs as its own Linux user with memory and CPU limits.
- Databases, Redis, apps and containers listen on 127.0.0.1 only; Nginx is the only public door.
- Secrets are encrypted at rest and never written to logs or command lines.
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
| `crates/web-api` | The panel (binary `nanopanel`) |
| `crates/root-agent` | The root helper (binary `nanopanel-agent`) |
| `frontend/` | React + Vite + TypeScript + Tailwind web interface |
| `templates/`, `scripts/`, `docs/` | Config templates, installer, documentation |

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

Brand logos come from [Simple Icons](https://simpleicons.org) (CC0), and from the
Hermes Agent and OpenClaw (MIT) and Rakazo (Apache-2.0) projects. The marks belong to
their owners.
