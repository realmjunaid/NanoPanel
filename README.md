<div align="center">

# NanoPanel

**A fast, secure hosting panel for one admin on one Ubuntu server.**

WordPress · Laravel · Node.js · Python · Bots · Static sites

[Install](#-one-command-install) · [Features](#-features) · [Update](#-updating) · [Security](#-security) · [Help](#-troubleshooting)

</div>

![NanoPanel home](docs/screenshots/desktop-home.png)

NanoPanel is a small cPanel / Dokploy style control panel you run on your own VPS or
dedicated server. It is one Rust binary with the web UI built in, plus a tiny root
helper that only accepts a fixed list of safe commands. Idle it uses well under 50 MB of RAM.

---

## 🚀 One-command install

On a fresh **Ubuntu 24.04** server (x86_64), as root or with sudo:

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash
```

With PHP (WordPress / Laravel) and MariaDB ready from the start:

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash -s -- --with-ols --php "83" --with-mariadb
```

> You can also skip the options and install OpenLiteSpeed, PHP, MariaDB, Redis, Node.js
> and Python later with one click from the **Services** page.

When it finishes you will see something like:

```
==> NanoPanel is running.
  Open:        https://203.0.113.10:8443  (accept the self-signed certificate)
  Setup token: 4f1c...e9
```

1. Open that address in your browser and accept the certificate warning (the panel makes its own certificate).
2. Paste the **setup token**, choose your admin user name and password.
3. Go to **Settings** and turn on **two-factor sign-in** (Google Authenticator, Authy, 1Password...).

That's it. Create your first project from **Projects → New Project**.

### Installer options

| Option | What it does |
|---|---|
| `--port 8443` | Panel port (default 8443) |
| `--allow-ip 1.2.3.4` | Only this IP (or range) may open the panel. Repeat for more. Tailscale: `--allow-ip 100.64.0.0/10` |
| `--with-ols` | Install OpenLiteSpeed for PHP sites |
| `--php "74 82 83"` | PHP versions to install with `--with-ols` |
| `--with-mariadb` | Install MariaDB (bound to 127.0.0.1) |

### Server requirements

| | Minimum | Recommended |
|---|---|---|
| OS | Ubuntu 24.04 LTS (x86_64) | Ubuntu 24.04 LTS |
| RAM | 1 GB | 2 GB or more |
| Disk | 10 GB | 25 GB or more |
| Access | root / sudo, ports 80 and 443 open | plus Tailscale for the panel port |

> **Keep the panel port private.** Open it only for your own IP (`--allow-ip`) or use
> [Tailscale](https://tailscale.com). Ports 80 and 443 serve your sites; the panel port is only for you.

---

## ✨ Features

| | |
|---|---|
| **Projects** | WordPress, Laravel, Node.js, Python web apps, Python bots and static sites. Each runs as its own Linux user. Group them in **folders** (one per client or product). |
| **WordPress** | Softaculous-style one-click install, **one-click login to WP Admin** (no password), admin password reset, core and plugin updates, search and replace, LiteSpeed Cache. |
| **App admin** | One-click admin sign-in and password reset for Laravel, Node.js and Python apps. |
| **Deploys** | Zip upload or GitHub (connect once with a GitHub App, like Dokploy; every deploy is manual), zero-downtime switch, one-click rollback, environment variables. |
| **Domains & SSL** | Several domains per project, free Let's Encrypt certificates with auto-renew (HTTP or Cloudflare DNS). |
| **Databases** | MariaDB / MySQL databases and users, import, export, table view. Redis cache with a private user per project. |
| **Files, cron, logs** | File manager, scheduled jobs (systemd timers), live logs. |
| **Staging** | Copy a site to a staging copy and push it back to live. |
| **Backups** | Local and encrypted off-server backups (S3, Cloudflare R2, Google Drive, a mounted disk), schedules, restore tests. |
| **Monitoring** | CPU, memory, disk and traffic charts per project, crash and downtime alerts on Telegram. |
| **Services** | See what's running and install OpenLiteSpeed, PHP versions, Node.js, Python, MariaDB, Redis and Fail2ban with one click. |
| **Server** | Firewall (UFW), Fail2ban, swap, OS security updates, service restarts. |
| **Security** | 2FA, audit log of every action, IP allowlist, login rate limits. |
| **Updates** | One-click panel update from GitHub releases, with automatic roll back if the new version fails. |

<table>
<tr>
<td><img src="docs/screenshots/desktop-projects.png" alt="Projects"></td>
<td><img src="docs/screenshots/desktop-monitoring.png" alt="Monitoring"></td>
</tr>
<tr>
<td><img src="docs/screenshots/desktop-project.png" alt="A project"></td>
<td align="center"><img src="docs/screenshots/phone-home.png" alt="Phone" width="220"></td>
</tr>
</table>

---

## 🔄 Updating

Open **Settings → Panel updates** and press **Update**. The panel:

1. downloads the newest release from this repository's GitHub releases,
2. checks its SHA-256 twice (panel and root helper),
3. backs up the panel first,
4. swaps in the new version and restarts,
5. goes back to the old version by itself if the new one does not start within 2 minutes.

You can also press **Go back** later to return to the previous version.

Updating from the command line instead (same result):

```bash
curl -fsSL https://raw.githubusercontent.com/realmjunaid/NanoPanel/main/scripts/get.sh | sudo bash
```

Your data, sites and settings are kept.

---

## 🔒 Security

- The web panel never runs as root. Privileged work goes through a small root helper on a Unix socket that only accepts fixed, typed commands. No shell strings anywhere.
- Every site and app runs as its own Linux user with memory and CPU limits.
- Databases, Redis and apps listen on 127.0.0.1 only.
- Secrets are encrypted at rest and never written to logs or command lines.
- Two-factor sign-in, rate-limited login, audit log, optional IP allowlist.
- One-click sign-in links work once and expire after 60 seconds.

Details: [docs/SECURITY.md](docs/SECURITY.md) and the review in [docs/SECURITY-REVIEW.md](docs/SECURITY-REVIEW.md).

---

## 🛟 Troubleshooting

**Forgot the admin password or lost your 2FA phone**

```bash
sudo -u nanopanel nanopanel reset-admin
```

Prints a new password, turns 2FA off and signs out every session. More in [docs/RECOVERY.md](docs/RECOVERY.md).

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

Releases are built by GitHub Actions ([release.yml](.github/workflows/release.yml)) whenever
the version in `Cargo.toml` changes on `main`.

Layout: `crates/core` (shared types, validators, agent protocol), `crates/web-api`
(panel, binary `nanopanel`), `crates/root-agent` (binary `nanopanel-agent`),
`frontend/`, `templates/`, `scripts/`, `docs/`. Progress log: [docs/PROGRESS.md](docs/PROGRESS.md).

Brand logos come from [Simple Icons](https://simpleicons.org) (CC0); the marks belong to their owners.
