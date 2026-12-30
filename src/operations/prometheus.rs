use std::fmt::Write;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use time::OffsetDateTime;

use super::metrics::{
    Counters, DURATION_BUCKETS_MS, LIFETIME_BUCKETS_MS, MetricsSnapshot, OperationalMetrics,
};
use super::status::{PersistentSnapshot, PersistentStatus, QueueSnapshot};
use crate::http::lifecycle::{StreamKind, StreamOutcome};
use crate::infra::postgres::{Database, PoolStats};
use crate::operations::maintenance::MaintenanceJobName;

pub type RenderFuture<'a> = Pin<Box<dyn Future<Output = Result<String, &'static str>> + Send + 'a>>;

pub trait MetricsRenderer: Send + Sync {
    fn render(&self) -> RenderFuture<'_>;
}

pub struct PrometheusExporter {
    metrics: Arc<OperationalMetrics>,
    persistent: Arc<dyn PersistentStatus>,
    database: Database,
    otp_ttl: Duration,
}

impl PrometheusExporter {
    pub fn with_persistent_status(
        metrics: Arc<OperationalMetrics>,
        persistent: Arc<dyn PersistentStatus>,
        database: Database,
        otp_ttl: Duration,
    ) -> Self {
        Self {
            metrics,
            persistent,
            database,
            otp_ttl,
        }
    }
}

impl MetricsRenderer for PrometheusExporter {
    fn render(&self) -> RenderFuture<'_> {
        Box::pin(async move {
            // Leave time for local counters even if a saturated database
            // cannot answer within the Prometheus scrape timeout.
            let persistent =
                tokio::time::timeout(Duration::from_secs(3), self.persistent.snapshot())
                    .await
                    .ok()
                    .and_then(Result::ok);
            let mut output = render_snapshot(
                &self.metrics.snapshot(),
                resident_memory_bytes(),
                persistent.is_some(),
            );
            render_pool(&mut output, self.database.pool_stats());
            if let Some(snapshot) = persistent {
                render_persistent(
                    &mut output,
                    &snapshot,
                    self.otp_ttl,
                    OffsetDateTime::now_utc(),
                );
            }
            Ok(output)
        })
    }
}

pub fn render_snapshot(
    snapshot: &MetricsSnapshot,
    rss: Option<u64>,
    collection_succeeded: bool,
) -> String {
    let mut output = String::new();
    gauge(
        &mut output,
        "histae_metrics_collection_success",
        "Whether persistent operational state was collected for this scrape.",
        f64::from(collection_succeeded),
        "",
    );
    gauge(
        &mut output,
        "histae_runtime_info",
        "Runtime identity for this API process.",
        1.0,
        "runtime=\"rust\"",
    );
    gauge(
        &mut output,
        "histae_process_start_time_seconds",
        "Unix timestamp when this API process started.",
        timestamp(snapshot.started_at),
        "",
    );
    gauge(
        &mut output,
        "histae_process_uptime_seconds",
        "API process uptime.",
        snapshot.uptime.as_secs_f64(),
        "",
    );
    if let Some(value) = rss {
        gauge(
            &mut output,
            "histae_process_resident_memory_bytes",
            "Resident memory used by the API process.",
            value as f64,
            "",
        );
    }
    for (name, help, value) in [
        (
            "histae_discovery_pages_total",
            "Successful feed pages.",
            snapshot.discovery.pages,
        ),
        (
            "histae_discovery_profiles_total",
            "Profiles returned in successful feed pages.",
            snapshot.discovery.profiles,
        ),
        (
            "histae_discovery_initial_pages_total",
            "Successful first feed pages.",
            snapshot.discovery.initial_pages,
        ),
        (
            "histae_discovery_empty_initial_pages_total",
            "Successful first feed pages without profiles.",
            snapshot.discovery.empty_initial_pages,
        ),
    ] {
        counter(&mut output, name, help, value, "");
    }
    use crate::notifications::sse;
    use std::sync::atomic::Ordering::Relaxed;
    gauge(
        &mut output,
        "histae_realtime_relay_up",
        "Current subscription generation is live.",
        sse::RELAY_UP.load(Relaxed) as f64,
        "",
    );
    gauge(
        &mut output,
        "histae_sse_active",
        "Admitted HTTP streams.",
        sse::ACTIVE.load(Relaxed) as f64,
        "",
    );
    for (name, metric) in [
        ("histae_realtime_published_total", &sse::PUBLISHED),
        (
            "histae_realtime_publication_errors_total",
            &sse::PUBLICATION_ERRORS,
        ),
        (
            "histae_realtime_reconnect_errors_total",
            &sse::RECONNECT_ERRORS,
        ),
        ("histae_realtime_interruptions_total", &sse::INTERRUPTIONS),
        ("histae_realtime_reconnects_total", &sse::RECONNECTS),
        ("histae_realtime_invalid_total", &sse::INVALID),
        (
            "histae_realtime_overflow_total",
            &crate::infra::redis::SUBSCRIBER_OVERFLOW,
        ),
        ("histae_sse_lagged_total", &sse::LAGGED),
        ("histae_sse_rejected_total", &sse::REJECTED),
    ] {
        counter(
            &mut output,
            name,
            "Process-local realtime counter.",
            metric.load(Relaxed),
            "",
        );
    }
    for (allowed, count) in &snapshot.streams.preflights {
        counter(
            &mut output,
            "histae_cors_preflights_total",
            "CORS preflights by origin decision.",
            *count,
            if *allowed {
                r#"origin="allowed""#
            } else {
                r#"origin="denied""#
            },
        );
    }
    let label = |kind: &StreamKind| match kind {
        StreamKind::Sse => "sse",
        StreamKind::Download => "download",
    };
    for (kind, values) in &snapshot.streams.openings {
        histogram(
            &mut output,
            "histae_stream_open_duration_seconds",
            "Time until streaming response headers.",
            (&values.buckets, &DURATION_BUCKETS_MS),
            values.total_duration_ms / 1000.,
            values.calls,
            &format!(r#"kind="{}""#, label(kind)),
        );
    }
    // Give increase() a baseline before the first failed download. Keep
    // unobserved streams out of the in-memory activity counters.
    let lifetimes = &snapshot.streams.lifetimes;
    let zero = Counters::default();
    let baseline = [
        (StreamKind::Download, StreamOutcome::Error),
        (StreamKind::Download, StreamOutcome::Timeout),
    ];
    let missing = baseline
        .iter()
        .filter(|key| !lifetimes.contains_key(*key))
        .map(|key| (key, &zero));
    for ((kind, outcome), values) in lifetimes.iter().chain(missing) {
        let outcome = match outcome {
            StreamOutcome::Completed => "completed",
            StreamOutcome::Error => "error",
            StreamOutcome::Timeout => "timeout",
            StreamOutcome::Cancelled => "cancelled",
        };
        histogram(
            &mut output,
            "histae_stream_lifetime_seconds",
            "Server body lifetime after headers by final outcome.",
            (&values.buckets, &LIFETIME_BUCKETS_MS),
            values.total_duration_ms / 1000.,
            values.calls,
            &format!(r#"kind="{}",outcome="{}""#, label(kind), outcome),
        );
    }
    for route in &snapshot.http {
        let labels = format!(
            "method=\"{}\",route=\"{}\"",
            escape(&route.method),
            escape(&route.route)
        );
        counter(
            &mut output,
            "histae_http_requests_total",
            "HTTP requests by normalized route and method.",
            route.requests,
            &labels,
        );
        counter(
            &mut output,
            "histae_http_errors_total",
            "HTTP responses with status 4xx or 5xx.",
            route.errors,
            &labels,
        );
        for (status, value) in [
            ("401", route.status_401),
            ("403", route.status_403),
            ("429", route.status_429),
            ("5xx", route.status_5xx),
        ] {
            counter(
                &mut output,
                "histae_http_responses_total",
                "Security-relevant and server-error HTTP responses.",
                value,
                &format!("{labels},status=\"{status}\""),
            );
        }
        histogram(
            &mut output,
            "histae_http_request_duration_seconds",
            "Ordinary HTTP response duration excluding streams.",
            (&route.buckets, &DURATION_BUCKETS_MS),
            route.total_duration_ms / 1_000.0,
            route.latency_samples,
            &labels,
        );
    }
    for (name, values) in &snapshot.dependencies {
        let labels = format!("dependency=\"{}\"", escape(name));
        gauge(
            &mut output,
            "histae_dependency_enabled",
            "Whether the dependency is configured for this process.",
            f64::from(snapshot.dependency_config.enabled(name)),
            &labels,
        );
        // Wall-clock timestamps can coincide or go backwards.
        let up = values.last_outcome == Some(true);
        gauge(
            &mut output,
            "histae_dependency_up",
            "Whether the last observed dependency operation succeeded.",
            f64::from(up),
            &labels,
        );
        counter(
            &mut output,
            "histae_dependency_calls_total",
            "Dependency calls by bounded dependency name.",
            values.calls,
            &labels,
        );
        counter(
            &mut output,
            "histae_dependency_errors_total",
            "Dependency call failures by bounded dependency name.",
            values.errors,
            &labels,
        );
        histogram(
            &mut output,
            "histae_dependency_call_duration_seconds",
            "Dependency call duration.",
            (&values.buckets, &DURATION_BUCKETS_MS),
            values.total_duration_ms / 1_000.0,
            values.calls,
            &labels,
        );
        gauge(
            &mut output,
            "histae_dependency_last_success_timestamp_seconds",
            "Unix timestamp of the last successful dependency operation.",
            values.last_success_at.map(timestamp).unwrap_or(0.0),
            &labels,
        );
        gauge(
            &mut output,
            "histae_dependency_last_error_timestamp_seconds",
            "Unix timestamp of the last failed dependency operation.",
            values.last_error_at.map(timestamp).unwrap_or(0.0),
            &labels,
        );
    }
    output
}

fn render_pool(out: &mut String, pool: PoolStats) {
    for (state, value) in [
        ("total", pool.total),
        ("idle", pool.idle),
        ("active", pool.total.saturating_sub(pool.idle)),
        ("waiting", pool.waiting),
    ] {
        gauge(
            out,
            "histae_postgres_pool_connections",
            "PostgreSQL pool connections by state.",
            f64::from(value),
            &format!("state=\"{state}\""),
        );
    }
    gauge(
        out,
        "histae_postgres_pool_max_connections",
        "Configured PostgreSQL application pool limit.",
        f64::from(pool.max),
        "",
    );
}

fn render_persistent(
    out: &mut String,
    snapshot: &PersistentSnapshot,
    otp_ttl: Duration,
    now: OffsetDateTime,
) {
    render_queue(out, "store_billing", &snapshot.store_billing.queue, now);
    gauge(
        out,
        "histae_store_billing_unacknowledged",
        "Google purchases awaiting acknowledgment.",
        snapshot.store_billing.unacknowledged as f64,
        "",
    );
    gauge(
        out,
        "histae_store_billing_stale",
        "Unexpired store subscriptions not verified for twelve hours.",
        snapshot.store_billing.stale as f64,
        "",
    );
    for (status, value) in [
        ("pending", snapshot.outbox.pending),
        ("processing", snapshot.outbox.processing),
        ("dead_letter", snapshot.outbox.dead_letter),
        ("discarded", snapshot.outbox.discarded),
    ] {
        gauge(
            out,
            "histae_outbox_events",
            "Current outbox events by status.",
            value as f64,
            &format!("status=\"{status}\""),
        );
    }
    gauge(
        out,
        "histae_outbox_oldest_pending_age_seconds",
        "Age of the oldest pending outbox event.",
        age(snapshot.outbox.oldest_pending_at, now),
        "",
    );
    render_queue(out, "notification_push", &snapshot.notification_push, now);
    for (state, value) in [
        ("pending", snapshot.otp.states.pending),
        ("accepted", snapshot.otp.states.accepted),
        ("sent", snapshot.otp.states.sent),
        ("failed", snapshot.otp.states.failed),
        ("unknown", snapshot.otp.states.unknown),
    ] {
        gauge(
            out,
            "histae_sweego_otp_deliveries",
            "Unexpired OTP deliveries by state.",
            f64::from(value),
            &format!("state=\"{state}\""),
        );
    }
    gauge(
        out,
        "histae_sweego_awaiting_callback",
        "Accepted OTP deliveries still awaiting a provider callback.",
        f64::from(snapshot.otp.awaiting_callback),
        "",
    );
    gauge(
        out,
        "histae_sweego_oldest_unresolved_age_seconds",
        "Age of the oldest unresolved OTP delivery.",
        snapshot.otp.oldest_unresolved_age_seconds.unwrap_or(0.0),
        "",
    );
    gauge(
        out,
        "histae_sweego_otp_ttl_seconds",
        "Configured OTP lifetime.",
        otp_ttl.as_secs_f64(),
        "",
    );
    gauge(
        out,
        "histae_sweego_webhook_enabled",
        "Whether authenticated Sweego callbacks are enabled.",
        f64::from(snapshot.webhook_enabled),
        "",
    );
    let safety = &snapshot.sms_safety;
    gauge(
        out,
        "histae_phone_blocklist_unavailable",
        "Whether the public-number policy has no fresh successful import while Sweego is enabled.",
        f64::from(safety.provider_enabled && !safety.phone_blocklist_ready),
        "",
    );
    gauge(
        out,
        "histae_phone_blocklist_source_errors",
        "Number of failed public-number source imports while Sweego is enabled.",
        if safety.provider_enabled {
            safety.phone_blocklist_source_errors as f64
        } else {
            0.0
        },
        "",
    );

    gauge(
        out,
        "histae_sweego_sending_suspended",
        "Whether SMS dispatch is suspended by configuration or an operator.",
        f64::from(safety.suspended),
        "",
    );
    gauge(
        out,
        "histae_sweego_traffic_spike",
        "Whether allowed SMS attempts exceed the absolute or relative spike threshold.",
        f64::from(safety.traffic_spike && safety.provider_enabled),
        "",
    );
    for (window, value) in [
        ("5m", safety.sends_last_5_minutes),
        ("1h", safety.sends_last_hour),
        ("24h", safety.sends_last_24_hours),
    ] {
        gauge(
            out,
            "histae_sweego_send_attempts",
            "Global reserved provider attempts in a rolling window; shared across instances.",
            value as f64,
            &format!("window=\"{window}\""),
        );
    }
    for (window, value) in [
        ("1h", safety.hourly_limit_per_phone),
        ("24h", safety.daily_limit_per_phone),
    ] {
        gauge(
            out,
            "histae_sweego_phone_limit",
            "Maximum provider attempts per phone in a rolling window.",
            f64::from(value),
            &format!("window=\"{window}\""),
        );
    }
    for (window, value) in [
        ("1h", safety.hourly_limit_global),
        ("24h", safety.daily_limit_global),
    ] {
        gauge(
            out,
            "histae_sweego_global_limit",
            "Maximum global provider attempts in a rolling window.",
            f64::from(value),
            &format!("window=\"{window}\""),
        );
    }
    for (outcome, value) in &snapshot.callbacks {
        counter(
            out,
            "histae_sweego_webhook_callbacks_total",
            "Sweego webhook callbacks by bounded outcome.",
            *value,
            &format!("outcome=\"{}\"", escape(outcome)),
        );
    }
    for job_name in MaintenanceJobName::ALL {
        let job = snapshot
            .maintenance
            .iter()
            .find(|entry| entry.job_name == job_name);
        let labels = format!("maintenance_job=\"{}\"", job_name.as_str());
        gauge(
            out,
            "histae_maintenance_missing",
            "Whether no persistent run exists for the maintenance job.",
            f64::from(job.is_none()),
            &labels,
        );
        let overdue = job.is_none_or(|entry| entry.overdue(now));
        gauge(
            out,
            "histae_maintenance_last_failed_items",
            "Items that failed in the latest maintenance pass.",
            job.map_or(0.0, |entry| entry.failed_count as f64),
            &labels,
        );
        gauge(
            out,
            "histae_maintenance_overdue",
            "Whether the maintenance job is overdue or stuck.",
            f64::from(overdue),
            &labels,
        );
        gauge(
            out,
            "histae_maintenance_work_remaining",
            "Whether the last maintenance pass left work to retry or resume.",
            f64::from(job.is_some_and(|entry| entry.work_remaining)),
            &labels,
        );
        for status in ["running", "succeeded", "failed", "skipped", "missing"] {
            let current = job.map_or("missing", |entry| entry.status.as_str());
            gauge(
                out,
                "histae_maintenance_last_run_status",
                "Last maintenance run status as a one-hot value.",
                f64::from(current == status),
                &format!("{labels},status=\"{status}\""),
            );
        }
        gauge(
            out,
            "histae_maintenance_last_duration_seconds",
            "Duration of the last maintenance pass.",
            job.and_then(|entry| entry.duration_ms)
                .map_or(0.0, |value| f64::from(value) / 1_000.0),
            &labels,
        );
        gauge(
            out,
            "histae_maintenance_last_processed",
            "Items processed by the last maintenance pass.",
            job.map_or(0.0, |entry| entry.processed_count as f64),
            &labels,
        );
        gauge(
            out,
            "histae_maintenance_last_batches",
            "Batches processed by the last maintenance pass.",
            job.map_or(0.0, |entry| f64::from(entry.batch_count)),
            &labels,
        );
        gauge(
            out,
            "histae_maintenance_last_success_timestamp_seconds",
            "Unix timestamp of the last successful maintenance pass.",
            job.and_then(|entry| entry.last_succeeded_at)
                .map_or(0.0, |value| {
                    crate::shared::datetime::unix_millis(value) as f64 / 1_000.0
                }),
            &labels,
        );
    }
}

fn render_queue(out: &mut String, name: &str, queue: &QueueSnapshot, now: OffsetDateTime) {
    for (status, value) in [
        ("pending", queue.pending),
        ("processing", queue.processing),
        ("completed", queue.completed),
        ("dead_letter", queue.dead_letter),
        ("discarded", queue.discarded),
    ] {
        gauge(
            out,
            "histae_outbox_queue_events",
            "Current outbox events in operational queues.",
            value as f64,
            &format!("queue=\"{name}\",status=\"{status}\""),
        );
    }
    gauge(
        out,
        "histae_outbox_queue_oldest_pending_age_seconds",
        "Age of the oldest pending event in an operational queue.",
        age(queue.oldest_pending_at, now),
        &format!("queue=\"{name}\""),
    );
}

fn age(value: Option<OffsetDateTime>, now: OffsetDateTime) -> f64 {
    value.map_or(0.0, |then| {
        crate::shared::datetime::signed_between(now, then)
            .whole_milliseconds()
            .max(0) as f64
            / 1_000.0
    })
}

fn histogram(
    out: &mut String,
    name: &str,
    help: &str,
    (buckets, bounds): (&[u64; 11], &[f64; 11]),
    sum: f64,
    count: u64,
    labels: &str,
) {
    describe(out, name, help, "histogram");
    let mut cumulative = 0_u64;
    for (n, bound) in buckets.iter().zip(bounds.iter()) {
        cumulative = cumulative.saturating_add(*n);
        let le = if bound.is_infinite() {
            "+Inf".to_owned()
        } else {
            format_number(*bound / 1_000.0)
        };
        sample(
            out,
            &format!("{name}_bucket"),
            cumulative as f64,
            &format_labels(labels, &format!("le=\"{le}\"")),
        );
    }
    sample(out, &format!("{name}_sum"), sum, labels);
    sample(out, &format!("{name}_count"), count as f64, labels);
}
fn counter(out: &mut String, name: &str, help: &str, value: u64, labels: &str) {
    describe(out, name, help, "counter");
    sample(out, name, value as f64, labels);
}
fn gauge(out: &mut String, name: &str, help: &str, value: f64, labels: &str) {
    describe(out, name, help, "gauge");
    sample(out, name, value, labels);
}
fn describe(out: &mut String, name: &str, help: &str, kind: &str) {
    if out.contains(&format!("# HELP {name} ")) {
        return;
    }
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
}
fn sample(out: &mut String, name: &str, value: f64, labels: &str) {
    let labels = if labels.is_empty() {
        String::new()
    } else {
        format!("{{{labels}}}")
    };
    let _ = writeln!(out, "{name}{labels} {}", format_number(value));
}
fn format_labels(left: &str, right: &str) -> String {
    if left.is_empty() {
        right.to_owned()
    } else {
        format!("{left},{right}")
    }
}
fn format_number(value: f64) -> String {
    if value.is_finite() {
        value.to_string()
    } else {
        "0".to_owned()
    }
}
fn timestamp(value: SystemTime) -> f64 {
    value
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}
fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('"', "\\\"")
}

#[cfg(target_os = "linux")]
pub(crate) fn resident_memory_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = status.lines().find_map(|line| {
        line.strip_prefix("VmRSS:")?
            .split_ascii_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    })?;
    kb.checked_mul(1_024)
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn resident_memory_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dependency_gauges_follow_configuration_even_before_the_first_call() {
        use crate::operations::metrics::DependencyConfiguration;

        for (redis, sweego) in [(true, false), (false, true)] {
            let metrics =
                OperationalMetrics::with_dependencies(DependencyConfiguration { redis, sweego });
            let output = render_snapshot(&metrics.snapshot(), None, true);
            for (name, enabled) in [
                ("postgres", true),
                ("object_storage", true),
                ("redis", redis),
                ("sweego", sweego),
            ] {
                for (suffix, value) in [
                    ("enabled", u8::from(enabled)),
                    ("up", 0),
                    ("calls_total", 0),
                ] {
                    let sample =
                        format!(r#"histae_dependency_{suffix}{{dependency="{name}"}} {value}"#);
                    assert!(output.lines().any(|line| line == sample), "{sample}");
                }
            }
        }
    }

    #[test]
    fn last_dependency_outcome_is_independent_of_wall_clock_order() {
        for success in [true, false] {
            let metrics = OperationalMetrics::new();
            for outcome in [!success, success] {
                metrics.record_dependency_with_error("postgres", outcome, Duration::ZERO, None);
            }
            for (first, last) in [(1, 2), (1, 1), (2, 1)] {
                let mut snapshot = metrics.snapshot();
                let (_, counters) = snapshot
                    .dependencies
                    .iter_mut()
                    .find(|(name, _)| *name == "postgres")
                    .unwrap();
                let (ok, error) = if success {
                    (last, first)
                } else {
                    (first, last)
                };
                counters.last_success_at = Some(UNIX_EPOCH + Duration::from_secs(ok));
                counters.last_error_at = Some(UNIX_EPOCH + Duration::from_secs(error));
                let output = render_snapshot(&snapshot, None, true);
                for (suffix, value) in [
                    ("up", u64::from(success)),
                    ("last_success_timestamp_seconds", ok),
                    ("last_error_timestamp_seconds", error),
                ] {
                    let sample =
                        format!(r#"histae_dependency_{suffix}{{dependency="postgres"}} {value}"#);
                    assert!(output.lines().any(|line| line == sample), "{sample}");
                }
            }
        }
    }

    #[test]
    fn download_failure_histograms_start_at_zero_and_are_emitted_once() {
        use crate::http::lifecycle::HttpObserver;

        let metrics = OperationalMetrics::new();
        for count in [0, 3] {
            let output = render_snapshot(&metrics.snapshot(), None, true);
            for (name, outcome) in [
                ("error", StreamOutcome::Error),
                ("timeout", StreamOutcome::Timeout),
            ] {
                let labels = format!(r#"kind="download",outcome="{name}""#);
                for (suffix, dimensions, expected) in [
                    ("count", "", count),
                    ("sum", "", count),
                    ("bucket", r#",le="0.5""#, 0),
                    ("bucket", r#",le="+Inf""#, count),
                ] {
                    let prefix =
                        format!("histae_stream_lifetime_seconds_{suffix}{{{labels}{dimensions}}} ");
                    let values = output
                        .lines()
                        .filter_map(|line| line.strip_prefix(&prefix))
                        .collect::<Vec<_>>();
                    assert_eq!(values, [expected.to_string()]);
                }
                if count == 0 {
                    for _ in 0..3 {
                        metrics.stream_finished(
                            StreamKind::Download,
                            outcome,
                            Duration::from_secs(1),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn keeps_business_contract_and_reports_rust_truthfully() {
        let metrics = OperationalMetrics::new();
        metrics.record_http("GET", "/api/users/me", 429, 25.0);
        metrics.record_dependency_with_error(
            "postgres",
            false,
            std::time::Duration::from_millis(6),
            None,
        );
        let output = render_snapshot(&metrics.snapshot(), Some(512), true);
        assert!(output.contains("histae_runtime_info{runtime=\"rust\"} 1"));
        assert!(output.contains(
            "histae_http_responses_total{method=\"GET\",route=\"/api/users/me\",status=\"429\"} 1"
        ));
        assert!(output.contains("le=\"0.025\""));
        assert!(!output.contains("heap_used"));
        assert!(!output.contains("event_loop_delay"));
    }
}
