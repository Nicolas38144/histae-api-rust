#![cfg(feature = "postgres-integration")]
#[path = "support/match_actor.rs"]
mod match_actor;
#[path = "support/match_session.rs"]
mod match_session;

use histae_api_rust::infra::postgres_locks::AccountActivityPool;
use histae_api_rust::media::domain::UploadPhoto;
use histae_api_rust::media::service::{PhotoError, PhotoProcessor, PhotoService, ProcessorFuture};
use histae_api_rust::media::storage::{ObjectStorageError, StorageFuture};
use histae_api_rust::shared::clock::SystemClock;
use std::env;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use histae_api_rust::config::{ObjectStorageConfig, PostgresConfig, SecretString};
use histae_api_rust::infra::postgres::{Database, DatabaseError, map_sqlx_error};
use histae_api_rust::media::codec::ProcessedPhoto;
use histae_api_rust::media::domain::{CreationResult, ProcessingPhoto};
use histae_api_rust::media::maintenance::PhotoMaintenanceStore;
use histae_api_rust::media::pg::PgPhotoRepository;
use histae_api_rust::media::s3::S3ObjectStorage;
use histae_api_rust::media::storage::{ExportPhotoReader, PhotoObjectStorage};
use histae_api_rust::media::store::PhotoStore;
use histae_api_rust::outbox::pg::PgOutboxRepository;
use time::{OffsetDateTime, SignedDuration};
use url::Url;
use uuid::Uuid;

#[derive(Debug)]
struct FixtureError(&'static str);

impl fmt::Display for FixtureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "S15 integration fixture error ({})", self.0)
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
        max_connections: 4,
        connect_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(30),
        statement_timeout: Duration::from_secs(15),
        idle_transaction_timeout: Duration::from_secs(30),
        application_name: "histae-rust-s15-integration",
        root_certificate: env::var("NODE_EXTRA_CA_CERTS").ok().map(PathBuf::from),
    })
}

fn storage_config() -> Result<ObjectStorageConfig, FixtureError> {
    let endpoint =
        variable("OBJECT_STORAGE_ENDPOINT")?.replace("storage.histae.localhost", "127.0.0.1");
    Ok(ObjectStorageConfig {
        endpoint: Url::parse(&endpoint).map_err(|_| FixtureError("OBJECT_STORAGE_ENDPOINT"))?,
        region: variable("OBJECT_STORAGE_REGION")?,
        bucket: variable("OBJECT_STORAGE_BUCKET")?,
        access_key: variable("OBJECT_STORAGE_ACCESS_KEY")?,
        secret_key: SecretString::new(variable("OBJECT_STORAGE_SECRET_KEY")?),
        force_path_style: true,
    })
}

async fn fixture(database: &Database, user_id: Uuid) -> Result<(), DatabaseError> {
    let mut connection = database.acquire().await?;
    sqlx::query("INSERT INTO user_account (user_id, role, phone_number_hash, phone_number_encrypted) VALUES ($1, 'user', $2, $3)")
        .bind(user_id).bind(format!("s15-{user_id}")).bind(Vec::<u8>::new())
        .execute(&mut *connection).await.map_err(map_sqlx_error)?;
    sqlx::query("INSERT INTO user_profile (user_id, firstname, birthdate) VALUES ($1, 'Photo', '1990-01-01')")
        .bind(user_id).execute(&mut *connection).await.map_err(map_sqlx_error)?;
    Ok(())
}

async fn cleanup(
    database: &Database,
    user_id: Uuid,
    photo_ids: &[Uuid],
) -> Result<(), DatabaseError> {
    let mut connection = database.acquire().await?;
    sqlx::query("DELETE FROM outbox_event WHERE aggregate_id = ANY($1::uuid[])")
        .bind(photo_ids)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query("DELETE FROM user_account WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

struct TestCodec;

impl PhotoProcessor for TestCodec {
    fn process<'a>(&'a self, _: &'a UploadPhoto) -> ProcessorFuture<'a> {
        Box::pin(async {
            Ok(ProcessedPhoto {
                body: b"RIFF....WEBP".to_vec(),
                mime_type: "image/webp",
                size_bytes: 12,
                width: 2,
                height: 2,
                sha256: [9; 32],
            })
        })
    }
}

#[derive(Default)]
struct UncertainStorage {
    puts: std::sync::atomic::AtomicUsize,
    objects: Mutex<std::collections::HashSet<String>>,
}

impl PhotoObjectStorage for UncertainStorage {
    fn put<'a>(
        &'a self,
        key: &'a str,
        _: Vec<u8>,
        _: &'static str,
        _: &'static str,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let attempt = self.puts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Reject the first PUT before writing and lose the second response.
            if attempt > 0 {
                self.objects.lock().unwrap().insert(key.to_owned());
            }
            if attempt < 2 {
                return Err(ObjectStorageError);
            }
            Ok(())
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            self.objects.lock().unwrap().remove(key);
            Ok(())
        })
    }
    fn signed_get_url<'a>(&'a self, _: &'a str, _: u32) -> StorageFuture<'a, String> {
        Box::pin(async { Ok("synthetic".into()) })
    }
    fn check(&self) -> StorageFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

async fn check_uncertain_upload(
    database: &Database,
    repository: &PgPhotoRepository,
    previous: &ProcessingPhoto,
) -> Result<(), Box<dyn std::error::Error>> {
    let storage = Arc::new(UncertainStorage::default());
    let activity = AccountActivityPool::connect(&postgres_config()?).await?;
    let service = PhotoService::new(
        Arc::new(repository.clone()),
        Arc::new(TestCodec),
        storage.clone(),
        activity.clone(),
        Arc::new(SystemClock),
    );
    let key = Uuid::new_v4();
    let upload = UploadPhoto {
        filename: "example.webp".into(),
        mime_type: "image/webp".into(),
        body: vec![1],
    };
    for _ in 0..2 {
        assert!(matches!(
            service.upload(previous.actor, upload.clone(), key).await,
            Err(PhotoError::StorageUnavailable)
        ));
        assert!(matches!(
            service
                .upload(
                    previous.actor,
                    UploadPhoto {
                        body: vec![2],
                        ..upload.clone()
                    },
                    key
                )
                .await,
            Err(PhotoError::IdempotencyConflict)
        ));
        assert!(matches!(
            repository.create_processing(previous.clone()).await?,
            CreationResult::Replay(_)
        ));
    }
    assert_eq!(storage.objects.lock().unwrap().len(), 1);
    let expired = sqlx::query(
        "UPDATE user_photo SET updated_at='1960-01-01' WHERE user_id=$1 AND status='deleting'",
    )
    .bind(previous.actor.user_id)
    .execute(database.acquire().await?.as_mut())
    .await?;
    assert_eq!(expired.rows_affected(), 2);
    service
        .upload(previous.actor, upload, key)
        .await
        .map_err(|_| FixtureError("retry_upload"))?;
    let claim = OffsetDateTime::UNIX_EPOCH;
    let takeover = claim + SignedDuration::minutes(6);
    for at in [claim, takeover] {
        let objects = repository
            .claim_cleanup_batch(
                at,
                at - SignedDuration::minutes(30),
                at - SignedDuration::minutes(5),
                10,
            )
            .await?;
        assert_eq!(objects.len(), 2);
        if at == takeover {
            for object in objects {
                assert!(!repository.renew_cleanup(object.id, claim).await?);
                assert!(repository.renew_cleanup(object.id, takeover).await?);
                storage.delete(&object.object_key).await?;
                assert!(repository.complete_cleanup(object.id).await?);
                assert!(!repository.complete_cleanup(object.id).await?);
            }
        }
    }
    let current: String =
        sqlx::query_scalar("SELECT object_key FROM user_photo WHERE user_id=$1 AND status='ready'")
            .bind(previous.actor.user_id)
            .fetch_one(database.acquire().await?.as_mut())
            .await?;
    assert_eq!(
        *storage.objects.lock().unwrap(),
        std::collections::HashSet::from([current])
    );
    activity.close().await;
    Ok(())
}

#[tokio::test]
async fn postgres_protocol_preserves_replay_replacement_and_consumption()
-> Result<(), Box<dyn std::error::Error>> {
    let database = Database::connect(&postgres_config()?).await?;
    let repository =
        PgPhotoRepository::new(database.clone(), PgOutboxRepository::new(database.clone()));
    let user_id = Uuid::new_v4();
    let photo_id = Uuid::new_v4();
    let key = Uuid::new_v4();
    cleanup(&database, user_id, &[photo_id]).await?;
    let missing_user = Uuid::new_v4();
    let missing_photo = Uuid::new_v4();
    let missing_now = OffsetDateTime::now_utc();
    assert_eq!(
        repository
            .create_processing(ProcessingPhoto {
                id: missing_photo,
                actor: match_actor::actor(missing_user),
                object_key: format!("profile-photos/{missing_user}/{missing_photo}.webp"),
                idempotency_key: Uuid::new_v4(),
                request_sha256: [1; 32],
                created_at: missing_now,
                expires_at: missing_now + SignedDuration::hours(24),
            })
            .await?,
        CreationResult::ProfileNotFound
    );
    fixture(&database, user_id).await?;
    match_session::open_session(database.acquire().await?.as_mut(), user_id).await?;
    let now = OffsetDateTime::now_utc();
    let processing = ProcessingPhoto {
        id: photo_id,
        actor: match_actor::actor(user_id),
        object_key: format!("profile-photos/{user_id}/{photo_id}.webp"),
        idempotency_key: key,
        request_sha256: [7; 32],
        created_at: now,
        expires_at: now + SignedDuration::hours(24),
    };
    let result: Result<(), Box<dyn std::error::Error>> = async {
        assert_eq!(repository.create_processing(processing.clone()).await?, CreationResult::Created);
        let processed = ProcessedPhoto { body: b"RIFF....WEBP".to_vec(), mime_type: "image/webp", size_bytes: 12, width: 2, height: 2, sha256: [9; 32] };
        assert!(repository.record_processed(photo_id, user_id, &processed).await?);
        assert!(repository.activate(photo_id, match_actor::actor(user_id)).await?);
        let stored_moderation: (String, Vec<String>, String) =
            sqlx::query_as(
                "SELECT status, reason_codes, policy_version
                 FROM content_moderation_case WHERE photo_id = $1",
            )
            .bind(photo_id)
            .fetch_one(database.acquire().await?.as_mut())
            .await?;
        assert_eq!(stored_moderation.0, "approved");
        assert!(stored_moderation.1.is_empty());
        assert_eq!(stored_moderation.2, "manual_photo_v1");
        assert!(matches!(repository.create_processing(ProcessingPhoto { id: Uuid::new_v4(), ..processing.clone() }).await?, CreationResult::Replay(_)));
        assert_eq!(repository.create_processing(ProcessingPhoto { id: Uuid::new_v4(), request_sha256: [8; 32], ..processing.clone() }).await?, CreationResult::IdempotencyConflict);
        assert!(repository.begin_delete(histae_api_rust::identity::AccountActor::Mobile(match_actor::actor(user_id))).await?);
        let outbox_count: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox_event WHERE event_type = 'photo.delete' AND aggregate_id = $1")
            .bind(photo_id).fetch_one(database.acquire().await?.as_mut()).await?;
        assert_eq!(outbox_count, 1);
        repository.complete_deletion(photo_id).await?;
        assert_eq!(repository.create_processing(ProcessingPhoto { id: Uuid::new_v4(), ..processing.clone() }).await?, CreationResult::IdempotencyConsumed);
        let next_id=Uuid::new_v4();
        let next=ProcessingPhoto { id:next_id, object_key:format!("profile-photos/{user_id}/{next_id}.webp"),idempotency_key:Uuid::new_v4(),..processing };
        assert_eq!(repository.create_processing(next.clone()).await?,CreationResult::Created);
        assert!(repository.record_processed(next_id,user_id,&processed).await?);
        assert!(repository.activate(next_id,next.actor).await?);
        check_uncertain_upload(&database,&repository,&next).await?;
        sqlx::query("DELETE FROM outbox_event WHERE aggregate_id=$1").bind(next_id).execute(database.acquire().await?.as_mut()).await?;
        Ok(())
    }.await;
    let cleanup_result = cleanup(&database, user_id, &[photo_id]).await;
    database.close().await;
    result?;
    cleanup_result?;
    Ok(())
}

#[tokio::test]
async fn s3_put_presign_and_idempotent_delete_work_against_local_storage()
-> Result<(), Box<dyn std::error::Error>> {
    let storage =
        S3ObjectStorage::new(&storage_config()?).map_err(|_| FixtureError("storage_new"))?;
    storage
        .check()
        .await
        .map_err(|_| FixtureError("storage_check"))?;
    let key = format!("profile-photos/{}/{}.webp", Uuid::new_v4(), Uuid::new_v4());
    let body = b"private-photo-test".to_vec();
    storage
        .put(&key, body.clone(), "image/webp", "private, max-age=300")
        .await
        .map_err(|_| FixtureError("storage_put"))?;
    assert_eq!(storage.read_photo(&key).await?, body);
    let signed = storage
        .signed_get_url(&key, histae_api_rust::media::domain::PHOTO_URL_TTL_SECONDS)
        .await
        .map_err(|_| FixtureError("storage_presign"))?;
    let response = reqwest::get(&signed).await?;
    assert!(response.status().is_success());
    assert_eq!(
        response.headers()[reqwest::header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(response.bytes().await?.as_ref(), body.as_slice());
    let tampered = signed.replace("private%2C%20no-store", "public");
    assert_ne!(tampered, signed);
    assert!(!reqwest::get(&tampered).await?.status().is_success());
    storage.delete(&key).await?;
    storage.delete(&key).await?;
    assert!(!reqwest::get(&signed).await?.status().is_success());
    Ok(())
}
