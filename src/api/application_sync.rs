use axum::Json;
use axum::extract::State;
use serde::Deserialize;

use crate::AppState;
use crate::error::ApiError;
use crate::services::ApplicationSyncSummary;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationSyncRequest {
    #[serde(default)]
    pub force_sync: bool,
}

pub async fn sync(
    State(state): State<AppState>,
    request: Option<Json<ApplicationSyncRequest>>,
) -> Result<Json<ApplicationSyncSummary>, ApiError> {
    let force_sync = request
        .map(|Json(request)| request.force_sync)
        .unwrap_or(false);
    Ok(Json(state.application_sync.sync(force_sync).await?))
}
