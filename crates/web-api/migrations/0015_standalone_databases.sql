-- Databases made on the Databases page, outside any project. Their names are
-- `sa_<name>` (see core db::STANDALONE). A database can be connected to one
-- project: the panel then keeps the connection variables in that project's
-- environment.
CREATE TABLE standalone_databases (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    password_enc   BLOB NOT NULL,
    connected_site TEXT,
    created_at     INTEGER NOT NULL
);
