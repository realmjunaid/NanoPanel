-- Container projects (Compose apps and AI agents, rootless Podman).
-- A table of their own, not rows in `sites`: an older panel (after an
-- update rollback) ignores this table instead of failing on unknown kinds.
CREATE TABLE containers (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    display_name    TEXT NOT NULL DEFAULT '',
    -- 'compose' or 'agent'
    mode            TEXT NOT NULL,
    -- agent template ('n8n', 'hermes', 'openclaw'); '' for compose
    template        TEXT NOT NULL DEFAULT '',
    -- 127.0.0.1 port the domain is proxied to
    port            INTEGER NOT NULL,
    domains_json    TEXT NOT NULL DEFAULT '[]',
    www_redirect    INTEGER NOT NULL DEFAULT 0,
    ssl             INTEGER NOT NULL DEFAULT 0,
    cert_expires_at INTEGER,
    cert_alerted_at INTEGER,
    limits_json     TEXT NOT NULL,
    -- non-secret agent settings, [[name, value], ...]
    settings_json   TEXT NOT NULL DEFAULT '[]',
    compose_text    TEXT NOT NULL DEFAULT '',
    -- encrypted (.env of a compose app; secrets of an agent as JSON)
    env_enc         BLOB,
    secrets_enc     BLOB,
    folder_id       INTEGER,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

-- backup schedules of container projects (sites keep backup_schedules)
CREATE TABLE container_backup_schedules (
    container_id INTEGER PRIMARY KEY REFERENCES containers(id) ON DELETE CASCADE,
    frequency TEXT NOT NULL DEFAULT 'off',
    hour INTEGER NOT NULL DEFAULT 3,
    weekday INTEGER NOT NULL DEFAULT 0,
    keep_local INTEGER NOT NULL DEFAULT 3,
    keep_remote INTEGER NOT NULL DEFAULT 14,
    remote INTEGER NOT NULL DEFAULT 1
);
