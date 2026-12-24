use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::AppState;
use crate::api::dto::IndexerInputDto;
use crate::api::indexer_resource::{IndexerResource, implementation_schema};
use crate::error::ApiError;

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<IndexerResource>>, ApiError> {
    let indexers = state.indexers.list().await?;
    Ok(Json(indexers.iter().map(IndexerResource::from).collect()))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<IndexerResource>, ApiError> {
    let indexer = state.indexers.get(id).await?;
    Ok(Json(IndexerResource::from(&indexer)))
}

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<IndexerInputDto>,
) -> Result<Response, ApiError> {
    let indexer = state.indexers.create(input.into()).await?;
    let resource = IndexerResource::from(&indexer);
    let location = format!("/api/v1/indexer/{}", indexer.id);

    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource),
    )
        .into_response())
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(input): Json<IndexerInputDto>,
) -> Result<Response, ApiError> {
    let indexer = state.indexers.update(id, input.into()).await?;
    let resource = IndexerResource::from(&indexer);
    let location = format!("/api/v1/indexer/{}", indexer.id);

    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        Json(resource),
    )
        .into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.indexers.delete(id).await?;
    Ok(StatusCode::OK)
}

pub async fn test_config(
    State(state): State<AppState>,
    Json(input): Json<IndexerInputDto>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.indexers.validate_test(input.into())?;
    Ok(Json(json!({
        "valid": true,
        "tested": false,
        "message": "Configuration is valid; network connectivity testing is not implemented yet."
    })))
}

pub async fn schema() -> Json<serde_json::Value> {
    Json(implementation_schema())
}
