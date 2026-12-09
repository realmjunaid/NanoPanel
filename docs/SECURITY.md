# NanoPanel security model

## Processes
| Process | User | Can do |
| --- | --- | --- |
| `nanopanel` (web panel) | `nanopanel` | HTTP API, SQLite, read its own secrets. No root, no capabilities, systemd sandbox (`ProtectSystem=strict`, `NoNewPrivileges`, `MemoryDenyWriteExecute`, ...). Refuses to start as root. |
| `nanopanel-agent` | root | Only the commands in `crates/core/src/protocol.rs` (`AgentCommand`). |

The agent socket is `/run/nanopanel/agent.sock`, mode `0660 root:nanopanel`,
inside a `0750 root:nanopanel` directory. The agent also checks the caller's
UID with `SO_PEERCRED` and drops anyone who is not root or `nanopanel`.
Requests are one length-prefixed JSON frame (max 64 KiB) with a 10 s deadline.
Unknown commands or fields are rejected (`deny_unknown_fields`). Commands run
with `Command::new(..).arg(..)`, a cleared environment and a fixed `PATH`.

## Sign-in
- Argon2id (19 MiB, t=2) password hashes. Minimum 12 characters.
- TOTP 2FA (SHA-1, 6 digits, ±30 s), codes cannot be reused (last step stored).
- After the password step, a 2FA token is valid 5 minutes for 5 tries.
- Rate limit: 10 failures per IP and per username in 15 minutes; Telegram alert when hit.
- Unknown usernames cost the same time as known ones.
- Sessions: 256-bit random token, only its SHA-256 is stored. Cookie
  `HttpOnly; Secure; SameSite=Strict`. 7-day lifetime, 24-hour idle timeout.
  Password change signs out other sessions.
- First-run setup needs a one-time token from `/var/lib/nanopanel/setup-token`.

## Web
- Every state-changing API call needs the `X-NanoPanel: 1` header (CSRF guard,
  together with SameSite=Strict).
- Headers: strict CSP (`script-src 'self'`), `X-Frame-Options: DENY`,
  `nosniff`, `Referrer-Policy: no-referrer`, HSTS, `Cache-Control: no-store` on API.
- Request bodies are capped at 1 MiB. JSON with unknown fields is rejected.
- Optional IP allowlist (CIDR) in `config.toml`, checked before any route.
- Errors show a plain message and a hint; details only go to the journal.

## Secrets at rest
- `/var/lib/nanopanel/master.key`: 32 random bytes, `0600 nanopanel`. The panel
  refuses to start if it is readable by group/others.
- Secrets (TOTP seeds, Telegram token) are sealed with XChaCha20-Poly1305.
- The API never returns a stored secret.

## Audit log
Every sign-in, failure, 2FA change, password change, session revoke and
settings change is written to `audit_log` (kept one year). Values from users
are clipped and stripped of control characters.

## Phase 1 security review (2026-12-09)
Checked: privilege split, socket permissions, malformed/unknown agent frames,
SQL injection in sign-in (all queries are parameterized), forged cookies,
CSRF, rate limiting, 2FA replay, setup race (atomic `INSERT ... WHERE NOT
EXISTS`), secret leaks in API responses and errors, file modes.
Known limits: the rate limiter is in memory (resets on restart); the panel
uses a self-signed certificate until a domain is assigned; the CSP allows
inline styles (needed for progress bars).

## Sites (Phase 2)
- The agent accepts a typed `SiteSpec` and renders every config itself. Site
  names are `[a-z][a-z0-9]{2,19}`, domains are validated label by label, so no
  value can break out of a config line or a path.
- Config changes: temp file, atomic rename, `nginx -t` / `openlitespeed -t`,
  reload; any failure restores every touched file and reloads again.
- One domain (including its www alias) belongs to one site, checked in both
  the panel and the agent.
- Site users have no shell (`/usr/sbin/nologin`). PHP runs as the site user.
  Ownership changes use `lchown` and refuse symlinked folders.
- Nginx overwrites `X-Forwarded-For` with the real client address; OLS only
  trusts it from 127.0.0.1. OLS listens on 127.0.0.1:8088 only.
- Backups are root-only (`0700` folders, `0600` files). Backup file names are
  validated against a strict pattern before any file operation.
- Unknown host names get HTTP 444 (connection closed) from Nginx.

## SSL (Phase 3)
- certbot arguments are built from validated values only (site name, domain
  list, email pattern, Cloudflare token pattern), passed as separate args.
- The Cloudflare token is encrypted in the panel database and written to a
  root-only `0600` file for certbot; it is never logged (the agent logs
  only the site and method for `issue_cert`) and never returned by the API.
- TLS: 1.2 and 1.3 only, session tickets off.

## Apps (Phase 4)
- Each app runs as its own Linux user `np_<name>` in systemd units with
  `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome=tmpfs` + only its
  own home bound, `PrivateTmp`, `PrivateDevices`, memory/CPU/task limits and
  no swap. Apps listen on 127.0.0.1 ports 20000-29999; only Nginx is public.
- Commands are split into words by the panel and refused if they contain
  shell syntax (`| & ; < > $ \` ( ) * ? ~ {}`); the program must be a plain
  name (resolved in the runtime / venv / node_modules/.bin path) or
  `./file` inside the upload. Unit files escape `"`, `\`, `%`, `$`.
- Install/build steps run as the site user through `systemd-run` with
  limits, a 15 minute cap and the same sandbox. Secrets reach them through
  `EnvironmentFile=`, never on a command line.
- Zip uploads: random 64-hex names in `/var/lib/nanopanel/uploads` (0700
  nanopanel), opened with `O_NOFOLLOW`, max 500 MB / 2 GB unpacked / 50,000
  entries, no absolute paths, no `..`, no symlinks. Unpacked as root into a
  root-only folder, then handed to the site user (lchown, children first),
  so a running app cannot race the extraction with symlinks.
- `.env` is 0600 owned by the site user; the audit log records variable
  names only, never values.
- Node.js downloads are HTTPS-only and checked against SHASUMS256.txt.

## Resource limits (Phase 5)
- Limits are typed numbers with ranges, checked in the panel and again in
  the agent; they reach systemd only as `Key=Value` properties written by
  the agent (no shell).
- App RAM limits cannot add up to more than the server RAM minus the system
  reserve, so one app cannot starve MariaDB, Nginx or the panel.
- Swap is off for apps (`MemorySwapMax=0`) so a leak hits the limit instead
  of slowing the whole server.
- PHP under one shared OLS has no per-site cgroup: limits are per PHP
  process and per number of processes (documented in the UI).

## Databases and WordPress (Phase 6)
- MariaDB binds to 127.0.0.1; root logs in only over the Unix socket
  (unix_socket auth), so there is no root password to leak.
- Every database has its own user limited to that database. Names are
  checked against `<project>_[a-z0-9_]+` in the panel and the agent, and
  quoted as identifiers; passwords are letters and digits only and sent
  to MariaDB as SQL string literals over stdin, never on a command line.
- Passwords are stored encrypted (XChaCha20-Poly1305, panel key). Showing
  or resetting one is written to the audit log; values are never logged.
- Imports run as the database's own user (not root) through a
  `--defaults-extra-file` in a root-only folder, so an uploaded dump cannot
  touch other databases or grant rights. A dump is taken first.
- Export files are written to the panel's 0700 uploads folder, opened and
  deleted at once, and sent with `Cache-Control: no-store`.
- WP-CLI is downloaded from GitHub with a pinned SHA-512, owned by root,
  and run as the site user; admin and user passwords reach WP-CLI on stdin
  (`--prompt`), not as arguments. WP-CLI logs go to a root-only folder.

## File manager, cron and logs (Phase 7)
- File operations never run as root: the agent starts its own binary with
  `setpriv --reuid/--regid --clear-groups --no-new-privs` as the site user,
  and the helper refuses to run as root. Kernel permissions apply.
- Inside the helper every path is opened with openat2 and
  RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS |
  RESOLVE_NO_XDEV below the project folder, and changes use the *at()
  calls on that folder's descriptor, so `..`, absolute paths and symlinks
  (even swapped in during an operation) cannot leave it.
- Paths are also checked in the panel and the agent (no `..`, no leading
  `/`, no control characters, 1024 bytes max).
- Unzip skips symlink entries, refuses `..` and absolute names, and stops
  after 4 GB actually written or 100,000 entries (zip bombs).
- Uploads reach the helper as an already opened file (O_NOFOLLOW), so the
  panel user cannot point the root agent at another file.
- Downloads and log copies are written to the 0700 uploads folder, sent
  with `Content-Disposition: attachment`, `nosniff` and `no-store`, and
  deleted at once.
- Cron jobs are systemd units, not crontab lines: no shell (`;`, `|`, `&&`
  and `$()` are refused), the site user, the project's memory/CPU/process
  limits, a time limit and the same sandbox as apps.
- Logs inside a project folder (OpenLiteSpeed) are opened below the folder
  without following links; Nginx logs are opened with O_NOFOLLOW.
- Every change (upload, save, rename, delete, chmod, zip, cron change, run)
  is in the audit log.

## GitHub deploys (Phase 8, GitHub App since v0.1.2)
- Preferred connection: a GitHub App the admin creates from the panel
  (manifest flow). It asks for read-only Contents and Metadata only, has no
  webhook, and is private to the owner. Its private key is encrypted at
  rest and never leaves the panel except to sign. The panel signs a 9-minute
  JWT and asks GitHub for a one-hour installation token (again limited to
  read-only Contents and Metadata) whenever it needs one, so no long-lived
  token exists. There is no auto-deploy and no polling.
- GitHub sends the browser back to two panel addresses
  (`/api/github/app/callback`, `/api/github/app/installed`). Panel cookies
  are SameSite=Strict, so these two cannot use the login; each needs a
  random single-use `state` (15 minutes, constant-time compare, deleted on
  any try). The installation id is confirmed with GitHub using the app key,
  so a forged id fails. Only the manifest page needs a CSP change:
  `form-action` allows `https://github.com` (the manifest is a form POST).
  The panel address put into the manifest is checked with a strict pattern.
- Fallback: one fine-grained token, read-only, encrypted at rest; never returned by
  the API, never logged, sent only as an `Authorization` header to the
  GitHub API. Redirects to codeload drop the header (reqwest default).
  Only one of the two connections is active at a time.
- Repository, branch and commit names from the user and from GitHub are
  checked against strict patterns before use; commit ids must be 40 hex.
- A requested commit is looked up in the chosen repository before anything
  is downloaded. Downloads are capped at 500 MB and go through the normal
  zip deploy (Zip Slip and symlink checks, build as the site user).

## Monitoring (Phase 9)
- One new agent command, `MetricsSample`, with no arguments: it reads
  cgroup files, /proc, `systemctl show` of the site's own unit and the
  site's Nginx access log (opened with O_NOFOLLOW, regular files only, at
  most 32 MB per sample). It changes nothing.
- History lives in the panel database; deleting a project deletes its
  history. Charts and tables only show numbers, no log lines or IPs.

## Off-server backups (Phase 10)
- Archives are encrypted with age (X25519, authenticated) in the root agent
  before they leave the server; the storage only ever sees ciphertext. A
  flipped byte makes decryption fail, so restore tests detect damage.
- The private key is stored encrypted with the master key (needed for
  restores and restore tests) and shown to the admin once; showing it again
  needs the password and is audit-logged. It is never sent to the storage.
- Storage secrets (S3 keys, Drive token) are encrypted at rest, never
  returned by the API (access key shortened), and passed to rclone only as
  environment variables: not on a command line, not in a config file. The
  agent does not log the `Remote` command's settings.
- Mounted-disk folders must be under /mnt, /media, /srv or /backup, exist,
  and still be there after resolving links. Site and file names are checked
  against strict patterns before any rclone call.
- Settings are saved only after a successful write, read back and delete.

## Server settings (Phase 11)
- The firewall never closes SSH: its port is read from sshd_config and the
  SSH rule is added before UFW is enabled. The panel API refuses a panel
  allow list that does not include the requesting IP (loopback excepted).
- Every value reaching ufw, fail2ban-client, sysctl and journald is
  validated (ports, IPs/CIDRs, jail names from a fixed pattern, sizes in
  bounds) and passed as separate arguments, never through a shell.
- Fail2ban bans brute force on SSH, panel sign-in and wp-login.php.
- Service control is limited to the fixed service list; the panel cannot
  restart itself from the web (that would cut the request).
- Unattended-upgrades installs security updates only.

## Redis, clone and staging (Phase 12)
- Redis listens on localhost only, with the default (passwordless) user
  turned off. Each project has its own ACL user limited to its key prefix
  and without dangerous commands, so one site cannot read or flush another
  site's cache. Key names of other sites can still be seen with SCAN (no
  values); do not put secrets in key names.
- Passwords never appear on a command line: the agent's admin password is
  passed to redis-cli in REDISCLI_AUTH; site passwords reach WordPress
  through a file written as the site user.
- Copies read files with tar from the root-owned home folder (links are
  stored as links, never followed) and prepare them in a root-only folder
  before handing them to the target user. Files kept on push are read with
  openat2 without following links.
- Push to live always takes a backup of the live project first and is
  audit-logged and reported to Telegram.

## Self-update (Phase 13)
- Releases are checked against the SHA-256 in the manifest twice: by the
  panel while downloading and by the agent before installing. The manifest
  and archive must be https (plain http only to 127.0.0.1 for tests).
- The checksum protects against damage and a changed file next to an
  honest manifest, not against someone who controls the release server.
  Signing releases with a pinned key is the next step; until then, host
  releases only where you control the account.
- The agent accepts only an archive with exactly `nanopanel`,
  `nanopanel-agent` and `VERSION` as regular files (no links, no paths),
  and only ELF binaries; it installs with rename (no half-written files).
- Updating and going back need the admin password, are audit-logged and
  reported to Telegram. A panel backup is taken first.

## Security review (Phase 14)
See docs/SECURITY-REVIEW.md for the full list. In short: agent logs hide
secrets, root writes into site folders refuse symlinks, and restored
backups are cleaned of device files and setuid bits.

## One-click sign-in (after phase 14)
- WordPress and app admin sign-in links carry a random 256-bit token that
  works once and for 60 seconds. The server side stores only its SHA-256;
  any attempt (right or wrong) ends the link. Every use is audit-logged.
- The WordPress side is a must-use plugin written by the site user; it
  signs in only users with `manage_options`.
- Laravel/Node/Python reset helpers run as the site user, never as root,
  and get passwords on stdin, never on a command line.
- One-click installs from the Services page run fixed package lists only;
  OpenLiteSpeed's repository script is fetched over https (same trust as
  install.sh).

## Database imports
- MariaDB: the import and restore clients run with `--sandbox`, so a dump cannot run shell commands or read files.
- PostgreSQL: psql cannot be sandboxed. Imports run as `nobody` (no privileges, `--no-new-privs`) logged in as the database's own role, in a single transaction. A malicious dump can at most run commands as `nobody`. Import only dumps you trust.
