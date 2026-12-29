use std::time::Duration;

use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::services::ServiceError;
use crate::services::ValidationError;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("validation failed")]
    Validation(Vec<ValidationError>),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("not implemented: {0}")]
    NotImplemented(String),
    #[error("bad gateway: {0}")]
    BadGateway(String),
    #[error("gone: {0}")]
    Gone(String),
    #[error("too many requests: {message}")]
    TooManyRequests {
        message: String,
        retry_after: Option<Duration>,
    },
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<ServiceError> for ApiError {
    fn from(error: ServiceError) -> Self {
        match error {
            ServiceError::NotFound(message) => Self::NotFound(message),
            ServiceError::BadRequest(message) => Self::BadRequest(message),
            ServiceError::Validation(errors) => Self::Validation(errors),
            ServiceError::Conflict(message) => Self::Conflict(message),
            ServiceError::NotImplemented(message) => Self::NotImplemented(message),
            ServiceError::BadGateway(message) => Self::BadGateway(message),
            ServiceError::Gone(message) => Self::Gone(message),
            ServiceError::TooManyRequests {
                message,
                retry_after,
            } => Self::TooManyRequests {
                message,
                retry_after,
            },
            ServiceError::Unauthorized(message) => Self::Unauthorized(message),
            ServiceError::Internal(error) => Self::Internal(error),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let Self::Validation(errors) = self {
            return (StatusCode::BAD_REQUEST, Json(errors)).into_response();
        }

        let status = match &self {
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Validation(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::NotImplemented(_) => StatusCode::NOT_IMPLEMENTED,
            Self::BadGateway(_) => StatusCode::BAD_GATEWAY,
            Self::Gone(_) => StatusCode::GONE,
            Self::TooManyRequests { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };

        let message = match &self {
            Self::Internal(error) => {
                tracing::error!(error = ?error, "internal API error");
                "Internal Server Error".to_string()
            }
            Self::TooManyRequests { message, .. } => message.clone(),
            other => other.to_string(),
        };
        let retry_after = match &self {
            Self::TooManyRequests { retry_after, .. } => *retry_after,
            _ => None,
        };

        let mut response = (status, Json(json!({ "message": message }))).into_response();
        if let Some(seconds) = retry_after
            .map(|duration| duration.as_secs())
            .filter(|seconds| *seconds > 0)
            && let Ok(value) = header::HeaderValue::from_str(&seconds.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}
