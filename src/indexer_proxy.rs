//! Newznab/Torznab XML responses for synced remote applications.
//!
//! Remote applications are configured with `{prowlarrUrl}/{indexerId}/` and `apiPath=/api`,
//! so they query this server directly instead of the upstream indexer.

use std::collections::BTreeMap;

use time::OffsetDateTime;
use time::format_description::well_known::{Rfc2822, Rfc3339};

use crate::models::{Indexer, Release};

pub fn error_xml(code: i32, description: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<error code=\"{}\" description=\"{}\"/>",
        code,
        escape_attribute(description)
    )
}

pub fn caps_xml(indexer: &Indexer) -> String {
    let mut categories: Vec<i32> = indexer.categories.clone();
    categories.sort_unstable();
    categories.dedup();

    let mut groups: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for category in categories {
        let parent = if category >= 1000 {
            category / 1000 * 1000
        } else {
            category
        };
        groups.entry(parent).or_default().push(category);
    }

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<caps>\n  <server title=\"prowlarr-rs\"/>\n  <limits max=\"1000\" default=\"100\"/>\n  <searching>\n    <search available=\"yes\" supportedParams=\"q\"/>\n    <tv-search available=\"yes\" supportedParams=\"q\"/>\n    <movie-search available=\"yes\" supportedParams=\"q\"/>\n    <music-search available=\"yes\" supportedParams=\"q\"/>\n    <book-search available=\"yes\" supportedParams=\"q\"/>\n  </searching>\n  <categories>\n",
    );
    for (parent, children) in groups {
        xml.push_str(&format!(
            "    <category id=\"{}\" name=\"{}\">\n",
            parent,
            escape_attribute(&category_name(parent))
        ));
        for child in children {
            if child == parent {
                continue;
            }
            xml.push_str(&format!(
                "      <subcat id=\"{}\" name=\"{}\"/>\n",
                child,
                escape_attribute(&format!("Category {child}"))
            ));
        }
        xml.push_str("    </category>\n");
    }
    xml.push_str("  </categories>\n</caps>");
    xml
}

pub fn releases_xml(
    indexer: &Indexer,
    releases: &[Release],
    proxy_base: &str,
    api_key: &str,
) -> String {
    let attr_prefix = if indexer.protocol == "torrent" {
        "torznab"
    } else {
        "newznab"
    };
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\" xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\n  <channel>\n    <title>{}</title>\n",
        escape_text(&format!("prowlarr-rs - {}", indexer.name))
    );
    for release in releases {
        xml.push_str("    <item>\n");
        xml.push_str(&format!(
            "      <title>{}</title>\n",
            escape_text(&release.title)
        ));
        let proxied_download = release
            .download_url
            .as_deref()
            .and_then(|link| proxied_download_url(proxy_base, indexer.id, api_key, link));
        let direct_magnet = release
            .download_url
            .as_deref()
            .filter(|link| is_magnet_link(link) && !contains_secret(link, &indexer.api_key));
        let magnet = direct_magnet.or_else(|| {
            release
                .magnet_url
                .as_deref()
                .filter(|link| is_magnet_link(link) && !contains_secret(link, &indexer.api_key))
        });
        let guid_leaks_download = matches!(
            release.download_url.as_deref(),
            Some(url) if url == release.guid
        ) || sanitize_public_url(&release.guid, &indexer.api_key)
            .as_deref()
            != Some(release.guid.as_str());
        let guid = if guid_leaks_download {
            proxied_download
                .clone()
                .unwrap_or_else(|| fallback_guid(indexer.id, &release.guid))
        } else {
            release.guid.clone()
        };
        xml.push_str(&format!(
            "      <guid isPermaLink=\"false\">{}</guid>\n",
            escape_text(&guid)
        ));
        let safe_info = release
            .info_url
            .as_deref()
            .and_then(|url| sanitize_public_url(url, &indexer.api_key));
        let link = proxied_download
            .as_deref()
            .or(magnet)
            .or(safe_info.as_deref());
        if let Some(link) = link {
            xml.push_str(&format!("      <link>{}</link>\n", escape_text(link)));
        }
        let comments = release
            .comment_url
            .as_deref()
            .and_then(|url| sanitize_public_url(url, &indexer.api_key))
            .or(safe_info);
        if let Some(comments) = comments {
            xml.push_str(&format!(
                "      <comments>{}</comments>\n",
                escape_text(&comments)
            ));
        }
        if let Some(pub_date) = release.publish_date.as_deref().and_then(rss_date) {
            xml.push_str(&format!(
                "      <pubDate>{}</pubDate>\n",
                escape_text(&pub_date)
            ));
        }
        if let Some(download_url) = proxied_download.as_deref() {
            let media_type = if indexer.protocol == "torrent" {
                "application/x-bittorrent"
            } else {
                "application/x-nzb"
            };
            xml.push_str(&format!(
                "      <enclosure url=\"{}\" length=\"{}\" type=\"{}\"/>\n",
                escape_attribute(download_url),
                release.size.max(0),
                media_type
            ));
        }
        for category in &release.categories {
            xml.push_str(&format!(
                "      <{attr_prefix}:attr name=\"category\" value=\"{}\"/>\n",
                category
            ));
        }
        xml.push_str(&format!(
            "      <{attr_prefix}:attr name=\"size\" value=\"{}\"/>\n",
            release.size.max(0)
        ));
        if let Some(seeders) = release.seeders {
            xml.push_str(&format!(
                "      <{attr_prefix}:attr name=\"seeders\" value=\"{seeders}\"/>\n"
            ));
        }
        if let Some(leechers) = release.leechers {
            xml.push_str(&format!(
                "      <{attr_prefix}:attr name=\"leechers\" value=\"{leechers}\"/>\n"
            ));
        }
        if let Some(magnet_url) = magnet {
            xml.push_str(&format!(
                "      <{attr_prefix}:attr name=\"magneturl\" value=\"{}\"/>\n",
                escape_attribute(magnet_url)
            ));
        }
        xml.push_str("    </item>\n");
    }
    xml.push_str("  </channel>\n</rss>");
    xml
}

fn is_magnet_link(value: &str) -> bool {
    url::Url::parse(value.trim()).is_ok_and(|parsed| parsed.scheme() == "magnet")
}

fn fallback_guid(indexer_id: i64, value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("prowlarr-rs-{indexer_id}-{hash:016x}")
}

fn sanitize_public_url(value: &str, api_key: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || contains_secret(trimmed, api_key) {
        return None;
    }
    let Ok(mut parsed) = url::Url::parse(trimmed) else {
        return Some(trimmed.to_string());
    };
    if (!parsed.username().is_empty() || parsed.password().is_some())
        && (parsed.set_username("").is_err() || parsed.set_password(None).is_err())
    {
        return None;
    }
    if matches!(parsed.scheme(), "http" | "https")
        && parsed
            .query_pairs()
            .any(|(name, _)| is_sensitive_query_name(&name))
    {
        let kept = parsed
            .query_pairs()
            .filter(|(name, _)| !is_sensitive_query_name(name))
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect::<Vec<_>>();
        if kept.is_empty() {
            parsed.set_query(None);
        } else {
            parsed.query_pairs_mut().clear().extend_pairs(kept);
        }
    }
    let cleaned = parsed.to_string();
    if contains_secret(&cleaned, api_key) {
        None
    } else {
        Some(cleaned)
    }
}

fn contains_secret(value: &str, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    if value.contains(secret) {
        return true;
    }
    let strict = percent_encode_rfc3986(secret);
    if value.contains(&strict) {
        return true;
    }
    let decoded = percent_decode(value);
    if contains_bytes(&decoded, secret.as_bytes()) {
        return true;
    }
    // Form encoding maps raw '+' to space before percent-decoding, while '%2B' stays a
    // literal '+'. Decode that form separately so both representations are caught.
    let form_decoded = percent_decode(&value.replace('+', " "));
    contains_bytes(&form_decoded, secret.as_bytes())
}

fn percent_encode_rfc3986(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(*byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn percent_decode(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            decoded.push(high * 16 + low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    decoded
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn is_sensitive_query_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "apikey"
            | "api_key"
            | "api-key"
            | "key"
            | "token"
            | "secret"
            | "password"
            | "pass"
            | "passkey"
            | "rsskey"
            | "auth"
            | "authkey"
            | "accesskey"
            | "secretkey"
            | "privatekey"
    ) || lower.ends_with("apikey")
        || lower.ends_with("token")
        || lower.ends_with("passkey")
        || lower.ends_with("rsskey")
        || lower.ends_with("accesskey")
        || lower.ends_with("secretkey")
}

fn proxied_download_url(
    proxy_base: &str,
    indexer_id: i64,
    api_key: &str,
    link: &str,
) -> Option<String> {
    let parsed = url::Url::parse(link).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", link)
        .append_pair("apikey", api_key)
        .finish();
    Some(format!(
        "{}/{indexer_id}/download?{query}",
        proxy_base.trim_end_matches('/')
    ))
}

pub fn matches_categories(release: &Release, requested: &[i32]) -> bool {
    if requested.is_empty() {
        return true;
    }
    requested.iter().any(|wanted| {
        release.categories.iter().any(|category| {
            category == wanted
                || (*wanted >= 1000 && wanted % 1000 == 0 && category / 1000 * 1000 == *wanted)
        })
    })
}

fn category_name(id: i32) -> String {
    match id {
        1000 => "Console".to_string(),
        2000 => "Movies".to_string(),
        3000 => "Audio".to_string(),
        4000 => "PC".to_string(),
        5000 => "TV".to_string(),
        6000 => "XXX".to_string(),
        7000 => "Books".to_string(),
        8000 => "Other".to_string(),
        other => format!("Category {other}"),
    }
}

fn rss_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = OffsetDateTime::parse(trimmed, &Rfc3339)
        && let Ok(formatted) = parsed.format(&Rfc2822)
    {
        return Some(formatted);
    }
    Some(trimmed.to_string())
}

fn escape_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attribute(value: &str) -> String {
    escape_text(value)
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer() -> Indexer {
        Indexer {
            id: 7,
            version: 1,
            name: "Example".to_string(),
            implementation: "torznab".to_string(),
            protocol: "torrent".to_string(),
            base_url: "https://indexer.example/api".to_string(),
            api_key: "secret".to_string(),
            categories: vec![2040, 2000, 5000],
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
    fn renders_grouped_caps_categories() {
        let xml = caps_xml(&indexer());
        assert!(xml.contains("<category id=\"2000\" name=\"Movies\">"));
        assert!(xml.contains("<subcat id=\"2040\""));
        assert!(xml.contains("<category id=\"5000\""));
        assert!(xml.contains("<search available=\"yes\" supportedParams=\"q\"/>"));
        assert!(xml.contains("<tv-search available=\"yes\" supportedParams=\"q\"/>"));
        assert!(xml.contains("<movie-search available=\"yes\" supportedParams=\"q\"/>"));
        assert!(xml.contains("<music-search available=\"yes\" supportedParams=\"q\"/>"));
        assert!(xml.contains("<book-search available=\"yes\" supportedParams=\"q\"/>"));
        assert!(!xml.contains("available=\"true\""));
    }

    #[test]
    fn keeps_magnet_download_links_direct() {
        let release = Release {
            guid: "guid-magnet".to_string(),
            title: "Magnet Release".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 10,
            download_url: Some("magnet:?xt=urn:btih:abc".to_string()),
            info_url: None,
            comment_url: None,
            publish_date: None,
            protocol: "torrent".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: None,
        };
        let xml = releases_xml(&indexer(), &[release], "https://prowlarr.test", "api-key");
        assert!(xml.contains("<link>magnet:?xt=urn:btih:abc</link>"));
        assert!(!xml.contains("/download?"));
        assert!(!xml.contains("<enclosure"));
        assert!(xml.contains("torznab:attr name=\"magneturl\" value=\"magnet:?xt=urn:btih:abc\""));
    }

    #[test]
    fn strips_configured_api_key_from_magnet_links() {
        let mut encoded_indexer = indexer();
        encoded_indexer.api_key = "secret key".to_string();
        let release = Release {
            guid: "guid-secret-magnet".to_string(),
            title: "Secret Magnet".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 10,
            download_url: Some(
                "magnet:?xt=urn:btih:abc&tr=https://tracker.example/secret%20key%26more"
                    .to_string(),
            ),
            info_url: Some("https://indexer.example/details/1".to_string()),
            comment_url: None,
            publish_date: None,
            protocol: "torrent".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: Some(
                "magnet:?xt=urn:btih:def&tr=https://tracker.example/secret%20key%26more"
                    .to_string(),
            ),
        };
        let xml = releases_xml(
            &encoded_indexer,
            &[release],
            "https://prowlarr.test",
            "api-key",
        );
        assert!(!xml.contains("magnet:"));
        assert!(!xml.contains("secret%20key%26more"));
        assert!(!xml.contains("magneturl"));
        assert!(xml.contains("<link>https://indexer.example/details/1</link>"));
        assert!(contains_secret(
            "https://tracker.example/api%2Dkey",
            "api-key"
        ));
        assert!(contains_secret(
            "https://tracker.example/secret%20key/file",
            "secret key"
        ));
        assert!(contains_secret(
            "https://tracker.example/secret+key/file",
            "secret key"
        ));
        assert!(!contains_secret(
            "https://tracker.example/other",
            "secret key"
        ));
        assert!(contains_secret(
            "https://tracker.example/release-a%2Bb+c/file",
            "a+b c"
        ));
        assert!(!contains_secret(
            "https://tracker.example/release-a%2Bb%2Bc/file",
            "a+b c"
        ));
        let mut mixed_indexer = indexer();
        mixed_indexer.api_key = "a+b c".to_string();
        let mixed_guid = Release {
            guid: "release-a%2Bb+c".to_string(),
            title: "Mixed Key GUID".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 10,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: None,
            protocol: "torrent".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: None,
        };
        let xml = releases_xml(
            &mixed_indexer,
            &[mixed_guid],
            "https://prowlarr.test",
            "api-key",
        );
        assert!(!xml.contains("release-a%2Bb+c"));
        assert!(xml.contains("<guid isPermaLink=\"false\">prowlarr-rs-7-"));
    }

    #[test]
    fn ignores_non_magnet_magneturl_attributes() {
        let mut encoded_indexer = indexer();
        encoded_indexer.api_key = "api-key".to_string();
        let release = Release {
            guid: "guid-non-magnet".to_string(),
            title: "Non Magnet Attr".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 10,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: None,
            protocol: "torrent".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: Some(
                "https://tracker.example/download?passkey=leak&apikey=api-key".to_string(),
            ),
        };
        let xml = releases_xml(
            &encoded_indexer,
            &[release],
            "https://prowlarr.test",
            "api-key",
        );
        assert!(!xml.contains("passkey"));
        assert!(!xml.contains("magneturl"));
        assert!(!xml.contains("<link>"));
    }

    #[test]
    fn renders_releases_as_torznab_rss_with_escaped_values() {
        let release = Release {
            guid: "guid-1".to_string(),
            title: "A & B <test>".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 42,
            download_url: Some("https://indexer.example/download?a=1&b=2".to_string()),
            info_url: None,
            comment_url: None,
            publish_date: Some("2026-12-24T12:00:00Z".to_string()),
            protocol: "torrent".to_string(),
            categories: vec![2040],
            seeders: Some(5),
            leechers: Some(2),
            magnet_url: Some("magnet:?xt=urn:btih:abc".to_string()),
        };
        let xml = releases_xml(
            &indexer(),
            &[release],
            "http://localhost:9696",
            "prowlarr key",
        );
        assert!(xml.contains("<title>A &amp; B &lt;test&gt;</title>"));
        assert!(xml.contains(
            "url=\"http://localhost:9696/7/download?link=https%3A%2F%2Findexer.example%2Fdownload%3Fa%3D1%26b%3D2&amp;apikey=prowlarr+key\""
        ));
        assert!(!xml.contains("url=\"https://indexer.example/download"));
        assert!(xml.contains("<torznab:attr name=\"seeders\" value=\"5\"/>"));
        assert!(xml.contains("<pubDate>"));
    }

    #[test]
    fn sanitizes_guid_that_repeats_the_download_url() {
        let mut release = Release {
            guid: "https://indexer.example/download?apikey=secret".to_string(),
            title: "Release".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 1,
            download_url: Some("https://indexer.example/download?apikey=secret".to_string()),
            info_url: None,
            comment_url: None,
            publish_date: None,
            protocol: "usenet".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: None,
        };
        let xml = releases_xml(
            &indexer(),
            &[release.clone()],
            "http://localhost:9696",
            "key",
        );
        assert!(!xml.contains("apikey=secret<"));
        assert!(xml.contains("http://localhost:9696/7/download?link="));

        release.download_url = None;
        let xml = releases_xml(&indexer(), &[release], "http://localhost:9696", "key");
        assert!(xml.contains("<guid isPermaLink=\"false\">prowlarr-rs-7-"));
        assert!(!xml.contains("apikey=secret"));
    }

    #[test]
    fn strips_credentials_from_comments_and_info_urls() {
        let mut release = Release {
            guid: "guid-1".to_string(),
            title: "Release".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 1,
            download_url: None,
            info_url: Some("https://indexer.example/details/1?apikey=leak&id=7".to_string()),
            comment_url: Some("https://indexer.example/comments/1?token=hidden&id=8".to_string()),
            publish_date: None,
            protocol: "usenet".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: None,
        };
        let xml = releases_xml(
            &indexer(),
            &[release.clone()],
            "http://localhost:9696",
            "key",
        );
        assert!(!xml.contains("apikey=leak"));
        assert!(!xml.contains("token=hidden"));
        assert!(xml.contains("https://indexer.example/details/1?id=7"));
        assert!(xml.contains("https://indexer.example/comments/1?id=8"));

        release.comment_url = Some("https://indexer.example/secret/details".to_string());
        let xml = releases_xml(&indexer(), &[release], "http://localhost:9696", "key");
        assert!(!xml.contains("indexer.example/secret/details"));
    }

    #[test]
    fn strips_userinfo_and_tracker_keys_from_public_urls() {
        assert_eq!(
            sanitize_public_url(
                "https://user:tracker-pass@indexer.example/details/1?passkey=abc&id=7",
                "configured-secret"
            )
            .as_deref(),
            Some("https://indexer.example/details/1?id=7")
        );
        assert_eq!(
            sanitize_public_url(
                "https://indexer.example/details/1?rsskey=abc&id=7",
                "configured-secret"
            )
            .as_deref(),
            Some("https://indexer.example/details/1?id=7")
        );
        assert_eq!(
            sanitize_public_url(
                "https://indexer.example/details/1?rsskey=abc",
                "configured-secret"
            )
            .as_deref(),
            Some("https://indexer.example/details/1")
        );
        assert!(
            sanitize_public_url(
                "https://user:configured-secret@indexer.example/details",
                "configured-secret"
            )
            .is_none()
        );
        let mut release = Release {
            guid: "guid-1".to_string(),
            title: "Release".to_string(),
            indexer_id: 7,
            indexer: "Example".to_string(),
            size: 1,
            download_url: None,
            info_url: Some(
                "https://user:tracker-pass@indexer.example/details/1?passkey=leak&id=7".to_string(),
            ),
            comment_url: Some("https://indexer.example/comments/1?rsskey=leak2&id=8".to_string()),
            publish_date: None,
            protocol: "usenet".to_string(),
            categories: vec![2000],
            seeders: None,
            leechers: None,
            magnet_url: None,
        };
        let xml = releases_xml(
            &indexer(),
            &[release.clone()],
            "http://localhost:9696",
            "configured-secret",
        );
        assert!(!xml.contains("tracker-pass"));
        assert!(!xml.contains("passkey"));
        assert!(!xml.contains("rsskey"));
        assert!(xml.contains("https://indexer.example/details/1?id=7"));
        assert!(xml.contains("https://indexer.example/comments/1?id=8"));
        release.comment_url = None;
        let xml = releases_xml(
            &indexer(),
            &[release],
            "http://localhost:9696",
            "configured-secret",
        );
        assert!(!xml.contains("tracker-pass"));
        assert!(!xml.contains("passkey"));
    }

    #[test]
    fn category_filter_matches_parent_groups() {
        let release = Release {
            guid: "g".to_string(),
            title: "t".to_string(),
            indexer_id: 1,
            indexer: "i".to_string(),
            size: 0,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: None,
            protocol: "usenet".to_string(),
            categories: vec![2040],
            seeders: None,
            leechers: None,
            magnet_url: None,
        };
        assert!(matches_categories(&release, &[2000]));
        assert!(matches_categories(&release, &[2040]));
        assert!(!matches_categories(&release, &[5000]));
        assert!(!matches_categories(&release, &[2010]));
    }
}
