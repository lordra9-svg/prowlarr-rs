use serde::Deserialize;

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
