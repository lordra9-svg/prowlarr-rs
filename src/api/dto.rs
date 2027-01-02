use serde::Deserialize;
use serde_json::Value;

use crate::services::applications::ApplicationInput;
use crate::services::indexers::IndexerInput;
use crate::services::{ServiceError, ValidationError};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexerInputDto {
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

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationInputDto {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub implementation: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub prowlarr_url: Option<String>,
    pub sync_level: Option<String>,
    pub sync_categories: Option<Vec<i32>>,
    pub tags: Option<Vec<i32>>,
    pub fields: Option<Vec<ApplicationFieldDto>>,
}

#[derive(Debug, Deserialize)]
pub struct ApplicationFieldDto {
    pub name: String,
    #[serde(default)]
    pub value: Value,
}

impl TryFrom<ApplicationInputDto> for ApplicationInput {
    type Error = ServiceError;

    fn try_from(input: ApplicationInputDto) -> Result<Self, ServiceError> {
        let mut resolved = ApplicationInput {
            id: input.id,
            name: input.name,
            implementation: input.implementation,
            base_url: input.base_url,
            api_key: input.api_key,
            prowlarr_url: input.prowlarr_url,
            sync_level: input.sync_level,
            sync_categories: input.sync_categories,
            tags: input.tags,
        };
        for field in input.fields.unwrap_or_default() {
            match field.name.as_str() {
                "prowlarrUrl" if resolved.prowlarr_url.is_none() => {
                    resolved.prowlarr_url = field_string(field.value, "prowlarrUrl")?;
                }
                "baseUrl" if resolved.base_url.is_none() => {
                    resolved.base_url = field_string(field.value, "baseUrl")?;
                }
                "apiKey" if resolved.api_key.is_none() => {
                    resolved.api_key = field_string(field.value, "apiKey")?;
                }
                "syncCategories" if resolved.sync_categories.is_none() => {
                    resolved.sync_categories = field_int_list(field.value, "syncCategories")?;
                }
                _ => {}
            }
        }
        Ok(resolved)
    }
}

fn field_string(value: Value, property: &str) -> Result<Option<String>, ServiceError> {
    match value {
        Value::Null => Ok(None),
        Value::String(value) => Ok(Some(value)),
        _ => Err(ServiceError::Validation(vec![ValidationError::new(
            property,
            format!("{property} must be a string"),
        )])),
    }
}

fn field_int_list(value: Value, property: &str) -> Result<Option<Vec<i32>>, ServiceError> {
    match value {
        Value::Null => Ok(None),
        value => serde_json::from_value(value).map(Some).map_err(|_| {
            ServiceError::Validation(vec![ValidationError::new(
                property,
                format!("{property} must be an array of integers"),
            )])
        }),
    }
}

impl From<IndexerInputDto> for IndexerInput {
    fn from(input: IndexerInputDto) -> Self {
        Self {
            id: input.id,
            name: input.name,
            implementation: input.implementation,
            protocol: input.protocol,
            base_url: input.base_url,
            api_key: input.api_key,
            categories: input.categories,
            enable: input.enable,
            priority: input.priority,
            app_profile_id: input.app_profile_id,
            tags: input.tags,
        }
    }
}
