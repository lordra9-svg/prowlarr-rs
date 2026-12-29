//! Search transport for Newznab/Torznab-compatible indexers.
//!
//! The query URL construction and XML parsing are pure, so they can be tested without a
//! network. The async helpers add the HTTP request and bounded response handling.

use std::collections::BTreeMap;
use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::models::{Indexer, Release};

pub const MAX_SEARCH_LIMIT: u32 = 1000;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESULTS: usize = 5000;
const MAX_REDIRECTS: usize = 5;

/// Build the shared HTTP client for indexer traffic.
///
/// Redirects are limited to the same scheme, host and port so query-string credentials cannot
/// be forwarded to another origin; automatic Referer headers are disabled for the same reason.
pub fn build_http_client() -> reqwest::Client {
    let user_agent = format!("prowlarr-rs/{}", env!("CARGO_PKG_VERSION"));
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(user_agent)
        .referer(false)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            let Some(previous) = attempt.previous().last() else {
                return attempt.follow();
            };
            let next = attempt.url();
            let same_origin = previous.scheme() == next.scheme()
                && previous.host_str() == next.host_str()
                && previous.port_or_known_default() == next.port_or_known_default();
            if same_origin && matches!(next.scheme(), "http" | "https") {
                attempt.follow()
            } else {
                attempt.error("redirect to a different origin is not allowed")
            }
        }))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub fn build_search_url(
    indexer: &Indexer,
    query: &str,
    limit: u32,
    offset: u32,
    requested_categories: &[i32],
) -> Result<String, String> {
    let mut url = url::Url::parse(&indexer.base_url).map_err(|error| error.to_string())?;
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT).to_string();
    let offset = offset.to_string();
    let mut selected_categories = if requested_categories.is_empty() {
        indexer.categories.clone()
    } else {
        requested_categories.to_vec()
    };
    selected_categories.sort_unstable();
    selected_categories.dedup();
    let categories = selected_categories
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");

    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("t", "search");
        if !query.is_empty() {
            pairs.append_pair("q", query);
        }
        pairs.append_pair("apikey", &indexer.api_key);
        pairs.append_pair("extended", "1");
        pairs.append_pair("limit", &limit);
        if offset != "0" {
            pairs.append_pair("offset", &offset);
        }
        if !categories.is_empty() {
            pairs.append_pair("cat", &categories);
        }
    }

    Ok(url.to_string())
}

pub fn build_caps_url(indexer: &Indexer) -> Result<String, String> {
    let mut url = url::Url::parse(&indexer.base_url).map_err(|error| error.to_string())?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("t", "caps");
        pairs.append_pair("apikey", &indexer.api_key);
    }
    Ok(url.to_string())
}

/// How an indexer request failed, used to update indexer health and backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexerErrorKind {
    /// DNS or connection failure; upstream records this without escalating backoff.
    Connection,
    Timeout,
    Http {
        status: u16,
        retry_after: Option<Duration>,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexerRequestError {
    kind: IndexerErrorKind,
    message: String,
}

impl IndexerRequestError {
    pub(crate) fn new(kind: IndexerErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> IndexerErrorKind {
        self.kind
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self.kind {
            IndexerErrorKind::Http { retry_after, .. } => retry_after,
            _ => None,
        }
    }

    pub fn http_status(&self) -> Option<u16> {
        match self.kind {
            IndexerErrorKind::Http { status, .. } => Some(status),
            _ => None,
        }
    }

    fn other(message: impl Into<String>) -> Self {
        Self::new(IndexerErrorKind::Other, message)
    }
}

impl std::fmt::Display for IndexerRequestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for IndexerRequestError {}

pub async fn search_indexer(
    client: &reqwest::Client,
    indexer: &Indexer,
    query: &str,
    limit: u32,
    offset: u32,
    requested_categories: &[i32],
) -> Result<Vec<Release>, IndexerRequestError> {
    if indexer.implementation == "cardigann" {
        return Err(IndexerRequestError::other(
            "Cardigann definitions are not supported yet",
        ));
    }

    let url = build_search_url(indexer, query, limit, offset, requested_categories)
        .map_err(IndexerRequestError::other)?;
    let body = fetch_xml(client, &url).await?;
    let mut releases = parse_releases(indexer, &body).map_err(IndexerRequestError::other)?;
    releases.truncate(MAX_RESULTS);
    Ok(releases)
}

pub async fn test_indexer_connection(
    client: &reqwest::Client,
    indexer: &Indexer,
) -> Result<(), IndexerRequestError> {
    if indexer.implementation == "cardigann" {
        return Err(IndexerRequestError::other(
            "Cardigann definitions are not supported yet",
        ));
    }

    let url = build_caps_url(indexer).map_err(IndexerRequestError::other)?;
    let body = fetch_xml(client, &url).await?;
    parse_caps(&body).map_err(IndexerRequestError::other)
}

async fn fetch_xml(client: &reqwest::Client, url: &str) -> Result<String, IndexerRequestError> {
    let response = client
        .get(url)
        .header(
            reqwest::header::ACCEPT,
            "application/xml, text/xml, application/rss+xml, */*",
        )
        .send()
        .await
        .map_err(request_error)?;

    let status = response.status();
    if !status.is_success() {
        let retry_after = parse_retry_after(response.headers(), time::OffsetDateTime::now_utc());
        return Err(IndexerRequestError::new(
            IndexerErrorKind::Http {
                status: status.as_u16(),
                retry_after,
            },
            format!("indexer returned HTTP {}", status.as_u16()),
        ));
    }

    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(IndexerRequestError::other(format!(
                "indexer response exceeds {} bytes",
                MAX_RESPONSE_BYTES
            )));
        }
        bytes.extend_from_slice(&chunk);
    }

    String::from_utf8(bytes)
        .map_err(|_| IndexerRequestError::other("indexer response is not valid UTF-8"))
}

/// Upper bound for a server supplied Retry-After, matching the longest escalation period.
const MAX_RETRY_AFTER_SECONDS: u64 = 24 * 60 * 60;

pub(crate) fn parse_retry_after(
    headers: &reqwest::header::HeaderMap,
    now: time::OffsetDateTime,
) -> Option<Duration> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = value.parse::<u64>() {
        // Zero is a valid explicit delay; keep it distinct from a missing header.
        return Some(Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECONDS)));
    }
    // HTTP-date values use the IMF-fixdate form with a literal GMT zone, which the strict
    // RFC 2822 parser rejects; rewrite the zone and parse the remainder.
    let normalized = value
        .strip_suffix(" GMT")
        .map(|prefix| format!("{prefix} +0000"))
        .unwrap_or_else(|| value.to_string());
    let when =
        time::OffsetDateTime::parse(&normalized, &time::format_description::well_known::Rfc2822)
            .ok()?;
    let delta = when - now;
    if delta <= time::Duration::ZERO {
        return None;
    }
    let whole = u64::try_from(delta.whole_seconds()).ok()?;
    // Round a positive sub-second delta up so a retry date less than a second away is
    // not mistaken for a missing delay.
    let seconds = if delta.subsec_nanoseconds() > 0 {
        whole.saturating_add(1)
    } else {
        whole
    };
    Some(Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECONDS)))
}

pub(crate) fn request_error(error: reqwest::Error) -> IndexerRequestError {
    if error.is_timeout() {
        IndexerRequestError::new(IndexerErrorKind::Timeout, "request timed out")
    } else if error.is_connect() {
        IndexerRequestError::new(IndexerErrorKind::Connection, "could not connect to indexer")
    } else if error.is_decode() {
        IndexerRequestError::other("could not read indexer response")
    } else {
        IndexerRequestError::other("indexer request failed")
    }
}

pub fn parse_caps(xml: &str) -> Result<(), String> {
    let mut reader = Reader::from_str(xml);
    let mut depth = 0usize;
    let mut root: Option<String> = None;
    let mut root_closed = false;

    loop {
        match reader
            .read_event()
            .map_err(|_| "invalid XML response".to_string())?
        {
            Event::Start(element) => {
                if root_closed {
                    return Err("invalid XML response: content outside document root".to_string());
                }
                let name = local_name(&element);
                if name == "error" {
                    return Err(error_element_message(&element));
                }
                if depth == 0 && root.is_some() {
                    return Err("invalid XML response: multiple root elements".to_string());
                }
                if root.is_none() {
                    root = Some(name);
                }
                depth += 1;
            }
            Event::Empty(element) => {
                if root_closed {
                    return Err("invalid XML response: content outside document root".to_string());
                }
                let name = local_name(&element);
                if name == "error" {
                    return Err(error_element_message(&element));
                }
                if depth == 0 {
                    if root.is_some() {
                        return Err("invalid XML response: multiple root elements".to_string());
                    }
                    root = Some(name);
                    root_closed = true;
                }
            }
            Event::End(_) => {
                if depth == 0 {
                    return Err("invalid XML response".to_string());
                }
                depth -= 1;
                if depth == 0 {
                    root_closed = true;
                }
            }
            Event::Text(text) => {
                if depth == 0 {
                    let raw = text
                        .decode()
                        .map_err(|_| "invalid XML response".to_string())?;
                    reject_text_outside_root(&raw)?;
                }
            }
            Event::CData(_) => {
                if depth == 0 {
                    return Err("invalid XML response: content outside document root".to_string());
                }
            }
            Event::GeneralRef(_) => {
                if depth == 0 {
                    return Err("invalid XML response: content outside document root".to_string());
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if depth != 0 || !root_closed {
        return Err("invalid XML response: incomplete document".to_string());
    }
    if root.as_deref() != Some("caps") {
        return Err("response did not contain an indexer capabilities document".to_string());
    }
    Ok(())
}

fn reject_text_outside_root(text: &str) -> Result<(), String> {
    if text.chars().all(char::is_whitespace) {
        Ok(())
    } else {
        Err("invalid XML response: text outside document root".to_string())
    }
}

pub fn parse_releases(indexer: &Indexer, xml: &str) -> Result<Vec<Release>, String> {
    let mut reader = Reader::from_str(xml);
    let mut releases = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut root: Option<String> = None;
    let mut root_closed = false;
    let mut found_rss = false;
    let mut found_channel = false;
    let mut in_item = false;
    let mut builder = ItemBuilder::default();
    let mut current_field: Option<Field> = None;
    let mut field_text = String::new();

    loop {
        match reader
            .read_event()
            .map_err(|_| "invalid XML response".to_string())?
        {
            Event::Start(element) => {
                if root_closed {
                    return Err("invalid XML response: content outside document root".to_string());
                }
                let name = local_name(&element);
                if name == "error" {
                    return Err(error_element_message(&element));
                }
                if stack.is_empty() {
                    if root.is_some() {
                        return Err("invalid XML response: multiple root elements".to_string());
                    }
                    root = Some(name.clone());
                }
                let in_rss = stack.as_slice() == ["rss"];
                let in_channel = stack.as_slice() == ["rss", "channel"];
                let in_item_element = stack.as_slice() == ["rss", "channel", "item"];

                if name == "rss" && stack.is_empty() {
                    found_rss = true;
                }
                if name == "channel" && in_rss {
                    found_channel = true;
                }

                if name == "item" && in_channel {
                    builder = ItemBuilder::default();
                    current_field = None;
                    field_text.clear();
                    in_item = true;
                } else if in_item && in_item_element && is_item_element(&name) {
                    handle_item_element(
                        &element,
                        &name,
                        &mut builder,
                        &mut current_field,
                        &mut field_text,
                    )?;
                }
                stack.push(name);
            }
            Event::Empty(element) => {
                if root_closed {
                    return Err("invalid XML response: content outside document root".to_string());
                }
                let name = local_name(&element);
                if name == "error" {
                    return Err(error_element_message(&element));
                }
                if stack.is_empty() {
                    if root.is_some() {
                        return Err("invalid XML response: multiple root elements".to_string());
                    }
                    root = Some(name.clone());
                    root_closed = true;
                }
                let in_rss = stack.as_slice() == ["rss"];
                let in_item_element = stack.as_slice() == ["rss", "channel", "item"];

                if name == "rss" && stack.is_empty() {
                    found_rss = true;
                }
                if name == "channel" && in_rss {
                    found_channel = true;
                }
                if in_item && in_item_element && matches!(name.as_str(), "enclosure" | "attr") {
                    handle_item_element(
                        &element,
                        &name,
                        &mut builder,
                        &mut current_field,
                        &mut field_text,
                    )?;
                }
            }
            Event::Text(text) => {
                let raw = text.decode().map_err(|_| "invalid XML text".to_string())?;
                if stack.is_empty() {
                    reject_text_outside_root(&raw)?;
                } else if in_item && stack.len() == 4 && current_field.is_some() {
                    let value = quick_xml::escape::unescape(&raw)
                        .map_err(|_| "invalid XML text".to_string())?;
                    field_text.push_str(&value);
                }
            }
            Event::CData(data) => {
                if stack.is_empty() {
                    return Err("invalid XML response: content outside document root".to_string());
                }
                if in_item && stack.len() == 4 && current_field.is_some() {
                    let raw = data.into_inner();
                    field_text.push_str(&String::from_utf8_lossy(&raw));
                }
            }
            Event::GeneralRef(reference) => {
                if stack.is_empty() {
                    return Err("invalid XML response: content outside document root".to_string());
                }
                if in_item && stack.len() == 4 && current_field.is_some() {
                    let raw = reference
                        .decode()
                        .map_err(|_| "invalid XML entity".to_string())?;
                    let entity = format!("&{raw};");
                    let resolved = quick_xml::escape::unescape(&entity)
                        .map_err(|_| "invalid XML entity".to_string())?;
                    field_text.push_str(&resolved);
                }
            }
            Event::End(element) => {
                if stack.is_empty() {
                    return Err("invalid XML response".to_string());
                }
                let name = String::from_utf8_lossy(element.name().local_name().as_ref())
                    .to_ascii_lowercase();
                let closed = stack.pop();
                if closed.as_deref() != Some(name.as_str()) {
                    return Err("invalid XML response".to_string());
                }
                if stack.is_empty() {
                    root_closed = true;
                }
                let in_channel = stack.as_slice() == ["rss", "channel"];
                let in_item_element = stack.as_slice() == ["rss", "channel", "item"];

                if name == "item" && in_item && in_channel {
                    if releases.len() < MAX_RESULTS
                        && let Some(release) = std::mem::take(&mut builder).build(indexer)
                    {
                        releases.push(release);
                    }
                    in_item = false;
                    current_field = None;
                    field_text.clear();
                } else if in_item
                    && in_item_element
                    && let Some(field) = current_field
                    && field.tag() == name
                {
                    builder.set(field, field_text.trim());
                    current_field = None;
                    field_text.clear();
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if !stack.is_empty() || !root_closed {
        return Err("invalid XML response: incomplete document".to_string());
    }
    if root.as_deref() != Some("rss") || !found_rss || !found_channel {
        return Err("response did not contain an RSS feed".to_string());
    }

    Ok(releases)
}

fn is_item_element(name: &str) -> bool {
    matches!(
        name,
        "title" | "guid" | "link" | "comments" | "pubdate" | "enclosure" | "attr" | "category"
    )
}

fn handle_item_element(
    element: &BytesStart<'_>,
    name: &str,
    builder: &mut ItemBuilder,
    current_field: &mut Option<Field>,
    field_text: &mut String,
) -> Result<(), String> {
    match name {
        "enclosure" => {
            let attrs = attributes(element)?;
            if let Some(url) = attrs.get("url").filter(|value| !value.trim().is_empty()) {
                builder.enclosure_url = Some(url.trim().to_string());
            }
            if let Some(length) = attrs
                .get("length")
                .and_then(|value| value.trim().parse::<i64>().ok())
            {
                builder.enclosure_length = Some(length);
            }
        }
        "attr" => {
            let attrs = attributes(element)?;
            builder.apply_attribute(&attrs);
        }
        "title" | "guid" | "link" | "comments" | "pubdate" | "category" => {
            *current_field = Field::from_tag(name);
            field_text.clear();
            // Text may follow; attribute-only elements are handled on End.
        }
        _ => {}
    }

    Ok(())
}

fn local_name(element: &BytesStart<'_>) -> String {
    String::from_utf8_lossy(element.name().local_name().as_ref()).to_ascii_lowercase()
}

fn attributes(element: &BytesStart<'_>) -> Result<BTreeMap<String, String>, String> {
    let mut result = BTreeMap::new();
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| "invalid XML attribute".to_string())?;
        let key = String::from_utf8_lossy(attribute.key.local_name().as_ref()).to_ascii_lowercase();
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|_| "invalid XML attribute value".to_string())?
            .into_owned();
        result.insert(key, value);
    }
    Ok(result)
}

fn error_element_message(element: &BytesStart<'_>) -> String {
    let code = attributes(element)
        .ok()
        .and_then(|attrs| attrs.get("code").cloned())
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 10
                && value.bytes().all(|byte| byte.is_ascii_digit())
        });
    match code {
        Some(code) => format!("indexer returned error {code}"),
        None => "indexer returned an error".to_string(),
    }
}

#[derive(Debug, Clone, Copy)]
enum Field {
    Title,
    Guid,
    Link,
    Comments,
    PubDate,
    Category,
}

impl Field {
    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "title" => Some(Self::Title),
            "guid" => Some(Self::Guid),
            "link" => Some(Self::Link),
            "comments" => Some(Self::Comments),
            "pubdate" => Some(Self::PubDate),
            "category" => Some(Self::Category),
            _ => None,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Guid => "guid",
            Self::Link => "link",
            Self::Comments => "comments",
            Self::PubDate => "pubdate",
            Self::Category => "category",
        }
    }
}

#[derive(Default)]
struct ItemBuilder {
    title: String,
    guid: String,
    link: Option<String>,
    comments: Option<String>,
    pub_date: Option<String>,
    enclosure_url: Option<String>,
    enclosure_length: Option<i64>,
    size: Option<i64>,
    categories: Vec<i32>,
    seeders: Option<i32>,
    leechers: Option<i32>,
    magnet_url: Option<String>,
}

impl ItemBuilder {
    fn set(&mut self, field: Field, value: &str) {
        match field {
            Field::Title => self.title = value.to_string(),
            Field::Guid => self.guid = value.to_string(),
            Field::Link => self.link = nonempty(value),
            Field::Comments => self.comments = nonempty(value),
            Field::PubDate => self.pub_date = nonempty(value),
            Field::Category => {
                if let Ok(category) = value.parse::<i32>()
                    && category >= 0
                {
                    self.categories.push(category);
                }
            }
        }
    }

    fn apply_attribute(&mut self, attrs: &BTreeMap<String, String>) {
        let Some(name) = attrs.get("name").map(|value| value.to_ascii_lowercase()) else {
            return;
        };
        let Some(value) = attrs.get("value") else {
            return;
        };
        match name.as_str() {
            "size" => {
                if let Ok(size) = value.trim().parse::<i64>() {
                    self.size = Some(size.max(0));
                }
            }
            "seeders" => {
                if let Ok(seeders) = value.trim().parse::<i32>() {
                    self.seeders = Some(seeders.max(0));
                }
            }
            "leechers" => {
                if let Ok(leechers) = value.trim().parse::<i32>() {
                    self.leechers = Some(leechers.max(0));
                }
            }
            "category" => {
                if let Ok(category) = value.trim().parse::<i32>()
                    && category >= 0
                {
                    self.categories.push(category);
                }
            }
            "magneturl" | "magnet_url" => self.magnet_url = nonempty(value),
            _ => {}
        }
    }

    fn build(self, indexer: &Indexer) -> Option<Release> {
        let title = self.title.trim().to_string();
        if title.is_empty() {
            return None;
        }
        let mut categories = self.categories;
        categories.sort_unstable();
        categories.dedup();
        if categories.is_empty() {
            categories = indexer.categories.clone();
        }

        let download_url = self.enclosure_url.or(self.link);
        let guid = if self.guid.trim().is_empty() {
            download_url
                .clone()
                .or_else(|| self.magnet_url.clone())
                .unwrap_or_else(|| format!("{}:{}", indexer.id, title))
        } else {
            self.guid.trim().to_string()
        };
        let size = self.size.or(self.enclosure_length).unwrap_or(0).max(0);

        Some(Release {
            guid,
            title,
            indexer_id: indexer.id,
            indexer: indexer.name.clone(),
            size,
            download_url,
            info_url: self.comments.clone(),
            comment_url: self.comments,
            publish_date: self.pub_date,
            protocol: indexer.protocol.clone(),
            categories,
            seeders: self.seeders,
            leechers: self.leechers,
            magnet_url: self.magnet_url,
        })
    }
}

fn nonempty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer() -> Indexer {
        Indexer {
            id: 1,
            version: 1,
            name: "Example".to_string(),
            implementation: "newznab".to_string(),
            protocol: "usenet".to_string(),
            base_url: "https://indexer.example/api".to_string(),
            api_key: "secret key&more".to_string(),
            categories: vec![2000, 5000],
            enable: true,
            priority: 25,
            app_profile_id: 1,
            tags: Vec::new(),
            added: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn builds_encoded_search_url_with_categories_and_paging() {
        let url = build_search_url(&indexer(), "The Matrix 1999", 250, 50, &[]).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();

        assert_eq!(parsed.host_str(), Some("indexer.example"));
        assert_eq!(parsed.path(), "/api");
        assert_eq!(pairs.get("t").map(String::as_str), Some("search"));
        assert_eq!(pairs.get("q").map(String::as_str), Some("The Matrix 1999"));
        assert_eq!(
            pairs.get("apikey").map(String::as_str),
            Some("secret key&more")
        );
        assert_eq!(pairs.get("extended").map(String::as_str), Some("1"));
        assert_eq!(pairs.get("limit").map(String::as_str), Some("250"));
        assert_eq!(pairs.get("offset").map(String::as_str), Some("50"));
        assert_eq!(pairs.get("cat").map(String::as_str), Some("2000,5000"));
        assert!(!url.contains(' '));
        assert!(url.contains("The+Matrix+1999") || url.contains("The%20Matrix%201999"));
    }

    #[test]
    fn omits_empty_categories_and_zero_offset() {
        let mut value = indexer();
        value.categories.clear();
        let url = build_search_url(&value, "Matrix", 9999, 0, &[]).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();

        assert!(!pairs.contains_key("cat"));
        assert!(!pairs.contains_key("offset"));
        assert_eq!(pairs.get("limit").map(String::as_str), Some("1000"));
    }

    #[test]
    fn omits_query_parameter_for_recent_feed_requests() {
        let url = build_search_url(&indexer(), "", 100, 0, &[5000]).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert!(!pairs.contains_key("q"));
        assert_eq!(pairs.get("t").map(String::as_str), Some("search"));
        assert_eq!(pairs.get("cat").map(String::as_str), Some("5000"));
    }

    #[test]
    fn requested_categories_override_configured_categories() {
        let url = build_search_url(&indexer(), "Matrix", 10, 0, &[5000, 2040, 5000]).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(pairs.get("cat").map(String::as_str), Some("2040,5000"));
    }

    #[test]
    fn builds_caps_url() {
        let url = build_caps_url(&indexer()).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(pairs.get("t").map(String::as_str), Some("caps"));
        assert_eq!(
            pairs.get("apikey").map(String::as_str),
            Some("secret key&more")
        );
    }

    #[test]
    fn parses_newznab_rss_releases_and_attributes() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
  <channel>
    <title>Example</title>
    <item>
      <title>The Matrix &amp; More</title>
      <guid isPermaLink="false">release-1</guid>
      <link>https://indexer.example/download/1</link>
      <comments>https://indexer.example/details/1</comments>
      <pubDate>Wed, 24 Dec 2026 12:00:00 +0000</pubDate>
      <enclosure url="https://indexer.example/nzb/1" length="123456" type="application/x-nzb"/>
      <category>2000</category>
      <newznab:attr name="size" value="123456"/>
      <newznab:attr name="category" value="2040"/>
    </item>
    <item>
      <title><![CDATA[Second <Movie>]]></title>
      <newznab:attr name="size" value="99"/>
    </item>
  </channel>
</rss>"#;

        let releases = parse_releases(&indexer(), xml).unwrap();
        assert_eq!(releases.len(), 2);
        let first = &releases[0];
        assert_eq!(first.title, "The Matrix & More");
        assert_eq!(first.guid, "release-1");
        assert_eq!(first.indexer_id, 1);
        assert_eq!(first.indexer, "Example");
        assert_eq!(first.protocol, "usenet");
        assert_eq!(first.size, 123456);
        assert_eq!(
            first.download_url.as_deref(),
            Some("https://indexer.example/nzb/1")
        );
        assert_eq!(
            first.info_url.as_deref(),
            Some("https://indexer.example/details/1")
        );
        assert_eq!(
            first.publish_date.as_deref(),
            Some("Wed, 24 Dec 2026 12:00:00 +0000")
        );
        assert_eq!(first.categories, vec![2000, 2040]);
        assert_eq!(releases[1].title, "Second <Movie>");
        assert_eq!(releases[1].guid, "1:Second <Movie>");
        assert_eq!(releases[1].categories, vec![2000, 5000]);
    }

    #[test]
    fn parses_torznab_seeders_and_magnet() {
        let xml = r#"<rss xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><item>
          <title>Torrent</title>
          <link>https://indexer.example/torrent/1</link>
          <torznab:attr name="seeders" value="15"/>
          <torznab:attr name="leechers" value="4"/>
          <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:abc"/>
        </item></channel></rss>"#;
        let mut value = indexer();
        value.implementation = "torznab".to_string();
        value.protocol = "torrent".to_string();
        let releases = parse_releases(&value, xml).unwrap();
        assert_eq!(releases[0].seeders, Some(15));
        assert_eq!(releases[0].leechers, Some(4));
        assert_eq!(
            releases[0].magnet_url.as_deref(),
            Some("magnet:?xt=urn:btih:abc")
        );
    }

    #[test]
    fn preserves_whitespace_between_text_and_cdata() {
        let xml = r#"<rss><channel><item><title>The <![CDATA[Matrix]]> 1999</title></item></channel></rss>"#;
        let releases = parse_releases(&indexer(), xml).unwrap();
        assert_eq!(releases[0].title, "The Matrix 1999");
    }

    #[test]
    fn reports_sanitized_indexer_error_element() {
        let xml = r#"<error code="100" description="Rejected apikey=secret-key from upstream"/>"#;
        let error = parse_releases(&indexer(), xml).unwrap_err();
        assert_eq!(error, "indexer returned error 100");
        assert!(!error.contains("secret-key"));

        let dynamic = r#"<error code="not-a-code" description="secret-key"/>"#;
        let error = parse_releases(&indexer(), dynamic).unwrap_err();
        assert_eq!(error, "indexer returned an error");
        assert!(!error.contains("secret-key"));
    }

    #[test]
    fn accepts_only_items_inside_a_direct_rss_channel() {
        let nested_channel =
            parse_releases(&indexer(), "<rss><foo><channel/></foo></rss>").unwrap_err();
        assert!(nested_channel.contains("RSS feed"), "{nested_channel}");

        let item_outside = parse_releases(
            &indexer(),
            "<rss><channel/><item><title>X</title></item></rss>",
        )
        .unwrap();
        assert!(item_outside.is_empty());

        let nested_item = parse_releases(
            &indexer(),
            "<rss><channel><item><title>Outer</title><item><title>Inner</title></item></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(nested_item.len(), 1);
        assert_eq!(nested_item[0].title, "Outer");

        let sibling_item = parse_releases(
            &indexer(),
            "<rss><foo><item><title>Sibling</title></item></foo><channel/></rss>",
        )
        .unwrap();
        assert!(sibling_item.is_empty());

        let nested_field = parse_releases(
            &indexer(),
            "<rss><channel><item><title>A<item><title>B</title></item>C</title></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(nested_field.len(), 1);
        assert_eq!(nested_field[0].title, "AC");

        let direct = parse_releases(
            &indexer(),
            "<rss><channel><item><title>Direct</title></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].title, "Direct");
    }

    #[test]
    fn rejects_non_rss_content_outside_root_and_incomplete_xml() {
        assert!(parse_releases(&indexer(), "<html><body>login</body></html>").is_err());
        assert!(parse_releases(&indexer(), "<rss><channel>").is_err());
        assert!(parse_releases(&indexer(), "<rss></rss>").is_err());
        assert!(parse_releases(&indexer(), "<rss><channel/></rss><p/>").is_err());
        assert!(parse_releases(&indexer(), "<rss><channel/></rss>text").is_err());
        assert!(parse_releases(&indexer(), "text<rss><channel/></rss>").is_err());
        assert!(parse_releases(&indexer(), "<rss><channel/></rss><![CDATA[x]]>").is_err());
        assert!(parse_releases(&indexer(), "<rss><channel/></rss><![CDATA[ ]]>").is_err());
    }

    #[test]
    fn retry_after_zero_is_an_explicit_zero_delay() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "0".parse().unwrap());
        let now = time::OffsetDateTime::parse(
            "2026-12-28T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        assert_eq!(parse_retry_after(&headers, now), Some(Duration::ZERO));
    }

    #[test]
    fn retry_after_http_date_rounds_subsecond_delay_up() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            "Tue, 28 Dec 2026 12:00:01 GMT".parse().unwrap(),
        );
        let now = time::OffsetDateTime::parse(
            "2026-12-28T12:00:00.5Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        assert_eq!(
            parse_retry_after(&headers, now),
            Some(Duration::from_secs(1))
        );

        let past = time::OffsetDateTime::parse(
            "2026-12-28T12:00:01.5Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        assert_eq!(parse_retry_after(&headers, past), None);
    }

    #[test]
    fn parses_caps_and_reports_errors() {
        assert!(parse_caps(r#"<caps><server title="Example"/></caps>"#).is_ok());
        assert!(parse_caps(r#"<caps/>"#).is_ok());
        assert_eq!(
            parse_caps(r#"<error code="100" description="Bad key"/>"#).unwrap_err(),
            "indexer returned error 100"
        );
        assert!(parse_caps("not xml").is_err());
        assert!(parse_caps("<rss/>").is_err());
        assert!(parse_caps("<caps>").is_err());
        assert!(parse_caps("<foo><caps/></foo>").is_err());
        assert!(parse_caps("<caps/><p>login</p>").is_err());
        assert!(parse_caps("<caps/>text").is_err());
        assert!(parse_caps("text<caps/>").is_err());
        assert!(parse_caps("<caps/><![CDATA[x]]>").is_err());
        assert!(parse_caps("<caps/><![CDATA[ ]]>").is_err());
    }
}
