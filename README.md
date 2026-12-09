# NanoPanel

A lightweight, secure hosting panel for one admin on one Ubuntu 24.04 VPS.
Rust (Axum) backend, React frontend embedded in a single binary, and a small
root agent that does privileged work through a fixed list of typed commands.

Status: **Phase 14, all planned phases done**  (sign-in, 2FA, audit log, server overview, Telegram
alerts, privilege split, projects: static/WordPress/Laravel sites, domains,
local backups, Let's Encrypt SSL, Node.js/Python/bot apps with zip deploy,
zero-downtime switch and rollback, resource limits with live usage,
MariaDB databases, one-click WordPress install and tools, file manager,
cron jobs and log viewer, manual deploys from GitHub, monitoring with
history charts and crash alerts, encrypted off-server backups with
schedules and restore tests, server page: firewall, fail2ban, swap, OS
updates, log size, service restarts, per-project PHP limits, Redis with a
private login per project, clone, staging copies and push to live, self-update with checksum and automatic
rollback). See [docs/PROGRESS.md](docs/PROGRESS.md)
and the full plan in [docs/PLAN.md](docs/PLAN.md).

## Install on a test server

```bash
# on the server (Ubuntu 24.04), as a normal user with sudo
sudo apt-get install -y build-essential curl git openssl
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
curl -fsSL https://deb.nodesource.com/setup_22.x | sudo bash - && sudo apt-get install -y nodejs
git clone <your private repo> nanopanel && cd nanopanel
make release
sudo ./scripts/install.sh --allow-ip <your-ip-or-tailscale-range> --with-ols --php "82 83"
sudo ./scripts/smoke.sh
```

The installer prints the URL and a one-time **setup token**. Open the URL,
accept the self-signed certificate, and create your admin account. Then turn
on two-factor sign-in in Settings.

Keep the panel port closed to the internet: use Tailscale
(`--allow-ip 100.64.0.0/10`) or your own IP.

## Lost password or 2FA

```bash
sudo -u nanopanel nanopanel reset-admin
```

Prints a new password, turns 2FA off and signs out every session. See
[docs/RECOVERY.md](docs/RECOVERY.md).

## Development

```bash
make test     # Rust unit + integration tests, TypeScript check
make e2e      # Playwright end-to-end (desktop + phone)
```

Layout: `crates/core` (shared types, validators, agent protocol),
`crates/web-api` (panel, binary `nanopanel`), `crates/root-agent`
(binary `nanopanel-agent`), `crates/runtime` (container interface, unused
for now), `frontend/`, `templates/`, `scripts/`, `docs/`.
