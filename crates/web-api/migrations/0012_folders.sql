-- Folders group sites and apps on the Projects page (Dokploy style).
-- Panel-only: nothing on the server changes when a site moves folder.
CREATE TABLE folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    description TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
ALTER TABLE sites ADD COLUMN folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL;
