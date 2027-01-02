#![cfg(feature = "postgres-integration")]
#[cfg(feature = "webauthn-probe")]
#[path = "outbox_postgres/legal.rs"]
mod legal;

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::time::Duration;

use futures_util::FutureExt as _;
use histae_api_rust::config::{PostgresConfig, SecretString};
use histae_api_rust::infra::{migrations, postgres::Database};
use histae_api_rust::outbox::pg::PgOutboxRepository;
use histae_api_rust::outbox::store::OutboxStore;
use histae_api_rust::outbox::types::{ClaimWindow, NewOutboxEvent, OutboxEventType, RetryResult};
use sqlx::Acquire;
use time::{OffsetDateTime, SignedDuration};
use uuid::Uuid;

#[derive(Debug)]
struct FixtureError(&'static str);

impl fmt::Display for FixtureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "PostgreSQL S11 fixture error ({})", self.0)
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

fn local_config() -> Result<PostgresConfig, FixtureError> {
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
        port: env::var("POSTGRES_PORT")
            .unwrap_or_else(|_| "5432".to_owned())
            .parse()
            .map_err(|_| FixtureError("POSTGRES_PORT"))?,
        user: variable("POSTGRES_USER")?,
        password: SecretString::new(variable("POSTGRES_PASSWORD")?),
        database,
        tls: env::var("POSTGRES_SSLMODE").is_ok_and(|value| value != "disable"),
        max_connections: 4,
        connect_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(30),
        statement_timeout: Duration::from_secs(15),
        idle_transaction_timeout: Duration::from_secs(30),
        application_name: "histae-rust-s11-integration",
        root_certificate: env::var("NODE_EXTRA_CA_CERTS")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from),
    })
}

#[tokio::test]
async fn claims_are_exclusive_stale_and_owned() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    // The claim query intentionally sees the whole queue. A private database prevents this
    // test from claiming or completing unrelated events left by another run or the local API.
    let mut config = local_config()?;
    let admin = Database::connect(&config)
        .await
        .map_err(|error| FixtureError(error.safe_code()))?;
    let name = format!("histae_outbox_test_{}", Uuid::new_v4().simple());
    let mut connection = admin.acquire().await?;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut *connection)
        .await?;
    config.database = name.clone();
    let result = AssertUnwindSafe(async {
        assert_failed_initialization_rolls_back(&config).await?;
        // Use the real migrator, never fabricate schema history for a fixture.
        migrations::apply(&config).await?;
        let database = Database::connect(&config).await?;
        let result = AssertUnwindSafe(async {
            assert_repeated_initialization_preserves_schema(&config, &database).await?;
            assert_upgrade_from_016(&config, &database).await?;
            assert_event_identifiers(&config, &database).await?;
            assert_index_repair(&config, &database).await?;
            assert_claim_protocol(&database).await?;
            assert_durable_revocation(&database).await?;
            assert_stream_recovery(&database).await?;
            assert_publication_barrier(&database).await?;
            #[cfg(feature = "webauthn-probe")]
            legal::exercise(&database, &config).await?;
            Ok::<_, Box<dyn std::error::Error>>(())
        })
        .catch_unwind()
        .await;
        database.close().await;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
    .catch_unwind()
    .await;
    // This identifier can only be the database created above, on the verified local server.
    let cleanup = sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&mut *connection)
        .await;
    drop(connection);
    admin.close().await;
    cleanup?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn schema_snapshot(
    database: &Database,
) -> Result<BTreeMap<String, String>, Box<dyn std::error::Error>> {
    let mut connection = database.acquire().await?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT relation.relname || '.column.' || attribute.attname,
                jsonb_build_array(format_type(attribute.atttypid,attribute.atttypmod),
                  attribute.attnotnull,pg_get_expr(value.adbin,value.adrelid),
                  attribute.attidentity,attribute.attgenerated)::text
         FROM pg_class relation
         JOIN pg_attribute attribute ON attribute.attrelid=relation.oid
         LEFT JOIN pg_attrdef value ON value.adrelid=relation.oid AND value.adnum=attribute.attnum
         WHERE relation.relnamespace='public'::regnamespace AND relation.relkind IN ('r','p')
           AND attribute.attnum>0 AND NOT attribute.attisdropped
         UNION ALL
         SELECT relation.relname || '.constraint.' || rule.conname,
                pg_get_constraintdef(rule.oid,true)
         FROM pg_constraint rule JOIN pg_class relation ON relation.oid=rule.conrelid
         WHERE relation.relnamespace='public'::regnamespace
         UNION ALL
         SELECT tablename || '.index.' || indexname, indexdef
         FROM pg_indexes WHERE schemaname='public'
         UNION ALL
         SELECT relation.relname || '.trigger.' || trigger.tgname,
                pg_get_triggerdef(trigger.oid,true)
         FROM pg_trigger trigger JOIN pg_class relation ON relation.oid=trigger.tgrelid
         WHERE relation.relnamespace='public'::regnamespace AND NOT trigger.tgisinternal",
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(rows.into_iter().collect())
}

async fn assert_repeated_initialization_preserves_schema(
    config: &PostgresConfig,
    database: &Database,
) -> Result<(), Box<dyn std::error::Error>> {
    let initial = schema_snapshot(database).await?;
    assert_eq!(
        tokio::try_join!(migrations::apply(config), migrations::apply(config))?,
        (0, 0)
    );
    let mut connection = database.acquire().await?;
    let absent: bool = sqlx::query_scalar("SELECT to_regclass('public.histae_migration') IS NULL")
        .fetch_one(&mut *connection)
        .await?;
    assert!(absent);
    sqlx::raw_sql(
        "CREATE TABLE histae_migration (
          version integer PRIMARY KEY, checksum text NOT NULL,
          applied_at timestamptz NOT NULL DEFAULT clock_timestamp());
          INSERT INTO histae_migration(version,checksum) VALUES (17,'invalid')",
    )
    .execute(&mut *connection)
    .await?;
    assert!(migrations::apply(config).await.is_err());
    let corrected = sqlx::query(
        "UPDATE histae_migration SET checksum=
        '9b54ccf379030040722cf726eafd631c14e46ae1fb91f7fa3c8af0981d8c7e08'
        WHERE version=17 AND checksum='invalid'",
    )
    .execute(&mut *connection)
    .await?;
    assert_eq!(corrected.rows_affected(), 1);
    sqlx::query("ALTER TABLE chat_message DISABLE TRIGGER trg_live_message")
        .execute(&mut *connection)
        .await?;
    assert!(migrations::apply(config).await.is_err());
    sqlx::query("ALTER TABLE chat_message ENABLE TRIGGER trg_live_message")
        .execute(&mut *connection)
        .await?;
    drop(connection);
    for _ in 0..2 {
        assert_eq!(migrations::apply(config).await?, 0);
        assert_eq!(schema_snapshot(database).await?, initial);
    }
    Ok(())
}

async fn assert_upgrade_from_016(
    config: &PostgresConfig,
    database: &Database,
) -> Result<(), Box<dyn std::error::Error>> {
    let current = schema_snapshot(database).await?;
    let mut connection = database.acquire().await?;
    // Reconstruct just the 016 objects touched by the upgrade on this private database.
    sqlx::raw_sql(
        "DROP TRIGGER trg_keep_match_pair ON match_init;
         DROP FUNCTION fct_keep_match_pair();
         DROP TRIGGER trg_live_message ON chat_message;
         CREATE TRIGGER trg_live_message BEFORE INSERT ON chat_message
            FOR EACH ROW EXECUTE FUNCTION fct_require_live_match();
         ALTER TABLE match_init DROP CONSTRAINT chk_match_initiator;
         ALTER TABLE user_presence DROP CONSTRAINT chk_presence_pair,
            DROP CONSTRAINT chk_presence_fresh, DROP CONSTRAINT chk_presence_latitude,
            DROP CONSTRAINT chk_presence_longitude;
         ALTER TABLE billing_store_subscription DROP CONSTRAINT fk_subscription_owner;
         ALTER TABLE billing_store_account DROP CONSTRAINT uq_store_account_owner;
         ALTER TABLE photo_upload_request DROP CONSTRAINT fk_upload_photo_owner,
            ADD FOREIGN KEY (photo_id) REFERENCES user_photo(id) ON DELETE SET NULL;
         ALTER TABLE content_moderation_case DROP CONSTRAINT chk_moderation_bio_owner,
            DROP CONSTRAINT fk_moderation_photo_owner, DROP CONSTRAINT fk_moderation_answer_owner,
            ADD FOREIGN KEY (photo_id) REFERENCES user_photo(id) ON DELETE CASCADE,
            ADD FOREIGN KEY (profile_answer_id) REFERENCES user_profile_answer(id) ON DELETE CASCADE;
         ALTER TABLE user_photo DROP CONSTRAINT uq_photo_owner;
         CREATE INDEX idx_user_photo_user_id ON user_photo(user_id,id);
         ALTER TABLE user_profile_answer DROP CONSTRAINT uq_answer_owner;
         CREATE TABLE histae_migration(version integer PRIMARY KEY, checksum text NOT NULL,
            applied_at timestamptz NOT NULL DEFAULT clock_timestamp());
         INSERT INTO histae_migration(version,checksum) VALUES
            (16,'c8f1a6969423bd3f68445cc5d3f04d44382e5d93f71fd0bfe76ccdd85f28364d');
         WITH fixture AS (
            INSERT INTO user_account(phone_number_hash, phone_number_encrypted)
            VALUES ('fixture-016','') RETURNING user_id
         ) INSERT INTO user_presence(user_id,latitude) SELECT user_id,12 FROM fixture;",
    )
    .execute(&mut *connection)
    .await?;
    let old = schema_snapshot(database).await?;
    assert!(migrations::apply(config).await.is_err());
    assert_eq!(schema_snapshot(database).await?, old);
    let repaired =
        sqlx::query("UPDATE user_presence SET longitude=1 WHERE latitude=12 AND longitude IS NULL")
            .execute(&mut *connection)
            .await?;
    assert_eq!(repaired.rows_affected(), 1);
    assert_eq!(migrations::apply(config).await?, 1);
    assert_eq!(migrations::apply(config).await?, 0);
    assert_eq!(schema_snapshot(database).await?, current);
    sqlx::query("DELETE FROM user_account WHERE phone_number_hash='fixture-016'")
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn assert_event_identifiers(
    config: &PostgresConfig,
    database: &Database,
) -> Result<(), Box<dyn std::error::Error>> {
    let explicit_id = Uuid::new_v4();
    let aggregate = Uuid::new_v4();
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO outbox_event(id,event_type,aggregate_id) VALUES($1,'photo.delete',$2)",
    )
    .bind(explicit_id)
    .bind(aggregate)
    .execute(&mut *connection)
    .await?;
    drop(connection);
    for _ in 0..2 {
        migrations::apply(config).await?;
    }
    let mut connection = database.acquire().await?;
    let retained: Uuid = sqlx::query_scalar("SELECT id FROM outbox_event WHERE aggregate_id=$1")
        .bind(aggregate)
        .fetch_one(&mut *connection)
        .await?;
    assert_eq!(retained, explicit_id);
    let defaults: Vec<String> = sqlx::query_scalar(
        "SELECT column_default FROM information_schema.columns
         WHERE table_schema='public' AND column_name='id'
           AND table_name IN ('chat_message','notification','outbox_event')",
    )
    .fetch_all(&mut *connection)
    .await?;
    assert_eq!(defaults.len(), 3);
    assert!(defaults.iter().all(|value| value == "uuidv7()"));
    let generated: Uuid = sqlx::query_scalar(
        "INSERT INTO outbox_event(event_type,aggregate_id) VALUES('photo.delete',$1) RETURNING id",
    )
    .bind(Uuid::new_v4())
    .fetch_one(&mut *connection)
    .await?;
    assert_eq!(generated.get_version_num(), 7);
    drop(connection);
    let repository = PgOutboxRepository::new(database.clone());
    let mut connection = database.acquire().await?;
    repository
        .requeue(
            &mut connection,
            &NewOutboxEvent::empty(OutboxEventType::PhotoDelete, aggregate),
        )
        .await?;
    let requeued: Uuid = sqlx::query_scalar("SELECT id FROM outbox_event WHERE aggregate_id=$1")
        .bind(aggregate)
        .fetch_one(&mut *connection)
        .await?;
    assert_eq!(requeued, explicit_id);
    sqlx::query("DELETE FROM outbox_event WHERE id=ANY($1)")
        .bind(&[explicit_id, generated][..])
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn assert_index_repair(
    config: &PostgresConfig,
    database: &Database,
) -> Result<(), Box<dyn std::error::Error>> {
    let users = [Uuid::new_v4(), Uuid::new_v4()];
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO user_account(user_id, phone_number_hash, phone_number_encrypted)
        SELECT id, id::text, ''::bytea FROM unnest($1::uuid[]) id",
    )
    .bind(&users[..])
    .execute(&mut *connection)
    .await?;
    sqlx::query("DROP INDEX idx_user_account_role_created")
        .execute(&mut *connection)
        .await?;
    // A failed concurrent build leaves an invalid index with the expected name.
    assert!(
        sqlx::query(
            "CREATE UNIQUE INDEX CONCURRENTLY idx_user_account_role_created ON user_account(role)"
        )
        .execute(&mut *connection)
        .await
        .is_err()
    );
    let valid: bool = sqlx::query_scalar("SELECT indisvalid FROM pg_index WHERE indexrelid = 'idx_user_account_role_created'::regclass")
        .fetch_one(&mut *connection).await?;
    assert!(!valid);
    assert_eq!(migrations::apply(config).await?, 0);
    assert_eq!(migrations::apply(config).await?, 0);
    let repaired: bool = sqlx::query_scalar(
        "SELECT indisvalid AND NOT indisunique AND indnkeyatts = 3
        FROM pg_index WHERE indexrelid = 'idx_user_account_role_created'::regclass",
    )
    .fetch_one(&mut *connection)
    .await?;
    assert!(repaired);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM user_account WHERE user_id = ANY($1)")
            .bind(&users[..])
            .fetch_one(&mut *connection)
            .await?;
    assert_eq!(count, 2);
    sqlx::query("DELETE FROM user_account WHERE user_id = ANY($1)")
        .bind(&users[..])
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn assert_claim_protocol(database: &Database) -> Result<(), Box<dyn std::error::Error>> {
    let repository = PgOutboxRepository::new(database.clone());
    let aggregates = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];

    let available_at = OffsetDateTime::now_utc() + SignedDuration::days(1);
    let mut connection = database.acquire().await?;
    let mut transaction = connection.begin().await?;
    for aggregate_id in aggregates {
        assert!(
            repository
                .enqueue(
                    &mut transaction,
                    &NewOutboxEvent::empty(OutboxEventType::PhotoDelete, aggregate_id),
                )
                .await?
        );
    }
    sqlx::query("UPDATE outbox_event SET available_at = $1 WHERE aggregate_id = ANY($2)")
        .bind(available_at)
        .bind(&aggregates[..])
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;

    let first_worker = Uuid::new_v4();
    let second_worker = Uuid::new_v4();
    let claim_time = available_at + SignedDuration::seconds(1);
    let window = ClaimWindow {
        now: claim_time,
        stale_before: claim_time - SignedDuration::minutes(5),
    };
    let (first, second) = tokio::join!(
        repository.claim_batch(first_worker, window, 1),
        repository.claim_batch(second_worker, window, 1),
    );
    let first = first?;
    let second = second?;
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_ne!(first[0].id, second[0].id);
    assert_eq!(first[0].id.get_version_num(), 7);
    assert_eq!(second[0].id.get_version_num(), 7);
    assert!(!repository.renew_claim(first[0].id, second_worker).await?);
    assert!(repository.renew_claim(first[0].id, first_worker).await?);
    assert!(
        repository
            .complete(first[0].id, first_worker, claim_time)
            .await?
    );
    assert_eq!(
        repository
            .reschedule(
                second[0].id,
                second_worker,
                claim_time + SignedDuration::days(1),
                "handler_failed",
                10,
            )
            .await?,
        RetryResult::Pending
    );

    let third = repository
        .claim_batch(first_worker, window, 1)
        .await?
        .into_iter()
        .next()
        .ok_or(FixtureError("third_claim"))?;
    let stale_time = claim_time + SignedDuration::minutes(5);
    let reclaimed = repository
        .claim_batch(
            second_worker,
            ClaimWindow {
                now: stale_time,
                stale_before: claim_time,
            },
            1,
        )
        .await?;
    assert_eq!(reclaimed.len(), 1);
    assert_eq!(reclaimed[0].id, third.id);
    assert_eq!(
        repository.start_attempt(third.id, first_worker).await?,
        None
    );
    assert_eq!(
        repository.start_attempt(third.id, second_worker).await?,
        Some(1)
    );
    assert!(repository.renew_claim(third.id, second_worker).await?);
    let attempts: i16 = sqlx::query_scalar("SELECT attempts FROM outbox_event WHERE id=$1")
        .bind(third.id)
        .fetch_one(&mut *connection)
        .await?;
    assert_eq!(attempts, 1);
    sqlx::query("UPDATE outbox_event SET attempts=99 WHERE id=$1")
        .bind(third.id)
        .execute(&mut *connection)
        .await?;
    for _ in 0..2 {
        assert_eq!(
            repository.start_attempt(third.id, second_worker).await?,
            Some(100)
        );
    }

    // Requeue one old event while the other can be purged immediately.
    sqlx::query("UPDATE outbox_event SET status='completed',processed_at='1960-01-01',locked_at=NULL,locked_by=NULL WHERE id IN ($1,$2)")
        .bind(first[0].id).bind(second[0].id).execute(&mut *connection).await?;
    let mut tx = connection.begin().await?;
    sqlx::query("UPDATE outbox_event SET status='pending',processed_at=NULL WHERE id=$1")
        .bind(first[0].id)
        .execute(&mut *tx)
        .await?;
    let count = tokio::time::timeout(
        Duration::from_secs(3),
        repository.purge_resolved(OffsetDateTime::UNIX_EPOCH, 10),
    )
    .await??;
    tx.commit().await?;
    assert_eq!(count, 1);
    let remaining: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id,status FROM outbox_event WHERE id IN ($1,$2)")
            .bind(first[0].id)
            .bind(second[0].id)
            .fetch_all(&mut *connection)
            .await?;
    assert_eq!(remaining, vec![(first[0].id, "pending".to_owned())]);
    Ok(())
}

async fn assert_failed_initialization_rolls_back(
    config: &PostgresConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
    let options = PgConnectOptions::new()
        .host(&config.host)
        .port(config.port)
        .username(&config.user)
        .password(config.password.expose_secret())
        .database(&config.database);
    let mut connection = PgConnection::connect_with(&options).await?;
    sqlx::query("CREATE TABLE unexpected(id int)")
        .execute(&mut connection)
        .await?;
    assert!(migrations::apply(config).await.is_err());
    sqlx::query("DROP TABLE unexpected")
        .execute(&mut connection)
        .await?;
    // Force a collision after the first tables have been created.
    sqlx::query("CREATE TYPE legal_publication AS ENUM ('collision')")
        .execute(&mut connection)
        .await?;
    assert!(migrations::apply(config).await.is_err());
    let clean: bool = sqlx::query_scalar(
        "SELECT to_regclass('user_account') IS NULL AND to_regclass('histae_migration') IS NULL",
    )
    .fetch_one(&mut connection)
    .await?;
    assert!(clean);
    sqlx::query("DROP TYPE legal_publication")
        .execute(&mut connection)
        .await?;
    connection.close().await?;
    Ok(())
}

async fn assert_durable_revocation(database: &Database) -> Result<(), Box<dyn std::error::Error>> {
    use histae_api_rust::{
        infra::redis::RedisService,
        notifications::{
            delivery::MobileDeliveryService,
            sse::{MobileEventType, RealtimeService},
        },
        outbox::{types::DispatchOutcome, worker::OutboxHandler},
    };
    let user = Uuid::new_v4();
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO user_account(user_id,phone_number_hash,phone_number_encrypted)
                 VALUES($1,$1::uuid::text,''::bytea)",
    )
    .bind(user)
    .execute(&mut *connection)
    .await?;
    let update = "UPDATE user_account SET is_banned=true WHERE user_id=$1";
    let mut tx = connection.begin().await?;
    sqlx::query(update).bind(user).execute(&mut *tx).await?;
    tx.rollback().await?;
    let count = "SELECT count(*) FROM outbox_event WHERE event_type='realtime.invalidate'";
    assert_eq!(
        sqlx::query_scalar::<_, i64>(count)
            .fetch_one(&mut *connection)
            .await?,
        0
    );
    sqlx::query(update)
        .bind(user)
        .execute(&mut *connection)
        .await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(count)
            .fetch_one(&mut *connection)
            .await?,
        1
    );
    drop(connection);
    let worker = Uuid::new_v4();
    let now = OffsetDateTime::now_utc() + SignedDuration::seconds(1);
    let repository = PgOutboxRepository::new(database.clone());
    let claimed = repository
        .claim_batch(
            worker,
            ClaimWindow {
                now,
                stale_before: now - SignedDuration::minutes(5),
            },
            50,
        )
        .await?;
    let event = claimed
        .iter()
        .find(|event| event.event_type == OutboxEventType::RealtimeInvalidate)
        .expect("durable invalidation");
    // Simulate process death before publication, then a different worker
    // reclaiming the committed event. Fence the original worker even on retry.
    let first_worker = worker;
    let original = event;
    let worker = Uuid::new_v4();
    let now = now + SignedDuration::minutes(6);
    let reclaimed = repository
        .claim_batch(
            worker,
            ClaimWindow {
                now,
                stale_before: now - SignedDuration::minutes(5),
            },
            50,
        )
        .await?;
    let event = reclaimed
        .iter()
        .find(|row| row.id == original.id)
        .expect("reclaimed invalidation");
    assert_eq!(event.payload, original.payload);
    let attempts: i16 = sqlx::query_scalar("SELECT attempts FROM outbox_event WHERE id=$1")
        .bind(event.id)
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
    assert_eq!(attempts, 0);
    assert!(!repository.complete(event.id, first_worker, now).await?);
    assert!(!repository.renew_claim(event.id, first_worker).await?);
    assert_eq!(
        repository
            .reschedule(event.id, first_worker, now, "handler_failed", 10)
            .await?,
        RetryResult::NotOwned
    );
    assert_eq!(event.payload.len(), 2);
    let relay = RealtimeService::connect(RedisService::disabled()).await?;
    let mut rx = relay.subscribe();
    for _ in 0..2 {
        let handler = MobileDeliveryService::new(relay.clone());
        assert_eq!(
            handler.handle(event, worker).await,
            Ok(DispatchOutcome::Completed)
        );
        let delivered = rx.try_recv()?;
        assert_eq!(delivered.id, event.id.to_string());
        assert_eq!(delivered.user_id, user.to_string());
        assert_eq!(delivered.kind, MobileEventType::MatchesInvalidated);
        assert!(delivered.data.is_empty());
    }
    assert!(repository.complete(event.id, worker, now).await?);
    Ok(())
}

#[path = "support/sse.rs"]
mod sse;

async fn assert_stream_recovery(db: &Database) -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::StreamExt as _;
    use histae_api_rust::{
        identity::mobile::pg::MobileSessionRepository,
        infra::redis::RedisService,
        notifications::{
            delivery::MobileDeliveryService,
            sse::{MobileEventType, RealtimeService},
        },
        operations::maintenance::{MaintenanceTracker, PgMaintenanceStatusRepository},
        outbox::worker::{OutboxEventDispatcher, OutboxWorker, OutboxWorkerConfig},
    };
    use std::sync::Arc;
    use tower::ServiceExt as _;
    let user = sse::user_id();
    let session = sse::session_id();
    let mut c = db.acquire().await?;
    sqlx::query(
        "INSERT INTO user_account(user_id,phone_number_hash,phone_number_encrypted)
                 VALUES($1,$1::uuid::text,''::bytea)",
    )
    .bind(user)
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "INSERT INTO refresh_token_family(id,user_id,created_at,last_refreshed_at,expires_at)
                 VALUES($1,$2,now(),now(),now()+interval '1 day')",
    )
    .bind(session)
    .bind(user)
    .execute(&mut *c)
    .await?;
    let sessions = Arc::new(MobileSessionRepository::new(db.clone()));
    assert_ne!(user, session);
    assert!(sessions.is_active(user, session).await?);
    assert!(sessions.stream_revision(user, session).await?.is_none());
    sqlx::query(
        "INSERT INTO legal_publication(consent_type,document_version) VALUES
        ('terms_of_service_acceptance','terms-v1'),('privacy_notice_acknowledgement','privacy-v1')",
    )
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "INSERT INTO user_consent(user_id,consent_type,granted,document_version)
        SELECT $1,consent_type,true,document_version FROM legal_publication",
    )
    .bind(user)
    .execute(&mut *c)
    .await?;
    assert!(sessions.stream_revision(user, session).await?.is_some());
    let (api, token) = sse::with_sessions(true, sessions.clone()).await;
    let mut stream = api
        .oneshot(sse::request(Some(&token)))
        .await?
        .into_body()
        .into_data_stream();
    let connected = stream.next().await.expect("connected")?;
    assert!(std::str::from_utf8(&connected)?.contains("event: connected"));

    let worker = |relay| {
        let handler = Arc::new(MobileDeliveryService::new(relay));
        OutboxWorker::new(
            Arc::new(PgOutboxRepository::new(db.clone())),
            Arc::new(
                OutboxEventDispatcher::new(handler.clone(), handler.clone(), handler.clone())
                    .with_realtime(handler),
            ),
            MaintenanceTracker::new(Arc::new(PgMaintenanceStatusRepository::new(db.clone()))),
            OutboxWorkerConfig {
                batch_size: 20,
                handler_concurrency: 2,
                lock_timeout: Duration::from_secs(300),
                max_attempts: 2,
                max_retry_delay: Duration::from_secs(1),
                poll_interval: Duration::from_secs(1),
                resolved_retention: Duration::from_secs(86400),
                purge_interval: Duration::from_secs(3600),
                purge_batch_size: 20,
                purge_max_batches: 1,
                status_interval: Duration::from_secs(60),
            },
        )
        .expect("worker identifier")
    };
    // These are separate commits. Expiration/revocation returns the account to
    // its original rights before its next heartbeat. Only the loss token differs.
    sqlx::query("INSERT INTO user_subscription(user_id,plan) VALUES($1,'premium')")
        .bind(user)
        .execute(&mut *c)
        .await?;
    assert!(
        sessions
            .stream_revision(user, session)
            .await?
            .unwrap()
            .premium
    );
    sqlx::query("UPDATE user_subscription SET plan='free' WHERE user_id=$1")
        .bind(user)
        .execute(&mut *c)
        .await?;
    sqlx::query(
        "INSERT INTO user_consent(user_id,consent_type,granted,document_version,withdrawn_at)
                 VALUES($1,'location_consent',false,'test',now())",
    )
    .bind(user)
    .execute(&mut *c)
    .await?;
    let offline = RealtimeService::connect(RedisService::disabled()).await?;
    offline.shutdown();
    assert_eq!(
        worker(offline.clone())
            .run_once(OffsetDateTime::now_utc())
            .await?
            .retried,
        3
    );
    assert!(
        sessions
            .stream_revision(user, session)
            .await?
            .unwrap()
            .loss
            .is_none()
    );
    let now = OffsetDateTime::now_utc() + SignedDuration::seconds(5);
    assert_eq!(worker(offline).run_once(now).await?.dead_lettered, 3);
    let loss = sessions.stream_revision(user, session).await?.unwrap();
    assert!(loss.loss.is_some() && !loss.premium);
    let dead:i64=sqlx::query_scalar("SELECT count(*) FROM outbox_event WHERE status='dead_letter' AND attempts=2 AND payload->>'user_id'=$1")
        .bind(user.to_string()).fetch_one(&mut *c).await?;
    assert_eq!(dead, 3);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM realtime_loss")
            .fetch_one(&mut *c)
            .await?,
        1
    );
    let relay = RealtimeService::connect(RedisService::disabled()).await?;
    let mut recovered = worker(relay.clone());
    assert_eq!(recovered.run_once(now).await?.claimed, 0);
    // A client still connected to a healthy relay must resynchronize.
    assert!(
        tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await?
            .is_none()
    );
    let (restarted, token) =
        sse::with_sessions(true, Arc::new(MobileSessionRepository::new(db.clone()))).await;
    let mut fresh = restarted
        .oneshot(sse::request(Some(&token)))
        .await?
        .into_body()
        .into_data_stream();
    for kind in ["connected", "heartbeat"] {
        let frame = tokio::time::timeout(Duration::from_secs(2), fresh.next())
            .await?
            .expect("new stream")?;
        assert!(std::str::from_utf8(&frame)?.contains(&format!("event: {kind}")));
    }
    let mut observer = relay.subscribe();
    let mut tx = c.begin().await?;
    sqlx::query("UPDATE user_subscription SET plan='premium' WHERE user_id=$1")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO complimentary_premium_grant(user_id) VALUES($1)")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    assert_eq!(
        recovered
            .run_once(OffsetDateTime::now_utc())
            .await?
            .completed,
        1
    );
    let delivered = observer.try_recv()?;
    assert_eq!(delivered.kind, MobileEventType::SubscriptionUpdated);
    assert_eq!(delivered.user_id, user.to_string());
    assert!(delivered.data.is_empty());
    assert!(observer.try_recv().is_err());
    // An effective rights change is independently detected on the next check.
    tokio::time::timeout(Duration::from_secs(2), async {
        while fresh.next().await.is_some() {}
    })
    .await?;
    // Keep this participant out of the publication test's onboarding totals.
    sqlx::query("DELETE FROM user_account WHERE user_id=$1")
        .bind(user)
        .execute(&mut *c)
        .await?;
    Ok(())
}

async fn assert_publication_barrier(db: &Database) -> Result<(), Box<dyn std::error::Error>> {
    let check = "SELECT fct_confirm_publication('location_consent',$1,$2)";
    let mut owner = db.acquire().await?;
    let mut client = db.acquire().await?;
    let validate = |edition: &'static str, explicit| {
        sqlx::query_scalar::<_, bool>(check)
            .bind(edition)
            .bind(explicit)
    };
    assert!(!validate("v1", true).fetch_one(&mut *client).await?);
    assert!(!validate("v1", false).fetch_one(&mut *client).await?);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM legal_publication WHERE consent_type='location_consent'"
        )
        .fetch_one(&mut *client)
        .await?,
        0
    );
    let mut tx = owner.begin().await?;
    sqlx::query("INSERT INTO legal_publication(consent_type,document_version) VALUES('location_consent','v1')").execute(&mut *tx).await?;
    let current = validate("v1", true).fetch_one(&mut *client);
    tokio::pin!(current);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut current)
            .await
            .is_err()
    );
    tx.commit().await?;
    assert!(current.await?);
    let mut second = db.acquire().await?;
    let mut batch = second.begin().await?;
    assert!(validate("v1", true).fetch_one(&mut *batch).await?);
    let publish =
        sqlx::query("UPDATE legal_publication SET document_version='v2',require_explicit=true WHERE consent_type='location_consent'")
            .execute(&mut *owner);
    tokio::pin!(publish);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut publish)
            .await
            .is_err()
    );
    batch.commit().await?;
    publish.await?;
    assert!(!validate("v1", true).fetch_one(&mut *second).await?);
    assert!(!validate("v2", false).fetch_one(&mut *second).await?);
    assert!(validate("v2", true).fetch_one(&mut *second).await?);
    Ok(())
}
