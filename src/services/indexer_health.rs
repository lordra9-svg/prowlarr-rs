//! Health resource entries for indexers that are currently blocked by failures.

use std::collections::HashMap;

use serde::Serialize;
use time::OffsetDateTime;

use super::indexer_status::{IndexerStatusService, parse_time};
use super::{IndexerService, ServiceError};
use crate::models::{Indexer, IndexerStatus};

const LONG_TERM_FAILURE_SECONDS: i64 = 6 * 60 * 60;
const WIKI_URL: &str =
    "https://wiki.servarr.com/prowlarr/system#indexers-are-unavailable-due-to-failures";

/// Prowlarr-compatible health resource entry.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthEntry {
    pub id: i64,
    pub source: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub message: String,
    pub wiki_url: String,
}

/// Build health warnings for enabled indexers that are currently blocked.
pub async fn evaluate(
    indexers: &IndexerService,
    statuses: &IndexerStatusService,
) -> Result<Vec<HealthEntry>, ServiceError> {
    let now = OffsetDateTime::now_utc();
    let indexers = indexers.list().await?;
    let blocked = statuses.blocked_at(now).await?;
    Ok(health_entries(&indexers, &blocked, now))
}

pub fn health_entries(
    indexers: &[Indexer],
    blocked: &[IndexerStatus],
    now: OffsetDateTime,
) -> Vec<HealthEntry> {
    if indexers.is_empty() {
        return Vec::new();
    }
    let configured = indexers.iter().collect::<Vec<_>>();
    let blocked_by_id = blocked
        .iter()
        .map(|status| (status.indexer_id, status))
        .collect::<HashMap<_, _>>();
    let cutoff = now - time::Duration::seconds(LONG_TERM_FAILURE_SECONDS);
    let mut short_term = Vec::new();
    let mut long_term = Vec::new();
    for indexer in &configured {
        let Some(status) = blocked_by_id.get(&indexer.id) else {
            continue;
        };
        let Some(initial) = parse_time(status.initial_failure.as_deref()) else {
            continue;
        };
        if initial > cutoff {
            short_term.push(indexer.name.clone());
        } else {
            long_term.push(indexer.name.clone());
        }
    }

    let mut entries = Vec::new();
    push_entry(
        &mut entries,
        "IndexerStatusCheck",
        short_term,
        configured.len(),
        |all, names| {
            if all {
                (
                    "error",
                    "All indexers are unavailable due to failures".to_string(),
                )
            } else {
                (
                    "warning",
                    format!("Indexers unavailable due to failures: {names}"),
                )
            }
        },
    );
    push_entry(
        &mut entries,
        "IndexerLongTermStatusCheck",
        long_term,
        configured.len(),
        |all, names| {
            if all {
                (
                    "error",
                    "All indexers are unavailable due to failures for more than 6 hours"
                        .to_string(),
                )
            } else {
                (
                    "warning",
                    format!("Indexers unavailable due to failures for more than 6 hours: {names}"),
                )
            }
        },
    );
    entries
}

fn push_entry(
    entries: &mut Vec<HealthEntry>,
    source: &str,
    names: Vec<String>,
    enabled_count: usize,
    describe: impl FnOnce(bool, String) -> (&'static str, String),
) {
    if names.is_empty() {
        return;
    }
    let all = names.len() == enabled_count;
    let (kind, message) = describe(all, names.join(", "));
    let id = entries.len() as i64 + 1;
    entries.push(HealthEntry {
        id,
        source: source.to_string(),
        kind: kind.to_string(),
        message,
        wiki_url: WIKI_URL.to_string(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer(id: i64, name: &str, enable: bool) -> Indexer {
        Indexer {
            id,
            version: 1,
            name: name.to_string(),
            implementation: "newznab".to_string(),
            protocol: "usenet".to_string(),
            base_url: "https://indexer.example/api".to_string(),
            api_key: "secret".to_string(),
            categories: Vec::new(),
            enable,
            priority: 25,
            app_profile_id: 1,
            tags: Vec::new(),
            added: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn blocked(indexer_id: i64, initial_failure: &str) -> IndexerStatus {
        IndexerStatus {
            id: indexer_id,
            indexer_id,
            initial_failure: Some(initial_failure.to_string()),
            most_recent_failure: Some(initial_failure.to_string()),
            escalation_level: 1,
            disabled_till: Some("2027-01-01T00:00:00Z".to_string()),
        }
    }

    fn now() -> OffsetDateTime {
        OffsetDateTime::parse(
            "2026-12-28T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .expect("timestamp")
    }

    #[test]
    fn no_warning_without_configured_or_blocked_indexers() {
        assert!(health_entries(&[], &[], now()).is_empty());
        assert!(health_entries(&[indexer(1, "One", true)], &[], now()).is_empty());
    }

    #[test]
    fn blocked_disabled_indexer_is_still_reported() {
        let disabled = indexer(1, "Disabled", false);
        let entries = health_entries(&[disabled], &[blocked(1, "2026-12-28T11:30:00Z")], now());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, "error");
        assert_eq!(
            entries[0].message,
            "All indexers are unavailable due to failures"
        );
    }

    #[test]
    fn warns_when_some_indexers_are_blocked() {
        let indexers = vec![indexer(1, "One", true), indexer(2, "Two", true)];
        let entries = health_entries(&indexers, &[blocked(1, "2026-12-28T11:30:00Z")], now());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 1);
        assert_eq!(entries[0].source, "IndexerStatusCheck");
        assert_eq!(entries[0].kind, "warning");
        assert_eq!(
            entries[0].message,
            "Indexers unavailable due to failures: One"
        );
    }

    #[test]
    fn errors_when_all_indexers_are_blocked() {
        let indexers = vec![indexer(1, "One", true)];
        let entries = health_entries(&indexers, &[blocked(1, "2026-12-28T11:30:00Z")], now());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, "error");
        assert_eq!(
            entries[0].message,
            "All indexers are unavailable due to failures"
        );
    }

    #[test]
    fn reports_long_term_failures_separately() {
        let indexers = vec![indexer(1, "One", true), indexer(2, "Two", true)];
        let entries = health_entries(
            &indexers,
            &[
                blocked(1, "2026-12-28T05:00:00Z"),
                blocked(2, "2026-12-28T11:30:00Z"),
            ],
            now(),
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].source, "IndexerStatusCheck");
        assert_eq!(entries[1].source, "IndexerLongTermStatusCheck");
        assert_eq!(entries[1].id, 2);
        assert_eq!(
            entries[1].message,
            "Indexers unavailable due to failures for more than 6 hours: One"
        );
    }

    #[test]
    fn long_term_failure_of_every_indexer_is_an_error() {
        let indexers = vec![indexer(1, "One", true)];
        let entries = health_entries(&indexers, &[blocked(1, "2026-12-28T05:00:00Z")], now());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, "error");
        assert_eq!(
            entries[0].message,
            "All indexers are unavailable due to failures for more than 6 hours"
        );
    }
}
