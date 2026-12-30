use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use crate::http::lifecycle::{HttpObservation, HttpObserver, StreamKind, StreamOutcome};

pub(super) const MAX_FINITE_BUCKET_MS: f64 = 5_000.0;
pub const DURATION_BUCKETS_MS: [f64; 11] = [
    5.0,
    10.0,
    25.0,
    50.0,
    100.0,
    250.0,
    500.0,
    1_000.0,
    2_500.0,
    MAX_FINITE_BUCKET_MS,
    f64::INFINITY,
];
pub(super) const LIFETIME_BUCKETS_MS: [f64; 11] = [
    100.,
    500.,
    1000.,
    5000.,
    15000.,
    30000.,
    60000.,
    300000.,
    900000.,
    3600000.,
    f64::INFINITY,
];

#[derive(Clone, Debug, Default)]
pub struct StreamMetrics {
    pub openings: BTreeMap<StreamKind, Counters>,
    pub lifetimes: BTreeMap<(StreamKind, StreamOutcome), Counters>,
    pub preflights: BTreeMap<bool, u64>,
}

pub const DEPENDENCIES: [&str; 4] = ["postgres", "redis", "object_storage", "sweego"];

#[derive(Clone, Debug, Default)]
pub struct Counters {
    pub calls: u64,
    pub errors: u64,
    pub total_duration_ms: f64,
    pub buckets: [u64; 11],
    pub last_success_at: Option<SystemTime>,
    pub last_error_at: Option<SystemTime>,
    pub last_error_code: Option<String>,
    pub last_outcome: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct HttpCounters {
    pub method: String,
    pub route: String,
    pub requests: u64,
    pub latency_samples: u64,
    pub errors: u64,
    pub status_401: u64,
    pub status_403: u64,
    pub status_429: u64,
    pub status_5xx: u64,
    pub total_duration_ms: f64,
    pub buckets: [u64; 11],
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DependencyConfiguration {
    pub redis: bool,
    pub sweego: bool,
}

impl DependencyConfiguration {
    pub(super) fn enabled(self, name: &str) -> bool {
        match name {
            "redis" => self.redis,
            "sweego" => self.sweego,
            _ => true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MetricsSnapshot {
    pub(super) dependency_config: DependencyConfiguration,
    pub started_at: SystemTime,
    pub uptime: Duration,
    pub http: Vec<HttpCounters>,
    pub streams: StreamMetrics,
    pub dependencies: Vec<(&'static str, Counters)>,
    pub discovery: DiscoveryCounters,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DiscoveryCounters {
    pub pages: u64,
    pub profiles: u64,
    pub initial_pages: u64,
    pub empty_initial_pages: u64,
}

struct State {
    streams: StreamMetrics,
    routes: BTreeMap<(String, String), HttpCounters>,
    dependencies: BTreeMap<&'static str, Counters>,
    discovery: DiscoveryCounters,
}

pub struct OperationalMetrics {
    dependency_config: DependencyConfiguration,
    started_at: SystemTime,
    started: Instant,
    state: Mutex<State>,
}

impl Default for OperationalMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl OperationalMetrics {
    pub fn new() -> Self {
        Self::with_dependencies(DependencyConfiguration::default())
    }

    pub(crate) fn with_dependencies(dependency_config: DependencyConfiguration) -> Self {
        Self {
            dependency_config,
            started_at: SystemTime::now(),
            started: Instant::now(),
            state: Mutex::new(State {
                streams: StreamMetrics::default(),
                routes: BTreeMap::new(),
                dependencies: DEPENDENCIES
                    .into_iter()
                    .map(|name| (name, Counters::default()))
                    .collect(),
                discovery: DiscoveryCounters::default(),
            }),
        }
    }

    pub fn record_discovery_page(&self, profiles: usize, first_page: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let counts = &mut state.discovery;
        counts.pages = counts.pages.saturating_add(1);
        counts.profiles = counts.profiles.saturating_add(profiles as u64);
        if first_page {
            counts.initial_pages = counts.initial_pages.saturating_add(1);
            counts.empty_initial_pages = counts
                .empty_initial_pages
                .saturating_add(u64::from(profiles == 0));
        }
    }

    #[cfg(test)]
    pub(super) fn record_http(&self, method: &str, route: &str, status: u16, duration_ms: f64) {
        self.record_response(method, route, status, duration_ms, None);
    }

    fn record_response(
        &self,
        method: &str,
        route: &str,
        status: u16,
        duration_ms: f64,
        stream: Option<StreamKind>,
    ) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        // Observations only carry registered route templates or the shared
        // fallback label, combined with a fixed set of method labels.
        let key = (method.to_owned(), route.to_owned());
        let counters = state.routes.entry(key).or_insert_with(|| HttpCounters {
            method: method.to_owned(),
            route: route.to_owned(),
            requests: 0,
            latency_samples: 0,
            errors: 0,
            status_401: 0,
            status_403: 0,
            status_429: 0,
            status_5xx: 0,
            total_duration_ms: 0.0,
            buckets: [0; 11],
        });
        counters.requests = counters.requests.saturating_add(1);
        counters.errors = counters.errors.saturating_add(u64::from(status >= 400));
        counters.status_401 = counters.status_401.saturating_add(u64::from(status == 401));
        counters.status_403 = counters.status_403.saturating_add(u64::from(status == 403));
        counters.status_429 = counters.status_429.saturating_add(u64::from(status == 429));
        counters.status_5xx = counters.status_5xx.saturating_add(u64::from(status >= 500));
        if let Some(kind) = stream {
            let opening = state.streams.openings.entry(kind).or_default();
            opening.calls = opening.calls.saturating_add(1);
            opening.total_duration_ms += duration_ms.max(0.0);
            record_bucket(&mut opening.buckets, duration_ms);
        } else {
            counters.latency_samples = counters.latency_samples.saturating_add(1);
            counters.total_duration_ms += duration_ms.max(0.0);
            record_bucket(&mut counters.buckets, duration_ms);
        }
    }

    pub fn record_dependency_with_error(
        &self,
        name: &'static str,
        succeeded: bool,
        duration: Duration,
        error_code: Option<&str>,
    ) {
        if !DEPENDENCIES.contains(&name) {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let Some(counters) = state.dependencies.get_mut(name) else {
            return;
        };
        counters.calls = counters.calls.saturating_add(1);
        let elapsed = duration.as_secs_f64() * 1_000.0;
        counters.total_duration_ms += elapsed;
        record_bucket(&mut counters.buckets, elapsed);
        if succeeded {
            counters.last_success_at = Some(SystemTime::now());
            counters.last_outcome = Some(true);
        } else {
            counters.errors = counters.errors.saturating_add(1);
            counters.last_error_at = Some(SystemTime::now());
            counters.last_error_code = Some(normalized_error_code(error_code));
            counters.last_outcome = Some(false);
        }
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        let Ok(state) = self.state.lock() else {
            return MetricsSnapshot {
                dependency_config: self.dependency_config,
                started_at: self.started_at,
                uptime: self.started.elapsed(),
                http: Vec::new(),
                streams: StreamMetrics::default(),
                dependencies: Vec::new(),
                discovery: DiscoveryCounters::default(),
            };
        };
        MetricsSnapshot {
            dependency_config: self.dependency_config,
            started_at: self.started_at,
            uptime: self.started.elapsed(),
            streams: state.streams.clone(),
            http: state.routes.values().cloned().collect(),
            dependencies: DEPENDENCIES
                .into_iter()
                .filter_map(|name| {
                    state
                        .dependencies
                        .get(name)
                        .cloned()
                        .map(|value| (name, value))
                })
                .collect(),
            discovery: state.discovery,
        }
    }
}

fn normalized_error_code(value: Option<&str>) -> String {
    let Some(value) = value else {
        return "operation_failed".to_owned();
    };
    let mut characters = value.chars();
    let valid = value.len() <= 64
        && characters
            .next()
            .is_some_and(|value| value.is_ascii_lowercase())
        && characters
            .all(|value| value.is_ascii_lowercase() || value.is_ascii_digit() || value == '_');
    if valid {
        value.to_owned()
    } else {
        "operation_failed".to_owned()
    }
}

impl HttpObserver for OperationalMetrics {
    fn record(&self, observation: HttpObservation) {
        self.record_response(
            observation.method(),
            observation.route(),
            observation.status.as_u16(),
            observation.duration_ms,
            observation.stream,
        );
    }

    fn stream_finished(&self, kind: StreamKind, outcome: StreamOutcome, duration: Duration) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let counter = state.streams.lifetimes.entry((kind, outcome)).or_default();
        let ms = duration.as_secs_f64() * 1000.;
        counter.calls = counter.calls.saturating_add(1);
        counter.total_duration_ms += ms;
        record_with_bounds(&mut counter.buckets, ms, LIFETIME_BUCKETS_MS);
    }

    fn preflight(&self, allowed: bool) {
        if let Ok(mut state) = self.state.lock() {
            let count = state.streams.preflights.entry(allowed).or_default();
            *count = count.saturating_add(1);
        }
    }
}

fn record_bucket(buckets: &mut [u64; 11], duration_ms: f64) {
    record_with_bounds(buckets, duration_ms, DURATION_BUCKETS_MS);
}
fn record_with_bounds(buckets: &mut [u64; 11], duration_ms: f64, bounds: [f64; 11]) {
    // The final +Inf bucket covers every duration, including overflow.
    let duration = duration_ms.max(0.0);
    for (count, bound) in buckets.iter_mut().zip(bounds) {
        if duration <= bound {
            *count = count.saturating_add(1);
            break;
        }
    }
}

/// Optional, instance-scoped instrumentation: no payloads, keys or SQL text.
#[derive(Clone, Default)]
pub struct DependencyMetrics(Option<std::sync::Arc<OperationalMetrics>>);
impl DependencyMetrics {
    pub fn new(metrics: std::sync::Arc<OperationalMetrics>) -> Self {
        Self(Some(metrics))
    }
    pub async fn observe<T, E>(
        &self,
        name: &'static str,
        error_code: &'static str,
        operation: impl std::future::Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        let started = Instant::now();
        let result = operation.await;
        if let Some(metrics) = &self.0 {
            metrics.record_dependency_with_error(
                name,
                result.is_ok(),
                started.elapsed(),
                result.as_ref().err().map(|_| error_code),
            );
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dependency_observation_preserves_results_and_isolates_instances() {
        let metrics = std::sync::Arc::new(OperationalMetrics::new());
        let other = OperationalMetrics::new();
        let observer = DependencyMetrics::new(metrics.clone());
        assert_eq!(
            observer
                .observe("redis", "redis_command_failed", async { Ok::<_, ()>(42) })
                .await,
            Ok(42)
        );
        assert_eq!(
            observer
                .observe("redis", "redis_command_failed", async { Err::<(), _>(7) })
                .await,
            Err(7)
        );
        let snapshot = metrics.snapshot();
        let (_, counters) = snapshot
            .dependencies
            .iter()
            .find(|(name, _)| *name == "redis")
            .expect("dependency");
        assert_eq!((counters.calls, counters.errors), (2, 1));
        assert_eq!(
            counters.last_error_code.as_deref(),
            Some("redis_command_failed")
        );
        assert!(
            other
                .snapshot()
                .dependencies
                .iter()
                .all(|(_, counters)| counters.calls == 0)
        );
    }

    #[test]
    fn retains_security_statuses_and_nest_histogram_buckets() {
        let metrics = OperationalMetrics::new();
        metrics.record_http("POST", "/api/auth", 401, 10.0);
        let route = metrics.snapshot().http.pop().expect("test route");
        assert_eq!((route.requests, route.errors, route.status_401), (1, 1, 1));
        assert_eq!(route.buckets[1], 1);
    }
}
