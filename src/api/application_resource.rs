use serde::Serialize;
use serde_json::{Value, json};
pub use servarr_secret::MASKED_SECRET;

use crate::models::Application;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationResource {
    pub id: i64,
    pub name: String,
    pub sync_level: String,
    pub enable: bool,
    pub implementation: String,
    pub implementation_name: String,
    pub config_contract: String,
    pub info_link: String,
    pub fields: Vec<Value>,
    pub tags: Vec<i32>,
    pub added: String,
    pub updated: String,
}

impl From<&Application> for ApplicationResource {
    fn from(application: &Application) -> Self {
        let implementation_name = application.implementation.clone();
        let config_contract = format!("{}Settings", application.implementation);
        let info_link = format!(
            "https://wiki.servarr.com/prowlarr/supported#{}",
            application.implementation.to_ascii_lowercase()
        );
        let masked_key = if application.api_key.is_empty() {
            String::new()
        } else {
            MASKED_SECRET.to_string()
        };
        let fields = vec![
            json!({
                "order": 0,
                "name": "prowlarrUrl",
                "label": "Prowlarr Server",
                "value": application.prowlarr_url,
                "type": "textbox",
                "privacy": "normal"
            }),
            json!({
                "order": 1,
                "name": "baseUrl",
                "label": format!("{} Server", application.implementation),
                "value": application.base_url,
                "type": "textbox",
                "privacy": "normal"
            }),
            json!({
                "order": 2,
                "name": "apiKey",
                "label": "API Key",
                "value": masked_key,
                "type": "textbox",
                "privacy": "apiKey"
            }),
            json!({
                "order": 5,
                "name": "syncCategories",
                "label": "Sync Categories",
                "value": application.sync_categories,
                "type": "select",
                "privacy": "normal"
            }),
        ];

        Self {
            id: application.id,
            name: application.name.clone(),
            sync_level: application.sync_level.clone(),
            enable: application.sync_level != "disabled",
            implementation: application.implementation.clone(),
            implementation_name,
            config_contract,
            info_link,
            fields,
            tags: application.tags.clone(),
            added: application.added.clone(),
            updated: application.updated_at.clone(),
        }
    }
}

pub fn application_schema() -> Value {
    let implementations = [
        ("Radarr", "radarr", 7878),
        ("Sonarr", "sonarr", 8989),
        ("Lidarr", "lidarr", 8686),
        ("Readarr", "readarr", 8787),
    ];
    let entries: Vec<Value> = implementations
        .into_iter()
        .map(|(name, slug, port)| {
            let fields = vec![
                json!({
                    "order": 0,
                    "name": "prowlarrUrl",
                    "label": "Prowlarr Server",
                    "value": "http://localhost:9696",
                    "type": "textbox",
                    "privacy": "normal"
                }),
                json!({
                    "order": 1,
                    "name": "baseUrl",
                    "label": format!("{name} Server"),
                    "value": format!("http://localhost:{port}"),
                    "type": "textbox",
                    "privacy": "normal"
                }),
                json!({
                    "order": 2,
                    "name": "apiKey",
                    "label": "API Key",
                    "type": "textbox",
                    "privacy": "apiKey"
                }),
                json!({
                    "order": 5,
                    "name": "syncCategories",
                    "label": "Sync Categories",
                    "value": [2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060, 2070, 2080, 2090],
                    "type": "select",
                    "privacy": "normal"
                }),
            ];
            json!({
                "syncLevel": "fullSync",
                "enable": true,
                "fields": fields,
                "implementationName": name,
                "implementation": name,
                "configContract": format!("{name}Settings"),
                "infoLink": format!("https://wiki.servarr.com/prowlarr/supported#{slug}"),
                "tags": [],
                "presets": []
            })
        })
        .collect();
    Value::Array(entries)
}
