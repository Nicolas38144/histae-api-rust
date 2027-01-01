use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use ipnet::IpNet;
use tokio::sync::Semaphore;
use uuid::{Uuid, Variant, Version};

use crate::config::{Environment, LimitPolicy, TrustProxy};
use crate::operations::logging::{self, SafeLogValue};

use super::ApiError;
use super::callbacks::{Callback, CallbackSlots};
use super::rate_limit::RateLimiter;

const MAX_ACTIVE_REQUESTS: usize = 256;
const MAX_ACTIVE_CALLBACKS_PER_STORE: usize = 6;
const MAX_ACTIVE_OTHER_CALLBACKS: usize = 12;
// The HTTP client allows 15 seconds for the entire request, including the network.
const MOBILE_WRITE_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone)]
pub struct LifecycleState {
    pub(super) environment: Environment,
    trust_proxy: TrustedProxies,
    limiter: RateLimiter,
    global_policy: LimitPolicy,
    store_webhook_policy: LimitPolicy,
    pub(super) observer: Arc<dyn HttpObserver>,
    requests: Arc<Semaphore>,
    callbacks: Arc<CallbackSlots>,
}

impl LifecycleState {
    pub fn new(
        environment: Environment,
        trust_proxy: &TrustProxy,
        limiter: RateLimiter,
        global_policy: LimitPolicy,
        observer: Arc<dyn HttpObserver>,
    ) -> Result<Self, TrustProxyError> {
        let trust_proxy = TrustedProxies::new(trust_proxy)?;
        if environment == Environment::Production && matches!(trust_proxy, TrustedProxies::All) {
            return Err(TrustProxyError);
        }
        Ok(Self {
            environment,
            trust_proxy,
            limiter,
            store_webhook_policy: global_policy.clone(),
            global_policy,
            observer,
            // Fixed HTTP admission limit, well below Tokio MAX_PERMITS.
            requests: Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS)),
            callbacks: Arc::new(CallbackSlots::new(
                MAX_ACTIVE_CALLBACKS_PER_STORE,
                MAX_ACTIVE_OTHER_CALLBACKS,
            )),
        })
    }

    pub(super) fn set_store_webhook_policy(&mut self, policy: LimitPolicy) {
        self.store_webhook_policy = policy;
    }

    async fn enforce_rate_limit(
        &self,
        callback: Option<Callback>,
        client_ip: IpAddr,
    ) -> Result<(), ApiError> {
        let (name, policy, error_code) = match callback {
            Some(callback) => {
                let Some(name) = callback.store_quota() else {
                    // AdMob and Sweego enforce their own dedicated quotas.
                    return Ok(());
                };
                (
                    name,
                    &self.store_webhook_policy,
                    "billing_webhook_rate_limit_exceeded",
                )
            }
            None => ("global", &self.global_policy, "rate_limit_exceeded"),
        };
        self.limiter
            .enforce(name, &client_ip.to_string(), policy, error_code)
            .await
    }
}

#[derive(Clone, Debug)]
enum TrustedProxies {
    Disabled,
    All,
    Networks(Arc<[IpNet]>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrustProxyError;

impl TrustedProxies {
    fn new(config: &TrustProxy) -> Result<Self, TrustProxyError> {
        match config {
            TrustProxy::Disabled => Ok(Self::Disabled),
            TrustProxy::All => Ok(Self::All),
            TrustProxy::Networks(values) => values
                .iter()
                .map(|value| {
                    value
                        .parse::<IpNet>()
                        .ok()
                        .or_else(|| value.parse::<IpAddr>().ok().map(IpNet::from))
                        .filter(|net| net.prefix_len() != 0)
                        .ok_or(TrustProxyError)
                })
                .collect::<Result<Vec<_>, _>>()
                .map(|values| Self::Networks(values.into())),
        }
    }

    fn client_ip(&self, remote: IpAddr, headers: &HeaderMap) -> IpAddr {
        let remote = remote.to_canonical();
        if matches!(self, Self::Disabled) || !self.contains(remote) {
            return remote;
        }
        let Some(forwarded) = forwarded_addresses(headers) else {
            return remote;
        };
        match self {
            Self::All => forwarded.first().copied().unwrap_or(remote),
            Self::Networks(_) => {
                let mut client = remote;
                for address in forwarded.iter().rev() {
                    if !self.contains(client) {
                        break;
                    }
                    client = *address;
                }
                client
            }
            Self::Disabled => remote,
        }
    }

    fn contains(&self, address: IpAddr) -> bool {
        match self {
            Self::Disabled => false,
            Self::All => true,
            Self::Networks(networks) => networks.iter().any(|network| network.contains(&address)),
        }
    }
}

fn forwarded_addresses(headers: &HeaderMap) -> Option<Vec<IpAddr>> {
    let mut fields = headers.get_all("x-forwarded-for").iter();
    let value = fields.next()?.to_str().ok()?;
    // The ingress sends a single sanitized chain. Ambiguity falls back to the peer.
    if fields.next().is_some() || value.len() > 1024 {
        return None;
    }
    let mut addresses = Vec::new();
    for part in value.split(',') {
        if addresses.len() >= 16 {
            return None;
        }
        addresses.push(part.trim().parse::<IpAddr>().ok()?.to_canonical());
    }
    Some(addresses)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestId(pub String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientIp(pub IpAddr);

#[derive(Clone, Copy)]
pub(super) struct RoutedRequest;

#[derive(Clone, Debug)]
pub struct HttpObservation {
    method: &'static str,
    route: Option<MatchedPath>,
    pub status: StatusCode,
    pub request_id: String,
    pub duration_ms: f64,
    pub stream: Option<StreamKind>,
}

impl HttpObservation {
    pub fn method(&self) -> &'static str {
        self.method
    }

    pub fn route(&self) -> &str {
        self.route
            .as_ref()
            .map_or("<unmatched>", MatchedPath::as_str)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum StreamKind {
    Sse,
    Download,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum StreamOutcome {
    Completed,
    Cancelled,
    Timeout,
    Error,
}

pub trait HttpObserver: Send + Sync {
    fn record(&self, observation: HttpObservation);
    fn stream_finished(&self, _kind: StreamKind, _outcome: StreamOutcome, _duration: Duration) {}
    fn preflight(&self, _allowed: bool) {}
}

pub struct CompositeHttpObserver {
    observers: Vec<Arc<dyn HttpObserver>>,
}

impl CompositeHttpObserver {
    pub fn new(observers: Vec<Arc<dyn HttpObserver>>) -> Self {
        Self { observers }
    }
}

impl HttpObserver for CompositeHttpObserver {
    fn stream_finished(&self, kind: StreamKind, outcome: StreamOutcome, duration: Duration) {
        for observer in &self.observers {
            observer.stream_finished(kind, outcome, duration);
        }
    }
    fn preflight(&self, allowed: bool) {
        for observer in &self.observers {
            observer.preflight(allowed);
        }
    }
    fn record(&self, observation: HttpObservation) {
        for observer in &self.observers {
            observer.record(observation.clone());
        }
    }
}

#[derive(Default)]
pub struct SafeHttpObserver;

impl HttpObserver for SafeHttpObserver {
    fn record(&self, observation: HttpObservation) {
        if observation.status.as_u16() < 400 {
            return;
        }
        let duration = (observation.duration_ms * 10.0).round() / 10.0;
        let fields = [
            ("method", SafeLogValue::String(observation.method())),
            ("route", SafeLogValue::String(observation.route())),
            (
                "status",
                SafeLogValue::Integer(i64::from(observation.status.as_u16())),
            ),
            ("request_id", SafeLogValue::String(&observation.request_id)),
            ("duration_ms", SafeLogValue::Number(duration)),
        ];
        let line = logging::format_log_event("http_request_failed", &fields);
        if let Ok(line) = line {
            if observation.status.is_server_error() {
                tracing::error!(target: "histae", message = %line);
            } else {
                tracing::warn!(target: "histae", message = %line);
            }
        }
    }
}

pub async fn middleware(
    State(state): State<LifecycleState>,
    mut request: Request,
    next: Next,
) -> Response {
    let started_at = Instant::now();
    let Ok(request_id) = request_id(request.headers()) else {
        let mut response = ApiError::internal().into_response();
        apply_security_headers(response.headers_mut(), state.environment);
        return response;
    };
    let route = request
        .extensions()
        .get::<RoutedRequest>()
        .and_then(|_| request.extensions().get::<MatchedPath>().cloned());
    let method = normalized_method(request.method());
    let callback = route
        .as_ref()
        .and_then(|path| Callback::for_route(path.as_str()));
    let remote = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip());
    // In-process test requests have no peer. Never trust a forwarded header
    // based on an invented socket address.
    let client_ip = remote.map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |remote| {
        state.trust_proxy.client_ip(remote, request.headers())
    });
    request
        .extensions_mut()
        .insert(RequestId(request_id.clone()));
    request.extensions_mut().insert(ClientIp(client_ip));
    if let Some(callback) = callback {
        request.extensions_mut().insert(callback);
    }

    let admission = callback.map_or(state.requests.as_ref(), |callback| {
        state.callbacks.for_callback(callback)
    });
    let timeout_error = route
        .as_ref()
        .and_then(|path| mobile_write_timeout_error(request.method(), path.as_str()));
    let handle = async {
        match admission.try_acquire() {
            Err(_) => ApiError::busy("request_capacity_reached").into_response(),
            Ok(_slot) => match state.enforce_rate_limit(callback, client_ip).await {
                Ok(()) => next.run(request).await,
                Err(error) => error.into_response(),
            },
        }
    };
    let mut response = if let Some(error) = timeout_error {
        match started_at.checked_add(MOBILE_WRITE_TIMEOUT) {
            Some(deadline) => tokio::time::timeout_at(deadline.into(), handle)
                .await
                .unwrap_or_else(|_| error.into_response()),
            None => error.into_response(),
        }
    } else {
        handle.await
    };
    apply_security_headers(response.headers_mut(), state.environment);
    if response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value == "application/json")
    {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            const { HeaderValue::from_static("application/json; charset=utf-8") },
        );
    }
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response
            .headers_mut()
            .insert(const { HeaderName::from_static("x-request-id") }, value);
    }
    let status = response.status();
    observe_response(
        &mut response,
        PendingObservation {
            observer: Arc::clone(&state.observer),
            started_at,
            method,
            route,
            status,
            request_id,
        },
    );
    response
}

fn observe_response(response: &mut Response, pending: PendingObservation) {
    let kind = if pending.method == "HEAD" {
        None
    } else {
        stream_kind(response)
    };
    let observer = pending.observer.clone();
    pending.record(kind);
    if let Some(kind) = kind {
        let report = response
            .extensions_mut()
            .remove::<StreamReport>()
            .unwrap_or_default();
        report.start(observer, kind);
        let body = std::mem::replace(response.body_mut(), Body::empty());
        *response.body_mut() = Body::from_stream(ObservedBodyStream {
            inner: Box::pin(body.into_data_stream()),
            report,
        });
    }
}

fn mobile_write_timeout_error(method: &Method, route: &str) -> Option<ApiError> {
    let code = match (method, route) {
        (&Method::PUT, "/api/users/me/photo") => "photo_processing_unavailable",
        (
            &Method::POST,
            "/api/users/me/subscription/apple/verify"
            | "/api/users/me/subscription/google-play/verify",
        ) => "store_unavailable",
        _ => return None,
    };
    Some(ApiError::busy(code).with_retry_after(5))
}

fn stream_kind(response: &Response) -> Option<StreamKind> {
    let event_stream = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"))
        });
    let attachment = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("attachment"))
        });
    if event_stream {
        Some(StreamKind::Sse)
    } else {
        attachment.then_some(StreamKind::Download)
    }
}

struct PendingObservation {
    observer: Arc<dyn HttpObserver>,
    started_at: Instant,
    method: &'static str,
    route: Option<MatchedPath>,
    status: StatusCode,
    request_id: String,
}

fn normalized_method(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        Method::CONNECT => "CONNECT",
        Method::TRACE => "TRACE",
        _ => "OTHER",
    }
}

impl PendingObservation {
    fn record(self, stream: Option<StreamKind>) {
        self.observer.record(HttpObservation {
            stream,
            method: self.method,
            route: self.route,
            status: self.status,
            request_id: self.request_id,
            duration_ms: self.started_at.elapsed().as_secs_f64() * 1_000.0,
        });
    }
}

// The export watchdog can finish a transfer even if the socket stops polling.
// Exactly one terminal event wins, independently of the already emitted status.
#[derive(Clone, Default)]
pub(crate) struct StreamReport(Arc<Mutex<Option<PendingStream>>>);

struct PendingStream {
    observer: Arc<dyn HttpObserver>,
    kind: StreamKind,
    opened: Instant,
}

impl StreamReport {
    pub(crate) fn start(&self, observer: Arc<dyn HttpObserver>, kind: StreamKind) {
        if let Ok(mut state) = self.0.lock() {
            *state = Some(PendingStream {
                observer,
                kind,
                opened: Instant::now(),
            });
        }
    }

    pub(crate) fn finish(&self, outcome: StreamOutcome) {
        let pending = self.0.lock().ok().and_then(|mut state| state.take());
        if let Some(event) = pending {
            event
                .observer
                .stream_finished(event.kind, outcome, event.opened.elapsed());
        }
    }
}

struct ObservedBodyStream {
    inner: Pin<Box<BodyDataStream>>,
    report: StreamReport,
}

impl Stream for ObservedBodyStream {
    type Item = Result<Bytes, axum::Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let polled = self.inner.as_mut().poll_next(context);
        match &polled {
            Poll::Ready(None) => self.report.finish(StreamOutcome::Completed),
            Poll::Ready(Some(Err(_))) => self.report.finish(StreamOutcome::Error),
            _ => {}
        }
        polled
    }
}

impl Drop for ObservedBodyStream {
    fn drop(&mut self) {
        self.report.finish(StreamOutcome::Cancelled);
    }
}

pub fn apply_security_headers(headers: &mut HeaderMap, environment: Environment) {
    // Compile-time validation of the complete policy, including custom names.
    static VALUES: [(HeaderName, HeaderValue); 8] = [
        (
            HeaderName::from_static("cache-control"),
            HeaderValue::from_static("no-store"),
        ),
        (
            HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static("base-uri 'none'; frame-ancestors 'none'; object-src 'none'"),
        ),
        (
            HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
        ),
        (
            HeaderName::from_static("referrer-policy"),
            HeaderValue::from_static("no-referrer"),
        ),
        (
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        ),
        (
            HeaderName::from_static("x-dns-prefetch-control"),
            HeaderValue::from_static("off"),
        ),
        (
            HeaderName::from_static("x-frame-options"),
            HeaderValue::from_static("DENY"),
        ),
        (
            HeaderName::from_static("x-permitted-cross-domain-policies"),
            HeaderValue::from_static("none"),
        ),
    ];
    for (name, value) in &VALUES {
        headers.insert(name.clone(), value.clone());
    }
    if environment == Environment::Production {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            const { HeaderValue::from_static("max-age=31536000; includeSubDomains") },
        );
    }
}

fn request_id(headers: &HeaderMap) -> Result<String, crate::shared::id::IdUnavailable> {
    super::single_header(headers, "x-request-id")
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|value| {
            value.get_version() == Some(Version::Random) && value.get_variant() == Variant::RFC4122
        })
        .map_or_else(crate::shared::id::v4, Ok)
        .map(|value| value.hyphenated().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct CountingObserver(AtomicUsize);

    impl HttpObserver for CountingObserver {
        fn record(&self, _observation: HttpObservation) {}
        fn stream_finished(&self, _: StreamKind, outcome: StreamOutcome, _: Duration) {
            assert_eq!(outcome, StreamOutcome::Cancelled);
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn resolves_proxy_chains_from_the_socket_towards_the_client() {
        let networks = TrustedProxies::new(&TrustProxy::Networks(vec![
            "10.0.0.0/8".to_owned(),
            "192.168.0.0/16".to_owned(),
        ]))
        .expect("valid test networks");
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("x-forwarded-for"),
            HeaderValue::from_static("203.0.113.4, 192.168.1.20"),
        );
        assert_eq!(
            networks.client_ip("10.0.0.2".parse().expect("valid IP"), &headers),
            "203.0.113.4".parse::<IpAddr>().expect("valid IP")
        );
        assert_eq!(
            networks.client_ip("198.51.100.2".parse().expect("valid IP"), &headers),
            "198.51.100.2".parse::<IpAddr>().expect("valid IP")
        );
        headers.append("x-forwarded-for", HeaderValue::from_static("198.51.100.3"));
        let peer = "10.0.0.2".parse().unwrap();
        assert_eq!(networks.client_ip(peer, &headers), peer);
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_str(&["192.168.0.1"; 17].join(",")).unwrap(),
        );
        assert_eq!(networks.client_ip(peer, &headers), peer);
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.1, ::ffff:192.168.0.1"),
        );
        assert_eq!(
            networks.client_ip(peer, &headers),
            "203.0.113.1".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn accepts_only_rfc4122_uuid_v4_request_ids() {
        let mut headers = HeaderMap::new();
        let valid = Uuid::new_v4().to_string().to_ascii_uppercase();
        headers.insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_str(&valid).expect("generated request ID header"),
        );
        assert_eq!(
            request_id(&headers).expect("request identifier"),
            valid.to_ascii_lowercase()
        );
        headers.append("x-request-id", HeaderValue::from_str(&valid).unwrap());
        assert_ne!(request_id(&headers).unwrap(), valid.to_ascii_lowercase());
        let mut wrong_version = Uuid::new_v4().to_string();
        wrong_version.replace_range(14..15, "1");
        headers.insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_str(&wrong_version).expect("generated invalid request ID header"),
        );
        assert_ne!(
            request_id(&headers).expect("request identifier"),
            wrong_version
        );
    }

    #[test]
    fn records_a_stream_observation_when_the_client_drops_the_body() {
        let observer = Arc::new(CountingObserver::default());
        let report = StreamReport::default();
        report.start(observer.clone(), StreamKind::Sse);
        let stream = ObservedBodyStream {
            inner: Box::pin(Body::from("event: connected\n\n").into_data_stream()),
            report,
        };
        assert_eq!(observer.0.load(Ordering::Relaxed), 0);
        drop(stream);
        assert_eq!(observer.0.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn distinguishes_downloads_and_event_streams() {
        let event_stream = Response::builder()
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .body(Body::empty())
            .expect("event stream response");
        let attachment = Response::builder()
            .header(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"histae-data-export.json\"",
            )
            .body(Body::empty())
            .expect("attachment response");
        let ordinary = Response::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::empty())
            .expect("ordinary response");

        assert_eq!(stream_kind(&event_stream), Some(StreamKind::Sse));
        assert_eq!(stream_kind(&attachment), Some(StreamKind::Download));
        assert_eq!(stream_kind(&ordinary), None);
    }
    #[tokio::test]
    async fn stream_headers_are_counted_immediately_and_terminal_outcomes_once() {
        use crate::operations::{metrics::OperationalMetrics, prometheus::render_snapshot};
        let metrics = Arc::new(OperationalMetrics::new());
        let build = |body| {
            let mut response = Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(body)
                .unwrap();
            observe_response(
                &mut response,
                PendingObservation {
                    observer: metrics.clone(),
                    started_at: Instant::now(),
                    method: "GET",
                    route: None,
                    status: StatusCode::OK,
                    request_id: Uuid::new_v4().to_string(),
                },
            );
            response
        };
        let open = build(Body::from("data: test\n\n"));
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.http[0].requests, 1);
        assert_eq!(snapshot.http[0].latency_samples, 0);
        assert_eq!(snapshot.streams.openings[&StreamKind::Sse].calls, 1);
        assert!(snapshot.streams.lifetimes.is_empty());
        drop(open);
        let done = build(Body::from("event: end\n\n"));
        axum::body::to_bytes(done.into_body(), 1024).await.unwrap();
        let failed = build(Body::from_stream(futures_util::stream::iter([Err::<
            Bytes,
            _,
        >(
            std::io::Error::other("test"),
        )])));
        assert!(
            axum::body::to_bytes(failed.into_body(), 1024)
                .await
                .is_err()
        );
        let snapshot = metrics.snapshot();
        for outcome in [
            StreamOutcome::Cancelled,
            StreamOutcome::Completed,
            StreamOutcome::Error,
        ] {
            assert_eq!(
                snapshot.streams.lifetimes[&(StreamKind::Sse, outcome)].calls,
                1
            );
        }
        assert_eq!(snapshot.http[0].requests, 3);
        assert_eq!(snapshot.http[0].errors, 0);
        let text = render_snapshot(&snapshot, None, true);
        assert!(text.contains(r#"histae_stream_open_duration_seconds_count{kind="sse"} 3"#));
        assert!(
            text.contains(r#"histae_stream_lifetime_seconds_count{kind="sse",outcome="error"} 1"#)
        );
    }
}
