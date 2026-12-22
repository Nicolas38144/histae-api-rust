use super::*;
use histae_api_rust::administration::{
    domain::{IdentityCorrectionResult, ProfileIdentityCorrection},
    pg::PgAdministrationStore,
    store::AdministrationStore,
};
use histae_api_rust::identity::admin_role::AdminRole;
use sqlx::Acquire as _;

async fn identity_revision(db: &Database, user: Uuid) -> Result<Uuid, Box<dyn std::error::Error>> {
    Ok(
        sqlx::query_scalar("SELECT identity_revision FROM user_profile WHERE user_id=$1")
            .bind(user)
            .fetch_one(db.acquire().await?.as_mut())
            .await?,
    )
}

#[tokio::test]
async fn identity_is_fixed_after_creation_and_admin_corrections_are_audited_and_consent_bound()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&local_config()?).await?;
    let repository = PgProfileRepository::new(database.clone());
    let admin_store = PgAdministrationStore::new(database.clone());
    let target = Uuid::new_v4();
    let actor = Uuid::new_v4();
    fixture(&database, target).await?;
    fixture(&database, actor).await?;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_account SET role='admin' WHERE user_id=$1")
            .bind(actor)
            .execute(&mut *connection)
            .await?;
        // A missing profile may be created once; retries of the same identity work.
        sqlx::query("DELETE FROM user_profile WHERE user_id=$1")
            .bind(target)
            .execute(&mut *connection)
            .await?;
        drop(connection);
        let original_date = chrono::NaiveDate::from_ymd_opt(1990, 1, 1).expect("date");
        let changed_date = chrono::NaiveDate::from_ymd_opt(1991, 1, 1).expect("date");
        let input = |firstname: &str, birthdate, sex| ProfileInput {
            firstname: firstname.to_owned(),
            birthdate,
            sex,
            bio: Some("A biography that stays editable".to_owned()),
            bio_moderation: Some(
                TextModerator
                    .analyze("A biography that stays editable")
                    .expect("valid moderation rules"),
            ),
        };
        for _ in 0..2 {
            assert_eq!(
                repository
                    .upsert_profile(
                        match_actor::actor(target),
                        input("Alice", original_date, Some(Sex::Female))
                    )
                    .await?,
                WriteOutcome::Updated
            );
        }
        for (name, date, sex) in [
            ("Other", original_date, Some(Sex::Female)),
            ("Alice", changed_date, Some(Sex::Female)),
            ("Alice", original_date, Some(Sex::Male)),
            ("Alice", original_date, None),
        ] {
            let mut changed = input(name, date, sex);
            changed.bio = None;
            assert_eq!(
                repository
                    .upsert_profile(match_actor::actor(target), changed)
                    .await?,
                WriteOutcome::IdentityLocked
            );
        }
        let unchanged = repository
            .find_profile(target)
            .await?
            .ok_or(FixtureError("profile"))?;
        assert_eq!(unchanged.firstname, "Alice");
        assert_eq!(unchanged.birthdate, original_date);
        assert_eq!(unchanged.sex, Some(Sex::Female));
        assert_eq!(
            unchanged.bio.as_deref(),
            Some("A biography that stays editable")
        );
        let correction = ProfileIdentityCorrection {
            expected_identity_revision: identity_revision(&database, target).await?,
            firstname: "Ada".to_owned(),
            birthdate: changed_date,
            sex: Some(Sex::Male),
        };
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    target,
                    correction.clone(),
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Superadmin
                )
                .await?,
            IdentityCorrectionResult::Forbidden
        );
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    actor,
                    correction.clone(),
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Admin
                )
                .await?,
            IdentityCorrectionResult::Forbidden
        );
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    target,
                    correction.clone(),
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Admin
                )
                .await?,
            IdentityCorrectionResult::Updated
        );
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    target,
                    correction.clone(),
                    "Stale edit".into(),
                    actor,
                    AdminRole::Admin
                )
                .await?,
            IdentityCorrectionResult::Conflict
        );
        let corrected = repository
            .find_profile(target)
            .await?
            .ok_or(FixtureError("profile"))?;
        assert_eq!(corrected.firstname, "Ada");
        assert_eq!(corrected.birthdate, changed_date);
        assert_eq!(corrected.sex, Some(Sex::Male));
        assert_eq!(corrected.bio, unchanged.bio);
        assert_eq!(
            repository
                .upsert_profile(
                    match_actor::actor(target),
                    input("Alice", original_date, Some(Sex::Female))
                )
                .await?,
            WriteOutcome::IdentityLocked
        );
        let mut connection = database.acquire().await?;
        let audit: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM data_access_log WHERE accessed_user_id=$1
             AND accessor_id=$2 AND action='admin_correct_profile_identity'",
        )
        .bind(target)
        .bind(actor)
        .fetch_one(&mut *connection)
        .await?;
        assert_eq!(audit, 1);
        drop(connection);
        let change_consent = |granted| VersionedConsentChange {
            document_confirmed: false,
            consent_type: ConsentType::SensitiveDataConsent,
            granted,
            document_version: Some("sensitive-v1".to_owned()),
            document_language: histae_api_rust::localization::Language::Fr,
        };
        repository
            .record_consents(
                histae_api_rust::identity::AccountActor::Mobile(match_actor::actor(target)),
                vec![change_consent(false)],
                String::new(),
                String::new(),
            )
            .await?;
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    target,
                    ProfileIdentityCorrection {
                        expected_identity_revision: identity_revision(&database, target).await?,
                        ..correction
                    },
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Admin
                )
                .await?,
            IdentityCorrectionResult::ConsentRequired
        );
        assert_eq!(
            repository
                .find_profile(target)
                .await?
                .ok_or(FixtureError("profile"))?
                .sex,
            None
        );
        repository
            .record_consents(
                histae_api_rust::identity::AccountActor::Mobile(match_actor::actor(target)),
                vec![change_consent(true)],
                String::new(),
                String::new(),
            )
            .await?;
        // Withdrawing/re-granting consent cannot bypass the mobile identity lock.
        assert_eq!(
            repository
                .upsert_profile(
                    match_actor::actor(target),
                    input("Ada", changed_date, Some(Sex::Female))
                )
                .await?,
            WriteOutcome::IdentityLocked
        );
        repository
            .record_consents(
                histae_api_rust::identity::AccountActor::Mobile(match_actor::actor(target)),
                vec![change_consent(false)],
                String::new(),
                String::new(),
            )
            .await?;
        let clear = ProfileIdentityCorrection {
            expected_identity_revision: identity_revision(&database, target).await?,
            firstname: "Ada".to_owned(),
            birthdate: changed_date,
            sex: None,
        };
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    target,
                    clear.clone(),
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Admin
                )
                .await?,
            IdentityCorrectionResult::Updated,
            "clearing sensitive data does not require consent to store it"
        );
        sqlx::query("UPDATE user_account SET is_banned=true WHERE user_id=$1")
            .bind(actor)
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    target,
                    clear,
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Admin
                )
                .await?,
            IdentityCorrectionResult::Forbidden
        );
        sqlx::query("UPDATE user_account SET is_banned=false,role='superadmin' WHERE user_id=$1")
            .bind(actor)
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert_eq!(
            admin_store
                .correct_profile_identity(
                    actor,
                    ProfileIdentityCorrection {
                        expected_identity_revision: identity_revision(&database, actor).await?,
                        firstname: "Operator".to_owned(),
                        birthdate: original_date,
                        sex: None,
                    },
                    "Owner correction".to_owned(),
                    actor,
                    AdminRole::Superadmin
                )
                .await?,
            IdentityCorrectionResult::Updated,
            "the superadmin may correct an administrator profile, including their own"
        );
        Ok(())
    }
    .await;
    let target_cleanup = cleanup(&database, target).await;
    let actor_cleanup = cleanup(&database, actor).await;
    database.close().await;
    target_cleanup?;
    actor_cleanup?;
    result
}

#[tokio::test]
async fn concurrent_initial_profiles_choose_one_identity_without_partial_overwrites()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&local_config()?).await?;
    let user = Uuid::new_v4();
    fixture(&database, user).await?;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let repository = PgProfileRepository::new(database.clone());
        sqlx::query("DELETE FROM user_profile WHERE user_id=$1")
            .bind(user)
            .execute(database.acquire().await?.as_mut())
            .await?;
        let input = |name: &str| ProfileInput {
            firstname: name.to_owned(),
            birthdate: chrono::NaiveDate::from_ymd_opt(1990, 1, 1).expect("date"),
            sex: Some(Sex::Female),
            bio: Some(name.to_owned()),
            bio_moderation: Some(TextModerator.analyze(name).expect("valid moderation rules")),
        };
        let (first, second) = tokio::join!(
            repository.upsert_profile(match_actor::actor(user), input("Alice")),
            repository.upsert_profile(match_actor::actor(user), input("Ada")),
        );
        let outcomes = [first?, second?];
        assert_eq!(
            outcomes
                .iter()
                .filter(|&&r| r == WriteOutcome::Updated)
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|&&r| r == WriteOutcome::IdentityLocked)
                .count(),
            1
        );
        let stored = repository
            .find_profile(user)
            .await?
            .ok_or(FixtureError("race_profile"))?;
        let winner = if outcomes[0] == WriteOutcome::Updated {
            "Alice"
        } else {
            "Ada"
        };
        assert_eq!(stored.firstname, winner);
        assert_eq!(stored.bio.as_deref(), Some(winner));
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, user).await;
    database.close().await;
    cleaned?;
    result
}

async fn wait_for_account_lock(
    database: &Database,
    blocker: i32,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut observer = database.acquire().await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                SELECT 1 FROM pg_stat_activity WHERE datname=current_database()
                  AND usename=current_user AND $1=ANY(pg_blocking_pids(pid)))",
            )
            .bind(blocker)
            .fetch_one(&mut *observer)
            .await?;
            if waiting {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::task::yield_now().await;
        }
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn corrections_wait_for_role_and_consent_changes_without_writing_or_auditing_rejections()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&local_config()?).await?;
    let target = Uuid::new_v4();
    let actor = Uuid::new_v4();
    fixture(&database, target).await?;
    fixture(&database, actor).await?;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let store = PgAdministrationStore::new(database.clone());
        let profiles = PgProfileRepository::new(database.clone());
        for demote_actor in [true, false] {
            let revision = identity_revision(&database, target).await?;
            let mut connection = database.acquire().await?;
            sqlx::query("UPDATE user_account SET role='admin' WHERE user_id=$1")
                .bind(actor)
                .execute(&mut *connection)
                .await?;
            let mut transaction = connection.begin().await?;
            let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *transaction)
                .await?;
            if demote_actor {
                sqlx::query("UPDATE user_account SET role='user' WHERE user_id=$1")
                    .bind(actor)
                    .execute(&mut *transaction)
                    .await?;
            } else {
                sqlx::query("SELECT user_id FROM user_account WHERE user_id=$1 FOR UPDATE")
                    .bind(target)
                    .execute(&mut *transaction)
                    .await?;
                sqlx::query(
                    "UPDATE user_consent SET granted=false,withdrawn_at=clock_timestamp()
                    WHERE user_id=$1 AND consent_type='sensitive_data_consent'",
                )
                .bind(target)
                .execute(&mut *transaction)
                .await?;
                sqlx::query("UPDATE user_profile SET sex=NULL WHERE user_id=$1")
                    .bind(target)
                    .execute(&mut *transaction)
                    .await?;
            }
            let correction = store.correct_profile_identity(
                target,
                ProfileIdentityCorrection {
                    expected_identity_revision: revision,
                    firstname: "Ada".to_owned(),
                    birthdate: chrono::NaiveDate::from_ymd_opt(1991, 1, 1).expect("date"),
                    sex: Some(Sex::Male),
                },
                "Owner correction".to_owned(),
                actor,
                AdminRole::Admin,
            );
            let commit = async {
                wait_for_account_lock(&database, blocker).await?;
                transaction.commit().await?;
                Ok::<_, Box<dyn std::error::Error>>(())
            };
            let (corrected, committed) = tokio::join!(correction, commit);
            committed?;
            assert_eq!(
                corrected?,
                if demote_actor {
                    IdentityCorrectionResult::Forbidden
                } else {
                    // The withdrawal also changed the target's identity.
                    IdentityCorrectionResult::Conflict
                }
            );
            let stored = profiles
                .find_profile(target)
                .await?
                .ok_or(FixtureError("rejected_profile"))?;
            assert_eq!(stored.firstname, "Alice");
            assert_eq!(
                stored.birthdate,
                chrono::NaiveDate::from_ymd_opt(1990, 1, 1).expect("date")
            );
            assert_eq!(
                stored.sex,
                if demote_actor {
                    Some(Sex::Female)
                } else {
                    None
                }
            );
            let audits: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM data_access_log
                WHERE accessed_user_id=$1 AND action='admin_correct_profile_identity'",
            )
            .bind(target)
            .fetch_one(&mut *connection)
            .await?;
            assert_eq!(audits, 0);
        }
        Ok(())
    }
    .await;
    let target_cleanup = cleanup(&database, target).await;
    let actor_cleanup = cleanup(&database, actor).await;
    database.close().await;
    target_cleanup?;
    actor_cleanup?;
    result
}

#[tokio::test]
async fn sensitive_commands_wait_for_revocation_and_never_partially_write()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::identity::AccountActor;
    use histae_api_rust::privacy::{pg::PgPrivacyStore, store::PrivacyStore};
    let database = Database::connect(&local_config()?).await?;
    let profiles = PgProfileRepository::new(database.clone());
    let privacy = PgPrivacyStore::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    fixture(&database, first).await?;
    fixture(&database, second).await?;
    let actor = match_actor::actor(first);
    let withdraw = || {
        vec![VersionedConsentChange {
            consent_type: ConsentType::LocationConsent,
            granted: false,
            document_confirmed: false,
            document_version: None,
            document_language: histae_api_rust::localization::Language::Fr,
        }]
    };
    let mut connection = database.acquire().await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *connection)
        .await?;
    let blocked = "SELECT EXISTS(SELECT FROM user_block WHERE blocker_id=$1 AND blocked_id=$2)";
    for action in 0..6 {
        let session = Uuid::new_v4();
        sqlx::query("INSERT INTO refresh_token_family(id,user_id,created_at,last_refreshed_at,expires_at) VALUES($1,$2,now(),now(),now()+interval '1 day')")
            .bind(session).bind(first).execute(&mut *connection).await?;
        let current = histae_api_rust::identity::mobile::MobileActor {
            session_id: session,
            ..actor
        };
        if action == 2 {
            assert!(privacy.block(actor, second).await?);
        }
        let mut tx = connection.begin().await?;
        let (sql, id) = match action {
            3 => (
                "UPDATE refresh_token_family SET expires_at=clock_timestamp() WHERE id=$1",
                session,
            ),
            4 => (
                "UPDATE user_account SET is_banned=true WHERE user_id=$1",
                first,
            ),
            5 => (
                "UPDATE user_account SET deleted_at=clock_timestamp() WHERE user_id=$1",
                first,
            ),
            _ => (
                "UPDATE refresh_token_family SET revoked_at=now(),revocation_reason='logout' WHERE id=$1",
                session,
            ),
        };
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
        let command = async {
            match action {
                0 => profiles
                    .record_consents(
                        AccountActor::Mobile(current),
                        withdraw(),
                        String::new(),
                        String::new(),
                    )
                    .await
                    .map(|_| ()),
                2 => privacy.unblock(current, second).await,
                _ => privacy.block(current, second).await.map(|_| ()),
            }
        };
        let commit = async {
            wait_for_account_lock(&database, blocker).await?;
            tx.commit().await?;
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        let (result, commit) = tokio::join!(command, commit);
        commit?;
        assert_eq!(
            result,
            Err(if action < 4 {
                DatabaseError::SessionRevoked
            } else {
                DatabaseError::AccountUnavailable
            })
        );
        assert_eq!(
            sqlx::query_scalar::<_, bool>(blocked)
                .bind(first)
                .bind(second)
                .fetch_one(&mut *connection)
                .await?,
            action == 2
        );
        if action == 0 {
            assert!(
                sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT FROM user_presence WHERE user_id=$1)"
                )
                .bind(first)
                .fetch_one(&mut *connection)
                .await?
            );
            assert!(
                profiles
                    .record_consents(
                        AccountActor::Mobile(actor),
                        withdraw(),
                        String::new(),
                        String::new()
                    )
                    .await?
            );
        }
        if action == 2 {
            let (left, right) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    privacy.unblock(actor, second),
                    privacy.block(match_actor::actor(second), first)
                )
            })
            .await?;
            left?;
            assert!(right?);
        }
        if action == 4 {
            sqlx::query("UPDATE user_account SET is_banned=false WHERE user_id=$1")
                .bind(first)
                .execute(&mut *connection)
                .await?;
        }
    }
    drop(connection);
    cleanup(&database, first).await?;
    cleanup(&database, second).await?;
    database.close().await;
    Ok(())
}

#[tokio::test]
async fn first_sex_entry_is_atomic_and_withdrawal_never_unlocks_it()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::profiles::domain::{Biography, ProfilePatch};
    let database = Database::connect(&local_config()?).await?;
    let user = Uuid::new_v4();
    fixture(&database, user).await?;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let repository = PgProfileRepository::new(database.clone());
        let actor = match_actor::actor(user);
        let change = |granted| VersionedConsentChange {
            consent_type: ConsentType::SensitiveDataConsent,
            granted,
            document_confirmed: false,
            document_version: Some("sensitive-v1".to_owned()),
            document_language: histae_api_rust::localization::Language::Fr,
        };
        let consent = |granted| {
            repository.record_consents(
                histae_api_rust::identity::AccountActor::Mobile(actor),
                vec![change(granted)],
                String::new(),
                String::new(),
            )
        };
        assert!(consent(false).await?);
        assert!(repository.find_profile(user).await?.unwrap().sex_locked);
        // Simulate a genuinely new profile with no sensitive choice.
        sqlx::query("DELETE FROM user_profile WHERE user_id=$1")
            .bind(user)
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert!(consent(true).await?);
        assert_eq!(
            repository
                .patch_profile(actor, ProfilePatch::InitialSex(Sex::Female))
                .await?,
            WriteOutcome::ProfileNotFound
        );
        assert!(consent(false).await?);
        assert_eq!(
            repository
                .upsert_profile(
                    actor,
                    ProfileInput {
                        firstname: "Fixture".into(),
                        birthdate: chrono::NaiveDate::from_ymd_opt(1995, 1, 1).unwrap(),
                        sex: None,
                        bio: None,
                        bio_moderation: None,
                    }
                )
                .await?,
            WriteOutcome::Updated
        );
        assert!(!repository.find_profile(user).await?.unwrap().sex_locked);
        assert_eq!(
            repository
                .patch_profile(actor, ProfilePatch::InitialSex(Sex::Female))
                .await?,
            WriteOutcome::RequiredConsentMissing
        );
        assert!(consent(true).await?);
        let (a, b) = tokio::join!(
            repository.patch_profile(actor, ProfilePatch::InitialSex(Sex::Female)),
            repository.patch_profile(actor, ProfilePatch::InitialSex(Sex::Male)),
        );
        let outcomes = [a?, b?];
        assert_eq!(
            outcomes
                .iter()
                .filter(|&&o| o == WriteOutcome::Updated)
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|&&o| o == WriteOutcome::IdentityLocked)
                .count(),
            1
        );
        assert!(consent(false).await?);
        let profile = repository.find_profile(user).await?.unwrap();
        assert!(profile.sex_locked);
        assert_eq!(profile.sex, None);
        assert!(repository.find_preferences(user).await?.is_none());
        assert_eq!(
            repository
                .patch_profile(
                    actor,
                    ProfilePatch::Biography(Biography {
                        value: Some("Synthetic biography".into()),
                        moderation: Some(
                            TextModerator
                                .analyze("Synthetic biography")
                                .expect("valid moderation rules")
                        ),
                    })
                )
                .await?,
            WriteOutcome::Updated
        );
        assert!(consent(true).await?);
        assert_eq!(
            repository
                .patch_profile(actor, ProfilePatch::InitialSex(Sex::Female))
                .await?,
            WriteOutcome::IdentityLocked
        );
        let profile = repository.find_profile(user).await?.unwrap();
        assert_eq!(profile.firstname, "Fixture");
        assert_eq!(profile.sex, None);
        assert_eq!(profile.bio.as_deref(), Some("Synthetic biography"));
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, user).await;
    database.close().await;
    cleaned?;
    result
}
