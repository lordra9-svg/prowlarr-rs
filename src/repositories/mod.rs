use async_trait::async_trait;

use crate::models::{AppIndexerMap, Application, Indexer, IndexerStatus};

pub mod auth;
pub mod sqlite;

#[derive(Debug, thiserror::Error)]
pub enum RepositoryError {
    #[error("not found")]
    NotFound,
    #[error("conflict")]
    Conflict,
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

pub struct IndexerFields {
    pub name: String,
    pub implementation: String,
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    pub categories: Vec<i32>,
    pub enable: bool,
    pub priority: i32,
    pub app_profile_id: i64,
    pub tags: Vec<i32>,
}

#[derive(Debug)]
pub struct ApplicationFields {
    pub name: String,
    pub implementation: String,
    pub base_url: String,
    pub api_key: String,
    pub prowlarr_url: String,
    pub sync_level: String,
    pub sync_categories: Vec<i32>,
    pub tags: Vec<i32>,
}

#[async_trait]
pub trait ApplicationRepository: Send + Sync {
    async fn list(&self) -> Result<Vec<Application>, RepositoryError>;
    async fn get(&self, id: i64) -> Result<Option<Application>, RepositoryError>;
    async fn create(
        &self,
        fields: ApplicationFields,
        added: String,
        created_at: String,
        updated_at: String,
    ) -> Result<Application, RepositoryError>;
    async fn update(
        &self,
        id: i64,
        fields: ApplicationFields,
        expected_version: i64,
        updated_at: String,
    ) -> Result<Option<Application>, RepositoryError>;
    async fn delete(&self, id: i64) -> Result<bool, RepositoryError>;
}

#[async_trait]
pub trait AppIndexerMapRepository: Send + Sync {
    async fn list_for_app(&self, app_id: i64) -> Result<Vec<AppIndexerMap>, RepositoryError>;
    async fn upsert(
        &self,
        app_id: i64,
        indexer_id: i64,
        remote_indexer_id: i64,
        remote_indexer_name: &str,
        destination: &str,
        prowlarr_url: &str,
    ) -> Result<AppIndexerMap, RepositoryError>;
    async fn delete(&self, id: i64) -> Result<bool, RepositoryError>;
}

#[async_trait]
pub trait IndexerRepository: Send + Sync {
    async fn list(&self) -> Result<Vec<Indexer>, RepositoryError>;
    async fn get(&self, id: i64) -> Result<Option<Indexer>, RepositoryError>;
    async fn create(
        &self,
        fields: IndexerFields,
        added: String,
        created_at: String,
        updated_at: String,
    ) -> Result<Indexer, RepositoryError>;
    async fn update(
        &self,
        id: i64,
        fields: IndexerFields,
        expected_version: i64,
        updated_at: String,
    ) -> Result<Option<Indexer>, RepositoryError>;
    async fn delete(&self, id: i64) -> Result<bool, RepositoryError>;
}

/// Indexer configuration captured when a saved-indexer test started. Status updates from
/// that test only apply while the saved row still matches this snapshot atomically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexerConfigSnapshot {
    pub id: i64,
    pub version: i64,
    pub implementation: String,
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
}

impl IndexerConfigSnapshot {
    pub fn from_indexer(indexer: &Indexer) -> Self {
        Self {
            id: indexer.id,
            version: indexer.version,
            implementation: indexer.implementation.clone(),
            protocol: indexer.protocol.clone(),
            base_url: indexer.base_url.clone(),
            api_key: indexer.api_key.clone(),
        }
    }
}

#[async_trait]
pub trait IndexerStatusRepository: Send + Sync {
    async fn list(&self) -> Result<Vec<IndexerStatus>, RepositoryError>;
    async fn get_by_indexer(
        &self,
        indexer_id: i64,
    ) -> Result<Option<IndexerStatus>, RepositoryError>;
    async fn upsert(&self, status: &IndexerStatus) -> Result<IndexerStatus, RepositoryError>;
    /// Upsert only when the saved indexer row still has the snapshot's version and
    /// implementation, protocol, base URL and API key. Returns whether a row was written.
    async fn upsert_if_indexer_matches(
        &self,
        status: &IndexerStatus,
        expected: &IndexerConfigSnapshot,
    ) -> Result<bool, RepositoryError>;
    async fn delete_by_indexer(&self, indexer_id: i64) -> Result<bool, RepositoryError>;
}
