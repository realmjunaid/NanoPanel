-- Cron jobs per project; job_id names the systemd units (np-<site>-cron-<job_id>).
CREATE TABLE cron_jobs (
    id INTEGER PRIMARY KEY,
    site_id INTEGER NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
    job_id INTEGER NOT NULL,
    schedule TEXT NOT NULL,
    command TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    timeout_secs INTEGER NOT NULL DEFAULT 3600,
    created_at INTEGER NOT NULL,
    UNIQUE (site_id, job_id)
);
