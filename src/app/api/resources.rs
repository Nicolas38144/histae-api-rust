use crate::config::{AppConfig, RateLimitStore, SmsProvider};
use crate::identity::mobile::pg::MobileSessionRepository;
use crate::identity::mobile::sms_safety::{PgSmsSafetyStore, SmsSafetyService};
use crate::identity::mobile::sweego::SweegoWebhookMetrics;
use crate::infra::{postgres::Database, postgres_locks::AccountActivityPool, redis::RedisService};
use crate::media::s3::S3ObjectStorage;
use crate::notifications::sse::RealtimeService;
use crate::operations::{
    metrics::{DependencyConfiguration, OperationalMetrics},
    prometheus::{MetricsRenderer, PrometheusExporter},
    status::{PersistentStatus, PgOperationalStatus},
};
use std::{sync::Arc, time::Duration};

pub(super) struct ApiResources {
    pub(super) database: Database,
    pub(super) sessions: Arc<MobileSessionRepository>,
    pub(super) activity: AccountActivityPool,
    pub(super) redis: RedisService,
    pub(super) storage: Arc<S3ObjectStorage>,
    pub(super) metrics: Arc<OperationalMetrics>,
    pub(super) persistent_status: Arc<PgOperationalStatus>,
    pub(super) callbacks: Arc<SweegoWebhookMetrics>,
    pub(super) realtime: RealtimeService,
    pub(super) sms_safety: SmsSafetyService,
}

impl ApiResources {
    pub(super) async fn connect(config: &AppConfig) -> Result<Self, &'static str> {
        crate::moderation::text::TextModerator::validate_rules()
            .map_err(|_| "invalid_moderation_rules")?;
        let dependencies = DependencyConfiguration {
            redis: config.rate_limit.store == RateLimitStore::Valkey,
            sweego: config.sms.provider == SmsProvider::Sweego,
        };
        let metrics = Arc::new(OperationalMetrics::with_dependencies(dependencies));
        let database = Database::connect(&config.postgres)
            .await
            .map_err(|_| "postgres_connection_failed")?
            .with_metrics(Arc::clone(&metrics));
        let activity = AccountActivityPool::connect(&config.postgres)
            .await
            .map_err(|_| "account_activity_unavailable")?;
        let redis = RedisService::connect(&config.redis, dependencies.redis)
            .await
            .map_err(|_| "redis_connection_failed")?
            .with_metrics(Arc::clone(&metrics));
        let realtime = RealtimeService::connect(redis.clone())
            .await
            .map_err(|_| "redis_subscription_failed")?;
        let storage = Arc::new(
            S3ObjectStorage::new(&config.object_storage)
                .map_err(|_| "object_storage_invalid_configuration")?
                .with_metrics(Arc::clone(&metrics)),
        );
        let callbacks = Arc::new(SweegoWebhookMetrics::default());
        crate::identity::mobile::phone_blocklist::pg::initialize_key(
            &database,
            &config.phone.hash_key,
        )
        .await
        .map_err(|error| error.safe_code())?;
        let sms_safety = SmsSafetyService::new(
            Arc::new(PgSmsSafetyStore::new(database.clone())),
            config.sms.safety.clone(),
            config.phone.hash_key.clone(),
            dependencies.sweego,
        );
        let sessions = Arc::new(
            MobileSessionRepository::new(database.clone()).with_review_cycle(
                config
                    .play_review
                    .as_ref()
                    .map(|review| review.cycle_hash.clone()),
            ),
        );
        sessions
            .revoke_closed_review_sessions()
            .await
            .map_err(|error| error.safe_code())?;
        let persistent_status = Arc::new(PgOperationalStatus::new(
            database.clone(),
            Arc::clone(&callbacks),
            dependencies.sweego && !config.sms.webhook_secret.expose_secret().is_empty(),
            sms_safety.clone(),
        ));
        Ok(Self {
            database,
            sessions,
            activity,
            redis,
            storage,
            metrics,
            persistent_status,
            callbacks,
            realtime,
            sms_safety,
        })
    }

    pub(super) fn metrics_renderer(&self, otp_ttl: Duration) -> Arc<dyn MetricsRenderer> {
        let persistent: Arc<dyn PersistentStatus> = self.persistent_status.clone();
        Arc::new(PrometheusExporter::with_persistent_status(
            Arc::clone(&self.metrics),
            persistent,
            self.database.clone(),
            otp_ttl,
        ))
    }

    pub(super) async fn close(self) {
        let Self {
            database,
            sessions,
            activity,
            redis,
            storage,
            metrics,
            persistent_status,
            callbacks,
            realtime,
            sms_safety,
        } = self;
        drop((
            sessions,
            redis,
            storage,
            metrics,
            persistent_status,
            callbacks,
            realtime,
            sms_safety,
        ));
        tokio::join!(activity.close(), database.close());
    }
}
