use crate::AppState;
use crate::api::application_resource::{ApplicationResource, application_schema};
use crate::api::dto::ApplicationInputDto;
use crate::error::ApiError;
use crate::services::applications::ApplicationInput;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

pub async fn list(
    State(state): State<AppState>,
) -> Result<Json<Vec<ApplicationResource>>, ApiError> {
    let applications = state.applications.list().await?;
    Ok(Json(
        applications.iter().map(ApplicationResource::from).collect(),
    ))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<ApplicationResource>, ApiError> {
    let application = state.applications.get(id).await?;
    Ok(Json(ApplicationResource::from(&application)))
}

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<ApplicationInputDto>,
) -> Result<Response, ApiError> {
    let application = state
        .applications
        .create(ApplicationInput::try_from(input)?)
        .await?;
    let resource = ApplicationResource::from(&application);
    let location = format!("/api/v1/applications/{}", application.id);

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
    Json(input): Json<ApplicationInputDto>,
) -> Result<Response, ApiError> {
    let application = state
        .applications
        .update(id, ApplicationInput::try_from(input)?)
        .await?;
    let resource = ApplicationResource::from(&application);
    let location = format!("/api/v1/applications/{}", application.id);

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
    state.applications.delete(id).await?;
    Ok(StatusCode::OK)
}

pub async fn test_config(
    State(state): State<AppState>,
    Json(input): Json<ApplicationInputDto>,
) -> Result<Json<crate::services::ApplicationTestResult>, ApiError> {
    Ok(Json(
        state
            .applications
            .test_config(ApplicationInput::try_from(input)?)
            .await?,
    ))
}

pub async fn schema() -> Json<serde_json::Value> {
    Json(application_schema())
}
