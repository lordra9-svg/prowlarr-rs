CREATE TABLE IF NOT EXISTS indexer_status (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    indexer_id INTEGER NOT NULL UNIQUE REFERENCES indexer(id) ON DELETE CASCADE,
    initial_failure TEXT,
    most_recent_failure TEXT,
    escalation_level INTEGER NOT NULL DEFAULT 0,
    disabled_till TEXT
);
