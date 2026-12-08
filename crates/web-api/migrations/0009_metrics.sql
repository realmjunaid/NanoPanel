-- Monitoring history. site_id 0 is the server itself.
-- Samples every 30 s are kept for 24 hours, hourly rows for 30 days.
-- Gauges (cpu, mem, disk, net_*, load1, tasks) are averages; requests,
-- bytes_out and errors are counts within the row's interval.
CREATE TABLE metrics (
    ts INTEGER NOT NULL,
    site_id INTEGER NOT NULL,
    cpu REAL NOT NULL DEFAULT 0,
    mem INTEGER NOT NULL DEFAULT 0,
    disk INTEGER,
    net_rx REAL NOT NULL DEFAULT 0,
    net_tx REAL NOT NULL DEFAULT 0,
    load1 REAL NOT NULL DEFAULT 0,
    tasks INTEGER NOT NULL DEFAULT 0,
    requests INTEGER NOT NULL DEFAULT 0,
    bytes_out INTEGER NOT NULL DEFAULT 0,
    errors INTEGER NOT NULL DEFAULT 0,
    up INTEGER
);
CREATE INDEX metrics_site_ts ON metrics (site_id, ts);

CREATE TABLE metrics_hourly (
    ts INTEGER NOT NULL,
    site_id INTEGER NOT NULL,
    cpu REAL NOT NULL DEFAULT 0,
    mem INTEGER NOT NULL DEFAULT 0,
    disk INTEGER,
    net_rx REAL NOT NULL DEFAULT 0,
    net_tx REAL NOT NULL DEFAULT 0,
    load1 REAL NOT NULL DEFAULT 0,
    tasks INTEGER NOT NULL DEFAULT 0,
    requests INTEGER NOT NULL DEFAULT 0,
    bytes_out INTEGER NOT NULL DEFAULT 0,
    errors INTEGER NOT NULL DEFAULT 0,
    up INTEGER,
    PRIMARY KEY (site_id, ts)
);
