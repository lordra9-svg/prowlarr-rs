use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use servarr_secret::is_masked_secret;
use time::OffsetDateTime;

use super::indexer_status::{disabled_message, retry_after_seconds};
use super::{IndexerStatusService, ServiceError, ValidationError, now_rfc3339};
use crate::indexer_search::{self, IndexerRequestError};
use crate::models::{Indexer, Release};
use crate::repositories::{IndexerFields, IndexerRepository, RepositoryError};

#[derive(Debug, Clone, Default)]
pub struct IndexerInput {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub implementation: Option<String>,
    pub protocol: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub categories: Option<Vec<i32>>,
    pub enable: Option<bool>,
    pub priority: Option<i32>,
    pub app_profile_id: Option<i64>,
    pub tags: Option<Vec<i32>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexerTestResult {
    pub valid: bool,
    pub tested: bool,
    pub message: String,
}

#[derive(Debug)]
pub struct DownloadFile {
    pub bytes: Vec<u8>,
}

pub struct ProxySearchResult {
    pub indexer: Option<Indexer>,
    pub releases: Vec<Release>,
}

struct SearchDispatchOutcome {
    releases: Vec<Release>,
    matched_indexers: Vec<Indexer>,
}

pub struct IndexerService {
    repository: Arc<dyn IndexerRepository>,
    statuses: Option<Arc<IndexerStatusService>>,
    client: reqwest::Client,
    search_slots: Arc<tokio::sync::Semaphore>,
    test_slots: Arc<tokio::sync::Semaphore>,
    download_slots: Arc<tokio::sync::Semaphore>,
    #[cfg(test)]
    search_wait_signal: Option<Arc<tokio::sync::Notify>>,
}

/// Failure reported by a search worker, distinguishing upstream failures (which update
/// indexer health) from local scheduling failures.
enum SearchTaskError {
    Request(IndexerRequestError),
    Local(&'static str),
    Skipped,
}

impl fmt::Display for SearchTaskError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request(error) => error.fmt(formatter),
            Self::Local(message) => formatter.write_str(message),
            Self::Skipped => formatter.write_str("indexer is blocked by failure backoff"),
        }
    }
}

impl IndexerService {
    pub fn new(repository: Arc<dyn IndexerRepository>) -> Self {
        Self::build(repository, None)
    }

    pub fn with_status(
        repository: Arc<dyn IndexerRepository>,
        statuses: Arc<IndexerStatusService>,
    ) -> Self {
        Self::build(repository, Some(statuses))
    }

    fn build(
        repository: Arc<dyn IndexerRepository>,
        statuses: Option<Arc<IndexerStatusService>>,
    ) -> Self {
        Self {
            repository,
            statuses,
            client: indexer_search::build_http_client(),
            search_slots: Arc::new(tokio::sync::Semaphore::new(SEARCH_CONCURRENCY)),
            test_slots: Arc::new(tokio::sync::Semaphore::new(TEST_CONCURRENCY)),
            download_slots: Arc::new(tokio::sync::Semaphore::new(DOWNLOAD_CONCURRENCY)),
            #[cfg(test)]
            search_wait_signal: None,
        }
    }

    pub async fn list(&self) -> Result<Vec<Indexer>, ServiceError> {
        Ok(self.repository.list().await?)
    }

    pub async fn get(&self, id: i64) -> Result<Indexer, ServiceError> {
        self.repository
            .get(id)
            .await?
            .ok_or_else(|| ServiceError::NotFound(format!("indexer {id} was not found")))
    }

    pub async fn create(&self, input: IndexerInput) -> Result<Indexer, ServiceError> {
        let fields = validate_create(input)?;
        let now = now_rfc3339();
        match self
            .repository
            .create(fields, now.clone(), now.clone(), now)
            .await
        {
            Ok(indexer) => Ok(indexer),
            Err(RepositoryError::Conflict) => Err(duplicate_name_error()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn update(&self, id: i64, input: IndexerInput) -> Result<Indexer, ServiceError> {
        let existing = self.get(id).await?;
        let implementation_changed = input.implementation.is_some();
        let protocol = if input.protocol.is_some() {
            input.protocol
        } else if implementation_changed {
            None
        } else {
            Some(existing.protocol.clone())
        };
        let destination = input
            .base_url
            .as_deref()
            .map(str::trim)
            .map(|value| value.trim_end_matches('/'))
            .unwrap_or(existing.base_url.as_str())
            .to_string();
        let destination_changed = destination != existing.base_url;
        let key_supplied = input
            .api_key
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty() && !is_masked_secret(value));
        let api_key = match input.api_key {
            Some(value) if is_masked_secret(&value) => existing.api_key.clone(),
            Some(value) => value,
            None => existing.api_key.clone(),
        };
        let resolved = ResolvedFields {
            name: input.name.unwrap_or(existing.name),
            implementation: input.implementation.unwrap_or(existing.implementation),
            protocol,
            base_url: destination,
            api_key,
            categories: input.categories.unwrap_or(existing.categories),
            enable: input.enable.unwrap_or(existing.enable),
            priority: input.priority.unwrap_or(existing.priority),
            app_profile_id: input.app_profile_id.unwrap_or(existing.app_profile_id),
            tags: input.tags.unwrap_or(existing.tags),
        };
        let fields = validate(resolved)?;
        if destination_changed && !key_supplied {
            return Err(ServiceError::Validation(vec![ValidationError::new(
                "apiKey",
                "Enter the API key again when changing the base URL",
            )]));
        }
        match self
            .repository
            .update(id, fields, existing.version, now_rfc3339())
            .await
        {
            Ok(Some(indexer)) => Ok(indexer),
            Ok(None) => {
                if self.repository.get(id).await?.is_some() {
                    Err(ServiceError::Conflict(
                        "indexer was changed by another request; reload and try again".to_string(),
                    ))
                } else {
                    Err(ServiceError::NotFound(format!(
                        "indexer {id} was not found"
                    )))
                }
            }
            Err(RepositoryError::Conflict) => Err(duplicate_name_error()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn delete(&self, id: i64) -> Result<(), ServiceError> {
        if self.repository.delete(id).await? {
            if let Some(statuses) = &self.statuses
                && let Err(error) = statuses.delete_for_indexer(id).await
            {
                tracing::warn!(indexer_id = id, %error, "could not delete indexer status");
            }
            Ok(())
        } else {
            Err(ServiceError::NotFound(format!(
                "indexer {id} was not found"
            )))
        }
    }

    /// Validate configuration and, for Newznab/Torznab, test the remote capabilities endpoint.
    pub async fn test_config(
        &self,
        input: IndexerInput,
    ) -> Result<IndexerTestResult, ServiceError> {
        let input_id = input.id.filter(|id| *id > 0);
        let fields = validate_create(input)?;
        // Only a test of the saved configuration itself may update that indexer's status.
        let saved = match input_id {
            Some(id) => self.repository.get(id).await?.filter(|saved| {
                saved.implementation == fields.implementation
                    && saved.protocol == fields.protocol
                    && saved.base_url == fields.base_url
                    && saved.api_key == fields.api_key
            }),
            None => None,
        };
        let saved_snapshot = saved
            .as_ref()
            .map(crate::repositories::IndexerConfigSnapshot::from_indexer);
        let indexer = Indexer {
            id: 0,
            version: 0,
            name: fields.name.clone(),
            implementation: fields.implementation.clone(),
            protocol: fields.protocol.clone(),
            base_url: fields.base_url.clone(),
            api_key: fields.api_key.clone(),
            categories: fields.categories.clone(),
            enable: fields.enable,
            priority: fields.priority,
            app_profile_id: fields.app_profile_id,
            tags: fields.tags.clone(),
            added: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        };

        if indexer.implementation == "cardigann" {
            return Ok(IndexerTestResult {
                valid: true,
                tested: false,
                message: "Configuration is valid; Cardigann definitions are not loaded yet."
                    .to_string(),
            });
        }

        let _permit =
            match tokio::time::timeout(SEARCH_SLOT_WAIT, self.test_slots.clone().acquire_owned())
                .await
            {
                Ok(Ok(permit)) => permit,
                _ => {
                    return Err(ServiceError::BadGateway(
                        "indexer test service is busy; try again".to_string(),
                    ));
                }
            };

        let request_started_at = OffsetDateTime::now_utc();
        match indexer_search::test_indexer_connection(&self.client, &indexer).await {
            Ok(()) => {
                if let (Some(statuses), Some(snapshot)) = (&self.statuses, &saved_snapshot)
                    && let Err(error) = statuses
                        .record_success_if_indexer_matches(snapshot, request_started_at)
                        .await
                {
                    tracing::warn!(indexer_id = snapshot.id, %error, "could not record indexer success");
                }
                Ok(IndexerTestResult {
                    valid: true,
                    tested: true,
                    message: "Connection successful".to_string(),
                })
            }
            Err(error) => {
                if let (Some(statuses), Some(snapshot)) = (&self.statuses, &saved_snapshot)
                    && let Err(record_error) = statuses
                        .record_request_error_if_indexer_matches(snapshot, &error)
                        .await
                {
                    tracing::warn!(indexer_id = snapshot.id, %record_error, "could not record indexer failure");
                }
                Err(ServiceError::Validation(vec![ValidationError::new(
                    "baseUrl",
                    format!("Could not connect to indexer: {error}"),
                )]))
            }
        }
    }

    /// Fetch a release download from the indexer while keeping the upstream request on the
    /// indexer's own origin so the proxy cannot be used as an arbitrary outbound fetcher.
    pub async fn download(
        &self,
        indexer: &Indexer,
        link: &str,
    ) -> Result<DownloadFile, ServiceError> {
        let requested = url::Url::parse(link).map_err(|_| {
            ServiceError::BadRequest("download link is not a valid URL".to_string())
        })?;
        if !matches!(requested.scheme(), "http" | "https")
            || requested.host_str().is_none()
            || !requested.username().is_empty()
            || requested.password().is_some()
        {
            return Err(ServiceError::BadRequest(
                "download link must be an http(s) URL without embedded credentials".to_string(),
            ));
        }
        let base = url::Url::parse(&indexer.base_url)
            .map_err(|_| ServiceError::BadGateway("indexer base URL is not valid".to_string()))?;
        let same_origin = requested.scheme() == base.scheme()
            && requested.host_str() == base.host_str()
            && requested.port_or_known_default() == base.port_or_known_default();
        if !same_origin {
            return Err(ServiceError::BadRequest(
                "download link must use the indexer's origin".to_string(),
            ));
        }

        let _permit = match tokio::time::timeout(
            SEARCH_SLOT_WAIT,
            self.download_slots.clone().acquire_owned(),
        )
        .await
        {
            Ok(Ok(permit)) => permit,
            _ => {
                return Err(ServiceError::BadGateway(
                    "download service is busy; try again".to_string(),
                ));
            }
        };

        if let Some(deadline) = self.blocked_deadline(indexer.id).await {
            return Err(self.blocked_error(deadline));
        }

        let request_started_at = OffsetDateTime::now_utc();
        let mut response = match self.client.get(requested).send().await {
            Ok(response) => response,
            Err(error) => {
                let reason = indexer_search::request_error(error);
                tracing::warn!(indexer_id = indexer.id, %reason, "indexer download request failed");
                self.record_request_error(indexer.id, &reason).await;
                return Err(ServiceError::BadGateway(
                    "download request failed".to_string(),
                ));
            }
        };
        let status = response.status();
        if !status.is_success() {
            if status.as_u16() == 404 {
                // A missing release is not an indexer failure, matching upstream ReleaseUnavailableException.
                return Err(ServiceError::Gone("Download failed".to_string()));
            }
            if status.as_u16() == 429 {
                let retry_after = indexer_search::parse_retry_after(
                    response.headers(),
                    OffsetDateTime::now_utc(),
                );
                self.record_download_throttled(indexer.id, retry_after)
                    .await;
                return Err(ServiceError::TooManyRequests {
                    message: "Download failed".to_string(),
                    retry_after,
                });
            }
            self.record_failure_default(indexer.id).await;
            return Err(ServiceError::BadGateway(format!(
                "indexer download returned HTTP {}",
                status.as_u16()
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_DOWNLOAD_BYTES as u64)
        {
            self.record_failure_default(indexer.id).await;
            return Err(ServiceError::BadGateway(
                "indexer download was too large".to_string(),
            ));
        }
        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len().saturating_add(chunk.len()) > MAX_DOWNLOAD_BYTES {
                        self.record_failure_default(indexer.id).await;
                        return Err(ServiceError::BadGateway(
                            "indexer download was too large".to_string(),
                        ));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    let reason = indexer_search::request_error(error);
                    tracing::warn!(indexer_id = indexer.id, %reason, "indexer download stream failed");
                    self.record_request_error(indexer.id, &reason).await;
                    return Err(ServiceError::BadGateway(
                        "could not read indexer download".to_string(),
                    ));
                }
            }
        }

        self.record_success(indexer.id, request_started_at).await;
        Ok(DownloadFile { bytes })
    }

    /// Search the selected enabled Newznab/Torznab indexers.
    ///
    /// Results from working indexers are returned even if another indexer fails. If every
    /// selected indexer fails, the API returns 502 instead of hiding the failure as an empty list.
    pub async fn search(
        &self,
        query: Option<&str>,
        indexer_ids: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<Vec<Release>, ServiceError> {
        self.search_impl(query, indexer_ids, limit, offset, None, false)
            .await
            .map(|outcome| outcome.releases)
    }

    pub async fn search_with_categories(
        &self,
        query: Option<&str>,
        indexer_ids: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
        requested_categories: Option<&[i32]>,
    ) -> Result<Vec<Release>, ServiceError> {
        self.search_impl(
            query,
            indexer_ids,
            limit,
            offset,
            requested_categories,
            false,
        )
        .await
        .map(|outcome| outcome.releases)
    }

    /// Proxy search path: category-only recent-feed requests from remote applications may omit
    /// the query, while the interactive search API keeps requiring one.
    pub async fn search_proxy(
        &self,
        indexer_id: i64,
        query: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
        requested_categories: &[i32],
    ) -> Result<ProxySearchResult, ServiceError> {
        let id_list = indexer_id.to_string();
        self.search_impl(
            query,
            Some(&id_list),
            limit,
            offset,
            Some(requested_categories),
            true,
        )
        .await
        .map(|outcome| ProxySearchResult {
            indexer: outcome
                .matched_indexers
                .into_iter()
                .find(|indexer| indexer.id == indexer_id),
            releases: outcome.releases,
        })
    }

    async fn search_impl(
        &self,
        query: Option<&str>,
        indexer_ids: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
        requested_categories: Option<&[i32]>,
        proxy: bool,
    ) -> Result<SearchDispatchOutcome, ServiceError> {
        let mut errors = Vec::new();
        let query = query.unwrap_or_default().trim();
        if query.is_empty() {
            if !proxy {
                errors.push(ValidationError::new("query", "Search query is required"));
            }
        } else if query.chars().count() > 200 {
            errors.push(ValidationError::new(
                "query",
                "Search query must be at most 200 characters",
            ));
        }

        let mut selected_ids = None;
        if let Some(raw) = indexer_ids.map(str::trim).filter(|value| !value.is_empty()) {
            let mut ids = Vec::new();
            let mut valid = true;
            for part in raw.split(',') {
                match part.trim().parse::<i64>() {
                    Ok(id) if id > 0 => ids.push(id),
                    _ => valid = false,
                }
            }
            if !valid {
                errors.push(ValidationError::new(
                    "indexerIds",
                    "Indexer ids must be positive integers",
                ));
            } else {
                selected_ids = Some(ids);
            }
        }

        let limit = limit.unwrap_or(100);
        if !(1..=1000).contains(&limit) {
            errors.push(ValidationError::new(
                "limit",
                "Limit must be between 1 and 1000",
            ));
        }
        if offset.is_some_and(|value| value > 100_000) {
            errors.push(ValidationError::new(
                "offset",
                "Offset must be at most 100000",
            ));
        }

        if !errors.is_empty() {
            return Err(ServiceError::Validation(errors));
        }

        let mut matching: Vec<Indexer> = self
            .repository
            .list()
            .await?
            .into_iter()
            .filter(|indexer| indexer.enable)
            .filter(|indexer| {
                selected_ids
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&indexer.id))
            })
            .collect();

        // Temporarily ignore indexers that are still in their failure backoff window.
        let blocked = self.blocked_map(OffsetDateTime::now_utc()).await;
        let selected_enabled = matching.len();
        matching.retain(|indexer| !blocked.contains_key(&indexer.id));
        if matching.is_empty() {
            if !proxy && selected_ids.is_some() && selected_enabled > 0 {
                return Err(selected_indexers_unavailable());
            }
            return Ok(SearchDispatchOutcome {
                releases: Vec::new(),
                matched_indexers: Vec::new(),
            });
        }

        let explicit_selection = !proxy && selected_ids.is_some();
        let matched_indexers = matching.clone();
        let requested_categories = requested_categories.unwrap_or_default().to_vec();
        let mut tasks = tokio::task::JoinSet::new();
        for indexer in matching {
            let semaphore = self.search_slots.clone();
            let repository = self.repository.clone();
            let statuses = self.statuses.clone();
            let client = self.client.clone();
            let query = query.to_string();
            let offset = offset.unwrap_or(0);
            let requested_categories = requested_categories.clone();
            #[cfg(test)]
            let search_wait_signal = self.search_wait_signal.clone();
            tasks.spawn(async move {
                #[cfg(test)]
                if let Some(signal) = &search_wait_signal {
                    signal.notify_one();
                }
                let _permit =
                    match tokio::time::timeout(SEARCH_SLOT_WAIT, semaphore.acquire_owned()).await {
                        Ok(Ok(permit)) => permit,
                        Ok(Err(_)) => {
                            return (
                                indexer.id,
                                indexer.name,
                                OffsetDateTime::now_utc(),
                                Err(SearchTaskError::Local("search limiter was closed")),
                            );
                        }
                        Err(_) => {
                            return (
                                indexer.id,
                                indexer.name,
                                OffsetDateTime::now_utc(),
                                Err(SearchTaskError::Local(
                                    "timed out waiting for a search slot",
                                )),
                            );
                        }
                    };
                // Re-read settings after taking a permit so a disable, deletion or credential
                // change stops queued outbound work that was selected earlier.
                match repository.get(indexer.id).await {
                    Ok(Some(current)) if current.enable && current.version == indexer.version => {}
                    Ok(_) => {
                        return (
                            indexer.id,
                            indexer.name,
                            OffsetDateTime::now_utc(),
                            Err(SearchTaskError::Local(
                                "indexer changed before the request was sent",
                            )),
                        );
                    }
                    Err(_) => {
                        return (
                            indexer.id,
                            indexer.name,
                            OffsetDateTime::now_utc(),
                            Err(SearchTaskError::Local("could not reload indexer settings")),
                        );
                    }
                }
                // Another request may have recorded a rate limit while this task waited for its
                // permit; do not send queued work to an indexer that is now blocked.
                if let Some(statuses) = &statuses
                    && matches!(
                        statuses
                            .blocked_until(indexer.id, OffsetDateTime::now_utc())
                            .await,
                        Ok(Some(_))
                    )
                {
                    return (
                        indexer.id,
                        indexer.name,
                        OffsetDateTime::now_utc(),
                        Err(SearchTaskError::Skipped),
                    );
                }
                let started_at = OffsetDateTime::now_utc();
                // Record a failed request while this worker still holds its permit, so a queued
                // search cannot acquire the slot, pass the blocked-status check and contact an
                // indexer that just returned HTTP 429 before its backoff is stored.
                let result = match indexer_search::search_indexer(
                    &client,
                    &indexer,
                    &query,
                    limit,
                    offset,
                    &requested_categories,
                )
                .await
                {
                    Ok(releases) => Ok(releases),
                    Err(error) => {
                        if let Some(statuses) = &statuses
                            && let Err(record_error) =
                                statuses.record_request_error(indexer.id, &error).await
                        {
                            tracing::warn!(
                                indexer_id = indexer.id,
                                %record_error,
                                "could not record indexer failure"
                            );
                        }
                        Err(SearchTaskError::Request(error))
                    }
                };
                (indexer.id, indexer.name, started_at, result)
            });
        }

        let mut successes = 0usize;
        let mut skipped = 0usize;
        let mut throttled: Option<Option<Duration>> = None;
        let mut results = Vec::new();
        let mut failures = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((indexer_id, _, started_at, Ok(mut releases))) => {
                    successes += 1;
                    self.record_success(indexer_id, started_at).await;
                    results.append(&mut releases);
                }
                Ok((_, name, _, Err(SearchTaskError::Request(error)))) => {
                    tracing::warn!(indexer = %name, %error, "indexer search failed");
                    if error.http_status() == Some(429) {
                        throttled = Some(error.retry_after());
                    }
                    failures.push(format!("{name}: {error}"));
                }
                Ok((_, name, _, Err(SearchTaskError::Skipped))) => {
                    skipped += 1;
                    tracing::debug!(indexer = %name, "indexer search skipped after backoff started");
                }
                Ok((_, name, _, Err(SearchTaskError::Local(error)))) => {
                    tracing::warn!(indexer = %name, %error, "indexer search could not run");
                    failures.push(format!("{name}: {error}"));
                }
                Err(error) => {
                    tracing::warn!(%error, "an indexer search task failed");
                    failures.push("an indexer search task failed".to_string());
                }
            }
            if results.len() >= MAX_AGGREGATE_RESULTS {
                results.truncate(MAX_AGGREGATE_RESULTS);
                tasks.abort_all();
                break;
            }
        }

        if successes == 0 && failures.is_empty() && explicit_selection && skipped > 0 {
            // Every explicitly selected indexer became blocked while waiting for a slot.
            return Err(selected_indexers_unavailable());
        }
        if successes == 0 && !failures.is_empty() {
            let message = format!("search failed: {}", failures.join("; "));
            if proxy && let Some(retry_after) = throttled {
                return Err(ServiceError::TooManyRequests {
                    message,
                    retry_after,
                });
            }
            return Err(ServiceError::BadGateway(message));
        }

        Ok(SearchDispatchOutcome {
            releases: results,
            matched_indexers,
        })
    }

    async fn blocked_map(&self, now: OffsetDateTime) -> HashMap<i64, OffsetDateTime> {
        let Some(statuses) = &self.statuses else {
            return HashMap::new();
        };
        match statuses.blocked_map(now).await {
            Ok(map) => map,
            Err(error) => {
                tracing::warn!(%error, "could not load blocked indexer status");
                HashMap::new()
            }
        }
    }

    async fn record_success(&self, indexer_id: i64, started_at: OffsetDateTime) {
        let Some(statuses) = &self.statuses else {
            return;
        };
        if let Err(error) = statuses.record_success(indexer_id, started_at).await {
            tracing::warn!(indexer_id, %error, "could not record indexer success");
        }
    }

    async fn record_failure_default(&self, indexer_id: i64) {
        let Some(statuses) = &self.statuses else {
            return;
        };
        if let Err(error) = statuses.record_failure_default(indexer_id).await {
            tracing::warn!(indexer_id, %error, "could not record indexer failure");
        }
    }

    async fn blocked_deadline(&self, indexer_id: i64) -> Option<OffsetDateTime> {
        let statuses = self.statuses.as_ref()?;
        match statuses
            .blocked_until(indexer_id, OffsetDateTime::now_utc())
            .await
        {
            Ok(deadline) => deadline,
            Err(error) => {
                tracing::warn!(indexer_id, %error, "could not load indexer status");
                None
            }
        }
    }

    fn blocked_error(&self, deadline: OffsetDateTime) -> ServiceError {
        let now = OffsetDateTime::now_utc();
        ServiceError::TooManyRequests {
            message: disabled_message(deadline),
            retry_after: Some(Duration::from_secs(retry_after_seconds(deadline, now))),
        }
    }

    async fn record_download_throttled(&self, indexer_id: i64, retry_after: Option<Duration>) {
        let Some(statuses) = &self.statuses else {
            return;
        };
        let result = match retry_after {
            Some(retry_after) => statuses.record_failure(indexer_id, retry_after, true).await,
            None => statuses.record_failure_default(indexer_id).await,
        };
        if let Err(error) = result {
            tracing::warn!(indexer_id, %error, "could not record indexer throttling");
        }
    }

    async fn record_request_error(&self, indexer_id: i64, error: &IndexerRequestError) {
        let Some(statuses) = &self.statuses else {
            return;
        };
        if let Err(record_error) = statuses.record_request_error(indexer_id, error).await {
            tracing::warn!(indexer_id, %record_error, "could not record indexer failure");
        }
    }
}

fn validate_create(input: IndexerInput) -> Result<IndexerFields, ServiceError> {
    let resolved = ResolvedFields {
        name: input.name.unwrap_or_default(),
        implementation: input.implementation.unwrap_or_default(),
        protocol: input.protocol,
        base_url: input.base_url.unwrap_or_default(),
        api_key: input.api_key.unwrap_or_default(),
        categories: input.categories.unwrap_or_default(),
        enable: input.enable.unwrap_or(true),
        priority: input.priority.unwrap_or(25),
        app_profile_id: input.app_profile_id.unwrap_or(1),
        tags: input.tags.unwrap_or_default(),
    };
    if is_masked_secret(&resolved.api_key) {
        return Err(ServiceError::Validation(vec![ValidationError::new(
            "apiKey",
            "Enter the API key; the masked value cannot be used",
        )]));
    }
    validate(resolved)
}

const SEARCH_CONCURRENCY: usize = 4;
const TEST_CONCURRENCY: usize = 2;
const DOWNLOAD_CONCURRENCY: usize = 2;
const MAX_AGGREGATE_RESULTS: usize = 5000;
const MAX_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;
const SEARCH_SLOT_WAIT: Duration = Duration::from_secs(30);

struct ResolvedFields {
    name: String,
    implementation: String,
    protocol: Option<String>,
    base_url: String,
    api_key: String,
    categories: Vec<i32>,
    enable: bool,
    priority: i32,
    app_profile_id: i64,
    tags: Vec<i32>,
}

fn validate(input: ResolvedFields) -> Result<IndexerFields, ServiceError> {
    let mut errors = Vec::new();

    let name = input.name.trim();
    if name.is_empty() {
        errors.push(ValidationError::new("name", "Name is required"));
    } else if name.chars().count() > 100 {
        errors.push(ValidationError::new(
            "name",
            "Name must be at most 100 characters",
        ));
    }

    let raw_implementation = input.implementation.trim().to_ascii_lowercase();
    let implementation = match raw_implementation.as_str() {
        "newznab" => Some("newznab"),
        "torznab" => Some("torznab"),
        "cardigann" => Some("cardigann"),
        "" => {
            errors.push(ValidationError::new(
                "implementation",
                "Implementation is required",
            ));
            None
        }
        _ => {
            errors.push(ValidationError::new(
                "implementation",
                "Implementation must be one of: Newznab, Torznab, Cardigann",
            ));
            None
        }
    };

    let default_protocol = match implementation {
        Some("newznab") => Some("usenet"),
        Some("torznab") | Some("cardigann") => Some("torrent"),
        _ => None,
    };
    let protocol = input
        .protocol
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase)
        .or_else(|| default_protocol.map(str::to_string));
    match protocol.as_deref() {
        Some("usenet") if implementation == Some("torznab") => errors.push(ValidationError::new(
            "protocol",
            "Torznab indexers use the Torrent protocol",
        )),
        Some("torrent") if implementation == Some("newznab") => errors.push(ValidationError::new(
            "protocol",
            "Newznab indexers use the Usenet protocol",
        )),
        Some("usenet" | "torrent") => {}
        _ => errors.push(ValidationError::new(
            "protocol",
            "Protocol must be either Usenet or Torrent",
        )),
    }

    let base_url = input.base_url.trim();
    if base_url.is_empty() {
        errors.push(ValidationError::new("baseUrl", "Base URL is required"));
    } else {
        match url::Url::parse(base_url) {
            Ok(url)
                if matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none() => {}
            _ => errors.push(ValidationError::new(
                "baseUrl",
                "Base URL must be a valid HTTP or HTTPS URL without credentials, query or fragment",
            )),
        }
    }

    let api_key = input.api_key.trim();
    if api_key.is_empty() {
        errors.push(ValidationError::new("apiKey", "API key is required"));
    }

    let mut categories = input.categories;
    if categories.iter().any(|category| *category < 0) {
        errors.push(ValidationError::new(
            "categories",
            "Categories must be non-negative integers",
        ));
        categories.clear();
    } else {
        categories.sort_unstable();
        categories.dedup();
    }

    let mut tags = input.tags;
    if tags.iter().any(|tag| *tag < 0) {
        errors.push(ValidationError::new(
            "tags",
            "Tags must be non-negative integers",
        ));
        tags.clear();
    } else {
        tags.sort_unstable();
        tags.dedup();
    }

    if input.priority < 1 || input.priority > 100 {
        errors.push(ValidationError::new(
            "priority",
            "Priority must be between 1 and 100",
        ));
    }

    if input.app_profile_id < 1 {
        errors.push(ValidationError::new(
            "appProfileId",
            "App profile must be selected",
        ));
    }

    if !errors.is_empty() {
        return Err(ServiceError::Validation(errors));
    }

    Ok(IndexerFields {
        name: name.to_string(),
        implementation: implementation.unwrap_or_default().to_string(),
        protocol: protocol.unwrap_or_else(|| "usenet".to_string()),
        base_url: base_url.trim_end_matches('/').to_string(),
        api_key: api_key.to_string(),
        categories,
        enable: input.enable,
        priority: input.priority,
        app_profile_id: input.app_profile_id,
        tags,
    })
}

fn duplicate_name_error() -> ServiceError {
    ServiceError::Validation(vec![ValidationError::new(
        "name",
        "An indexer with this name already exists",
    )])
}

fn selected_indexers_unavailable() -> ServiceError {
    ServiceError::BadRequest(
        "Search failed due to all selected indexers being unavailable".to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Indexer;
    use crate::repositories::{IndexerFields, IndexerRepository, RepositoryError};
    use async_trait::async_trait;

    struct SnapshotRepository {
        indexer: Indexer,
    }

    #[async_trait]
    impl IndexerRepository for SnapshotRepository {
        async fn list(&self) -> Result<Vec<Indexer>, RepositoryError> {
            Ok(vec![self.indexer.clone()])
        }

        async fn get(&self, id: i64) -> Result<Option<Indexer>, RepositoryError> {
            Ok((id == self.indexer.id).then(|| self.indexer.clone()))
        }

        async fn create(
            &self,
            _fields: IndexerFields,
            _added: String,
            _created_at: String,
            _updated_at: String,
        ) -> Result<Indexer, RepositoryError> {
            Err(RepositoryError::Conflict)
        }

        async fn update(
            &self,
            _id: i64,
            _fields: IndexerFields,
            _expected_version: i64,
            _updated_at: String,
        ) -> Result<Option<Indexer>, RepositoryError> {
            Ok(None)
        }

        async fn delete(&self, _id: i64) -> Result<bool, RepositoryError> {
            Ok(false)
        }
    }

    async fn unit_rss_mock() -> impl axum::response::IntoResponse {
        (
            [(
                axum::http::header::CONTENT_TYPE,
                "application/xml; charset=utf-8",
            )],
            r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
<channel><title>Mock</title><item>
<title>Unit Release</title>
<guid>guid-1</guid>
<link>https://indexer.example/nzb/1</link>
</item></channel></rss>"#,
        )
    }

    #[tokio::test]
    async fn explicitly_selected_indexer_skipped_after_queueing_is_unavailable() {
        use crate::repositories::IndexerRepository;
        use crate::repositories::sqlite::{SqliteIndexerRepository, SqliteIndexerStatusRepository};
        use axum::extract::State;
        use axum::routing::get;

        let pool = crate::db::connect_memory()
            .await
            .expect("in-memory database");
        let repository: Arc<dyn IndexerRepository> =
            Arc::new(SqliteIndexerRepository::new(pool.clone()));
        let statuses = Arc::new(IndexerStatusService::new(Arc::new(
            SqliteIndexerStatusRepository::new(pool),
        )));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock indexer");
        let address = listener.local_addr().expect("mock address");
        let slow_started = started.clone();
        let slow_release = release.clone();
        tokio::spawn(async move {
            let app = axum::Router::new().route(
                "/a",
                get(move |State(())| {
                    let started = slow_started.clone();
                    let release = slow_release.clone();
                    async move {
                        started.notify_one();
                        release.notified().await;
                        (
                            [(axum::http::header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                            r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Slow</title></channel></rss>"#,
                        )
                    }
                }),
            )
            .route("/b", get(unit_rss_mock))
            .with_state(());
            let _ = axum::serve(listener, app).await;
        });
        let fields = |name: &str, path: &str| IndexerFields {
            name: name.to_string(),
            implementation: "newznab".to_string(),
            protocol: "usenet".to_string(),
            base_url: format!("http://{address}/{path}"),
            api_key: "key".to_string(),
            categories: Vec::new(),
            enable: true,
            priority: 25,
            app_profile_id: 1,
            tags: Vec::new(),
        };
        let a = repository
            .create(fields("A", "a"), "t".into(), "t".into(), "t".into())
            .await
            .expect("create A");
        let b = repository
            .create(fields("B", "b"), "t".into(), "t".into(), "t".into())
            .await
            .expect("create B");
        let mut service = IndexerService::with_status(repository, statuses.clone());
        service.search_slots = Arc::new(tokio::sync::Semaphore::new(1));
        let waiting = Arc::new(tokio::sync::Notify::new());
        service.search_wait_signal = Some(waiting.clone());
        let service = Arc::new(service);

        let slow_service = service.clone();
        let slow = tokio::spawn(async move {
            slow_service
                .search(Some("matrix"), Some(&a.id.to_string()), None, None)
                .await
        });
        // Consume the slow worker's wait notification, then wait until its request is running.
        waiting.notified().await;
        started.notified().await;
        let queued_service = service.clone();
        let queued = tokio::spawn(async move {
            queued_service
                .search(Some("matrix"), Some(&b.id.to_string()), None, None)
                .await
        });
        // The queued search has passed the initial blocked-selection filter and is waiting for
        // the single permit; block B now so only the post-permit recheck can skip it.
        waiting.notified().await;
        statuses
            .record_failure(b.id, Duration::from_secs(60), true)
            .await
            .expect("block B");
        release.notify_one();
        slow.await.expect("slow task").expect("slow search");
        let error = queued
            .await
            .expect("queued task")
            .expect_err("queued search must fail");
        assert!(matches!(
            error,
            ServiceError::BadRequest(ref message)
                if message.contains("all selected indexers being unavailable")
        ));
    }

    #[tokio::test]
    async fn proxy_search_returns_snapshot_for_requested_indexer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock indexer");
        let address = listener.local_addr().expect("mock address");
        tokio::spawn(async move {
            let app = axum::Router::new().route("/api", axum::routing::get(unit_rss_mock));
            let _ = axum::serve(listener, app).await;
        });
        let indexer = Indexer {
            id: 7,
            version: 1,
            name: "Snapshot Newznab".to_string(),
            implementation: "newznab".to_string(),
            protocol: "usenet".to_string(),
            base_url: format!("http://{address}/api"),
            api_key: "snapshot-key".to_string(),
            categories: vec![2000],
            enable: true,
            priority: 10,
            app_profile_id: 1,
            tags: Vec::new(),
            added: "2026-12-27T00:00:00Z".to_string(),
            created_at: "2026-12-27T00:00:00Z".to_string(),
            updated_at: "2026-12-27T00:00:00Z".to_string(),
        };
        let service = IndexerService::new(Arc::new(SnapshotRepository { indexer }));
        let result = service
            .search_proxy(7, Some("matrix"), Some(10), Some(0), &[])
            .await
            .expect("proxy search");
        assert_eq!(result.releases.len(), 1);
        let matched = result.indexer.expect("matched indexer snapshot");
        assert_eq!(matched.id, 7);
        assert_eq!(matched.api_key, "snapshot-key");
    }
}
