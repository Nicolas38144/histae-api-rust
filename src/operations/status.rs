use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::administration::metrics::{AdminOperationsProvider, MetricsFuture};
use crate::identity::mobile::otp::{OtpDeliverySnapshot, OtpRepository, OtpStore};
use crate::identity::mobile::sms_safety::{SmsSafetyService, SmsSafetySnapshot};
use crate::identity::mobile::sweego::SweegoWebhookMetrics;
use crate::infra::postgres::{Database, DatabaseError, PoolStats, map_sqlx_error};
use crate::operations::maintenance::{MaintenanceSnapshot, PgMaintenanceStatusRepository};
use crate::operations::metrics::{DURATION_BUCKETS_MS, MAX_FINITE_BUCKET_MS, OperationalMetrics};
use crate::operations::prometheus::resident_memory_bytes;
use crate::shared::datetime::wire_millis;

#[derive(Clone, Debug, Default)]
pub struct QueueSnapshot {
    pub pending: i64,
    pub processing: i64,
    pub completed: i64,
    pub dead_letter: i64,
    pub discarded: i64,
    pub oldest_pending_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Default)]
pub struct StoreBillingSnapshot {
    pub queue: QueueSnapshot,
    pub unacknowledged: i64,
    pub stale: i64,
}

#[derive(Clone, Debug)]
pub struct PersistentSnapshot {
    pub postgres_pool: PoolStats,
    pub outbox: QueueSnapshot,
    pub notification_push: QueueSnapshot,
    pub store_billing: StoreBillingSnapshot,
    pub otp: OtpDeliverySnapshot,
    pub sms_safety: SmsSafetySnapshot,
    pub webhook_enabled: bool,
    pub callbacks: BTreeMap<&'static str, u64>,
    pub maintenance: Vec<MaintenanceSnapshot>,
}

pub type StatusFuture<'a> =
    Pin<Box<dyn Future<Output = Result<PersistentSnapshot, DatabaseError>> + Send + 'a>>;

pub trait PersistentStatus: Send + Sync {
    fn snapshot(&self) -> StatusFuture<'_>;
}

pub struct PgOperationalStatus {
    database: Database,
    otp: OtpRepository,
    maintenance: PgMaintenanceStatusRepository,
    callbacks: Arc<SweegoWebhookMetrics>,
    webhook_enabled: bool,
    sms_safety: SmsSafetyService,
}

impl PgOperationalStatus {
    pub fn new(
        database: Database,
        callbacks: Arc<SweegoWebhookMetrics>,
        webhook_enabled: bool,
        sms_safety: SmsSafetyService,
    ) -> Self {
        Self {
            otp: OtpRepository::new(database.clone()),
            maintenance: PgMaintenanceStatusRepository::new(database.clone()),
            database,
            callbacks,
            webhook_enabled,
            sms_safety,
        }
    }
}

impl PersistentStatus for PgOperationalStatus {
    fn snapshot(&self) -> StatusFuture<'_> {
        Box::pin(async move {
            let rows = sqlx::query_as::<_, (String, String, i64, Option<OffsetDateTime>)>(
                "SELECT event_type, status, count(*)::bigint,
                  CASE WHEN status = 'pending' THEN min(available_at) END
                 FROM outbox_event GROUP BY event_type, status",
            )
            .fetch_all(self.database.pool())
            .await
            .map_err(map_sqlx_error)?;
            let mut all = QueueSnapshot::default();
            let mut push = QueueSnapshot::default();
            let mut stores = StoreBillingSnapshot::default();
            for (event_type, status, count, oldest_pending) in rows {
                accumulate_queue(&mut all, &status, count, oldest_pending)?;
                if event_type == "notification.push" {
                    accumulate_queue(&mut push, &status, count, oldest_pending)?;
                }
                if event_type.starts_with("billing.store.") {
                    accumulate_queue(&mut stores.queue, &status, count, oldest_pending)?;
                }
            }
            let (unacknowledged, stale): (i64, i64) = sqlx::query_as("SELECT count(*) FILTER(WHERE NOT acknowledged),count(*) FILTER(WHERE verified_at<clock_timestamp()-interval '12 hours' AND expires_at>clock_timestamp()) FROM billing_store_subscription WHERE user_id IS NOT NULL AND NOT superseded")
                .fetch_one(self.database.pool()).await.map_err(map_sqlx_error)?;
            stores.unacknowledged = unacknowledged;
            stores.stale = stale;
            Ok(PersistentSnapshot {
                postgres_pool: self.database.pool_stats(),
                outbox: all,
                notification_push: push,
                store_billing: stores,
                otp: self.otp.snapshot().await?,
                sms_safety: self.sms_safety.snapshot().await?,
                webhook_enabled: self.webhook_enabled,
                callbacks: self.callbacks.snapshot(),
                maintenance: self.maintenance.list().await?,
            })
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DependencyConfiguration {
    pub redis: bool,
    pub sweego: bool,
}

#[derive(Clone)]
pub struct OperationalStatusView {
    metrics: Arc<OperationalMetrics>,
    persistent: Arc<dyn PersistentStatus>,
    dependencies: DependencyConfiguration,
}

impl OperationalStatusView {
    pub fn new(
        metrics: Arc<OperationalMetrics>,
        persistent: Arc<dyn PersistentStatus>,
        dependencies: DependencyConfiguration,
    ) -> Self {
        Self {
            metrics,
            persistent,
            dependencies,
        }
    }

    async fn snapshot_impl(&self) -> Result<Value, DatabaseError> {
        let now = OffsetDateTime::now_utc();
        let metrics = self.metrics.snapshot();
        let persistent = self.persistent.snapshot().await?;

        let mut routes = metrics
            .http
            .iter()
            .map(|route| {
                json!({
                    "method": route.method,
                    "route": route.route,
                    "requests": route.requests,
                    "errors": route.errors,
                    "status_401": route.status_401,
                    "status_403": route.status_403,
                    "status_429": route.status_429,
                    "status_5xx": route.status_5xx,
                    "average_duration_ms": average(route.total_duration_ms, route.latency_samples),
                    "p95_duration_ms": percentile_upper_bound(&route.buckets, route.latency_samples),
                })
            })
            .collect::<Vec<_>>();
        routes.sort_by(|left, right| {
            right
                .get("requests")
                .and_then(Value::as_u64)
                .cmp(&left.get("requests").and_then(Value::as_u64))
                .then_with(|| {
                    left.get("route")
                        .and_then(Value::as_str)
                        .cmp(&right.get("route").and_then(Value::as_str))
                })
        });

        // This in-memory telemetry is monotonic. Clamp exhausted counters
        // instead of wrapping a saturated metric back to zero.
        let [requests, errors, unauthorized, forbidden, limited, failed] =
            metrics.http.iter().fold([0_u64; 6], |total, route| {
                let [requests, errors, unauthorized, forbidden, limited, failed] = total;
                [
                    requests.saturating_add(route.requests),
                    errors.saturating_add(route.errors),
                    unauthorized.saturating_add(route.status_401),
                    forbidden.saturating_add(route.status_403),
                    limited.saturating_add(route.status_429),
                    failed.saturating_add(route.status_5xx),
                ]
            });

        let dependencies = metrics
            .dependencies
            .iter()
            .map(|(name, counters)| {
                let enabled = match *name {
                    "redis" => self.dependencies.redis,
                    "sweego" => self.dependencies.sweego,
                    _ => true,
                };
                let status = if !enabled {
                    "disabled"
                } else {
                    match counters.last_outcome {
                        None => "unknown",
                        Some(true) => "ok",
                        Some(false) => "error",
                    }
                };
                (
                    (*name).to_owned(),
                    json!({
                        "enabled": enabled,
                        "status": status,
                        "calls": counters.calls,
                        "errors": counters.errors,
                        "average_duration_ms": average(counters.total_duration_ms, counters.calls),
                        "last_success_at": counters.last_success_at.map(system_time),
                        "last_error_at": counters.last_error_at.map(system_time),
                        "last_error_code": counters.last_error_code,
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>();

        let maintenance = ["matches", "photos", "privacy", "outbox"]
            .into_iter()
            .map(|name| maintenance_view(name, &persistent.maintenance, now))
            .collect::<Vec<_>>();

        Ok(json!({
            "collected_at": wire_millis(now),
            "since": system_time(metrics.started_at),
            "runtime": {
                "runtime": "rust",
                "uptime_seconds": metrics.uptime.as_secs(),
                "memory_rss_bytes": resident_memory_bytes().unwrap_or(0),
            },
            "http": {
                "requests": requests,
                "errors": errors,
                "status_401": unauthorized,
                "status_403": forbidden,
                "status_429": limited,
                "status_5xx": failed,
                "routes": routes,
            },
            "dependencies": dependencies,
            "postgres_pool": {
                "total": persistent.postgres_pool.total,
                "idle": persistent.postgres_pool.idle,
                "waiting": persistent.postgres_pool.waiting,
            },
            "outbox": {
                "pending": persistent.outbox.pending,
                "processing": persistent.outbox.processing,
                "dead_letter": persistent.outbox.dead_letter,
                "discarded": persistent.outbox.discarded,
                "oldest_pending_at": persistent.outbox.oldest_pending_at.map(wire_millis),
                "notification_push": queue_value(&persistent.notification_push),
            },
            "store_billing": {
                "queue": queue_value(&persistent.store_billing.queue),
                "unacknowledged": persistent.store_billing.unacknowledged,
                "stale": persistent.store_billing.stale,
            },
            "sms_delivery": {
                "states": {
                    "pending": persistent.otp.states.pending,
                    "accepted": persistent.otp.states.accepted,
                    "sent": persistent.otp.states.sent,
                    "failed": persistent.otp.states.failed,
                    "unknown": persistent.otp.states.unknown,
                },
                "awaiting_callback": persistent.otp.awaiting_callback,
                "oldest_unresolved_age_seconds": persistent.otp.oldest_unresolved_age_seconds,
                "average_acceptance_ms": persistent.otp.average_acceptance_ms,
                "average_sent_callback_ms": persistent.otp.average_sent_callback_ms,
                "average_failure_ms": persistent.otp.average_failure_ms,
                "retention": persistent.otp.retention,
                "handset_delivery": persistent.otp.handset_delivery,
                "webhook_enabled": persistent.webhook_enabled,
                "callbacks": persistent.callbacks,
            },
            "sms_safety": persistent.sms_safety,
            "maintenance": maintenance,
        }))
    }
}

impl AdminOperationsProvider for OperationalStatusView {
    fn snapshot(&self) -> MetricsFuture<'_, Value> {
        Box::pin(self.snapshot_impl())
    }
}

fn accumulate_queue(
    queue: &mut QueueSnapshot,
    status: &str,
    count: i64,
    oldest_pending: Option<OffsetDateTime>,
) -> Result<(), DatabaseError> {
    if count < 0 {
        return Err(DatabaseError::QueryFailed);
    }
    let counter = match status {
        "pending" => &mut queue.pending,
        "processing" => &mut queue.processing,
        "completed" => &mut queue.completed,
        "dead_letter" => &mut queue.dead_letter,
        "discarded" => &mut queue.discarded,
        _ => return Err(DatabaseError::QueryFailed),
    };
    *counter = counter
        .checked_add(count)
        .ok_or(DatabaseError::QueryFailed)?;
    if let ("pending", Some(at)) = (status, oldest_pending) {
        queue.oldest_pending_at = Some(
            queue
                .oldest_pending_at
                .map_or(at, |current| current.min(at)),
        );
    }
    Ok(())
}

fn queue_value(queue: &QueueSnapshot) -> Value {
    json!({
        "pending": queue.pending,
        "processing": queue.processing,
        "completed": queue.completed,
        "dead_letter": queue.dead_letter,
        "discarded": queue.discarded,
        "oldest_pending_at": queue.oldest_pending_at.map(wire_millis),
    })
}

fn maintenance_view(name: &str, snapshots: &[MaintenanceSnapshot], now: OffsetDateTime) -> Value {
    let snapshot = snapshots
        .iter()
        .find(|entry| entry.job_name.as_str() == name);
    let expected = match name {
        "privacy" => Duration::from_secs(86_400),
        "outbox" => Duration::from_secs(60),
        _ => Duration::from_secs(3_600),
    };
    let Some(snapshot) = snapshot else {
        return json!({
            "job_name": name,
            "status": null,
            "started_at": null,
            "finished_at": null,
            "last_succeeded_at": null,
            "duration_ms": null,
            "processed_count": 0,
            "batch_count": 0,
            "work_remaining": false,
            "last_error_code": null,
            "missing": true,
            "overdue": true,
        });
    };
    let reference = snapshot.finished_at.unwrap_or(snapshot.started_at);
    let elapsed = crate::shared::datetime::signed_between(now, reference)
        .whole_milliseconds()
        .max(0) as u128;
    let running_elapsed = crate::shared::datetime::signed_between(now, snapshot.started_at)
        .whole_milliseconds()
        .max(0) as u128;
    let overdue = (snapshot.status.as_str() == "running" && running_elapsed > expected.as_millis())
        || elapsed > expected.as_millis().saturating_mul(2);
    json!({
        "job_name": name,
        "status": snapshot.status.as_str(),
        "started_at": wire_millis(snapshot.started_at),
        "finished_at": snapshot.finished_at.map(wire_millis),
        "last_succeeded_at": snapshot.last_succeeded_at.map(wire_millis),
        "duration_ms": snapshot.duration_ms,
        "processed_count": snapshot.processed_count,
        "batch_count": snapshot.batch_count,
        "work_remaining": snapshot.work_remaining,
        "last_error_code": snapshot.last_error_code,
        "missing": false,
        "overdue": overdue,
    })
}

fn average(total: f64, count: u64) -> f64 {
    if count == 0 {
        0.0
    } else {
        ((total / count as f64) * 10.0).round() / 10.0
    }
}

fn percentile_upper_bound(buckets: &[u64; 11], total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let threshold = (total as f64 * 0.95).ceil() as u64;
    let mut cumulative = 0_u64;
    for (bound, count) in DURATION_BUCKETS_MS.into_iter().zip(buckets) {
        cumulative = cumulative.saturating_add(*count);
        if cumulative >= threshold {
            return if bound.is_finite() {
                bound
            } else {
                MAX_FINITE_BUCKET_MS
            };
        }
    }
    MAX_FINITE_BUCKET_MS
}

fn system_time(value: SystemTime) -> String {
    wire_millis(OffsetDateTime::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::mobile::otp::OtpDeliveryStates;

    #[derive(Clone)]
    struct FakePersistentStatus {
        snapshot: PersistentSnapshot,
    }

    impl PersistentStatus for FakePersistentStatus {
        fn snapshot(&self) -> StatusFuture<'_> {
            let snapshot = self.snapshot.clone();
            Box::pin(async move { Ok(snapshot) })
        }
    }

    #[test]
    fn invalid_queue_rows_and_overflow_are_not_reported_as_success() {
        let mut queue = empty_queue();
        accumulate_queue(&mut queue, "pending", i64::MAX, None).unwrap();
        for (status, count) in [("pending", 1), ("completed", -1), ("unknown", 0)] {
            assert_eq!(
                accumulate_queue(&mut queue, status, count, Some(OffsetDateTime::now_utc())),
                Err(DatabaseError::QueryFailed)
            );
        }
        assert_eq!(queue.pending, i64::MAX);
        assert!(queue.oldest_pending_at.is_none());
        assert_eq!(queue.completed, 0);
    }

    #[test]
    fn queue_totals_keep_the_oldest_pending_timestamp_only() {
        let mut queue = empty_queue();
        let now = OffsetDateTime::now_utc();
        let older = now - time::SignedDuration::minutes(1);
        for at in [now, older, now] {
            accumulate_queue(&mut queue, "pending", 2, Some(at)).unwrap();
        }
        for (status, count) in [
            ("processing", 1),
            ("completed", 2),
            ("dead_letter", 3),
            ("discarded", 4),
        ] {
            accumulate_queue(
                &mut queue,
                status,
                count,
                Some(older - time::SignedDuration::days(1)),
            )
            .unwrap();
        }
        assert_eq!(queue.oldest_pending_at, Some(older));
        assert_eq!(
            (
                queue.pending,
                queue.processing,
                queue.completed,
                queue.dead_letter,
                queue.discarded
            ),
            (6, 1, 2, 3, 4)
        );
    }

    fn empty_queue() -> QueueSnapshot {
        QueueSnapshot {
            pending: 0,
            processing: 0,
            completed: 0,
            dead_letter: 0,
            discarded: 0,
            oldest_pending_at: None,
        }
    }

    #[tokio::test]
    async fn admin_snapshot_preserves_operational_shape_without_node_metrics() {
        let metrics = Arc::new(OperationalMetrics::new());
        metrics.record_http("GET", "/api/admin/metrics", 403, 26.0);
        metrics.record_dependency_with_error(
            "redis",
            false,
            Duration::from_millis(7),
            Some("connection_refused"),
        );
        let persistent = Arc::new(FakePersistentStatus {
            snapshot: PersistentSnapshot {
                postgres_pool: PoolStats {
                    total: 4,
                    idle: 3,
                    waiting: 1,
                    max: 10,
                },
                outbox: empty_queue(),
                notification_push: empty_queue(),
                store_billing: StoreBillingSnapshot::default(),
                otp: OtpDeliverySnapshot {
                    states: OtpDeliveryStates {
                        pending: 0,
                        accepted: 0,
                        sent: 0,
                        failed: 0,
                        unknown: 0,
                    },
                    awaiting_callback: 0,
                    oldest_unresolved_age_seconds: None,
                    average_acceptance_ms: None,
                    average_sent_callback_ms: None,
                    average_failure_ms: None,
                    retention: "otp_expiry",
                    handset_delivery: "not_confirmed",
                },
                sms_safety: SmsSafetySnapshot::default(),
                webhook_enabled: false,
                callbacks: BTreeMap::new(),
                maintenance: Vec::new(),
            },
        });
        let view = OperationalStatusView::new(
            metrics,
            persistent,
            DependencyConfiguration {
                redis: false,
                sweego: false,
            },
        );

        let snapshot = view.snapshot().await.expect("snapshot");
        assert_eq!(snapshot["runtime"]["runtime"], "rust");
        assert!(snapshot["runtime"].get("heap_used_bytes").is_none());
        assert_eq!(snapshot["dependencies"]["redis"]["status"], "disabled");
        assert_eq!(
            snapshot["dependencies"]["redis"]["last_error_code"],
            "connection_refused"
        );
        assert!(snapshot["runtime"].get("event_loop_delay_p95_ms").is_none());
        assert_eq!(snapshot["http"]["requests"], 1);
        assert_eq!(snapshot["http"]["routes"][0]["p95_duration_ms"], 50.0);
        assert_eq!(snapshot["dependencies"]["redis"]["status"], "disabled");
        assert_eq!(snapshot["postgres_pool"]["waiting"], 1);
        assert_eq!(snapshot["maintenance"].as_array().map(Vec::len), Some(4));
        assert_eq!(snapshot["maintenance"][0]["missing"], true);
    }
}
