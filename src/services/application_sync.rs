use std::sync::Arc;

use reqwest::Method;
use serde::Serialize;
use serde_json::{Value, json};
use servarr_secret::MASKED_SECRET;

use super::{AuthService, ServiceError, now_rfc3339};
use crate::indexer_search;
use crate::models::{Application, Indexer};
use crate::repositories::{AppIndexerMapRepository, ApplicationRepository, IndexerRepository};

const MAX_SYNC_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncCounts {
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub skipped: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationSyncResult {
    pub application_id: i64,
    pub name: String,
    pub implementation: String,
    pub status: &'static str,
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub skipped: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationSyncSummary {
    pub synced_at: String,
    pub applications: Vec<ApplicationSyncResult>,
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub skipped: u32,
    pub failed: u32,
}

pub struct ApplicationSyncService {
    applications: Arc<dyn ApplicationRepository>,
    indexers: Arc<dyn IndexerRepository>,
    mappings: Arc<dyn AppIndexerMapRepository>,
    auth: Arc<AuthService>,
    client: reqwest::Client,
    sync_lock: tokio::sync::Mutex<()>,
}

impl ApplicationSyncService {
    pub fn new(
        applications: Arc<dyn ApplicationRepository>,
        indexers: Arc<dyn IndexerRepository>,
        mappings: Arc<dyn AppIndexerMapRepository>,
        auth: Arc<AuthService>,
    ) -> Self {
        Self {
            applications,
            indexers,
            mappings,
            auth,
            client: indexer_search::build_http_client(),
            sync_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub async fn sync(&self, force_sync: bool) -> Result<ApplicationSyncSummary, ServiceError> {
        let _guard = self.sync_lock.lock().await;
        let prowlarr_api_key = self.auth.api_key().await?;
        let applications = self.applications.list().await?;
        let indexers = self.indexers.list().await?;
        let mut applications_result = Vec::new();
        let mut totals = SyncCounts::default();
        let mut failed = 0u32;

        for application in applications
            .into_iter()
            .filter(|application| application.sync_level != "disabled")
        {
            match self
                .sync_application(&application, &indexers, &prowlarr_api_key, force_sync)
                .await
            {
                Ok(counts) => {
                    totals.added += counts.added;
                    totals.updated += counts.updated;
                    totals.removed += counts.removed;
                    totals.skipped += counts.skipped;
                    applications_result.push(ApplicationSyncResult {
                        application_id: application.id,
                        name: application.name,
                        implementation: application.implementation,
                        status: "ok",
                        added: counts.added,
                        updated: counts.updated,
                        removed: counts.removed,
                        skipped: counts.skipped,
                        error: None,
                    });
                }
                Err((error, counts)) => {
                    failed += 1;
                    totals.added += counts.added;
                    totals.updated += counts.updated;
                    totals.removed += counts.removed;
                    totals.skipped += counts.skipped;
                    applications_result.push(ApplicationSyncResult {
                        application_id: application.id,
                        name: application.name,
                        implementation: application.implementation,
                        status: "failed",
                        added: counts.added,
                        updated: counts.updated,
                        removed: counts.removed,
                        skipped: counts.skipped,
                        error: Some(error),
                    });
                }
            }
        }

        Ok(ApplicationSyncSummary {
            synced_at: now_rfc3339(),
            applications: applications_result,
            added: totals.added,
            updated: totals.updated,
            removed: totals.removed,
            skipped: totals.skipped,
            failed,
        })
    }

    async fn sync_application(
        &self,
        application: &Application,
        indexers: &[Indexer],
        prowlarr_api_key: &str,
        force_sync: bool,
    ) -> Result<SyncCounts, (String, SyncCounts)> {
        let mut counts = SyncCounts::default();
        match self
            .sync_application_inner(
                application,
                indexers,
                prowlarr_api_key,
                force_sync,
                &mut counts,
            )
            .await
        {
            Ok(()) => Ok(counts),
            Err(error) => Err((error, counts)),
        }
    }

    async fn sync_application_inner(
        &self,
        application: &Application,
        indexers: &[Indexer],
        prowlarr_api_key: &str,
        force_sync: bool,
        counts: &mut SyncCounts,
    ) -> Result<(), String> {
        let remote_api_key = application.api_key.as_str();
        let remote_list = self
            .fetch_remote_indexers(application, remote_api_key)
            .await?;
        let mut mappings = self
            .mappings
            .list_for_app(application.id)
            .await
            .map_err(|error| format!("could not load indexer mappings: {error}"))?;

        // Mappings belong to the destination application they were created against. If the
        // profile now points somewhere else, discard those mappings locally without touching
        // the previous server or the new one; discovery below can adopt matching indexers.
        let wrong_destination = mappings
            .iter()
            .filter(|mapping| mapping.destination != application.base_url)
            .cloned()
            .collect::<Vec<_>>();
        for mapping in wrong_destination {
            self.mappings
                .delete(mapping.id)
                .await
                .map_err(|error| format!("could not delete stale indexer mapping: {error}"))?;
            mappings.retain(|current| current.id != mapping.id);
        }

        // Reconcile obsolete mappings before discovery and creation so remote IDs stay
        // one-to-one. A missing remote indexer, or a reused remote ID that no longer points
        // at this local indexer, must not block name/URL adoption or cause an unrelated remote
        // indexer to be overwritten or deleted.
        let obsolete = mappings
            .iter()
            .filter(|mapping| {
                let remote = remote_list.iter().find(|remote| {
                    remote.get("id").and_then(Value::as_i64) == Some(mapping.remote_indexer_id)
                });
                match remote {
                    Some(remote) => {
                        let matches_current = remote_matches_mapping(
                            remote,
                            &application.prowlarr_url,
                            mapping.indexer_id,
                        );
                        let matches_previous = !mapping.prowlarr_url.is_empty()
                            && remote_matches_mapping(
                                remote,
                                &mapping.prowlarr_url,
                                mapping.indexer_id,
                            );
                        !(matches_current || matches_previous)
                    }
                    None => true,
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        for mapping in obsolete {
            self.mappings
                .delete(mapping.id)
                .await
                .map_err(|error| format!("could not delete stale indexer mapping: {error}"))?;
            mappings.retain(|current| current.id != mapping.id);
        }

        // Discover remote indexers that already point at this Prowlarr instance so they
        // can be updated instead of duplicated.
        for remote in &remote_list {
            if !is_remote_newznab_indexer(remote) {
                continue;
            }
            let Some(base_url) = field_str(remote, "baseUrl") else {
                continue;
            };
            let Some(indexer_id) = parse_remote_indexer_id(base_url, &application.prowlarr_url)
            else {
                continue;
            };
            let Some(remote_id) = remote
                .get("id")
                .and_then(Value::as_i64)
                .filter(|id| *id > 0)
            else {
                continue;
            };
            let remote_name = remote
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if mappings
                .iter()
                .any(|mapping| mapping.remote_indexer_id == remote_id)
            {
                continue;
            }
            if mappings
                .iter()
                .any(|mapping| mapping.indexer_id == indexer_id)
            {
                continue;
            }
            let inserted = self
                .mappings
                .upsert(
                    application.id,
                    indexer_id,
                    remote_id,
                    &remote_name,
                    &application.base_url,
                    &application.prowlarr_url,
                )
                .await
                .map_err(|error| format!("could not save indexer mapping: {error}"))?;
            mappings.push(inserted);
        }

        for indexer in indexers {
            let supported = is_supported_indexer(indexer);
            let tags_match = tags_match(application, indexer);
            let categories = effective_categories(application, indexer);
            let mapping = mappings
                .iter()
                .find(|mapping| mapping.indexer_id == indexer.id)
                .cloned();

            if let Some(mapping) = mapping {
                if application.sync_level != "fullSync" || !supported || !tags_match {
                    continue;
                }
                if categories.is_empty() {
                    self.delete_remote(application, mapping.remote_indexer_id, remote_api_key)
                        .await?;
                    self.mappings
                        .delete(mapping.id)
                        .await
                        .map_err(|error| format!("could not delete indexer mapping: {error}"))?;
                    mappings.retain(|m| m.id != mapping.id);
                    counts.removed += 1;
                    continue;
                }

                let remote = remote_list.iter().find(|remote| {
                    remote.get("id").and_then(Value::as_i64) == Some(mapping.remote_indexer_id)
                });
                match remote {
                    Some(remote) => {
                        let mut refresh_mapping = mapping.prowlarr_url != application.prowlarr_url
                            && remote_matches_mapping(
                                remote,
                                &application.prowlarr_url,
                                indexer.id,
                            );
                        if force_sync
                            || remote_needs_update(
                                remote,
                                application,
                                indexer,
                                prowlarr_api_key,
                                &categories,
                            )
                        {
                            let payload = build_indexer_payload(
                                application,
                                indexer,
                                prowlarr_api_key,
                                &categories,
                                Some(remote),
                            );
                            self.put_remote(
                                application,
                                mapping.remote_indexer_id,
                                &payload,
                                remote_api_key,
                            )
                            .await?;
                            counts.updated += 1;
                            refresh_mapping = true;
                        }
                        if refresh_mapping {
                            let refreshed = self
                                .mappings
                                .upsert(
                                    application.id,
                                    indexer.id,
                                    mapping.remote_indexer_id,
                                    &remote_indexer_name(indexer),
                                    &application.base_url,
                                    &application.prowlarr_url,
                                )
                                .await
                                .map_err(|error| {
                                    format!("could not save indexer mapping: {error}")
                                })?;
                            if let Some(existing) =
                                mappings.iter_mut().find(|current| current.id == mapping.id)
                            {
                                *existing = refreshed;
                            }
                        }
                    }
                    None => {
                        self.mappings.delete(mapping.id).await.map_err(|error| {
                            format!("could not delete indexer mapping: {error}")
                        })?;
                        mappings.retain(|m| m.id != mapping.id);
                        let payload = build_indexer_payload(
                            application,
                            indexer,
                            prowlarr_api_key,
                            &categories,
                            None,
                        );
                        let new_id = self
                            .post_remote(application, &payload, remote_api_key)
                            .await?;
                        let remote_name = payload
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let inserted = self
                            .mappings
                            .upsert(
                                application.id,
                                indexer.id,
                                new_id,
                                remote_name,
                                &application.base_url,
                                &application.prowlarr_url,
                            )
                            .await
                            .map_err(|error| format!("could not save indexer mapping: {error}"))?;
                        mappings.push(inserted);
                        counts.added += 1;
                    }
                }
                continue;
            }

            if !supported || !tags_match {
                continue;
            }
            if !indexer.enable {
                counts.skipped += 1;
                continue;
            }
            if categories.is_empty() {
                counts.skipped += 1;
                continue;
            }
            let payload =
                build_indexer_payload(application, indexer, prowlarr_api_key, &categories, None);
            let new_id = self
                .post_remote(application, &payload, remote_api_key)
                .await?;
            let remote_name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let inserted = self
                .mappings
                .upsert(
                    application.id,
                    indexer.id,
                    new_id,
                    remote_name,
                    &application.base_url,
                    &application.prowlarr_url,
                )
                .await
                .map_err(|error| format!("could not save indexer mapping: {error}"))?;
            mappings.push(inserted);
            counts.added += 1;
        }

        // A command-triggered sync removes remote indexers whose local indexer was deleted,
        // or that are no longer handled by a full-sync application.
        for mapping in mappings.clone() {
            let indexer = indexers
                .iter()
                .find(|indexer| indexer.id == mapping.indexer_id);
            let should_remove = match indexer {
                None => application.sync_level == "fullSync",
                Some(indexer) => {
                    application.sync_level == "fullSync"
                        && (!is_supported_indexer(indexer) || !tags_match(application, indexer))
                }
            };
            if should_remove {
                self.delete_remote(application, mapping.remote_indexer_id, remote_api_key)
                    .await?;
                self.mappings
                    .delete(mapping.id)
                    .await
                    .map_err(|error| format!("could not delete indexer mapping: {error}"))?;
                counts.removed += 1;
            }
        }

        Ok(())
    }

    async fn fetch_remote_indexers(
        &self,
        application: &Application,
        api_key: &str,
    ) -> Result<Vec<Value>, String> {
        let url = indexer_endpoint(application, "");
        let (status, bytes) = self.send(Method::GET, &url, api_key, None).await?;
        if !(200..300).contains(&status.as_u16()) {
            return Err(format!("remote returned HTTP {}", status.as_u16()));
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "remote returned invalid JSON".to_string())?;
        value
            .as_array()
            .cloned()
            .ok_or_else(|| "remote indexer list was not an array".to_string())
    }

    async fn post_remote(
        &self,
        application: &Application,
        payload: &Value,
        api_key: &str,
    ) -> Result<i64, String> {
        let url = indexer_endpoint(application, "");
        let bytes = self
            .send_indexer_write(Method::POST, &url, payload, api_key)
            .await?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "remote returned invalid JSON".to_string())?;
        value
            .get("id")
            .and_then(Value::as_i64)
            .filter(|id| *id > 0)
            .ok_or_else(|| "remote response did not include an indexer id".to_string())
    }

    async fn put_remote(
        &self,
        application: &Application,
        remote_id: i64,
        payload: &Value,
        api_key: &str,
    ) -> Result<(), String> {
        let url = indexer_endpoint(application, &format!("/{remote_id}"));
        self.send_indexer_write(Method::PUT, &url, payload, api_key)
            .await?;
        Ok(())
    }

    async fn delete_remote(
        &self,
        application: &Application,
        remote_id: i64,
        api_key: &str,
    ) -> Result<(), String> {
        let url = indexer_endpoint(application, &format!("/{remote_id}"));
        let (status, _) = self.send(Method::DELETE, &url, api_key, None).await?;
        let code = status.as_u16();
        if (200..300).contains(&code) || code == 404 {
            Ok(())
        } else {
            Err(format!("remote returned HTTP {code}"))
        }
    }

    async fn send_indexer_write(
        &self,
        method: Method,
        url: &str,
        payload: &Value,
        api_key: &str,
    ) -> Result<Vec<u8>, String> {
        let (status, bytes) = self
            .send(method.clone(), url, api_key, Some(payload))
            .await?;
        if (200..300).contains(&status.as_u16()) {
            return Ok(bytes);
        }
        if status.as_u16() == 400 {
            let forced = format!("{url}?forceSave=true");
            let (status, bytes) = self.send(method, &forced, api_key, Some(payload)).await?;
            if (200..300).contains(&status.as_u16()) {
                return Ok(bytes);
            }
            return Err(format!("remote returned HTTP {}", status.as_u16()));
        }
        Err(format!("remote returned HTTP {}", status.as_u16()))
    }

    async fn send(
        &self,
        method: Method,
        url: &str,
        api_key: &str,
        body: Option<&Value>,
    ) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
        let mut request = self
            .client
            .request(method, url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header("x-api-key", api_key);
        if let Some(body) = body {
            request = request.json(body);
        }
        let mut response = request.send().await.map_err(request_error)?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(request_error)? {
            if bytes.len().saturating_add(chunk.len()) > MAX_SYNC_RESPONSE_BYTES {
                return Err("remote response was too large".to_string());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
    }
}

fn indexer_endpoint(application: &Application, suffix: &str) -> String {
    let route = match application.implementation.as_str() {
        "Radarr" | "Sonarr" => "/api/v3/indexer",
        _ => "/api/v1/indexer",
    };
    format!(
        "{}{}{}",
        application.base_url.trim_end_matches('/'),
        route,
        suffix
    )
}

fn is_remote_newznab_indexer(remote: &Value) -> bool {
    remote
        .get("implementation")
        .and_then(Value::as_str)
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "newznab" | "torznab"))
}

fn remote_matches_mapping(remote: &Value, prowlarr_url: &str, indexer_id: i64) -> bool {
    field_str(remote, "baseUrl")
        .and_then(|base_url| parse_remote_indexer_id(base_url, prowlarr_url))
        == Some(indexer_id)
}

fn remote_base_url_matches(remote: &Value, application: &Application, indexer: &Indexer) -> bool {
    let Some(base_url) = field_str(remote, "baseUrl") else {
        return false;
    };
    let expected = remote_base_url(application, indexer);
    let (Ok(base), Ok(expected)) = (url::Url::parse(base_url.trim()), url::Url::parse(&expected))
    else {
        return false;
    };
    base.scheme() == expected.scheme()
        && base.host_str() == expected.host_str()
        && base.port_or_known_default() == expected.port_or_known_default()
        && base.username().is_empty()
        && base.password().is_none()
        && base.query().is_none()
        && base.fragment().is_none()
        && base.path().trim_end_matches('/') == expected.path().trim_end_matches('/')
}

fn parse_remote_indexer_id(base_url: &str, prowlarr_url: &str) -> Option<i64> {
    let base = url::Url::parse(base_url.trim()).ok()?;
    let prowlarr = url::Url::parse(prowlarr_url.trim()).ok()?;
    if base.scheme() != prowlarr.scheme()
        || base.host_str()? != prowlarr.host_str()?
        || base.port_or_known_default() != prowlarr.port_or_known_default()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return None;
    }
    let prefix = prowlarr.path().trim_end_matches('/');
    let remainder = if prefix.is_empty() {
        base.path().trim_start_matches('/')
    } else {
        let remainder = base.path().strip_prefix(prefix)?;
        remainder.strip_prefix('/')?
    };
    let remainder = remainder.trim_end_matches('/');
    let remainder = remainder.strip_suffix("/api").unwrap_or(remainder);
    let remainder = remainder.trim_end_matches('/');
    if remainder.is_empty() || remainder.contains('/') {
        return None;
    }
    remainder.parse::<i64>().ok().filter(|id| *id > 0)
}

fn is_supported_indexer(indexer: &Indexer) -> bool {
    matches!(indexer.implementation.as_str(), "newznab" | "torznab")
}

fn tags_match(application: &Application, indexer: &Indexer) -> bool {
    application.tags.is_empty()
        || application
            .tags
            .iter()
            .any(|tag| indexer.tags.contains(tag))
}

fn effective_categories(application: &Application, indexer: &Indexer) -> Vec<i32> {
    let mut categories = if application.sync_categories.is_empty() {
        indexer.categories.clone()
    } else {
        indexer
            .categories
            .iter()
            .copied()
            .filter(|category| {
                application.sync_categories.iter().any(|wanted| {
                    *wanted == *category
                        || (*wanted >= 1000
                            && wanted % 1000 == 0
                            && category / 1000 * 1000 == *wanted)
                })
            })
            .collect()
    };
    categories.sort_unstable();
    categories.dedup();
    categories
}

fn implementation_name(indexer: &Indexer) -> &'static str {
    if indexer.protocol == "torrent" {
        "Torznab"
    } else {
        "Newznab"
    }
}

fn remote_indexer_name(indexer: &Indexer) -> String {
    format!("{} (Prowlarr)", indexer.name)
}

fn remote_base_url(application: &Application, indexer: &Indexer) -> String {
    format!(
        "{}/{}/",
        application.prowlarr_url.trim_end_matches('/'),
        indexer.id
    )
}

fn build_indexer_payload(
    application: &Application,
    indexer: &Indexer,
    api_key: &str,
    categories: &[i32],
    remote: Option<&Value>,
) -> Value {
    let implementation = implementation_name(indexer);
    let mut payload = remote.cloned().unwrap_or_else(|| json!({}));
    let Some(object) = payload.as_object_mut() else {
        return json!({});
    };
    object.insert(
        "id".to_string(),
        json!(
            remote
                .and_then(|remote| remote.get("id"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
        ),
    );
    object.insert("name".to_string(), json!(remote_indexer_name(indexer)));
    object.insert("implementation".to_string(), json!(implementation));
    object.insert(
        "configContract".to_string(),
        json!(format!("{implementation}Settings")),
    );
    object.insert("enableRss".to_string(), json!(indexer.enable));
    object.insert("enableAutomaticSearch".to_string(), json!(indexer.enable));
    object.insert("enableInteractiveSearch".to_string(), json!(indexer.enable));
    object.insert("priority".to_string(), json!(indexer.priority));
    object
        .entry("tags".to_string())
        .or_insert_with(|| json!([]));

    let desired_fields = [
        ("baseUrl", json!(remote_base_url(application, indexer))),
        ("apiPath", json!("/api")),
        ("apiKey", json!(api_key)),
        ("categories", json!(categories)),
    ];
    let mut fields = remote
        .and_then(|remote| remote.get("fields"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (order, (name, value)) in desired_fields.into_iter().enumerate() {
        if let Some(existing) = fields
            .iter_mut()
            .find(|field| field.get("name").and_then(Value::as_str) == Some(name))
        {
            if let Some(field) = existing.as_object_mut() {
                field.insert("value".to_string(), value);
            }
        } else {
            fields.push(json!({
                "order": order,
                "name": name,
                "value": value
            }));
        }
    }
    object.insert("fields".to_string(), Value::Array(fields));
    payload
}

fn remote_needs_update(
    remote: &Value,
    application: &Application,
    indexer: &Indexer,
    api_key: &str,
    categories: &[i32],
) -> bool {
    let implementation = implementation_name(indexer);
    if remote.get("name").and_then(Value::as_str) != Some(remote_indexer_name(indexer).as_str()) {
        return true;
    }
    for key in [
        "enableRss",
        "enableAutomaticSearch",
        "enableInteractiveSearch",
    ] {
        if remote.get(key).and_then(Value::as_bool) != Some(indexer.enable) {
            return true;
        }
    }
    if remote.get("priority").and_then(Value::as_i64) != Some(indexer.priority as i64) {
        return true;
    }
    if remote.get("implementation").and_then(Value::as_str) != Some(implementation) {
        return true;
    }
    let contract = format!("{implementation}Settings");
    if remote.get("configContract").and_then(Value::as_str) != Some(contract.as_str()) {
        return true;
    }
    if !remote_base_url_matches(remote, application, indexer) {
        return true;
    }
    if field_str(remote, "apiPath") != Some("/api") {
        return true;
    }
    match field_str(remote, "apiKey") {
        Some(value) if value == api_key || value == MASKED_SECRET => {}
        _ => return true,
    }
    field_int_list(remote, "categories").as_deref() != Some(categories)
}

fn field_value<'a>(remote: &'a Value, name: &str) -> Option<&'a Value> {
    remote
        .get("fields")
        .and_then(Value::as_array)?
        .iter()
        .find(|field| field.get("name").and_then(Value::as_str) == Some(name))?
        .get("value")
}

fn field_str<'a>(remote: &'a Value, name: &str) -> Option<&'a str> {
    field_value(remote, name).and_then(Value::as_str)
}

fn field_int_list(remote: &Value, name: &str) -> Option<Vec<i32>> {
    let array = field_value(remote, name)?.as_array()?;
    let mut values = Vec::with_capacity(array.len());
    for value in array {
        let value = value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))?;
        let value = i32::try_from(value).ok()?;
        if value < 0 {
            return None;
        }
        values.push(value);
    }
    values.sort_unstable();
    values.dedup();
    Some(values)
}

fn request_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "remote request timed out".to_string()
    } else if error.is_connect() {
        "could not connect to remote application".to_string()
    } else if error.is_decode() {
        "could not read remote response".to_string()
    } else {
        "remote application request failed".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_canonical_remote_indexer_urls() {
        assert_eq!(
            parse_remote_indexer_id("http://LOCALHOST:9696/7/", "http://localhost:9696"),
            Some(7)
        );
        assert_eq!(
            parse_remote_indexer_id("http://localhost:80/7/api", "http://localhost"),
            Some(7)
        );
        assert_eq!(
            parse_remote_indexer_id(
                "https://public.example/prowlarr/7/",
                "https://public.example/prowlarr"
            ),
            Some(7)
        );
        assert_eq!(
            parse_remote_indexer_id(
                "https://public.example/other/7/",
                "https://public.example/prowlarr"
            ),
            None
        );
        assert_eq!(
            parse_remote_indexer_id(
                "https://public.example/prowlarr7/",
                "https://public.example/prowlarr"
            ),
            None
        );
        assert_eq!(
            parse_remote_indexer_id(
                "https://public.example/prowlarr2/",
                "https://public.example/prowlarr"
            ),
            None
        );
        assert_eq!(
            parse_remote_indexer_id(
                "https://public.example/prowlarr/7/",
                "https://public.example/prowlarr"
            ),
            Some(7)
        );
        assert_eq!(
            parse_remote_indexer_id("https://other.example/7/", "https://public.example"),
            None
        );
        assert_eq!(
            parse_remote_indexer_id("http://localhost:9696/0/", "http://localhost:9696"),
            None
        );
    }
}
