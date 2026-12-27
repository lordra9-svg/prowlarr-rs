use serde::Deserialize;

use crate::services::applications::ApplicationInput;
use crate::services::indexers::IndexerInput;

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
}

impl From<ApplicationInputDto> for ApplicationInput {
    fn from(input: ApplicationInputDto) -> Self {
        Self {
            id: input.id,
            name: input.name,
            implementation: input.implementation,
            base_url: input.base_url,
            api_key: input.api_key,
            prowlarr_url: input.prowlarr_url,
            sync_level: input.sync_level,
            sync_categories: input.sync_categories,
            tags: input.tags,
        }
    }
}

impl From<IndexerInputDto> for IndexerInput {
    fn from(input: IndexerInputDto) -> Self {
        Self {
            name: input.name,
            implementation: input.implementation,
            protocol: input.protocol,
            base_url: input.base_url,
            api_key: input.api_key,
            categories: input.categories,
            enable: input.enable,
            priority: input.priority,
            app_profile_id: input.app_profile_id,
        }
    }
}
