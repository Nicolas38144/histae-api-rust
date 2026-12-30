use std::future::Future;
use std::pin::Pin;

use time::OffsetDateTime;
use uuid::Uuid;

use crate::infra::postgres::DatabaseError;
use crate::outbox::types::{ClaimWindow, OutboxEvent, RetryResult};

pub type OutboxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, DatabaseError>> + Send + 'a>>;

pub trait OutboxStore: Send + Sync {
    fn claim_batch<'a>(
        &'a self,
        worker_id: Uuid,
        window: ClaimWindow,
        limit: u32,
    ) -> OutboxFuture<'a, Vec<OutboxEvent>>;

    /// Return the persisted attempt number, or None if ownership was lost.
    fn start_attempt(&self, event_id: Uuid, worker_id: Uuid) -> OutboxFuture<'_, Option<u16>>;

    fn renew_claim<'a>(&'a self, event_id: Uuid, worker_id: Uuid) -> OutboxFuture<'a, bool>;

    fn complete<'a>(
        &'a self,
        event_id: Uuid,
        worker_id: Uuid,
        processed_at: OffsetDateTime,
    ) -> OutboxFuture<'a, bool>;

    fn reschedule<'a>(
        &'a self,
        event_id: Uuid,
        worker_id: Uuid,
        available_at: OffsetDateTime,
        error_code: &'static str,
        max_attempts: u16,
    ) -> OutboxFuture<'a, RetryResult>;

    fn purge_resolved<'a>(&'a self, before: OffsetDateTime, limit: u32) -> OutboxFuture<'a, u64>;
}
