use sqlx::FromRow;

use crate::models::{AppIndexerMap, Application, Indexer, IndexerStatus};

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
    pub tags: String,
    pub added: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(FromRow)]
pub struct ApplicationRow {
    pub id: i64,
    pub version: i64,
    pub name: String,
    pub implementation: String,
    pub base_url: String,
    pub api_key: String,
    pub prowlarr_url: String,
    pub sync_level: String,
    pub sync_categories: String,
    pub tags: String,
    pub added: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(FromRow)]
pub struct AppIndexerMapRow {
    pub id: i64,
    pub app_id: i64,
    pub indexer_id: i64,
    pub remote_indexer_id: i64,
    pub remote_indexer_name: String,
    pub destination: String,
    pub prowlarr_url: String,
}

impl From<AppIndexerMapRow> for AppIndexerMap {
    fn from(row: AppIndexerMapRow) -> Self {
        Self {
            id: row.id,
            app_id: row.app_id,
            indexer_id: row.indexer_id,
            remote_indexer_id: row.remote_indexer_id,
            remote_indexer_name: row.remote_indexer_name,
            destination: row.destination,
            prowlarr_url: row.prowlarr_url,
        }
    }
}

impl From<ApplicationRow> for Application {
    fn from(row: ApplicationRow) -> Self {
        Self {
            id: row.id,
            version: row.version,
            name: row.name,
            implementation: row.implementation,
            base_url: row.base_url,
            api_key: row.api_key,
            prowlarr_url: row.prowlarr_url,
            sync_level: row.sync_level,
            sync_categories: serde_json::from_str(&row.sync_categories).unwrap_or_default(),
            tags: serde_json::from_str(&row.tags).unwrap_or_default(),
            added: row.added,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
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
            tags: serde_json::from_str(&row.tags).unwrap_or_default(),
            added: row.added,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(FromRow)]
pub struct IndexerStatusRow {
    pub id: i64,
    pub indexer_id: i64,
    pub initial_failure: Option<String>,
    pub most_recent_failure: Option<String>,
    pub escalation_level: i32,
    pub disabled_till: Option<String>,
}

impl From<IndexerStatusRow> for IndexerStatus {
    fn from(row: IndexerStatusRow) -> Self {
        Self {
            id: row.id,
            indexer_id: row.indexer_id,
            initial_failure: row.initial_failure,
            most_recent_failure: row.most_recent_failure,
            escalation_level: row.escalation_level,
            disabled_till: row.disabled_till,
        }
    }
}
