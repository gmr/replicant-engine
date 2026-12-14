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
CREATE TABLE IF NOT EXISTS budget_clock (
    clock_id TEXT PRIMARY KEY CHECK (clock_id = 'host'),
    last_reserved_ms INTEGER NOT NULL
);
INSERT OR IGNORE INTO budget_clock VALUES ('host', 0);
CREATE TABLE IF NOT EXISTS token_reservations (
    reservation_id TEXT PRIMARY KEY,
    wall_hour INTEGER NOT NULL,
    reserved_tokens INTEGER NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX IF NOT EXISTS host_token_hour ON token_reservations(wall_hour);
CREATE TABLE IF NOT EXISTS brave_calls (
    receipt_id TEXT PRIMARY KEY,
    life_id TEXT NOT NULL,
    active_hour INTEGER NOT NULL,
    wall_day INTEGER NOT NULL,
    outcome TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS brave_life_hour ON brave_calls(life_id, active_hour);
CREATE INDEX IF NOT EXISTS brave_wall_day ON brave_calls(wall_day);
PRAGMA user_version = 3;
