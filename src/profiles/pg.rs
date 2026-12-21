#[cfg(feature = "webauthn-probe")]
mod content;

use crate::identity::mobile::MobileActor;
use chrono::NaiveDate;
use serde_json::Value;
use sqlx::{PgConnection, Row as _};
use uuid::Uuid;

use super::domain::{
    ConsentRecord, ConsentType, LookingFor, ModerationReason, ModerationStatus, Preferences,
    PreferencesInput, PresenceInput, ProfileInput, ProfilePatch, ProfileRecord, Sex,
    VersionedConsentChange, WriteOutcome,
};
use crate::infra::postgres::{Database, DatabaseError, map_sqlx_error};

use super::store::{
    ConsentSnapshot, LegalTranslation, ProfileStore, ProfileStoreFuture, PublishedEdition,
};

#[derive(Clone)]
pub struct PgProfileRepository {
    database: Database,
}

impl PgProfileRepository {
    pub fn new(database: Database) -> Self {
        Self { database }
    }

    #[cfg(feature = "webauthn-probe")]
    pub(super) async fn archived_editions(
        &self,
    ) -> Result<Vec<super::legal::Edition>, DatabaseError> {
        let rows: Vec<(String, String, sqlx::types::Json<Vec<LegalTranslation>>)> = sqlx::query_as(
            "SELECT consent_type, document_version,
                    jsonb_agg(jsonb_build_object('language',document_language,'url',document_url,'sha256',document_sha256) ORDER BY document_language)
             FROM public.legal_translation GROUP BY consent_type,document_version
             HAVING count(*)=4 ORDER BY consent_type,document_version",
        )
        .fetch_all(self.database.pool())
        .await
        .map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(|(kind, version, translations)| {
                Ok(super::legal::Edition {
                    consent_type: ConsentType::parse(&kind).ok_or(DatabaseError::QueryFailed)?,
                    version,
                    translations: translations.0,
                })
            })
            .collect()
    }

    #[cfg(feature = "webauthn-probe")]
    pub(super) async fn admin_editions(
        &self,
        actor: &crate::identity::admin::service::AuthenticatedAdmin,
    ) -> Result<Vec<super::publication::AdminEdition>, DatabaseError> {
        let query = sqlx::query_as(
            "SELECT kind,active,dated,review,explicit_mode,item FROM public.fct_legal_overview($1,$2,$3)",
        )
        .bind(actor.user_id)
        .bind(actor.session_id)
        .bind(actor.credential_id);
        let permit = crate::identity::admin::guard::Permit::new(actor, None);
        self.database
            .transaction(move |connection| {
                Box::pin(async move {
                    permit.check(connection).await?;
                    query.fetch_all(connection).await.map_err(map_sqlx_error)
                })
            })
            .await
    }

    #[cfg(feature = "webauthn-probe")]
    pub(super) async fn change_mode(
        &self,
        actor: &crate::identity::admin::service::AuthenticatedAdmin,
        recent_ms: i64,
        body: &super::publication::ModeChange,
    ) -> Result<String, DatabaseError> {
        let query = sqlx::query_scalar(
            "SELECT public.fct_change_legal_mode($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(actor.user_id)
        .bind(actor.session_id)
        .bind(actor.credential_id)
        .bind(recent_ms)
        .bind(body.consent_type.as_str())
        .bind(body.expected_version.clone())
        .bind(body.expected_require_explicit)
        .bind(body.require_explicit)
        .bind(body.reason.trim().to_owned())
        .bind(body.confirm_disable);
        self.database
            .transaction(move |connection| {
                Box::pin(async move { query.fetch_one(connection).await.map_err(map_sqlx_error) })
            })
            .await
    }

    #[cfg(feature = "webauthn-probe")]
    pub(super) async fn legal_history(
        &self,
        actor: &crate::identity::admin::service::AuthenticatedAdmin,
        source: super::publication::HistorySource,
        cursor: Option<String>,
        size: i32,
    ) -> Result<Vec<(Value, String)>, DatabaseError> {
        use super::publication::HistorySource;
        let query = match source {
            HistorySource::Global(corrections) => sqlx::query_as(
                "SELECT entry,sort_key FROM public.fct_legal_history($1,$2,$3,$4,$5,$6)",
            )
            .bind(actor.user_id)
            .bind(actor.session_id)
            .bind(actor.credential_id)
            .bind(corrections),
            HistorySource::Document { slug, section } => sqlx::query_as(
                "SELECT entry,sort_key FROM public.fct_legal_document_history($1,$2,$3,$4,$5,$6,$7)",
            )
            .bind(actor.user_id)
            .bind(actor.session_id)
            .bind(actor.credential_id)
            .bind(slug)
            .bind(section),
        }
        .bind(cursor)
        .bind(size);
        let permit = crate::identity::admin::guard::Permit::new(actor, None);
        self.database
            .transaction(move |connection| {
                Box::pin(async move {
                    // Report a concurrent revocation as an authentication failure,
                    // before the restricted history function checks its own ACL.
                    permit.check(connection).await?;
                    query.fetch_all(connection).await.map_err(map_sqlx_error)
                })
            })
            .await
    }

    #[cfg(feature = "webauthn-probe")]
    pub(super) async fn update_review_reference(
        &self,
        actor: &crate::identity::admin::service::AuthenticatedAdmin,
        recent_ms: i64,
        body: &super::publication::ReviewReferenceUpdate,
    ) -> Result<String, DatabaseError> {
        let query = sqlx::query_scalar(
            "SELECT public.fct_update_legal_review_reference($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(actor.user_id)
        .bind(actor.session_id)
        .bind(actor.credential_id)
        .bind(recent_ms)
        .bind(body.consent_type.as_str())
        .bind(body.expected_version.clone())
        .bind(body.expected_review_reference.clone())
        .bind(body.review_reference.clone());
        self.database
            .transaction(move |connection| {
                Box::pin(async move { query.fetch_one(connection).await.map_err(map_sqlx_error) })
            })
            .await
    }

    #[cfg(feature = "webauthn-probe")]
    pub(super) async fn publish_document(
        &self,
        actor: &crate::identity::admin::service::AuthenticatedAdmin,
        recent_ms: i64,
        body: &super::publication::Publication,
    ) -> Result<String, DatabaseError> {
        // Keep the original SQL guards and recheck after all audit writes, before commit.
        let query = sqlx::query_scalar(
            "SELECT public.fct_publish_legal_document($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(actor.user_id)
        .bind(actor.session_id)
        .bind(actor.credential_id)
        .bind(recent_ms)
        .bind(body.consent_type.as_str())
        .bind(body.expected_version.clone())
        .bind(body.document_version.clone())
        .bind(body.document_date)
        .bind(body.review_reference.clone());
        self.database
            .transaction(move |connection| {
                Box::pin(async move { query.fetch_one(connection).await.map_err(map_sqlx_error) })
            })
            .await
    }
}

impl ProfileStore for PgProfileRepository {
    fn publications(&self) -> ProfileStoreFuture<'_, Vec<PublishedEdition>> {
        Box::pin(async move {
            let rows = sqlx::query_as::<_, (String, String, Option<NaiveDate>, sqlx::types::Json<Vec<LegalTranslation>>)>(
                "SELECT p.consent_type,p.document_version,p.document_date,coalesce((SELECT jsonb_agg(jsonb_build_object('language',t.document_language,'url',t.document_url,'sha256',t.document_sha256) ORDER BY t.document_language)
                    FROM public.legal_translation t WHERE t.consent_type=p.consent_type AND t.document_version=p.document_version),'[]'::jsonb) FROM public.legal_publication p",
            )
            .fetch_all(self.database.pool())
            .await
            .map_err(map_sqlx_error)?;
            rows.into_iter()
                .map(|(name, version, date, translations)| {
                    Ok(PublishedEdition {
                        translations: translations.0,
                        kind: ConsentType::parse(&name).ok_or(DatabaseError::QueryFailed)?,
                        version,
                        date,
                    })
                })
                .collect()
        })
    }

    fn find_profile(&self, user_id: Uuid) -> ProfileStoreFuture<'_, Option<ProfileRecord>> {
        Box::pin(async move {
            let mut connection = self.database.acquire().await?;
            let row = sqlx::query(
                r#"
                SELECT profile.user_id, profile.firstname, profile.birthdate, profile.sex,
                    profile.sex_locked, profile.bio, photo.object_key AS photo,
                    bio_moderation.status AS bio_moderation_status,
                    bio_moderation.reason_codes AS bio_moderation_reasons,
                    photo_moderation.status AS photo_moderation_status,
                    photo_moderation.reason_codes AS photo_moderation_reasons,
                    COALESCE(answers.items, '[]'::jsonb) AS profile_answers
                FROM user_profile AS profile
                JOIN user_account AS account ON account.user_id = profile.user_id
                LEFT JOIN user_photo AS photo
                    ON photo.user_id = profile.user_id AND photo.status = 'ready'
                LEFT JOIN content_moderation_case AS bio_moderation
                    ON bio_moderation.bio_user_id = profile.user_id
                LEFT JOIN content_moderation_case AS photo_moderation
                    ON photo_moderation.photo_id = photo.id
                LEFT JOIN LATERAL (
                    SELECT jsonb_agg(jsonb_build_object(
                        'question_id', answer.question_id,
                        'code', question.code,
                        'question', question.prompt,
                        'answer', answer.answer,
                        'position', answer.position,
                        'moderation_status', moderation.status,
                        'moderation_reasons', moderation.reason_codes
                    ) ORDER BY answer.position) AS items
                    FROM user_profile_answer AS answer
                    JOIN profile_question AS question ON question.id = answer.question_id
                    JOIN content_moderation_case AS moderation
                        ON moderation.profile_answer_id = answer.id
                    WHERE answer.user_id = profile.user_id
                ) AS answers ON true
                WHERE profile.user_id = $1 AND account.deleted_at IS NULL
                "#,
            )
            .bind(user_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
            row.map(profile_from_row).transpose()
        })
    }

    fn patch_profile(
        &self,
        actor: MobileActor,
        patch: ProfilePatch,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        let user_id = actor.user_id;
        Box::pin(async move {
            self.database
                .transaction(move |connection| {
                    Box::pin(async move {
                        let sensitive = matches!(patch, ProfilePatch::InitialSex(_))
                            .then_some(ConsentType::SensitiveDataConsent);
                        let lock = lock_legal_choices(connection, actor, sensitive).await?;
                        if lock != WriteOutcome::Updated {
                            return Ok(lock);
                        }
                        match patch {
                            ProfilePatch::InitialSex(sex) => {
                                let result = sqlx::query(
                                    "UPDATE user_profile SET sex=$2, sex_locked=true
                                 WHERE user_id=$1 AND NOT sex_locked AND sex IS NULL",
                                )
                                .bind(user_id)
                                .bind(sex.as_str())
                                .execute(&mut *connection)
                                .await
                                .map_err(map_sqlx_error)?;
                                if result.rows_affected() != 1 {
                                    // A missing profile must not be reported as a locked identity.
                                    let exists: bool = sqlx::query_scalar(
                                        "SELECT EXISTS(SELECT FROM user_profile WHERE user_id=$1)",
                                    )
                                    .bind(user_id)
                                    .fetch_one(&mut *connection)
                                    .await
                                    .map_err(map_sqlx_error)?;
                                    return Ok(if exists {
                                        WriteOutcome::IdentityLocked
                                    } else {
                                        WriteOutcome::ProfileNotFound
                                    });
                                }
                            }
                            ProfilePatch::Biography(bio) => {
                                let old: Option<Option<String>> = sqlx::query_scalar(
                                    "SELECT bio FROM user_profile WHERE user_id=$1 FOR UPDATE",
                                )
                                .bind(user_id)
                                .fetch_optional(&mut *connection)
                                .await
                                .map_err(map_sqlx_error)?;
                                let Some(old) = old else {
                                    return Ok(WriteOutcome::ProfileNotFound);
                                };
                                sqlx::query("UPDATE user_profile SET bio=$2 WHERE user_id=$1")
                                    .bind(user_id)
                                    .bind(&bio.value)
                                    .execute(&mut *connection)
                                    .await
                                    .map_err(map_sqlx_error)?;
                                moderate_bio(connection, user_id, old, bio.value, bio.moderation)
                                    .await?;
                            }
                        }
                        Ok(WriteOutcome::Updated)
                    })
                })
                .await
        })
    }

    fn upsert_profile(
        &self,
        actor: MobileActor,
        input: ProfileInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        let user_id = actor.user_id;
        Box::pin(async move {
            self.database
                .transaction(move |connection| {
                    Box::pin(async move {
                        let sensitive = input.sex.map(|_| ConsentType::SensitiveDataConsent);
                        let lock = lock_legal_choices(connection, actor, sensitive).await?;
                        if lock != WriteOutcome::Updated {
                            return Ok(lock);
                        }
                        let current = sqlx::query_as::<
                            _,
                            (String, NaiveDate, Option<String>, Option<String>),
                        >(
                            "SELECT firstname, birthdate, sex, bio FROM user_profile
                             WHERE user_id = $1 FOR UPDATE",
                        )
                        .bind(user_id)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        if let Some((firstname, birthdate, sex, _)) = &current {
                            if firstname != &input.firstname
                                || *birthdate != input.birthdate
                                || sex.as_deref() != input.sex.map(Sex::as_str)
                            {
                                return Ok(WriteOutcome::IdentityLocked);
                            }
                        }
                        let current_bio = current.and_then(|(_, _, _, bio)| bio);
                        let result = sqlx::query(
                            r#"
                            INSERT INTO user_profile (user_id, firstname, birthdate, sex, bio)
                            VALUES ($1, $2, $3, $4, $5)
                            ON CONFLICT (user_id) DO UPDATE SET
                                bio = EXCLUDED.bio
                            "#,
                        )
                        .bind(user_id)
                        .bind(&input.firstname)
                        .bind(input.birthdate)
                        .bind(input.sex.map(Sex::as_str))
                        .bind(&input.bio)
                        .execute(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        if result.rows_affected() == 0 {
                            return Ok(WriteOutcome::AccountNotFound);
                        }
                        moderate_bio(
                            connection,
                            user_id,
                            current_bio,
                            input.bio,
                            input.bio_moderation,
                        )
                        .await?;
                        Ok(WriteOutcome::Updated)
                    })
                })
                .await
        })
    }

    fn find_preferences(&self, user_id: Uuid) -> ProfileStoreFuture<'_, Option<Preferences>> {
        Box::pin(async move {
            let mut connection = self.database.acquire().await?;
            let row = sqlx::query(
                r#"
                SELECT preferences.user_id, preferences.min_age, preferences.max_age,
                    preferences.max_distance_km, preferences.looking_for
                FROM user_preferences AS preferences
                JOIN user_account AS account ON account.user_id = preferences.user_id
                WHERE preferences.user_id = $1 AND account.deleted_at IS NULL
                "#,
            )
            .bind(user_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                let looking_for: String = row.try_get("looking_for").map_err(map_sqlx_error)?;
                Ok(Preferences {
                    user_id: row.try_get("user_id").map_err(map_sqlx_error)?,
                    min_age: row.try_get("min_age").map_err(map_sqlx_error)?,
                    max_age: row.try_get("max_age").map_err(map_sqlx_error)?,
                    max_distance_km: row.try_get("max_distance_km").map_err(map_sqlx_error)?,
                    looking_for: LookingFor::parse(&looking_for)
                        .ok_or(DatabaseError::QueryFailed)?,
                })
            })
            .transpose()
        })
    }

    fn upsert_preferences(
        &self,
        actor: MobileActor,
        input: PreferencesInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        let user_id = actor.user_id;
        Box::pin(async move {
            self.database
                .transaction(move |connection| {
                    Box::pin(async move {
                        let lock = lock_legal_choices(
                            connection,
                            actor,
                            Some(ConsentType::SensitiveDataConsent),
                        )
                        .await?;
                        if lock != WriteOutcome::Updated {
                            return Ok(lock);
                        }
                        sqlx::query(
                            r#"
                            INSERT INTO user_preferences (
                                user_id, min_age, max_age, max_distance_km, looking_for
                            ) VALUES ($1, $2, $3, $4, $5)
                            ON CONFLICT (user_id) DO UPDATE SET
                                min_age = EXCLUDED.min_age,
                                max_age = EXCLUDED.max_age,
                                max_distance_km = EXCLUDED.max_distance_km,
                                looking_for = EXCLUDED.looking_for
                            "#,
                        )
                        .bind(user_id)
                        .bind(input.min_age)
                        .bind(input.max_age)
                        .bind(input.max_distance_km)
                        .bind(input.looking_for.as_str())
                        .execute(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        Ok(WriteOutcome::Updated)
                    })
                })
                .await
        })
    }

    fn upsert_presence(
        &self,
        actor: MobileActor,
        input: PresenceInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        let user_id = actor.user_id;
        Box::pin(async move {
            let (latitude, longitude) =
                super::location::coarse_coordinates(input.latitude, input.longitude);
            self.database
                .transaction(move |connection| {
                    Box::pin(async move {
                        let lock = lock_legal_choices(
                            connection,
                            actor,
                            Some(ConsentType::LocationConsent),
                        )
                        .await?;
                        if lock != WriteOutcome::Updated {
                            return Ok(lock);
                        }
                        let result = sqlx::query(
                            r#"
                            INSERT INTO user_presence (
                                user_id, latitude, longitude, is_location_fresh, updated_at,
                                location_changed_at
                            ) VALUES ($1, ($2::double precision)::numeric,
                                ($3::double precision)::numeric, true, $4, $4)
                            ON CONFLICT (user_id) DO UPDATE SET
                                location_changed_at = CASE
                                    WHEN (user_presence.latitude, user_presence.longitude)
                                        IS NOT DISTINCT FROM (EXCLUDED.latitude, EXCLUDED.longitude)
                                    THEN user_presence.location_changed_at ELSE EXCLUDED.updated_at END,
                                latitude = EXCLUDED.latitude,
                                longitude = EXCLUDED.longitude,
                                is_location_fresh = EXCLUDED.is_location_fresh,
                                updated_at = EXCLUDED.updated_at
                            WHERE (user_presence.latitude, user_presence.longitude)
                                    IS NOT DISTINCT FROM (EXCLUDED.latitude, EXCLUDED.longitude)
                                OR user_presence.latitude IS NULL OR user_presence.longitude IS NULL
                                OR user_presence.location_changed_at <= EXCLUDED.updated_at
                                    - make_interval(secs => $5::double precision)
                            "#,
                        )
                        .bind(user_id)
                        .bind(latitude)
                        .bind(longitude)
                        .bind(input.updated_at)
                        .bind(super::location::LOCATION_CHANGE_INTERVAL_SECONDS as f64)
                        .execute(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        Ok(if result.rows_affected() == 1 {
                            WriteOutcome::Updated
                        } else {
                            WriteOutcome::PresenceUpdateLimited
                        })
                    })
                })
                .await
        })
    }

    fn consent_snapshot(&self, user_id: Uuid) -> ProfileStoreFuture<'_, ConsentSnapshot> {
        Box::pin(async move {
            // The four published editions and the latest decisions must share a
            // statement snapshot, including documents with no decision yet.
            let rows = sqlx::query(
                "SELECT consent_type, p.document_version AS published_version, p.document_date,
                        coalesce((SELECT jsonb_agg(jsonb_build_object('language',t.document_language,'url',t.document_url,'sha256',t.document_sha256) ORDER BY t.document_language)
                    FROM public.legal_translation t WHERE t.consent_type=p.consent_type AND t.document_version=p.document_version),'[]'::jsonb) AS translations,
                        c.granted, c.document_version, c.document_language, c.document_confirmed, c.granted_at
                 FROM (SELECT DISTINCT ON (consent_type) consent_type, granted, document_version,
                            document_language, document_confirmed, granted_at
                       FROM user_consent WHERE user_id=$1
                       ORDER BY consent_type, event_sequence DESC) c
                 FULL JOIN (SELECT consent_type,document_version,document_date
                            FROM public.legal_publication) p USING (consent_type)"
            ).bind(user_id).fetch_all(self.database.pool()).await.map_err(map_sqlx_error)?;
            let mut snapshot = ConsentSnapshot::default();
            for row in rows {
                let name: &str = row.try_get("consent_type").map_err(map_sqlx_error)?;
                let kind = ConsentType::parse(name).ok_or(DatabaseError::QueryFailed)?;
                if let Some(version) = row.try_get("published_version").map_err(map_sqlx_error)? {
                    snapshot.editions.push(PublishedEdition {
                        translations: row
                            .try_get::<sqlx::types::Json<Vec<LegalTranslation>>, _>("translations")
                            .map_err(map_sqlx_error)?
                            .0,
                        kind,
                        version,
                        date: row.try_get("document_date").map_err(map_sqlx_error)?,
                    });
                }
                if let Some(granted) = row.try_get("granted").map_err(map_sqlx_error)? {
                    snapshot.records.push(ConsentRecord {
                        consent_type: kind,
                        granted,
                        document_confirmed: row
                            .try_get("document_confirmed")
                            .map_err(map_sqlx_error)?,
                        document_version: row
                            .try_get("document_version")
                            .map_err(map_sqlx_error)?,
                        document_language: crate::localization::Language::parse(
                            row.try_get("document_language").map_err(map_sqlx_error)?,
                        )
                        .ok_or(DatabaseError::QueryFailed)?,
                        granted_at: row.try_get("granted_at").map_err(map_sqlx_error)?,
                    });
                }
            }
            Ok(snapshot)
        })
    }

    fn record_consents(
        &self,
        actor: crate::identity::AccountActor,
        changes: Vec<VersionedConsentChange>,
        ip_address: String,
        user_agent: String,
    ) -> ProfileStoreFuture<'_, bool> {
        let user_id = actor.user_id();
        Box::pin(async move {
            self.database
                .transaction(move |connection| {
                    Box::pin(async move {
                        let account: Option<Uuid> = sqlx::query_scalar(
                            r#"
                            SELECT user_id FROM user_account
                            WHERE user_id = $1 AND deleted_at IS NULL AND NOT is_banned
                            FOR UPDATE
                            "#,
                        )
                        .bind(user_id)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        if account.is_none() {
                            return Ok(false);
                        }
                        crate::identity::pg_guards::lock_account_session(connection, &actor)
                            .await?;
                        for change in changes.iter().filter(|item| item.granted) {
                            let current: bool =
                                sqlx::query_scalar("SELECT fct_confirm_publication($1,$2,$3)")
                                    .bind(change.consent_type.as_str())
                                    .bind(&change.document_version)
                                    .bind(change.document_confirmed)
                                    .fetch_one(&mut *connection)
                                    .await
                                    .map_err(map_sqlx_error)?;
                            if !current {
                                return Err(DatabaseError::LegalDocumentConflict);
                            }
                        }
                        for change in changes {
                            save_consent(connection, user_id, change, &ip_address, &user_agent)
                                .await?;
                        }
                        Ok(true)
                    })
                })
                .await
        })
    }
}

/// The account is locked and all positive decisions have been checked before
/// the first change. A withdrawal never depends on a publication.
async fn save_consent(
    connection: &mut PgConnection,
    user_id: Uuid,
    change: VersionedConsentChange,
    ip_address: &str,
    user_agent: &str,
) -> Result<(), DatabaseError> {
    let kind = change.consent_type;
    let ip = (!ip_address.is_empty()).then_some(ip_address);
    let agent = (!user_agent.is_empty()).then_some(user_agent);
    if !change.granted {
        if kind.is_non_withdrawable() {
            return Err(DatabaseError::LegalDocumentConflict);
        }
        // Only an active proof can supply the edition. Replays produce no event.
        sqlx::query(
            "WITH withdrawn AS (
                UPDATE user_consent SET withdrawn_at=clock_timestamp()
                WHERE user_id=$1 AND consent_type=$2 AND granted AND withdrawn_at IS NULL
                RETURNING user_id,consent_type,document_version,document_language,withdrawn_at
             )
             INSERT INTO user_consent(user_id,consent_type,granted,document_version,document_language,
                document_confirmed,ip_address,user_agent,granted_at,withdrawn_at)
             SELECT user_id,consent_type,false,document_version,document_language,false,$3,$4,
                    withdrawn_at,withdrawn_at FROM withdrawn"
        ).bind(user_id).bind(kind.as_str()).bind(ip).bind(agent)
         .execute(&mut *connection).await.map_err(map_sqlx_error)?;
        if kind == ConsentType::SensitiveDataConsent {
            sqlx::query(
                "UPDATE user_profile SET sex = NULL WHERE user_id = $1 AND sex IS NOT NULL",
            )
            .bind(user_id)
            .execute(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
            sqlx::query("DELETE FROM user_preferences WHERE user_id = $1")
                .bind(user_id)
                .execute(&mut *connection)
                .await
                .map_err(map_sqlx_error)?;
        }
        if kind == ConsentType::LocationConsent {
            sqlx::query("DELETE FROM user_presence WHERE user_id = $1")
                .bind(user_id)
                .execute(&mut *connection)
                .await
                .map_err(map_sqlx_error)?;
        }
        return Ok(());
    }

    let version = change
        .document_version
        .as_deref()
        .ok_or(DatabaseError::LegalDocumentConflict)?;
    let language = change.document_language.as_str();
    // Legacy clients must not downgrade an existing explicit confirmation.
    let unchanged: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM user_consent
          WHERE user_id=$1 AND consent_type=$2 AND granted AND withdrawn_at IS NULL
            AND document_version=$3 AND (NOT $4 OR (document_confirmed AND document_language=$5)))",
    )
    .bind(user_id)
    .bind(kind.as_str())
    .bind(version)
    .bind(change.document_confirmed)
    .bind(language)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if unchanged {
        return Ok(());
    }
    sqlx::query(
        "UPDATE user_consent SET withdrawn_at=clock_timestamp()
         WHERE user_id=$1 AND consent_type=$2 AND granted AND withdrawn_at IS NULL",
    )
    .bind(user_id)
    .bind(kind.as_str())
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO user_consent(user_id,consent_type,granted,document_version,
            ip_address,user_agent,document_language,document_confirmed,granted_at)
         VALUES ($1,$2,true,$3,$4,$5,$6,$7,clock_timestamp())",
    )
    .bind(user_id)
    .bind(kind.as_str())
    .bind(version)
    .bind(ip)
    .bind(agent)
    .bind(language)
    .bind(change.document_confirmed)
    .execute(connection)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn lock_legal_choices(
    connection: &mut PgConnection,
    actor: MobileActor,
    sensitive: Option<ConsentType>,
) -> Result<WriteOutcome, DatabaseError> {
    let user_id = actor.user_id;
    let account: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT user_id FROM user_account
        WHERE user_id = $1 AND deleted_at IS NULL AND NOT is_banned
        FOR UPDATE
        "#,
    )
    .bind(user_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if account.is_none() {
        return Ok(WriteOutcome::AccountNotFound);
    }
    crate::identity::pg_guards::lock_session(connection, actor).await?;
    let mut required = ConsentType::ONBOARDING.to_vec();
    if let Some(sensitive) = sensitive {
        required.push(sensitive);
    }
    let names = required
        .iter()
        .map(|consent| consent.as_str())
        .collect::<Vec<_>>();
    crate::identity::pg_guards::lock_publications(connection).await?;
    let present: bool = sqlx::query_scalar(
        "SELECT count(*) = cardinality($2::text[])
         FROM user_consent c JOIN public.legal_publication p USING (consent_type,document_version)
         WHERE c.user_id=$1 AND c.consent_type=ANY($2) AND c.granted AND c.withdrawn_at IS NULL",
    )
    .bind(user_id)
    .bind(names)
    .fetch_one(connection)
    .await
    .map_err(map_sqlx_error)?;
    if !present {
        return Ok(WriteOutcome::RequiredConsentMissing);
    }
    Ok(WriteOutcome::Updated)
}

fn profile_from_row(row: sqlx::postgres::PgRow) -> Result<ProfileRecord, DatabaseError> {
    let sex = row
        .try_get::<Option<String>, _>("sex")
        .map_err(map_sqlx_error)?
        .map(|value| Sex::parse(&value).ok_or(DatabaseError::QueryFailed))
        .transpose()?;
    let answers: Value = row.try_get("profile_answers").map_err(map_sqlx_error)?;
    let profile_answers = answers
        .as_array()
        .cloned()
        .ok_or(DatabaseError::QueryFailed)?;
    Ok(ProfileRecord {
        user_id: row.try_get("user_id").map_err(map_sqlx_error)?,
        firstname: row.try_get("firstname").map_err(map_sqlx_error)?,
        birthdate: row
            .try_get::<NaiveDate, _>("birthdate")
            .map_err(map_sqlx_error)?,
        sex,
        sex_locked: row.try_get("sex_locked").map_err(map_sqlx_error)?,
        bio: row.try_get("bio").map_err(map_sqlx_error)?,
        photo_object_key: row.try_get("photo").map_err(map_sqlx_error)?,
        profile_answers,
        bio_moderation_status: parse_optional_status(
            row.try_get("bio_moderation_status")
                .map_err(map_sqlx_error)?,
        )?,
        bio_moderation_reasons: parse_reasons(
            row.try_get("bio_moderation_reasons")
                .map_err(map_sqlx_error)?,
        )?,
        photo_moderation_status: parse_optional_status(
            row.try_get("photo_moderation_status")
                .map_err(map_sqlx_error)?,
        )?,
        photo_moderation_reasons: parse_reasons(
            row.try_get("photo_moderation_reasons")
                .map_err(map_sqlx_error)?,
        )?,
    })
}

fn parse_optional_status(value: Option<String>) -> Result<Option<ModerationStatus>, DatabaseError> {
    value
        .map(|value| ModerationStatus::parse(&value).ok_or(DatabaseError::QueryFailed))
        .transpose()
}

fn parse_reasons(values: Option<Vec<String>>) -> Result<Vec<ModerationReason>, DatabaseError> {
    values
        .unwrap_or_default()
        .into_iter()
        .map(|value| ModerationReason::parse(&value).ok_or(DatabaseError::QueryFailed))
        .collect()
}

async fn moderate_bio(
    connection: &mut PgConnection,
    user_id: Uuid,
    current_bio: Option<String>,
    bio: Option<String>,
    moderation: Option<super::domain::AutomatedModerationDecision>,
) -> Result<(), DatabaseError> {
    match bio.as_deref() {
        None | Some("") => {
            sqlx::query("DELETE FROM content_moderation_case WHERE bio_user_id = $1")
                .bind(user_id)
                .execute(&mut *connection)
                .await
                .map_err(map_sqlx_error)?;
        }
        Some(bio) if current_bio.as_deref() != Some(bio) => {
            let decision = moderation.ok_or(DatabaseError::QueryFailed)?;
            let reasons = decision
                .reasons
                .into_iter()
                .map(ModerationReason::as_str)
                .collect::<Vec<_>>();
            sqlx::query(
                r#"
                INSERT INTO content_moderation_case (
                    user_id, content_type, bio_user_id, status,
                    reason_codes, policy_version
                ) VALUES ($1, 'bio', $1, $2, $3, $4)
                ON CONFLICT (bio_user_id) WHERE bio_user_id IS NOT NULL DO UPDATE
                SET status = EXCLUDED.status,
                    reason_codes = EXCLUDED.reason_codes,
                    policy_version = EXCLUDED.policy_version,
                    version = content_moderation_case.version + 1,
                    reviewed_by = NULL,
                    reviewed_at = NULL,
                    review_reason = NULL,
                    updated_at = clock_timestamp()
                "#,
            )
            .bind(user_id)
            .bind(decision.status.as_str())
            .bind(reasons)
            .bind(decision.policy_version)
            .execute(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
        }
        Some(_) => {}
    }
    Ok(())
}
