use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use time::OffsetDateTime;

use crate::AppState;
use crate::indexer_proxy;
use crate::models::Indexer;
use crate::services::ServiceError;
use crate::services::indexer_status::{disabled_message, retry_after_seconds};

pub async fn newznab(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let api_key = match authorize(&state, &headers, &params).await {
        Ok(api_key) => api_key,
        Err(response) => return response,
    };
    let indexer = match enabled_indexer(&state, id).await {
        Ok(indexer) => indexer,
        Err(response) => return response,
    };
    let now = OffsetDateTime::now_utc();
    if let Some(response) = blocked_response(&state, id, now).await {
        return response;
    }

    let Some(request_type) = params
        .get("t")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    else {
        return xml_response(
            StatusCode::BAD_REQUEST,
            indexer_proxy::error_xml(200, "Missing parameter (t)"),
        );
    };

    match request_type {
        "caps" => xml_response(StatusCode::OK, indexer_proxy::caps_xml(&indexer)),
        "search" | "tvsearch" | "movie" | "music" | "book" => {
            let query = ["q", "artist", "author", "album", "title"]
                .iter()
                .find_map(|key| {
                    params
                        .get(*key)
                        .map(|value| value.trim())
                        .filter(|value| !value.is_empty())
                });
            let limit = match params.get("limit") {
                Some(raw) => match raw.trim().parse::<u32>() {
                    Ok(limit) if (1..=1000).contains(&limit) => limit,
                    _ => {
                        return xml_response(
                            StatusCode::BAD_REQUEST,
                            indexer_proxy::error_xml(201, "Incorrect parameter (limit)"),
                        );
                    }
                },
                None => 100,
            };
            let offset = match params.get("offset") {
                Some(raw) => match raw.trim().parse::<u32>() {
                    Ok(offset) if offset <= 100_000 => offset,
                    _ => {
                        return xml_response(
                            StatusCode::BAD_REQUEST,
                            indexer_proxy::error_xml(201, "Incorrect parameter (offset)"),
                        );
                    }
                },
                None => 0,
            };
            let requested_categories = match params.get("cat") {
                Some(raw) => match parse_categories(raw) {
                    Some(categories) => categories,
                    None => {
                        return xml_response(
                            StatusCode::BAD_REQUEST,
                            indexer_proxy::error_xml(201, "Incorrect parameter (cat)"),
                        );
                    }
                },
                None => Vec::new(),
            };

            let result = state
                .indexers
                .search_proxy(id, query, Some(limit), Some(offset), &requested_categories)
                .await;
            match result {
                Ok(outcome) => {
                    // Render with the same indexer snapshot the search was issued with, so a
                    // concurrent key rotation cannot make sanitization check a different key
                    // than the one sent upstream.
                    let render_indexer = outcome.indexer.as_ref().unwrap_or(&indexer);
                    let releases = outcome
                        .releases
                        .into_iter()
                        .filter(|release| {
                            indexer_proxy::matches_categories(release, &requested_categories)
                        })
                        .collect::<Vec<_>>();
                    if let Some(response) =
                        blocked_response_after_search(&state, id, OffsetDateTime::now_utc()).await
                    {
                        return response;
                    }
                    let proxy_base = proxy_base_url(&state, &headers).unwrap_or_default();
                    xml_response(
                        StatusCode::OK,
                        indexer_proxy::releases_xml(
                            render_indexer,
                            &releases,
                            &proxy_base,
                            &api_key,
                        ),
                    )
                }
                Err(error) => {
                    if let Some(response) =
                        blocked_response_after_search(&state, id, OffsetDateTime::now_utc()).await
                    {
                        return response;
                    }
                    proxy_error(error)
                }
            }
        }
        other => xml_response(
            StatusCode::BAD_REQUEST,
            indexer_proxy::error_xml(202, &format!("No such function ({other})")),
        ),
    }
}

pub async fn download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let _api_key = match authorize(&state, &headers, &params).await {
        Ok(api_key) => api_key,
        Err(response) => return response,
    };
    let indexer = match enabled_indexer(&state, id).await {
        Ok(indexer) => indexer,
        Err(response) => return response,
    };
    if let Some(response) = blocked_response(&state, id, OffsetDateTime::now_utc()).await {
        return response;
    }
    // The service re-checks the backoff window after acquiring a download slot and returns
    // 429 if the indexer became blocked while this request waited.
    let Some(link) = params
        .get("link")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return xml_response(
            StatusCode::BAD_REQUEST,
            indexer_proxy::error_xml(201, "Missing parameter (link)"),
        );
    };

    match state.indexers.download(&indexer, link).await {
        Ok(file) => {
            let (content_type, extension) = if indexer.protocol == "torrent" {
                ("application/x-bittorrent", "torrent")
            } else {
                ("application/x-nzb", "nzb")
            };
            let disposition = format!(
                "attachment; filename=\"prowlarr-{}.{extension}\"",
                indexer.id
            );
            let mut response = (StatusCode::OK, file.bytes).into_response();
            let headers = response.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            headers.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&disposition)
                    .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
            );
            headers.insert(
                "x-content-type-options",
                HeaderValue::from_static("nosniff"),
            );
            response
        }
        Err(error) => proxy_error(error),
    }
}

fn api_key<'a>(headers: &'a HeaderMap, params: &'a HashMap<String, String>) -> Option<&'a str> {
    params
        .get("apikey")
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            headers
                .get("x-api-key")
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.is_empty())
        })
}

async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    params: &HashMap<String, String>,
) -> Result<String, Response> {
    let Some(provided) = api_key(headers, params) else {
        return Err(unauthorized());
    };
    match state.auth.authenticate_api_key(provided).await {
        Ok(true) => Ok(provided.to_string()),
        Ok(false) => Err(unauthorized()),
        Err(_) => Err(xml_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            indexer_proxy::error_xml(900, "Authentication unavailable"),
        )),
    }
}

async fn blocked_response(state: &AppState, id: i64, now: OffsetDateTime) -> Option<Response> {
    match state.indexer_statuses.blocked_until(id, now).await {
        Ok(deadline) => deadline.map(|deadline| blocked_xml(deadline, now)),
        Err(error) => {
            tracing::warn!(indexer_id = id, %error, "could not load indexer status");
            Some(xml_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                indexer_proxy::error_xml(900, "Could not load indexer status"),
            ))
        }
    }
}

/// Post-search block check: returns 429 when the indexer became blocked while the search ran,
/// but a status-lookup failure must not replace completed search results or mask the error.
async fn blocked_response_after_search(
    state: &AppState,
    id: i64,
    now: OffsetDateTime,
) -> Option<Response> {
    match state.indexer_statuses.blocked_until(id, now).await {
        Ok(deadline) => deadline.map(|deadline| blocked_xml(deadline, now)),
        Err(error) => {
            tracing::warn!(indexer_id = id, %error, "could not load indexer status after search");
            None
        }
    }
}

fn blocked_xml(deadline: OffsetDateTime, now: OffsetDateTime) -> Response {
    let retry_after = retry_after_seconds(deadline, now);
    let mut response = xml_response(
        StatusCode::TOO_MANY_REQUESTS,
        indexer_proxy::error_xml(429, &disabled_message(deadline)),
    );
    if retry_after > 0
        && let Ok(value) = HeaderValue::from_str(&retry_after.to_string())
    {
        response.headers_mut().insert("retry-after", value);
    }
    response
}

async fn enabled_indexer(state: &AppState, id: i64) -> Result<Indexer, Response> {
    let indexer = match state.indexers.get(id).await {
        Ok(indexer) => indexer,
        Err(ServiceError::NotFound(_)) => {
            return Err(xml_response(
                StatusCode::NOT_FOUND,
                indexer_proxy::error_xml(100, "Indexer Not Found"),
            ));
        }
        Err(_) => {
            return Err(xml_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                indexer_proxy::error_xml(900, "Could not load indexer"),
            ));
        }
    };
    if !indexer.enable {
        return Err(xml_response(
            StatusCode::GONE,
            indexer_proxy::error_xml(410, "Indexer is disabled"),
        ));
    }
    Ok(indexer)
}

fn proxy_base_url(state: &AppState, headers: &HeaderMap) -> Option<String> {
    if let Some(configured) = state.external_url.as_deref() {
        let parsed = url::Url::parse(configured.trim()).ok()?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return None;
        }
        return Some(parsed.to_string().trim_end_matches('/').to_string());
    }
    let host = headers.get(header::HOST)?.to_str().ok()?.trim();
    if host.is_empty()
        || host.len() > 255
        || host.chars().any(|character| {
            character.is_whitespace() || matches!(character, '/' | '\\' | '@' | '?' | '#')
        })
    {
        return None;
    }
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| matches!(*value, "http" | "https"))
        .unwrap_or("http");
    Some(format!("{scheme}://{host}"))
}

fn parse_categories(raw: &str) -> Option<Vec<i32>> {
    let mut categories = Vec::new();
    for part in raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        match part.parse::<i32>() {
            Ok(value) if value >= 0 => categories.push(value),
            _ => return None,
        }
    }
    Some(categories)
}

fn unauthorized() -> Response {
    xml_response(
        StatusCode::UNAUTHORIZED,
        indexer_proxy::error_xml(100, "Incorrect user credentials"),
    )
}

fn proxy_error(error: ServiceError) -> Response {
    match error {
        ServiceError::Validation(errors) => {
            let message = errors
                .first()
                .map(|error| error.error_message.clone())
                .unwrap_or_else(|| "Invalid search request".to_string());
            xml_response(
                StatusCode::BAD_REQUEST,
                indexer_proxy::error_xml(201, &message),
            )
        }
        ServiceError::BadRequest(message) => xml_response(
            StatusCode::BAD_REQUEST,
            indexer_proxy::error_xml(201, &message),
        ),
        ServiceError::BadGateway(message) => xml_response(
            StatusCode::BAD_GATEWAY,
            indexer_proxy::error_xml(900, &message),
        ),
        ServiceError::Gone(message) => {
            xml_response(StatusCode::GONE, indexer_proxy::error_xml(410, &message))
        }
        ServiceError::TooManyRequests {
            message,
            retry_after,
        } => {
            let mut response = xml_response(
                StatusCode::TOO_MANY_REQUESTS,
                indexer_proxy::error_xml(429, &message),
            );
            if let Some(seconds) = retry_after
                .map(|duration| duration.as_secs())
                .filter(|seconds| *seconds > 0)
                && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
            {
                response.headers_mut().insert("retry-after", value);
            }
            response
        }
        ServiceError::NotFound(_) => xml_response(
            StatusCode::NOT_FOUND,
            indexer_proxy::error_xml(100, "Indexer Not Found"),
        ),
        _ => xml_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            indexer_proxy::error_xml(900, "Search failed"),
        ),
    }
}

fn xml_response(status: StatusCode, body: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        body,
    )
        .into_response()
}
