# Services page: Start/Stop and Uninstall

## Why
The owner wants to stop a service they do not use right now (it keeps
running and using memory) and remove software they no longer need,
from the Services page, without SSH. Removing must never break a project
by surprise.

## Goals
- A Start/Stop switch for OpenLiteSpeed, PostgreSQL, Redis and Fail2ban.
- An Uninstall button for OpenLiteSpeed, each PHP version, each Node.js
  version, Python's venv/pip, PostgreSQL, Redis and Fail2ban.
- A warning before Uninstall; the owner types the service name to confirm.

## Non-goals / anti-goals
- No switch or Uninstall for Nginx, MariaDB or NanoPanel (the panel needs them).
- Never remove `python3` itself: Ubuntu needs it. Only python3-venv and python3-pip.
- Uninstall never breaks a project: it is **blocked while in use** (owner's choice).

## Behaviour
- **Stop** = `systemctl disable --now <unit>` so it stays stopped after a reboot.
  **Start** = `systemctl enable --now <unit>`. Stopping OpenLiteSpeed takes PHP
  sites offline: the dialog says which.
- **In use** (checked by the panel from its database, before calling the agent):
  - OpenLiteSpeed: any WordPress/Laravel project.
  - PHP x.y: any project on that version.
  - Node.js N: any app with that Node version.
  - Python tools: any Python web app or bot.
  - PostgreSQL: any PostgreSQL database in the panel.
  - Redis: any project with Redis turned on.
  - Fail2ban: never.
  Blocked: the error lists the projects/databases to remove first.
- **Uninstall** (agent, apt through `pkg.rs`, purge):
  - OpenLiteSpeed: purge `openlitespeed` and every `lsphp*`; remove the LiteSpeed
    apt source; remove /usr/local/lsws.
  - PHP x.y: purge `lsphpXY*`.
  - Node.js N: delete its folder under the runtimes dir.
  - Python tools: purge python3-venv, python3-pip.
  - PostgreSQL: `pg_dumpall` to /var/backups/nanopanel first (rule 9), then purge
    `postgresql*`, remove /etc/postgresql and /var/lib/postgresql.
  - Redis: purge redis-server, remove the panel's redis config.
  - Fail2ban: purge fail2ban and the panel's jail files.
  Every action is audit-logged and sent to Telegram.

## Approaches
1. **Typed agent commands** (`ServiceControl` gains Start/Stop; new
   `UninstallComponent { component }`), in-use check in web-api. Chosen: matches
   how Install already works, keeps root work in the agent's fixed command list.
2. One generic "run apt remove <name>" command: rejected, it breaks security rule 3
   (fixed typed commands only).
3. Hide stopped/removed services instead of uninstalling: does not do what was asked.

## Builder's calls (not decided by the owner)
- Stop uses disable+stop; Start uses enable+start.
- Confirmation is typing the service name.
- PostgreSQL dump goes to /var/backups/nanopanel/postgresql-<time>.sql.gz.
