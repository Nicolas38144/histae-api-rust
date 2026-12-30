use std::sync::Arc;

use time::OffsetDateTime;

use crate::config::MaintenanceConfig;
use crate::infra::postgres::Database;
use crate::matches::maintenance::{MatchMaintenanceRepository, MatchMaintenanceService};
use crate::media::maintenance::{PhotoMaintenanceService, PhotoMaintenanceStore};
use crate::media::pg::PgPhotoRepository;
use crate::media::s3::S3ObjectStorage;
use crate::media::storage::PhotoObjectStorage;
use crate::operations::logging::{self, SafeLogValue};
use crate::operations::maintenance::{MaintenanceTracker, PgMaintenanceStatusRepository};
use crate::outbox::pg::PgOutboxRepository;
use crate::privacy::maintenance::{PrivacyMaintenanceRepository, PrivacyMaintenanceService};

pub async fn run(config: MaintenanceConfig) -> Result<(), &'static str> {
    let database = Database::connect(&config.postgres)
        .await
        .map_err(|_| "postgres_connection_failed")?;
    let result = async {
        let tracker = MaintenanceTracker::new(Arc::new(PgMaintenanceStatusRepository::new(
            database.clone(),
        )));
        let storage: Arc<dyn PhotoObjectStorage> = Arc::new(
            S3ObjectStorage::new(&config.object_storage)
                .map_err(|_| "object_storage_invalid_configuration")?,
        );
        let photo_repository = Arc::new(PgPhotoRepository::new(
            database.clone(),
            PgOutboxRepository::new(database.clone()),
        ));
        let photo_maintenance_store: Arc<dyn PhotoMaintenanceStore> = photo_repository;
        let matches = MatchMaintenanceService::new(
            MatchMaintenanceRepository::new(database.clone()),
            tracker.clone(),
            config.workloads.clone(),
        );
        let privacy = PrivacyMaintenanceService::new(
            PrivacyMaintenanceRepository::new(database.clone())
                .with_location_policy(config.location),
            tracker.clone(),
        );
        let photos =
            PhotoMaintenanceService::new(photo_maintenance_store, storage, tracker.clone());
        // Await all independent jobs even when one of them fails.
        let (match_result, privacy_result, photo_result, stores) = tokio::join!(
            matches.run_once(OffsetDateTime::now_utc()),
            privacy.run_once(),
            photos.run_once(),
            crate::billing::stores::pg::StoreRepository::schedule(
                &database,
                config.apple_enabled,
                config.google_enabled,
            ),
        );
        let scheduled = stores.map_err(|_| "store_reconciliation_schedule_failed")?;
        let match_result = match_result.map_err(|_| "match_maintenance_failed")?;
        let privacy_result = privacy_result.map_err(|_| "privacy_maintenance_failed")?;
        let photo_result = photo_result.map_err(|_| "photo_maintenance_failed")?;
        let matches_processed = match_result.map_or(0, |result| result.processed());
        let privacy_processed = privacy_result.map_or(0, |run| run.result.processed());
        logging::info(
            if photo_result.result.failed == 0 {
                "maintenance_completed"
            } else {
                "maintenance_partial"
            },
            &[
                ("store_checks_scheduled", SafeLogValue::Unsigned(scheduled)),
                (
                    "matches_processed",
                    SafeLogValue::Unsigned(matches_processed),
                ),
                (
                    "privacy_processed",
                    SafeLogValue::Unsigned(privacy_processed),
                ),
                (
                    "photos_cleaned",
                    SafeLogValue::Unsigned(photo_result.result.cleaned),
                ),
                (
                    "photo_failures",
                    SafeLogValue::Unsigned(photo_result.result.failed),
                ),
                (
                    "photos_expired_requests",
                    SafeLogValue::Unsigned(photo_result.result.expired_idempotency_records),
                ),
            ],
        )
        .map_err(|_| "maintenance_log_failed")?;
        if photo_result.result.failed > 0 {
            return Err("photo_cleanup_incomplete");
        }
        Ok(())
    }
    .await;
    let closed = crate::app::lifecycle::close_resources(database.close()).await;
    result.and(closed)
}
