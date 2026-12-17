use crate::identity::mobile::MobileActor;
use std::future::Future;
use std::pin::Pin;

use uuid::Uuid;

use super::domain::{
    ConsentRecord, Preferences, PreferencesInput, PresenceInput, ProfileInput, ProfileRecord,
    VersionedConsentChange, WriteOutcome,
};
use crate::config::LegalConfig;
use crate::infra::postgres::DatabaseError;

pub type ProfileStoreFuture<'store, T> =
    Pin<Box<dyn Future<Output = Result<T, DatabaseError>> + Send + 'store>>;

pub struct PublishedEdition {
    pub kind: super::domain::ConsentType,
    pub version: String,
    pub date: Option<chrono::NaiveDate>,
}

#[derive(Default)]
pub struct ConsentSnapshot {
    pub editions: Vec<PublishedEdition>,
    pub records: Vec<ConsentRecord>,
}

pub trait ProfileStore: Send + Sync {
    fn publications(&self) -> ProfileStoreFuture<'_, Vec<PublishedEdition>>;

    fn find_profile(&self, user_id: Uuid) -> ProfileStoreFuture<'_, Option<ProfileRecord>>;
    fn upsert_profile(
        &self,
        actor: MobileActor,
        input: ProfileInput,
        legal: LegalConfig,
    ) -> ProfileStoreFuture<'_, WriteOutcome>;
    fn find_preferences(&self, user_id: Uuid) -> ProfileStoreFuture<'_, Option<Preferences>>;
    fn upsert_preferences(
        &self,
        actor: MobileActor,
        input: PreferencesInput,
        legal: LegalConfig,
    ) -> ProfileStoreFuture<'_, WriteOutcome>;
    fn upsert_presence(
        &self,
        actor: MobileActor,
        input: PresenceInput,
        legal: LegalConfig,
    ) -> ProfileStoreFuture<'_, WriteOutcome>;
    fn consent_snapshot(&self, user_id: Uuid) -> ProfileStoreFuture<'_, ConsentSnapshot>;
    fn record_consents(
        &self,
        actor: crate::identity::AccountActor,
        changes: Vec<VersionedConsentChange>,
        ip_address: String,
        user_agent: String,
    ) -> ProfileStoreFuture<'_, bool>;
}
