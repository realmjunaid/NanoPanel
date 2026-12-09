# Security review (Phase 14)

Date: 2026-12-09. Scope: the whole repository at tag phase-13 (web panel,
root agent, core rules, install script, frontend). Method: reading the
code along the trust boundaries below, grepping for risky patterns, and
adding tests for each fix.

## Trust boundaries
1. Internet -> web panel (HTTPS, one admin account).
2. Web panel (unprivileged user) -> root agent (Unix socket, typed
   commands only, every field checked by `nanopanel-core`).
3. Site users (one Linux user per project, may run untrusted PHP/Node
   code) -> files the root agent touches.
4. Off-server storage and release server -> archives the agent unpacks.

## Checked and fine
- No shell anywhere: every program is run with an argument list from a
  fixed `Prog` table. No SQL built from user text in the panel (sqlx
  binds); agent SQL uses `sql_str` quoting and goes through stdin.
- Passwords never in argv: MariaDB uses defaults files (0600), Redis uses
  `REDISCLI_AUTH`, rclone settings go in env vars, WP-CLI admin password
  via `--prompt`.
- Cookies: `HttpOnly; Secure; SameSite=Strict`, fixed lifetime. State
  changing calls need the `X-NanoPanel: 1` header (CSRF). Strict CSP, no
  `dangerouslySetInnerHTML`, frame DENY, HSTS, nosniff, no-store.
- Login: rate limited per IP and audit-logged; 2FA step limited to 5 tries
  and 5 minutes; optional IP allowlist; firewall change refuses to lock
  out the current IP.
- Upload ids are 64-hex checked everywhere; the file manager works as the
  site user with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` and
  refuses setuid modes.
- The agent changes owners with `lchown` only (never follows a link).
- Release update: SHA-256 checked twice, strict archive listing, ELF check,
  rename install, automatic rollback.

## Found and fixed
| # | Problem | Fix |
|---|---------|-----|
| 1 | The agent log printed most commands with `Debug`, so the Redis password (`WpRedis`), its hash, and database passwords inside `CloneSite` ended up in the journal. | All commands not logged by hand now go through `AgentCommand::redacted()`, which replaces any password/token/secret/hash/key/settings value with `***`. Test: `redacted_hides_secrets`. |
| 2 | WordPress install wrote `wp-config.php` as root with a plain path inside the site user's folder. A planted symlinked folder could send the write elsewhere. | New `fsops::write_beneath`: opens the home folder with `O_NOFOLLOW`, the subfolder with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`, creates the temp file with `O_EXCL` and renames inside that folder. Test: `writes_and_refuses_symlinks`. |
| 3 | Restoring a site backup unpacks the archive as root. Backups are encrypted with age to a public key, which is not a signature: whoever has the public key (or control of the storage plus the key) can make an archive with device nodes or setuid files. | After unpacking, still inside the root-only staging folder, the tree is cleaned: device nodes, fifos and sockets are deleted, setuid/setgid bits cleared, then everything is given to the site user. Test: `strips_special_files_and_setuid`. |

## Remaining risks (accepted for now)
- Releases are checked by SHA-256 only, not signed. Host releases only on
  an account you control. Next step: minisign/ed25519 key pinned in the
  binary.
- Off-server backups are encrypted but not signed (see 3). Keep the
  storage account private; restore only archives you made.
- `root-agent` writes several config files into root-owned folders with
  plain paths (Nginx, OLS, systemd). These folders are not writable by
  site users, so this is fine as long as install.sh permissions stay.
- Site users share one OLS server process for PHP (lsphp runs as the site
  user via suEXEC, but OLS itself is shared).
- One admin account; no hardware key (WebAuthn) support yet.

## Must be checked on a real VPS
- `install.sh` from scratch on Ubuntu 24.04, then `scripts/smoke.sh`.
- UFW and fail2ban rules really applied; SSH stays open.
- Site users cannot read each other's homes (`sudo -u np_a ls /home/np_b`).
- PHP `open_basedir`/suEXEC per site in OLS; Redis ACL per site.
- Certbot issue/renew, Cloudflare DNS method.
- Self-update restart through systemd and the 120 s automatic rollback.
- Off-server backup to real S3 / Google Drive and a full restore.
