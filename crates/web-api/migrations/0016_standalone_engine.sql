-- 'mysql' (MariaDB) or 'postgres'. Older rows are MariaDB.
ALTER TABLE standalone_databases ADD COLUMN engine TEXT NOT NULL DEFAULT 'mysql';
