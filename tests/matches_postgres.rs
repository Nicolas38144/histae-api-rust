#![cfg(feature = "postgres-integration")]

#[path = "support/match_actor.rs"]
mod match_actor;
#[path = "support/match_participant.rs"]
mod match_participant;
#[path = "support/match_session.rs"]
mod match_session;
use match_actor::actor;

use std::env;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use histae_api_rust::config::{PostgresConfig, SecretString};
use histae_api_rust::infra::postgres::{Database, DatabaseError, map_sqlx_error};
use histae_api_rust::matches::domain::{
    ContinuationResult, MatchAvailabilityFailure, MatchCommandResult, MatchRecord, MatchStatus,
    MessageCreationResult, PageCursor, PhotoRevealConsent,
};
use histae_api_rust::matches::pg::{PgMatchMessageRepository, PgMatchRepository};
use histae_api_rust::matches::store::{MatchMessageStore, MatchStore, MatchStoreError};
use sqlx::{Acquire as _, Row as _};
use time::{OffsetDateTime, SignedDuration};
use uuid::Uuid;

#[derive(Debug)]
struct FixtureError(&'static str);

impl fmt::Display for FixtureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "S17 integration fixture error ({})", self.0)
    }
}

impl std::error::Error for FixtureError {}

fn variable(name: &'static str) -> Result<String, FixtureError> {
    let _ = dotenvy::dotenv();
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(FixtureError(name))
}

fn postgres_config() -> Result<PostgresConfig, FixtureError> {
    if variable("ENV")? != "development" {
        return Err(FixtureError("ENV"));
    }
    let host = variable("POSTGRES_HOST")?;
    if !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return Err(FixtureError("POSTGRES_HOST"));
    }
    let database = variable("POSTGRES_DB")?;
    if database != "histae-dev" {
        return Err(FixtureError("POSTGRES_DB"));
    }
    Ok(PostgresConfig {
        host,
        port: variable("POSTGRES_PORT")?
            .parse()
            .map_err(|_| FixtureError("POSTGRES_PORT"))?,
        user: variable("POSTGRES_USER")?,
        password: SecretString::new(variable("POSTGRES_PASSWORD")?),
        database,
        tls: false,
        max_connections: 6,
        connect_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(30),
        statement_timeout: Duration::from_secs(15),
        idle_transaction_timeout: Duration::from_secs(30),
        application_name: "histae-rust-s17-integration",
        root_certificate: env::var("NODE_EXTRA_CA_CERTS").ok().map(PathBuf::from),
    })
}

async fn account(database: &Database, user_id: Uuid, firstname: &str) -> Result<(), DatabaseError> {
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO user_account
         (user_id, role, phone_number_hash, phone_number_encrypted)
         VALUES ($1, 'user', $2, $3)",
    )
    .bind(user_id)
    .bind(format!("s17-{user_id}"))
    .bind(Vec::<u8>::new())
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    match_participant::onboard(&mut connection, user_id)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO user_profile (user_id, firstname, birthdate, sex, bio)
         VALUES ($1, $2, DATE '2000-01-01', 'female', $3)",
    )
    .bind(user_id)
    .bind(firstname)
    .bind(format!("Approved biography for {firstname}"))
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn approved_photo(database: &Database, user_id: Uuid) -> Result<String, DatabaseError> {
    let photo_id = Uuid::new_v4();
    let object_key = format!("profile-photos/{user_id}/{photo_id}.webp");
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO user_photo
           (id, user_id, object_key, status, mime_type, size_bytes, width, height, sha256)
         VALUES ($1, $2, $3, 'ready', 'image/webp', 128, 32, 32, $4)",
    )
    .bind(photo_id)
    .bind(user_id)
    .bind(&object_key)
    .bind(vec![7_u8; 32])
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO content_moderation_case
           (id, user_id, content_type, photo_id, status, policy_version)
         VALUES ($1, $2, 'photo', $3, 'approved', 's17-test')",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(photo_id)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    Ok(object_key)
}

async fn approved_bio(database: &Database, user_id: Uuid) -> Result<(), DatabaseError> {
    sqlx::query(
        "INSERT INTO content_moderation_case
           (id, user_id, content_type, bio_user_id, status, policy_version)
         VALUES ($1, $2, 'bio', $2, 'approved', 's17-test')",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .execute(database.acquire().await?.as_mut())
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

fn record(first: Uuid, second: Uuid, expires_at: time::OffsetDateTime) -> MatchRecord {
    let [user1_id, user2_id] = if first < second {
        [first, second]
    } else {
        [second, first]
    };
    MatchRecord {
        id: Uuid::new_v4(),
        user1_id,
        user2_id,
        status: MatchStatus::Active,
        expires_at,
        purge_after: None,
        continuation_initiator_id: None,
        created_at: OffsetDateTime::now_utc(),
        last_message_at: None,
    }
}

async fn custom_plan(
    database: &Database,
    user_id: Uuid,
    weekly_limit: i16,
) -> Result<String, DatabaseError> {
    let code = format!("s17{}", &Uuid::new_v4().simple().to_string()[..12]);
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO subscription_plan
           (code, display_name, monthly_price_cents, annual_price_cents,
            weekly_continuation_limit)
         VALUES ($1, 'S17 test', 0, 0, $2)",
    )
    .bind(&code)
    .bind(weekly_limit)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query("INSERT INTO user_subscription (user_id, plan) VALUES ($1, $2)")
        .bind(user_id)
        .bind(&code)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(code)
}

async fn cleanup(
    database: &Database,
    users: &[Uuid],
    plans: &[String],
) -> Result<(), DatabaseError> {
    let mut connection = database.acquire().await?;
    sqlx::query("DELETE FROM user_account WHERE user_id = ANY($1::uuid[])")
        .bind(users)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query("DELETE FROM subscription_plan WHERE code = ANY($1::text[])")
        .bind(plans)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

#[tokio::test]
async fn a_block_committed_during_match_creation_cannot_leave_an_active_match()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::privacy::pg::PgPrivacyStore;
    use histae_api_rust::privacy::store::PrivacyStore;

    let database = Database::connect(&postgres_config()?).await?;
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Concurrent block").await?;
    }
    let result: Result<(), Box<dyn std::error::Error>> = async {
        // Pause creation after the match row is inserted but before its commit.
        let mut connection = database.acquire().await?;
        let mut barrier = connection.begin().await?;
        sqlx::query("LOCK TABLE match_state IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *barrier)
            .await?;
        let repository = PgMatchRepository::new(database.clone());
        let pending = record(
            users[0],
            users[1],
            OffsetDateTime::now_utc() + SignedDuration::hours(24),
        );
        let match_id = pending.id;
        let creating = tokio::spawn(async move { repository.create(pending).await });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_locks
                 WHERE relation='match_state'::regclass AND NOT granted)",
            )
            .fetch_one(&mut *barrier)
            .await?;
            if waiting {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "creation must reach the barrier"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let privacy = PgPrivacyStore::new(database.clone());
        let mut blocking =
            tokio::spawn(
                async move { privacy.block(match_actor::actor(users[1]), users[0]).await },
            );
        // A correct block waits for the in-flight creation. The former code
        // returned before commit because its UPDATE could not see the new row.
        let early_block = tokio::time::timeout(Duration::from_secs(1), &mut blocking).await;
        barrier.rollback().await?;
        drop(connection);
        creating.await??;
        let blocked = match early_block {
            Ok(result) => result??,
            Err(_) => blocking.await??,
        };
        assert!(blocked);
        let status: String = sqlx::query_scalar("SELECT status FROM match_init WHERE id=$1")
            .bind(match_id)
            .fetch_one(database.acquire().await?.as_mut())
            .await?;
        assert_eq!(
            status, "ended",
            "a committed block must close the concurrent match"
        );
        let messages = PgMatchMessageRepository::new(database.clone());
        assert!(matches!(
            messages
                .create_message(
                    Uuid::new_v4(),
                    match_id,
                    actor(users[0]),
                    "No bypass".into(),
                    Uuid::new_v4()
                )
                .await?,
            MessageCreationResult::Unavailable(_)
        ));
        // A legacy row left active by the former race must also fail closed.
        sqlx::query("UPDATE match_init SET status='active' WHERE id=$1")
            .bind(match_id)
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert!(matches!(
            messages
                .create_message(
                    Uuid::new_v4(),
                    match_id,
                    actor(users[0]),
                    "No legacy bypass".into(),
                    Uuid::new_v4()
                )
                .await?,
            MessageCreationResult::Unavailable(MatchAvailabilityFailure::NotFound)
        ));
        assert!(matches!(
            messages
                .messages_for_user(match_id, actor(users[1]), 10, 0, None)
                .await?,
            MatchCommandResult::Unavailable(MatchAvailabilityFailure::NotFound)
        ));
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users, &[]).await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn creation_listing_and_reveal_keep_notifications_and_private_photo_rules_atomic()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    cleanup(&database, &[first, second], &[]).await?;
    account(&database, first, "First").await?;
    account(&database, second, "Second").await?;
    approved_photo(&database, first).await?;
    let second_photo = approved_photo(&database, second).await?;
    approved_bio(&database, second).await?;

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let match_record = record(first, second, OffsetDateTime::now_utc() + SignedDuration::hours(24));
        repository
            .create(match_record.clone())
            .await
            .map_err(|_| FixtureError("create"))?;

        let notification_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notification
             WHERE type = 'new_match' AND payload ->> 'match_id' = $1",
        )
        .bind(match_record.id.hyphenated().to_string())
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(notification_count, 2);

        // Membership is checked before photo eligibility, including withdrawal.
        for consent in [PhotoRevealConsent::Granted, PhotoRevealConsent::Withdrawn] {
            assert_eq!(
                repository.record_reveal(match_record.id, actor(Uuid::new_v4()), consent).await?,
                MatchCommandResult::Unavailable(MatchAvailabilityFailure::NotFound)
            );
        }

        let before = repository
            .list_for_user(first, 20, 0, None)
            .await
            .map_err(|_| FixtureError("list_before_reveal"))?;
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].other_photo, None);
        assert_eq!(
            before[0].other_bio.as_deref(),
            Some("Approved biography for Second")
        );

        assert_eq!(
            repository
                .record_reveal(match_record.id, actor(first), PhotoRevealConsent::Granted)
                .await
                .map_err(|_| FixtureError("first_reveal"))?,
            MatchCommandResult::Available(false)
        );
        assert_eq!(
            repository
                .record_reveal(match_record.id, actor(second), PhotoRevealConsent::Granted)
                .await
                .map_err(|_| FixtureError("second_reveal"))?,
            MatchCommandResult::Available(true)
        );
        let after = repository
            .list_for_user(first, 20, 0, None)
            .await
            .map_err(|_| FixtureError("list_after_reveal"))?;
        assert_eq!(after[0].other_photo.as_deref(), Some(second_photo.as_str()));
        assert!(after[0].photos_revealed);
        assert_eq!(
            repository.record_reveal(match_record.id, actor(second), PhotoRevealConsent::Granted).await?,
            MatchCommandResult::Available(true)
        );
        let initial_reveal: (i64, i64) = sqlx::query_as(
            "SELECT m.photo_reveal_version,count(n.id) FROM match_init m
             LEFT JOIN notification n ON n.type='photos_revealed' AND n.payload->>'match_id'=m.id::text
             WHERE m.id=$1 GROUP BY m.photo_reveal_version"
        ).bind(match_record.id).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(initial_reveal, (1, 2), "replaying mutual consent must not notify again");
        // A moderation change hides both directions without erasing agreements.
        sqlx::query("UPDATE content_moderation_case SET status='pending' WHERE photo_id=(SELECT id FROM user_photo WHERE user_id=$1 AND status='ready')")
            .bind(second).execute(database.acquire().await?.as_mut()).await?;
        // A page fetched while the photo was still approved must no longer
        // supply a key to the signer, even though its original row contained it.
        let mut stale_page = after;
        PgMatchRepository::revalidate_photos(database.acquire().await?.as_mut(), first, &mut stale_page).await?;
        assert!(stale_page[0].other_photo.is_none());
        assert!(!stale_page[0].photos_revealed);
        for participant in [first, second] {
            assert!(repository.list_for_user(participant, 20, 0, None).await?[0].other_photo.is_none());
        }
        assert_eq!(
            repository.record_reveal(match_record.id, actor(first), PhotoRevealConsent::Granted).await,
            Err(MatchStoreError::PhotoRequired)
        );
        assert_eq!(
            repository
                .record_reveal(match_record.id, actor(first), PhotoRevealConsent::Withdrawn)
                .await?,
            MatchCommandResult::Available(false)
        );
        assert_eq!(
            repository
                .record_reveal(match_record.id, actor(first), PhotoRevealConsent::Withdrawn)
                .await?,
            MatchCommandResult::Available(false)
        );
        for participant in [first, second] {
            let hidden = repository.list_for_user(participant, 20, 0, None).await?;
            assert!(!hidden[0].photos_revealed);
            assert!(hidden[0].other_photo.is_none());
        }
        sqlx::query("UPDATE content_moderation_case SET status='approved' WHERE photo_id=(SELECT id FROM user_photo WHERE user_id=$1 AND status='ready')")
            .bind(second).execute(database.acquire().await?.as_mut()).await?;
        assert_eq!(
            repository
                .record_reveal(match_record.id, actor(first), PhotoRevealConsent::Granted)
                .await?,
            MatchCommandResult::Available(true)
        );
        // A replacement remains visible in every mutually authorized match.
        sqlx::query("DELETE FROM user_photo WHERE user_id=$1")
            .bind(second)
            .execute(database.acquire().await?.as_mut())
            .await?;
        for participant in [first, second] {
            assert!(repository.list_for_user(participant, 20, 0, None).await?[0].other_photo.is_none());
        }
        assert_eq!(
            repository.record_reveal(match_record.id, actor(second), PhotoRevealConsent::Withdrawn).await?,
            MatchCommandResult::Available(false)
        );
        assert_eq!(
            repository.record_reveal(match_record.id, actor(second), PhotoRevealConsent::Granted).await,
            Err(MatchStoreError::PhotoRequired)
        );
        let replacement = approved_photo(&database, second).await?;
        assert_eq!(
            repository.record_reveal(match_record.id, actor(second), PhotoRevealConsent::Granted).await?,
            MatchCommandResult::Available(true)
        );
        // Both approvals are now current, but an old object must not be signed.
        stale_page[0].other_photo = Some(second_photo.clone());
        stale_page[0].photos_revealed = true;
        PgMatchRepository::revalidate_photos(database.acquire().await?.as_mut(), first, &mut stale_page).await?;
        assert!(stale_page[0].other_photo.is_none());
        assert!(!stale_page[0].photos_revealed);
        let refreshed = repository.list_for_user(first, 20, 0, None).await?;
        assert_eq!(
            refreshed[0].other_photo.as_deref(),
            Some(replacement.as_str())
        );
        let renewed_reveal: (i64, i64) = sqlx::query_as(
            "SELECT m.photo_reveal_version,count(n.id) FROM match_init m
             LEFT JOIN notification n ON n.type='photos_revealed' AND n.payload->>'match_id'=m.id::text
             WHERE m.id=$1 GROUP BY m.photo_reveal_version"
        ).bind(match_record.id).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(renewed_reveal, (3, 6), "each new mutual grant has its own generation");

        Ok(())
    }
    .await;

    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn continuation_quota_is_atomic_and_a_zero_limit_does_not_allocate_usage()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let initiator = Uuid::new_v4();
    let peers = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    let mut users = vec![initiator];
    users.extend(peers);
    cleanup(&database, &users, &[]).await?;
    account(&database, initiator, "Initiator").await?;
    for (index, peer) in peers.iter().enumerate() {
        account(&database, *peer, &format!("Peer{index}")).await?;
    }
    let limited_plan = custom_plan(&database, initiator, 1).await?;
    let zero_plan = custom_plan(&database, peers[2], 0).await?;
    let plans = vec![limited_plan, zero_plan];

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let first_match = record(
            initiator,
            peers[0],
            OffsetDateTime::now_utc() - SignedDuration::seconds(1),
        );
        let second_match = record(
            initiator,
            peers[1],
            OffsetDateTime::now_utc() - SignedDuration::seconds(1),
        );
        repository
            .create(first_match.clone())
            .await
            .map_err(|_| FixtureError("create_first_limited"))?;
        repository
            .create(second_match.clone())
            .await
            .map_err(|_| FixtureError("create_second_limited"))?;
        assert_eq!(
            repository
                .record_continuation(first_match.id, actor(initiator), 1)
                .await
                .map_err(|_| FixtureError("initiate_first"))?,
            ContinuationResult::Pending
        );
        assert_eq!(
            repository
                .record_continuation(second_match.id, actor(initiator), 1)
                .await
                .map_err(|_| FixtureError("initiate_second"))?,
            ContinuationResult::QuotaReached
        );

        let first_repository = repository.clone();
        let second_repository = repository.clone();
        let (first_result, second_result) = tokio::join!(
            first_repository.record_continuation(first_match.id, actor(peers[0]), 1),
            second_repository.record_continuation(second_match.id, actor(peers[1]), 1)
        );
        let results = [
            first_result.map_err(|_| FixtureError("confirm_first"))?,
            second_result.map_err(|_| FixtureError("confirm_second"))?,
        ];
        assert!(results.contains(&ContinuationResult::Confirmed));
        assert!(results.contains(&ContinuationResult::Pending));
        let usage: i16 = sqlx::query_scalar(
            "SELECT COALESCE(sum(used_count), 0)::smallint
             FROM continuation_usage WHERE user_id = $1",
        )
        .bind(initiator)
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(usage, 1);

        let zero_match = record(
            peers[2],
            peers[0],
            OffsetDateTime::now_utc() - SignedDuration::seconds(1),
        );
        repository
            .create(zero_match.clone())
            .await
            .map_err(|_| FixtureError("create_zero"))?;
        assert_eq!(
            repository
                .record_continuation(zero_match.id, actor(peers[2]), 1)
                .await
                .map_err(|_| FixtureError("initiate_zero"))?,
            ContinuationResult::QuotaReached
        );
        assert_eq!(
            repository
                .record_continuation(zero_match.id, actor(peers[0]), 1)
                .await
                .map_err(|_| FixtureError("confirm_zero"))?,
            ContinuationResult::Pending
        );
        let zero_usage: i64 =
            sqlx::query_scalar("SELECT count(*) FROM continuation_usage WHERE user_id = $1")
                .bind(peers[2])
                .fetch_one(database.acquire().await?.as_mut())
                .await?;
        assert_eq!(zero_usage, 0);
        Ok(())
    }
    .await;

    let cleanup_result = cleanup(&database, &users, &plans).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn expiration_clock_is_read_after_waiting_for_the_match_lock()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    cleanup(&database, &[first, second], &[]).await?;
    account(&database, first, "LockFirst").await?;
    account(&database, second, "LockSecond").await?;

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let match_record = record(
            first,
            second,
            OffsetDateTime::now_utc() + SignedDuration::milliseconds(500),
        );
        repository
            .create(match_record.clone())
            .await
            .map_err(|_| FixtureError("create_lock_match"))?;

        let mut connection = database.acquire().await?;
        let mut transaction = connection.begin().await?;
        sqlx::query("SELECT id FROM match_init WHERE id = $1 FOR UPDATE")
            .bind(match_record.id)
            .fetch_one(&mut *transaction)
            .await?;

        let waiting_repository = repository.clone();
        let waiting = tokio::spawn(async move {
            waiting_repository
                .record_continuation(match_record.id, actor(first), 1)
                .await
        });
        tokio::time::sleep(Duration::from_millis(700)).await;
        transaction.commit().await?;
        let outcome = waiting
            .await
            .map_err(|_| FixtureError("continuation_task"))?
            .map_err(|_| FixtureError("continuation_after_lock"))?;
        assert_eq!(outcome, ContinuationResult::Pending);

        let row = sqlx::query(
            "SELECT status, expires_at > clock_timestamp() AS future FROM match_init WHERE id = $1",
        )
        .bind(match_record.id)
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(row.try_get::<String, _>("status")?, "awaiting_continuation");
        assert!(row.try_get::<bool, _>("future")?);
        Ok(())
    }
    .await;

    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn message_creation_is_concurrently_idempotent_and_notifies_without_private_text()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    cleanup(&database, &[first, second], &[]).await?;
    account(&database, first, "MessageFirst").await?;
    account(&database, second, "MessageSecond").await?;

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let match_record = record(first, second, OffsetDateTime::now_utc() + SignedDuration::hours(24));
        matches
            .create(match_record.clone())
            .await
            .map_err(|_| FixtureError("create_message_match"))?;
        let key = Uuid::new_v4();
        let first_messages = messages.clone();
        let second_messages = messages.clone();
        let (left, right) = tokio::join!(
            first_messages.create_message(
                Uuid::new_v4(),
                match_record.id,
                actor(first),
                "private hello".to_owned(),
                key,
            ),
            second_messages.create_message(
                Uuid::new_v4(),
                match_record.id,
                actor(first),
                "private hello".to_owned(),
                key,
            )
        );
        let results = [
            left.map_err(|_| FixtureError("concurrent_message_left"))?,
            right.map_err(|_| FixtureError("concurrent_message_right"))?,
        ];
        let created = results
            .iter()
            .filter(|result| {
                matches!(
                    result,
                    MessageCreationResult::Available(creation) if creation.created
                )
            })
            .count();
        let replayed = results
            .iter()
            .filter(|result| {
                matches!(
                    result,
                    MessageCreationResult::Available(creation) if !creation.created
                )
            })
            .count();
        assert_eq!((created, replayed), (1, 1));
        let persisted_id = match &results[0] {
            MessageCreationResult::Available(creation) => creation.message.id,
            _ => return Err(FixtureError("unexpected_message_result").into()),
        };
        assert!(results.iter().all(|result| {
            matches!(result, MessageCreationResult::Available(creation) if creation.message.id == persisted_id)
        }));

        assert_eq!(
            messages
                .create_message(
                    Uuid::new_v4(),
                    match_record.id,
                    actor(first),
                    "different".to_owned(),
                    key,
                )
                .await
                .map_err(|_| FixtureError("message_conflict"))?,
            MessageCreationResult::IdempotencyConflict
        );
        let row = sqlx::query(
            "SELECT
               (SELECT count(*)::integer FROM chat_message WHERE match_id = $1) AS messages,
               (SELECT count(*)::integer FROM notification
                WHERE type = 'new_message' AND payload ->> 'message_id' = $2) AS notifications,
               (SELECT bool_and(NOT payload ? 'content') FROM notification
                WHERE type = 'new_message' AND payload ->> 'message_id' = $2) AS content_absent,
               (SELECT last_message_at IS NOT NULL FROM match_init WHERE id = $1) AS active",
        )
        .bind(match_record.id)
        .bind(persisted_id.hyphenated().to_string())
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(row.try_get::<i32, _>("messages")?, 1);
        assert_eq!(row.try_get::<i32, _>("notifications")?, 1);
        assert!(row.try_get::<bool, _>("content_absent")?);
        assert!(row.try_get::<bool, _>("active")?);
        Ok(())
    }
    .await;

    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn message_pagination_keeps_microseconds_and_read_through_skips_own_messages()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    cleanup(&database, &[first, second], &[]).await?;
    account(&database, first, "PageFirst").await?;
    account(&database, second, "PageSecond").await?;

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let match_record = record(
            first,
            second,
            OffsetDateTime::now_utc() + SignedDuration::hours(24),
        );
        matches
            .create(match_record.clone())
            .await
            .map_err(|_| FixtureError("create_page_match"))?;
        // Business timestamps, not UUID generation time/version, define pagination.
        let ids = [Uuid::now_v7(), Uuid::new_v4(), Uuid::now_v7()];
        sqlx::query(
            "INSERT INTO chat_message (id, match_id, sender_id, content, created_at) VALUES
               ($1, $4, $5, 'newest', '2030-08-16T12:00:00.123900Z'),
               ($2, $4, $6, 'middle', '2030-08-16T12:00:00.123800Z'),
               ($3, $4, $5, 'oldest', '2030-08-16T12:00:00.123700Z')",
        )
        .bind(ids[0])
        .bind(ids[1])
        .bind(ids[2])
        .bind(match_record.id)
        .bind(second)
        .bind(first)
        .execute(database.acquire().await?.as_mut())
        .await?;

        let first_page = match messages
            .messages_for_user(match_record.id, actor(first), 2, 0, None)
            .await
            .map_err(|_| FixtureError("first_message_page"))?
        {
            MatchCommandResult::Available(rows) => rows,
            _ => return Err(FixtureError("first_page_unavailable").into()),
        };
        assert_eq!(
            first_page
                .iter()
                .map(|row| row.message.content.as_str())
                .collect::<Vec<_>>(),
            ["newest", "middle"]
        );
        assert_eq!(first_page[0].cursor_at, "2030-08-16T12:00:00.123900Z");
        let cursor = PageCursor {
            at: histae_api_rust::shared::datetime::parse_timestamp(&first_page[0].cursor_at)?,
            id: first_page[0].message.id,
        };
        let second_page = match messages
            .messages_for_user(match_record.id, actor(first), 2, 0, Some(cursor))
            .await
            .map_err(|_| FixtureError("second_message_page"))?
        {
            MatchCommandResult::Available(rows) => rows,
            _ => return Err(FixtureError("second_page_unavailable").into()),
        };
        assert_eq!(
            second_page
                .iter()
                .map(|row| row.message.content.as_str())
                .collect::<Vec<_>>(),
            ["middle", "oldest"]
        );

        let read = messages
            .mark_messages_read_through(match_record.id, ids[0], actor(first))
            .await
            .map_err(|_| FixtureError("read_through"))?;
        assert!(matches!(
            read,
            MatchCommandResult::Available(Some(ref update)) if update.updated_count == 2
        ));
        let rows = sqlx::query(
            "SELECT sender_id, read_at IS NOT NULL AS is_read
             FROM chat_message WHERE match_id = $1 ORDER BY created_at DESC",
        )
        .bind(match_record.id)
        .fetch_all(database.acquire().await?.as_mut())
        .await?;
        assert!(rows.iter().all(|row| {
            let sender: Result<Uuid, _> = row.try_get("sender_id");
            let is_read: Result<bool, _> = row.try_get("is_read");
            matches!((sender, is_read), (Ok(id), Ok(read)) if read == (id == second))
        }));
        assert_eq!(
            messages
                .mark_message_read(match_record.id, ids[1], actor(first))
                .await
                .map_err(|_| FixtureError("read_own_message"))?,
            MatchCommandResult::Available(None)
        );
        Ok(())
    }
    .await;

    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn expired_match_transition_commits_while_the_new_message_is_refused()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    cleanup(&database, &[first, second], &[]).await?;
    account(&database, first, "ExpiredFirst").await?;
    account(&database, second, "ExpiredSecond").await?;

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let mut match_record = record(
            first,
            second,
            OffsetDateTime::now_utc() - SignedDuration::seconds(1),
        );
        match_record.status = MatchStatus::AwaitingContinuation;
        matches
            .create(match_record.clone())
            .await
            .map_err(|_| FixtureError("create_expired_message_match"))?;
        let result = messages
            .create_message(
                Uuid::new_v4(),
                match_record.id,
                actor(first),
                "too late".to_owned(),
                Uuid::new_v4(),
            )
            .await
            .map_err(|_| FixtureError("expired_message"))?;
        assert_eq!(
            result,
            MessageCreationResult::Unavailable(
                histae_api_rust::matches::domain::MatchAvailabilityFailure::Expired
            )
        );
        let row = sqlx::query(
            "SELECT status, purge_after IS NOT NULL AS purge_scheduled,
               (SELECT count(*)::integer FROM chat_message WHERE match_id = $1) AS messages
             FROM match_init WHERE id = $1",
        )
        .bind(match_record.id)
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(row.try_get::<String, _>("status")?, "expired");
        assert!(row.try_get::<bool, _>("purge_scheduled")?);
        assert_eq!(row.try_get::<i32, _>("messages")?, 0);
        Ok(())
    }
    .await;

    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn conversation_actions_recheck_the_callers_session_after_waiting()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    account(&database, first, "Sender").await?;
    account(&database, second, "Recipient").await?;
    let item = record(
        first,
        second,
        OffsetDateTime::now_utc() + SignedDuration::hours(24),
    );
    matches.create(item.clone()).await?;
    let key = Uuid::new_v4();
    let family = Uuid::new_v4();
    let revoked = histae_api_rust::matches::store::MatchActor {
        session_id: family,
        ..actor(first)
    };
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO refresh_token_family(id,user_id,created_at,last_refreshed_at,expires_at)
            VALUES($1,$2,now(),now(),now()+interval '1 day')",
    )
    .bind(family)
    .bind(first)
    .execute(&mut *connection)
    .await?;
    let mut tx = connection.begin().await?;
    sqlx::query(
        "UPDATE refresh_token_family SET revoked_at=now(),revocation_reason='logout' WHERE id=$1",
    )
    .bind(family)
    .execute(&mut *tx)
    .await?;
    let blocked = messages.create_message(
        Uuid::new_v4(),
        item.id,
        revoked,
        "Before closure".into(),
        key,
    );
    tokio::pin!(blocked);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut blocked)
            .await
            .is_err()
    );
    tx.commit().await?;
    assert!(matches!(
        blocked.await,
        Err(MatchStoreError::SessionRevoked)
    ));
    assert!(matches!(
        matches
            .record_reveal(item.id, revoked, PhotoRevealConsent::Granted)
            .await,
        Err(MatchStoreError::SessionRevoked)
    ));
    assert!(matches!(
        matches.record_continuation(item.id, revoked, 1).await,
        Err(MatchStoreError::SessionRevoked)
    ));
    assert!(matches!(
        matches.record_end(item.id, revoked).await,
        Err(MatchStoreError::SessionRevoked)
    ));
    assert!(matches!(
        messages
            .messages_for_user(item.id, revoked, 20, 0, None)
            .await,
        Err(MatchStoreError::SessionRevoked)
    ));
    assert!(matches!(
        messages
            .mark_messages_read_through(item.id, Uuid::new_v4(), revoked)
            .await,
        Err(MatchStoreError::SessionRevoked)
    ));
    let mut expired = actor(first);
    expired.access_expires_at_seconds = 0;
    assert!(matches!(
        matches.record_end(item.id, expired).await,
        Err(MatchStoreError::SessionRevoked)
    ));
    let mut foreign = actor(first);
    foreign.session_id = actor(second).session_id;
    assert!(matches!(
        matches.record_end(item.id, foreign).await,
        Err(MatchStoreError::SessionRevoked)
    ));

    drop(connection);
    assert!(
        matches!(messages.create_message(Uuid::new_v4(),item.id,actor(first),"Before closure".into(),key).await?,
        MessageCreationResult::Available(created) if created.created)
    );
    cleanup(&database, &[first, second], &[]).await?;
    Ok(())
}

#[tokio::test]
async fn participant_ban_and_deletion_while_waiting_prevent_message_creation()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    for statement in [
        "UPDATE user_account SET is_banned=true WHERE user_id=$1",
        "UPDATE user_account SET deleted_at=now() WHERE user_id=$1",
    ] {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        account(&database, first, "Sender").await?;
        account(&database, second, "Recipient").await?;
        let item = record(
            first,
            second,
            OffsetDateTime::now_utc() + SignedDuration::hours(24),
        );
        matches.create(item.clone()).await?;
        let mut connection = database.acquire().await?;
        let mut tx = connection.begin().await?;
        sqlx::query(statement)
            .bind(second)
            .execute(&mut *tx)
            .await?;
        let blocked = messages.create_message(
            Uuid::new_v4(),
            item.id,
            actor(first),
            "Pending".into(),
            Uuid::new_v4(),
        );
        tokio::pin!(blocked);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut blocked)
                .await
                .is_err()
        );
        tx.commit().await?;
        assert!(matches!(
            blocked.await,
            Err(MatchStoreError::Database(DatabaseError::AccountUnavailable))
                | Ok(MessageCreationResult::Unavailable(
                    MatchAvailabilityFailure::NotFound
                ))
        ));
        assert!(matches.list_for_user(first, 20, 0, None).await?.is_empty());
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_message WHERE match_id=$1")
            .bind(item.id)
            .fetch_one(&mut *connection)
            .await?;
        assert_eq!(count, 0);
        drop(connection);
        cleanup(&database, &[first, second], &[]).await?;
    }
    Ok(())
}

#[tokio::test]
async fn ending_a_match_is_atomic_idempotent_and_revokes_all_mobile_conversation_access()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    account(&database, first, "EndFirst").await?;
    account(&database, second, "EndSecond").await?;
    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let item = record(first, second, OffsetDateTime::now_utc() + SignedDuration::hours(24));
        matches.create(item.clone()).await.map_err(|_| FixtureError("create_end_match"))?;
        let key = Uuid::new_v4();
        let created = messages.create_message(Uuid::new_v4(), item.id, actor(first), "Before closure".to_owned(), key)
            .await.map_err(|_| FixtureError("message_before_end"))?;
        let MessageCreationResult::Available(created) = created else { panic!("message must be created") };
        assert_eq!(matches.record_end(item.id, actor(Uuid::new_v4())).await.map_err(|_| FixtureError("foreign_end"))?, None);
        assert_eq!(matches.record_end(Uuid::new_v4(), actor(first)).await.map_err(|_| FixtureError("missing_end"))?, None);
        let (left, right) = tokio::join!(matches.record_end(item.id, actor(first)), matches.record_end(item.id, actor(second)));
        let left = left.map_err(|_| FixtureError("end_first"))?.expect("match");
        let right = right.map_err(|_| FixtureError("end_second"))?.expect("match");
        assert_ne!(left.changed, right.changed, "only one concurrent caller changes the match");
        assert_eq!(left.participant_ids, [item.user1_id, item.user2_id]);
        assert_eq!(right.participant_ids, left.participant_ids);
        let deadline: time::OffsetDateTime = sqlx::query_scalar("SELECT purge_after FROM match_init WHERE id = $1")
            .bind(item.id).fetch_one(database.acquire().await?.as_mut()).await?;
        assert!((deadline - OffsetDateTime::now_utc()).whole_days() >= 29);
        for participant in [first, second] {
            assert!(!matches.record_end(item.id, actor(participant)).await.map_err(|_| FixtureError("end_retry"))?.expect("match").changed);
            assert!(matches.list_for_user(participant, 20, 0, None).await.map_err(|_| FixtureError("ended_list"))?.is_empty());
            assert_eq!(messages.messages_for_user(item.id, actor(participant), 20, 0, None).await.map_err(|_| FixtureError("ended_messages"))?,
                MatchCommandResult::Unavailable(MatchAvailabilityFailure::InvalidState));
            assert_eq!(matches.record_reveal(item.id, actor(participant), PhotoRevealConsent::Granted).await.map_err(|_| FixtureError("ended_reveal"))?,
                MatchCommandResult::Unavailable(MatchAvailabilityFailure::InvalidState));
            assert_eq!(matches.record_continuation(item.id, actor(participant), 1).await.map_err(|_| FixtureError("ended_continue"))?, ContinuationResult::InvalidState);
            assert_eq!(messages.create_message(Uuid::new_v4(), item.id, actor(participant), "After closure".to_owned(), Uuid::new_v4())
                .await.map_err(|_| FixtureError("ended_send"))?, MessageCreationResult::Unavailable(MatchAvailabilityFailure::InvalidState));
        }
        assert_eq!(messages.create_message(Uuid::new_v4(), item.id, actor(first), "Before closure".to_owned(), key)
            .await.map_err(|_| FixtureError("ended_replay"))?, MessageCreationResult::Unavailable(MatchAvailabilityFailure::InvalidState));
        assert_eq!(messages.mark_message_read(item.id, created.message.id, actor(second)).await.map_err(|_| FixtureError("ended_read"))?,
            MatchCommandResult::Unavailable(MatchAvailabilityFailure::InvalidState));
        assert_eq!(messages.mark_messages_read_through(item.id, created.message.id, actor(second)).await.map_err(|_| FixtureError("ended_read_through"))?,
            MatchCommandResult::Unavailable(MatchAvailabilityFailure::InvalidState));
        let row = sqlx::query("SELECT status, purge_after, (SELECT count(*) FROM chat_message WHERE match_id = $1) AS message_count,
            (SELECT count(*) FROM user_block WHERE blocker_id = ANY($2) OR blocked_id = ANY($2)) AS block_count FROM match_init WHERE id = $1")
            .bind(item.id).bind(vec![first, second]).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(row.try_get::<String, _>("status")?, "ended");
        assert_eq!(row.try_get::<time::OffsetDateTime, _>("purge_after")?, deadline);
        assert_eq!(row.try_get::<i64, _>("message_count")?, 1);
        assert_eq!(row.try_get::<i64, _>("block_count")?, 0);
        Ok(())
    }.await;
    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn ending_pending_confirmed_and_expired_matches_preserves_retention_and_usage()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let matches = PgMatchRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    account(&database, first, "EndStatesFirst").await?;
    account(&database, second, "EndStatesSecond").await?;
    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        sqlx::query("INSERT INTO continuation_usage (user_id, week_start, used_count) VALUES ($1, date_trunc('week', CURRENT_DATE)::date, 1)")
            .bind(first).execute(database.acquire().await?.as_mut()).await?;
        for status in [MatchStatus::AwaitingContinuation, MatchStatus::Confirmed, MatchStatus::Expired] {
            let mut item = record(first, second, OffsetDateTime::now_utc() - SignedDuration::seconds(1));
            item.status = status;
            item.purge_after = (status == MatchStatus::Expired).then(|| OffsetDateTime::now_utc() + SignedDuration::days(1));
            matches.create(item.clone()).await.map_err(|_| FixtureError("create_end_state"))?;
            assert!(matches.record_end(item.id, actor(second)).await.map_err(|_| FixtureError("end_state"))?.expect("match").changed);
            let deadline: time::OffsetDateTime = sqlx::query_scalar("SELECT purge_after FROM match_init WHERE id = $1")
                .bind(item.id).fetch_one(database.acquire().await?.as_mut()).await?;
            if let Some(expected) = item.purge_after { assert_eq!(histae_api_rust::shared::datetime::unix_micros(deadline), histae_api_rust::shared::datetime::unix_micros(expected)); }
            let used: i16 = sqlx::query_scalar("SELECT used_count FROM continuation_usage WHERE user_id = $1").bind(first).fetch_one(database.acquire().await?.as_mut()).await?;
            assert_eq!(used, 1);
            sqlx::query("DELETE FROM match_init WHERE id = $1").bind(item.id).execute(database.acquire().await?.as_mut()).await?;
        }
        Ok(())
    }.await;
    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn messages_waiting_behind_a_closure_cannot_reopen_the_match()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = postgres_config()?;
    config.application_name = "histae-rust-end-race";
    let database = Database::connect(&config).await?;
    let matches = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    account(&database, first, "EndRaceFirst").await?;
    account(&database, second, "EndRaceSecond").await?;
    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let item = record(first, second, OffsetDateTime::now_utc() + SignedDuration::hours(24));
        matches.create(item.clone()).await.map_err(|_| FixtureError("create_end_race"))?;
        let mut connection = database.acquire().await?;
        let mut transaction = connection.begin().await?;
        sqlx::query("SELECT id FROM match_init WHERE id = $1 FOR UPDATE").bind(item.id).fetch_one(&mut *transaction).await?;
        let end = matches.record_end(item.id, actor(first));
        tokio::pin!(end);
        // Drive the real closure until it is blocked on our transaction.
        let wait = async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE application_name = 'histae-rust-end-race'
                    AND wait_event_type = 'Lock' AND query LIKE 'SELECT user1_id, user2_id, status FROM match_init%')")
                    .fetch_one(database.acquire().await?.as_mut()).await?;
                if waiting { return Ok::<_, Box<dyn std::error::Error>>(()); }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = &mut end => panic!("closure completed before lock release: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(3), wait) => { result??; }
        }
        let send = messages.create_message(Uuid::new_v4(), item.id, actor(second), "Queued message".to_owned(), Uuid::new_v4());
        tokio::pin!(send);
        tokio::select! {
            result = &mut send => panic!("message completed before lock release: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(30)) => {}
        }
        transaction.commit().await?;
        let (ended, sent) = tokio::join!(end, send);
        assert!(ended.map_err(|_| FixtureError("queued_end"))?.expect("match").changed);
        assert_eq!(sent.map_err(|_| FixtureError("queued_send"))?, MessageCreationResult::Unavailable(MatchAvailabilityFailure::InvalidState));
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_message WHERE match_id = $1").bind(item.id).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(count, 0);
        Ok(())
    }.await;
    let cleanup_result = cleanup(&database, &[first, second], &[]).await;
    test_result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn free_credits_reserve_atomically_and_both_users_pay_only_at_confirmation()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let owner = Uuid::new_v4();
    let peers = (0..3).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
    let mut users = peers.clone();
    users.push(owner);
    for user in &users {
        account(&database, *user, "Credits").await?;
    }
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let mut matches = Vec::new();
        for peer in &peers {
            let m = record(
                owner,
                *peer,
                OffsetDateTime::now_utc() - SignedDuration::seconds(1),
            );
            repository
                .create(m.clone())
                .await
                .map_err(|_| FixtureError("credit_match"))?;
            matches.push(m);
        }
        for m in &matches[..1] {
            assert_eq!(
                repository
                    .record_continuation(m.id, actor(owner), 1)
                    .await?,
                ContinuationResult::Pending
            );
        }
        assert_eq!(
            repository
                .record_continuation(matches[0].id, actor(owner), 1)
                .await?,
            ContinuationResult::AlreadyRecorded
        );
        let choices: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT user_id,(payload->>'actor_id')::uuid FROM notification
             WHERE type='continuation_requested' AND payload->>'match_id'=$1",
        )
        .bind(matches[0].id.to_string())
        .fetch_all(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(
            choices,
            vec![(peers[0], owner)],
            "only the undecided partner is notified once"
        );
        let (a, b) = tokio::join!(
            repository.record_continuation(matches[1].id, actor(owner), 1),
            repository.record_continuation(matches[2].id, actor(owner), 1)
        );
        let results = [a?, b?];
        assert!(results.contains(&ContinuationResult::Pending));
        assert!(results.contains(&ContinuationResult::QuotaReached));
        let before = repository
            .quota_snapshot(owner, OffsetDateTime::now_utc())
            .await?;
        assert_eq!(
            (before.used, before.reserved, before.remaining),
            (0, 2, Some(0))
        );
        assert_eq!(
            repository
                .record_continuation(matches[0].id, actor(peers[0]), 1)
                .await?,
            ContinuationResult::Confirmed
        );
        assert_eq!(
            repository
                .record_continuation(matches[0].id, actor(owner), 1)
                .await?,
            ContinuationResult::AlreadyConfirmed
        );
        for user in [owner, peers[0]] {
            assert_eq!(
                repository
                    .quota_snapshot(user, OffsetDateTime::now_utc())
                    .await?
                    .used,
                1
            );
        }
        let confirmed: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM notification WHERE type='conversation_continued'
             AND payload->>'match_id'=$1 ORDER BY user_id",
        )
        .bind(matches[0].id.to_string())
        .fetch_all(database.acquire().await?.as_mut())
        .await?;
        let mut expected = vec![owner, peers[0]];
        expected.sort();
        assert_eq!(
            confirmed, expected,
            "both participants are notified once on confirmation"
        );
        let reserved_index = if results[0] == ContinuationResult::Pending {
            1
        } else {
            2
        };
        repository
            .record_end(matches[reserved_index].id, actor(peers[reserved_index]))
            .await?;
        let after = repository
            .quota_snapshot(owner, OffsetDateTime::now_utc())
            .await?;
        assert_eq!(
            (after.used, after.reserved, after.remaining),
            (1, 0, Some(1))
        );
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn decision_window_pauses_sends_keeps_history_and_never_reopens_old_matches()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let messages = PgMatchMessageRepository::new(database.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Paused").await?;
    }
    let result: Result<(),Box<dyn std::error::Error>>=async {
        let m=record(users[0],users[1],OffsetDateTime::now_utc()+SignedDuration::hours(24)); repository.create(m.clone()).await?;
        let key=Uuid::new_v4();
        assert!(matches!(messages.create_message(Uuid::new_v4(),m.id,actor(users[0]),"Before pause".into(),key).await?,MessageCreationResult::Available(_)));
        sqlx::query("UPDATE match_init SET expires_at=clock_timestamp()-INTERVAL '1 second' WHERE id=$1").bind(m.id).execute(database.acquire().await?.as_mut()).await?;
        let replay=messages.create_message(Uuid::new_v4(),m.id,actor(users[0]),"Before pause".into(),key).await?;
        assert_eq!(replay,MessageCreationResult::Unavailable(MatchAvailabilityFailure::InvalidState));
        assert!(matches!(messages.messages_for_user(m.id,actor(users[1]),20,0,None).await?,MatchCommandResult::Available(rows) if rows.len()==1));
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),0).await?,ContinuationResult::PlanChanged);
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),1).await?,ContinuationResult::Pending);
        assert_eq!(repository.record_continuation(m.id,actor(users[1]),1).await?,ContinuationResult::Confirmed);
        assert!(matches!(messages.create_message(Uuid::new_v4(),m.id,actor(users[0]),"After agreement".into(),Uuid::new_v4()).await?,MessageCreationResult::Available(_)));
        sqlx::query("UPDATE match_init SET status='active',expires_at=clock_timestamp()-INTERVAL '25 hours' WHERE id=$1").bind(m.id).execute(database.acquire().await?.as_mut()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[0]), 1).await?,ContinuationResult::Expired);
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn advertising_stock_expires_at_week_reset_and_free_redemptions_stop_at_five()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Advertising").await?;
    }
    let result: Result<(),Box<dyn std::error::Error>>=async {
        for user in users {
            sqlx::query("INSERT INTO continuation_wallet(user_id,advertising_credits) VALUES($1,3)").bind(user).execute(database.acquire().await?.as_mut()).await?;
            sqlx::query("INSERT INTO continuation_usage(user_id,week_start,used_count,free_used_count) VALUES($1,date_trunc('week',clock_timestamp() AT TIME ZONE 'UTC')::date,2,2)").bind(user).execute(database.acquire().await?.as_mut()).await?;
        }
        let m=record(users[0],users[1],OffsetDateTime::now_utc()-SignedDuration::seconds(1)); repository.create(m.clone()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[0]), 1).await?,ContinuationResult::Pending);
        let reserved=repository.quota_snapshot(users[0],OffsetDateTime::now_utc()).await?;
        assert_eq!((reserved.advertising_balance,reserved.advertising_remaining),(3,2));
        assert_eq!(repository.record_continuation(m.id,actor(users[1]), 1).await?,ContinuationResult::Confirmed);
        assert_eq!(repository.quota_snapshot(users[0],OffsetDateTime::now_utc()).await?.advertising_balance,2);
        // Five successful continuations are a separate ceiling, even with stock.
        sqlx::query("UPDATE continuation_usage SET used_count=5 WHERE user_id=$1").bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        let now=OffsetDateTime::now_utc();let quota=repository.quota_snapshot(users[0],now).await?;
        assert_eq!(quota.remaining,Some(0));assert_eq!(quota.advertising_balance,2);
        let next_monday = (histae_api_rust::matches::domain::start_of_utc_week(now).expect("representable week") + SignedDuration::days(7))
            .midnight().assume_utc();
        let before_reset = repository.quota_snapshot(users[0],next_monday-SignedDuration::microseconds(1)).await?;
        assert_eq!((before_reset.used,before_reset.advertising_balance,before_reset.remaining), (5,2,Some(0)));
        let next=repository.quota_snapshot(users[0],next_monday).await?;
        assert_eq!((next.used,next.free_remaining,next.advertising_balance,next.remaining),(0,2,0,Some(2)));
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn confirming_a_free_reservation_after_reset_charges_its_original_week()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::matches::domain::start_of_utc_week;

    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Weekly free credit").await?;
    }
    let result = async {
        let m = record(
            users[0],
            users[1],
            OffsetDateTime::now_utc() - SignedDuration::seconds(1),
        );
        repository.create(m.clone()).await?;
        assert_eq!(
            repository
                .record_continuation(m.id, actor(users[0]), 1)
                .await?,
            ContinuationResult::Pending
        );
        let week = start_of_utc_week(OffsetDateTime::now_utc()).expect("representable week");
        let previous_week = week - SignedDuration::days(7);
        let mut connection = database.acquire().await?;
        sqlx::query(
            "INSERT INTO continuation_usage(user_id,week_start,used_count,free_used_count)
             VALUES($1,$2,1,1)",
        )
        .bind(users[0])
        .bind(previous_week)
        .execute(&mut *connection)
        .await?;
        sqlx::query(
            "UPDATE continuation_reservation SET week_start=$3 WHERE match_id=$1 AND user_id=$2",
        )
        .bind(m.id)
        .bind(users[0])
        .bind(previous_week)
        .execute(&mut *connection)
        .await?;
        drop(connection);

        let quota = repository
            .quota_snapshot(users[0], OffsetDateTime::now_utc())
            .await?;
        assert_eq!(
            (quota.used, quota.free_remaining, quota.reserved),
            (0, 2, 1)
        );
        assert_eq!(
            repository
                .record_continuation(m.id, actor(users[1]), 1)
                .await?,
            ContinuationResult::Confirmed
        );
        let usage: Vec<(i16, i16)> = sqlx::query_as(
            "SELECT used_count,free_used_count FROM continuation_usage
             WHERE user_id=$1 ORDER BY week_start",
        )
        .bind(users[0])
        .fetch_all(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(usage, [(1, 2), (1, 0)]);
        let first = repository
            .quota_snapshot(users[0], OffsetDateTime::now_utc())
            .await?;
        let second = repository
            .quota_snapshot(users[1], OffsetDateTime::now_utc())
            .await?;
        assert_eq!(
            (first.used, first.free_remaining, first.reserved),
            (1, 2, 0)
        );
        assert_eq!((second.used, second.free_remaining), (1, 1));
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn previous_week_advertising_reservations_require_fresh_agreement()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Weekly credits").await?;
    }
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let mut connection = database.acquire().await?;
        sqlx::query("INSERT INTO continuation_wallet(user_id,advertising_credits) VALUES($1,3)")
            .bind(users[0]).execute(&mut *connection).await?;
        sqlx::query("INSERT INTO continuation_usage(user_id,week_start,used_count,free_used_count) VALUES($1,date_trunc('week',clock_timestamp() AT TIME ZONE 'UTC')::date,2,2)")
            .bind(users[0]).execute(&mut *connection).await?;
        drop(connection);
        let m = record(users[0], users[1], OffsetDateTime::now_utc()-SignedDuration::seconds(1));
        repository.create(m.clone()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),1).await?, ContinuationResult::Pending);
        let mut connection = database.acquire().await?;
        for statement in [
            "UPDATE continuation_wallet SET week_start=week_start-7 WHERE user_id=$1",
            "UPDATE continuation_usage SET week_start=week_start-7 WHERE user_id=$1",
            "UPDATE continuation_reservation SET week_start=week_start-7 WHERE user_id=$1",
        ] {
            sqlx::query(statement)
                .bind(users[0]).execute(&mut *connection).await?;
        }
        drop(connection);
        let quota = repository.quota_snapshot(users[0], OffsetDateTime::now_utc()).await?;
        assert_eq!((quota.free_remaining, quota.advertising_balance, quota.reserved, quota.remaining), (2,0,0,Some(2)));
        let listed = repository.list_for_user(users[0],20,0,None).await?;
        assert!(!listed.iter().find(|row|row.record.id==m.id).ok_or(FixtureError("weekly match"))?.my_continued);
        // The owner can explicitly accept again using this week's free credit.
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),1).await?, ContinuationResult::Pending);
        let source: String = sqlx::query_scalar("SELECT source FROM continuation_reservation WHERE match_id=$1 AND user_id=$2")
            .bind(m.id).bind(users[0]).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(source,"free");
        // Also exercise a partner accepting before the expired owner comes back.
        sqlx::query("UPDATE continuation_reservation SET source='advertising',week_start=week_start-7 WHERE match_id=$1 AND user_id=$2")
            .bind(m.id).bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[1]),1).await?, ContinuationResult::Pending);
        for user in users { assert_eq!(repository.quota_snapshot(user,OffsetDateTime::now_utc()).await?.used,0); }
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),1).await?, ContinuationResult::Confirmed);
        for user in users {
            let quota = repository.quota_snapshot(user,OffsetDateTime::now_utc()).await?;
            assert_eq!((quota.used,quota.free_remaining,quota.advertising_balance),(1,1,0));
        }
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn advertising_rewards_reset_old_balances_without_carrying_late_proofs()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::advertising::{
        domain::{RewardPlatform, RewardStatus},
        pg::RewardRepository,
        ssv::Callback,
    };
    use histae_api_rust::matches::domain::start_of_utc_week;
    let database = Database::connect(&postgres_config()?).await?;
    let mut config = histae_api_rust::config::AppConfig::from_env()?;
    config.advertising.enabled = true;
    config.advertising.android_ad_unit = "ca-app-pub-3940256099942544/5224354917".into();
    let repository = PgMatchRepository::new(database.clone());
    let rewards = RewardRepository::new(database.clone(), config.advertising.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Weekly reward").await?;
    }
    let proof = |intent_id: Uuid, event: time::OffsetDateTime| Callback {
        intent_id,
        ad_unit: "5224354917".into(),
        transaction_id: intent_id.simple().to_string(),
        timestamp_ms: histae_api_rust::shared::datetime::unix_millis(event),
        reward_amount: 1,
        reward_item: "continuation_credit".into(),
    };
    let result: Result<(), Box<dyn std::error::Error>> = async {
        sqlx::query("INSERT INTO continuation_wallet(user_id,advertising_credits,week_start) VALUES($1,3,date_trunc('week',clock_timestamp() AT TIME ZONE 'UTC')::date-7),($2,2,date_trunc('week',clock_timestamp() AT TIME ZONE 'UTC')::date)")
            .bind(users[0]).bind(users[1]).execute(database.acquire().await?.as_mut()).await?;
        let intent = rewards.create(users[0],RewardPlatform::Android).await?;
        let event=OffsetDateTime::now_utc();
        let (a,b)=tokio::join!(rewards.complete(proof(intent.id,event)),rewards.complete(proof(intent.id,event)));
        a?;b?;
        assert_eq!(
            rewards.status(users[0], intent.id).await?.status,
            RewardStatus::Credited
        );
        assert_eq!(repository.quota_snapshot(users[0],OffsetDateTime::now_utc()).await?.advertising_balance,1);
        let sunday = start_of_utc_week(OffsetDateTime::now_utc()).expect("representable week").midnight().assume_utc()-SignedDuration::minutes(1);
        let id=Uuid::new_v4();
        // Stretch this fixture's intent window to exercise a prior-week proof on
        // every test day, without changing the host or PostgreSQL clock.
        sqlx::query("INSERT INTO advertising_reward_intent(id,user_id,ad_unit,created_at,expires_at) VALUES($1,$2,$3,$4,clock_timestamp()+INTERVAL '15 minutes')")
            .bind(id).bind(users[1]).bind(&config.advertising.android_ad_unit).bind(sunday-SignedDuration::minutes(1))
            .execute(database.acquire().await?.as_mut()).await?;
        rewards.complete(proof(id,sunday)).await?;
        rewards.complete(proof(id,sunday)).await?;
        assert_eq!(
            rewards.status(users[1], id).await?.status,
            RewardStatus::Expired
        );
        let discarded: bool = sqlx::query_scalar("SELECT completed_at IS NOT NULL AND transaction_hash IS NOT NULL AND credited_at IS NULL FROM advertising_reward_intent WHERE id=$1")
            .bind(id)
            .fetch_one(database.acquire().await?.as_mut())
            .await?;
        assert!(
            discarded,
            "a stale proof is consumed without claiming a credit grant"
        );
        assert_eq!(repository.quota_snapshot(users[1],OffsetDateTime::now_utc()).await?.advertising_balance,2);
        let intent = rewards.create(users[1],RewardPlatform::Android).await?;
        rewards.complete(proof(intent.id,OffsetDateTime::now_utc())).await?;
        assert_eq!(repository.quota_snapshot(users[1],OffsetDateTime::now_utc()).await?.advertising_balance,3);
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn advertising_rewards_are_bound_unique_capped_and_cancellable()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::advertising::{
        domain::{RewardPlatform, RewardStatus},
        error::RewardError,
        pg::RewardRepository,
        ssv::Callback,
    };
    let database = Database::connect(&postgres_config()?).await?;
    let mut config = histae_api_rust::config::AppConfig::from_env()?;
    config.advertising.enabled = true;
    config.advertising.android_ad_unit = "ca-app-pub-3940256099942544/5224354917".into();
    let rewards = RewardRepository::new(database.clone(), config.advertising.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Reward").await?;
    }
    let prefix = Uuid::new_v4().simple().to_string();
    let proof = |id, transaction: &str| Callback {
        intent_id: id,
        ad_unit: "5224354917".into(),
        transaction_id: format!("{prefix}{transaction}"),
        timestamp_ms: histae_api_rust::shared::datetime::unix_millis(OffsetDateTime::now_utc()),
        reward_amount: 1,
        reward_item: "continuation_credit".into(),
    };
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let intent = rewards.create(users[0], RewardPlatform::Android).await?;
        assert_eq!(
            rewards.create(users[0], RewardPlatform::Android).await?.id,
            intent.id
        );
        assert_eq!(
            rewards.status(users[1], intent.id).await.unwrap_err(),
            RewardError::NotFound
        );
        let mut bad = proof(intent.id, "abcd00");
        bad.reward_amount = 2;
        assert_eq!(
            rewards.complete(bad).await.unwrap_err(),
            RewardError::InvalidProof
        );
        let mut bad = proof(intent.id, "abcd00");
        bad.ad_unit = "9999999999".into();
        assert_eq!(
            rewards.complete(bad).await.unwrap_err(),
            RewardError::InvalidProof
        );
        let (a, b) = tokio::join!(
            rewards.complete(proof(intent.id, "abcd00")),
            rewards.complete(proof(intent.id, "abcd00"))
        );
        a?;
        b?;
        assert_eq!(
            rewards.status(users[0], intent.id).await?.status,
            RewardStatus::Credited
        );
        let repo = PgMatchRepository::new(database.clone());
        assert_eq!(
            repo.quota_snapshot(users[0], OffsetDateTime::now_utc())
                .await?
                .advertising_balance,
            1
        );
        let other = rewards.create(users[1], RewardPlatform::Android).await?;
        assert_eq!(
            rewards
                .complete(proof(other.id, "abcd00"))
                .await
                .unwrap_err(),
            RewardError::InvalidProof
        );
        assert_eq!(
            rewards.status(users[1], other.id).await?.status,
            RewardStatus::Pending
        );
        rewards.cancel(users[1], other.id).await?;
        assert_eq!(
            rewards
                .complete(proof(other.id, "abcd01"))
                .await
                .unwrap_err(),
            RewardError::InvalidProof
        );
        assert_eq!(
            rewards.status(users[1], other.id).await?.status,
            RewardStatus::Cancelled
        );
        for transaction in ["abcd02", "abcd03"] {
            let intent = rewards.create(users[0], RewardPlatform::Android).await?;
            rewards.complete(proof(intent.id, transaction)).await?;
        }
        assert_eq!(
            rewards
                .create(users[0], RewardPlatform::Android)
                .await
                .unwrap_err(),
            RewardError::StockFull
        );
        sqlx::query("INSERT INTO user_subscription(user_id,plan) VALUES($1,'premium')")
            .bind(users[1])
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert_eq!(
            rewards
                .create(users[1], RewardPlatform::Android)
                .await
                .unwrap_err(),
            RewardError::NotEligible
        );
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn final_agreement_rechecks_plans_and_consents_without_partial_debits()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository = PgMatchRepository::new(database.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Consent").await?;
    }
    let result: Result<(),Box<dyn std::error::Error>>=async {
        sqlx::query("INSERT INTO user_subscription(user_id,plan) VALUES($1,'premium')").bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        let m=record(users[0],users[1],OffsetDateTime::now_utc()-SignedDuration::seconds(1));repository.create(m.clone()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),0).await?,ContinuationResult::Pending);
        sqlx::query("DELETE FROM user_subscription WHERE user_id=$1").bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[1]),1).await?,ContinuationResult::Pending);
        assert_eq!(repository.quota_snapshot(users[1],OffsetDateTime::now_utc()).await?.used,0);
        let continued: bool=sqlx::query_scalar("SELECT continued FROM match_state WHERE match_id=$1 AND user_id=$2").bind(m.id).bind(users[0]).fetch_one(database.acquire().await?.as_mut()).await?;
        assert!(!continued);
        sqlx::query("UPDATE user_consent SET withdrawn_at=clock_timestamp() WHERE user_id=$1 AND consent_type='privacy_notice_acknowledgement'").bind(users[1]).execute(database.acquire().await?.as_mut()).await?;
        assert!(repository.record_continuation(m.id,actor(users[0]),1).await.is_err());
        assert_eq!(repository.quota_snapshot(users[0],OffsetDateTime::now_utc()).await?.used,0);
        assert_eq!(repository.quota_snapshot(users[1],OffsetDateTime::now_utc()).await?.used,0);
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn credits_export_and_erasure_include_own_data_and_release_partner_reservations()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::{
        advertising::{
            domain::{RewardPlatform, RewardStatus},
            error::RewardError,
            pg::RewardRepository,
            ssv::Callback,
        },
        privacy::export::{DataExportStore, JsonExportWriter, pg::PgDataExportStore},
    };
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let database = Database::connect(&postgres_config()?).await?;
    let mut config = histae_api_rust::config::AppConfig::from_env()?;
    config.advertising.enabled = true;
    config.advertising.android_ad_unit = "ca-app-pub-3940256099942544/5224354917".into();
    let repository = PgMatchRepository::new(database.clone());
    let rewards = RewardRepository::new(database.clone(), config.advertising.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Credit privacy").await?;
    }
    let export_path =
        std::env::temp_dir().join(format!("histae-credit-export-{}.json", Uuid::new_v4()));
    let result: Result<(),Box<dyn std::error::Error>>=async {
        sqlx::query("INSERT INTO continuation_wallet(user_id,advertising_credits) VALUES($1,2),($2,1)").bind(users[0]).bind(users[1]).execute(database.acquire().await?.as_mut()).await?;
        let partner_match=record(users[0],users[1],OffsetDateTime::now_utc()-SignedDuration::seconds(1));repository.create(partner_match.clone()).await?;
        let own_match=record(users[0],users[2],OffsetDateTime::now_utc()-SignedDuration::seconds(1));repository.create(own_match.clone()).await?;
        assert_eq!(repository.record_continuation(partner_match.id,actor(users[1]),1).await?,ContinuationResult::Pending);
        assert_eq!(repository.record_continuation(own_match.id,actor(users[0]),1).await?,ContinuationResult::Pending);
        let own_reward=rewards.create(users[0], RewardPlatform::Android).await?;
        let partner_reward=rewards.create(users[1], RewardPlatform::Android).await?;
        let transaction=Uuid::new_v4().simple().to_string();
        rewards.complete(Callback { intent_id:own_reward.id,ad_unit:"5224354917".into(),transaction_id:transaction.clone(),timestamp_ms:histae_api_rust::shared::datetime::unix_millis(OffsetDateTime::now_utc()),reward_amount:1,reward_item:"continuation_credit".into() }).await?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(&export_path)?;
        let mut writer=JsonExportWriter::new(tokio::fs::File::from_std(file),1024*1024);
        writer.start_object(None).await.map_err(|_|FixtureError("export_start"))?;
        PgDataExportStore::new(database.clone()).write_snapshot(users[0],&mut writer,1).await.map_err(|_|FixtureError("credit_export"))?;
        writer.end_object().await.map_err(|_|FixtureError("export_end"))?;
        let (file,_)=writer.finish().await.map_err(|_|FixtureError("export_finish"))?;file.sync_all().await?;drop(file);
        let export: serde_json::Value=serde_json::from_slice(&tokio::fs::read(&export_path).await?)?;
        assert_eq!(export["continuation_wallet"]["advertising_credits"],3);
        assert_eq!(export["continuation_reservations"].as_array().expect("reservations").len(),1);
        assert_eq!(export["continuation_reservations"][0]["match_id"],own_match.id.to_string());
        assert_eq!(export["advertising_rewards"].as_array().expect("rewards").len(),1);
        assert_eq!(export["advertising_rewards"][0]["id"],own_reward.id.to_string());
        assert!(export["advertising_rewards"][0].get("transaction_hash").is_none());
        sqlx::query("SELECT fct_anonymize_user($1)").bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        let remaining: i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM continuation_wallet WHERE user_id=$1)+(SELECT count(*) FROM advertising_reward_intent WHERE user_id=$1)+(SELECT count(*) FROM continuation_reservation WHERE match_id=ANY($2))")
            .bind(users[0]).bind(vec![own_match.id,partner_match.id]).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(remaining,0);
        let peer=repository.quota_snapshot(users[1],OffsetDateTime::now_utc()).await?;
        assert_eq!((peer.free_remaining,peer.advertising_balance,peer.reserved),(2,1,0));
        assert_eq!(rewards.status(users[1],partner_reward.id).await?.status, RewardStatus::Pending);
        assert_eq!(rewards.complete(Callback { intent_id:own_reward.id,ad_unit:"5224354917".into(),transaction_id:transaction,timestamp_ms:histae_api_rust::shared::datetime::unix_millis(OffsetDateTime::now_utc()),reward_amount:1,reward_item:"continuation_credit".into() }).await.unwrap_err(),RewardError::NotFound);
        Ok(())
    }.await;
    let _ = tokio::fs::remove_file(export_path).await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn subscription_changes_wait_with_confirmation_and_require_fresh_paid_agreement()
-> Result<(), Box<dyn std::error::Error>> {
    let mut configuration = postgres_config()?;
    configuration.application_name = "histae-continuation-subscription-race";
    let database = Database::connect(&configuration).await?;
    let repository = PgMatchRepository::new(database.clone());
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for user in users {
        account(&database, user, "Subscription race").await?;
    }
    let result: Result<(),Box<dyn std::error::Error>>=async {
        sqlx::query("INSERT INTO user_subscription(user_id,plan) VALUES($1,'premium')").bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        let m=record(users[0],users[1],OffsetDateTime::now_utc()-SignedDuration::seconds(1));repository.create(m.clone()).await?;
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),0).await?,ContinuationResult::Pending);
        let mut connection=database.acquire().await?;let mut downgrade=connection.begin().await?;
        sqlx::query("DELETE FROM user_subscription WHERE user_id=$1").bind(users[0]).execute(&mut *downgrade).await?;
        let other=repository.clone();let task=tokio::spawn(async move { other.record_continuation(m.id,actor(users[1]),1).await });
        let deadline=tokio::time::Instant::now()+Duration::from_secs(5);
        loop {
            let waiting: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name='histae-continuation-subscription-race' AND wait_event_type='Lock')")
                .fetch_one(database.acquire().await?.as_mut()).await?;
            if waiting { break; }
            assert!(tokio::time::Instant::now()<deadline,"confirmation should wait for the subscription transaction");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        downgrade.commit().await?;
        assert_eq!(task.await??,ContinuationResult::Pending);
        for user in users { assert_eq!(repository.quota_snapshot(user,OffsetDateTime::now_utc()).await?.used,0); }
        assert_eq!(repository.record_continuation(m.id,actor(users[0]),1).await?,ContinuationResult::Confirmed);
        for user in users { assert_eq!(repository.quota_snapshot(user,OffsetDateTime::now_utc()).await?.used,1); }
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users, &[]).await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn store_renewal_and_confirmation_recover_from_a_wallet_deadlock()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::billing::{
        domain::BillingPeriod,
        stores::{StoreProvider, StoreSnapshot, pg::StoreRepository},
    };

    let mut config = postgres_config()?;
    config.application_name = "histae-store-confirmation-race";
    let db = Database::connect(&config).await?;
    let repo = PgMatchRepository::new(db.clone());
    let stores = StoreRepository::new(db.clone(), SecretString::new("01".repeat(32)));
    let mut users = [Uuid::new_v4(), Uuid::new_v4()];
    users.sort();
    let [free, paid] = users;
    for user in users {
        account(&db, user, "Store race").await?;
    }
    let store_account = stores.purchase_account(actor(paid)).await?;
    let now = stores.observed_at().await?;
    let mut purchase = StoreSnapshot {
        provider: StoreProvider::GooglePlay,
        account_binding: store_account.google_id,
        original_id: Uuid::new_v4().to_string(),
        transaction_id: "initial".into(),
        product_id: "premium".into(),
        base_plan_id: None,
        environment: "sandbox".into(),
        billing_period: BillingPeriod::Monthly,
        status: "active".into(),
        starts_at: now - SignedDuration::days(1),
        expires_at: now + SignedDuration::days(1),
        auto_renew: true,
        acknowledgement_required: false,
        linked_reference_hash: None,
    };
    stores
        .apply(purchase.clone(), "initial".into(), Some(paid), now)
        .await?;
    let m = record(free, paid, now - SignedDuration::seconds(1));
    repo.create(m.clone()).await?;
    assert_eq!(
        repo.record_continuation(m.id, actor(paid), 0).await?,
        ContinuationResult::Pending
    );

    // Pause confirmation on the first wallet, after it has locked both subscriptions.
    // The renewal takes the second wallet and waits for the subscription row.
    let mut c = db.acquire().await?;
    let mut gate = c.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 86302004))")
        .bind(free.to_string())
        .execute(&mut *gate)
        .await?;
    let wait_for = async |count: i64| {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let waiting: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM pg_stat_activity WHERE application_name=$1
                     AND cardinality(pg_blocking_pids(pid))>0",
                )
                .bind(config.application_name)
                .fetch_one(db.acquire().await?.as_mut())
                .await?;
                if waiting == count {
                    return Ok::<_, Box<dyn std::error::Error>>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?
    };
    let other = repo.clone();
    let confirm =
        tokio::spawn(async move { other.record_continuation(m.id, actor(free), 1).await });
    wait_for(1).await?;
    purchase.transaction_id = "renewed".into();
    purchase.expires_at += SignedDuration::days(30);
    purchase.acknowledgement_required = true;
    let observed = stores.observed_at().await?;
    let renew = tokio::spawn(async move {
        stores
            .apply(purchase, "renewal".into(), Some(paid), observed)
            .await
    });
    wait_for(2).await?;
    gate.commit().await?;
    assert_eq!(confirm.await??, ContinuationResult::Confirmed);
    assert_eq!(renew.await??, Some(paid));
    assert_eq!(repo.quota_snapshot(free, now).await?.used, 1);
    assert_eq!(repo.quota_snapshot(paid, now).await?.used, 0);
    let counts: (i64,i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM notification WHERE user_id=ANY($1) AND type='conversation_continued'),
                (SELECT count(*) FROM outbox_event e JOIN billing_store_subscription s ON s.id=e.aggregate_id
                 WHERE s.user_id=$2 AND s.transaction_id='renewed' AND s.verified_at=$3
                 AND e.event_type='billing.store.acknowledge')"
    ).bind(users.as_slice()).bind(paid).bind(observed).fetch_one(&mut *c).await?;
    assert_eq!(counts, (2, 1));
    cleanup(&db, &users, &[]).await?;
    Ok(())
}
