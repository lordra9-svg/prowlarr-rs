use axum::Json;
use axum::extract::State;

use crate::AppState;
use crate::error::ApiError;
use crate::services::indexer_health::{self, HealthEntry};

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<HealthEntry>>, ApiError> {
    let entries = indexer_health::evaluate(&state.indexers, &state.indexer_statuses).await?;
    Ok(Json(entries))
}
