use std::sync::Arc;

use time::OffsetDateTime;

use crate::services::{AuthService, IndexerService};

#[derive(Clone)]
pub struct AppState {
    pub indexers: Arc<IndexerService>,
    pub auth: Arc<AuthService>,
    pub started_at: OffsetDateTime,
    pub migration_version: i32,
}

impl AppState {
    pub fn new(
        indexers: Arc<IndexerService>,
        auth: Arc<AuthService>,
        started_at: OffsetDateTime,
        migration_version: i32,
    ) -> Self {
        Self {
            indexers,
            auth,
            started_at,
            migration_version,
        }
    }
}
