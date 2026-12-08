CREATE TABLE sites (
    id            INTEGER PRIMARY KEY,
    name          TEXT NOT NULL UNIQUE,
    kind          TEXT NOT NULL,
    php_version   TEXT,
    www_redirect  INTEGER NOT NULL DEFAULT 1,
    upload_mb     INTEGER NOT NULL DEFAULT 64,
    max_exec_secs INTEGER NOT NULL DEFAULT 60,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE domains (
    id         INTEGER PRIMARY KEY,
    site_id    INTEGER NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
    domain     TEXT NOT NULL UNIQUE,
    is_primary INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX domains_site ON domains(site_id);
