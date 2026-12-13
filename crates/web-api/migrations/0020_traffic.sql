-- Bandwidth. New tables only: an older panel (after an update rollback)
-- ignores them.
--
-- traffic_daily: bytes per UTC day. project_id 0 is the server (all network
-- cards except loopback), a site's id is the site, a container project's
-- negative id is the container project. For projects, tx is what the
-- project sent: Nginx responses to visitors plus outbound traffic of the
-- project's Linux user (bots, API calls, container downloads); rx is the
-- request bodies Nginx received for it.
CREATE TABLE traffic_daily (
    day        INTEGER NOT NULL,
    project_id INTEGER NOT NULL,
    rx         INTEGER NOT NULL DEFAULT 0,
    tx         INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, project_id)
);

-- Monthly bandwidth limit of a project (rx + tx), in GB (10^9 bytes).
-- stop = 1: pause the project when it is reached, until the next month or
-- until the limit is raised. paused_month 'YYYY-MM' is set while paused.
-- alerted: highest alert sent this month (80 or 100), 'YYYY-MM:80'.
CREATE TABLE traffic_limits (
    project_id   INTEGER PRIMARY KEY,
    monthly_gb   INTEGER NOT NULL,
    stop         INTEGER NOT NULL DEFAULT 0,
    paused_month TEXT,
    alerted      TEXT
);
