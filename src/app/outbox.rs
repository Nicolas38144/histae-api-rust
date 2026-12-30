use std::sync::Arc;
use std::time::Duration;

use crate::app::{BootstrapError, TaskSupervisor, wait_for_shutdown_signal};
use crate::config::{OutboxConfig, SmsProvider};
use crate::identity::mobile::account::MobileAccountRepository;
use crate::identity::mobile::otp::{
    OtpRepository, OtpRequestHandler, OtpService, PgOtpRequestStore,
};
use crate::identity::mobile::sms_safety::{PgSmsSafetyStore, SmsSafetyService};
use crate::identity::mobile::sweego::SweegoSmsService;
use crate::infra::postgres::Database;
use crate::infra::postgres_locks::AccountActivityPool;
use crate::infra::redis::RedisService;
use crate::media::pg::PgPhotoRepository;
use crate::media::s3::S3ObjectStorage;
use crate::media::service::PhotoDeletionHandler;
use crate::media::storage::PhotoObjectStorage;
use crate::media::store::PhotoStore;
use crate::notifications::delivery::{
    MobileDeliveryService, NotificationPushHandler, PgNotificationDeliveryStore,
};
use crate::notifications::push::PushService;
use crate::notifications::sse::RealtimeService;
use crate::operations::logging;
use crate::operations::maintenance::{MaintenanceTracker, PgMaintenanceStatusRepository};
use crate::outbox::pg::PgOutboxRepository;
use crate::outbox::worker::{OutboxEventDispatcher, OutboxWorker, OutboxWorkerConfig};
use crate::privacy::erasure::ErasureService;
use crate::privacy::erasure::pg::PgErasureRepository;

const WORKER_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

pub async fn run(config: OutboxConfig) -> Result<(), &'static str> {
    let database = Database::connect(&config.postgres)
        .await
        .map_err(|_| "postgres_connection_failed")?;
    let activity = AccountActivityPool::connect(&config.postgres)
        .await
        .map_err(|_| "account_activity_unavailable")?;
    let redis = RedisService::connect(&config.redis, true)
        .await
        .map_err(|_| "redis_connection_failed")?;
    let realtime = RealtimeService::publisher(redis)
        .await
        .map_err(|_| "redis_publisher_failed")?;
    let storage: Arc<dyn PhotoObjectStorage> = Arc::new(
        S3ObjectStorage::new(&config.object_storage)
            .map_err(|_| "object_storage_invalid_configuration")?,
    );
    let outbox = Arc::new(
        PgOutboxRepository::new(database.clone()).with_store_availability(
            config.store_billing.apple_enabled,
            config.store_billing.google_enabled,
        ),
    );
    let otp_requests = Arc::new(PgOtpRequestStore::new(database.clone()));
    crate::identity::mobile::phone_blocklist::pg::check_key(&database, &config.phone.hash_key)
        .await
        .map_err(|error| error.safe_code())?;
    let sms_safety = SmsSafetyService::new(
        Arc::new(PgSmsSafetyStore::new(database.clone())),
        config.sms.safety.clone(),
        config.phone.hash_key.clone(),
        config.sms.provider == SmsProvider::Sweego,
    );
    let sms = SweegoSmsService::new(config.sms.clone(), Arc::new(sms_safety))
        .map_err(|_| "sms_client_invalid")?;
    let otp = OtpService::new(
        Arc::new(OtpRepository::new(database.clone())),
        Arc::new(sms),
        config.phone.hash_key.clone(),
        config.sms.region.clone(),
        config.sms.timeout,
        config.sms.otp_ttl,
    );
    let web_otp_handler = Arc::new(crate::identity::web::WebOtpHandler::new(
        crate::identity::web::WebAccountRepository::new(database.clone()),
        otp.clone(),
        config.phone.encryption_key.clone(),
    ));
    let otp_handler = Arc::new(OtpRequestHandler::new(
        otp_requests,
        Arc::new(MobileAccountRepository::new(database.clone())),
        otp,
        config.phone.encryption_key.clone(),
    ));
    let photos = Arc::new(PgPhotoRepository::new(database.clone(), (*outbox).clone()));
    let photo_store: Arc<dyn PhotoStore> = photos.clone();
    let photo_handler = Arc::new(PhotoDeletionHandler::new(photo_store, Arc::clone(&storage)));
    let push_store = Arc::new(PgNotificationDeliveryStore::new(database.clone()));
    let push_sender =
        Arc::new(PushService::new(config.push.clone()).map_err(|_| "push_client_invalid")?);
    let push_handler = Arc::new(NotificationPushHandler::new(push_store, push_sender));
    let erasure_store = Arc::new(PgErasureRepository::new(database.clone()));
    let erasure = Arc::new(ErasureService::new(
        erasure_store,
        activity.clone(),
        photo_handler.clone(),
    ));
    let delivery = Arc::new(MobileDeliveryService::new(realtime));
    let native_billing = Arc::new(crate::billing::stores::StoreBillingService::new(
        crate::billing::stores::pg::StoreRepository::new(
            database.clone(),
            config.phone.encryption_key.clone(),
        ),
        Arc::new(
            crate::billing::stores::StoreVerifier::new(config.store_billing.clone())
                .map_err(|_| "store_verifier_invalid")?,
        ),
        config.store_billing.clone(),
    ));
    let dispatcher = Arc::new(
        OutboxEventDispatcher::new(photo_handler, push_handler, erasure)
            .with_realtime(delivery)
            .with_store_billing(native_billing)
            .with_mobile_otp(otp_handler)
            .with_web_otp(web_otp_handler),
    );
    let tracker = MaintenanceTracker::new(Arc::new(PgMaintenanceStatusRepository::new(
        database.clone(),
    )));
    let mut worker = OutboxWorker::new(
        outbox,
        dispatcher,
        tracker,
        OutboxWorkerConfig::from_workloads(&config.workloads),
    )
    .map_err(|e| e.safe_code())?;
    let _ = logging::info("outbox_worker_started", &[]);
    let mut supervisor = TaskSupervisor::new(WORKER_DRAIN_TIMEOUT);
    let cancellation = supervisor.cancellation_token();
    supervisor.spawn(async move {
        worker.run_until_cancelled(cancellation).await;
        Ok(())
    });
    let signal = tokio::select! {
        signal = wait_for_shutdown_signal() => signal,
        worker = supervisor.wait_for_exit() => worker,
    };
    let shutdown = supervisor.shutdown().await;
    let closed = crate::app::lifecycle::close_resources(async {
        tokio::join!(activity.close(), database.close());
    })
    .await;
    signal.map_err(BootstrapError::safe_code)?;
    shutdown.map_err(BootstrapError::safe_code)?;
    closed
}
