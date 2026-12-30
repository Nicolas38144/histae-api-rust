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

    /// Start a real dispatch only while the worker still owns the reservation.
    fn start_attempt(&self, event_id: Uuid, worker_id: Uuid) -> OutboxFuture<'_, bool>;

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
