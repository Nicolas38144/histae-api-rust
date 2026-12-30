use time::OffsetDateTime;
use uuid::Uuid;

use super::{StoreAccount, StoreFuture, StoreProvider, StoreSnapshot};

pub type PurchaseReference = (StoreProvider, String, Option<Uuid>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreJob {
    Notification,
    Reconciliation,
    Acknowledgement,
}

/// Persistence required by native billing use cases. Provider calls never run
/// while a database transaction or an ownership lock is held.
pub trait StorePersistence: Send + Sync {
    fn observed_at(&self) -> StoreFuture<'_, OffsetDateTime>;
    fn purchase_account(
        &self,
        user: crate::identity::mobile::MobileActor,
    ) -> StoreFuture<'_, StoreAccount>;
    fn apply(
        &self,
        snapshot: StoreSnapshot,
        reference: String,
        expected_user: Option<Uuid>,
        observed_at: OffsetDateTime,
    ) -> StoreFuture<'_, Option<Uuid>>;
    fn receive(
        &self,
        provider: StoreProvider,
        event_id: String,
        reference: Option<String>,
    ) -> StoreFuture<'_, ()>;
    fn reference(&self, id: Uuid, job: StoreJob) -> StoreFuture<'_, Option<PurchaseReference>>;
    fn complete_notification(&self, id: Uuid) -> StoreFuture<'_, ()>;
    fn acknowledged(&self, id: Uuid) -> StoreFuture<'_, ()>;
}
