CREATE TABLE IF NOT EXISTS credentials (
    token_hash TEXT PRIMARY KEY,
    actor_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    role TEXT NOT NULL,
    life_scope TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS life_projection (
    life_id TEXT PRIMARY KEY,
    lifecycle_status TEXT NOT NULL,
    epoch INTEGER NOT NULL
);
PRAGMA user_version = 1;
