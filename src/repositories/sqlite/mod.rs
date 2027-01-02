mod app_indexer_maps;
mod applications;
mod auth;
mod indexer_statuses;
mod indexers;
mod rows;

pub use app_indexer_maps::SqliteAppIndexerMapRepository;
pub use applications::SqliteApplicationRepository;
pub use auth::SqliteAuthRepository;
pub use indexer_statuses::SqliteIndexerStatusRepository;
pub use indexers::SqliteIndexerRepository;

use crate::repositories::RepositoryError;

pub(crate) fn map_sqlx(error: sqlx::Error) -> RepositoryError {
    match &error {
        sqlx::Error::RowNotFound => RepositoryError::NotFound,
        sqlx::Error::Database(database_error) if database_error.is_unique_violation() => {
            RepositoryError::Conflict
        }
        _ => RepositoryError::Internal(error.into()),
    }
}
