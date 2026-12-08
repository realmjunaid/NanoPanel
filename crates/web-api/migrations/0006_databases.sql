-- MariaDB databases per site. The user has the same name as the database.
CREATE TABLE databases (
    id INTEGER PRIMARY KEY,
    site_id INTEGER NOT NULL REFERENCES sites(id) ON DELETE CASCADE,
    name TEXT NOT NULL UNIQUE,
    password_enc BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX databases_site ON databases(site_id);
