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

## Phase 5: done (2026-12-09)
- Resources tab on every project: presets Tiny / Small / Medium / Large /
  Unlimited plus Custom; defaults bots Tiny, Node/Python/static Small,
  WordPress/Laravel Medium.
- Apps (Node, Python, bots): limits in a systemd drop-in
  `np-<name>-{a,b}.service.d/50-limits.conf` (MemoryMax, MemoryHigh = 90%,
  MemorySwapMax=0, CPUQuota, TasksMax, IOWeight, LimitNOFILE) and applied to
  the running unit at once with `systemctl set-property --runtime`.
  Separate build limits (RAM, CPU, timeout) for install/build steps.
- PHP sites: OLS per-site PHP process limits (memSoft/HardLimit,
  procSoft/HardLimit, PHP_LSAPI_CHILDREN). The UI explains that these are per
  PHP process because all sites share one OLS.
- RAM guard: app RAM limits added up may not exceed server RAM minus a
  reserve (25%, 256 MB-2 GB) for the system; a warning when CPU limits add up
  to more than the cores.
- Live usage next to each limit (RAM, CPU, processes, disk), from the app's
  cgroup or summed over the site user's processes; disk walk cached 10 min.
  OOM kills and CPU throttling are shown.
- Alerts every 5 minutes (Telegram, repeated at most every 6 hours): OOM
  kill, RAM at 80% of the limit, disk at 80% and 100% of the quota.
- Tests: presets/ranges/drop-in rendering, OLS values, agent applies
  drop-ins and set-property, usage, RAM guard through the API, Playwright.

Needs a real VPS: cgroup numbers from real units, OLS limits.

## Phase 6: done (2026-12-09)
- MariaDB: install from the panel (Databases page) or `install.sh
  --with-mariadb`; listens on 127.0.0.1, root only over the Unix socket,
  buffer pool sized to the server RAM.
- Database tab on WordPress, Laravel and app projects: databases are named
  `<project>_<name>` and each has its own user with rights on that database
  only. Generated 24-character passwords, stored encrypted in the panel,
  can be shown again or replaced. Tables list with rows and size.
- Export streams a `.sql.gz`; import takes `.sql` or `.sql.gz` (up to 2 GB)
  and runs as the database's own user, after a safety dump to the
  project's backup folder. Delete also keeps a final dump.
- Site backups include a dump of every project database; restore imports
  them again. Deleting a project drops its databases.
- WordPress tab: one-click install (latest WordPress, `<project>_wp`
  database, wp-config.php with fresh salts, admin account) through WP-CLI
  2.12 (SHA-512 checked), run as the site user. Tools: search and replace
  with dry run, core update, update all plugins, reset a user's password.
- Databases page lists every database with size and project.
- Tests: SQL quoting and name rules, agent against a real MariaDB (create,
  rights, export/import, backup/restore, drop), WordPress flow with a fake
  PHP, API test, Playwright (create, import, tables, export download,
  password, delete, WordPress form).

Needs a real VPS: apt install of MariaDB from the panel, the real WordPress
download and install, WP-CLI updates.

## Phase 7: done (2026-12-09)
- Files tab on every project: browse the project folder, upload (drag and
  drop, up to 1 GB a file), download, edit text files (up to 2 MB, Ctrl+S),
  new file/folder, rename, delete (with confirm), permissions, zip and
  extract. Links are listed but never followed.
- File operations run in a helper (`nanopanel-agent fsop`) started with
  setpriv as the site user, and every path is opened with openat2
  (RESOLVE_BENEATH, no symlinks) below the project folder.
- Environment tab for Laravel edits `app/.env` (new .env files are 0600);
  apps keep their key/value editor from Phase 4.
- Cron tab (PHP and app projects): jobs become systemd timers that run as
  the site user, without a shell, with the project's resource limits and a
  time limit. `php` and `wp` use the project's PHP. Common schedules picker,
  pause/resume, run now, last result and next run, per-job log.
- Logs tab: app output, Nginx access/error, OpenLiteSpeed error/access for
  PHP sites, cron job output; last 100-5000 lines, search, live refresh
  every 2 seconds, download of the whole log.
- Agent answers may now be up to 4 MB (commands stay limited to 64 KB).
- Tests: path rules, cron schedule conversion, file manager confinement
  (symlinks, traversal, zip slip, symlink entries in zips), the real helper
  binary as nobody, cron timers, log tail and filter, API, Playwright.

Needs a real VPS: timers firing on schedule, journal output of cron jobs,
OLS log paths.

## Phase 8: done (2026-12-09)
- Settings, GitHub: paste a fine-grained token (read-only Contents and
  Metadata). The panel checks it with GitHub, stores it encrypted and shows
  only the account name afterwards. Disconnect removes it.
- Deploy tab of Node/Python/bot projects: pick a repository and branch from
  lists, then Deploy the newest commit or one of the last 10. "Update
  available" when the newest commit is not live (checked only when the page
  opens). Releases show the commit id and message; rollback as before.
- Manual only: no webhooks, no polling, no auto deploy.
- How: the panel downloads the commit's zipball from the GitHub API with the
  token in a header (500 MB cap, streamed) and hands it to the same zip
  deploy (install, build, health check, switch) as uploads. No git binary,
  so the token never reaches a command line, URL or the site user.
- Tests: name rules (repo, branch, sha), API flow against a fake GitHub
  (token check, pickers, deploy newest, refuse unknown commits, cleanup),
  Playwright (connect, pick, deploy two commits).

Needs a real VPS: real GitHub tokens and codeload downloads.

## Phase 9: done (2026-12-09)
- Monitoring page: server CPU, RAM, network in/out, disk and load charts
  for the last 1h, 6h, 24h, 7d or 30d. Each chart has a crosshair tooltip
  and a table view. Projects table: status, uptime, CPU, RAM, disk,
  requests, 5xx errors and traffic over 24h, crash restarts.
- Project Resources tab: History charts (CPU, RAM, requests and 5xx,
  bandwidth, disk) with the project's limit or quota drawn as a dashed line.
- How: every 30 seconds the panel samples /proc (server) and asks the
  agent for one `MetricsSample` of all projects: cgroup or per-user CPU
  time and RAM, the app unit's state and NRestarts, and new lines of the
  site's Nginx access log (read from where the last sample stopped,
  rotation-safe). Samples are kept 24 hours, hourly averages 30 days.
- Telegram alerts (in addition to Phase 5 limit alerts): app crashed and
  was restarted, app down (service failed) and running again, a system
  service failed, server disk 90% full. Stopping an app on purpose does
  not alert.
- Tests: access log counting (escaped quotes, half lines, rotation), alert
  rules, API ranges and rollup, Playwright (charts, tooltip, table view,
  per-project history).

Needs a real VPS: NRestarts and cgroup CPU counters of real units, the
Nginx log format of the installed config (default `combined`).

## Phase 10: done (2026-12-09)
- Backups page: off-server storage (S3-compatible: R2, AWS, B2, Wasabi,
  other; Google Drive via a token from `rclone authorize`; or a mounted disk
  under /mnt, /media, /srv, /backup). Saved only after a write/read/delete
  test. Secrets are encrypted in the panel database and never shown again.
- Encryption: an age (X25519) key is made the first time storage is saved;
  the private key is shown once (download/copy, must be confirmed) and can
  be shown again with the admin password. Every copy is encrypted on the
  server before rclone sends it.
- Schedules: per project and for the panel (off, daily, weekly, hour in UTC
  shown with local time), retention on the server (scheduled backups only)
  and off the server. Run now. Status: last backup, last off-server copy,
  last restore test.
- Panel self-backup: database snapshot (VACUUM INTO), master key, config,
  README; daily at 02:00 UTC by default.
- Restore test: the newest off-server copy is downloaded, decrypted and read
  completely (archive and database dumps listed). Runs by itself every 7
  days per project and for the panel, or on demand. Failures go to Telegram.
- Project Backups tab: schedule card, download and "copy off the server" per
  backup, list of off-server copies with Restore (downloads, decrypts, takes
  a pre-restore backup, restores) and delete.
- docs/RECOVERY.md: full "server is gone" procedure.
- Tests: schedule maths, settings validation, rclone env, age round trip and
  damage detection, agent upload/list/download/restore/verify/prune against
  rclone's local backend, refused folders and names, API flow, Playwright.

Needs a real VPS: real S3/R2 and Google Drive accounts (only the mounted-disk
backend could be tested here), rclone from Ubuntu's repository (1.60).

## Phase 11: done (2026-12-09)
- Server page (nav "Server").
- Firewall (UFW): web 80/443 always open; SSH always open on the port read
  from sshd_config and rate limited (`ufw limit`), added before the firewall
  is turned on. Panel port open to anyone or only to listed IPs/ranges,
  optionally Tailscale (100.64.0.0/10). Extra ports with a note. Rules are
  applied as a diff against `ufw show added`. The panel refuses a list that
  leaves out the browser making the change.
- Fail2ban: jails for SSH, panel sign-in (panel logs
  "nanopanel login failed from IP") and WordPress logins; 5 failures in 10
  minutes ban for 1 hour. Banned IPs listed with Unban.
- Swap file /swap.nanopanel (256 MB to 32 GB, or off), fstab entry,
  swappiness through sysctl.d.
- OS updates: pending and security counts, packages, reboot needed; toggle
  for unattended-upgrades (security only). Daily Telegram alert when
  security updates wait and automatic updates are off, or a reboot is needed.
- Journal size limit (journald drop-in) with "clean up now" (vacuum).
- Project logs rotate weekly (or at 50 MB), 8 kept, compressed, as the project user.
- Services: reload or restart Nginx, OpenLiteSpeed, MariaDB, PostgreSQL
  (the panel itself only from SSH).
- install.sh installs ufw, fail2ban and unattended-upgrades but turns
  nothing on; the admin does that from the Server page.
- Tests: rule planning and validation, parsers (fail2ban, swaps, apt
  simulate, journal), agent commands against the sandbox, lockout guard,
  API flow, Playwright.

Needs a real VPS: real ufw/fail2ban/apt/journalctl output and behaviour,
swapon on the real filesystem (btrfs/ZFS need extra steps).

## Phase 12: done (2026-12-09)
- Project settings: upload limit (Nginx and PHP post/upload size), time
  limit (PHP max_execution_time, Nginx proxy timeout) and PHP memory_limit.
- Redis (Server page): installed on demand, localhost only, memory cap with
  LRU eviction. The default user is off; the agent keeps an admin user
  whose password is in a root-only file and passes it to redis-cli in the
  environment. Each project gets its own ACL user (`np_<name>`) that can
  only use keys and channels starting with `np_<name>:`, with dangerous
  commands (FLUSHALL, KEYS, CONFIG, ...) blocked. Only the SHA-256 of the
  password is in the ACL file; the password is encrypted in the panel.
- WordPress: turning Redis on writes a marked block into wp-config.php (as
  the site user) and turns on the Redis Object Cache plugin with selective
  flush. Other projects get the connection details.
- Copy a project (static, WordPress, Laravel): new Linux user, files, and
  every database under a new name with a new password; wp-config.php /
  .env point to the copy's database; WordPress addresses are rewritten with
  search-replace; Redis settings of the source are never carried over.
- Staging: one click makes `<name>stg` at `staging.<domain>`. "Push to
  live" (type the live name) backs up live first, replaces its files and
  databases with the staging copy's, keeps live's wp-config.php / .env,
  rewrites addresses and flushes the cache.
- Tests: ACL rendering, wp-config and .env edits, a real Redis server
  (a site cannot read another site's keys, FLUSHALL refused, removed users
  lose their keys), clone and push with real MariaDB (data, grants, kept
  .env, links not followed), API flow, Playwright.

Needs a real VPS: Ubuntu's redis-server package and its systemd unit,
the Redis Object Cache plugin download, WordPress search-replace on a real
site.

## Phase 13: done (2026-12-09)
- `scripts/package.sh` (`make package`) builds a release:
  `dist/nanopanel-<version>-linux-<arch>.tar.gz` (the two binaries and
  VERSION) and `dist/latest.json` (version, file, SHA-256, notes). Publish
  both in one https folder.
- Settings > Panel updates: release address, Check now (also daily, with
  one Telegram message per new version), release notes, Update (password
  needed).
- Update: the panel fetches the manifest again, downloads the release
  (300 MB cap), checks the SHA-256, makes a panel backup on this server
  (an off-server copy problem does not block the update), then the agent
  checks the SHA-256 again, accepts only the three expected regular files
  (ELF binaries, VERSION must match), keeps the running binaries in
  /opt/nanopanel/update/previous, swaps the new ones in with rename and
  restarts both services 3 seconds later.
- The new agent waits 120 seconds for the new panel to report in; if it
  does not, the previous binaries go back by themselves. "Go back" in
  Settings does the same on demand. Over SSH:
  `sudo /opt/nanopanel/update/previous/nanopanel-agent rollback`.
- Database migrations only add, and the panel ignores migrations it does
  not know, so an older version runs on a newer database after a rollback.
- Tests: version and manifest rules, archive listing rules, agent install /
  refusals / health window rollback, API flow with a stand-in release
  server (tampered archive refused), Playwright.

Needs a real VPS: the systemd restart of both services and a real release
built with package.sh. A signature on releases (not only a checksum) is
still to do.

## Phase 14: security review (done)
- Full review written up in docs/SECURITY-REVIEW.md.
- Fixed: secrets in the agent log (generic redaction), wp-config.php
  written as root through a symlink-safe path, restored backups cleaned of
  device nodes / fifos / setuid bits before they reach the site folder.
- All 14 planned phases are built. What is left is testing on a real VPS
  (list at the end of SECURITY-REVIEW.md) and release signing.

## After phase 14: owner requests (2026-12-09)
- WordPress one-click sign-in: "Log in to WP Admin" button. The panel makes
  a random token, the agent stores only its SHA-256 (with user and a 60 s
  expiry) as a WordPress option and installs a small must-use plugin as
  the site user. The plugin checks the token once, deletes it, signs in an
  administrator and redirects to wp-admin. Audit-logged.
- Admin list (WP-CLI) for sign-in and password reset.
- Softaculous-style install: New Project > WordPress takes title, admin
  user, email and password and creates the project, MariaDB (if needed)
  and WordPress in one go, then shows a done screen with the login button.
- Folders on the Projects page (Dokploy style): create, rename, delete
  (projects stay), create a project inside a folder, move from Settings.
  Panel-only; nothing moves on the server. Staging copies join the
  source's folder.
- Admin tab for Laravel, Node.js and Python projects:
  - Laravel: users listed and passwords reset through the app's own User
    model and Hash (helper script run as the site user, input on stdin).
  - Node/Python: the owner sets a reset command (no shell; user in
    NANOPANEL_ADMIN_USER, password on stdin).
  - One-click sign-in: the panel writes `~/.nanopanel/admin-login`
    (sha256 of a 60 s one-time token); a small connector route in the app
    (`/_nanopanel/login`, code shown in the tab for Laravel, Express and
    Flask) checks it once and signs the user in.
- Real brand logos (Simple Icons, CC0) for project types and services.
- Services page in the sidebar: status of Nginx, OpenLiteSpeed, PHP,
  Node.js, Python, MariaDB, Redis, Fail2ban, with one-click install
  (OpenLiteSpeed is locked to 127.0.0.1 the same way install.sh does).

## v0.1.1 (2026-12-09): fix service installs on a real VPS

- Found on the first real VPS (Ubuntu 24.04): installing OpenLiteSpeed said
  "Unable to locate package openlitespeed", and after that every
  `apt-get update` (MariaDB, Redis, PHP installs) failed. Cause: the agent
  runs with UMask=0077, so LiteSpeed's repository script wrote its key
  (`/etc/apt/trusted.gpg.d/lst_debian_repo.gpg`) as 0600 and apt's `_apt`
  user could not read it.
- Fix: package tools (apt-get, repository scripts) now run with umask 022.
  Before every `apt-get update` the panel makes root-owned apt keys and
  source lists readable again (symlinks and other files untouched), which
  also repairs servers already hit by this. If the LiteSpeed repository
  still does not work, the files it added are removed again, so other
  installs keep working. apt errors now show the `E:` line.
- All apt code moved into one module (`root-agent/src/pkg.rs`).
- Tests: unit tests for the repair, the rollback, the error line, and that
  bash/apt run with umask 022. `make test` passes.

## v0.1.2 (2026-12-09): connect GitHub like Dokploy

- Settings, GitHub: **Connect GitHub** creates a private GitHub App through
  GitHub's manifest flow (one "Create GitHub App" click on GitHub), then
  **Install on GitHub** lets the admin pick all or some repositories, and
  GitHub sends the browser back. After that, every repository the app can
  see is in the repository list when deploying. "Add or remove
  repositories" reopens GitHub's install page; "Disconnect" forgets the app.
- Read-only (Contents, Metadata), no webhook, no auto-deploy: deploys stay
  manual, as chosen. The old access-token connection stays as a fallback
  under "Use an access token instead".
- Backend: `routes/github_app.rs` (manifest, callback, install, JWT with
  ring, installation tokens). Panel CSP `form-action` now also allows
  `https://github.com`. No database migration (settings rows only).
- Tests: unit tests (JWT claims for PKCS#1 and PKCS#8 keys, manifest, input
  checks); an API test with a stand-in GitHub that verifies the JWT
  signature, the requested permissions, single-use state, forged ids and
  that the key is not stored in the clear; a browser test of the whole
  Connect, Install, pick repo, deploy flow.
- Also in v0.1.2, found on the first real VPS: creating a WordPress or
  Laravel project failed with "chmod: Operation not permitted". Cause:
  `nanopanel-agent.service` had `RestrictSUIDSGID=yes`, which makes systemd
  refuse the setgid bit (2750) on PHP project folders. It also had
  `ProtectKernelTunables=yes`, which would have broken the Swap setting
  (`sysctl -w`). Both are removed from the shipped service file, and a new
  agent repairs an existing server by writing a systemd drop-in
  (`nanopanel-agent.service.d/10-nanopanel.conf`) and restarting itself once.
  Project and cron services keep their own `RestrictSUIDSGID=yes`.
  Test: `old_agent_service_file_is_repaired_once`. A real systemd is not
  available in the test container, so the first real-server run of this
  repair is the VPS test.

## v0.1.2 additions (2026-12-09): Dokploy-style UI, project titles, your own databases
- Environment is one text box (KEY=value per line) with show/hide and one Save. Overview has Redeploy, Reload, Stop/Start. Git deploy: pick a repository, then a branch.
- Project name is free text (spaces, any language). The path name (Linux user, folder, units) is made automatically, e.g. "Al Hadi Shop" -> `alhadishop`, and can be edited. No hyphens in the path name on purpose: it keeps database names (`<site>_<suffix>`) unambiguous. Migration 0014.
- Databases page: create your own database (`sa_<name>`, not tied to a project), 127.0.0.1:3306, user exists for socket and TCP. Show password, connection URL, tables, export/import, new password, delete (dump first).
- Connect to a Node.js/Python/bot project: DATABASE_URL, DB_HOST, DB_PORT, DB_NAME, DB_USER, DB_PASSWORD go into its Environment; Disconnect removes them. One database per project; a connected database cannot be deleted. A new password updates the project. Migration 0015.
- Tests: db_api `standalone_databases_connect_to_projects`, e2e phase18.

## v0.1.3 (2026-12-09): PostgreSQL
- Services page: install PostgreSQL (apt, listens on 127.0.0.1 only, shared_buffers sized to the RAM, 50 connections). Migration 0016 adds `engine` to standalone databases.
- Databases page: choose MySQL/MariaDB or PostgreSQL when creating your own database. Same actions for both: password, connection URL, tables, export/import (a dump is taken first), delete, connect to a Node.js/Python/bot project (`postgresql://` URL, port 5432). A role can use only its own database; names are unique across both engines.
- Security fix found while testing: a MariaDB import ran the dump through `mariadb` as root, so a dump line like `\! command` ran as root. Imports and restores now use `--sandbox`. PostgreSQL imports run as the unprivileged `nobody` user over 127.0.0.1 with the role's own login (password in a file only `nobody` can read) and in one transaction, so a failed import changes nothing. psql has no sandbox switch: only import dumps you trust.
- Tests: db_api `postgres_databases_connect_to_projects` (real PostgreSQL), MariaDB shell-escape test, e2e phase19.

## v0.4.10 (2026-12-22): PostgreSQL dumps and versions, HTTPS race fix
- **PostgreSQL import takes custom-format dumps** (`pg_dump -Fc`, also gzipped). `pg_restore` turns the archive into SQL as `nobody`, without a database connection, and the SQL gets the same checks as before (`\!`, `\c`, `\copy` and the rest stay refused). From newer plain dumps the import leaves out `\restrict` / `\unrestrict`, `SET transaction_timeout = 0;` and `ALTER ... OWNER TO ...;`. A dump newer than the server's tools gets a message that says what to do.
- **PostgreSQL page, Import tools**: installs the PostgreSQL 18 client tools next to an older server, so dumps of PostgreSQL 17 and 18 can be read. The server is not changed.
- **Services page**: PostgreSQL can be installed in a chosen version (the system's own, or 17 / 18). Newer versions come from apt.postgresql.org, pinned so that only that version's packages can come from it; a repository that fails is removed again. One server version at a time.
- **HTTPS race fixed**: saving domains or limits of a container project while its certificate was being issued could write the Nginx site back without HTTPS (`ERR_SSL_UNRECOGNIZED_NAME_ALERT`). These changes now wait for each other.
- Tested on the Debian 13 demo VPS: PostgreSQL 18.7 installed through the agent, 127.0.0.1 only, pin checked with `apt-cache policy`; a PostgreSQL 18 dump imported as `-Fc`, gzipped `-Fc` and plain `.sql.gz` (500 rows, enum, extra schema, other owner); a dump with `\!` refused. In an Ubuntu 24.04 container with PostgreSQL 16 the client tools 18 were installed with the same source and pin: the running server kept its process and version.

## v0.4.9 (2026-12-20): Static site deploys, update badge, Settings redesign
- **Static sites can deploy from GitHub or a zip**, like the other project types. New Deploy tab on a static site: the same GitHub card (choose repository, branch and commit, press Deploy) and a zip upload. A deploy unpacks into `releases/<id>`, checks for an `index.html` (at the top, or in `dist/`, `build/`, `public/`, `docs/`, `_site/` or `out/`, so a repository that keeps its source at the top publishes only the built folder), then swaps `public/` in one step. The files that were live stay as a release and can be restored. A zip without an index.html, with a symlink or with `../` paths fails before anything changes. Agent module `static_deploy.rs` shares the folder swap with Laravel (`laravel_deploy::swap_live`). Tests: root-agent `static_deploy` (swap, rollback, build folder, refusals, permissions), web-api `static_github_and_zip_deploys`, e2e phase30.
- **Updates**: the panel checks GitHub for a new release by itself every 6 hours (was daily); Telegram still tells once per version. Home shows an "Update available" badge next to the panel version when a newer release exists; it opens Settings at the Panel updates card. The release address field is gone from that card (the official GitHub address is built in; the API to change it stays for tests).
- **Settings redesign**: four groups (Account, Panel address, Alerts and connections, Panel) with a section menu on the left on desktop, one header and footer style on every card, Segmented choices for theme and the HTTPS method. All settings and requests are unchanged.

## v0.4.8 (2026-12-19): Hermes in one container
- The Hermes agent template runs gateway and dashboard in ONE container (`hermes`, a small bash launcher; any process ending stops the container so Podman restarts it). Two containers broke the dashboard chat ("Gateway restarting or unavailable", relay dial_failed): the chat finds the gateway through its loopback port and lock files in one network/process namespace. Agents get the Large preset (2 GB) by default; compose export escapes `$` as `$$`; older two-container projects are stopped and replaced on the next Up. Live test on a Debian 13 demo VPS: relay ready, killing the gateway restarts the container.

## v0.4.7 (2026-12-19): Nod container template
- New one-click **Nod** compose template (Containers -> New container project -> Nod; github.com/n8n-io/nod, n8n's open-source personal AI agent, pinned release `nod-v0.11.1`). Nod requires PostgreSQL (it has no SQLite mode) and has no public server image, so the template supplies its own hardened `postgres:17-alpine` container and builds/runs the Nod server from the release source on first start as uid 1000, read-only with all capabilities dropped. A 2 GB RAM container project is suggested; the first start takes several minutes while it downloads and builds (health check allows up to 20 minutes), later starts reuse the built copy in the project's `app` folder.
- The database password and sign-in token are generated by the panel into `.env` (`NOD_POSTGRES_PASSWORD`, `NOD_AUTH_TOKEN`); the Vault key is left empty so Nod creates and keeps its own key in `./data/vault`. `NOD_PUBLIC_URL` follows the project's domain (`https://${NP_DOMAIN}`); set the domain before opening. Optional model keys (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`) can be filled in or models added in Nod.
- What is left out: Nod's official stack also runs browser and workspace "computer" containers through a Docker socket with added capabilities; the panel's sandbox forbids that, so those computer features are not included - the agent server and its PostgreSQL run.
- Added the Nod mark (`frontend/public/logos/nod.png`) next to the template. Tests: core `nod_runs_its_own_postgres_and_builds_from_the_pinned_tag` (own PostgreSQL 17, one published port, read-only/uid 1000/no capabilities, pinned tag, generated secrets, empty vault key, no Docker socket); e2e `phase20.spec.ts` picks the template and checks its compose, `.env` and logo. Not run on a live VPS during this change: the first-start build itself is not exercised locally.

## v0.4.6 (2026-12-15): logos, two database cards per row, Rust guide for AI agents
- The Rust project type shows the Rust logo; Fail2ban and ClamAV show their real logos on the Services page and the Server page; the MariaDB and PostgreSQL pages show their logo in the title; compose apps made from a template (Rakazo, Manifest, nanobot, TierGates) show the template logo in the project list when the project name is the template id.
- Databases page: the MariaDB and PostgreSQL cards sit side by side (two columns).
- AI agent guide (skill and MCP): Rust workflow and `rust` kind.

## v0.4.5 (2026-12-15): Rust projects (Laravel Rust) with a queue worker
- New project type `rust` (New Project -> Rust tab -> "Laravel Rust" card). It works like a Node/Python app: Nginx -> 127.0.0.1:PORT, systemd with two slots (zero-downtime deploys, rollback), Environment, Files, Cron, Logs, Domains, Database, Resources, Backups, Settings. The preset starts `./laravel-store serve --port {port}` with health check `/up`.
- Phase 1 is zip upload of a program built for Linux (plus public/, resources/, storage/). The agent checks the start program before anything runs: a Windows .exe, a macOS binary, the wrong CPU or a non-program file is refused in plain words, a missing program too; the file is made executable (zips made on Windows lose the flag). `SERVER_HOST=127.0.0.1` and `SERVER_PORT` are set by the unit and cannot be overridden in Environment. Nothing is installed on the server for Rust.
- Queue worker: optional `worker_cmd` (preset `./laravel-store queue:work`), its own service `np-<name>-worker` with the same sandbox and limits, restarted on every deploy and rollback so it never runs old code, restarted when the environment changes, started/stopped with the app buttons, included in logs, removed with the project or when the command is emptied. A worker problem is written to the deploy log but never fails a deploy. The command may not use `{port}`. Works for Node and Python apps too (the Settings field and the API accept it).
- Connecting a database to a Rust project writes `DATABASE_URL=mariadb://...` (Laravel Rust picks its SQL dialect from the scheme).
- Tests: core `rust_app_rules`, `rust_units`; agent `rust_app_runs_binary_with_queue_worker`, `rust_deploy_rejects_wrong_programs`, `program_header_checks`; API `rust_app_with_queue_worker_through_the_api` (shell tricks, `{port}` in the worker, path tricks, audit of the worker command); e2e `phase29.spec.ts`.
- Scheduler: optional `scheduler_cmd` (for example `./laravel-store schedule:work`), a second service `np-<name>-scheduler` handled exactly like the worker (deploy, rollback, env change, start/stop, logs, removal). Settings tab and New Project have a field for it.
- Build on the server (GitHub deploy): `build_cmd` `cargo install --path . --root . --locked` with start `./bin/<program> ...`. The panel installs Rust 1.100.1 (rustc, cargo, std only) from static.rust-lang.org into `/opt/nanopanel/runtimes/rust` on the first deploy, after checking its published SHA-256; refuses early when there is no C compiler or less than 2 GB of free RAM + swap (`NANOPANEL_MIN_BUILD_MB` lowers it); builds as the site user with CARGO_HOME in its home and the compiled files in `shared/cargo-target` (so later deploys are fast); then checks the built program (inside the release, not a link, a Linux program). Rust projects get build limits of 3 GB RAM, 2 cores and 60 minutes. Program paths like `./bin/app` are now allowed (no `..`, no absolute path). New Project has a switch "Build from source on the server".
- MCP: the `rust` kind, `worker_cmd`, `scheduler_cmd`, the guide section and the tools reference know Rust projects.
- `scripts/build-laravel-rust.sh <project folder>` builds a project for Linux in Ubuntu/WSL and packs the upload zip (program with the executable flag, public/, resources/, storage/ skeleton; no .env, .git, node_modules, target). Used on the owner's laravel-store: 6 min first build, 21.6 MB zip, ELF x86_64, `queue:work` and `list` verified with the real binary.
- Tests added: core path rules and scheduler; agent `rust_builds_on_the_server_with_worker_and_scheduler` (fake toolchain, cache env, worker + scheduler, failed build keeps the live release, a planted link to /bin/sh refused, a missing built program named), `rust_download_and_memory_rules`; API scheduler abuse cases; MCP tools reference regenerated; e2e switch and scheduler.
- Not done / not verified: the real Rust download and a real cargo build on a VPS (the sandbox uses a stand-in toolchain, because the sandbox has no route to static.rust-lang.org in tests); a build on a server with little memory.

## v0.4.4 (2026-12-15): MariaDB and PostgreSQL pages
### MariaDB
- The MariaDB card on the Databases and Services pages opens a page with live status and settings.
- Status: running, version, uptime, connections now / max / most at once, slow queries, buffer pool hit rate (red under 95%, "Warming up" just after a start), total data, and size and connections per database.
- Settings: max connections, buffer pool, max allowed packet, wait timeout; under Advanced the slow query log and its time, temporary table size, safe or faster disk writes, performance schema. Ranges are checked in the form, the panel and the agent. Save asks first, then writes `90-nanopanel.cnf` and applies it with SET GLOBAL, without a restart (performance schema waits for one). When a value is refused, the file and the live values go back.
- Restart MariaDB: when it does not start with the new file, the file it last started with comes back (`90-nanopanel.cnf.bak`) and MariaDB starts again.
- Connections per database (MAX_USER_CONNECTIONS): 10 for every new database, 2 to 50. Existing databases keep "no limit" until the owner presses "Apply to all databases".
- Warnings: more than 70% of RAM; max connections lower than databases x limit. Reset to recommended fills in the values for this server's RAM. bind-address, charset and the file path are shown but cannot be changed. The slow query log shows its last 50 lines.
- An update changes nothing on a running MariaDB: an older config file stays as it is until Save. A fresh install writes every setting (agent and `scripts/install.sh`, a test compares the keys).
- Every changed setting is one audit entry (old -> new).
- Tests: `crates/root-agent/tests/mariadb_settings.rs`, `mariadb_settings_*` in `db_api.rs`, e2e phase 27, all run against a real MariaDB 11.8 in a container, including a restart that fails and rolls back. `databases_end_to_end` was out of date (deleting a database also removes its dumps). Not checked yet: MariaDB 10.11 from Ubuntu under systemd, as on the VPS.

### PostgreSQL (the same page and the same save, rollback and audit code)
- The PostgreSQL card on the Databases and Services pages opens the page. It shows version, uptime, connections, idle in transaction, cache hit rate (red under 99%), autovacuum, the longest running query, and per database the size, connections / limit, dead rows and last autovacuum. A warning names databases autovacuum has not cleaned for a day although many dead rows wait.
- Stop query (pg_terminate_backend) only works for a database made in this panel, on a connection of that database's own user.
- Settings live only in `conf.d/90-nanopanel.conf`. ALTER SYSTEM is not used: its file would win over ours. Memory hints, timeouts and the slow query time apply with a reload; max connections and shared buffers show "Restart required" and a Restart now button. Turning the statement timeout off needs an extra yes.
- A file PostgreSQL refuses is put back before the reload; a restart that fails goes back to the file it last started with (`dbconf.rs`, shared with MariaDB).
- Connections per database (CONNECTION LIMIT): 10 for new databases (was 20), 2 to 50, "Apply to all databases" for the existing ones.
- Warnings: max connections x 10 MB over 40% of RAM, high work memory, max connections lower than databases x limit. listen_addresses, config file and data folder are read-only. Autovacuum cannot be turned off here.
- Imports switch the statement timeout off for their own session. Statements that set a password are kept out of the slow query logs of both servers.
- An update changes nothing on a running PostgreSQL until Save. A fresh install writes every setting, so it has a 30 s statement timeout.
- Tests: `crates/root-agent/tests/pg_settings.rs`, `postgres_settings_*` in `db_api.rs`, e2e phase 28, against a real PostgreSQL 16 in a container. Not checked yet: Ubuntu's PostgreSQL under systemd, as on the VPS.

## v0.4.3 (2026-12-15): nanobot, Manifest and TierGates templates
- Three ready-made compose apps in the container catalog, each with its own logo from its repository (MIT):
  - nanobot (github.com/HKUDS/nanobot): the official `nanobot-ai` package (web UI included) run by the official uv image, configured by `NANOBOT_*` variables; no database (files). Web UI password `NANOBOT_WEB_PASSWORD` is made by the panel.
  - Manifest (mnfst/llm-gateway) and TierGates (faisalahammad/tiergates, a Manifest fork): LLM gateways from their official compose, each with its own PostgreSQL 16 (neither supports SQLite). Sign-in follows the domain (`BETTER_AUTH_URL=${NP_URL}`); database password and keys made by the panel; telemetry and Autofix off.
- Every service runs as uid 1000, read-only, all capabilities dropped, with a health check. Tested for real under those settings in Podman: nanobot web UI 200 (about 180 MB), Manifest and TierGates health 200 and setup page 200 (about 330 MB + 15 MB PostgreSQL).
- Tests: core `llm_gateways_and_nanobot_run_as_their_own_user_read_only` (validator, user, read-only, only the web port published, secrets in .env, domain followed); Playwright phase20 opens the three templates and checks their logos.

## v0.4.2 (2026-12-15): honest container RAM, ClamAV and Fail2ban logos
- Container cards showed memory.current with the page cache in it, so idle Node apps looked far bigger than they are. They now leave out inactive_file, the same number Monitoring shows (`used_memory`, unit test).
- The Home and Server services lists show the real ClamAV logo (from the ClamAV repository) and a Fail2ban logo instead of a generic icon (e2e checks both).

## v0.4.1 (2026-12-14): Laravel images load, ClamAV on Home, container Files tab
- OpenLiteSpeed now follows symlinks when link and target have the same owner (allowSymbolLink 2, restrained 1), so Laravel's public/storage images no longer answer 403. The agent rewrites an OLS config from an older panel on start, so existing sites are fixed by the update.
- ClamAV on the Home Services tile (start/stop also covers freshclam, with the memory check).
- Files tab for container projects (same file manager, confined to the project's folder).

## v0.4.0 (2026-12-14): version bump, same code as v0.3.12
- No code changes since v0.3.12; the owner asked for a version bump after all tests passed. Full Rust suite in WSL: all passed, none failed.

## v0.3.12 (2026-12-14): ClamAV scans work on the real server
- Found on the VPS: every scan failed with "Not a regular file". The agent runs with PrivateTmp (its own mount namespace), and clamd's AppArmor profile refuses files passed from another namespace. clamdscan now runs through `systemd-run` in the normal namespace, at low CPU and disk priority (Nice=15, idle I/O) so sites stay fast. A scan counts as done when clamdscan prints its summary, even if a few files could not be read.
- Tested on the VPS: install, signatures (version 28211), clamd at about 960 MB, off frees it, on again, scans of real projects.

## v0.3.11 (2026-12-14): ClamAV antivirus, manual and automatic scans
- Services page, Security section: a ClamAV card. Install (apt: clamav, clamav-daemon, clamdscan; then the signatures with freshclam), an On/Off switch for the scanner (clamd) and signature updates (freshclam) together, and Uninstall (typed confirmation; removes the packages and signatures). Shows running or stopped, the signature date and version, and clamd's memory use.
- RAM: clamd keeps the signatures in memory, about 1 GB. Install and On say so first and show the free memory; the agent refuses to turn it on with less than 1100 MB free (Install then leaves it off and says why). clamd.conf gets `ConcurrentDatabaseReload no`, so signature updates do not need twice the memory for a moment. Off frees it all (the clamd socket unit goes off too, so nothing starts it again).
- Scans: "Scan a project now" on the card, and "Scan now" in every project's Settings (WordPress and the rest). `clamdscan --fdpass` scans the project's home folder in the background, one scan at a time; the result (clean, or the infected files with the signature names) shows on the cards and in the audit log (`server.clamav.scan`), and Telegram gets an alert when something is found.
- Automatic scans: an interval for every project on the Services card (off, 6 h, 12 h, a day, 3 days, a week), and a project can set its own or follow the server setting in its Settings. The panel checks every 10 minutes and scans what is due since its last scan (manual scans count). Nothing runs while ClamAV is off. Settings live in the settings table: no migration.
- Audit: `server.clamav` (install, on, off, auto), `site.clamav` (project schedule), `server.clamav.scan`, `server.uninstall`.
- API: `GET /api/server/clamav`, `POST /api/server/clamav/setup`, `/power`, `/scan`, `PUT /api/server/clamav/auto`, `GET/PUT /api/sites/{name}/clamav`; agent commands `ClamavStatus`, `SetupClamav`, `ClamavPower`, `ClamavScan`, and `Removable::Clamav`.
- Tests: core parsers (signature header, systemctl show, meminfo, clamd.conf, scan output), agent `install_on_off_and_status`, `not_turned_on_without_memory`, `scan_a_project` (bad names, EICAR test file), uninstall; web-api `clamav_install_power_scan_and_schedule` (schedule due/not due, project override); e2e phase26.

## v0.3.10 (2026-12-14): temporary domains for container projects
- New container project: "Use a free temporary domain" makes `<path name>.<server IPv4 with dashes>.sslip.io` (shown while typing); HTTPS is set up by itself in the background.
- Container Domain tab: "Get temporary domain" (one per project). Remove it by deleting its line and saving, like any domain.
- API `POST /api/containers/{name}/domains/temp`, `temp_domain` on create; MCP `container_add_temp_domain` and `container_create` `temp_domain`.
- The SSL helpers (DNS check, automatic certificate, certificate refresh) now find container projects too.

## v0.3.9 (2026-12-14): temporary domains, DNS check through Cloudflare
- Temporary domains (sslip.io). New Project has "My own domain" or "Temporary domain". A temporary one is `<path name>.<server IPv4 with dashes>.sslip.io`, works at once (sslip.io answers with the IP in the name, no DNS record) and gets HTTPS by itself in the background (`ssl.auto` in the audit log; `temp_domain_ssl = false` in config.toml turns that off). No www for it.
- Domains tab: "Get temporary domain" (one per project, also for projects made with their own domain), a Temporary badge, and every domain can be removed, the primary too (the next one becomes primary); only the last one stays. API `POST /api/sites/{name}/domains/temp`; MCP `add_temp_domain` and `create_project` `temp_domain`.
- DNS check behind a proxy. When a domain's addresses are not this server's (Cloudflare's orange cloud, or a wrong record), the panel makes a real test request: the agent writes a one-time random file (`WriteDnsProbe`, in the Let's Encrypt webroot, removed after ten minutes) and the panel fetches it through the domain. Only this server can answer with that token, so green means the domain really reaches here; a Cloudflare domain with a wrong origin stays red ("behind the Cloudflare proxy, but the test request did not reach this server"). Used by the DNS card, the SSL checks and the panel domain.
- HTTPS site configs serve the check file too (for Cloudflare "Always Use HTTPS"); the agent rewrites older HTTPS configs once at start.
- MCP page: the real Antigravity logo.

## v0.3.8 (2026-12-14): better MCP for AI agents, and the `nanopanel` skill
- New `skills/nanopanel/` Agent Skill: SKILL.md (concepts, rules, short recipes), references/workflows.md, references/troubleshooting.md, and references/tools.md, which is generated from the tool table; a test fails if it goes stale. Published as its own repo, github.com/realmjunaid/NanoPanel-Skill (GitLab mirror gitlab.com/realmjunaid/NanoPanel-Skill); install with `npx skills add realmjunaid/NanoPanel-Skill -g`. `scripts/sync-skill.sh` copies `skills/nanopanel` (the source) into a checkout of that repo.
- The MCP server serves the same text:
  - a longer `instructions` text at initialize, with the rules;
  - the `nanopanel_guide` tool (topics overview, workflows, troubleshooting, tools);
  - MCP resources `nanopanel://guide/*`;
  - MCP prompts `deploy_app`, `fix_site`, `new_wordpress`, `server_health`, `ai_agent`.
- `panel_overview`: one call shows the version, the key's scope, server load, software, every project and container project, GitHub and Podman.
- Deploys wait. `deploy_zip` and `git_deploy` wait up to `wait_secs` (default 50, under the 60-second tool timeout of some clients) and return ok, failed (with the last 40 lines of the build log and what to do next) or running. `deploy_status` can wait too.
- Errors say what to try next. For example, an unknown project name points to list_projects or list_containers.
- New tools:
  - read: `dns_check`, `resource_usage`, `get_limits`, `project_databases`, `database_tables`, `backups_overview`, `remote_backups`, `github_repos`, `github_branches`.
  - operate: `write_file` (5 MB), `file_op` (mkdir, create, rename, chmod, zip, unzip), `clear_cache`, `update_project_settings`, `make_primary_domain`, `set_limits` (merges with the current limits), `cron_job` (update, run), `database_password`, `connect_database`, `enable_redis`, `wordpress` (info, list_admins, core_update, plugin_update_all, search_replace with dry run by default), `wordpress_install`, `create_staging`, `clone_project`.
  - full: `delete_files`, `push_staging`, `restore_remote_backup`.
- Fixed wrong text: project names are 3-20 lowercase letters and digits (the tools said dashes were allowed). The start command text now explains `{port}` and that commands run without a shell.
- Tests:
  - mcp_api `guide_resources_prompts_and_overview`, `files_limits_and_dns_through_mcp`, `deploy_waits_and_reports_a_failure_with_the_log`;
  - unit tests for the new tools (path escapes, chmod, wordpress actions);
  - `guide_names_only_real_tools`: every tool named in the skill exists;
  - `tools_reference_is_up_to_date`.
- AI access page: "Connect an AI agent" now starts with Step 1, install the NanoPanel skill (GitHub link, GitLab mirror, the `npx skills add` command for the chosen agent and a `git clone` way), then Step 2, add the MCP server. Playwright phase21 checks the links and the command for each agent.

## v0.3.7 (2026-12-14): stuck deletes, Antigravity
- Deleting a project that is already gone from the server (an earlier delete finished there but its browser request was cut off) now removes it from the panel instead of failing with "site not found" forever. Found on the real VPS (a compose project that could not be deleted).
- Deletes (sites and container projects) finish on the server even when the browser leaves mid-delete, so the panel's record and the server stay in step.
- AI access (MCP): Antigravity setup (`~/.gemini/config/mcp_config.json`, `serverUrl` + Authorization header).
- Tests: containers_api deletes a project whose server copy is gone; Playwright phase21 checks the Antigravity snippet.

## v0.3.6 (2026-12-13): Clear cache & reload
- Laravel and WordPress projects have a "Clear cache & reload" card on the Overview tab, for a change that does not show up (a PHP file edited in Files, an update, a setting).
- Laravel: `php artisan optimize:clear`, then `optimize` again like a deploy (if that fails the caches stay cleared and the message says why), then a graceful OpenLiteSpeed reload so OPcache drops old code.
- WordPress: `wp cache flush` (Redis object cache too), `wp litespeed-purge all` when the LiteSpeed Cache plugin is active, then the same reload. Other sites keep running.
- Audit: `site.clear_cache`. Tests: `clear_cache_rebuilds_laravel_caches_and_reloads_php` (agent), `clear_cache_for_laravel_and_wordpress_only` (API: other kinds 400, unknown 404), Playwright phase23 presses the button.

## v0.3.5 (2026-12-13): Laravel deploys no longer break CSS and JS
- Found on the real VPS after a GitHub deploy: every file of the new release was 0600, so OpenLiteSpeed (web server group) answered 403 for `public/build` CSS and JS and the site showed without its design. The root agent runs with umask 0077, which cut the 0640 the deploy asked for. The hand-over step now sets group read on every file itself (executables get group execute), whatever the umask; `.env` is put back to 0600 right after.
- Test: `hand_over_makes_files_readable_for_the_web_server`.

## v0.3.4 (2026-12-13): Security page
- Everything security is on the sidebar Security page now. It opens with a checklist score (firewall, fail2ban, SSH keys only, SSH off port 22, rate limits, Cloudflare real IP, WAF). The Firewall and Fail2ban cards moved here from the Server page.
- Brute-force protection: failed tries, time window and ban length are settings; a never-ban list with "Add my IP"; optional week-long bans for repeat offenders (recidive); a banned-now list with Unban. New jails: `nanopanel-flood` (sites hammered past the rate limit) and `nanopanel-scan` (probes for `.env`, `.git`, `phpmyadmin` and so on), next to sshd (every SSH port), the panel and WordPress logins.
- Bans from web jails also go to an Nginx deny list (`geo $np_banned`), because a firewall ban cannot stop a visitor who comes through Cloudflare.
- Web protection for all sites: Cloudflare real visitor IP (the published ranges, `CF-Connecting-IP`), per-IP page rate limit with burst (images, CSS and JS do not count), a stricter limit on login POSTs (wp-login, xmlrpc, /login), and blocking attack tools by user agent (444). Over the limit is `429`.
- SSH: change the port with an automatic safety net. Both ports listen until you confirm from the panel; without a confirmation in 10 minutes the old port comes back on its own. Turn password login off (refused until root has a key), add and remove root's SSH keys (public keys only, checked; the last key cannot go while passwords are off). Settings live in `/etc/ssh/sshd_config.d/00-nanopanel.conf`, checked with `sshd -t` before restart; Ubuntu 24.04's `ssh.socket` is handled.
- WAF per site: ModSecurity with the OWASP Core Rule Set, Off / Watch (log only) / Block. WordPress sites get the CRS WordPress exclusions. Installed on first use.
- Telegram alerts: SSH logins (on by default), bans (grouped, off by default), and the port rollback notice.
- Every change is in the audit log (`security.*`), with a Security filter.
- Site configs from before this version get the security include on agent start (`upgrade_sites`; one `nginx -t`, everything put back on failure).
- Live test on the real VPS (sites behind Cloudflare): the 4 site configs upgraded with `nginx -t` passing and the sites still answering. SSH moved to 2222 alongside 22, a login on 2222 worked, then cancel put SSH back on 22 alone. All 6 jails running. Ban and unban reached the Nginx ban list. Rate limit gave 429, sqlmap got 444. WAF Watch let an SQL injection through and logged it, Block answered 403, a normal page answered 200. A throwaway site was used for the WAF and removed afterwards.
- Fixed during the live test: Ubuntu 24.04 sets fail2ban's default backend to systemd, so the file jails (WordPress, flood, scan, recidive) watched nothing; they now say `backend = auto` (the WordPress jail had this bug before). Cloudflare's ranges are always on the never-ban list, so a site without "real visitor IP" cannot ban Cloudflare and block every visitor behind it. The WAF engine line has to be in the rules file: a per-site `SecRuleEngine On` did not override it, so Block only logged; there are now four rules files (Watch/Block, plain/WordPress). Watch mode logs requests that reach the block score (the audit log otherwise only keeps 4xx/5xx).
- Left on the VPS: Cloudflare real IP on, attack-tool blocking on, rate limits off, brute-force protection with the defaults, SSH unchanged (port 22, password login on).
- Tests: core unit tests for every renderer and parser (jails, Nginx shield, sshd config, `sshd -t` output, public keys, WAF), root-agent tests (web shield rollback on a bad Nginx test, fail2ban ban CLI, port confirm and timeout rollback, keys-only needs a key), web-api `security_page_routes`, Playwright `phase23` (security page end to end) and `phase11` updated.
## v0.3.3 (2026-12-13): saving a Laravel .env takes effect right away
- After a deploy (or `artisan optimize`) Laravel reads its settings from `bootstrap/cache/config.php`, so a changed `.env` had no effect. Saving `app/.env` in the panel (Environment tab or the file editor) now runs `artisan config:cache` as the site user when a cache exists; if the new .env does not load, the cache is cleared so Laravel reads the file directly, and the save message says why. No cache: nothing runs. The editor shows the agent's message.
- Found on the owner VPS: the first Laravel site's `.env` had `APP_NAME` with spaces and no quotes, so Laravel could not read it at all (500 on every page).
- Tests: `saving_the_env_refreshes_a_cached_laravel_config`; Playwright `phase23` saves the .env with a cached config.

## v0.3.2 (2026-12-13): Laravel deploys from GitHub or a zip; the panel's .env is kept
- Laravel sites get a Deploy tab, like Node.js and Python apps: connect a GitHub repo and branch (private repos through the GitHub connection in Settings) or upload a .zip. Uploading single files in the Files tab still works.
- Steps: Unpack (into `releases/<id>`, next to the live `app/`), Runtime (the site's lsphp; Composer 2.11.4 is downloaded once and checked against its SHA-256), Install (`composer install --no-dev --optimize-autoloader` as the site user), Backup (the MariaDB database named in `.env` is dumped to Backups first; only panel databases are accepted), Migrate (`artisan migrate --force`), Switch (live `storage/` moves to the new code, `app` becomes `releases/<old id>`, the new tree becomes `app`), Optimize (`artisan optimize`, OpenLiteSpeed reload). If any step before Switch fails, the live site is untouched and the half-built folder is removed.
- The live `app/.env` always wins over a `.env` in the code. `public/storage` is a relative link to `storage/app/public`. The code that was there before the first deploy is kept as a release ("Code before the first deploy") and can be restored. The last 5 good releases are kept. Restore changes only the code; `.env`, `storage/` and the database stay.
- File manager: unzipping code no longer overwrites a `.env` that is already there (set in the panel before the upload). A `.env` that does not exist yet is unpacked as before.
- Tests: `laravel_deploy_keeps_env_and_storage_and_rolls_back`, `laravel_deploy_refusals_leave_the_live_site_alone` (no .env, not Laravel, foreign or injected DB names, symlinked .env), `deploys_are_refused_for_static_and_wordpress_sites`, `db_plan_accepts_only_panel_databases`, `read_plain_refuses_symlinks`, API `laravel_github_and_zip_deploys`, file manager `.env` case, Playwright `phase23` (zip deploy, steps, .env kept, refusal, restore). Needs the real VPS: a real `composer install` and `migrate` with lsphp 8.3 and MariaDB.

## v0.3.1 (2026-12-13): Home bandwidth tile colour
- The "Bandwidth this month" tile on Home was grey: it is a link to Monitoring, and the white tile background was set on the link's child instead of the cell. Now white like the other tiles, light grey on hover, focus ring for the keyboard.

## v0.3.0 (2026-12-13): bandwidth, folder cards, theme colours, MCP tested live
- Bandwidth. Home: the Load tile became "Bandwidth this month" (used, quota bar if set, reset date). Monitoring: a bandwidth card next to the Load chart (month total, in/out, today, daily bars, port speed when the network card reports it) and "Bandwidth by project this month". Every project's Resources tab (sites, apps, bots, container projects) has a Bandwidth card with daily bars and a monthly limit (No limit, 10 GB to 5 TB, or custom), alerts at 80% and 100% on Telegram, and optionally pause when reached: the website answers with a 509 "Bandwidth limit reached" page, a bot or container project stops, until the next billing month or until the limit is raised (checked every sample).
- The server's own quota: VPS providers do not expose it to the server (this VPS's virtio card reports no speed either), so the owner enters it (TB per month and the reset day) on Monitoring; without it the panel shows usage only.
- How it is counted: the server = all network cards except loopback (/proc/net/dev deltas each sample, summed per UTC day in `traffic_daily`). A project = bytes Nginx sent to visitors (access log) + bytes its Linux user sent off the server, counted by a new nftables table `inet nanopanel_traffic` (one counter per project uid on the output hook, loopback skipped, counts only, never blocks; reloaded when projects change or after a reboot; a smaller counter is taken as a restart). Rootless container helpers run as the project user, so container traffic is counted the same way.
- Migration `0020_traffic.sql` (new tables `traffic_daily`, `traffic_limits`; settings keys `bandwidth_quota_gb`, `bandwidth_reset_day`). Days older than 400 days go. Deleting a project deletes its rows. Agent command `TrafficPause`; pause state is a marker file next to the project state, removed with the project.
- API: `GET /api/traffic`, `PUT /api/settings/bandwidth`, `GET/PUT /api/sites/{name}/bandwidth`, `GET/PUT /api/containers/{name}/bandwidth`; all audited. MCP tools `bandwidth` and `set_bandwidth_limit`.
- Projects page: folders are cards (name, menu with New project here / Edit / Delete, created date, project count); a card opens the folder (`/projects?folder=Name`) with its projects and container projects; projects in folders no longer show on the main list.
- MCP checked with the official MCP Inspector against the real VPS: initialize, tools/list, every read tool, create a Node.js app, set env, deploy a zip, deploy status, the site answered with the env value, app and site logs, files, cron add/list/delete, restart, backup, an Uptime Kuma compose project created, started (127.0.0.1 only, HTTP 302), logs, restart, then everything deleted through MCP with nothing left on the server (user, home, nginx, state, logs, backups). Path traversal and wrong confirm words refused; a read key sees only read tools and the server refuses the rest even when called directly; a bad key gets 401. Audit shows `ai:<key>` for every step. Fixes from it: new tools `site_log`, `list_files`, `read_file`, `list_cron`, `create_cron`, `delete_cron`; file tools say apps keep code in `releases/<id>/`; container log lines at least 10; scope message names Settings > Manage AI keys.
- `nanopanel ai-key create|list|revoke` for making AI keys over SSH (same checks and audit as the page).
- Settings > Appearance: theme colour (Blue, Violet, Indigo, Teal, Green, Orange, Rose, Pink, Graphite), each with a light and a dark shade; kept in the browser like light/dark. Test: e2e phase22.
- Rakazo stays on PostgreSQL: its docs support only Postgres (row-level security, two logins, Graphile Worker job queue), so SQLite is not possible.
- Real logos: Claude, Cursor, OpenAI (Codex), OpenCode and Hermes next to their names on the AI access page; the official OpenLiteSpeed mark on Home, Server and Services.

## v0.3.0 notes: MCP (AI agents manage the panel)
- MCP server built into the panel at `/mcp` on the panel port (Streamable HTTP, JSON responses, no server sessions; protocol 2025-03-26 to 2025-11-25, plus `server/discover`). No new dependencies.
- AI access keys (Settings -> AI access, page `/ai-access`): name, scope, optional expiry (30/90/365 days or never), created and last-used times, revoke. A key (`npk_` + 40 hex) is shown once; only its SHA-256 is stored. Sent as `Authorization: Bearer`. 120 calls per key per minute; 20 bad keys from one IP block it for 15 minutes. AI keys cannot create or revoke keys.
- Scopes: `read` (list/get, logs, metrics, status; no secrets), `operate` (create, deploy, restart, env, containers up/down/update, SSL, backups, databases), `full` (adds delete, restore, remove domain, service start/stop, firewall). Delete tools need `full` and a `confirm` that repeats the name, the same check as the UI. Default chosen because the owner did not answer whether AI may delete.
- 58 tools at first (66 now). Each one calls the panel's own REST route in-process (same handler, validation, root-agent typed command), as the key: the audit log shows `ai:<key name>` for the route's entry and an `mcp.<tool>` entry for every call, refused ones too. Path arguments are whitelisted (letters, digits, `.-_`); bodies carry only known fields. A second check in `AuthUser` refuses non-GET for `read` keys and DELETE for `operate` keys.
- Zip deploys: `deploy_zip` takes a base64 zip up to 25 MB; bigger projects use `git_connect` + `git_deploy`. `set_env` merges (set/unset) instead of replacing.
- Setup snippets for Claude Code, Cursor, Codex, OpenCode, Hermes Agent and any MCP client, and a warning to keep the panel port private (Tailscale or IP allowlist).
- Migration `0019_ai_keys.sql` (new table only).
- Tests: `tests/mcp_api.rs` (keys shown once and hashed, bad/revoked/expired keys, per-key and per-IP limits, protocol errors, Origin check, scopes and refused destructive calls, confirm word, injection in names/paths/commands/compose, env merge, audit entries), unit tests in `ai_keys.rs` and `mcp/tools.rs`, Playwright `e2e/phase21.spec.ts`.

## v0.3.0 notes: dialog fix, README
- Dialogs (confirmations, restarts) cover the whole window again and sit in its middle. The page's entry animation kept a transform after it ended, which made the dialog's fixed layer relative to the page area; dialogs now render on `<body>` and the animation keeps nothing afterwards. Test: `a dialog covers the whole window, even far down a page`.
- Containers page: the Podman version shows as a plain number ("Podman 4.9.3 is ready"), and the empty page names Rakazo.
- New README: 5-step quick start, features (containers and AI agents included), fresh screenshots (machine name and address replaced by example values), AGPL-3.0 license section.

## v0.2.10 (2026-12-13): newest template versions, Rakazo, full delete
- Templates follow the newest release: n8n, Hermes, OpenClaw, WordPress and Gitea use `latest`; Uptime Kuma uses `2` (its docs' tag, `latest` still points at 1.x); MariaDB uses `lts` with `MARIADB_AUTO_UPGRADE`; Rakazo's Postgres stays on `16` like its official compose (a new Postgres major needs a dump and restore).
- Compose files rebuilt from each app's official setup docs: n8n webhook URL, `/files` folder and production mode; OpenClaw gateway command, state folders, no self-update, no telemetry; WordPress with a MariaDB health check; Gitea from docker.gitea.com (rootless) with ROOT_URL following the domain.
- New template: Rakazo (AI agents with their own computers), from its official published-images compose: Postgres, migrate, api, worker, web; only web is published on 127.0.0.1. Its "supervisor" needs the Docker host socket, which the panel refuses (it equals control of the server), so the owner chose: bot computers run at a cloud provider (`SANDBOX_PROVIDER` e2b or daytona, key in .env). Generated secrets are 32 random bytes each, all different.
- Compose `depends_on` conditions now work on Podman 4.9 (Ubuntu 24.04): `service_completed_successfully` makes that service a one-shot run, so the next starts only after it finished (migrations); `service_healthy` adds `podman wait --condition=healthy` so the start counts only once healthy. Unknown conditions are refused.
- `${NP_DOMAIN}` and `${NP_URL}` in a compose file are filled in by the panel (main domain or `localhost`, http/https) and follow later domain and HTTPS changes. Container project uploads go up to 512 MB.
- Real logos on templates and project icons: Simple Icons marks (n8n, Uptime Kuma, Gitea, WordPress) inline; Hermes and OpenClaw from their repositories (MIT); Rakazo's mark from its repository (Apache-2.0), in `frontend/public/logos/`.
- Owner's decision: deleting a site, container project or database leaves nothing on the server: no backup first, and its backups, database dumps, Nginx logs, certificate, Linux user and files are removed. Copies already in off-server backup storage stay there. (This replaces AGENTS.md rule 9's "backup first" for deletes.)
- Tests: `rakazo_follows_the_domain_and_never_gets_the_docker_socket`, `waits_for_a_finished_migration_and_a_healthy_database`, depends_on conditions in the validator, delete tests now check nothing is left. The live compose test now uses the panel's own templates and requires every part to keep running for 45 s without restarts. `python_bot_runs_in_venv` still needs python3-venv, which the WSL box could not download (Ubuntu archive unreachable).

## v0.2.9 (2026-12-12): Containers page, templates as editable compose, domain later
- Sidebar: a Containers page (runtime status, every container project, New container project). After deleting a project the panel returns there.
- New container project: "Start from" your own compose, a ready-made compose app (Uptime Kuma, WordPress with MariaDB, Gitea) or an AI agent. A compose template opens in the editor with a free 127.0.0.1 port and generated passwords filled in; it can be edited and is checked by the same validator before it runs. An AI agent keeps its hardened form; "Show compose" shows the compose it runs with (secrets as `${NAME}`, values in .env), and "Edit compose and deploy" turns it into an editable compose app (the hardening stays as visible lines; the page says that removing them is up to the owner and that the extra panel password is not added).
- Domain is optional when creating a container project; the project page says "no domain yet" with an "Add a domain" link, HTTPS is disabled until there is a domain, and domains can be removed again while HTTPS is off. No Nginx site exists without a domain.
- A compose service with a numeric non-root `user:` gets its writable folders handed to that user inside the project's own id range (Podman `U`). This fixes apps that run as their own user: Gitea rootless now runs live (HTTP 200); it was a known limit before.
- API: `GET /api/containers/catalog`, `GET /api/containers/catalog/{id}?domain=` (compose, env, port). Core: `container::export` (compose templates, agents written as compose; unit tests that each passes the validator and agents keep read-only, no capabilities, own user, secrets only as placeholders).
- Tests: core 78; web-api containers_api 7 (new: template compose, deploy without domain, no Nginx site, HTTPS refused without domain, domain added and removed later); root agent 46 + container_projects 5; Playwright phase1 + phase20 4 passed (new spec: sidebar page, Hermes compose view and edit, Uptime Kuma template edited and refused with network_mode, deployed without domain, domain added later); live: escape suite 31/31, Gitea rootless HTTP 200.

## v0.2.8 (2026-12-12): Compose apps and AI agents (containers)
Released at the owner's request on 2026-12-12, before the escape suite was run on the test VPS; the owner will update the VPS panel and check it there. Originally the plan was: the version is not bumped until the owner runs the escape suite
(`sudo ./scripts/escape-test.sh`) on the test VPS and says OK. Any failure
blocks the release. Decisions are recorded here because docs/PLAN.md is
read-only for now.

Decisions
- Rootless Podman behind the `ContainerRuntime` trait, installed only when the owner presses Install (New project > Containers). The root Podman socket stays masked. On Ubuntu 24.04 an AppArmor profile allows user namespaces for podman only; the global restriction stays on.
- One project = one Linux user `np_<name>` (no shell, no sudo, home 700) with its own subuid/subgid range, linger, its own Podman network and data folder (`home/data`). The containers run under that user's systemd, from Quadlet units in root-owned `/etc/containers/systemd/users/<uid>/`, so the user cannot change limits or definitions. Limits apply per container (memory = memory+swap, CPU quota, pids, nofile) and to the user's slice.
- web-api never runs Podman: typed agent commands only (ApplyContainer, ContainerControl, ContainerStatus, ContainerLogs, runtime status/install). Container projects live in their own `containers` table (an older panel after a rollback would fail on an unknown site kind), and names and domains are unique across sites and containers.
- Ports: the domain's port and every published port bind to 127.0.0.1 only; Nginx proxies the domain; HTTPS uses the existing certificate flow.
- Compose validator, fail closed, plain reasons: no privileged, host network/pid/ipc/userns, cap_add, devices, seccomp/apparmor unconfined, docker/podman sockets, host paths, `..`, public or reserved ports; YAML bombs and `${VAR}` tricks are caught after substitution.
- AI agents (n8n 3.5.6, Hermes Agent v1.0.1, OpenClaw 2026.12.8) come from fixed templates plus an allowlist of fields (timezone, secrets); no YAML. Every agent container: NoNewPrivileges, all capabilities dropped, read-only root with tmpfs /tmp and /run, pids/memory/CPU/nofile limits, no swap, volumes nosuid,nodev, image user mapped to the project user. Secrets are encrypted in the panel database and never sent back to the browser (only "saved"). Dashboards only behind Nginx with a password (htpasswd, SHA-512 crypt); n8n's webhook and form paths stay open. Hermes keeps its terminal backend local; it starts as its own user (10000) behind Podman's init, because the image's s6 supervisor needs root powers the hardened container does not have. OpenClaw runs with `--allow-unconfigured` and its own sandbox off; its workspace is a separate mount. SQLite and files only.
- Firewall (nftables table `inet nanopanel_containers`, by project uid): containers reach the internet, but not the server's own addresses, 127/8, private ranges, link-local or 169.254.169.254. One narrow exception: DNS (port 53) to the nameservers in /etc/resolv.conf, because the project user's own `podman pull` must resolve names. The firewall is loaded at boot and before a project starts; if it cannot be applied the project is stopped (fail closed).
- Backups: the existing backup system (local, age-encrypted off-server copies, schedules, restore tests). A running project is stopped for a moment while its data folder is copied, so SQLite and other databases are consistent. Downloaded images and env files are left out (images are kept on a restore; env files are written again from the panel's encrypted copy).
- Update button: backup, download new images, restart, check that every service is active (and healthy) and the domain's port answers twice in a row; otherwise the previous images are tagged back and the backup is restored.
- Monitoring: container projects are sampled with the other projects (the user's app.slice) and stored under their negative id. Telegram alerts: crashed/down/back up, out-of-memory kills, CPU held back by the limit more than half the time, certificate expiry.
- Resource presets: Compose apps start on Medium (1 GB); AI agents on Large (2 GB), because n8n used 940 MB and OpenClaw about 1 GB while starting.

What was tested (WSL Ubuntu 24.04 dev box with systemd; no AppArmor there)
- Unit/integration: core (compose validator, templates, Quadlet rendering), root agent with a fake host (`container_projects`: files, permissions, firewall, Nginx, htpasswd, Up/Down/Restart/Update, pause during backup, restore), web-api (`containers_api`: malicious compose files, agents without YAML, secrets never returned, login, full flow with backups and monitoring).
- Live with real rootless Podman (`containers_live`, `NANOPANEL_PODMAN_TESTS=1`, as root): limits (OOM and fork bomb stay inside), each agent template starts hardened and answers HTTP on 127.0.0.1 only, the escape suite.
- Playwright `phase20.spec.ts`: Containers tab, Podman install, malicious compose refused with reasons, Compose app create/Down/Restart/Up, logs, compose editor rejects cap_add, limits, backup and restore, n8n agent with masked secrets, Projects list, delete.

Results so far (WSL test box, 2026-12-12)
- Escape suite: 31 of 31 checks "contained" (panel refuses 10 dangerous compose files; container root is the project user; no capabilities, read-only root, no new privileges; host files, other homes, other projects' data, host processes and disks not visible; mount, unshare, mknod fail; 30 server/private/metadata addresses unreachable, including a listener on all addresses standing in for the panel port; another project not reachable by name; fork bomb, memory bomb and CPU burn stay inside their limits and the other project keeps answering).
- Agents live: n8n (HTTP 200, about 940 MB while starting), OpenClaw (HTTP 200, about 1 GB), Hermes (gateway and dashboard running, dashboard answers with a redirect to its own sign-in; the dashboard used close to 2 GB including page cache).
- Automated: core 75, root agent container tests 5, web-api containers_api 6, Playwright phase1 + phase20; whole workspace 248 passed, 1 known failure on this box (`python_bot_runs_in_venv`: no python3-venv).
- Real compose apps (live): Uptime Kuma 1.23.16 answers; WordPress 6.7 + MariaDB 11.4 answers (install page, HTTP 200). Gitea 1.22.6 did not start at first (fixed later, see the Unreleased section): both its images run the program as their own user inside the container (rootless image from the start, normal image after switching from root to `git`), and that user cannot read or write a data folder owned by the container's root. Apps that switch to another user inside the container have this limit until the panel can hand a volume to a chosen container user. Images that run as root inside the container (which maps to the project user on the host) work.
- Fixed after the first apps run: deleting a project and creating the next one right away gave the new project the old Linux user id, and logind's late stop of the old user took the new project's containers down. Deleting now ends the old user's session and waits until logind has let go.
- Compatibility note: a shell-like command as PID 1 (`sleep infinity`, `sh -c ...`) does not reap finished processes; they pile up as zombies against the process limit. Add `init: true` to such services.
- Seen once under heavy load: `web-api --test sites_api` aborted with an impossible memory allocation in a parallel run; three later runs passed. To look into.

Must be checked on the test VPS
- `sudo ./scripts/escape-test.sh` (also run by `smoke.sh`): every line must say "contained".
- AppArmor user-namespace profile for podman on a real Ubuntu 24.04 kernel (WSL has no AppArmor).
- Real HTTPS for a container domain; the three agents behind Nginx with the dashboard password; a real off-server backup and restore test of an agent.

Known limits
- Restoring a Compose app on another server gives files of non-root container users to the project user; such apps may need their data folder ownership fixed after the move.
- Update and other long actions run in the background; their result is in the audit log (and Telegram when they fail).
- Released as v0.2.8 at the owner's request; the escape suite on the test VPS is still to be run.

## v0.2.7 (2026-12-11): new look for the whole panel
- Restrained light and dark design with soft per-service colours: tinted logo tiles (WordPress blue, Laravel red, Node green...), coloured type tags, metric colours shared by Home and Monitoring charts (CPU blue, memory violet, disk teal, load/bandwidth orange, 5xx red), blue primary buttons. Design tokens in `index.css`, colours in `lib/brand.ts`. Spec: docs/superpowers/specs/2026-12-10-ui-redesign-design.md.
- New: top bar with breadcrumb and a status pill ("All systems normal" / "Attention needed", links to Services; a dot on phones); Ctrl K / ⌘K search for projects, pages and actions (also a Search button in the sidebar and phone header).
- Home: one KPI strip and service tiles. Projects: a table on wide screens, cards on phones. Project: tinted header and tabs. Segmented switches for type, storage and range pickers.
- Small CSS-only animations (page enter, staggered lists, dialogs, toasts, meters); all off when the OS asks for reduced motion. Page changes use view transitions; a transition the browser cancels on resize is ignored instead of logged as an error.
- Monitoring and the Resources tab load on demand: main JS 645 KB → 641 KB.
- e2e: `ui.spec.ts` (palette by keyboard and on a phone, selection stays in view, status pill, reduced motion leaves nothing hidden). All page texts and button names stayed, so earlier specs are unchanged except phase17's header text, kept as before.

## v0.2.6 (2026-12-10): delete old deploys by hand
- Deploy tab > Releases: a delete button next to every release that is not live or deploying (asks to type the project name). Removes that release folder and its deploy log from the server for good; data/, .env and the database are not touched. The live release is refused, and so is a delete while a deploy runs (it holds the per-app deploy lock).
- "Roll back" is now called "Restore" (same action).
- Agent `DeleteRelease`, `DELETE /api/sites/{name}/releases/{release}`, audit `app.release.delete`. Tests in `node_deploy_switch_rollback_env_remove` (live refused, old good and failed deleted, deleted cannot be restored, bad id refused, live app keeps answering).

## v0.2.5 (2026-12-10): Node.js bots
- New Project > Node.js > "Node.js bot" (discord.js, Telegraf, grammY...): runs as a service like the Python bot, no domain, no port, Node.js version picked like a Node app (downloaded on first deploy if missing). Telegram/Discord label as for Python bots.
- Still kind `bot`: a bot whose app has a Node version runs on Node.js, otherwise Python (the agent already chose the runtime from `app.node`). Only the validation changed (Python web apps still may not set a Node version). Labels: "Node.js bot" / "Python bot"; icon shows the Node or Python logo.
- Tests: `node_bot_runs_without_a_port` (real deploy, logs), `node_bot_through_the_api`, validation unit test.

## v0.2.4 (2026-12-10): bots are labelled Telegram or Discord
- New Python bot: pick "Bot for" Telegram or Discord. The project icon carries that platform's logo, and lists and headers say "Telegram bot" / "Discord bot". Existing bots can be changed under Settings > Bot platform (bots made before this show plain "Python bot" until chosen).
- A label only (`sites.bot_platform`, migration 0017; `PUT /api/sites/{name}/bot-platform`); nothing on the server changes.
- Test: `bot_platform_is_set_at_create_and_changeable`; e2e phase4 picks Discord.

## v0.2.3 (2026-12-10): config files other services read were root-only
- Found on the real VPS: PostgreSQL would not start ("could not open configuration file .../conf.d/90-nanopanel.conf: Permission denied") and Redis failed after Set up. The agent runs with UMask=0077, and both of its file writers asked for the mode only when creating the file, so 0644/0640 became 0600 root. Files read by postgres, redis, mysql or PHP as the site user (Laravel helper) could not be read.
- Both writers now set the exact mode with fchmod after creating the file. On agent start, managed config files (PostgreSQL, MariaDB, Redis, Laravel helper, fail2ban, sysctl, journald, apt, logrotate) get back the read bits they were meant to have, and PostgreSQL, Redis and MariaDB are (re)started when one of theirs was repaired.
- A failed start/restart on the Server or Services page now shows the reason from the unit's journal; PostgreSQL shows its own LOG/FATAL line from the last attempt.
- Tests: `config_files_keep_their_mode_under_umask_0077` (own process, umask 0077), `agent_start_repairs_unreadable_configs_and_starts_postgresql`, `failure_reason_names_the_cause`, `a_failed_restart_says_why`.

## v0.2.2 (2026-12-10): PostgreSQL start/status, Node.js runtime, dropdowns
- PostgreSQL: on Ubuntu `postgresql.service` only groups the real clusters (`postgresql@16-main.service`) and says "active" even when they are down. Found on the real VPS: the Server page showed "active", the Services page "Not running", Start did nothing and databases could not be created. Start, Stop, Restart and the install now act on the clusters and wait until PostgreSQL answers; if it does not, the error shows the last lines of its log. The Server page shows the clusters' state.
- Node.js runtimes were unpacked into a folder the agent creates as root-only (its UMask is 0077), so app users could not run node. The folder is now 0755, and an existing one is repaired on the next deploy or install.
- Databases page: a server that is installed but stopped says "start it on the Services page", not "install it". Services page: Redis that is installed but not set up shows "Installed" with a Set up button (was "Not installed"). Server page: OpenLiteSpeed and Fail2ban have icons.
- Dropdowns: one design everywhere (rounded field, chevron, focus ring). Chrome/Edge 135+ also draw the open list with it: rounded card, shadow, hover, ✓ on the chosen item, greyed disabled items. Still a native <select> underneath.
- Tests: `postgresql_start_means_the_database_answers`, `node_runtime_is_readable_by_app_users`, updated `start_stop_only_for_optional_services`. Checked the open dropdown in Chrome 156.

## v0.2.1 (2026-12-10): new PHP sites answered 404
- Found on the real VPS: a new WordPress site had DNS, HTTPS and files, but OpenLiteSpeed answered 404. Cause: the agent runs with a private /tmp, so `lswsctrl` could not see OpenLiteSpeed's pid file (/tmp/lshttpd), thought it was down and started a second copy, which died on "address already in use" (port 7080). The old copy kept serving the config it booted with, so no site added since boot worked, and the WebAdmin lockdown (7080 on 127.0.0.1) was never applied either: port 7080 was open to the internet.
- The agent now reloads OpenLiteSpeed through systemd (`systemctl reload lshttpd.service`, full `restart` when the reload fails or a public 8088/7080 listener is left over) and never runs lswsctrl itself.
- On agent start (after this update) it repairs a server in that state: when OpenLiteSpeed listens publicly on 8088 or 7080, or started before its config last changed, the config is rewritten and OpenLiteSpeed is fully restarted once.
- Tests: `ols_is_never_restarted_with_lswsctrl`, `agent_start_restarts_ols_running_an_old_config`, updated `agent_start_repairs_a_public_ols_listener_once` (now also 7080) and `ols_gets_a_full_restart_when_the_old_public_listener_survives`.

## v0.2.0 (2026-12-10): start/stop and uninstall on the Services page
- OpenLiteSpeed, PostgreSQL, Redis and Fail2ban have an on/off switch. Off is `systemctl disable --now` (stays off after a reboot), on is `enable --now`. Stopping asks first and says what goes offline. Nginx, MariaDB and the panel have no switch, and the agent refuses to stop them.
- Uninstall for OpenLiteSpeed (with every PHP version and LiteSpeed's apt repository), each PHP version, each Node.js version, Python's venv and pip (never python3 itself, Ubuntu needs it), PostgreSQL, Redis and Fail2ban. The owner types the name to confirm after a warning. It is refused while anything uses it: WordPress/Laravel projects for OpenLiteSpeed, projects on that PHP or Node version, Python apps and bots, PostgreSQL databases in the panel, projects with Redis on. PostgreSQL is removed only after a full `pg_dumpall` backup succeeds (kept in the backups folder under `postgresql/`). Every uninstall is audit-logged and sent to Telegram.
- Settings → Update: no password any more; a confirmation dialog starts the update (and the rollback).
- Tests: `start_stop_only_for_optional_services`, `uninstall_removes_only_what_was_asked`, `postgresql_is_not_removed_without_a_backup`, `uninstall_blocked_while_in_use`, updated `update_flow` and the phase 13 e2e. Needs the real VPS: real apt purge and pg_dumpall.

## v0.1.9 (2026-12-10): PHP sites reach OpenLiteSpeed; port 8088 closed
- Found on the real VPS: a WordPress site showed the OpenLiteSpeed "Congratulations" Example page, and port 8088 answered from the internet. The config file was right (stock `Default *:8088` listener and Example vhost removed, `NanoPanel` listener on 127.0.0.1:8088), but `lswsctrl restart` is graceful and keeps the sockets OpenLiteSpeed already has: the old public 0.0.0.0:8088 socket survived, the 127.0.0.1 listener never bound, and Nginx reached the Example site through the old socket.
- After every OpenLiteSpeed restart the agent reads /proc/net/tcp(6). If anything still listens on 8088 on a non-loopback address it stops OpenLiteSpeed fully, waits for the port, starts it, and checks again; if the port is still public the change fails with a clear message instead of reporting success. The OpenLiteSpeed install does the same.
- On start, the agent repairs servers set up before this version once (rewrites the managed section, full restart), in the background.
- Nginx: a default HTTPS server with `ssl_reject_handshake on`, so a host name no project owns no longer lands on another project's site. The panel domain shows a short note on plain HTTP until HTTPS is on, instead of a bare 404.
- Tests: `ols_gets_a_full_restart_when_the_old_public_listener_survives`, `agent_start_repairs_a_public_ols_listener_once`, `proc_net_listeners`, `unknown_hosts_get_no_https_answer`; the real `nginx -t` test covers the new default server. `php_needs_ols_and_writes_vhost` was out of date since v0.1.4 (the `useIpInProxyHeader` line) and is fixed. `python_bot_runs_in_venv` needs python3-venv, missing in the WSL build box.

## v0.1.8 (2026-12-09): domains connect with just an A record
- Found on the real VPS: an A record with the right IPv4 still showed "not pointing to this server", for project domains and the panel domain, so HTTPS could not be turned on. Cause: the web panel's systemd sandbox blocks netlink, so it cannot read the network card; it then asked Cloudflare for its public address once, over whichever family the connection used, and on a server with IPv6 that was the IPv6 address only.
- Now the panel asks for its public IPv4 and IPv6 separately (Cloudflare trace, then ipify) and adds them to any card addresses. An A record alone is enough.
- A `www` host with no DNS record no longer blocks HTTPS: when the main domain points here, the certificate is issued for the hosts that point here and `www` is left out (a subdomain rarely needs `www`). A host that points somewhere else still blocks, and the primary domain is never left out. Certificate renewal after a domain change does the same.
- The DNS cards (project Domains tab, Settings panel domain) show "This server: <addresses>" so a mismatch is easy to see.
- Tests: `nat_ipv4_counts_when_the_card_has_only_ipv6`, `www_without_a_record_does_not_block_the_certificate`, `issue_cert_can_leave_out_www_without_dns`. Needs the real VPS: the live IPv4/IPv6 lookup.

## v0.1.6 (2026-12-09): persistent app data
- Node/Python/bot deploys automatically keep `data/` in `shared/data` (Dokploy-style). The first deploy can seed it from the zip; later redeploys keep the shared SQLite files. Symlinks inside `data/` are refused. Download from Files → shared → data.

## v0.1.5 (2026-12-09): panel domain
- Settings → Panel domain: save a hostname, point its A record at the server, then enable HTTPS (HTTP-01 or Cloudflare DNS). Nginx proxies `https://domain` to the panel port. The same domain cannot be used by a project. When Nginx proxies, the panel reads the real client IP from `X-Forwarded-For`.

## v0.1.4 (2026-12-09): DNS on a NAT server, GitHub install tokens
- A cloud server's public address is often not on the network card. When none is, the panel learns it from Cloudflare's trace (ipify if that fails) and uses it for the DNS card and Let's Encrypt checks. `public_ips` in the config still wins when set.
- Name lookups use Cloudflare DNS-over-HTTPS, then the system resolver. A broken resolver on the VPS no longer shows "no DNS record" for a record that already exists.
- GitHub App installation tokens minted after GitHub's 2026 format change (`ghs_APPID_JWT`, about 520 characters, with `.` and `-`) are accepted. The old 40-character tokens still work.
- Saving resources on a PHP project no longer fails because OpenLiteSpeed's stock Example vhost is owned by root. That vhost is removed on every apply, and its uid/gid warning alone is not treated as a rejected config.
- A failed deploy no longer uses up one of the five kept releases, and a release that is already serving traffic is left in place if a later step fails. Saving environment variables rejects `PORT`, `HOST`, `PATH`, and `HOME`, which systemd would otherwise let override the unit.
- A failed WordPress download or core install is wiped so the next try is not "already installed", and the admin password is not echoed in the install output. Cloning a site search-replaces every source host, including `www`.
- Creating a database, changing its password, or enabling Redis rolls the engine back if the panel record cannot be saved. PostgreSQL names longer than 63 characters are refused, and imports reject psql client commands. Cron weekday `7` is Sunday. Zipping a folder into itself, and extracting onto a trailing slash, are refused.
- The database form works when only PostgreSQL is running. The theme toggle stays in sync, the disk meter measures once, and a GitHub source change resets the selected repo.
