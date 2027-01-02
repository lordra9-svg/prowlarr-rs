use async_trait::async_trait;
use sqlx::SqlitePool;

use super::map_sqlx;
use super::rows::AppIndexerMapRow;
use crate::models::AppIndexerMap;
use crate::repositories::{AppIndexerMapRepository, RepositoryError};

pub struct SqliteAppIndexerMapRepository {
    pool: SqlitePool,
}

impl SqliteAppIndexerMapRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl AppIndexerMapRepository for SqliteAppIndexerMapRepository {
    async fn list_for_app(&self, app_id: i64) -> Result<Vec<AppIndexerMap>, RepositoryError> {
        let rows = sqlx::query_as::<_, AppIndexerMapRow>(
            "SELECT id, app_id, indexer_id, remote_indexer_id, remote_indexer_name, destination,
                    prowlarr_url
             FROM app_indexer_map WHERE app_id = ? ORDER BY id",
        )
        .bind(app_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(rows.into_iter().map(AppIndexerMap::from).collect())
    }

    async fn upsert(
        &self,
        app_id: i64,
        indexer_id: i64,
        remote_indexer_id: i64,
        remote_indexer_name: &str,
        destination: &str,
        prowlarr_url: &str,
    ) -> Result<AppIndexerMap, RepositoryError> {
        let row = sqlx::query_as::<_, AppIndexerMapRow>(
            "INSERT INTO app_indexer_map
                (app_id, indexer_id, remote_indexer_id, remote_indexer_name, destination,
                 prowlarr_url)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(app_id, indexer_id) DO UPDATE SET
                remote_indexer_id = excluded.remote_indexer_id,
                remote_indexer_name = excluded.remote_indexer_name,
                destination = excluded.destination,
                prowlarr_url = excluded.prowlarr_url
             RETURNING id, app_id, indexer_id, remote_indexer_id, remote_indexer_name, destination,
                       prowlarr_url",
        )
        .bind(app_id)
        .bind(indexer_id)
        .bind(remote_indexer_id)
        .bind(remote_indexer_name)
        .bind(destination)
        .bind(prowlarr_url)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.into())
    }

    async fn delete(&self, id: i64) -> Result<bool, RepositoryError> {
        let result = sqlx::query("DELETE FROM app_indexer_map WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx)?;

        Ok(result.rows_affected() > 0)
    }
}
