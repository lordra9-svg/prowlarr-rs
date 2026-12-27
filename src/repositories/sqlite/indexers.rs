use async_trait::async_trait;
use sqlx::SqlitePool;

use super::map_sqlx;
use super::rows::IndexerRow;
use crate::models::Indexer;
use crate::repositories::{IndexerFields, IndexerRepository, RepositoryError};

pub struct SqliteIndexerRepository {
    pool: SqlitePool,
}

impl SqliteIndexerRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl IndexerRepository for SqliteIndexerRepository {
    async fn list(&self) -> Result<Vec<Indexer>, RepositoryError> {
        let rows = sqlx::query_as::<_, IndexerRow>(
            "SELECT id, version, name, implementation, protocol, base_url, api_key, categories, enable,
                    priority, app_profile_id, tags, added, created_at, updated_at
             FROM indexer ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(rows.into_iter().map(Indexer::from).collect())
    }

    async fn get(&self, id: i64) -> Result<Option<Indexer>, RepositoryError> {
        let row = sqlx::query_as::<_, IndexerRow>(
            "SELECT id, version, name, implementation, protocol, base_url, api_key, categories, enable,
                    priority, app_profile_id, tags, added, created_at, updated_at
             FROM indexer WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.map(Indexer::from))
    }

    async fn create(
        &self,
        fields: IndexerFields,
        added: String,
        created_at: String,
        updated_at: String,
    ) -> Result<Indexer, RepositoryError> {
        let categories =
            serde_json::to_string(&fields.categories).unwrap_or_else(|_| "[]".to_string());
        let tags = serde_json::to_string(&fields.tags).unwrap_or_else(|_| "[]".to_string());
        let row = sqlx::query_as::<_, IndexerRow>(
            "INSERT INTO indexer
                (name, implementation, protocol, base_url, api_key, categories, enable,
                 priority, app_profile_id, tags, added, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             RETURNING id, version, name, implementation, protocol, base_url, api_key, categories, enable,
                       priority, app_profile_id, tags, added, created_at, updated_at",
        )
        .bind(fields.name)
        .bind(fields.implementation)
        .bind(fields.protocol)
        .bind(fields.base_url)
        .bind(fields.api_key)
        .bind(categories)
        .bind(fields.enable)
        .bind(fields.priority)
        .bind(fields.app_profile_id)
        .bind(tags)
        .bind(added)
        .bind(created_at)
        .bind(updated_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.into())
    }

    async fn update(
        &self,
        id: i64,
        fields: IndexerFields,
        expected_version: i64,
        updated_at: String,
    ) -> Result<Option<Indexer>, RepositoryError> {
        let categories =
            serde_json::to_string(&fields.categories).unwrap_or_else(|_| "[]".to_string());
        let tags = serde_json::to_string(&fields.tags).unwrap_or_else(|_| "[]".to_string());
        let row = sqlx::query_as::<_, IndexerRow>(
            "UPDATE indexer
             SET name = ?, implementation = ?, protocol = ?, base_url = ?, api_key = ?,
                 categories = ?, enable = ?, priority = ?, app_profile_id = ?, tags = ?,
                 updated_at = ?, version = version + 1
             WHERE id = ? AND version = ?
             RETURNING id, version, name, implementation, protocol, base_url, api_key, categories, enable,
                       priority, app_profile_id, tags, added, created_at, updated_at",
        )
        .bind(fields.name)
        .bind(fields.implementation)
        .bind(fields.protocol)
        .bind(fields.base_url)
        .bind(fields.api_key)
        .bind(categories)
        .bind(fields.enable)
        .bind(fields.priority)
        .bind(fields.app_profile_id)
        .bind(tags)
        .bind(updated_at)
        .bind(id)
        .bind(expected_version)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.map(Indexer::from))
    }

    async fn delete(&self, id: i64) -> Result<bool, RepositoryError> {
        let result = sqlx::query("DELETE FROM indexer WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx)?;

        Ok(result.rows_affected() > 0)
    }
}
