use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{collections::HashMap, convert::Infallible};

use axum::Router;
use axum::extract::Extension;
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use axum::routing::get;
use chrono::{SecondsFormat, Utc};
use futures_util::StreamExt as _;
use futures_util::stream::{self, BoxStream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{self, Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::http::ApiError;
use crate::http::router::HttpState;
use crate::identity::mobile::http::{MobileAuthState, OnboardedMobile};
use crate::identity::mobile::pg::MobileSessionRepository;
use crate::infra::postgres::DatabaseError;
use crate::infra::redis::{RedisError, RedisService, RedisSubscription};

pub const MOBILE_EVENTS_CHANNEL: &str = "histae:mobile-events:v1";
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);
const BROADCAST_CAPACITY: usize = 128;
const VALKEY_RELAY_CAPACITY: usize = 256;
const MAX_STREAMS_PER_INSTANCE: usize = 512;
const MAX_STREAMS_PER_USER: usize = 3;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum MobileEventType {
    #[serde(rename = "match.created")]
    MatchCreated,
    #[serde(rename = "match.updated")]
    MatchUpdated,
    #[serde(rename = "matches.invalidated")]
    MatchesInvalidated,
    #[serde(rename = "message.created")]
    MessageCreated,
    #[serde(rename = "message.read")]
    MessageRead,
    #[serde(rename = "subscription.updated")]
    SubscriptionUpdated,
}

impl MobileEventType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MatchCreated => "match.created",
            Self::MatchUpdated => "match.updated",
            Self::MatchesInvalidated => "matches.invalidated",
            Self::MessageCreated => "message.created",
            Self::MessageRead => "message.read",
            Self::SubscriptionUpdated => "subscription.updated",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MobileEvent {
    pub id: String,
    pub user_id: String,
    #[serde(rename = "type")]
    pub kind: MobileEventType,
    pub occurred_at: String,
    pub data: Map<String, Value>,
}

#[derive(Clone)]
pub struct RealtimeService {
    inner: Arc<RealtimeInner>,
}

struct RealtimeInner {
    shutdown: CancellationToken,
    redis: RedisService,
    events: broadcast::Sender<MobileEvent>,
    _subscription: Option<RedisSubscription>,
    relay: Option<JoinHandle<()>>,
}

impl Drop for RealtimeInner {
    fn drop(&mut self) {
        if let Some(relay) = self.relay.take() {
            relay.abort();
        }
    }
}

impl RealtimeService {
    pub async fn connect(redis: RedisService) -> Result<Self, RedisError> {
        let (events, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (subscription, relay) = if redis.enabled() {
            let (sender, mut receiver) = mpsc::channel(VALKEY_RELAY_CAPACITY);
            let subscription = redis
                .subscribe(MOBILE_EVENTS_CHANNEL.to_owned(), sender)
                .await?;
            let local = events.clone();
            let relay = tokio::spawn(async move {
                while let Some(message) = receiver.recv().await {
                    match parse_event(&message) {
                        Some(event) => {
                            let _ = local.send(event);
                        }
                        None => tracing::warn!(event_code = "realtime_event_invalid"),
                    }
                }
            });
            (Some(subscription), Some(relay))
        } else {
            (None, None)
        };
        Ok(Self {
            inner: Arc::new(RealtimeInner {
                shutdown: CancellationToken::new(),
                redis,
                events,
                _subscription: subscription,
                relay,
            }),
        })
    }

    pub async fn emit(
        &self,
        user_ids: &[Uuid],
        kind: MobileEventType,
        data: Map<String, Value>,
    ) -> Result<(), RedisError> {
        let occurred_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut recipients = user_ids.to_vec();
        recipients.sort_unstable();
        recipients.dedup();
        for user_id in recipients {
            let event = MobileEvent {
                id: Uuid::new_v4().hyphenated().to_string(),
                user_id: user_id.hyphenated().to_string(),
                kind,
                occurred_at: occurred_at.clone(),
                data: data.clone(),
            };
            if self.inner.redis.enabled() {
                let encoded =
                    serde_json::to_string(&event).map_err(|_| RedisError::CommandFailed)?;
                self.inner
                    .redis
                    .publish(MOBILE_EVENTS_CHANNEL, &encoded)
                    .await?;
            } else {
                let _ = self.inner.events.send(event);
            }
        }
        Ok(())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MobileEvent> {
        self.inner.events.subscribe()
    }

    /// Close HTTP streams before draining the server and closing its database pools.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }
}

fn parse_event(value: &str) -> Option<MobileEvent> {
    let event = serde_json::from_str::<MobileEvent>(value).ok()?;
    if event.id.is_empty() || event.user_id.is_empty() || event.occurred_at.is_empty() {
        return None;
    }
    Some(event)
}

pub type SessionActivityFuture<'a> =
    Pin<Box<dyn Future<Output = Result<bool, DatabaseError>> + Send + 'a>>;

pub trait SessionActivity: Send + Sync {
    fn is_active(&self, user_id: Uuid, session_id: Uuid) -> SessionActivityFuture<'_>;
}

impl SessionActivity for MobileSessionRepository {
    fn is_active(&self, user_id: Uuid, session_id: Uuid) -> SessionActivityFuture<'_> {
        Box::pin(MobileSessionRepository::is_active(
            self, user_id, session_id,
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SsePolicy {
    pub heartbeat_interval: Duration,
}

impl Default for SsePolicy {
    fn default() -> Self {
        Self {
            heartbeat_interval: HEARTBEAT_INTERVAL,
        }
    }
}

#[derive(Clone)]
pub struct SseHttpState {
    realtime: RealtimeService,
    sessions: Arc<dyn SessionActivity>,
    policy: SsePolicy,
    admission: Arc<StreamAdmission>,
}

struct StreamAdmission {
    total: Arc<Semaphore>,
    users: Mutex<HashMap<Uuid, usize>>,
}

impl StreamAdmission {
    fn acquire(self: &Arc<Self>, user: Uuid) -> Result<StreamPermit, ApiError> {
        let slot = Arc::clone(&self.total)
            .try_acquire_owned()
            .map_err(|_| ApiError::busy("event_stream_capacity_reached"))?;
        let mut users = self.users.lock().map_err(|_| ApiError::internal())?;
        let active = users.entry(user).or_default();
        if *active >= MAX_STREAMS_PER_USER {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "event_stream_limit_reached",
                "Too many event streams are open for this account.",
            )
            .with_retry_after(5));
        }
        *active += 1;
        Ok(StreamPermit {
            admission: Arc::clone(self),
            user,
            _slot: slot,
        })
    }
}

struct StreamPermit {
    admission: Arc<StreamAdmission>,
    user: Uuid,
    _slot: OwnedSemaphorePermit,
}

impl Drop for StreamPermit {
    fn drop(&mut self) {
        let Ok(mut users) = self.admission.users.lock() else {
            return;
        };
        if let std::collections::hash_map::Entry::Occupied(mut entry) = users.entry(self.user) {
            *entry.get_mut() -= 1;
            if *entry.get() == 0 {
                entry.remove();
            }
        }
    }
}

impl SseHttpState {
    pub fn new(realtime: RealtimeService, sessions: Arc<dyn SessionActivity>) -> Self {
        Self {
            realtime,
            sessions,
            policy: SsePolicy::default(),
            admission: Arc::new(StreamAdmission {
                total: Arc::new(Semaphore::new(MAX_STREAMS_PER_INSTANCE)),
                users: Mutex::default(),
            }),
        }
    }
}

pub fn routes(state: SseHttpState, auth: MobileAuthState) -> Router<HttpState> {
    Router::new()
        .route("/api/users/me/events", get(events))
        .layer(Extension(state))
        .layer(Extension(auth))
}

async fn events(
    OnboardedMobile(identity): OnboardedMobile,
    Extension(state): Extension<SseHttpState>,
) -> Result<Sse<BoxStream<'static, Result<Event, Infallible>>>, ApiError> {
    let permit = state.admission.acquire(identity.account.user_id)?;
    let stream = event_stream(
        state.realtime.subscribe(),
        state.sessions,
        identity.account.user_id,
        identity.session_id,
        identity.access_expires_at_seconds,
        state.policy,
        state.realtime.inner.shutdown.clone(),
    );
    Ok(Sse::new(
        stream
            .map(move |event| {
                let _permit = &permit;
                event
            })
            .boxed(),
    ))
}

struct StreamState {
    receiver: broadcast::Receiver<MobileEvent>,
    sessions: Arc<dyn SessionActivity>,
    user_id: Uuid,
    session_id: Uuid,
    expiry: Instant,
    heartbeat: time::Interval,
    session_check: time::Interval,
    connected: bool,
}

fn event_stream(
    receiver: broadcast::Receiver<MobileEvent>,
    sessions: Arc<dyn SessionActivity>,
    user_id: Uuid,
    session_id: Uuid,
    access_expires_at_seconds: u64,
    policy: SsePolicy,
    shutdown: CancellationToken,
) -> BoxStream<'static, Result<Event, Infallible>> {
    let until_expiry = Duration::from_secs(access_expires_at_seconds).saturating_sub(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default(),
    );
    let now = Instant::now();
    let mut heartbeat = time::interval(policy.heartbeat_interval);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.reset();
    let mut session_check = time::interval(policy.heartbeat_interval);
    session_check.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let state = StreamState {
        receiver,
        sessions,
        user_id,
        session_id,
        // Out-of-range signed expiry dates must close the stream, never panic.
        expiry: now.checked_add(until_expiry).unwrap_or(now),
        heartbeat,
        session_check,
        connected: false,
    };
    stream::unfold(state, |mut state| async move {
        if !state.connected {
            state.connected = true;
            return Some((Ok(server_event("connected")), state));
        }
        loop {
            tokio::select! {
                biased;
                _ = time::sleep_until(state.expiry) => return None,
                _ = state.session_check.tick() => {
                    let active = tokio::select! {
                        biased;
                        _ = time::sleep_until(state.expiry) => return None,
                        active = state.sessions.is_active(state.user_id, state.session_id) => active.unwrap_or(false),
                    };
                    if !active {
                        return None;
                    }
                }
                _ = state.heartbeat.tick() => {
                    return Some((Ok(server_event("heartbeat")), state));
                }
                received = state.receiver.recv() => {
                    match received {
                        Ok(event) if event.user_id == state.user_id.hyphenated().to_string() => {
                            return Some((Ok(mobile_event(event)), state));
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => return None,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        }
    })
    .take_until(shutdown.cancelled_owned())
    .boxed()
}

fn server_event(kind: &'static str) -> Event {
    Event::default().event(kind).data(
        serde_json::to_string(&json!({
            "server_time": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
        }))
        .unwrap_or_else(|_| "{}".to_owned()),
    )
}

fn mobile_event(event: MobileEvent) -> Event {
    let mut data = Map::from_iter([("occurred_at".to_owned(), Value::String(event.occurred_at))]);
    data.extend(event.data);
    Event::default()
        .id(event.id)
        .event(event.kind.as_str())
        .data(serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_owned()))
}

#[cfg(test)]
fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct PendingSessions(Arc<tokio::sync::Notify>);
    impl SessionActivity for PendingSessions {
        fn is_active(&self, _user_id: Uuid, _session_id: Uuid) -> SessionActivityFuture<'_> {
            Box::pin(async move {
                self.0.notify_one();
                std::future::pending().await
            })
        }
    }

    #[tokio::test]
    async fn shutdown_closes_streams_even_during_a_stalled_session_check() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .expect("realtime");
        let checking = Arc::new(tokio::sync::Notify::new());
        let mut stream = event_stream(
            realtime.subscribe(),
            Arc::new(PendingSessions(checking.clone())),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds() + 3600,
            SsePolicy::default(),
            realtime.inner.shutdown.clone(),
        );
        assert!(stream.next().await.is_some());
        let next = tokio::spawn(async move { stream.next().await });
        checking.notified().await;
        realtime.shutdown();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), next)
                .await
                .expect("stream stops")
                .expect("task")
                .is_none()
        );
    }

    #[tokio::test]
    async fn expiry_closes_a_stream_even_during_a_stalled_session_check() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .expect("realtime");
        let checking = Arc::new(tokio::sync::Notify::new());
        let mut stream = event_stream(
            realtime.subscribe(),
            Arc::new(PendingSessions(checking.clone())),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds() + 2,
            SsePolicy::default(),
            realtime.inner.shutdown.clone(),
        );
        assert!(stream.next().await.is_some());
        let next = tokio::spawn(async move { stream.next().await });
        time::timeout(Duration::from_secs(1), checking.notified())
            .await
            .expect("session check started");
        assert!(
            time::timeout(Duration::from_secs(3), next)
                .await
                .expect("token expiry closes stream")
                .expect("task")
                .is_none()
        );
    }

    struct Sessions(AtomicBool);

    impl SessionActivity for Sessions {
        fn is_active(&self, _user_id: Uuid, _session_id: Uuid) -> SessionActivityFuture<'_> {
            let active = self.0.load(Ordering::Relaxed);
            Box::pin(async move { Ok(active) })
        }
    }

    #[tokio::test]
    async fn fallback_delivers_only_to_each_distinct_recipient() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .unwrap_or_else(|_| unreachable!());
        let user = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut receiver = realtime.subscribe();
        realtime
            .emit(
                &[other, user, user],
                MobileEventType::MessageCreated,
                Map::from_iter([("match_id".to_owned(), json!(Uuid::new_v4()))]),
            )
            .await
            .unwrap_or_else(|_| unreachable!());
        let first = receiver.recv().await.unwrap_or_else(|_| unreachable!());
        let second = receiver.recv().await.unwrap_or_else(|_| unreachable!());
        assert_ne!(first.user_id, second.user_id);
        assert_eq!(first.occurred_at, second.occurred_at);
    }

    #[tokio::test]
    async fn revocation_wins_when_a_heartbeat_is_also_ready() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .unwrap_or_else(|_| unreachable!());
        let sessions = Arc::new(Sessions(AtomicBool::new(false)));
        let stream = event_stream(
            realtime.subscribe(),
            sessions,
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds() + 60,
            SsePolicy {
                heartbeat_interval: Duration::from_millis(10),
            },
            realtime.inner.shutdown.clone(),
        );
        futures_util::pin_mut!(stream);
        assert!(stream.next().await.is_some());
        time::sleep(Duration::from_millis(25)).await;
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn stream_closes_at_access_token_expiry() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .unwrap_or_else(|_| unreachable!());
        let stream = event_stream(
            realtime.subscribe(),
            Arc::new(Sessions(AtomicBool::new(true))),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds(),
            SsePolicy {
                heartbeat_interval: Duration::from_secs(25),
            },
            realtime.inner.shutdown.clone(),
        );
        futures_util::pin_mut!(stream);
        assert!(stream.next().await.is_some());
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn unrepresentable_expiry_closes_without_panicking() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .expect("realtime");
        let mut stream = event_stream(
            realtime.subscribe(),
            Arc::new(Sessions(AtomicBool::new(true))),
            Uuid::new_v4(),
            Uuid::new_v4(),
            u64::MAX,
            SsePolicy::default(),
            realtime.inner.shutdown.clone(),
        );
        assert!(stream.next().await.is_some());
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn slow_consumers_are_disconnected_when_the_bounded_buffer_lags() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .unwrap_or_else(|_| unreachable!());
        let user = Uuid::new_v4();
        let receiver = realtime.subscribe();
        for _ in 0..=BROADCAST_CAPACITY {
            realtime
                .emit(&[user], MobileEventType::MatchesInvalidated, Map::new())
                .await
                .unwrap_or_else(|_| unreachable!());
        }
        let stream = event_stream(
            receiver,
            Arc::new(Sessions(AtomicBool::new(true))),
            user,
            Uuid::new_v4(),
            unix_seconds() + 60,
            SsePolicy {
                heartbeat_interval: Duration::from_secs(25),
            },
            realtime.inner.shutdown.clone(),
        );
        futures_util::pin_mut!(stream);
        assert!(stream.next().await.is_some());
        assert!(stream.next().await.is_none());
    }

    #[test]
    fn rejects_invalid_cross_instance_events_without_panicking() {
        assert!(parse_event("not-json").is_none());
        assert!(
            parse_event(
                r#"{"id":"","user_id":"x","type":"message.created","occurred_at":"x","data":{}}"#
            )
            .is_none()
        );
        assert!(
            parse_event(r#"{"id":"x","user_id":"x","type":"unknown","occurred_at":"x","data":{}}"#)
                .is_none()
        );
    }
}
