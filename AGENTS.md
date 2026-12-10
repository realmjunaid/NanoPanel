# Project: NanoPanel (personal hosting panel) — instructions for any AI coding agent

Goal: lightweight, fast, secure cPanel/Dokploy-style panel for ONE admin on ONE VPS.
Hosts WordPress, Laravel, Node, Python web apps, Python bots, static sites. (Compose/containers postponed.)
The owner does NOT read code. Prove behavior with tests; explain results in plain language.
Source of truth: docs/PLAN.md. If a request conflicts with it, ask first.

## Stack (fixed, do not change without asking)
- OS: Ubuntu 24.04 LTS. Backend: Rust (Axum, Tokio, SQLx, SQLite). Frontend: React+Vite+TS+Tailwind+shadcn/ui, embedded in the binary.
- Front web server: Nginx (80/443, all SSL). PHP sites (WordPress, Laravel) -> OpenLiteSpeed on 127.0.0.1:8088 behind Nginx. Everything else -> Nginx only.
- Node/Python web: Nginx -> 127.0.0.1:PORT + systemd. Bots: systemd only.
- Containers: postponed (PLAN.md section 24); keep the empty ContainerRuntime trait. Databases: MariaDB (UI label "MySQL/MariaDB", DbEngine::Mysql), PostgreSQL optional, SQLite.
- Backups: rclone + age to Local/S3/Google Drive. Alerts: Telegram.
- No email hosting, no DNS server, no billing, no multi-user, no webhooks, no phpMyAdmin/Adminer.

## Security rules (non-negotiable)
1. Never build shell strings. Use Command::new("x").arg(..) with separate args.
2. Validate every domain, username, path, DB name, port with strict whitelists + length limits.
3. web-api never runs as root. Root work goes only through root-agent (Unix socket, fixed typed commands).
4. One Linux user per site/app/bot. Builds, file operations and app processes run as that user.
5. Secrets encrypted at rest; .env files chmod 600; no secrets in args, logs, URLs. Git token via GIT_ASKPASS.
6. Canonicalize all paths and confine them to the site folder; block symlinks; prevent Zip Slip; limit zip size/count.
7. Config changes: write temp file -> validate (nginx -t) -> atomic swap -> reload; roll back on failure.
8. Apps and databases listen on 127.0.0.1 or sockets only. Container ports bind to 127.0.0.1.
9. Destructive actions take an automatic backup first and are written to the audit log.
10. Panel login: Argon2, 2FA, rate limiting, HttpOnly+Secure cookies. Panel on its own port behind Tailscale/IP allowlist.

## Engineering rules
- Work phase by phase from docs/PLAN.md Section 24 (revised phases; it overrides Section 14). Do not start the next phase until the current one passes its tests and the smoke test.
- Every feature: endpoint + UI + validation + error handling + audit log + unit/integration tests + Playwright e2e. No dead buttons, no mock data.
- Each phase must include abuse-case tests: path traversal, injection in names, malicious zip, malicious compose file.
- Keep OS-specific code (apt, repos, paths) in one module so another distro can be supported later.
- Resource limits (systemd/cgroup v2, OLS limits, Compose limits) follow docs/PLAN.md Section 6.
- Idle panel RAM target < 50MB. Prefer small dependencies.
- Database migrations only add (new tables/columns with defaults): after a self-update rollback the older panel must still run on the newer database.
- Test only on the test VPS/VM, never on production.

## Communication
- Before coding a phase: show a short plan. After: summarize what works, what was tested, what is left, in plain language.
- If something is risky or ambiguous, ask one clear question instead of guessing.

## Repo commands
- `make test` (Rust unit + integration, TS typecheck), `make e2e` (Playwright, starts a throwaway panel), `make release`, `make package` (self-update release + latest.json), `sudo ./scripts/install.sh`, `sudo ./scripts/smoke.sh`.
- In a container without Playwright's download, set `PW_CHROME=/path/to/chrome`.
- Progress log: docs/PROGRESS.md. Update it at the end of every phase.

## Releases
- GitHub repo: realmjunaid/NanoPanel (branch main). `.github/workflows/release.yml` publishes vX.Y.Z when the version in the root Cargo.toml changes. Bump the version to ship an update; the panel's Update button and `scripts/get.sh` read releases/latest/download/latest.json.
