use serde::Serialize;

use crate::models::IndexerStatus;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexerStatusResource {
    pub id: i64,
    pub indexer_id: i64,
    pub disabled_till: Option<String>,
    pub most_recent_failure: Option<String>,
    pub initial_failure: Option<String>,
}

impl From<&IndexerStatus> for IndexerStatusResource {
    fn from(status: &IndexerStatus) -> Self {
        Self {
            id: status.id,
            indexer_id: status.indexer_id,
            disabled_till: status.disabled_till.clone(),
            most_recent_failure: status.most_recent_failure.clone(),
            initial_failure: status.initial_failure.clone(),
        }
    }
}
