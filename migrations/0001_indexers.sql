CREATE TABLE IF NOT EXISTS indexer (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    implementation TEXT NOT NULL,
    protocol TEXT NOT NULL CHECK (protocol IN ('usenet', 'torrent')),
    base_url TEXT NOT NULL,
    api_key TEXT NOT NULL,
    categories TEXT NOT NULL DEFAULT '[]',
    enable INTEGER NOT NULL DEFAULT 1 CHECK (enable IN (0, 1)),
    priority INTEGER NOT NULL DEFAULT 25,
    app_profile_id INTEGER NOT NULL DEFAULT 1,
    added TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
