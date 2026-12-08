# Build progress

## Phase 1: done (2026-12-09)
- web-api: first-run setup (one-time token), Argon2id sign-in, TOTP 2FA with
  QR code, sessions list and sign-out, password change, rate limiting, audit
  log, CSRF guard, security headers, IP allowlist, HTTPS (rustls).
- root-agent: Unix socket, SO_PEERCRED check, typed commands `ping` and
  `service_status`.
- Telegram alerts: encrypted token, test button; alerts on sign-in, lockout,
  2FA off.
- Frontend: setup, sign-in + 2FA, Home (CPU, RAM, disk, load, services),
  Security (sessions, audit log with filters), Settings (2FA, password,
  Telegram, theme). Light/dark, phone layout with bottom bar, 44px buttons.
- `nanopanel reset-admin` recovery command.
- install.sh / uninstall.sh / smoke.sh, hardened systemd units.
- Tests: 40 Rust unit + integration tests (including abuse cases), Playwright
  e2e on desktop and phone.
- Measured: release binary 9.5 MB, idle RAM about 11 MB.

Not yet verified on a real VPS: the installer and smoke test need systemd,
so run them on your test server.

## Phase 2: done (2026-12-09)
- Site types: Static (Nginx), WordPress and Laravel (Nginx in front of
  OpenLiteSpeed on 127.0.0.1:8088, PHP runs as the site user via `extUser`).
- Each project gets a Linux user `np_<name>`, home `/home/np_<name>`
  (`public/` or `app/public/`, `logs/`, `tmp/`), files readable only by the
  owner and the web server group.
- The root agent renders Nginx/OLS configs itself from a typed `SiteSpec`
  (the panel never sends config text), writes them atomically, runs
  `nginx -t` / `openlitespeed -t`, reloads, and restores the old files on any
  failure.
- Domains: primary + aliases, optional www redirect, one domain per site,
  DNS check against the server's public IPs, "View records" helper.
- Local backups in `/var/backups/nanopanel/<site>/` (root only): Backup now,
  Restore (takes a pre-restore backup first), Delete. Deleting a project
  always takes a backup first and keeps it.
- install.sh: installs Nginx (catch-all server returns 444), and with
  `--with-ols` adds the LiteSpeed repo, OpenLiteSpeed and lsphp, removes the
  public `*:8088` listener, binds WebAdmin to 127.0.0.1, trusts
  X-Forwarded-For only from 127.0.0.1.
- Frontend: Projects list, New Project wizard (type picker, PHP version,
  domain, www toggle, DNS records dialog, summary), project page with
  Overview, Domains, Backups and Settings (type-the-name delete).
- Tests: config templates (generated Nginx config checked with the real
  `nginx -t`), agent lifecycle with rollback and traversal cases, API
  integration tests, Playwright flow.

Not verified yet (needs a real VPS): OpenLiteSpeed configs and the
`--with-ols` installer steps, real `useradd`/`systemctl reload`.

## Phase 3: done (2026-12-09)
- Let's Encrypt via certbot, certificate `np-<site>` covering every host of
  the site (domains, aliases, www).
- Two ways to prove ownership: HTTP-01 (Nginx serves
  `/.well-known/acme-challenge/` from `/var/lib/nanopanel-acme` on every site)
  and DNS-01 through Cloudflare (API token stored encrypted in the panel,
  written root-only to `/etc/nanopanel/cloudflare.ini` for renewals).
- The panel checks DNS points at the server before an HTTP-01 request
  (can be skipped on purpose).
- With HTTPS on, Nginx serves TLS 1.2/1.3 with HTTP/2 and redirects all HTTP
  (and www) to `https://<primary>`. Turning HTTPS off is one click.
- Adding a domain or changing www on an HTTPS site updates the certificate
  automatically in the background; the UI shows any host the certificate
  does not cover.
- Renewal: `certbot.timer` + a deploy hook that reloads Nginx. The panel
  checks expiry daily and sends a Telegram alert if a certificate is missing
  or expires within 14 days.
- Settings: Let's Encrypt email, Cloudflare token.
- Tests: generated HTTPS config checked with the real `nginx -t`, fake
  certbot issuing real self-signed certificates, real `openssl` parsing,
  API and Playwright flows.

Not included: wildcard certificates (domain names with `*` are rejected).
Needs a real VPS: real Let's Encrypt issuance and renewal.

## Phase 4: done (2026-12-09)
- New project types: Node.js app, Python web app, Python bot (no domain).
- Deploy from a .zip upload (max 500 MB, streamed to disk). Steps, shown live
  in the panel: Unpack, Runtime, Install, Build, Start, Health check, Switch
  traffic. A single top folder in the zip (GitHub downloads) is stripped.
- Zero-downtime web deploys: two systemd units per app
  (`np-<name>-a/b.service`) on two ports; the new release starts in the idle
  slot, must answer HTTP below 500 on the health path within 60 s, then Nginx
  switches and the old slot stops. Bots stop first and start again on failure.
- Releases in `/home/np_<name>/releases/<id>`, `current` symlink, last 5 good
  releases kept, one-click rollback. Failed deploys leave the running version.
- Runtimes: Node.js 18/20/22/24 downloaded from nodejs.org on first use,
  checked against SHASUMS256.txt, in `/opt/nanopanel/runtimes`; Python uses
  the system python3 with a virtualenv per release.
- Commands run without a shell (one program + arguments; `{port}` allowed in
  the start command); install/build run as the site user through
  `systemd-run` with memory/CPU/time limits and a sandbox.
- Environment variables (`shared/.env`, 0600, linked into each release);
  saving restarts the app. Start/stop/restart, status with memory, app logs
  from journald with follow mode.
- Telegram alert when a deploy fails.
- Tests: real node/python processes under the fake systemd (deploy, slot
  switch, failed health check, rollback, env restart, bot), unsafe zip cases,
  API tests, Playwright flow.

Fixed on the way: the agent unit had `ProtectHome=read-only`, which would
have blocked creating sites on a real server.
Needs a real VPS: `systemd-run` builds, real units, nodejs.org download.
