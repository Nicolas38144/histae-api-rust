use std::fmt;

use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreJob {
    Notification,
    Reconciliation,
    Acknowledgement,
}

impl StoreJob {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Notification => "billing.store.notification",
            Self::Reconciliation => "billing.store.reconcile",
            Self::Acknowledgement => "billing.store.acknowledge",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutboxEventType {
    MobileOtpSend,
    WebOtpSend,
    PhotoDelete,
    NotificationPush,
    RealtimeInvalidate,
    AccountErase,
    Store(StoreJob),
    Unsupported(String),
}

impl OutboxEventType {
    pub fn parse(value: String) -> Self {
        match value.as_str() {
            "identity.otp.send" => Self::MobileOtpSend,
            "identity.web_otp.send" => Self::WebOtpSend,
            "photo.delete" => Self::PhotoDelete,
            "realtime.invalidate" => Self::RealtimeInvalidate,
            "notification.push" => Self::NotificationPush,
            "account.erase" => Self::AccountErase,
            "billing.store.notification" => Self::Store(StoreJob::Notification),
            "billing.store.reconcile" => Self::Store(StoreJob::Reconciliation),
            "billing.store.acknowledge" => Self::Store(StoreJob::Acknowledgement),
            _ => Self::Unsupported(value),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::MobileOtpSend => "identity.otp.send",
            Self::WebOtpSend => "identity.web_otp.send",
            Self::PhotoDelete => "photo.delete",
            Self::RealtimeInvalidate => "realtime.invalidate",
            Self::NotificationPush => "notification.push",
            Self::AccountErase => "account.erase",
            Self::Store(job) => job.as_str(),
            Self::Unsupported(value) => value,
        }
    }
}

impl fmt::Display for OutboxEventType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Payload claimed for dispatch. Ownership and retry state stay in PostgreSQL.
#[derive(Clone, Debug, PartialEq)]
pub struct OutboxEvent {
    pub id: Uuid,
    pub event_type: OutboxEventType,
    pub aggregate_id: Uuid,
    pub payload: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewOutboxEvent {
    pub event_type: OutboxEventType,
    pub aggregate_id: Uuid,
    pub payload: Map<String, Value>,
}

impl NewOutboxEvent {
    pub fn empty(event_type: OutboxEventType, aggregate_id: Uuid) -> Self {
        Self {
            event_type,
            aggregate_id,
            payload: Map::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryResult {
    Pending,
    DeadLetter,
    NotOwned,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OutboxWorkerResult {
    pub claimed: u32,
    pub completed: u32,
    pub deferred: u32,
    pub retried: u32,
    pub dead_lettered: u32,
    pub purged: u64,
    pub purge_batches: u32,
    pub work_remaining: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchOutcome {
    Completed,
    Deferred,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DispatchFailure {
    pub code: &'static str,
    pub permanent: bool,
}

impl DispatchFailure {
    pub const fn transient(code: &'static str) -> Self {
        Self {
            code,
            permanent: false,
        }
    }

    pub const fn permanent(code: &'static str) -> Self {
        Self {
            code,
            permanent: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PurgeResult {
    pub purged: u64,
    pub batches: u32,
    pub work_remaining: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClaimWindow {
    pub now: OffsetDateTime,
    pub stale_before: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_known_types_and_keeps_unknown_types_explicit() {
        assert_eq!(
            OutboxEventType::parse("photo.delete".to_owned()),
            OutboxEventType::PhotoDelete
        );
        let unknown = OutboxEventType::parse("future.effect".to_owned());
        assert_eq!(unknown.as_str(), "future.effect");
        assert_eq!(
            unknown,
            OutboxEventType::Unsupported("future.effect".to_owned())
        );
    }
}
