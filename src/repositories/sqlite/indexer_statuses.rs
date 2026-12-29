use async_trait::async_trait;
use sqlx::SqlitePool;

use super::map_sqlx;
use super::rows::IndexerStatusRow;
use crate::models::IndexerStatus;
use crate::repositories::{IndexerStatusRepository, RepositoryError};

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

    async fn delete_by_indexer(&self, indexer_id: i64) -> Result<bool, RepositoryError> {
        let result = sqlx::query("DELETE FROM indexer_status WHERE indexer_id = ?")
            .bind(indexer_id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx)?;

        Ok(result.rows_affected() > 0)
    }
}
