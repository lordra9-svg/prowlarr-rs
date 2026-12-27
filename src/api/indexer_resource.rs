use serde::Serialize;
pub use servarr_secret::MASKED_SECRET;

use crate::models::Indexer;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexerResource {
    pub id: i64,
    pub name: String,
    pub implementation: String,
    pub implementation_name: String,
    pub config_contract: String,
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    pub categories: Vec<i32>,
    pub enable: bool,
    pub priority: i32,
    pub app_profile_id: i64,
    pub tags: Vec<i32>,
    pub added: String,
    pub updated: String,
}

impl From<&Indexer> for IndexerResource {
    fn from(indexer: &Indexer) -> Self {
        let implementation_name = match indexer.implementation.as_str() {
            "newznab" => "Newznab",
            "torznab" => "Torznab",
            "cardigann" => "Cardigann",
            other => other,
        };
        let config_contract = match indexer.implementation.as_str() {
            "newznab" => "NewznabSettings",
            "torznab" => "TorznabSettings",
            "cardigann" => "CardigannSettings",
            other => other,
        };

        Self {
            id: indexer.id,
            name: indexer.name.clone(),
            implementation: indexer.implementation.clone(),
            implementation_name: implementation_name.to_string(),
            config_contract: config_contract.to_string(),
            protocol: indexer.protocol.clone(),
            base_url: indexer.base_url.clone(),
            api_key: if indexer.api_key.is_empty() {
                String::new()
            } else {
                MASKED_SECRET.to_string()
            },
            categories: indexer.categories.clone(),
            enable: indexer.enable,
            priority: indexer.priority,
            app_profile_id: indexer.app_profile_id,
            tags: indexer.tags.clone(),
            added: indexer.added.clone(),
            updated: indexer.updated_at.clone(),
        }
    }
}

pub fn implementation_schema() -> serde_json::Value {
    serde_json::json!([
        {
            "implementation": "newznab",
            "implementationName": "Newznab",
            "configContract": "NewznabSettings",
            "protocol": "usenet"
        },
        {
            "implementation": "torznab",
            "implementationName": "Torznab",
            "configContract": "TorznabSettings",
            "protocol": "torrent"
        },
        {
            "implementation": "cardigann",
            "implementationName": "Cardigann",
            "configContract": "CardigannSettings",
            "protocol": "torrent"
        }
    ])
}
