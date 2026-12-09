# Services Start/Stop and Uninstall Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Start/Stop switches and a guarded Uninstall on the Services page.

**Architecture:** Typed agent commands (`ServiceControl` gains `Start`/`Stop`; new `UninstallComponent`). The web panel checks "in use" from its own database before calling the agent, takes the PostgreSQL dump through the agent, audit-logs and alerts. The React page adds a switch and an Uninstall dialog that asks for the name.

**Tech Stack:** Rust (Axum, SQLx/SQLite), React + TanStack Query.

**Spec:** `docs/superpowers/specs/2026-12-10-services-start-stop-uninstall-design.md`

## Global Constraints
- Switch only for OpenLiteSpeed, PostgreSQL, Redis, Fail2ban. Never Nginx, MariaDB, NanoPanel (agent refuses).
- Never remove `python3`; Python uninstall purges only `python3-venv python3-pip`.
- Uninstall is refused while in use; the error names what uses it.
- Stop = `systemctl disable --now <unit>`; Start = `systemctl enable --now <unit>`.
- apt calls only through `pkg.rs` (OS-specific code in one module). `Command::new` with separate args.
- Every action audit-logged; Uninstall also sent to Telegram.

## Review Focus
- Uninstall of a PHP version that only a *staging* copy uses → still blocked (staging is a project row).
- Start/Stop of a service that is not installed → clear "not installed" error, no systemctl call.
- PostgreSQL uninstall when the dump fails → nothing is removed.
- Unknown component JSON / service name in the URL → 404/400, no agent call.
- Uninstalling OpenLiteSpeed also removes every PHP version, so PHP shows "Not installed" afterwards.

---

### Task 1: Agent — Start/Stop and the new services
**Files:** `crates/core/src/protocol.rs` (ManagedService + Redis, Fail2ban; units `redis-server.service`, `fail2ban.service`; labels), `crates/core/src/system.rs` (ServiceAction + `Start`, `Stop`), `crates/root-agent/src/system.rs` (`service_control`), test in `crates/root-agent/tests/system.rs`.
**Produces:** `ManagedService::{Redis, Fail2ban}`, `ServiceAction::{Start, Stop}`, `ManagedService::can_toggle(self) -> bool` (true for OpenLiteSpeed, Postgresql, Redis, Fail2ban).
- [ ] Test `start_stop_only_for_optional_services`: Stop on OpenLiteSpeed runs `Systemctl disable --now lshttpd.service`; Start runs `enable --now`; Stop on Nginx, Mariadb, NanoPanel → Err containing "cannot be stopped here".
- [ ] Implement; run `cargo test -p nanopanel-root-agent --test system`.

### Task 2: Agent — UninstallComponent
**Files:** `crates/core/src/protocol.rs` (`Removable` enum: `OpenLiteSpeed`, `Php{version}`, `Node{version}`, `PythonTools`, `Postgresql`, `Redis`, `Fail2ban`; `AgentCommand::UninstallComponent { component: Removable }`, timeout 1800), `crates/root-agent/src/pkg.rs` (`purge(host, pkgs, what) -> R<()>`: `apt-get purge -y -q <pkgs>` then `autoremove -y -q`), `crates/root-agent/src/components.rs` (`uninstall(host, paths, c) -> R<String>`), `crates/root-agent/src/lib.rs` (dispatch), tests in `crates/root-agent/src/components.rs`.
- [ ] Tests: PHP 8.3 purges `lsphp83*`; OpenLiteSpeed purges `openlitespeed` + `lsphp*`, removes `ols_root`, removes the `lst_debian_repo` source; PythonTools purge args never contain `python3` alone; Node 22 removes its runtime dir only; Postgresql writes a dump under `backups` before purge, and a failing dump means no purge call.
- [ ] Implement; run agent tests.

### Task 3: Panel API
**Files:** `crates/web-api/src/routes/system.rs` (`uninstall_component`, in-use check `in_use(st, &Removable) -> ApiResult<Vec<String>>`), `crates/web-api/src/lib.rs` (`POST /server/components/uninstall`), existing `service_action` accepts start/stop; test `crates/web-api/tests/system_api.rs`.
- [ ] Test `uninstall_blocked_while_in_use`: a WordPress project on PHP 8.3 → uninstall PHP 8.3 and OpenLiteSpeed return 400 naming the project; PHP 8.2 → 200; audit row `server.uninstall`.
- [ ] Implement; run web-api tests.

### Task 4: Services page
**Files:** `frontend/src/pages/Services.tsx`, `frontend/src/lib/api.ts`.
- [ ] Switch (Start/Stop) on the four services; Uninstall button on removable items; dialog with warning text per item and a text box that must equal the item's name; generic action label (not "Install").
- [ ] `npm run typecheck` passes.

### Task 5: Release
- [ ] Full tests; PROGRESS.md; version 0.2.0; commit, push, build, package, upload.
