use async_trait::async_trait;
use sqlx::SqlitePool;

use super::map_sqlx;
use super::rows::ApplicationRow;
use crate::models::Application;
use crate::repositories::{ApplicationFields, ApplicationRepository, RepositoryError};

pub struct SqliteApplicationRepository {
    pool: SqlitePool,
}

impl SqliteApplicationRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ApplicationRepository for SqliteApplicationRepository {
    async fn list(&self) -> Result<Vec<Application>, RepositoryError> {
        let rows = sqlx::query_as::<_, ApplicationRow>(
            "SELECT id, version, name, implementation, base_url, api_key, prowlarr_url,
                    sync_level, sync_categories, tags, added, created_at, updated_at
             FROM application ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(rows.into_iter().map(Application::from).collect())
    }

    async fn get(&self, id: i64) -> Result<Option<Application>, RepositoryError> {
        let row = sqlx::query_as::<_, ApplicationRow>(
            "SELECT id, version, name, implementation, base_url, api_key, prowlarr_url,
                    sync_level, sync_categories, tags, added, created_at, updated_at
             FROM application WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.map(Application::from))
    }

    async fn create(
        &self,
        fields: ApplicationFields,
        added: String,
        created_at: String,
        updated_at: String,
    ) -> Result<Application, RepositoryError> {
        let sync_categories =
            serde_json::to_string(&fields.sync_categories).unwrap_or_else(|_| "[]".to_string());
        let tags = serde_json::to_string(&fields.tags).unwrap_or_else(|_| "[]".to_string());
        let row = sqlx::query_as::<_, ApplicationRow>(
            "INSERT INTO application
                (name, implementation, base_url, api_key, prowlarr_url, sync_level,
                 sync_categories, tags, added, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             RETURNING id, version, name, implementation, base_url, api_key, prowlarr_url,
                       sync_level, sync_categories, tags, added, created_at, updated_at",
        )
        .bind(fields.name)
        .bind(fields.implementation)
        .bind(fields.base_url)
        .bind(fields.api_key)
        .bind(fields.prowlarr_url)
        .bind(fields.sync_level)
        .bind(sync_categories)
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
        fields: ApplicationFields,
        expected_version: i64,
        updated_at: String,
    ) -> Result<Option<Application>, RepositoryError> {
        let sync_categories =
            serde_json::to_string(&fields.sync_categories).unwrap_or_else(|_| "[]".to_string());
        let tags = serde_json::to_string(&fields.tags).unwrap_or_else(|_| "[]".to_string());
        let row = sqlx::query_as::<_, ApplicationRow>(
            "UPDATE application
             SET name = ?, implementation = ?, base_url = ?, api_key = ?, prowlarr_url = ?,
                 sync_level = ?, sync_categories = ?, tags = ?, updated_at = ?,
                 version = version + 1
             WHERE id = ? AND version = ?
             RETURNING id, version, name, implementation, base_url, api_key, prowlarr_url,
                       sync_level, sync_categories, tags, added, created_at, updated_at",
        )
        .bind(fields.name)
        .bind(fields.implementation)
        .bind(fields.base_url)
        .bind(fields.api_key)
        .bind(fields.prowlarr_url)
        .bind(fields.sync_level)
        .bind(sync_categories)
        .bind(tags)
        .bind(updated_at)
        .bind(id)
        .bind(expected_version)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.map(Application::from))
    }

    async fn delete(&self, id: i64) -> Result<bool, RepositoryError> {
        let result = sqlx::query("DELETE FROM application WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx)?;

        Ok(result.rows_affected() > 0)
    }
}
