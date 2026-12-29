use async_trait::async_trait;
use sqlx::SqlitePool;

use super::map_sqlx;
use super::rows::IndexerStatusRow;
use crate::models::IndexerStatus;
use crate::repositories::{IndexerConfigSnapshot, IndexerStatusRepository, RepositoryError};

pub struct SqliteIndexerStatusRepository {
    pool: SqlitePool,
}

impl SqliteIndexerStatusRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl IndexerStatusRepository for SqliteIndexerStatusRepository {
    async fn list(&self) -> Result<Vec<IndexerStatus>, RepositoryError> {
        let rows = sqlx::query_as::<_, IndexerStatusRow>(
            "SELECT id, indexer_id, initial_failure, most_recent_failure, escalation_level,
                    disabled_till
             FROM indexer_status ORDER BY indexer_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(rows.into_iter().map(IndexerStatus::from).collect())
    }

    async fn get_by_indexer(
        &self,
        indexer_id: i64,
    ) -> Result<Option<IndexerStatus>, RepositoryError> {
        let row = sqlx::query_as::<_, IndexerStatusRow>(
            "SELECT id, indexer_id, initial_failure, most_recent_failure, escalation_level,
                    disabled_till
             FROM indexer_status WHERE indexer_id = ?",
        )
        .bind(indexer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.map(IndexerStatus::from))
    }

    async fn upsert(&self, status: &IndexerStatus) -> Result<IndexerStatus, RepositoryError> {
        let row = sqlx::query_as::<_, IndexerStatusRow>(
            "INSERT INTO indexer_status
                (indexer_id, initial_failure, most_recent_failure, escalation_level,
                 disabled_till)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(indexer_id) DO UPDATE SET
                initial_failure = excluded.initial_failure,
                most_recent_failure = excluded.most_recent_failure,
                escalation_level = excluded.escalation_level,
                disabled_till = excluded.disabled_till
             RETURNING id, indexer_id, initial_failure, most_recent_failure, escalation_level,
                       disabled_till",
        )
        .bind(status.indexer_id)
        .bind(&status.initial_failure)
        .bind(&status.most_recent_failure)
        .bind(status.escalation_level)
        .bind(&status.disabled_till)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(row.into())
    }

    async fn upsert_if_indexer_matches(
        &self,
        status: &IndexerStatus,
        expected: &IndexerConfigSnapshot,
    ) -> Result<bool, RepositoryError> {
        // A single statement keeps the configuration check and the status write atomic.
        let result = sqlx::query(
            "INSERT INTO indexer_status
                (indexer_id, initial_failure, most_recent_failure, escalation_level,
                 disabled_till)
             SELECT ?, ?, ?, ?, ?
             WHERE EXISTS (
                SELECT 1 FROM indexer
                WHERE id = ? AND version = ? AND implementation = ? AND protocol = ?
                  AND base_url = ? AND api_key = ?
             )
             ON CONFLICT(indexer_id) DO UPDATE SET
                initial_failure = excluded.initial_failure,
                most_recent_failure = excluded.most_recent_failure,
                escalation_level = excluded.escalation_level,
                disabled_till = excluded.disabled_till",
        )
        .bind(status.indexer_id)
        .bind(&status.initial_failure)
        .bind(&status.most_recent_failure)
        .bind(status.escalation_level)
        .bind(&status.disabled_till)
        .bind(expected.id)
        .bind(expected.version)
        .bind(&expected.implementation)
        .bind(&expected.protocol)
        .bind(&expected.base_url)
        .bind(&expected.api_key)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx)?;

        Ok(result.rows_affected() > 0)
    }

    async fn delete_by_indexer(&self, indexer_id: i64) -> Result<bool, RepositoryError> {
        let result = sqlx::query("DELETE FROM indexer_status WHERE indexer_id = ?")
            .bind(indexer_id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx)?;

        Ok(result.rows_affected() > 0)
    }
}
