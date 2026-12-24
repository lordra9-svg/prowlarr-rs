use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;

use crate::AppState;
use crate::api::release_resource::ReleaseResource;
use crate::error::ApiError;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    pub query: Option<String>,
    pub indexer_ids: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

pub async fn search(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Vec<ReleaseResource>>, ApiError> {
    let results = state
        .indexers
        .search(
            query.query.as_deref(),
            query.indexer_ids.as_deref(),
            query.limit,
            query.offset,
        )
        .await?;

    Ok(Json(
        results.into_iter().map(ReleaseResource::from).collect(),
    ))
}
