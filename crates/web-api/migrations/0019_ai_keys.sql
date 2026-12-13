-- AI access keys for the MCP endpoint (/mcp). Only the SHA-256 of a key is
-- stored; the key itself is shown once. A new table: an older panel (after
-- an update rollback) ignores it.
CREATE TABLE ai_keys (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL UNIQUE,
    -- first characters of the key, to tell keys apart in the list
    prefix       TEXT NOT NULL,
    key_hash     TEXT NOT NULL UNIQUE,
    -- 'read', 'operate' or 'full'
    scope        TEXT NOT NULL,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER,
    expires_at   INTEGER
);
