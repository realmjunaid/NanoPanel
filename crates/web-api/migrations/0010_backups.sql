-- Backup schedules per project (UTC times) and the result of the last
-- backup and restore test per project, or of the panel itself ('_panel').
CREATE TABLE backup_schedules (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    frequency TEXT NOT NULL DEFAULT 'off',
    hour INTEGER NOT NULL DEFAULT 3,
    weekday INTEGER NOT NULL DEFAULT 0,
    keep_local INTEGER NOT NULL DEFAULT 3,
    keep_remote INTEGER NOT NULL DEFAULT 14,
    remote INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE backup_status (
    owner TEXT PRIMARY KEY,
    last_run_at INTEGER,
    last_ok INTEGER,
    last_error TEXT,
    last_file TEXT,
    last_remote_at INTEGER,
    verified_at INTEGER,
    verify_ok INTEGER,
    verify_message TEXT
);
