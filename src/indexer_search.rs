//! URL construction shared by indexer search transports.
//!
//! Newznab, Torznab and Cardigann-compatible endpoints all accept the newznab-style
//! `t=search` query with a query, API key, limit, offset and category list.

use crate::models::Indexer;

pub const MAX_SEARCH_LIMIT: u32 = 1000;

pub fn build_search_url(
    indexer: &Indexer,
    query: &str,
    limit: u32,
    offset: u32,
) -> Result<String, String> {
    let mut url = url::Url::parse(&indexer.base_url).map_err(|error| error.to_string())?;
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT).to_string();
    let offset = offset.to_string();
    let categories = indexer
        .categories
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");

    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("t", "search");
        pairs.append_pair("q", query);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer() -> Indexer {
        Indexer {
            id: 1,
            name: "Example".to_string(),
            implementation: "newznab".to_string(),
            protocol: "usenet".to_string(),
            base_url: "https://indexer.example/api".to_string(),
            api_key: "secret key&more".to_string(),
            categories: vec![2000, 5000],
            enable: true,
            priority: 25,
            app_profile_id: 1,
            added: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn builds_encoded_search_url_with_categories_and_paging() {
        let url = build_search_url(&indexer(), "The Matrix 1999", 250, 50).unwrap();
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
        let url = build_search_url(&value, "Matrix", 9999, 0).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();

        assert!(!pairs.contains_key("cat"));
        assert!(!pairs.contains_key("offset"));
        assert_eq!(pairs.get("limit").map(String::as_str), Some("1000"));
    }
}
