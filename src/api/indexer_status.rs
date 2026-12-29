use axum::Json;
use axum::extract::State;

use crate::AppState;
use crate::api::indexer_status_resource::IndexerStatusResource;
use crate::error::ApiError;

pub async fn list(
    State(state): State<AppState>,
) -> Result<Json<Vec<IndexerStatusResource>>, ApiError> {
    let blocked = state.indexer_statuses.blocked().await?;
    Ok(Json(
        blocked.iter().map(IndexerStatusResource::from).collect(),
    ))
}
