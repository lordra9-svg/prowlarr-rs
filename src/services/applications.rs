use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderValue};
use serde::Serialize;
use servarr_secret::is_masked_secret;
use url::Url;

use super::{ServiceError, ValidationError, now_rfc3339};
use crate::indexer_search;
use crate::models::Application;
use crate::repositories::{ApplicationFields, ApplicationRepository, RepositoryError};

#[derive(Debug, Clone, Default)]
pub struct ApplicationInput {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub implementation: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub prowlarr_url: Option<String>,
    pub sync_level: Option<String>,
    pub sync_categories: Option<Vec<i32>>,
    pub tags: Option<Vec<i32>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationTestResult {
    pub valid: bool,
    pub tested: bool,
    pub message: String,
}

pub struct ApplicationService {
    repository: Arc<dyn ApplicationRepository>,
    client: reqwest::Client,
    test_slots: Arc<tokio::sync::Semaphore>,
}

impl ApplicationService {
    pub fn new(repository: Arc<dyn ApplicationRepository>) -> Self {
        Self {
            repository,
            client: indexer_search::build_http_client(),
            test_slots: Arc::new(tokio::sync::Semaphore::new(TEST_CONCURRENCY)),
        }
    }

    pub async fn list(&self) -> Result<Vec<Application>, ServiceError> {
        Ok(self.repository.list().await?)
    }

    pub async fn get(&self, id: i64) -> Result<Application, ServiceError> {
        self.repository
            .get(id)
            .await?
            .ok_or_else(|| ServiceError::NotFound(format!("application {id} was not found")))
    }

    pub async fn create(&self, input: ApplicationInput) -> Result<Application, ServiceError> {
        let fields = validate_create(input)?;
        let now = now_rfc3339();
        match self
            .repository
            .create(fields, now.clone(), now.clone(), now)
            .await
        {
            Ok(application) => Ok(application),
            Err(RepositoryError::Conflict) => Err(duplicate_name_error()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn update(
        &self,
        id: i64,
        input: ApplicationInput,
    ) -> Result<Application, ServiceError> {
        let existing = self.get(id).await?;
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
            Some(value) if is_masked_secret(value.trim()) => existing.api_key.clone(),
            Some(value) => value,
            None => existing.api_key.clone(),
        };
        let resolved = ResolvedFields {
            name: input.name.unwrap_or(existing.name),
            implementation: input.implementation.unwrap_or(existing.implementation),
            base_url: destination,
            api_key,
            prowlarr_url: input.prowlarr_url.unwrap_or(existing.prowlarr_url),
            sync_level: input.sync_level.unwrap_or(existing.sync_level),
            sync_categories: input.sync_categories.unwrap_or(existing.sync_categories),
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
            Ok(Some(application)) => Ok(application),
            Ok(None) => {
                if self.repository.get(id).await?.is_some() {
                    Err(ServiceError::Conflict(
                        "application was changed by another request; reload and try again"
                            .to_string(),
                    ))
                } else {
                    Err(ServiceError::NotFound(format!(
                        "application {id} was not found"
                    )))
                }
            }
            Err(RepositoryError::Conflict) => Err(duplicate_name_error()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn delete(&self, id: i64) -> Result<(), ServiceError> {
        if self.repository.delete(id).await? {
            Ok(())
        } else {
            Err(ServiceError::NotFound(format!(
                "application {id} was not found"
            )))
        }
    }

    pub async fn test_config(
        &self,
        input: ApplicationInput,
    ) -> Result<ApplicationTestResult, ServiceError> {
        let existing = match input.id {
            Some(id) if id > 0 => Some(self.get(id).await?),
            Some(id) if id < 0 => {
                return Err(ServiceError::Validation(vec![ValidationError::new(
                    "id",
                    "Application id must not be negative",
                )]));
            }
            _ => None,
        };
        let resolved = match existing {
            Some(existing) => {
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
                if destination_changed && !key_supplied {
                    return Err(ServiceError::Validation(vec![ValidationError::new(
                        "apiKey",
                        "Enter the API key again when changing the base URL",
                    )]));
                }
                let api_key = match input.api_key {
                    Some(value) if value.trim().is_empty() => value,
                    Some(value) if is_masked_secret(value.trim()) => existing.api_key.clone(),
                    Some(value) => value,
                    None => existing.api_key.clone(),
                };
                ApplicationInput {
                    id: None,
                    name: input.name.or(Some(existing.name)),
                    implementation: input.implementation.or(Some(existing.implementation)),
                    base_url: Some(destination),
                    api_key: Some(api_key),
                    prowlarr_url: input.prowlarr_url.or(Some(existing.prowlarr_url)),
                    sync_level: input.sync_level.or(Some(existing.sync_level)),
                    sync_categories: input.sync_categories.or(Some(existing.sync_categories)),
                    tags: input.tags.or(Some(existing.tags)),
                }
            }
            None => input,
        };
        let fields = validate_create(resolved)?;
        let application = Application {
            id: 0,
            version: 0,
            name: fields.name.clone(),
            implementation: fields.implementation.clone(),
            base_url: fields.base_url.clone(),
            api_key: fields.api_key.clone(),
            prowlarr_url: fields.prowlarr_url.clone(),
            sync_level: fields.sync_level.clone(),
            sync_categories: fields.sync_categories.clone(),
            tags: fields.tags.clone(),
            added: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        };

        let _permit =
            match tokio::time::timeout(TEST_SLOT_WAIT, self.test_slots.clone().acquire_owned())
                .await
            {
                Ok(Ok(permit)) => permit,
                _ => {
                    return Err(ServiceError::BadGateway(
                        "application test service is busy; try again".to_string(),
                    ));
                }
            };

        match test_application_connection(&self.client, &application).await {
            Ok(()) => Ok(ApplicationTestResult {
                valid: true,
                tested: true,
                message: "Connection successful".to_string(),
            }),
            Err(error) => Err(ServiceError::Validation(vec![ValidationError::new(
                "baseUrl",
                format!("Could not connect to application: {error}"),
            )])),
        }
    }
}

fn validate_create(input: ApplicationInput) -> Result<ApplicationFields, ServiceError> {
    let resolved = ResolvedFields {
        name: input.name.unwrap_or_default(),
        implementation: input.implementation.unwrap_or_default(),
        base_url: input.base_url.unwrap_or_default(),
        api_key: input.api_key.unwrap_or_default(),
        prowlarr_url: input.prowlarr_url.unwrap_or_default(),
        sync_level: input.sync_level.unwrap_or_else(|| "disabled".to_string()),
        sync_categories: input.sync_categories.unwrap_or_default(),
        tags: input.tags.unwrap_or_default(),
    };
    if is_masked_secret(resolved.api_key.trim()) {
        return Err(ServiceError::Validation(vec![ValidationError::new(
            "apiKey",
            "Enter the API key; the masked value cannot be used",
        )]));
    }
    validate(resolved)
}

const TEST_CONCURRENCY: usize = 2;
const TEST_SLOT_WAIT: Duration = Duration::from_secs(30);
const MAX_STATUS_BYTES: usize = 1024 * 1024;

struct ResolvedFields {
    name: String,
    implementation: String,
    base_url: String,
    api_key: String,
    prowlarr_url: String,
    sync_level: String,
    sync_categories: Vec<i32>,
    tags: Vec<i32>,
}

fn validate(input: ResolvedFields) -> Result<ApplicationFields, ServiceError> {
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
        "radarr" => Some("Radarr"),
        "sonarr" => Some("Sonarr"),
        "lidarr" => Some("Lidarr"),
        "readarr" => Some("Readarr"),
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
                "Implementation must be one of: Radarr, Sonarr, Lidarr, Readarr",
            ));
            None
        }
    };

    let base_url = validate_url(&input.base_url, "baseUrl", "Base URL", &mut errors);
    let prowlarr_url = validate_url(
        &input.prowlarr_url,
        "prowlarrUrl",
        "Prowlarr URL",
        &mut errors,
    );

    let api_key = input.api_key.trim();
    if api_key.is_empty() {
        errors.push(ValidationError::new("apiKey", "API key is required"));
    } else if api_key.chars().any(char::is_control) {
        errors.push(ValidationError::new(
            "apiKey",
            "API key must not contain control characters",
        ));
    } else if HeaderValue::from_str(api_key).is_err() {
        errors.push(ValidationError::new(
            "apiKey",
            "API key must contain only visible ASCII characters",
        ));
    }

    let sync_level = match input.sync_level.trim().to_ascii_lowercase().as_str() {
        "" | "disabled" => Some("disabled"),
        "addonly" => Some("addOnly"),
        "fullsync" => Some("fullSync"),
        _ => {
            errors.push(ValidationError::new(
                "syncLevel",
                "Sync level must be one of: disabled, addOnly, fullSync",
            ));
            None
        }
    };

    let sync_categories = validate_categories(
        input.sync_categories,
        "syncCategories",
        "Sync categories",
        &mut errors,
    );
    let tags = validate_categories(input.tags, "tags", "Tags", &mut errors);

    if !errors.is_empty() {
        return Err(ServiceError::Validation(errors));
    }

    Ok(ApplicationFields {
        name: name.to_string(),
        implementation: implementation.unwrap_or_default().to_string(),
        base_url,
        api_key: api_key.to_string(),
        prowlarr_url,
        sync_level: sync_level.unwrap_or("disabled").to_string(),
        sync_categories,
        tags,
    })
}

fn validate_url(
    raw: &str,
    property: &str,
    label: &str,
    errors: &mut Vec<ValidationError>,
) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        errors.push(ValidationError::new(
            property,
            format!("{label} is required"),
        ));
        return String::new();
    }
    match Url::parse(trimmed) {
        Ok(url)
            if matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none() =>
        {
            trimmed.trim_end_matches('/').to_string()
        }
        _ => {
            errors.push(ValidationError::new(
                property,
                format!(
                    "{label} must be a valid HTTP or HTTPS URL without credentials, query or fragment"
                ),
            ));
            String::new()
        }
    }
}

fn validate_categories(
    mut values: Vec<i32>,
    property: &str,
    label: &str,
    errors: &mut Vec<ValidationError>,
) -> Vec<i32> {
    if values.len() > MAX_LIST_ITEMS {
        errors.push(ValidationError::new(
            property,
            format!("{label} must contain at most {MAX_LIST_ITEMS} items"),
        ));
        return Vec::new();
    }
    if values.iter().any(|value| *value < 0) {
        errors.push(ValidationError::new(
            property,
            format!("{label} must be non-negative integers"),
        ));
        return Vec::new();
    }
    values.sort_unstable();
    values.dedup();
    values
}

const MAX_LIST_ITEMS: usize = 1000;

fn duplicate_name_error() -> ServiceError {
    ServiceError::Validation(vec![ValidationError::new(
        "name",
        "An application with this name already exists",
    )])
}

async fn test_application_connection(
    client: &reqwest::Client,
    application: &Application,
) -> Result<(), String> {
    let status_path = match application.implementation.as_str() {
        "Radarr" | "Sonarr" => "/api/v3/system/status",
        "Lidarr" | "Readarr" => "/api/v1/system/status",
        _ => return Err("unsupported application implementation".to_string()),
    };
    let mut url =
        Url::parse(&application.base_url).map_err(|_| "invalid service URL".to_string())?;
    let base_path = url.path().trim_end_matches('/').to_string();
    url.set_path(&format!("{base_path}{status_path}"));
    let api_key = HeaderValue::from_str(&application.api_key)
        .map_err(|_| "invalid application API key".to_string())?;

    let response = client
        .get(url)
        .header(ACCEPT, "application/json")
        .header("x-api-key", api_key)
        .send()
        .await
        .map_err(request_error)?;
    if !response.status().is_success() {
        return Err(format!(
            "service returned HTTP {}",
            response.status().as_u16()
        ));
    }

    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if bytes.len().saturating_add(chunk.len()) > MAX_STATUS_BYTES {
            return Err(format!("service response exceeds {MAX_STATUS_BYTES} bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| "service returned invalid status response".to_string())?;
    let Some(object) = value.as_object() else {
        return Err("service returned invalid status response".to_string());
    };
    let has_version = object
        .get("version")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|version| !version.trim().is_empty());
    if !has_version {
        return Err("service status response is missing version".to_string());
    }
    let app_name = object
        .get("appName")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let clone_name = format!("{}-rs", application.implementation);
    if !app_name.eq_ignore_ascii_case(&application.implementation)
        && !app_name.eq_ignore_ascii_case(&clone_name)
    {
        return Err("service reported a different application".to_string());
    }
    Ok(())
}

fn request_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "request timed out".to_string()
    } else if error.is_connect() {
        "could not connect to application".to_string()
    } else if error.is_decode() {
        "could not read application response".to_string()
    } else {
        "application request failed".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> ApplicationInput {
        ApplicationInput {
            id: None,
            name: Some("Radarr".to_string()),
            implementation: Some("radarr".to_string()),
            base_url: Some("http://localhost:7878/".to_string()),
            api_key: Some("secret".to_string()),
            prowlarr_url: Some("http://localhost:9696/".to_string()),
            sync_level: None,
            sync_categories: Some(vec![2000, 2000, 2010]),
            tags: None,
        }
    }

    #[test]
    fn validates_and_normalizes_application_fields() {
        let fields = validate_create(base_input()).unwrap();
        assert_eq!(fields.implementation, "Radarr");
        assert_eq!(fields.base_url, "http://localhost:7878");
        assert_eq!(fields.prowlarr_url, "http://localhost:9696");
        assert_eq!(fields.sync_level, "disabled");
        assert_eq!(fields.sync_categories, vec![2000, 2010]);
    }

    #[test]
    fn rejects_masked_key_and_invalid_urls() {
        let mut input = base_input();
        input.api_key = Some("********".to_string());
        let error = validate_create(input).unwrap_err();
        assert!(matches!(error, ServiceError::Validation(_)));

        let mut input = base_input();
        input.api_key = Some("  ********  ".to_string());
        let error = validate_create(input).unwrap_err();
        let ServiceError::Validation(errors) = error else {
            panic!("expected validation errors");
        };
        assert!(errors.iter().any(|error| error.property_name == "apiKey"));

        let mut input = base_input();
        input.api_key = Some("sécret".to_string());
        let error = validate_create(input).unwrap_err();
        let ServiceError::Validation(errors) = error else {
            panic!("expected validation errors");
        };
        assert!(errors.iter().any(|error| {
            error.property_name == "apiKey"
                && error.error_message == "API key must contain only visible ASCII characters"
        }));

        let mut input = base_input();
        input.base_url = Some("ftp://example.com".to_string());
        input.prowlarr_url = Some("http://user:pass@example.com".to_string());
        input.implementation = Some("plex".to_string());
        input.sync_level = Some("sometimes".to_string());
        input.sync_categories = Some(vec![-1]);
        let error = validate_create(input).unwrap_err();
        let ServiceError::Validation(errors) = error else {
            panic!("expected validation errors");
        };
        let properties: Vec<_> = errors
            .iter()
            .map(|error| error.property_name.as_str())
            .collect();
        assert!(properties.contains(&"baseUrl"));
        assert!(properties.contains(&"prowlarrUrl"));
        assert!(properties.contains(&"implementation"));
        assert!(properties.contains(&"syncLevel"));
        assert!(properties.contains(&"syncCategories"));
    }
}
