use crate::identity::mobile::MobileActor;
use crate::localization::{Language, legal::LegalTranslations};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::SecondsFormat;
use uuid::Uuid;

use super::domain::{
    ConsentChange, ConsentState, LookingFor, PreferencesInput, PresenceInput, ProfileInput,
    ProfilePatch, PublicConsent, PublicModeration, PublicModerationState, PublicPreferences,
    PublicProfile, Sex, VersionedConsentChange, WriteOutcome,
};
use super::identity::{is_adult, normalize_firstname, strict_birthdate};
use super::legal::LegalDocumentCatalog;
use super::store::ProfileStore;
use crate::config::LegalConfig;
use crate::infra::postgres::DatabaseError;
use crate::moderation::text::TextModerator;
use crate::shared::clock::Clock;
use crate::shared::text::{FREE_TEXT_MAX_CHARS, javascript_trim};

const BIOGRAPHY_MAX_BYTES: usize = 2_000;

pub type ProfilePhotoUrlFuture<'provider> =
    Pin<Box<dyn Future<Output = Result<Option<String>, ()>> + Send + 'provider>>;

pub trait ProfilePhotoUrlProvider: Send + Sync {
    fn url_for_key(&self, object_key: Option<String>) -> ProfilePhotoUrlFuture<'_>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    InvalidProfile,
    IdentityLocked,
    ProfileNotFound,
    InvalidPreferences,
    PreferencesNotFound,
    InvalidPresence,
    PresenceUpdateLimited,
    InvalidConsentPayload,
    DocumentConflict,
    CatalogueIncomplete,
    RequiredConsentMissing,
    AccountNotFound,
    Database(DatabaseError),
    PhotoUrlUnavailable,
    ModerationUnavailable,
}

impl From<DatabaseError> for ProfileError {
    fn from(value: DatabaseError) -> Self {
        Self::Database(value)
    }
}

#[derive(Clone)]
pub struct ProfileService {
    store: Arc<dyn ProfileStore>,
    legal: LegalDocumentCatalog,
    clock: Arc<dyn Clock>,
    photo_urls: Arc<dyn ProfilePhotoUrlProvider>,
    moderator: TextModerator,
}

impl ProfileService {
    pub fn new(
        store: Arc<dyn ProfileStore>,
        legal: LegalConfig,
        clock: Arc<dyn Clock>,
        photo_urls: Arc<dyn ProfilePhotoUrlProvider>,
    ) -> Self {
        Self {
            store,
            legal: LegalDocumentCatalog::new(legal),
            clock,
            photo_urls,
            moderator: TextModerator,
        }
    }

    pub fn with_legal_translations(mut self, documents: LegalTranslations) -> Self {
        self.legal = self.legal.with_translations(documents);
        self
    }

    pub async fn profile(&self, user_id: Uuid) -> Result<PublicProfile, ProfileError> {
        let row = self
            .store
            .find_profile(user_id)
            .await?
            .ok_or(ProfileError::ProfileNotFound)?;
        let photo = self
            .photo_urls
            .url_for_key(row.photo_object_key.clone())
            .await
            .map_err(|()| ProfileError::PhotoUrlUnavailable)?;
        Ok(PublicProfile {
            user_id: row.user_id,
            firstname: row.firstname,
            birthdate: row.birthdate,
            sex_locked: row.sex_locked,
            sex: row.sex,
            bio: row.bio,
            photo,
            profile_answers: row.profile_answers,
            moderation: PublicModeration {
                bio: row
                    .bio_moderation_status
                    .map(|status| PublicModerationState {
                        status,
                        reasons: row.bio_moderation_reasons,
                    }),
                photo: row
                    .photo_moderation_status
                    .map(|status| PublicModerationState {
                        status,
                        reasons: row.photo_moderation_reasons,
                    }),
            },
        })
    }

    fn biography(&self, bio: Option<String>) -> Result<super::domain::Biography, ProfileError> {
        let bio = bio.map(|value| javascript_trim(&value).to_owned());
        if bio.as_ref().is_some_and(|value| {
            value.len() > BIOGRAPHY_MAX_BYTES || value.chars().count() > FREE_TEXT_MAX_CHARS
        }) {
            return Err(ProfileError::InvalidProfile);
        }
        let bio_moderation = bio
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(|value| self.moderator.analyze(value))
            .transpose()
            .map_err(|_| ProfileError::ModerationUnavailable)?;
        Ok(super::domain::Biography {
            value: bio,
            moderation: bio_moderation,
        })
    }

    pub async fn update_bio(
        &self,
        actor: MobileActor,
        bio: Option<String>,
    ) -> Result<(), ProfileError> {
        let patch = ProfilePatch::Biography(self.biography(bio)?);
        self.apply_write(self.store.patch_profile(actor, patch).await?)
    }

    pub async fn set_initial_sex(&self, actor: MobileActor, sex: Sex) -> Result<(), ProfileError> {
        self.apply_write(
            self.store
                .patch_profile(actor, ProfilePatch::InitialSex(sex))
                .await?,
        )
    }

    pub async fn update_profile(
        &self,
        actor: MobileActor,
        firstname: String,
        birthdate: String,
        sex: Option<Sex>,
        bio: Option<String>,
    ) -> Result<(), ProfileError> {
        let firstname = normalize_firstname(&firstname).ok_or(ProfileError::InvalidProfile)?;
        let birthdate = strict_birthdate(&birthdate).ok_or(ProfileError::InvalidProfile)?;
        if !is_adult(birthdate, self.clock.today_utc()) {
            return Err(ProfileError::InvalidProfile);
        }
        let super::domain::Biography {
            value: bio,
            moderation: bio_moderation,
        } = self.biography(bio)?;
        self.apply_write(
            self.store
                .upsert_profile(
                    actor,
                    ProfileInput {
                        firstname,
                        birthdate,
                        sex,
                        bio,
                        bio_moderation,
                    },
                )
                .await?,
        )
    }

    pub async fn preferences(&self, user_id: Uuid) -> Result<PublicPreferences, ProfileError> {
        self.store
            .find_preferences(user_id)
            .await?
            .map(Into::into)
            .ok_or(ProfileError::PreferencesNotFound)
    }

    pub async fn update_preferences(
        &self,
        actor: MobileActor,
        min_age: f64,
        max_age: f64,
        max_distance_km: f64,
        looking_for: LookingFor,
    ) -> Result<(), ProfileError> {
        if !valid_integer(min_age)
            || !valid_integer(max_age)
            || !valid_integer(max_distance_km)
            || min_age < 18.0
            || max_age < min_age
            || max_age > 99.0
            || !(1.0..=500.0).contains(&max_distance_km)
        {
            return Err(ProfileError::InvalidPreferences);
        }
        self.apply_write(
            self.store
                .upsert_preferences(
                    actor,
                    PreferencesInput {
                        min_age: min_age as i32,
                        max_age: max_age as i32,
                        max_distance_km: max_distance_km as i32,
                        looking_for,
                    },
                )
                .await?,
        )
    }

    pub async fn update_presence(
        &self,
        actor: MobileActor,
        latitude: f64,
        longitude: f64,
    ) -> Result<(), ProfileError> {
        if !latitude.is_finite()
            || !longitude.is_finite()
            || !(-90.0..=90.0).contains(&latitude)
            || !(-180.0..=180.0).contains(&longitude)
        {
            return Err(ProfileError::InvalidPresence);
        }
        let (latitude, longitude) = super::location::coarse_coordinates(latitude, longitude);
        self.apply_write(
            self.store
                .upsert_presence(
                    actor,
                    PresenceInput {
                        latitude,
                        longitude,
                        updated_at: self.clock.now(),
                    },
                )
                .await?,
        )
    }

    pub(super) async fn legal_documents(
        &self,
        language: Language,
    ) -> Result<Vec<super::domain::PublicLegalDocument>, ProfileError> {
        self.legal
            .documents(language, &self.store.publications().await?)
    }

    pub async fn consents_in(
        &self,
        user_id: Uuid,
        language: Language,
    ) -> Result<ConsentState, ProfileError> {
        let snapshot = self.store.consent_snapshot(user_id).await?;
        let documents = self.legal.documents(language, &snapshot.editions)?;
        let by_type = snapshot
            .records
            .into_iter()
            .map(|consent| (consent.consent_type, consent))
            .collect::<HashMap<_, _>>();
        let required_actions = documents
            .iter()
            .filter(|doc| doc.consent_type.is_non_withdrawable())
            .filter(|doc| {
                by_type.get(&doc.consent_type).is_none_or(|consent| {
                    !consent.granted || consent.document_version != doc.required_document_version
                })
            })
            .map(|doc| doc.consent_type)
            .collect::<Vec<_>>();
        let consents = documents
            .into_iter()
            .map(|document| {
                let consent_type = document.consent_type;
                let current = by_type.get(&consent_type);
                PublicConsent {
                    document_confirmed: current.is_some_and(|record| record.document_confirmed),
                    consent_type,
                    granted: current.is_some_and(|consent| consent.granted),
                    document_version: current.map(|consent| consent.document_version.clone()),
                    required_document_version: document.required_document_version,
                    document_url: document.document_url,
                    document_sha256: document.document_sha256,
                    document_date: document.document_date,
                    document_language: document.document_language,
                    accepted_document_language: current.map(|consent| consent.document_language),
                    updated_at: current.map(|consent| {
                        consent
                            .granted_at
                            .to_rfc3339_opts(SecondsFormat::Millis, true)
                    }),
                }
            })
            .collect();
        Ok(ConsentState {
            consents,
            onboarding_complete: required_actions.is_empty(),
            required_actions,
        })
    }

    pub async fn update_consents_in(
        &self,
        actor: crate::identity::AccountActor,
        changes: Vec<ConsentChange>,
        ip_address: String,
        user_agent: String,
        language: Language,
    ) -> Result<Option<ConsentState>, ProfileError> {
        let user_id = actor.user_id();
        let unique = changes
            .iter()
            .map(|change| change.consent_type)
            .collect::<HashSet<_>>();
        if changes.is_empty()
            || unique.len() != changes.len()
            || changes
                .iter()
                .any(|change| !change.granted && change.consent_type.is_non_withdrawable())
        {
            return Err(ProfileError::InvalidConsentPayload);
        }
        let withdrawals_only = changes.iter().all(|change| !change.granted);
        let documents = if withdrawals_only {
            Vec::new()
        } else {
            self.legal_documents(language).await?
        };
        let explicit = changes
            .iter()
            .any(|change| change.document_version.is_some() || change.document_language.is_some());
        let mut versioned = changes
            .into_iter()
            .map(|change| {
                if !change.granted {
                    return Ok(VersionedConsentChange {
                        consent_type: change.consent_type,
                        granted: false,
                        document_confirmed: false,
                        document_version: None,
                        document_language: language,
                    });
                }
                let document = documents
                    .iter()
                    .find(|d| d.consent_type == change.consent_type)
                    .ok_or(ProfileError::CatalogueIncomplete)?;
                if explicit
                    && change.granted
                    && (change.document_version.as_ref()
                        != Some(&document.required_document_version)
                        || change.document_language != Some(document.document_language))
                {
                    return Err(ProfileError::DocumentConflict);
                }
                Ok(VersionedConsentChange {
                    document_confirmed: explicit && change.granted,
                    consent_type: change.consent_type,
                    granted: change.granted,
                    document_version: Some(document.required_document_version.clone()),
                    document_language: document.document_language,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Cross-account batches take publication locks in the same order.
        versioned.sort_by_key(|item| item.consent_type.as_str());
        if !self
            .store
            .record_consents(actor, versioned, ip_address, user_agent)
            .await?
        {
            return Err(ProfileError::AccountNotFound);
        }
        match self.consents_in(user_id, language).await {
            Ok(state) => Ok(Some(state)),
            // The withdrawal is already committed. Never synthesize a catalogue
            // or report a failed write solely because read-back failed.
            Err(ProfileError::CatalogueIncomplete | ProfileError::Database(_))
                if withdrawals_only =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn apply_write(&self, outcome: WriteOutcome) -> Result<(), ProfileError> {
        match outcome {
            WriteOutcome::ProfileNotFound => Err(ProfileError::ProfileNotFound),
            WriteOutcome::Updated => Ok(()),
            WriteOutcome::IdentityLocked => Err(ProfileError::IdentityLocked),
            WriteOutcome::AccountNotFound => Err(ProfileError::AccountNotFound),
            WriteOutcome::RequiredConsentMissing => Err(ProfileError::RequiredConsentMissing),
            WriteOutcome::PresenceUpdateLimited => Err(ProfileError::PresenceUpdateLimited),
        }
    }
}

fn valid_integer(value: f64) -> bool {
    value.is_finite()
        && value.fract() == 0.0
        && value >= i32::MIN as f64
        && value <= i32::MAX as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_json_numbers_that_are_mathematical_integers() {
        assert!(valid_integer(25.0));
        assert!(!valid_integer(25.5));
        assert!(!valid_integer(f64::INFINITY));
    }
}
