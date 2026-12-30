use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ::time::{OffsetDateTime, SignedDuration};
use futures_util::{StreamExt, stream};
use tokio::time;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::config::WorkloadConfig;
use crate::infra::postgres::DatabaseError;
use crate::operations::logging::{self, SafeLogValue};
use crate::operations::maintenance::{MaintenanceJobName, MaintenanceProgress, MaintenanceTracker};
use crate::outbox::store::OutboxStore;
use crate::outbox::types::{
    ClaimWindow, DispatchFailure, DispatchOutcome, OutboxEvent, OutboxEventType,
    OutboxWorkerResult, PurgeResult, RetryResult,
};

pub const OUTBOX_LOCK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const OUTBOX_POLL_INTERVAL: Duration = Duration::from_secs(1);
pub const OUTBOX_COMPLETED_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const OUTBOX_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const OUTBOX_STATUS_INTERVAL: Duration = Duration::from_secs(60);
pub const OUTBOX_BATCH_SIZE: u32 = 50;
pub const OUTBOX_HANDLER_CONCURRENCY: usize = 5;
pub const OUTBOX_MAX_ATTEMPTS: u16 = 10;
pub const OUTBOX_MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

pub type DispatchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<DispatchOutcome, DispatchFailure>> + Send + 'a>>;

pub trait OutboxDispatcher: Send + Sync {
    fn dispatch<'a>(&'a self, event: &'a OutboxEvent, worker_id: Uuid) -> DispatchFuture<'a>;
}

pub trait OutboxHandler: Send + Sync {
    fn handle<'a>(&'a self, event: &'a OutboxEvent, worker_id: Uuid) -> DispatchFuture<'a>;
}

pub struct OutboxEventDispatcher {
    photo_delete: Arc<dyn OutboxHandler>,
    notification_push: Arc<dyn OutboxHandler>,
    account_erase: Arc<dyn OutboxHandler>,
    realtime: Option<Arc<dyn OutboxHandler>>,
    store_billing: Option<Arc<dyn OutboxHandler>>,
    mobile_otp: Option<Arc<dyn OutboxHandler>>,
    web_otp: Option<Arc<dyn OutboxHandler>>,
}

impl OutboxEventDispatcher {
    pub fn new(
        photo_delete: Arc<dyn OutboxHandler>,
        notification_push: Arc<dyn OutboxHandler>,
        account_erase: Arc<dyn OutboxHandler>,
    ) -> Self {
        Self {
            photo_delete,
            notification_push,
            account_erase,
            realtime: None,
            store_billing: None,
            mobile_otp: None,
            web_otp: None,
        }
    }

    pub fn with_realtime(mut self, handler: Arc<dyn OutboxHandler>) -> Self {
        self.realtime = Some(handler);
        self
    }

    pub fn with_mobile_otp(mut self, handler: Arc<dyn OutboxHandler>) -> Self {
        self.mobile_otp = Some(handler);
        self
    }

    pub fn with_web_otp(mut self, handler: Arc<dyn OutboxHandler>) -> Self {
        self.web_otp = Some(handler);
        self
    }

    pub fn with_store_billing(mut self, handler: Arc<dyn OutboxHandler>) -> Self {
        self.store_billing = Some(handler);
        self
    }
}

impl OutboxDispatcher for OutboxEventDispatcher {
    fn dispatch<'a>(&'a self, event: &'a OutboxEvent, worker_id: Uuid) -> DispatchFuture<'a> {
        match &event.event_type {
            OutboxEventType::MobileOtpSend => match &self.mobile_otp {
                Some(handler) => handler.handle(event, worker_id),
                None => {
                    Box::pin(async { Err(DispatchFailure::transient("otp_handler_unavailable")) })
                }
            },
            OutboxEventType::WebOtpSend => match &self.web_otp {
                Some(handler) => handler.handle(event, worker_id),
                None => {
                    Box::pin(async { Err(DispatchFailure::transient("otp_handler_unavailable")) })
                }
            },
            OutboxEventType::RealtimeInvalidate => match &self.realtime {
                Some(handler) => handler.handle(event, worker_id),
                None => Box::pin(async { Err(DispatchFailure::transient("realtime_unavailable")) }),
            },
            OutboxEventType::PhotoDelete => self.photo_delete.handle(event, worker_id),
            OutboxEventType::NotificationPush => self.notification_push.handle(event, worker_id),
            OutboxEventType::AccountErase => self.account_erase.handle(event, worker_id),
            OutboxEventType::Store(_) => match &self.store_billing {
                Some(handler) => handler.handle(event, worker_id),
                None => {
                    Box::pin(async { Err(DispatchFailure::transient("store_handler_unavailable")) })
                }
            },
            OutboxEventType::Unsupported(_) => {
                Box::pin(async { Err(DispatchFailure::transient("handler_failed")) })
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct OutboxWorkerConfig {
    pub batch_size: u32,
    pub handler_concurrency: usize,
    pub lock_timeout: Duration,
    pub max_attempts: u16,
    pub max_retry_delay: Duration,
    pub poll_interval: Duration,
    pub resolved_retention: Duration,
    pub purge_interval: Duration,
    pub purge_batch_size: u32,
    pub purge_max_batches: u32,
    pub status_interval: Duration,
}

impl OutboxWorkerConfig {
    pub fn from_workloads(workloads: &WorkloadConfig) -> Self {
        Self {
            batch_size: OUTBOX_BATCH_SIZE,
            handler_concurrency: OUTBOX_HANDLER_CONCURRENCY,
            lock_timeout: OUTBOX_LOCK_TIMEOUT,
            max_attempts: OUTBOX_MAX_ATTEMPTS,
            max_retry_delay: OUTBOX_MAX_RETRY_DELAY,
            poll_interval: OUTBOX_POLL_INTERVAL,
            resolved_retention: OUTBOX_COMPLETED_RETENTION,
            purge_interval: OUTBOX_PURGE_INTERVAL,
            purge_batch_size: workloads.outbox_purge_batch_size,
            purge_max_batches: workloads.outbox_purge_max_batches,
            status_interval: OUTBOX_STATUS_INTERVAL,
        }
    }
}

pub struct OutboxWorker {
    store: Arc<dyn OutboxStore>,
    dispatcher: Arc<dyn OutboxDispatcher>,
    tracker: MaintenanceTracker,
    config: OutboxWorkerConfig,
    worker_id: Uuid,
    last_purge_at: Option<OffsetDateTime>,
    purge_remaining: bool,
    last_status_at: Option<OffsetDateTime>,
}

impl OutboxWorker {
    pub fn new(
        store: Arc<dyn OutboxStore>,
        dispatcher: Arc<dyn OutboxDispatcher>,
        tracker: MaintenanceTracker,
        config: OutboxWorkerConfig,
    ) -> Result<Self, DatabaseError> {
        Ok(Self {
            store,
            dispatcher,
            tracker,
            config,
            worker_id: crate::shared::id::v4()?,
            last_purge_at: None,
            purge_remaining: false,
            last_status_at: None,
        })
    }

    pub async fn run_once(
        &mut self,
        now: OffsetDateTime,
    ) -> Result<OutboxWorkerResult, DatabaseError> {
        let stale_before = subtract_duration(now, self.config.lock_timeout)?;
        let events = self
            .store
            .claim_batch(
                self.worker_id,
                ClaimWindow { now, stale_before },
                self.config.batch_size,
            )
            .await?;
        let claimed = u32::try_from(events.len()).map_err(|_| DatabaseError::QueryFailed)?;
        let mut result = OutboxWorkerResult {
            claimed,
            work_remaining: claimed == self.config.batch_size,
            ..OutboxWorkerResult::default()
        };

        let store = self.store.clone();
        let dispatcher = self.dispatcher.clone();
        let worker_id = self.worker_id;
        let max_attempts = self.config.max_attempts;
        let lease = self.config.lock_timeout;
        let max_retry_delay = self.config.max_retry_delay;
        let outcomes = stream::iter(events)
            .map(|event| {
                let store = store.clone();
                let dispatcher = dispatcher.clone();
                async move {
                    process_event(
                        store,
                        dispatcher,
                        event,
                        worker_id,
                        max_attempts,
                        max_retry_delay,
                        lease,
                    )
                    .await
                }
            })
            .buffer_unordered(self.config.handler_concurrency.max(1))
            .collect::<Vec<_>>()
            .await;

        // Drain the entire batch above before propagating a failure. Returning
        // early on the stream would cancel other already claimed events.
        for outcome in outcomes {
            let counter = match outcome? {
                ProcessResult::Completed => &mut result.completed,
                ProcessResult::Deferred => &mut result.deferred,
                ProcessResult::Retried => &mut result.retried,
                ProcessResult::DeadLettered => &mut result.dead_lettered,
                ProcessResult::NoChange => continue,
            };
            *counter = counter.checked_add(1).ok_or(DatabaseError::QueryFailed)?;
        }

        if self.purge_is_due(now)? {
            let cutoff = subtract_duration(now, self.config.resolved_retention)?;
            let purge = self.purge_resolved(cutoff).await?;
            result.purged = purge.purged;
            result.purge_batches = purge.batches;
            self.purge_remaining = purge.work_remaining;
            self.last_purge_at = Some(now);
        }
        result.work_remaining |= self.purge_remaining;
        Ok(result)
    }

    pub async fn run_until_cancelled(&mut self, cancellation: CancellationToken) {
        while !cancellation.is_cancelled() {
            self.poll_once(OffsetDateTime::now_utc()).await;
            tokio::select! {
                () = cancellation.cancelled() => break,
                () = time::sleep(self.config.poll_interval) => {}
            }
        }
    }

    async fn poll_once(&mut self, now: OffsetDateTime) {
        let should_record = match self.last_status_at {
            Some(last) => elapsed_at_least(last, now, self.config.status_interval).unwrap_or(true),
            None => true,
        };
        let outcome = if should_record {
            let tracker = self.tracker.clone();
            let tracked = tracker
                .track(
                    MaintenanceJobName::Outbox,
                    async { self.run_once(now).await.map(Some) },
                    |result| MaintenanceProgress {
                        failed_count: 0,
                        // Progress counters report the largest representable value on overflow.
                        processed_count: u64::from(result.claimed).saturating_add(result.purged),
                        batch_count: 1_u32.saturating_add(result.purge_batches),
                        work_remaining: result.work_remaining,
                    },
                    |error: &DatabaseError| (*error).safe_code(),
                )
                .await;
            if tracked.is_ok() {
                self.last_status_at = Some(now);
            }
            tracked.map(|_| ())
        } else {
            let result = self.run_once(now).await;
            if let Err(error) = result {
                self.tracker
                    .record_failure(MaintenanceJobName::Outbox, error.safe_code())
                    .await;
                self.last_status_at = Some(now);
                Err(error)
            } else {
                Ok(())
            }
        };
        if outcome.is_err() {
            let _ = logging::error("outbox_poll_failed", None);
        }
    }

    fn purge_is_due(&self, now: OffsetDateTime) -> Result<bool, DatabaseError> {
        self.last_purge_at
            .map(|last| elapsed_at_least(last, now, self.config.purge_interval))
            .transpose()
            .map(|due| due.unwrap_or(true))
    }

    async fn purge_resolved(&self, before: OffsetDateTime) -> Result<PurgeResult, DatabaseError> {
        let mut purged = 0_u64;
        let mut batches = 0_u32;
        let mut last_batch_size = 0_u64;
        while batches < self.config.purge_max_batches {
            last_batch_size = self
                .store
                .purge_resolved(before, self.config.purge_batch_size)
                .await?;
            purged = purged
                .checked_add(last_batch_size)
                .ok_or(DatabaseError::QueryFailed)?;
            batches = batches.checked_add(1).ok_or(DatabaseError::QueryFailed)?;
            if last_batch_size < u64::from(self.config.purge_batch_size) {
                return Ok(PurgeResult {
                    purged,
                    batches,
                    work_remaining: false,
                });
            }
        }
        let _ = logging::warn(
            "outbox_completed_purge_batch_limit",
            &[("batches", SafeLogValue::Unsigned(u64::from(batches)))],
        );
        Ok(PurgeResult {
            purged,
            batches,
            work_remaining: last_batch_size >= u64::from(self.config.purge_batch_size),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProcessResult {
    Completed,
    Deferred,
    Retried,
    DeadLettered,
    NoChange,
}

async fn process_event(
    store: Arc<dyn OutboxStore>,
    dispatcher: Arc<dyn OutboxDispatcher>,
    event: OutboxEvent,
    worker_id: Uuid,
    max_attempts: u16,
    max_retry_delay: Duration,
    lease: Duration,
) -> Result<ProcessResult, DatabaseError> {
    let Some(attempts) = store.start_attempt(event.id, worker_id).await? else {
        return Ok(ProcessResult::NoChange);
    };
    let operation: Result<ProcessResult, DispatchFailure> = async {
        let dispatch = dispatcher.dispatch(&event, worker_id);
        tokio::pin!(dispatch);
        let interval = lease
            .checked_div(3)
            .ok_or_else(|| DispatchFailure::transient("invalid_lease"))?
            .max(Duration::from_millis(1));
        let outcome = loop {
            tokio::select! {
                result=&mut dispatch => break result?,
                _=time::sleep(interval)=>{
                    match time::timeout(interval,store.renew_claim(event.id,worker_id)).await {
                        Ok(Ok(true))=>{},
                        _=>{
                            tracing::warn!(target: "histae", event_code="outbox_lease_lost");
                            return Ok(ProcessResult::NoChange);
                        }
                    }
                }
            }
        };
        match outcome {
            DispatchOutcome::Deferred => Ok(ProcessResult::Deferred),
            DispatchOutcome::Completed => {
                let completed = store
                    .complete(event.id, worker_id, OffsetDateTime::now_utc())
                    .await
                    .map_err(|_| DispatchFailure::transient("handler_failed"))?;
                Ok(if completed {
                    ProcessResult::Completed
                } else {
                    ProcessResult::NoChange
                })
            }
        }
    }
    .await;

    let failure = match operation {
        Ok(result) => return Ok(result),
        Err(failure) => failure,
    };
    let delay = SignedDuration::try_from(retry_delay(attempts, max_retry_delay))
        .map_err(|_| DatabaseError::QueryFailed)?;
    let retry_at = OffsetDateTime::now_utc()
        .checked_add(delay)
        .ok_or(DatabaseError::QueryFailed)?;
    let retry = store
        .reschedule(
            event.id,
            worker_id,
            retry_at,
            failure.code,
            if failure.permanent { 1 } else { max_attempts },
        )
        .await?;
    match retry {
        RetryResult::Pending => Ok(ProcessResult::Retried),
        RetryResult::NotOwned => Ok(ProcessResult::NoChange),
        RetryResult::DeadLetter => {
            let event_id = event.id.to_string();
            let _ = logging::error_with_fields(
                "outbox_event_dead_lettered",
                &[
                    ("event_id", SafeLogValue::String(&event_id)),
                    (
                        "event_type",
                        SafeLogValue::String(event.event_type.as_str()),
                    ),
                ],
            );
            Ok(ProcessResult::DeadLettered)
        }
    }
}

fn retry_delay(attempts: u16, maximum: Duration) -> Duration {
    let exponent = u32::from(attempts.saturating_sub(1)).min(63);
    let seconds = 1_u64.checked_shl(exponent).unwrap_or(u64::MAX);
    Duration::from_secs(seconds).min(maximum)
}

fn subtract_duration(
    value: OffsetDateTime,
    duration: Duration,
) -> Result<OffsetDateTime, DatabaseError> {
    let delta = SignedDuration::try_from(duration).map_err(|_| DatabaseError::QueryFailed)?;
    value.checked_sub(delta).ok_or(DatabaseError::QueryFailed)
}

fn elapsed_at_least(
    earlier: OffsetDateTime,
    later: OffsetDateTime,
    duration: Duration,
) -> Result<bool, DatabaseError> {
    let delta = SignedDuration::try_from(duration).map_err(|_| DatabaseError::QueryFailed)?;
    Ok(crate::shared::datetime::signed_between(later, earlier) >= delta)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use crate::operations::maintenance::{MaintenanceFuture, MaintenanceStatusStore};
    use crate::outbox::store::OutboxFuture;

    #[derive(Default)]
    struct NullMaintenanceStore;

    impl MaintenanceStatusStore for NullMaintenanceStore {
        fn start<'a>(
            &'a self,
            _job_name: MaintenanceJobName,
            _run_id: Uuid,
            _started_at: OffsetDateTime,
        ) -> MaintenanceFuture<'a> {
            Box::pin(async { Ok(()) })
        }

        fn finish<'a>(
            &'a self,
            _finish: crate::operations::maintenance::MaintenanceFinish,
        ) -> MaintenanceFuture<'a> {
            Box::pin(async { Ok(()) })
        }
    }

    struct FakeStore {
        events: Mutex<Vec<OutboxEvent>>,
        renew: AtomicBool,
        complete: AtomicBool,
        complete_fails: AtomicBool,
        retry: Mutex<Result<RetryResult, DatabaseError>>,
        purge: Mutex<VecDeque<u64>>,
        claim_calls: AtomicUsize,
        complete_calls: AtomicUsize,
        reschedule_calls: AtomicUsize,
        last_max_attempts: AtomicUsize,
        last_error_code: Mutex<Option<&'static str>>,
    }

    impl FakeStore {
        fn new(events: Vec<OutboxEvent>) -> Self {
            Self {
                events: Mutex::new(events),
                renew: AtomicBool::new(true),
                complete: AtomicBool::new(true),
                complete_fails: AtomicBool::new(false),
                retry: Mutex::new(Ok(RetryResult::Pending)),
                purge: Mutex::new(VecDeque::from([0])),
                claim_calls: AtomicUsize::new(0),
                complete_calls: AtomicUsize::new(0),
                reschedule_calls: AtomicUsize::new(0),
                last_max_attempts: AtomicUsize::new(0),
                last_error_code: Mutex::new(None),
            }
        }
    }

    impl OutboxStore for FakeStore {
        fn claim_batch<'a>(
            &'a self,
            _worker_id: Uuid,
            _window: ClaimWindow,
            _limit: u32,
        ) -> OutboxFuture<'a, Vec<OutboxEvent>> {
            Box::pin(async move {
                self.claim_calls.fetch_add(1, Ordering::SeqCst);
                let mut events = self.events.lock().map_err(|_| DatabaseError::QueryFailed)?;
                Ok(std::mem::take(&mut *events))
            })
        }

        fn start_attempt(
            &self,
            _event_id: Uuid,
            _worker_id: Uuid,
        ) -> OutboxFuture<'_, Option<u16>> {
            Box::pin(async move { Ok(self.renew.load(Ordering::SeqCst).then_some(1)) })
        }

        fn renew_claim<'a>(&'a self, _event_id: Uuid, _worker_id: Uuid) -> OutboxFuture<'a, bool> {
            Box::pin(async move { Ok(self.renew.load(Ordering::SeqCst)) })
        }

        fn complete<'a>(
            &'a self,
            _event_id: Uuid,
            _worker_id: Uuid,
            _processed_at: OffsetDateTime,
        ) -> OutboxFuture<'a, bool> {
            Box::pin(async move {
                self.complete_calls.fetch_add(1, Ordering::SeqCst);
                if self.complete_fails.load(Ordering::SeqCst) {
                    Err(DatabaseError::ConnectionFailed)
                } else {
                    Ok(self.complete.load(Ordering::SeqCst))
                }
            })
        }

        fn reschedule<'a>(
            &'a self,
            _event_id: Uuid,
            _worker_id: Uuid,
            _available_at: OffsetDateTime,
            error_code: &'static str,
            max_attempts: u16,
        ) -> OutboxFuture<'a, RetryResult> {
            Box::pin(async move {
                self.reschedule_calls.fetch_add(1, Ordering::SeqCst);
                self.last_max_attempts
                    .store(usize::from(max_attempts), Ordering::SeqCst);
                *self
                    .last_error_code
                    .lock()
                    .map_err(|_| DatabaseError::QueryFailed)? = Some(error_code);
                self.retry
                    .lock()
                    .map(|retry| *retry)
                    .map_err(|_| DatabaseError::QueryFailed)?
            })
        }

        fn purge_resolved<'a>(
            &'a self,
            _before: OffsetDateTime,
            _limit: u32,
        ) -> OutboxFuture<'a, u64> {
            Box::pin(async move {
                self.purge
                    .lock()
                    .map_err(|_| DatabaseError::QueryFailed)
                    .map(|mut values| values.pop_front().unwrap_or(0))
            })
        }
    }

    #[derive(Clone, Copy)]
    enum FakeDispatch {
        Complete,
        Deferred,
        TransientFailure,
        PermanentFailure,
    }

    struct FakeDispatcher {
        mode: FakeDispatch,
        delay: Duration,
        calls: AtomicUsize,
        active: AtomicUsize,
        maximum_active: AtomicUsize,
    }

    impl FakeDispatcher {
        fn new(mode: FakeDispatch) -> Self {
            Self {
                mode,
                delay: Duration::ZERO,
                calls: AtomicUsize::new(0),
                active: AtomicUsize::new(0),
                maximum_active: AtomicUsize::new(0),
            }
        }

        fn delayed(mut self, delay: Duration) -> Self {
            self.delay = delay;
            self
        }
    }

    impl OutboxDispatcher for FakeDispatcher {
        fn dispatch<'a>(&'a self, _event: &'a OutboxEvent, _worker_id: Uuid) -> DispatchFuture<'a> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.maximum_active.fetch_max(active, Ordering::SeqCst);
                if !self.delay.is_zero() {
                    time::sleep(self.delay).await;
                }
                self.active.fetch_sub(1, Ordering::SeqCst);
                match self.mode {
                    FakeDispatch::Complete => Ok(DispatchOutcome::Completed),
                    FakeDispatch::Deferred => Ok(DispatchOutcome::Deferred),
                    FakeDispatch::TransientFailure => {
                        Err(DispatchFailure::transient("handler_failed"))
                    }
                    FakeDispatch::PermanentFailure => {
                        Err(DispatchFailure::permanent("mapping_conflict"))
                    }
                }
            })
        }
    }

    #[derive(Default)]
    struct CountingHandler {
        calls: AtomicUsize,
    }

    impl OutboxHandler for CountingHandler {
        fn handle<'a>(&'a self, _event: &'a OutboxEvent, _worker_id: Uuid) -> DispatchFuture<'a> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(DispatchOutcome::Completed)
            })
        }
    }

    fn event() -> OutboxEvent {
        OutboxEvent {
            id: Uuid::new_v4(),
            event_type: OutboxEventType::PhotoDelete,
            aggregate_id: Uuid::new_v4(),
            payload: serde_json::Map::new(),
        }
    }

    fn config() -> OutboxWorkerConfig {
        OutboxWorkerConfig {
            batch_size: OUTBOX_BATCH_SIZE,
            handler_concurrency: OUTBOX_HANDLER_CONCURRENCY,
            lock_timeout: OUTBOX_LOCK_TIMEOUT,
            max_attempts: OUTBOX_MAX_ATTEMPTS,
            max_retry_delay: OUTBOX_MAX_RETRY_DELAY,
            poll_interval: Duration::from_millis(1),
            resolved_retention: OUTBOX_COMPLETED_RETENTION,
            purge_interval: OUTBOX_PURGE_INTERVAL,
            purge_batch_size: 500,
            purge_max_batches: 20,
            status_interval: OUTBOX_STATUS_INTERVAL,
        }
    }

    fn worker(
        store: Arc<FakeStore>,
        dispatcher: Arc<FakeDispatcher>,
        config: OutboxWorkerConfig,
    ) -> OutboxWorker {
        OutboxWorker::new(
            store,
            dispatcher,
            MaintenanceTracker::new(Arc::new(NullMaintenanceStore)),
            config,
        )
        .expect("worker identifier")
    }

    #[tokio::test]
    async fn losing_a_lease_during_dispatch_prevents_acknowledgement() {
        let store = Arc::new(FakeStore::new(vec![event()]));
        let dispatcher =
            Arc::new(FakeDispatcher::new(FakeDispatch::Complete).delayed(Duration::from_secs(5)));
        let mut settings = config();
        settings.lock_timeout = Duration::from_millis(90);
        let mut worker = worker(store.clone(), dispatcher.clone(), settings);
        let revoke = async {
            while dispatcher.calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            store.renew.store(false, Ordering::SeqCst);
        };
        let (result, ()) = time::timeout(Duration::from_secs(2), async {
            tokio::join!(worker.run_once(OffsetDateTime::now_utc()), revoke)
        })
        .await
        .expect("lease loss interrupts dispatch");
        assert_eq!(result.expect("batch").completed, 0);
        assert_eq!(store.complete_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn acknowledges_only_after_a_successful_dispatch_and_renews_first() {
        let store = Arc::new(FakeStore::new(vec![event()]));
        let dispatcher = Arc::new(FakeDispatcher::new(FakeDispatch::Complete));
        let result = worker(store.clone(), dispatcher.clone(), config())
            .run_once(OffsetDateTime::now_utc())
            .await
            .expect("fake store should succeed");
        assert_eq!(result.completed, 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.complete_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn routes_only_known_types_and_never_acknowledges_an_unknown_type() {
        let photo = Arc::new(CountingHandler::default());
        let push = Arc::new(CountingHandler::default());
        let erasure = Arc::new(CountingHandler::default());
        let stores = Arc::new(CountingHandler::default());
        let dispatcher = OutboxEventDispatcher::new(photo.clone(), push.clone(), erasure.clone())
            .with_store_billing(stores.clone());
        let mut known = event();
        for name in [
            "billing.store.notification",
            "billing.store.reconcile",
            "billing.store.acknowledge",
        ] {
            known.event_type = OutboxEventType::parse(name.to_owned());
            assert_eq!(known.event_type.as_str(), name);
            assert_eq!(
                dispatcher.dispatch(&known, Uuid::new_v4()).await,
                Ok(DispatchOutcome::Completed)
            );
        }
        assert_eq!(stores.calls.load(Ordering::SeqCst), 3);
        assert_eq!(photo.calls.load(Ordering::SeqCst), 0);
        assert_eq!(push.calls.load(Ordering::SeqCst), 0);
        assert_eq!(erasure.calls.load(Ordering::SeqCst), 0);

        known.event_type = OutboxEventType::Unsupported("future.effect".to_owned());
        assert_eq!(
            dispatcher.dispatch(&known, Uuid::new_v4()).await,
            Err(DispatchFailure::transient("handler_failed"))
        );
        assert_eq!(stores.calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn mobile_otp_requires_an_explicit_handler() {
        let handler = Arc::new(CountingHandler::default());
        let dispatcher =
            OutboxEventDispatcher::new(handler.clone(), handler.clone(), handler.clone());
        let mut request = event();
        request.event_type = OutboxEventType::MobileOtpSend;
        assert_eq!(
            dispatcher.dispatch(&request, Uuid::new_v4()).await,
            Err(DispatchFailure::transient("otp_handler_unavailable"))
        );
        assert_eq!(handler.calls.load(Ordering::SeqCst), 0);
        let dispatcher = dispatcher.with_mobile_otp(handler.clone());
        assert_eq!(
            dispatcher.dispatch(&request, Uuid::new_v4()).await,
            Ok(DispatchOutcome::Completed)
        );
        assert_eq!(handler.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn never_dispatches_a_claim_that_is_no_longer_owned() {
        let store = Arc::new(FakeStore::new(vec![event()]));
        store.renew.store(false, Ordering::SeqCst);
        let dispatcher = Arc::new(FakeDispatcher::new(FakeDispatch::Complete));
        let result = worker(store.clone(), dispatcher.clone(), config())
            .run_once(OffsetDateTime::now_utc())
            .await
            .expect("fake store should succeed");
        assert_eq!(result.completed, 0);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        assert_eq!(store.complete_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn preserves_deferred_work_and_retries_acknowledgement_failures() {
        let deferred_store = Arc::new(FakeStore::new(vec![event()]));
        let deferred = worker(
            deferred_store.clone(),
            Arc::new(FakeDispatcher::new(FakeDispatch::Deferred)),
            config(),
        )
        .run_once(OffsetDateTime::now_utc())
        .await
        .expect("fake store should succeed");
        assert_eq!(deferred.deferred, 1);
        assert_eq!(deferred_store.complete_calls.load(Ordering::SeqCst), 0);
        assert_eq!(deferred_store.reschedule_calls.load(Ordering::SeqCst), 0);

        let retry_store = Arc::new(FakeStore::new(vec![event()]));
        retry_store.complete_fails.store(true, Ordering::SeqCst);
        let retried = worker(
            retry_store.clone(),
            Arc::new(FakeDispatcher::new(FakeDispatch::Complete)),
            config(),
        )
        .run_once(OffsetDateTime::now_utc())
        .await
        .expect("reschedule should recover the failed acknowledgement");
        assert_eq!(retried.retried, 1);
        assert_eq!(retry_store.reschedule_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_failed_reschedule_does_not_cancel_other_claimed_events() {
        let store = Arc::new(FakeStore::new(vec![event(), event()]));
        *store.retry.lock().unwrap() = Err(DatabaseError::ConnectionFailed);
        let dispatcher = Arc::new(FakeDispatcher::new(FakeDispatch::TransientFailure));
        let mut settings = config();
        settings.handler_concurrency = 1;
        let result = worker(store.clone(), dispatcher.clone(), settings)
            .run_once(OffsetDateTime::now_utc())
            .await;
        assert!(matches!(result, Err(DatabaseError::ConnectionFailed)));
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);
        assert_eq!(store.reschedule_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn distinguishes_transient_retry_from_immediate_dead_letter() {
        let transient_store = Arc::new(FakeStore::new(vec![event()]));
        let transient = worker(
            transient_store.clone(),
            Arc::new(FakeDispatcher::new(FakeDispatch::TransientFailure)),
            config(),
        )
        .run_once(OffsetDateTime::now_utc())
        .await
        .expect("transient retry should succeed");
        assert_eq!(transient.retried, 1);
        assert_eq!(transient_store.last_max_attempts.load(Ordering::SeqCst), 10);
        assert_eq!(
            *transient_store
                .last_error_code
                .lock()
                .expect("test mutex should be healthy"),
            Some("handler_failed")
        );

        let permanent_store = Arc::new(FakeStore::new(vec![event()]));
        *permanent_store
            .retry
            .lock()
            .expect("test mutex should be healthy") = Ok(RetryResult::DeadLetter);
        let permanent = worker(
            permanent_store.clone(),
            Arc::new(FakeDispatcher::new(FakeDispatch::PermanentFailure)),
            config(),
        )
        .run_once(OffsetDateTime::now_utc())
        .await
        .expect("dead-letter transition should succeed");
        assert_eq!(permanent.dead_lettered, 1);
        assert_eq!(permanent_store.last_max_attempts.load(Ordering::SeqCst), 1);
        assert_eq!(
            *permanent_store
                .last_error_code
                .lock()
                .expect("test mutex should be healthy"),
            Some("mapping_conflict")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bounds_handler_concurrency_to_five() {
        let store = Arc::new(FakeStore::new((0..10).map(|_| event()).collect()));
        let dispatcher = Arc::new(
            FakeDispatcher::new(FakeDispatch::Complete).delayed(Duration::from_millis(10)),
        );
        let result = worker(store, dispatcher.clone(), config())
            .run_once(OffsetDateTime::now_utc())
            .await
            .expect("fake store should succeed");
        assert_eq!(result.completed, 10);
        assert_eq!(dispatcher.maximum_active.load(Ordering::SeqCst), 5);
    }

    #[tokio::test]
    async fn bounds_resolved_event_purge_and_reports_remaining_work() {
        let store = Arc::new(FakeStore::new(Vec::new()));
        *store.purge.lock().expect("test mutex should be healthy") = VecDeque::from([500, 500]);
        let mut worker_config = config();
        worker_config.purge_max_batches = 2;
        let mut worker = worker(
            store,
            Arc::new(FakeDispatcher::new(FakeDispatch::Complete)),
            worker_config,
        );
        let now = OffsetDateTime::now_utc();
        let result = worker.run_once(now).await.expect("first purge");
        let later = worker
            .run_once(now + SignedDuration::minutes(16))
            .await
            .expect("ordinary poll");
        assert!(later.work_remaining);
        assert_eq!(later.purge_batches, 0);
        let cleared = worker
            .run_once(now + SignedDuration::hours(1))
            .await
            .expect("second purge");
        assert!(!cleared.work_remaining);
        assert_eq!(result.purged, 1_000);
        assert_eq!(result.purge_batches, 2);
        assert!(result.work_remaining);
    }

    #[tokio::test]
    async fn an_already_cancelled_worker_does_not_claim_work() {
        let store = Arc::new(FakeStore::new(vec![event()]));
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        worker(
            store.clone(),
            Arc::new(FakeDispatcher::new(FakeDispatch::Complete)),
            config(),
        )
        .run_until_cancelled(cancellation)
        .await;
        assert_eq!(store.claim_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn retry_backoff_matches_nest_and_caps_at_sixty_seconds() {
        assert_eq!(
            retry_delay(1, OUTBOX_MAX_RETRY_DELAY),
            Duration::from_secs(1)
        );
        assert_eq!(
            retry_delay(2, OUTBOX_MAX_RETRY_DELAY),
            Duration::from_secs(2)
        );
        assert_eq!(
            retry_delay(10, OUTBOX_MAX_RETRY_DELAY),
            Duration::from_secs(60)
        );
        assert_eq!(
            retry_delay(u16::MAX, OUTBOX_MAX_RETRY_DELAY),
            Duration::from_secs(60)
        );
    }
}
