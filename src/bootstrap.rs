use std::sync::Arc;

use sqlx::SqlitePool;
use time::OffsetDateTime;

use crate::repositories::AppIndexerMapRepository;
use crate::repositories::ApplicationRepository;
use crate::repositories::IndexerRepository;
use crate::repositories::auth::AuthRepository;
use crate::repositories::sqlite::{
    SqliteAppIndexerMapRepository, SqliteApplicationRepository, SqliteAuthRepository,
    SqliteIndexerRepository,
};
use crate::services::{ApplicationService, ApplicationSyncService, AuthService, IndexerService};
use crate::state::AppState;

pub async fn sqlite_state(
    pool: SqlitePool,
    api_key: Option<String>,
    secure_cookies: bool,
) -> AppState {
    let migration_version =
        sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await
            .unwrap_or(0) as i32;
    let indexer_repository: Arc<dyn IndexerRepository> =
        Arc::new(SqliteIndexerRepository::new(pool.clone()));
    let application_repository: Arc<dyn ApplicationRepository> =
        Arc::new(SqliteApplicationRepository::new(pool.clone()));
    let mapping_repository: Arc<dyn AppIndexerMapRepository> =
        Arc::new(SqliteAppIndexerMapRepository::new(pool.clone()));
    let auth_repository: Arc<dyn AuthRepository> = Arc::new(SqliteAuthRepository::new(pool));

    let indexers = Arc::new(IndexerService::new(indexer_repository.clone()));
    let applications = Arc::new(ApplicationService::new(application_repository.clone()));
    let auth = Arc::new(AuthService::new(auth_repository, api_key, secure_cookies));
    let application_sync = Arc::new(ApplicationSyncService::new(
        application_repository,
        indexer_repository,
        mapping_repository,
        auth.clone(),
    ));

    AppState::new(
        indexers,
        applications,
        application_sync,
        auth,
        OffsetDateTime::now_utc(),
        migration_version,
    )
}
