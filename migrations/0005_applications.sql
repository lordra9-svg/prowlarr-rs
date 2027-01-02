CREATE TABLE IF NOT EXISTS application (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    version INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    implementation TEXT NOT NULL,
    base_url TEXT NOT NULL,
    api_key TEXT NOT NULL,
    prowlarr_url TEXT NOT NULL,
    sync_level TEXT NOT NULL DEFAULT 'disabled' CHECK (sync_level IN ('disabled', 'addOnly', 'fullSync')),
    sync_categories TEXT NOT NULL DEFAULT '[]',
    tags TEXT NOT NULL DEFAULT '[]',
    added TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
