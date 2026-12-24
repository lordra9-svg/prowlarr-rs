use std::sync::Arc;

use serde_json::Value;

use super::{ServiceError, ValidationError, now_rfc3339};
use crate::models::Indexer;
use crate::repositories::{IndexerFields, IndexerRepository, RepositoryError};

#[derive(Debug, Clone, Default)]
pub struct IndexerInput {
    pub name: Option<String>,
    pub implementation: Option<String>,
    pub protocol: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub categories: Option<Vec<i32>>,
    pub enable: Option<bool>,
    pub priority: Option<i32>,
    pub app_profile_id: Option<i64>,
}

pub struct IndexerService {
    repository: Arc<dyn IndexerRepository>,
}

impl IndexerService {
    pub fn new(repository: Arc<dyn IndexerRepository>) -> Self {
        Self { repository }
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
        };
        if resolved.api_key.trim() == MASKED_SECRET {
            return Err(ServiceError::Validation(vec![ValidationError::new(
                "apiKey",
                "API key is required",
            )]));
        }
        let fields = validate(resolved)?;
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
        let api_key = match input.api_key {
            Some(value) if value.trim() == MASKED_SECRET => existing.api_key.clone(),
            Some(value) => value,
            None => existing.api_key.clone(),
        };
        let fields = validate(ResolvedFields {
            name: input.name.unwrap_or(existing.name),
            implementation: input.implementation.unwrap_or(existing.implementation),
            protocol,
            base_url: input.base_url.unwrap_or(existing.base_url),
            api_key,
            categories: input.categories.unwrap_or(existing.categories),
            enable: input.enable.unwrap_or(existing.enable),
            priority: input.priority.unwrap_or(existing.priority),
            app_profile_id: input.app_profile_id.unwrap_or(existing.app_profile_id),
        })?;
        match self.repository.update(id, fields, now_rfc3339()).await {
            Ok(Some(indexer)) => Ok(indexer),
            Ok(None) => Err(ServiceError::NotFound(format!(
                "indexer {id} was not found"
            ))),
            Err(RepositoryError::Conflict) => Err(duplicate_name_error()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn delete(&self, id: i64) -> Result<(), ServiceError> {
        if self.repository.delete(id).await? {
            Ok(())
        } else {
            Err(ServiceError::NotFound(format!(
                "indexer {id} was not found"
            )))
        }
    }

    /// Validate configuration without contacting the remote indexer yet.
    pub fn validate_test(&self, input: IndexerInput) -> Result<(), ServiceError> {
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
        };
        validate(resolved).map(|_| ())
    }

    /// Return release results from the selected enabled indexers.
    ///
    /// The HTTP transport and RSS/XML parsing are the next layer; for now a search with no
    /// enabled matching indexers returns an empty result and a configured search reports that
    /// transport is not implemented rather than silently dropping results.
    pub async fn search(
        &self,
        query: Option<&str>,
        indexer_ids: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<Vec<Value>, ServiceError> {
        let mut errors = Vec::new();
        let query = query.unwrap_or_default().trim();
        if query.is_empty() {
            errors.push(ValidationError::new("query", "Search query is required"));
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

        let matching: Vec<Indexer> = self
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

        if matching.is_empty() {
            return Ok(Vec::new());
        }

        Err(ServiceError::NotImplemented(
            "indexer search transport is not implemented yet".to_string(),
        ))
    }
}

const MASKED_SECRET: &str = "********";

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
    })
}

fn duplicate_name_error() -> ServiceError {
    ServiceError::Validation(vec![ValidationError::new(
        "name",
        "An indexer with this name already exists",
    )])
}
