ALTER TABLE indexer ADD COLUMN tags TEXT NOT NULL DEFAULT '[]';

CREATE TABLE IF NOT EXISTS app_indexer_map (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    app_id INTEGER NOT NULL REFERENCES application(id) ON DELETE CASCADE,
    indexer_id INTEGER NOT NULL,
    remote_indexer_id INTEGER NOT NULL,
    remote_indexer_name TEXT NOT NULL DEFAULT '',
    UNIQUE(app_id, indexer_id),
    UNIQUE(app_id, remote_indexer_id)
);
