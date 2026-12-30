#![cfg(feature = "postgres-integration")]

#[path = "support/match_actor.rs"]
mod match_actor;

use match_actor::actor;

use std::env;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use histae_api_rust::config::{PostgresConfig, SecretString};
use histae_api_rust::discovery::cursor::FeedCursorCodec;
use histae_api_rust::discovery::domain::{DiscoveryCursor, SWIPE_RETENTION_DAYS, SwipeDecision};
use histae_api_rust::discovery::pg::{PgDiscoveryRepository, PgSwipeStore};
use histae_api_rust::discovery::service::DiscoveryService;
use histae_api_rust::discovery::store::{DiscoveryRepository, SwipeStore};
use histae_api_rust::infra::postgres::{Database, DatabaseError, map_sqlx_error};
use histae_api_rust::infra::postgres_locks::AccountActivityPool;
use histae_api_rust::matches::pg::{PgMatchMessageRepository, PgMatchRepository};
use histae_api_rust::matches::service::NoopMatchEventPublisher;
use histae_api_rust::privacy::maintenance::PrivacyMaintenanceRepository;
use time::{OffsetDateTime, SignedDuration};

use histae_api_rust::shared::clock::SystemClock;
use uuid::Uuid;

#[derive(Debug)]
struct FixtureError(&'static str);

impl fmt::Display for FixtureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "S19 integration fixture error ({})", self.0)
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
        max_connections: 8,
        connect_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(30),
        statement_timeout: Duration::from_secs(15),
        idle_transaction_timeout: Duration::from_secs(30),
        application_name: "histae-rust-s19-integration",
        root_certificate: env::var("NODE_EXTRA_CA_CERTS").ok().map(PathBuf::from),
    })
}

#[path = "support/discovery_fixture.rs"]
mod discovery_fixture;
use discovery_fixture::ready_user;

async fn cleanup(database: &Database, users: &[Uuid]) -> Result<(), DatabaseError> {
    let mut connection = database.acquire().await?;
    sqlx::query("DELETE FROM user_account WHERE user_id = ANY($1::uuid[])")
        .bind(users)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

async fn swipe_timestamps(
    database: &Database,
    actor_id: Uuid,
    target_id: Uuid,
) -> Result<(OffsetDateTime, OffsetDateTime), DatabaseError> {
    sqlx::query_as(
        "SELECT swiped_at, expires_at FROM swipe_decision
         WHERE actor_id=$1 AND target_id=$2",
    )
    .bind(actor_id)
    .bind(target_id)
    .fetch_one(database.acquire().await?.as_mut())
    .await
    .map_err(map_sqlx_error)
}

async fn services(
    config: &PostgresConfig,
) -> Result<
    (
        Database,
        AccountActivityPool,
        DiscoveryService,
        PgSwipeStore,
    ),
    Box<dyn std::error::Error>,
> {
    let database = Database::connect(config).await?;
    let activity = AccountActivityPool::connect(config).await?;
    let swipes = PgSwipeStore::new(database.clone(), activity.clone());
    let service = DiscoveryService::new(
        Arc::new(PgDiscoveryRepository::new(database.clone())),
        Arc::new(swipes.clone()),
        Arc::new(NoopMatchEventPublisher),
        FeedCursorCodec::new(
            &SecretString::new("test-cursor-secret-0123456789abcdef".to_owned()),
            Arc::new(SystemClock),
        )?,
    );
    Ok((database, activity, service, swipes))
}

#[tokio::test]
async fn a_like_replay_returns_the_existing_live_match_without_reopening_an_ended_one()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::service::DiscoveryError;
    use histae_api_rust::matches::store::MatchStore;

    let (database, activity, service, _) = services(&postgres_config()?).await?;
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    ready_user(&database, users[0], 1, 48.8566).await?;
    ready_user(&database, users[1], 2, 48.8576).await?;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        assert!(
            !service
                .swipe(match_actor::actor(users[0]), users[1], SwipeDecision::Like)
                .await?
                .matched
        );
        let accepted = service
            .swipe(match_actor::actor(users[1]), users[0], SwipeDecision::Like)
            .await?;
        let match_id = accepted.r#match.ok_or(FixtureError("mutual_match"))?.id;
        let replay = service
            .swipe(match_actor::actor(users[1]), users[0], SwipeDecision::Like)
            .await?;
        assert!(replay.matched);
        assert_eq!(
            replay.r#match.ok_or(FixtureError("replayed_match"))?.id,
            match_id
        );
        assert_eq!(
            service
                .swipe(match_actor::actor(users[1]), users[0], SwipeDecision::Pass)
                .await
                .unwrap_err(),
            DiscoveryError::SwipeAlreadyRecorded
        );
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notification WHERE payload->>'match_id'=$1")
                .bind(match_id.to_string())
                .fetch_one(database.acquire().await?.as_mut())
                .await?;
        assert_eq!(count, 2, "replays must not duplicate notifications");
        assert!(service.feed(users[0], 100, None).await?.profiles.is_empty());
        // A replay does not bypass the current discovery filters.
        sqlx::query("UPDATE user_presence SET latitude=-48.8566 WHERE user_id=$1")
            .bind(users[0])
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert_eq!(
            service
                .swipe(match_actor::actor(users[1]), users[0], SwipeDecision::Like)
                .await
                .unwrap_err(),
            DiscoveryError::CandidateNotFound
        );
        sqlx::query("UPDATE user_presence SET latitude=48.8566 WHERE user_id=$1")
            .bind(users[0])
            .execute(database.acquire().await?.as_mut())
            .await?;
        PgMatchRepository::new(database.clone())
            .record_end(match_id, actor(users[0]))
            .await?;
        assert_eq!(
            service
                .swipe(match_actor::actor(users[1]), users[0], SwipeDecision::Like)
                .await
                .unwrap_err(),
            DiscoveryError::CandidateNotFound
        );
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users).await;
    activity.close().await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn feed_excludes_current_swipes_and_expired_decisions_can_be_replaced()
-> Result<(), Box<dyn std::error::Error>> {
    let config = postgres_config()?;
    let (database, activity, service, swipes) = services(&config).await?;
    let viewer = Uuid::new_v4();
    let current = Uuid::new_v4();
    let expired = Uuid::new_v4();
    let distant = Uuid::new_v4();
    let missing_consent = Uuid::new_v4();
    let too_old = Uuid::new_v4();
    let users = [viewer, current, expired, distant, missing_consent, too_old];
    cleanup(&database, &users).await?;
    ready_user(&database, viewer, 1, 48.8566).await?;
    ready_user(&database, current, 2, 48.8576).await?;
    ready_user(&database, expired, 4, 48.8586).await?;
    ready_user(&database, distant, 6, 50.0).await?;
    ready_user(&database, missing_consent, 8, 48.8596).await?;
    ready_user(&database, too_old, 10, 48.8606).await?;
    let mut connection = database.acquire().await?;
    sqlx::query(
        "UPDATE user_preferences SET max_distance_km = 10, max_age = 40 WHERE user_id = $1",
    )
    .bind(viewer)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "DELETE FROM user_consent WHERE user_id = $1 AND consent_type = 'location_consent'",
    )
    .bind(missing_consent)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query("UPDATE user_profile SET birthdate = DATE '1950-01-01' WHERE user_id = $1")
        .bind(too_old)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    drop(connection);

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        service
            .swipe(match_actor::actor(viewer), current, SwipeDecision::Pass)
            .await?;
        let old = OffsetDateTime::now_utc() - SignedDuration::days(SWIPE_RETENTION_DAYS + 1);
        let mut connection = database.acquire().await?;
        sqlx::query(
            "INSERT INTO swipe_decision (actor_id, target_id, decision, swiped_at, expires_at)
             VALUES ($1, $2, 'pass', $3, $4)",
        )
        .bind(viewer)
        .bind(expired)
        .bind(old)
        .bind(old + SignedDuration::days(SWIPE_RETENTION_DAYS))
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
        drop(connection);

        let feed = service.feed(viewer, 100, None).await?;
        assert!(
            !feed
                .profiles
                .iter()
                .any(|candidate| candidate.user_id == current)
        );
        assert!(
            feed.profiles
                .iter()
                .any(|candidate| candidate.user_id == expired)
        );
        assert!(
            !feed
                .profiles
                .iter()
                .any(|candidate| candidate.user_id == distant)
        );
        assert!(
            !feed
                .profiles
                .iter()
                .any(|candidate| candidate.user_id == missing_consent)
        );
        assert!(
            !feed
                .profiles
                .iter()
                .any(|candidate| candidate.user_id == too_old)
        );

        let replaced = swipes
            .record(match_actor::actor(viewer), expired, SwipeDecision::Like)
            .await?;
        assert!(replaced.created);
        assert_eq!(replaced.decision, SwipeDecision::Like);
        let mut connection = database.acquire().await?;
        let row: (String, i64) = sqlx::query_as(
            "SELECT decision,
               extract(epoch FROM (expires_at - swiped_at))::bigint AS retention_seconds
             FROM swipe_decision WHERE actor_id = $1 AND target_id = $2",
        )
        .bind(viewer)
        .bind(expired)
        .fetch_one(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
        assert_eq!(row.0, "like");
        assert_eq!(row.1, SWIPE_RETENTION_DAYS * 86_400);
        Ok(())
    }
    .await;

    cleanup(&database, &users).await?;
    activity.close().await;
    database.close().await;
    test_result
}

#[tokio::test]
async fn thirty_day_swipes_preserve_replays_and_require_fresh_mutual_likes()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::service::DiscoveryError;

    let (database, activity, service, swipes) = services(&postgres_config()?).await?;
    let [viewer, old_like, old_pass, recent_pass] = [
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    ];
    let users = [viewer, old_like, old_pass, recent_pass];
    for (user, ordinal) in [(viewer, 1), (old_like, 2), (old_pass, 4), (recent_pass, 6)] {
        ready_user(&database, user, ordinal, 48.8566).await?;
    }
    let result: Result<(), Box<dyn std::error::Error>> = async {
        let mut connection = database.acquire().await?;
        for (target, decision) in [(old_like, "like"), (old_pass, "pass")] {
            sqlx::query(
                "INSERT INTO swipe_decision(actor_id,target_id,decision,swiped_at,expires_at)
                 VALUES ($1,$2,$3,now()-INTERVAL '31 days',now()-INTERVAL '1 day')",
            )
            .bind(viewer)
            .bind(target)
            .bind(decision)
            .execute(&mut *connection)
            .await?;
        }
        drop(connection);
        service
            .swipe(match_actor::actor(viewer), recent_pass, SwipeDecision::Pass)
            .await?;
        let original = swipe_timestamps(&database, viewer, recent_pass).await?;
        assert_eq!(original.1 - original.0, SignedDuration::days(30));
        service
            .swipe(match_actor::actor(viewer), recent_pass, SwipeDecision::Pass)
            .await?;
        assert_eq!(
            service
                .swipe(match_actor::actor(viewer), recent_pass, SwipeDecision::Like)
                .await
                .unwrap_err(),
            DiscoveryError::SwipeAlreadyRecorded,
        );
        let replayed = swipe_timestamps(&database, viewer, recent_pass).await?;
        assert_eq!(replayed, original);
        for target in [old_like, old_pass] {
            assert!(swipes.find(viewer, target).await?.is_none());
        }
        let feed = service.feed(viewer, 100, None).await?;
        let visible = |id| feed.profiles.iter().any(|profile| profile.user_id == id);
        assert!(visible(old_like) && visible(old_pass));
        assert!(!visible(recent_pass));

        // The expired reciprocal like must not create a match.
        let unmatched = service
            .swipe(match_actor::actor(old_like), viewer, SwipeDecision::Like)
            .await?;
        assert!(!unmatched.matched && unmatched.r#match.is_none());
        let matched = service
            .swipe(match_actor::actor(viewer), old_like, SwipeDecision::Like)
            .await?;
        assert!(matched.matched);
        let match_id = matched
            .r#match
            .ok_or(FixtureError("renewed_mutual_like"))?
            .id;

        let mut writer = database.acquire().await?;
        let mut renewal = sqlx::Acquire::begin(&mut writer).await?;
        sqlx::query("UPDATE swipe_decision SET swiped_at=now(), expires_at=now()+interval '30 days', decision='like' WHERE actor_id=$1 AND target_id=$2")
            .bind(viewer).bind(old_pass).execute(&mut *renewal).await?;
        tokio::time::timeout(Duration::from_secs(3), PrivacyMaintenanceRepository::new(database.clone())
            .run_as_leader(OffsetDateTime::now_utc(), 10)).await??
            .ok_or(FixtureError("privacy_leader"))?;
        renewal.commit().await?;
        let renewed = swipe_timestamps(&database, viewer, old_pass).await?;
        assert_eq!(renewed.1 - renewed.0, SignedDuration::days(30));
        assert!(renewed.1 > OffsetDateTime::now_utc());
        sqlx::query("UPDATE swipe_decision SET swiped_at=now()-interval '31 days', expires_at=now()-interval '1 day' WHERE actor_id=$1 AND target_id=$2")
            .bind(viewer).bind(old_pass).execute(&mut *writer).await?;
        drop(writer);

        let purged = PrivacyMaintenanceRepository::new(database.clone())
            .run_as_leader(OffsetDateTime::now_utc(), 10)
            .await?
            .ok_or(FixtureError("privacy_leader"))?;
        assert!(purged.expired_swipes >= 1);
        let mut connection = database.acquire().await?;
        let choices: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT target_id,extract(epoch FROM expires_at-swiped_at)::bigint
             FROM swipe_decision WHERE actor_id=$1 ORDER BY target_id",
        )
        .bind(viewer)
        .fetch_all(&mut *connection)
        .await?;
        assert_eq!(choices.len(), 2);
        assert!(choices.contains(&(old_like, 30 * 86_400)));
        assert!(choices.contains(&(recent_pass, 30 * 86_400)));
        let status: String = sqlx::query_scalar("SELECT status FROM match_init WHERE id=$1")
            .bind(match_id)
            .fetch_one(&mut *connection)
            .await?;
        assert_eq!(status, "active");
        drop(connection);
        let feed = service.feed(viewer, 100, None).await?;
        assert_eq!(
            feed.profiles
                .iter()
                .map(|profile| profile.user_id)
                .collect::<Vec<_>>(),
            vec![old_pass]
        );
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users).await;
    activity.close().await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn dense_feed_scans_past_rejections_and_preserves_distance_uuid_pagination()
-> Result<(), Box<dyn std::error::Error>> {
    let config = postgres_config()?;
    let database = Database::connect(&config).await?;
    let repository = PgDiscoveryRepository::new(database.clone());
    let viewer = Uuid::new_v4();
    let rejected: Vec<_> = (0..128).map(|_| Uuid::new_v4()).collect();
    let mut eligible: Vec<_> = (0..6).map(|_| Uuid::new_v4()).collect();
    eligible.sort();
    let users: Vec<_> = std::iter::once(viewer)
        .chain(rejected.iter().copied())
        .chain(eligible.iter().copied())
        .collect();

    let result: Result<(), Box<dyn std::error::Error>> = async {
        // A separate latitude isolates this fixture from existing Paris seed data.
        ready_user(&database, viewer, 1, -40.0).await?;
        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_preferences SET max_distance_km = 10, max_age = 40, looking_for = 'female' WHERE user_id = $1")
            .bind(viewer).execute(&mut *connection).await?;
        drop(connection);
        for (index, &user) in rejected.iter().enumerate() {
            ready_user(&database, user, 2, -40.0 + (index + 1) as f64 * 0.0001).await?;
            let mut connection = database.acquire().await?;
            let statement = match index % 17 {
                0 => "UPDATE user_consent SET withdrawn_at = now() WHERE user_id = $1 AND consent_type = 'location_consent'",
                1 => "UPDATE user_consent SET granted = false WHERE user_id = $1 AND consent_type = 'sensitive_data_consent'",
                2 => "UPDATE user_consent SET document_version = 'old' WHERE user_id = $1 AND consent_type = 'sensitive_data_consent'",
                3 => "DELETE FROM user_consent WHERE user_id = $1 AND consent_type = 'location_consent'",
                4 => "UPDATE user_account SET is_banned = true WHERE user_id = $1",
                5 => "UPDATE user_account SET deleted_at = now() WHERE user_id = $1",
                6 => "UPDATE user_presence SET latitude = NULL, longitude = NULL, is_location_fresh = false WHERE user_id = $1",
                7 => "UPDATE user_presence SET updated_at = now() - INTERVAL '24 hours' WHERE user_id = $1",
                8 => "UPDATE user_profile SET birthdate = DATE '1950-01-01' WHERE user_id = $1",
                9 => "UPDATE user_preferences SET looking_for = 'female' WHERE user_id = $1",
                10 => {
                    sqlx::query("UPDATE user_presence SET latitude = -39.975 WHERE user_id = $1")
                        .bind(user).execute(&mut *connection).await?;
                    "UPDATE user_preferences SET max_distance_km = 1 WHERE user_id = $1"
                }
                11 => "INSERT INTO user_block (blocker_id, blocked_id) VALUES ($2, $1)",
                12 => "INSERT INTO user_block (blocker_id, blocked_id) VALUES ($1, $2)",
                13 => "INSERT INTO match_init (user1_id, user2_id, status) VALUES (least($1::uuid, $2::uuid), greatest($1::uuid, $2::uuid), 'ended')",
                14 => "INSERT INTO swipe_decision (actor_id, target_id, decision, swiped_at, expires_at) VALUES ($2, $1, 'pass', now(), now() + INTERVAL '30 days')",
                15 => "UPDATE user_profile SET sex = 'male' WHERE user_id = $1",
                _ => "UPDATE user_preferences SET max_age = 20 WHERE user_id = $1",
            };
            let query = sqlx::query(statement).bind(user);
            let query = if (11..=14).contains(&(index % 17)) { query.bind(viewer) } else { query };
            query.execute(&mut *connection).await?;
        }
        for (index, &user) in eligible.iter().enumerate() {
            // Identical locations exercise the UUID tie breaker across pages.
            ready_user(&database, user, 2, if index < 3 { -39.97 } else { -39.96 }).await?;
        }
        let mut connection = database.acquire().await?;
        sqlx::query("INSERT INTO swipe_decision (actor_id, target_id, decision, swiped_at, expires_at) VALUES ($1, $2, 'pass', now() - INTERVAL '31 days', now() - INTERVAL '1 day')")
            .bind(viewer).bind(eligible[0]).execute(&mut *connection).await?;
        drop(connection);

        let mut cursor = None;
        let mut actual = Vec::new();
        for _ in 0..4 {
            let page = repository.candidate_batch(viewer, 2, cursor, None).await?;
            if let Some(last) = page.last() {
                assert_eq!(page.len(), 2);
                cursor = Some(DiscoveryCursor { distance_km: last.distance_km, id: last.user_id });
            } else {
                break;
            }
            actual.extend(page.iter().map(|row| row.user_id));
        }
        assert_eq!(actual, eligible);
        assert!(repository.candidate_batch(viewer, 2, cursor, None).await?.is_empty());
        sqlx::query("UPDATE user_consent SET document_version='old' WHERE user_id=$1 AND consent_type='sensitive_data_consent'").bind(viewer).execute(database.acquire().await?.as_mut()).await?;
        assert!(repository.candidate_batch(viewer, 2, None, None).await?.is_empty());
        sqlx::query("UPDATE user_consent SET document_version='sensitive-v1' WHERE user_id=$1 AND consent_type='sensitive_data_consent'").bind(viewer).execute(database.acquire().await?.as_mut()).await?;

        // The same numeric distance expression must also work across ±180°.
        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_presence SET latitude = 0, longitude = 179.999 WHERE user_id = $1")
            .bind(viewer).execute(&mut *connection).await?;
        sqlx::query("UPDATE user_presence SET latitude = 0, longitude = -179.999 WHERE user_id = ANY($1::uuid[])")
            .bind(&eligible[..2]).execute(&mut *connection).await?;
        drop(connection);
        let dateline = repository.candidate_batch(viewer, 2, None, None).await?;
        assert_eq!(dateline.iter().map(|row| row.user_id).collect::<Vec<_>>(), eligible[..2]);
        assert!(dateline.iter().all(|row| row.distance_km > 0.2 && row.distance_km < 0.3));
        let target = repository.candidate_batch(viewer, 2, None, Some(eligible[0])).await?;
        assert_eq!(target, dateline[..1]);
        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_consent SET withdrawn_at = now() WHERE user_id = $1 AND consent_type = 'location_consent'")
            .bind(viewer).execute(&mut *connection).await?;
        drop(connection);
        assert!(repository.candidate_batch(viewer, 2, None, None).await?.is_empty());
        Ok(())
    }.await;

    cleanup(&database, &users).await?;
    database.close().await;
    result
}

#[tokio::test]
async fn discovery_uses_the_retained_zone_until_expiry_and_rechecks_revocations()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::{
        domain::DiscoveryLocationStatus as Status, service::DiscoveryError,
    };
    use histae_api_rust::localization::Language;
    use histae_api_rust::profiles::{
        domain::{ConsentType, PresenceInput, VersionedConsentChange, WriteOutcome},
        pg::PgProfileRepository,
        store::ProfileStore,
    };
    let (database, activity, service, swipes) = services(&postgres_config()?).await?;
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    let [alice, thomas] = users;
    let result: Result<(), Box<dyn std::error::Error>> = async {
        ready_user(&database, alice, 1, 25.0).await?;
        ready_user(&database, thomas, 2, 25.0).await?;
        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_presence SET updated_at=now()-INTERVAL '4 hours',
                       is_location_fresh=false WHERE user_id=$1")
            .bind(alice).execute(&mut *connection).await?;
        sqlx::query("UPDATE user_presence SET updated_at=now()-INTERVAL '30 minutes' WHERE user_id=$1")
            .bind(thomas).execute(&mut *connection).await?;

        drop(connection);
        assert_eq!(service.status(alice).await?.location.status, Status::ValidZone);
        assert_eq!(service.status(thomas).await?.location.status, Status::Recent);
        assert!(service.status(alice).await?.ready);
        assert_eq!(service.feed(alice, 20, None).await?.profiles[0].user_id, thomas);
        assert_eq!(service.feed(thomas, 20, None).await?.profiles[0].user_id, alice);

        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_presence SET updated_at=now()-INTERVAL '24 hours',
                       location_changed_at=now()-INTERVAL '24 hours' WHERE user_id=$1")
            .bind(alice).execute(&mut *connection).await?;
        drop(connection);
        assert_eq!(service.status(alice).await?.location.status, Status::Expired);
        assert_eq!(service.feed(alice, 20, None).await.unwrap_err(), DiscoveryError::NotReady);
        assert!(service.feed(thomas, 20, None).await?.profiles.is_empty());
        assert!(matches!(swipes.record(match_actor::actor(thomas), alice, SwipeDecision::Like).await,
            Err(histae_api_rust::discovery::store::DiscoveryStoreError::CandidateNotFound)));

        let profiles = PgProfileRepository::new(database.clone());
        let updated_at = OffsetDateTime::now_utc();
        assert_eq!(profiles.upsert_presence(match_actor::actor(alice), PresenceInput {
            latitude: 25.0, longitude: 2.3522, updated_at,
        }).await?, WriteOutcome::Updated);
        let renewed = service.status(alice).await?;
        assert_eq!(renewed.location.status, Status::Recent);
        assert_eq!(histae_api_rust::shared::datetime::unix_micros(renewed.location.discovery_until.unwrap()),
            histae_api_rust::shared::datetime::unix_micros(updated_at + SignedDuration::hours(24)));

        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_presence SET updated_at=now()-INTERVAL '25 hours' WHERE user_id=$1")
            .bind(alice).execute(&mut *connection).await?;
        let mut refresh = sqlx::Acquire::begin(&mut connection).await?;
        // A refresh holding the row lock wins over a cleanup using an earlier snapshot.
        sqlx::query("UPDATE user_presence SET updated_at=clock_timestamp(),is_location_fresh=true WHERE user_id=$1")
            .bind(alice).execute(&mut *refresh).await?;
        PrivacyMaintenanceRepository::new(database.clone()).run_as_leader(OffsetDateTime::now_utc(), 10).await?;
        refresh.commit().await?;
        drop(connection);
        let status = service.status(alice).await?;
        assert_eq!(status.location.status, Status::Recent);
        assert!(status.ready);

        let candidate = service.feed(thomas, 20, None).await?.profiles.remove(0);
        let public = serde_json::to_value(candidate)?;
        assert!(public.get("latitude").is_none());
        assert!(public.get("longitude").is_none());
        assert!(public.get("location").is_none());
        assert!(public.get("updated_at").is_none());

        let withdrawn = VersionedConsentChange {
            document_confirmed: false,
            consent_type: ConsentType::LocationConsent, granted: false,
            document_version: None,
            document_language: Language::Fr,
        };
        let (write, withdrawal) = tokio::join!(
            profiles.upsert_presence(match_actor::actor(alice), PresenceInput { latitude: 25.0, longitude: 2.3522,
                updated_at: OffsetDateTime::now_utc() }),
            profiles.record_consents(histae_api_rust::identity::AccountActor::Mobile(match_actor::actor(alice)), vec![withdrawn], String::new(), String::new()),
        );
        assert!(matches!(write?, WriteOutcome::Updated | WriteOutcome::RequiredConsentMissing | WriteOutcome::PresenceUpdateLimited));
        assert!(withdrawal?);
        let status = service.status(alice).await?;
        assert_eq!(status.location.status, Status::ConsentRequired);
        assert!(status.presence_expires_at.is_none());
        assert!(service.feed(thomas, 20, None).await?.profiles.is_empty());
        let mut connection = database.acquire().await?;
        assert!(!sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM user_presence WHERE user_id=$1)")
            .bind(alice).fetch_one(&mut *connection).await?);
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users).await;
    activity.close().await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn polar_feed_preserves_exact_radius_and_live_eligibility_checks()
-> Result<(), Box<dyn std::error::Error>> {
    let config = postgres_config()?;
    let database = Database::connect(&config).await?;
    let repository = PgDiscoveryRepository::new(database.clone());
    let viewer = Uuid::new_v4();
    let nearby = Uuid::new_v4();
    let beyond_target_radius = Uuid::new_v4();
    let users = [viewer, nearby, beyond_target_radius];

    let result: Result<(), Box<dyn std::error::Error>> = async {
        ready_user(&database, viewer, 1, 89.999).await?;
        ready_user(&database, nearby, 2, 89.999).await?;
        ready_user(&database, beyond_target_radius, 4, 89.99).await?;
        let mut connection = database.acquire().await?;
        sqlx::query("UPDATE user_presence SET longitude = CASE WHEN user_id = $1 THEN 0 ELSE 90 END WHERE user_id = ANY($2::uuid[])")
            .bind(viewer).bind(&users[..]).execute(&mut *connection).await?;
        sqlx::query("UPDATE user_preferences SET max_distance_km = CASE WHEN user_id = $1 THEN 5 ELSE 1 END WHERE user_id = ANY($2::uuid[])")
            .bind(viewer).bind(&users[..]).execute(&mut *connection).await?;
        drop(connection);

        let feed = repository.candidate_batch(viewer, 8, None, None).await?;
        assert_eq!(feed.len(), 1);
        assert_eq!(feed[0].user_id, nearby);
        assert!(feed[0].distance_km > 0.15 && feed[0].distance_km < 0.16);
        assert_eq!(repository.candidate_batch(viewer, 1, None, Some(nearby)).await?, feed);
        assert!(repository.candidate_batch(viewer, 1, None, Some(beyond_target_radius)).await?.is_empty());

        for (reject, restore) in [
            ("UPDATE user_consent SET document_version='old' WHERE user_id=$1 AND consent_type='terms_of_service_acceptance'", "UPDATE user_consent SET document_version='terms-v1' WHERE user_id=$1 AND consent_type='terms_of_service_acceptance'"),
            ("UPDATE user_consent SET document_version='old' WHERE user_id=$1 AND consent_type='privacy_notice_acknowledgement'", "UPDATE user_consent SET document_version='privacy-v1' WHERE user_id=$1 AND consent_type='privacy_notice_acknowledgement'"),
            ("UPDATE user_account SET is_banned = true WHERE user_id = $1", "UPDATE user_account SET is_banned = false WHERE user_id = $1"),
            ("UPDATE user_consent SET document_version = 'old' WHERE user_id = $1 AND consent_type = 'sensitive_data_consent'", "UPDATE user_consent SET document_version = 'sensitive-v1' WHERE user_id = $1 AND consent_type = 'sensitive_data_consent'"),
            ("UPDATE user_consent SET withdrawn_at = clock_timestamp() WHERE user_id = $1 AND consent_type = 'location_consent'", "UPDATE user_consent SET withdrawn_at = NULL WHERE user_id = $1 AND consent_type = 'location_consent'"),
        ] {
            let mut connection = database.acquire().await?;
            sqlx::query(reject).bind(nearby).execute(&mut *connection).await?;
            drop(connection);
            assert!(repository.candidate_batch(viewer, 8, None, None).await?.is_empty());
            assert!(repository.candidate_batch(viewer, 1, None, Some(nearby)).await?.is_empty());
            let mut connection = database.acquire().await?;
            sqlx::query(restore).bind(nearby).execute(&mut *connection).await?;
        }
        Ok(())
    }.await;

    cleanup(&database, &users).await?;
    database.close().await;
    result
}

#[tokio::test]
async fn simultaneous_mutual_likes_create_one_match_and_keep_decisions_immutable()
-> Result<(), Box<dyn std::error::Error>> {
    let config = postgres_config()?;
    let (database, activity, service, _swipes) = services(&config).await?;
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let users = [first, second];
    cleanup(&database, &users).await?;
    ready_user(&database, first, 1, 48.8566).await?;
    ready_user(&database, second, 2, 48.8576).await?;

    let test_result: Result<(), Box<dyn std::error::Error>> = async {
        let (left, right) = tokio::join!(
            service.swipe(match_actor::actor(first), second, SwipeDecision::Like),
            service.swipe(match_actor::actor(second), first, SwipeDecision::Like),
        );
        let outcomes = [left?, right?];
        assert_eq!(outcomes.iter().filter(|outcome| outcome.matched).count(),1);
        let id=outcomes.iter().find_map(|o|o.r#match.as_ref()).unwrap().id;
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM match_state WHERE match_id=$1").bind(id).fetch_one(database.acquire().await?.as_mut()).await?,2);
        use histae_api_rust::matches::store::MatchStore;
        let repo=PgMatchRepository::new(database.clone());
        assert!(repo.list_for_user(first,20,0,None).await?[0].other_sex.is_some());
        for mutation in [
            "UPDATE user_consent SET document_version='old' WHERE user_id=$1 AND consent_type='sensitive_data_consent'",
            "UPDATE user_consent SET withdrawn_at=now() WHERE user_id=$1 AND consent_type='sensitive_data_consent'",
            "DELETE FROM user_consent WHERE user_id=$1 AND consent_type='sensitive_data_consent'",
        ]{
            sqlx::query(mutation).bind(second).execute(database.acquire().await?.as_mut()).await?;
            let items=repo.list_for_user(first,20,0,None).await?;
            assert_eq!(items.len(),1);
            assert!(items[0].other_sex.is_none());
            assert!(sqlx::query_scalar::<_,bool>("SELECT sex IS NOT NULL FROM user_profile WHERE user_id=$1").bind(second).fetch_one(database.acquire().await?.as_mut()).await?);
        }
        let mut connection = database.acquire().await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM match_init
             WHERE (user1_id = $1 AND user2_id = $2) OR (user1_id = $2 AND user2_id = $1)",
        )
        .bind(first)
        .bind(second)
        .fetch_one(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
        assert_eq!(count, 1);
        let decisions: Vec<String> = sqlx::query_scalar(
            "SELECT decision FROM swipe_decision
             WHERE (actor_id = $1 AND target_id = $2) OR (actor_id = $2 AND target_id = $1)
             ORDER BY actor_id",
        )
        .bind(first)
        .bind(second)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
        assert_eq!(decisions, vec!["like", "like"]);
        Ok(())
    }
    .await;

    cleanup(&database, &users).await?;
    activity.close().await;
    database.close().await;
    test_result
}

#[tokio::test]
async fn paused_profiles_are_filtered_and_atomic_writes_preserve_existing_matches()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::service::DiscoveryError;
    use histae_api_rust::discovery::store::DiscoveryStoreError;
    use histae_api_rust::matches::domain::MessageCreationResult;
    use histae_api_rust::matches::store::{MatchMessageStore, MatchStore};

    let (database, activity, service, swipes) = services(&postgres_config()?).await?;
    let users = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    for (index, user) in users.iter().enumerate() {
        ready_user(
            &database,
            *user,
            index as i32 + 1,
            48.8566 + index as f64 * 0.001,
        )
        .await?;
    }
    let result: Result<(), Box<dyn std::error::Error>> = async {
        service
            .swipe(match_actor::actor(users[0]), users[1], SwipeDecision::Like)
            .await?;
        let existing = service
            .swipe(match_actor::actor(users[1]), users[0], SwipeDecision::Like)
            .await?;
        assert!(existing.matched);
        let match_id = existing.r#match.ok_or(FixtureError("existing_match"))?.id;
        assert!(
            service
                .feed(users[2], 20, None)
                .await?
                .profiles
                .iter()
                .any(|p| p.user_id == users[0])
        );
        service
            .set_paused(match_actor::actor(users[0]), true)
            .await?;
        let second_reader = PgDiscoveryRepository::new(database.clone());
        assert!(second_reader.paused(users[0]).await?);
        assert!(
            !service
                .feed(users[2], 20, None)
                .await?
                .profiles
                .iter()
                .any(|p| p.user_id == users[0])
        );
        assert_eq!(
            service.feed(users[0], 20, None).await,
            Err(DiscoveryError::NotReady)
        );
        assert_eq!(
            service
                .swipe(match_actor::actor(users[2]), users[0], SwipeDecision::Like)
                .await,
            Err(DiscoveryError::CandidateNotFound)
        );
        assert_eq!(
            swipes
                .record(match_actor::actor(users[2]), users[0], SwipeDecision::Like)
                .await,
            Err(DiscoveryStoreError::CandidateNotFound)
        );
        assert_eq!(
            swipes
                .record(match_actor::actor(users[0]), users[2], SwipeDecision::Like)
                .await,
            Err(DiscoveryStoreError::NotReady)
        );
        let matches = PgMatchRepository::new(database.clone());
        assert_eq!(matches.list_for_user(users[0], 20, 0, None).await?.len(), 1);
        let messages = PgMatchMessageRepository::new(database.clone());
        for user in &users[..2] {
            assert!(matches!(
                messages
                    .create_message(
                        Uuid::new_v4(),
                        match_id,
                        actor(*user),
                        "Existing conversation stays open".to_owned(),
                        Uuid::new_v4(),
                    )
                    .await?,
                MessageCreationResult::Available(_)
            ));
        }
        assert!(
            service
                .swipe(actor(users[2]), users[0], SwipeDecision::Like)
                .await
                .is_err()
        );
        service
            .set_paused(match_actor::actor(users[0]), false)
            .await?;
        assert!(
            service
                .feed(users[2], 20, None)
                .await?
                .profiles
                .iter()
                .any(|p| p.user_id == users[0])
        );
        Ok(())
    }
    .await;
    cleanup(&database, &users).await?;
    activity.close().await;
    database.close().await;
    result
}

#[tokio::test]
async fn writes_wait_for_a_concurrent_pause_and_recheck_both_participants()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::service::DiscoveryError;
    use histae_api_rust::discovery::store::DiscoveryStoreError;

    let (database, activity, service, swipes) = services(&postgres_config()?).await?;
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    for (index, user) in users.iter().enumerate() {
        ready_user(&database, *user, index as i32 + 1, 48.8566).await?;
    }
    let result: Result<(), Box<dyn std::error::Error>> = async {
        for paused_user in users {
            for create_match in [false, true] {
                let mut connection = database.acquire().await?;
                let mut pausing = sqlx::Connection::begin(&mut *connection).await?;
                sqlx::query("UPDATE user_account SET discovery_paused=true WHERE user_id=$1")
                    .bind(paused_user)
                    .execute(&mut *pausing)
                    .await?;
                let pending = if create_match {
                    let service = service.clone();
                    tokio::spawn(async move {
                        let expected = if paused_user == users[0] {
                            DiscoveryError::NotReady
                        } else {
                            DiscoveryError::CandidateNotFound
                        };
                        service
                            .swipe(actor(users[0]), users[1], SwipeDecision::Like)
                            .await
                            == Err(expected)
                    })
                } else {
                    let swipes = swipes.clone();
                    tokio::spawn(async move {
                        let expected = if paused_user == users[0] {
                            DiscoveryStoreError::NotReady
                        } else {
                            DiscoveryStoreError::CandidateNotFound
                        };
                        swipes
                            .record(match_actor::actor(users[0]), users[1], SwipeDecision::Like)
                            .await
                            == Err(expected)
                    })
                };
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                loop {
                    let waiting: bool = sqlx::query_scalar(
                        "SELECT EXISTS (
                           SELECT 1 FROM pg_locks AS lock
                           JOIN pg_stat_activity AS activity ON activity.pid=lock.pid
                           WHERE NOT lock.granted AND lock.locktype='transactionid'
                             AND activity.datname=current_database()
                             AND activity.usename=current_user
                         )",
                    )
                    .fetch_one(database.acquire().await?.as_mut())
                    .await?;
                    if waiting {
                        break;
                    }
                    assert!(!pending.is_finished(), "the write must wait for the pause");
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "the write must reach the account lock"
                    );
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                pausing.commit().await?;
                drop(connection);
                assert!(pending.await?, "the committed pause must reject the write");
                service
                    .set_paused(match_actor::actor(paused_user), false)
                    .await?;
            }
        }
        let writes: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM swipe_decision WHERE actor_id=ANY($1))
                  + (SELECT count(*) FROM match_init WHERE user1_id=ANY($1) OR user2_id=ANY($1))",
        )
        .bind(&users[..])
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert_eq!(writes, 0, "no discovery write may survive the pause race");
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users).await;
    activity.close().await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn discovery_requires_approved_photos_for_viewer_and_candidate()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::domain::DiscoveryRequiredAction;
    use histae_api_rust::discovery::service::DiscoveryError;
    let (database, activity, service, _) = services(&postgres_config()?).await?;
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    let result: Result<(), Box<dyn std::error::Error>> = async {
        ready_user(&database, users[0], 1, 48.8566).await?;
        ready_user(&database, users[1], 2, 48.8576).await?;
        assert_eq!(service.feed(users[0], 20, None).await?.profiles.len(), 1);
        sqlx::query("UPDATE content_moderation_case SET status='pending' WHERE user_id=$1 AND content_type='photo'")
            .bind(users[1]).execute(database.acquire().await?.as_mut()).await?;
        assert!(service.feed(users[0], 20, None).await?.profiles.is_empty());
        assert!(service.status(users[1]).await?.required_actions.contains(&DiscoveryRequiredAction::Photo));
        assert_eq!(service.feed(users[1], 20, None).await.unwrap_err(), DiscoveryError::NotReady);
        assert_eq!(service.swipe(match_actor::actor(users[0]), users[1], SwipeDecision::Like).await.unwrap_err(), DiscoveryError::CandidateNotFound);
        sqlx::query("DELETE FROM user_photo WHERE user_id=$1")
            .bind(users[0]).execute(database.acquire().await?.as_mut()).await?;
        assert!(service.status(users[0]).await?.required_actions.contains(&DiscoveryRequiredAction::Photo));
        Ok(())
    }.await;
    let cleaned = cleanup(&database, &users).await;
    activity.close().await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn review_accounts_are_isolated_in_discovery_and_swipes()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::service::DiscoveryError;
    let (database, activity, service, _) = services(&postgres_config()?).await?;
    let [real, review, review_peer] = std::array::from_fn::<_, 3, _>(|_| Uuid::new_v4());
    let users = [real, review, review_peer];
    let result: Result<(), Box<dyn std::error::Error>> = async {
        for (ordinal, user) in users.into_iter().enumerate() {
            ready_user(&database, user, i32::try_from(ordinal)?, 48.8566).await?;
        }
        sqlx::query("UPDATE user_account SET is_review_account=true WHERE user_id=ANY($1)")
            .bind([review, review_peer].as_slice())
            .execute(database.acquire().await?.as_mut())
            .await?;
        assert!(service.feed(real, 20, None).await?.profiles.is_empty());
        let profiles = service.feed(review, 20, None).await?.profiles;
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].user_id, review_peer);
        assert_eq!(
            service
                .swipe(match_actor::actor(review), real, SwipeDecision::Like)
                .await
                .unwrap_err(),
            DiscoveryError::CandidateNotFound
        );
        assert_eq!(
            service
                .swipe(match_actor::actor(real), review, SwipeDecision::Like)
                .await
                .unwrap_err(),
            DiscoveryError::CandidateNotFound
        );
        Ok(())
    }
    .await;
    let cleaned = cleanup(&database, &users).await;
    activity.close().await;
    database.close().await;
    result?;
    cleaned?;
    Ok(())
}

#[tokio::test]
async fn withdrawing_during_reciprocal_like_prevents_both_writes()
-> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::discovery::service::DiscoveryError;
    use sqlx::Connection;
    let (db, activity, service, _) = services(&postgres_config()?).await?;
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    ready_user(&db, a, 1, 48.85).await?;
    ready_user(&db, b, 2, 48.85).await?;
    assert!(
        !service
            .swipe(actor(a), b, SwipeDecision::Like)
            .await?
            .matched
    );
    let mut c = db.acquire().await?;
    let mut tx = c.begin().await?;
    sqlx::query("SELECT user_id FROM user_account WHERE user_id=$1 FOR UPDATE")
        .bind(a)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE user_consent SET withdrawn_at=clock_timestamp() WHERE user_id=$1 AND consent_type='location_consent'").bind(a).execute(&mut *tx).await?;
    let pending = service.swipe(actor(b), a, SwipeDecision::Like);
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(120), &mut pending)
            .await
            .is_err()
    );
    tx.commit().await?;
    assert_eq!(pending.await, Err(DiscoveryError::CandidateNotFound));
    assert!(sqlx::query_scalar::<_,bool>("SELECT NOT EXISTS(SELECT FROM match_init WHERE $1 IN(user1_id,user2_id)) AND NOT EXISTS(SELECT FROM swipe_decision WHERE actor_id=$1)").bind(b).fetch_one(&mut *c).await?);
    drop(c);
    cleanup(&db, &[a, b]).await?;
    activity.close().await;
    db.close().await;
    Ok(())
}
