use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{collections::HashMap, convert::Infallible};

use ::time::OffsetDateTime;
use axum::Router;
use axum::extract::Extension;
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use axum::routing::get;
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
use crate::identity::mobile::pg::{MobileSessionRepository, StreamRevision};
use crate::infra::postgres::DatabaseError;
use crate::infra::redis::{RedisError, RedisService, RedisSubscription};

pub const MOBILE_EVENTS_CHANNEL: &str = "histae:mobile-events:v1";
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(25);
// Tokio only offers infallible constructors with size preconditions.
// All three capacities are positive constants below the semaphore and
// broadcast limits, independent of recipients, events and configuration.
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

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
pub(crate) static INTERRUPTIONS: AtomicU64 = AtomicU64::new(0);
pub(crate) static RECONNECTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static PUBLISHED: AtomicU64 = AtomicU64::new(0);
pub(crate) static PUBLICATION_ERRORS: AtomicU64 = AtomicU64::new(0);
pub(crate) static RECONNECT_ERRORS: AtomicU64 = AtomicU64::new(0);
pub(crate) static RELAY_UP: AtomicU64 = AtomicU64::new(0);
pub(crate) static ACTIVE: AtomicU64 = AtomicU64::new(0);
pub(crate) static LAGGED: AtomicU64 = AtomicU64::new(0);
pub(crate) static INVALID: AtomicU64 = AtomicU64::new(0);
pub(crate) static REJECTED: AtomicU64 = AtomicU64::new(0);

struct RealtimeInner {
    shutdown: CancellationToken,
    redis: RedisService,
    relay: Arc<Relay>,
    task: Option<JoinHandle<()>>,
}

struct Relay {
    generation: Mutex<CancellationToken>,
    admission: Arc<StreamAdmission>,
    // Explicit observers only. HTTP connections subscribe by recipient.
    observers: broadcast::Sender<MobileEvent>,
}

fn reconnect_jitter(random: u64, delay: u64) -> u64 {
    // When half the delay rounds down to zero there is no jitter window.
    random.checked_rem(delay >> 1).unwrap_or(0)
}

impl Relay {
    fn deliver(&self, event: MobileEvent) {
        if let Ok(id) = Uuid::parse_str(&event.user_id)
            && let Ok(users) = self.admission.users.lock()
            && let Some((_, sender)) = users.get(&id)
        {
            let _ = sender.send(event.clone());
        }
        if self.observers.receiver_count() > 0 {
            let _ = self.observers.send(event);
        }
    }

    async fn supervise(
        &self,
        redis: RedisService,
        mut subscription: RedisSubscription,
        mut messages: mpsc::Receiver<String>,
    ) {
        loop {
            let guard = subscription.lost.clone().drop_guard();
            loop {
                tokio::select! {
                    biased;
                    _=subscription.lost.cancelled()=>break,
                    msg=messages.recv()=>{
                        let Some(msg)=msg else {break};
                        let Some(event)=parse_event(&msg) else {
                            INVALID.fetch_add(1,Relaxed);
                            break;
                        };
                        self.deliver(event);
                    }
                }
            }
            drop(guard);
            RELAY_UP.store(0, Relaxed);
            INTERRUPTIONS.fetch_add(1, Relaxed);
            subscription.close().await;
            let mut delay = 250u64;
            loop {
                // Backoff is bounded to 250..=10_000 ms. If randomness is
                // unavailable, keep the full backoff and omit only the jitter.
                let jitter = match getrandom::u64() {
                    Ok(random) => reconnect_jitter(random, delay),
                    Err(_) => {
                        tracing::warn!(target:"histae",message="realtime_jitter_unavailable");
                        0
                    }
                };
                time::sleep(
                    Duration::from_millis(delay).saturating_add(Duration::from_millis(jitter)),
                )
                .await;
                let (sender, receiver) = mpsc::channel(VALKEY_RELAY_CAPACITY);
                match redis
                    .subscribe(MOBILE_EVENTS_CHANNEL.to_owned(), sender)
                    .await
                {
                    Ok(next) => {
                        let Ok(mut generation) = self.generation.lock() else {
                            return;
                        };
                        *generation = next.lost.clone();
                        subscription = next;
                        messages = receiver;
                        RELAY_UP.store(1, Relaxed);
                        RECONNECTS.fetch_add(1, Relaxed);
                        break;
                    }
                    Err(error) => {
                        RECONNECT_ERRORS.fetch_add(1, Relaxed);
                        tracing::warn!(target: "histae",
                            event_code = "realtime_resubscribe_failed",
                            error_code = error.safe_code()
                        );
                        delay = delay.saturating_mul(2).min(10_000);
                    }
                }
            }
        }
    }
}

impl Drop for RealtimeInner {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl RealtimeService {
    pub async fn connect(redis: RedisService) -> Result<Self, RedisError> {
        Self::start(redis, true).await
    }

    pub(crate) async fn publisher(redis: RedisService) -> Result<Self, RedisError> {
        Self::start(redis, false).await
    }

    pub fn relay_available(&self) -> bool {
        !self.inner.shutdown.is_cancelled()
            && self
                .inner
                .relay
                .generation
                .lock()
                .is_ok_and(|token| !token.is_cancelled())
    }

    async fn start(redis: RedisService, subscribe: bool) -> Result<Self, RedisError> {
        let shutdown = CancellationToken::new();
        let (observers, _) = broadcast::channel(BROADCAST_CAPACITY);
        let relay = Arc::new(Relay {
            generation: Mutex::new(CancellationToken::new()),
            admission: Arc::new(StreamAdmission {
                total: Arc::new(Semaphore::new(MAX_STREAMS_PER_INSTANCE)),
                users: Mutex::default(),
            }),
            observers,
        });
        let task = if subscribe && redis.enabled() {
            let (sender, receiver) = mpsc::channel(VALKEY_RELAY_CAPACITY);
            let subscription = redis
                .subscribe(MOBILE_EVENTS_CHANNEL.to_owned(), sender)
                .await?;
            *relay
                .generation
                .lock()
                .map_err(|_| RedisError::SubscriptionFailed)? = subscription.lost.clone();
            let local = relay.clone();
            let client = redis.clone();
            let stop = shutdown.clone();
            // The relay runs inside the active subscriber runtime and is stopped on drop.
            Some(tokio::spawn(async move {
                tokio::select! {
                    _=stop.cancelled()=>{},
                    _=local.supervise(client,subscription,receiver)=>{},
                }
            }))
        } else {
            None
        };
        if subscribe {
            RELAY_UP.store(1, Relaxed);
        } else {
            relay
                .generation
                .lock()
                .map_err(|_| RedisError::SubscriptionFailed)?
                .cancel();
        }
        Ok(Self {
            inner: Arc::new(RealtimeInner {
                shutdown,
                redis,
                relay,
                task,
            }),
        })
    }

    pub(super) async fn publish(&self, event: MobileEvent) -> Result<(), RedisError> {
        if self.inner.shutdown.is_cancelled() {
            return Err(RedisError::SubscriptionFailed);
        }
        if self.inner.redis.enabled() {
            let encoded = serde_json::to_string(&event).map_err(|_| RedisError::CommandFailed)?;
            // The first write on a stale manager can initiate reconnection.
            // Only retry the exact same event, never a quota or other mutation.
            let publish = || self.inner.redis.publish(MOBILE_EVENTS_CHANNEL, &encoded);
            let result = match publish().await {
                Err(RedisError::CommandFailed) => publish().await,
                result => result,
            };
            match result {
                Ok(1..) => {
                    PUBLISHED.fetch_add(1, Relaxed);
                    Ok(())
                }
                Ok(0) => {
                    PUBLICATION_ERRORS.fetch_add(1, Relaxed);
                    Err(RedisError::SubscriptionFailed)
                }
                Err(error) => {
                    PUBLICATION_ERRORS.fetch_add(1, Relaxed);
                    Err(error)
                }
            }
        } else {
            self.inner.relay.deliver(event);
            Ok(())
        }
    }

    pub async fn emit(
        &self,
        user_ids: &[Uuid],
        kind: MobileEventType,
        data: Map<String, Value>,
    ) -> Result<(), RedisError> {
        let occurred_at = crate::shared::datetime::wire_millis(OffsetDateTime::now_utc());
        let mut recipients = user_ids.to_vec();
        recipients.sort_unstable();
        recipients.dedup();
        for user_id in recipients {
            let event = MobileEvent {
                id: crate::shared::id::v4()
                    .map_err(|_| RedisError::CommandFailed)?
                    .hyphenated()
                    .to_string(),
                user_id: user_id.hyphenated().to_string(),
                kind,
                occurred_at: occurred_at.clone(),
                data: data.clone(),
            };
            self.publish(event).await?;
        }
        Ok(())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MobileEvent> {
        self.inner.relay.observers.subscribe()
    }

    /// Close HTTP streams before draining the server and closing its database pools.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }
}

fn parse_event(value: &str) -> Option<MobileEvent> {
    let event = serde_json::from_str::<MobileEvent>(value).ok()?;
    if Uuid::parse_str(&event.id).is_err()
        || Uuid::parse_str(&event.user_id).is_err()
        || event.occurred_at.is_empty()
    {
        return None;
    }
    Some(event)
}

pub type SessionActivityFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<StreamRevision>, DatabaseError>> + Send + 'a>>;

pub trait SessionActivity: Send + Sync {
    fn revision(&self, user_id: Uuid, session_id: Uuid) -> SessionActivityFuture<'_>;
}

impl SessionActivity for MobileSessionRepository {
    fn revision(&self, user_id: Uuid, session_id: Uuid) -> SessionActivityFuture<'_> {
        Box::pin(MobileSessionRepository::stream_revision(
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
}

struct StreamAdmission {
    total: Arc<Semaphore>,
    users: Mutex<HashMap<Uuid, (usize, broadcast::Sender<MobileEvent>)>>,
}

impl StreamAdmission {
    fn acquire(
        self: &Arc<Self>,
        user: Uuid,
    ) -> Result<(StreamPermit, broadcast::Receiver<MobileEvent>), ApiError> {
        let slot = Arc::clone(&self.total)
            .try_acquire_owned()
            .map_err(|_| ApiError::busy("event_stream_capacity_reached"))?;
        let mut users = self.users.lock().map_err(|_| ApiError::internal())?;
        let (active, sender) = users
            .entry(user)
            .or_insert_with(|| (0, broadcast::channel(BROADCAST_CAPACITY).0));
        if *active >= MAX_STREAMS_PER_USER {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "event_stream_limit_reached",
                "Too many event streams are open for this account.",
            )
            .with_retry_after(5));
        }
        *active = active.checked_add(1).ok_or_else(ApiError::internal)?;
        ACTIVE.fetch_add(1, Relaxed);
        Ok((
            StreamPermit {
                admission: Arc::clone(self),
                user,
                _slot: slot,
            },
            sender.subscribe(),
        ))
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
            let Some(remaining) = entry.get().0.checked_sub(1) else {
                tracing::error!(target:"histae", message="invalid_stream_count");
                entry.remove();
                return;
            };
            ACTIVE.fetch_sub(1, Relaxed);
            entry.get_mut().0 = remaining;
            if entry.get().0 == 0 {
                entry.remove();
            }
        }
    }
}

impl SseHttpState {
    #[cfg(feature = "postgres-integration")]
    pub fn with_test_heartbeat(mut self, interval: Duration) -> Self {
        self.policy.heartbeat_interval = interval;
        self
    }

    pub fn new(realtime: RealtimeService, sessions: Arc<dyn SessionActivity>) -> Self {
        Self {
            realtime,
            sessions,
            policy: SsePolicy::default(),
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
    let relay = &state.realtime.inner.relay;
    let generation = relay
        .generation
        .lock()
        .map_err(|_| ApiError::internal())?
        .clone();
    if generation.is_cancelled() || state.realtime.inner.shutdown.is_cancelled() {
        REJECTED.fetch_add(1, Relaxed);
        return Err(ApiError::busy("event_relay_unavailable"));
    }
    let (permit, receiver) = relay
        .admission
        .acquire(identity.account.user_id)
        .inspect_err(|_| {
            REJECTED.fetch_add(1, Relaxed);
        })?;
    // Take the baseline after subscribing and before sending connected.
    // The client reloads on connected. Any later loss changes this baseline.
    let baseline = state
        .sessions
        .revision(identity.account.user_id, identity.session_id)
        .await?
        .ok_or(DatabaseError::SessionRevoked)?;
    let stream = event_stream(
        receiver,
        SessionWatch {
            sessions: state.sessions,
            baseline,
        },
        identity.account.user_id,
        identity.session_id,
        identity.access_expires_at_seconds,
        state.policy,
        state.realtime.inner.shutdown.clone(),
    )?;
    Ok(Sse::new(
        stream
            .take_until(generation.cancelled_owned())
            .map(move |event| {
                // The response can outlive the router that accepted it.
                // Explicit shutdown and generation loss still close this stream.
                let _lifetime = (&permit, &state.realtime);
                event
            })
            .boxed(),
    ))
}

struct SessionWatch {
    sessions: Arc<dyn SessionActivity>,
    baseline: StreamRevision,
}

impl SessionWatch {
    async fn unchanged(&self, user_id: Uuid, session_id: Uuid) -> bool {
        matches!(self.sessions.revision(user_id,session_id).await,Ok(Some(current)) if current==self.baseline)
    }
}

struct StreamState {
    receiver: broadcast::Receiver<MobileEvent>,
    watch: SessionWatch,
    user_id: Uuid,
    session_id: Uuid,
    expiry: Instant,
    heartbeat: time::Interval,
    session_check: time::Interval,
    connected: bool,
}

fn event_stream(
    receiver: broadcast::Receiver<MobileEvent>,
    watch: SessionWatch,
    user_id: Uuid,
    session_id: Uuid,
    access_expires_at_seconds: u64,
    policy: SsePolicy,
    shutdown: CancellationToken,
) -> Result<BoxStream<'static, Result<Event, Infallible>>, ApiError> {
    if policy.heartbeat_interval.is_zero()
        || Instant::now()
            .checked_add(policy.heartbeat_interval)
            .is_none()
    {
        return Err(ApiError::internal());
    }
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ApiError::internal())?;
    // A token expiring during admission has no remaining lifetime.
    let until_expiry = Duration::from_secs(access_expires_at_seconds).saturating_sub(elapsed);
    let now = Instant::now();
    // Tokio requires a positive period. Both timers run on the timed API
    // runtime and share the validated interval, including test overrides.
    let mut heartbeat = time::interval(policy.heartbeat_interval);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    heartbeat.reset();
    let mut session_check = time::interval(policy.heartbeat_interval);
    session_check.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let state = StreamState {
        receiver,
        watch,
        user_id,
        session_id,
        // Out-of-range signed expiry dates must close the stream, never panic.
        expiry: now.checked_add(until_expiry).unwrap_or(now),
        heartbeat,
        session_check,
        connected: false,
    };
    Ok(stream::unfold(state, |mut state| async move {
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
                        active = state.watch.unchanged(state.user_id, state.session_id) => active,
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
                        Err(broadcast::error::RecvError::Lagged(_)) => {LAGGED.fetch_add(1,Relaxed);return None;},
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        }
    })
    .take_until(shutdown.cancelled_owned())
    .boxed())
}

fn server_event(kind: &'static str) -> Event {
    // Callers supply only the static SSE names connected and heartbeat.
    Event::default().event(kind).data(
        serde_json::to_string(&json!({
            "server_time": crate::shared::datetime::wire_millis(OffsetDateTime::now_utc())
        }))
        .unwrap_or_else(|_| "{}".to_owned()),
    )
}

fn mobile_event(event: MobileEvent) -> Event {
    let mut data = Map::from_iter([("occurred_at".to_owned(), Value::String(event.occurred_at))]);
    data.extend(event.data);
    // Axum rejects CR, LF and NUL in IDs and CR/LF in event names.
    // The local delivery paths generate UUIDs, the relay validates UUIDs in
    // parse_event, and the event name always comes from a closed enum.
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

    #[test]
    fn jitter_never_divides_by_an_empty_window() {
        assert_eq!(reconnect_jitter(u64::MAX, 0), 0);
        assert_eq!(reconnect_jitter(u64::MAX, 1), 0);
        assert_eq!(reconnect_jitter(126, 250), 1);
    }

    #[tokio::test]
    async fn invalid_timer_period_is_a_controlled_error() {
        for heartbeat_interval in [Duration::ZERO, Duration::MAX] {
            let (_, receiver) = broadcast::channel(1);
            let result = event_stream(
                receiver,
                watch(Arc::new(Sessions(AtomicBool::new(true)))),
                Uuid::nil(),
                Uuid::nil(),
                60,
                SsePolicy { heartbeat_interval },
                CancellationToken::new(),
            );
            assert!(result.is_err());
        }
    }

    fn watch(sessions: Arc<dyn SessionActivity>) -> SessionWatch {
        SessionWatch {
            sessions,
            baseline: StreamRevision::default(),
        }
    }

    struct PendingSessions(Arc<tokio::sync::Notify>);
    impl SessionActivity for PendingSessions {
        fn revision(&self, _user_id: Uuid, _session_id: Uuid) -> SessionActivityFuture<'_> {
            Box::pin(async move {
                self.0.notify_one();
                std::future::pending().await
            })
        }
    }

    #[tokio::test]
    async fn targeted_fanout_isolates_lag_and_retires_idle_recipients() {
        let local = RealtimeService::connect(RedisService::disabled())
            .await
            .expect("local");
        let remote = RealtimeService::connect(RedisService::disabled())
            .await
            .expect("other instance");
        let hot = Uuid::new_v4();
        let admission = &local.inner.relay.admission;
        let (slow, mut stalled) = admission.acquire(hot).expect("slow");
        let (fast, mut live) = admission.acquire(hot).expect("fast");
        let (third, _) = admission.acquire(hot).expect("third");
        assert!(admission.acquire(hot).is_err());
        assert!(remote.inner.relay.admission.acquire(hot).is_ok());
        let mut others = (0..MAX_STREAMS_PER_INSTANCE - 3)
            .map(|_| admission.acquire(Uuid::new_v4()).expect("slot"))
            .collect::<Vec<_>>();
        assert!(admission.acquire(Uuid::new_v4()).is_err());
        let count = BROADCAST_CAPACITY * 4;
        for _ in 0..count {
            local
                .emit(&[hot], MobileEventType::MatchesInvalidated, Map::new())
                .await
                .expect("emit");
            assert_eq!(live.try_recv().expect("local").user_id, hot.to_string());
        }
        assert!(matches!(
            stalled.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(_))
        ));
        for (_, rx) in &mut others {
            assert!(matches!(
                rx.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ));
        }
        drop((slow, fast, third, others));
        assert!(admission.users.lock().expect("registry").is_empty());
        assert_eq!(
            admission.total.available_permits(),
            MAX_STREAMS_PER_INSTANCE
        );
    }

    #[tokio::test]
    async fn shutdown_closes_streams_even_during_a_stalled_session_check() {
        let realtime = RealtimeService::connect(RedisService::disabled())
            .await
            .expect("realtime");
        let checking = Arc::new(tokio::sync::Notify::new());
        let mut stream = event_stream(
            realtime.subscribe(),
            watch(Arc::new(PendingSessions(checking.clone()))),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds() + 3600,
            SsePolicy::default(),
            realtime.inner.shutdown.clone(),
        )
        .expect("valid heartbeat");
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
            watch(Arc::new(PendingSessions(checking.clone()))),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds() + 2,
            SsePolicy::default(),
            realtime.inner.shutdown.clone(),
        )
        .expect("valid heartbeat");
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
        fn revision(&self, _user_id: Uuid, _session_id: Uuid) -> SessionActivityFuture<'_> {
            let active = self.0.load(Ordering::Relaxed);
            Box::pin(async move { Ok(active.then(StreamRevision::default)) })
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
            watch(sessions),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds() + 60,
            SsePolicy {
                heartbeat_interval: Duration::from_millis(10),
            },
            realtime.inner.shutdown.clone(),
        )
        .expect("valid heartbeat");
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
            watch(Arc::new(Sessions(AtomicBool::new(true)))),
            Uuid::new_v4(),
            Uuid::new_v4(),
            unix_seconds(),
            SsePolicy {
                heartbeat_interval: Duration::from_secs(25),
            },
            realtime.inner.shutdown.clone(),
        )
        .expect("valid heartbeat");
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
            watch(Arc::new(Sessions(AtomicBool::new(true)))),
            Uuid::new_v4(),
            Uuid::new_v4(),
            u64::MAX,
            SsePolicy::default(),
            realtime.inner.shutdown.clone(),
        )
        .expect("valid heartbeat");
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
            watch(Arc::new(Sessions(AtomicBool::new(true)))),
            user,
            Uuid::new_v4(),
            unix_seconds() + 60,
            SsePolicy {
                heartbeat_interval: Duration::from_secs(25),
            },
            realtime.inner.shutdown.clone(),
        )
        .expect("valid heartbeat");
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
