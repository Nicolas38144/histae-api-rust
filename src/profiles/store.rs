use crate::identity::mobile::MobileActor;
use std::future::Future;
use std::pin::Pin;

use uuid::Uuid;

use super::domain::{
    ConsentRecord, Preferences, PreferencesInput, PresenceInput, ProfileInput, ProfilePatch,
    ProfileRecord, VersionedConsentChange, WriteOutcome,
};
use crate::infra::postgres::DatabaseError;

pub type ProfileStoreFuture<'store, T> =
    Pin<Box<dyn Future<Output = Result<T, DatabaseError>> + Send + 'store>>;

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct LegalTranslation {
    pub language: crate::localization::Language,
    pub url: String,
    pub sha256: String,
}

pub struct PublishedEdition {
    pub translations: Vec<LegalTranslation>,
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
    fn patch_profile(
        &self,
        actor: MobileActor,
        patch: ProfilePatch,
    ) -> ProfileStoreFuture<'_, WriteOutcome>;
    fn upsert_profile(
        &self,
        actor: MobileActor,
        input: ProfileInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome>;
    fn find_preferences(&self, user_id: Uuid) -> ProfileStoreFuture<'_, Option<Preferences>>;
    fn upsert_preferences(
        &self,
        actor: MobileActor,
        input: PreferencesInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome>;
    fn upsert_presence(
        &self,
        actor: MobileActor,
        input: PresenceInput,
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
