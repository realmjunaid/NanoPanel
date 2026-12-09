-- Phase 12: PHP memory limit, Redis access per site, staging copies.
ALTER TABLE sites ADD COLUMN php_memory_mb INTEGER NOT NULL DEFAULT 256;
-- encrypted Redis password; NULL means Redis is off for the site
ALTER TABLE sites ADD COLUMN redis_enc BLOB;
-- for a staging copy: the live site it was made from
ALTER TABLE sites ADD COLUMN staging_of INTEGER REFERENCES sites(id) ON DELETE SET NULL;
