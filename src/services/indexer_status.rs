use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::ServiceError;
use crate::models::IndexerStatus;
use crate::repositories::{IndexerStatusRepository, RepositoryError};

/// Upstream Prowlarr EscalationBackOff.Periods in seconds, indexed by escalation level.
const ESCALATION_PERIODS_SECONDS: [i64; 10] =
    [0, 60, 300, 900, 1800, 3600, 10800, 21600, 43200, 86400];
const MAX_ESCALATION_LEVEL: i32 = ESCALATION_PERIODS_SECONDS.len() as i32 - 1;
/// Failures during the first 15 minutes after startup do not escalate past a 5 minute backoff.
const STARTUP_GRACE: Duration = Duration::from_secs(15 * 60);
const STARTUP_GRACE_MAX_LEVEL: usize = 2;

pub struct IndexerStatusService {
    repository: Arc<dyn IndexerStatusRepository>,
    started_at: OffsetDateTime,
    /// Serializes status read-modify-write cycles within this process.
    update_lock: tokio::sync::Mutex<()>,
}

struct FailureUpdate {
    minimum_backoff: Duration,
    escalate: bool,
    exact_retry_after: bool,
}

impl IndexerStatusService {
    pub fn new(repository: Arc<dyn IndexerStatusRepository>) -> Self {
        Self::with_started_at(repository, OffsetDateTime::now_utc())
    }

    pub fn with_started_at(
        repository: Arc<dyn IndexerStatusRepository>,
        started_at: OffsetDateTime,
    ) -> Self {
        Self {
            repository,
            started_at,
            update_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Status rows for every indexer currently blocked due to recent failures.
    pub async fn blocked(&self) -> Result<Vec<IndexerStatus>, ServiceError> {
        Ok(self.blocked_at(OffsetDateTime::now_utc()).await?)
    }

    pub async fn blocked_at(
        &self,
        now: OffsetDateTime,
    ) -> Result<Vec<IndexerStatus>, RepositoryError> {
        Ok(self
            .repository
            .list()
            .await?
            .into_iter()
            .filter(|status| is_disabled_at(status, now))
            .collect())
    }

    pub async fn blocked_map(
        &self,
        now: OffsetDateTime,
    ) -> Result<HashMap<i64, OffsetDateTime>, RepositoryError> {
        Ok(self
            .blocked_at(now)
            .await?
            .into_iter()
            .filter_map(|status| {
                parse_time(status.disabled_till.as_deref())
                    .map(|deadline| (status.indexer_id, deadline))
            })
            .collect())
    }

    pub async fn blocked_until(
        &self,
        indexer_id: i64,
        now: OffsetDateTime,
    ) -> Result<Option<OffsetDateTime>, RepositoryError> {
        let Some(status) = self.repository.get_by_indexer(indexer_id).await? else {
            return Ok(None);
        };
        if !is_disabled_at(&status, now) {
            return Ok(None);
        }
        Ok(parse_time(status.disabled_till.as_deref()))
    }

    pub async fn record_success(&self, indexer_id: i64) -> Result<(), RepositoryError> {
        if indexer_id <= 0 {
            return Ok(());
        }
        let _guard = self.update_lock.lock().await;
        let Some(mut status) = self.repository.get_by_indexer(indexer_id).await? else {
            return Ok(());
        };
        if status.escalation_level <= 0 {
            return Ok(());
        }
        status.escalation_level -= 1;
        status.disabled_till = None;
        self.repository.upsert(&status).await?;
        Ok(())
    }

    /// Record a failure, optionally raising the escalation level until the backoff covers
    /// minimum_backoff or blocking for exactly a server supplied Retry-After.
    pub async fn record_failure(
        &self,
        indexer_id: i64,
        minimum_backoff: Duration,
        exact_retry_after: bool,
    ) -> Result<(), RepositoryError> {
        self.update_failure(
            indexer_id,
            FailureUpdate {
                minimum_backoff,
                escalate: !exact_retry_after,
                exact_retry_after,
            },
        )
        .await
    }

    pub async fn record_failure_default(&self, indexer_id: i64) -> Result<(), RepositoryError> {
        self.record_failure(indexer_id, Duration::ZERO, false).await
    }

    /// A connection failure blocks the indexer without escalating the backoff level.
    pub async fn record_connection_failure(&self, indexer_id: i64) -> Result<(), RepositoryError> {
        self.update_failure(
            indexer_id,
            FailureUpdate {
                minimum_backoff: Duration::ZERO,
                escalate: false,
                exact_retry_after: false,
            },
        )
        .await
    }

    pub async fn delete_for_indexer(&self, indexer_id: i64) -> Result<(), RepositoryError> {
        self.repository.delete_by_indexer(indexer_id).await?;
        Ok(())
    }

    async fn update_failure(
        &self,
        indexer_id: i64,
        update: FailureUpdate,
    ) -> Result<(), RepositoryError> {
        if indexer_id <= 0 {
            return Ok(());
        }
        let _guard = self.update_lock.lock().await;
        let now = OffsetDateTime::now_utc();
        let mut status =
            self.repository
                .get_by_indexer(indexer_id)
                .await?
                .unwrap_or(IndexerStatus {
                    id: 0,
                    indexer_id,
                    initial_failure: None,
                    most_recent_failure: None,
                    escalation_level: 0,
                    disabled_till: None,
                });
        apply_failure(&mut status, self.started_at, now, update);
        self.repository.upsert(&status).await?;
        Ok(())
    }
}

fn apply_failure(
    status: &mut IndexerStatus,
    started_at: OffsetDateTime,
    now: OffsetDateTime,
    update: FailureUpdate,
) {
    status.most_recent_failure = Some(format_time(now));
    let previous_deadline =
        parse_time(status.disabled_till.as_deref()).filter(|deadline| *deadline > now);
    let mut escalate = update.escalate;

    if status.escalation_level == 0 {
        status.initial_failure = Some(format_time(now));
        status.escalation_level = 1;
        escalate = false;
    }

    let in_startup_grace = started_at + STARTUP_GRACE > now;
    let in_grace_period =
        parse_time(status.initial_failure.as_deref()).is_some_and(|initial| initial > now);

    if escalate && !in_grace_period && !in_startup_grace {
        status.escalation_level = (status.escalation_level + 1).min(MAX_ESCALATION_LEVEL);
    }

    if !update.minimum_backoff.is_zero() && !update.exact_retry_after {
        while status.escalation_level < MAX_ESCALATION_LEVEL
            && calculate_backoff_seconds(status) < update.minimum_backoff.as_secs()
        {
            status.escalation_level += 1;
        }
    }

    if update.exact_retry_after {
        status.disabled_till = Some(format_time(now + update.minimum_backoff));
    } else if !in_grace_period || !update.minimum_backoff.is_zero() {
        status.disabled_till = Some(format_time(
            now + Duration::from_secs(calculate_backoff_seconds(status)),
        ));
    }

    if in_startup_grace
        && update.minimum_backoff.is_zero()
        && let Some(disabled_till) = status.disabled_till.clone()
        && let Some(disabled_at) = parse_time(Some(&disabled_till))
    {
        let maximum =
            now + Duration::from_secs(ESCALATION_PERIODS_SECONDS[STARTUP_GRACE_MAX_LEVEL] as u64);
        if maximum < disabled_at {
            status.disabled_till = Some(format_time(maximum));
        }
    }

    // A concurrent failure may already have recorded a later upstream retry deadline; never
    // shorten it with a shorter heuristic backoff.
    if let Some(previous) = previous_deadline {
        let current = parse_time(status.disabled_till.as_deref());
        if current.is_none_or(|current| current < previous) {
            status.disabled_till = Some(format_time(previous));
        }
    }
}

fn is_disabled_at(status: &IndexerStatus, now: OffsetDateTime) -> bool {
    parse_time(status.disabled_till.as_deref()).is_some_and(|disabled| disabled > now)
}

fn calculate_backoff_seconds(status: &IndexerStatus) -> u64 {
    let level = status.escalation_level.clamp(0, MAX_ESCALATION_LEVEL) as usize;
    ESCALATION_PERIODS_SECONDS[level] as u64
}

/// Whole seconds until the deadline, rounded up and never negative, for Retry-After headers.
pub fn retry_after_seconds(deadline: OffsetDateTime, now: OffsetDateTime) -> u64 {
    let remaining = deadline - now;
    let seconds = remaining.whole_seconds();
    if seconds <= 0 {
        if remaining.subsec_nanoseconds() > 0 {
            1
        } else {
            0
        }
    } else {
        u64::try_from(seconds)
            .unwrap_or(0)
            .saturating_add(u64::from(remaining.subsec_nanoseconds() > 0))
    }
}

pub fn disabled_message(deadline: OffsetDateTime) -> String {
    format!(
        "Indexer is disabled till {} due to recent failures.",
        format_time(deadline)
    )
}

pub(crate) fn parse_time(value: Option<&str>) -> Option<OffsetDateTime> {
    let value = value?.trim();
    OffsetDateTime::parse(value, &Rfc3339).ok()
}

fn format_time(value: OffsetDateTime) -> String {
    value.format(&Rfc3339).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repositories::IndexerRepository;

    fn epoch() -> OffsetDateTime {
        OffsetDateTime::parse("2026-12-28T12:00:00Z", &Rfc3339).expect("timestamp")
    }

    fn status(escalation_level: i32, initial_failure: &str) -> IndexerStatus {
        IndexerStatus {
            id: 1,
            indexer_id: 1,
            initial_failure: Some(initial_failure.to_string()),
            most_recent_failure: None,
            escalation_level,
            disabled_till: None,
        }
    }

    fn failure(
        minimum_backoff: Duration,
        escalate: bool,
        exact_retry_after: bool,
    ) -> FailureUpdate {
        FailureUpdate {
            minimum_backoff,
            escalate,
            exact_retry_after,
        }
    }

    #[test]
    fn first_failure_starts_one_minute_backoff() {
        let now = epoch();
        let mut value = status(0, "");
        value.initial_failure = None;

        apply_failure(
            &mut value,
            now - Duration::from_secs(3600),
            now,
            failure(Duration::ZERO, true, false),
        );

        assert_eq!(value.escalation_level, 1);
        assert_eq!(parse_time(value.initial_failure.as_deref()), Some(now));
        assert_eq!(parse_time(value.most_recent_failure.as_deref()), Some(now));
        assert_eq!(
            parse_time(value.disabled_till.as_deref()),
            Some(now + Duration::from_secs(60))
        );
    }

    #[test]
    fn exact_retry_after_does_not_escalate() {
        let now = epoch();
        let mut value = status(1, "2026-12-28T11:30:00Z");

        for _ in 0..3 {
            apply_failure(
                &mut value,
                now - Duration::from_secs(3600),
                now,
                failure(Duration::from_secs(632), false, true),
            );
        }

        assert_eq!(value.escalation_level, 1);
        assert_eq!(
            parse_time(value.disabled_till.as_deref()),
            Some(now + Duration::from_secs(632))
        );
    }

    #[test]
    fn minimum_backoff_escalates_to_three_hours() {
        let now = epoch();
        let mut value = status(1, "2026-12-28T11:30:00Z");

        for _ in 0..2 {
            apply_failure(
                &mut value,
                now - Duration::from_secs(3600),
                now,
                failure(Duration::from_secs(3600), true, false),
            );
        }

        assert_eq!(value.escalation_level, 6);
        assert_eq!(
            parse_time(value.disabled_till.as_deref()),
            Some(now + Duration::from_secs(3 * 3600))
        );
    }

    #[test]
    fn startup_grace_caps_backoff_at_five_minutes() {
        let now = epoch();
        let mut value = status(3, "2026-12-28T11:54:00Z");

        apply_failure(
            &mut value,
            now - Duration::from_secs(12 * 60),
            now,
            failure(Duration::ZERO, true, false),
        );

        assert_eq!(value.escalation_level, 3);
        assert_eq!(
            parse_time(value.disabled_till.as_deref()),
            Some(now + Duration::from_secs(300))
        );
    }

    #[tokio::test]
    async fn concurrent_failures_do_not_lose_an_escalation_step() {
        let pool = crate::db::connect_memory()
            .await
            .expect("in-memory database");
        let indexers = crate::repositories::sqlite::SqliteIndexerRepository::new(pool.clone());
        let created = indexers
            .create(
                crate::repositories::IndexerFields {
                    name: "Concurrent".to_string(),
                    implementation: "newznab".to_string(),
                    protocol: "usenet".to_string(),
                    base_url: "https://indexer.example/api".to_string(),
                    api_key: "secret".to_string(),
                    categories: Vec::new(),
                    enable: true,
                    priority: 25,
                    app_profile_id: 1,
                    tags: Vec::new(),
                },
                "2026-12-28T11:00:00Z".to_string(),
                "2026-12-28T11:00:00Z".to_string(),
                "2026-12-28T11:00:00Z".to_string(),
            )
            .await
            .expect("seed indexer");
        let repository =
            Arc::new(crate::repositories::sqlite::SqliteIndexerStatusRepository::new(pool));
        let started_at = epoch() - Duration::from_secs(3600);
        let service = IndexerStatusService::with_started_at(repository.clone(), started_at);
        let now = OffsetDateTime::now_utc();
        let mut seeded = status(2, &format_time(now - Duration::from_secs(1800)));
        seeded.indexer_id = created.id;
        repository.upsert(&seeded).await.expect("seed status");

        let (first, second) = tokio::join!(
            service.record_failure(created.id, Duration::ZERO, false),
            service.record_failure(created.id, Duration::ZERO, false)
        );
        first.expect("first failure");
        second.expect("second failure");

        let stored = repository
            .get_by_indexer(created.id)
            .await
            .expect("load status")
            .expect("status row");
        assert_eq!(stored.escalation_level, 4);
    }

    #[test]
    fn later_failure_does_not_shorten_an_active_deadline() {
        let now = epoch();
        let mut value = status(1, "2026-12-28T11:30:00Z");
        value.disabled_till = Some("2026-12-28T12:10:32Z".to_string());

        // This failure's own backoff would be 300s; the already-recorded 632s deadline wins.
        apply_failure(
            &mut value,
            now - Duration::from_secs(3600),
            now,
            failure(Duration::ZERO, true, false),
        );

        assert_eq!(
            parse_time(value.disabled_till.as_deref()),
            Some(now + Duration::from_secs(632))
        );
    }

    #[test]
    fn exact_retry_after_zero_records_an_elapsed_deadline() {
        let now = epoch();
        let mut value = status(1, "2026-12-28T11:30:00Z");

        apply_failure(
            &mut value,
            now - Duration::from_secs(3600),
            now,
            failure(Duration::ZERO, false, true),
        );

        // The recorded deadline is now (already elapsed), so the indexer is not blocked.
        assert_eq!(parse_time(value.disabled_till.as_deref()), Some(now));
        assert!(!is_disabled_at(&value, now));
    }

    #[test]
    fn intermittent_success_preserves_escalation_history() {
        let now = epoch();
        let mut value = status(
            3,
            &(now - Duration::from_secs(20)).format(&Rfc3339).unwrap(),
        );

        apply_failure(
            &mut value,
            now - Duration::from_secs(3600),
            now,
            failure(Duration::ZERO, true, false),
        );

        assert_eq!(value.escalation_level, 4);
        assert_eq!(
            parse_time(value.disabled_till.as_deref()),
            Some(now + Duration::from_secs(1800))
        );
    }
}
