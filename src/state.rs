use std::sync::Arc;

use time::OffsetDateTime;

use crate::services::{ApplicationService, ApplicationSyncService, AuthService, IndexerService};

#[derive(Clone)]
pub struct AppState {
    pub indexers: Arc<IndexerService>,
    pub applications: Arc<ApplicationService>,
    pub application_sync: Arc<ApplicationSyncService>,
    pub auth: Arc<AuthService>,
    pub started_at: OffsetDateTime,
    pub migration_version: i32,
    pub external_url: Option<String>,
}

impl AppState {
    pub fn new(
        indexers: Arc<IndexerService>,
        applications: Arc<ApplicationService>,
        application_sync: Arc<ApplicationSyncService>,
        auth: Arc<AuthService>,
        started_at: OffsetDateTime,
        migration_version: i32,
    ) -> Self {
        Self {
            indexers,
            applications,
            application_sync,
            auth,
            started_at,
            migration_version,
            external_url: None,
        }
    }

    pub fn with_external_url(mut self, external_url: Option<String>) -> Self {
        self.external_url = external_url;
        self
    }
}
