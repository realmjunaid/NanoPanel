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
