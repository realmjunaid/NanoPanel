-- GitHub source of an app project (manual deploys only).
CREATE TABLE site_git (
    site_id INTEGER PRIMARY KEY REFERENCES sites(id) ON DELETE CASCADE,
    repo TEXT NOT NULL,
    branch TEXT NOT NULL
);
