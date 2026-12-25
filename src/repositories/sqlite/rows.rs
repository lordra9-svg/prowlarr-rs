use sqlx::FromRow;

use crate::models::Indexer;

#[derive(FromRow)]
pub struct UserRow {
    pub id: i64,
    pub identifier: String,
    pub username: String,
    pub password_hash: String,
}

#[derive(FromRow)]
pub struct IndexerRow {
    pub id: i64,
    pub version: i64,
    pub name: String,
    pub implementation: String,
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    pub categories: String,
    pub enable: bool,
    pub priority: i32,
    pub app_profile_id: i64,
    pub added: String,
    pub created_at: String,
    pub updated_at: String,
}

impl From<IndexerRow> for Indexer {
    fn from(row: IndexerRow) -> Self {
        Self {
            id: row.id,
            version: row.version,
            name: row.name,
            implementation: row.implementation,
            protocol: row.protocol,
            base_url: row.base_url,
            api_key: row.api_key,
            categories: serde_json::from_str(&row.categories).unwrap_or_default(),
            enable: row.enable,
            priority: row.priority,
            app_profile_id: row.app_profile_id,
            added: row.added,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}
