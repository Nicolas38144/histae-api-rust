use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use log::LevelFilter;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use sqlx::{Acquire, ConnectOptions, PgConnection, PgPool, Postgres};

use crate::config::PostgresConfig;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConstraintKind {
    NotNull,
    ForeignKey,
    Unique,
    Check,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DatabaseError {
    IdentifierUnavailable,
    SessionRevoked,
    AccountUnavailable,
    Constraint(ConstraintKind),
    SerializationFailure,
    Deadlock,
    RowNotFound,
    PoolTimedOut,
    ConnectionFailed,
    QueryFailed,
    TransactionBeginFailed,
    TransactionCommitFailed,
    TransactionRollbackFailed,
    SchemaObjectsMissing,
    LegalDocumentConflict,
}

impl From<crate::shared::id::IdUnavailable> for DatabaseError {
    fn from(_: crate::shared::id::IdUnavailable) -> Self {
        Self::IdentifierUnavailable
    }
}

impl DatabaseError {
    pub fn safe_code(self) -> &'static str {
        match self {
            Self::IdentifierUnavailable => "identifier_unavailable",
            Self::SessionRevoked => "authentication_required",
            Self::AccountUnavailable => "account_unavailable",
            Self::Constraint(ConstraintKind::NotNull) => "postgres_not_null_violation",
            Self::Constraint(ConstraintKind::ForeignKey) => "postgres_foreign_key_violation",
            Self::Constraint(ConstraintKind::Unique) => "postgres_unique_violation",
            Self::Constraint(ConstraintKind::Check) => "postgres_check_violation",
            Self::SerializationFailure => "postgres_serialization_failure",
            Self::Deadlock => "postgres_deadlock",
            Self::RowNotFound => "postgres_row_not_found",
            Self::PoolTimedOut => "postgres_pool_timeout",
            Self::ConnectionFailed => "postgres_connection_failed",
            Self::QueryFailed => "postgres_query_failed",
            Self::TransactionBeginFailed => "postgres_transaction_begin_failed",
            Self::TransactionCommitFailed => "postgres_transaction_commit_failed",
            Self::TransactionRollbackFailed => "postgres_transaction_rollback_failed",
            Self::LegalDocumentConflict => "legal_document_version_conflict",
            Self::SchemaObjectsMissing => "postgres_schema_objects_missing",
        }
    }
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.safe_code())
    }
}

impl std::error::Error for DatabaseError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PoolStats {
    pub total: u32,
    pub idle: u32,
    pub waiting: u32,
    pub max: u32,
}

#[derive(Clone)]
pub struct Database {
    metrics: crate::operations::metrics::DependencyMetrics,
    pool: PgPool,
    waiting: Arc<AtomicU32>,
    max_connections: u32,
}

pub type TransactionFuture<'connection, T, E> =
    Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'connection>>;

impl Database {
    pub async fn connect(config: &PostgresConfig) -> Result<Self, DatabaseError> {
        let pool = connect_pool(config, config.max_connections, config.application_name).await?;
        let database = Self {
            metrics: Default::default(),
            pool,
            waiting: Arc::new(AtomicU32::new(0)),
            max_connections: config.max_connections,
        };
        database.ping().await?;
        database.verify_schema_compatibility().await?;
        Ok(database)
    }

    pub fn with_metrics(
        mut self,
        metrics: std::sync::Arc<crate::operations::metrics::OperationalMetrics>,
    ) -> Self {
        self.metrics = crate::operations::metrics::DependencyMetrics::new(metrics);
        self
    }

    pub async fn ping(&self) -> Result<(), DatabaseError> {
        let mut connection = self.acquire().await?;
        self.metrics
            .observe("postgres", "postgres_query_failed", async {
                sqlx::query("SELECT 1")
                    .execute(connection.as_mut())
                    .await
                    .map(|_| ())
                    .map_err(map_sqlx_error)
            })
            .await
    }

    pub async fn acquire(&self) -> Result<sqlx::pool::PoolConnection<Postgres>, DatabaseError> {
        let waiting = WaitingAcquisition::new(&self.waiting);
        let connection = self
            .metrics
            .observe("postgres", "postgres_connection_failed", async {
                self.pool.acquire().await.map_err(map_sqlx_error)
            })
            .await;
        drop(waiting);
        connection
    }

    /// Only for operations whose effects are confined to this SQL transaction.
    /// PostgreSQL aborts a deadlock victim (40P01). Never replay an uncertain commit.
    pub(crate) async fn transaction_retry_deadlock<T, E, F>(&self, operation: F) -> Result<T, E>
    where
        T: Send,
        E: From<DatabaseError> + PartialEq,
        F: Clone
            + for<'connection> FnOnce(
                &'connection mut PgConnection,
            ) -> TransactionFuture<'connection, T, E>,
    {
        match self.transaction(operation.clone()).await {
            Err(error) if error == E::from(DatabaseError::Deadlock) => {
                self.transaction(operation).await
            }
            result => result,
        }
    }

    pub async fn transaction<T, E, F>(&self, operation: F) -> Result<T, E>
    where
        T: Send,
        E: From<DatabaseError>,
        F: for<'connection> FnOnce(
            &'connection mut PgConnection,
        ) -> TransactionFuture<'connection, T, E>,
    {
        let mut connection = self.acquire().await.map_err(E::from)?;
        let mut transaction = self
            .metrics
            .observe(
                "postgres",
                "postgres_transaction_begin_failed",
                connection.begin(),
            )
            .await
            .map_err(|error| E::from(map_transaction_error(error, TransactionPhase::Begin)))?;
        // Business rejections are not dependency outages. Observe the actual
        // transaction commands rather than the application's Result.
        let outcome = operation(&mut transaction).await;
        #[cfg(feature = "webauthn-probe")]
        let outcome = match outcome {
            Ok(value) => crate::identity::admin::guard::before_commit(&mut transaction)
                .await
                .map(|()| value)
                .map_err(E::from),
            Err(error) => Err(error),
        };
        match outcome {
            Ok(value) => {
                self.metrics
                    .observe(
                        "postgres",
                        "postgres_transaction_commit_failed",
                        transaction.commit(),
                    )
                    .await
                    .map_err(|error| {
                        E::from(map_transaction_error(error, TransactionPhase::Commit))
                    })?;
                Ok(value)
            }
            Err(error) => {
                self.metrics
                    .observe(
                        "postgres",
                        "postgres_transaction_rollback_failed",
                        transaction.rollback(),
                    )
                    .await
                    .map_err(|error| {
                        E::from(map_transaction_error(error, TransactionPhase::Rollback))
                    })?;
                Err(error)
            }
        }
    }

    pub async fn verify_schema_compatibility(&self) -> Result<(), DatabaseError> {
        let mut connection = self.acquire().await?;
        verify_schema_compatibility_on(&mut connection).await?;
        super::migrations::verify_current_schema(&mut connection).await?;
        let spatial_index_ready: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_index index
               JOIN pg_class relation ON relation.oid = index.indexrelid
               JOIN pg_namespace namespace ON namespace.oid = relation.relnamespace
               WHERE namespace.nspname = current_schema()
                 AND relation.relname = 'idx_user_presence_discovery_geography' AND index.indisvalid)",
        )
        .fetch_one(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
        if !spatial_index_ready {
            return Err(DatabaseError::SchemaObjectsMissing);
        }
        Ok(())
    }

    pub fn pool_stats(&self) -> PoolStats {
        PoolStats {
            total: self.pool.size(),
            idle: u32::try_from(self.pool.num_idle()).unwrap_or(u32::MAX),
            waiting: self.waiting.load(Ordering::Relaxed),
            max: self.max_connections,
        }
    }

    pub(crate) async fn begin(
        &self,
    ) -> Result<sqlx::Transaction<'static, Postgres>, DatabaseError> {
        sqlx::Transaction::begin(self.acquire().await?, None)
            .await
            .map_err(map_sqlx_error)
    }

    #[cfg(all(test, feature = "postgres-integration"))]
    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

// PostgreSQL dates and timestamps must be finite and fit the time crate's calendar.
// SQLx rejects infinity sentinels at decode time. External imports must use
// finite timestamps too, or queries reading those rows will fail.
pub(super) async fn connect_pool(
    config: &PostgresConfig,
    max_connections: u32,
    application_name: &'static str,
) -> Result<PgPool, DatabaseError> {
    let mut options = PgConnectOptions::new()
        .host(&config.host)
        .port(config.port)
        .username(&config.user)
        .password(config.password.expose_secret())
        .database(&config.database)
        .application_name(application_name)
        .ssl_mode(if config.tls {
            PgSslMode::VerifyFull
        } else {
            PgSslMode::Disable
        })
        .options([
            (
                "statement_timeout",
                config.statement_timeout.as_millis().to_string(),
            ),
            (
                "idle_in_transaction_session_timeout",
                config.idle_transaction_timeout.as_millis().to_string(),
            ),
        ]);
    if let Some(root_certificate) = &config.root_certificate {
        options = options.ssl_root_cert(root_certificate);
    }
    options = options.log_statements(LevelFilter::Off);

    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(config.connect_timeout)
        .idle_timeout(Some(config.idle_timeout))
        .test_before_acquire(true)
        .connect_with(options)
        .await
        .map_err(map_sqlx_error)
}

pub async fn verify_schema_compatibility_on(
    connection: &mut PgConnection,
) -> Result<(), DatabaseError> {
    let objects_present: bool = sqlx::query_scalar(
        "SELECT to_regclass(current_schema() || '.user_account') IS NOT NULL
            AND to_regclass(current_schema() || '.swipe_decision') IS NOT NULL
            AND to_regclass(current_schema() || '.account_erasure') IS NOT NULL
            AND to_regclass(current_schema() || '.admin_webauthn_challenge') IS NOT NULL
            AND EXISTS (
                SELECT 1 FROM pg_attribute
                WHERE attrelid = to_regclass(current_schema() || '.admin_webauthn_challenge')
                  AND attname = 'ceremony_state' AND atttypid = 'bytea'::regtype
                  AND NOT attisdropped
            )
            AND EXISTS (
                SELECT 1 FROM pg_constraint
                WHERE conrelid = to_regclass(current_schema() || '.account_erasure')
                  AND conname = 'account_erasure_step_check'
                  AND convalidated AND pg_get_constraintdef(oid) LIKE '%swipes%'
            )
            AND EXISTS (
                SELECT 1 FROM pg_attribute AS attribute
                JOIN pg_attrdef AS step_default
                  ON step_default.adrelid = attribute.attrelid AND step_default.adnum = attribute.attnum
                WHERE attribute.attrelid = to_regclass(current_schema() || '.account_erasure')
                  AND attribute.attname = 'step' AND NOT attribute.attisdropped
                  AND pg_get_expr(step_default.adbin, step_default.adrelid) = quote_literal('photos') || '::text'
            )
            AND EXISTS (
                SELECT 1 FROM pg_constraint
                WHERE conrelid = to_regclass(current_schema() || '.admin_webauthn_challenge')
                  AND conname = 'chk_admin_webauthn_challenge_state'
            )",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !objects_present {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let sms_safety_ready: bool = sqlx::query_scalar(
        "SELECT to_regclass(current_schema() || '.sms_send_control') IS NOT NULL
            AND to_regclass(current_schema() || '.sms_send_attempt') IS NOT NULL
            AND to_regclass(current_schema() || '.phone_blocklist_control') IS NOT NULL
            AND to_regclass(current_schema() || '.phone_blocklist_entry') IS NOT NULL
            AND to_regclass(current_schema() || '.phone_blocklist_source') IS NOT NULL
            AND to_regclass(current_schema() || '.phone_blocklist_observation') IS NOT NULL
            AND to_regclass(current_schema() || '.idx_otp_channel_idempotency') IS NOT NULL
            AND to_regclass(current_schema() || '.idx_otp_one_usable_legacy_phone') IS NOT NULL
            AND NOT EXISTS (
                SELECT 1 FROM (VALUES ('otp_verification', 'channel'),
                    ('otp_verification', 'verification_attempts'),
                    ('mobile_otp_request', 'challenge_id')) AS required(table_name, column_name)
                WHERE NOT EXISTS (
                    SELECT 1 FROM pg_attribute
                    WHERE attrelid = to_regclass(current_schema() || '.' || required.table_name)
                      AND attname = required.column_name AND NOT attisdropped
                )
            )
            AND to_regclass(current_schema() || '.billing_store_subscription') IS NOT NULL
            AND to_regclass(current_schema() || '.effective_user_subscription') IS NOT NULL
            AND to_regclass(current_schema() || '.complimentary_premium_grant') IS NOT NULL
            AND EXISTS (SELECT 1 FROM pg_attribute
              WHERE attrelid=to_regclass(current_schema() || '.refresh_tokens')
                AND attname='rotation_request_hash' AND atttypid='text'::regtype AND NOT attisdropped)
            AND EXISTS (SELECT 1 FROM pg_attribute
              WHERE attrelid=to_regclass(current_schema() || '.refresh_tokens')
                AND attname='rotation_result' AND atttypid='bytea'::regtype AND NOT attisdropped)
            AND to_regclass(current_schema() || '.web_account_session') IS NOT NULL",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !sms_safety_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let identity_audit_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_constraint
         WHERE conrelid=to_regclass(current_schema() || '.data_access_log')
           AND conname='data_access_log_action_check' AND convalidated
           AND pg_get_constraintdef(oid) LIKE '%admin_correct_profile_identity%'
           AND pg_get_constraintdef(oid) LIKE '%view_dsr_thread%'
           AND pg_get_constraintdef(oid) LIKE '%view_dsr_export%'
           AND pg_get_constraintdef(oid) LIKE '%view_support_case%'
           AND pg_get_constraintdef(oid) LIKE '%admin_review_support%')",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !identity_audit_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let visibility_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_attribute
         WHERE attrelid=to_regclass(current_schema() || '.user_account')
           AND attname='discovery_paused' AND atttypid='bool'::regtype
           AND attnotnull AND NOT attisdropped)",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !visibility_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let review_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_attribute
           WHERE attrelid=to_regclass(current_schema() || '.user_account')
             AND attname='is_review_account' AND atttypid='bool'::regtype
             AND attnotnull AND NOT attisdropped)
         AND EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid=to_regclass(current_schema() || '.user_account')
             AND conname='user_account_review_role_check' AND convalidated)
         AND EXISTS (SELECT 1 FROM pg_attribute
           WHERE attrelid=to_regclass(current_schema() || '.refresh_token_family')
             AND attname='review_cycle_hash' AND atttypid='text'::regtype AND NOT attisdropped)
         AND EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid=to_regclass(current_schema() || '.refresh_token_family')
             AND conname='chk_refresh_family_revocation' AND convalidated
             AND pg_get_constraintdef(oid) LIKE '%review_closed%')",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !review_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    if !swipe_retention_ready_on(connection).await? {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let request_details_ready: bool = sqlx::query_scalar(
        "SELECT (SELECT count(*) = 2 FROM pg_attribute
         WHERE attrelid=to_regclass(current_schema() || '.data_subject_request')
           AND attname IN ('details', 'response') AND atttypid='text'::regtype AND NOT attisdropped)
         AND EXISTS (SELECT 1 FROM pg_attribute
           WHERE attrelid=to_regclass(current_schema() || '.user_report')
             AND attname='public_response' AND atttypid='text'::regtype AND NOT attisdropped)
         AND to_regclass(current_schema() || '.data_request_message') IS NOT NULL
         AND to_regclass(current_schema() || '.assisted_data_export') IS NOT NULL
         AND to_regclass(current_schema() || '.erasure_receipt') IS NOT NULL
         AND to_regclass(current_schema() || '.support_case') IS NOT NULL
         AND EXISTS (SELECT 1 FROM pg_trigger
           WHERE tgrelid=to_regclass(current_schema() || '.data_subject_request')
             AND tgname='trg_save_data_request_reply' AND tgenabled='O' AND NOT tgisinternal)",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !request_details_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let notification_events_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_attribute
           WHERE attrelid = to_regclass(current_schema() || '.match_init')
             AND attname = 'photo_reveal_version' AND atttypid = 'int8'::regtype
             AND attnotnull AND NOT attisdropped)
         AND EXISTS (SELECT 1 FROM pg_constraint
           WHERE conrelid = to_regclass(current_schema() || '.notification')
             AND conname = 'notification_type_check' AND contype = 'c' AND convalidated
             AND pg_get_constraintdef(oid) LIKE '%first_period_ending%'
             AND pg_get_constraintdef(oid) LIKE '%new_session%'
             AND pg_get_constraintdef(oid) LIKE '%data_request_replied%'
             AND pg_get_constraintdef(oid) LIKE '%photos_revealed%'
             AND pg_get_constraintdef(oid) LIKE '%conversation_continued%'
             AND pg_get_constraintdef(oid) LIKE '%continuation_requested%'
             AND pg_get_constraintdef(oid) LIKE '%support_case_updated%')
         AND to_regprocedure(current_schema() || '.fct_assisted_export_is_available(uuid,uuid)') IS NOT NULL
         AND to_regprocedure(current_schema() || '.fct_support_case_update_is_current(uuid,uuid,timestamptz)') IS NOT NULL",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !notification_events_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let notification_preferences_ready: bool = sqlx::query_scalar(
        "SELECT to_regclass(current_schema() || '.user_notification_preference') IS NOT NULL
            AND to_regclass(current_schema() || '.match_notification_preference') IS NOT NULL",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !notification_preferences_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let languages_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.user_account') AND attname='preferred_language' AND atttypid='text'::regtype AND attnotnull AND NOT attisdropped)
          AND EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.device_token') AND attname='language' AND NOT attisdropped)
          AND EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.user_consent') AND attname='document_language' AND NOT attisdropped)
          AND EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.otp_verification') AND attname='language' AND NOT attisdropped)
          AND to_regclass(current_schema() || '.trait_translation') IS NOT NULL
          AND to_regclass(current_schema() || '.profile_question_translation') IS NOT NULL
          AND to_regclass(current_schema() || '.subscription_plan_translation') IS NOT NULL
          AND to_regclass(current_schema() || '.subscription_plan_feature_translation') IS NOT NULL"
    ).fetch_one(&mut *connection).await.map_err(map_sqlx_error)?;
    if !languages_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let credits_ready: bool = sqlx::query_scalar(
        "SELECT to_regclass(current_schema() || '.continuation_wallet') IS NOT NULL
            AND to_regclass(current_schema() || '.continuation_reservation') IS NOT NULL
            AND to_regclass(current_schema() || '.advertising_reward_intent') IS NOT NULL
            AND EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.advertising_reward_intent') AND attname='credited_at' AND atttypid='timestamptz'::regtype AND NOT attisdropped)
            AND EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.continuation_wallet') AND attname='week_start' AND atttypid='date'::regtype AND attnotnull AND NOT attisdropped)
            AND EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(current_schema() || '.continuation_usage') AND attname='free_used_count' AND NOT attisdropped)",
    ).fetch_one(&mut *connection).await.map_err(map_sqlx_error)?;
    if !credits_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let inactivity_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid=to_regclass(current_schema() || '.match_init')
         AND tgname='trg_match_inactivity' AND tgenabled='O' AND NOT tgisinternal)",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !inactivity_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    let spatial_ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_extension extension
           JOIN pg_namespace namespace ON namespace.oid = extension.extnamespace
           WHERE extension.extname = 'postgis' AND namespace.nspname = 'public')",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if !spatial_ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    Ok(())
}

async fn swipe_retention_ready_on(connection: &mut PgConnection) -> Result<bool, DatabaseError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_constraint
         WHERE conrelid = to_regclass(current_schema() || '.swipe_decision')
           AND conname = 'swipe_decision_retention_30_days_check'
           AND contype = 'c' AND convalidated)",
    )
    .fetch_one(connection)
    .await
    .map_err(map_sqlx_error)
}

struct WaitingAcquisition<'counter> {
    counter: &'counter AtomicU32,
}

impl<'counter> WaitingAcquisition<'counter> {
    fn new(counter: &'counter AtomicU32) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self { counter }
    }
}

impl Drop for WaitingAcquisition<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn map_sqlstate(code: Option<&str>) -> DatabaseError {
    match code {
        Some("P0E01") => DatabaseError::AccountUnavailable,
        Some("23502") => DatabaseError::Constraint(ConstraintKind::NotNull),
        Some("23503") => DatabaseError::Constraint(ConstraintKind::ForeignKey),
        Some("23505") => DatabaseError::Constraint(ConstraintKind::Unique),
        Some("23514") => DatabaseError::Constraint(ConstraintKind::Check),
        Some("40001") => DatabaseError::SerializationFailure,
        Some("40P01") => DatabaseError::Deadlock,
        _ => DatabaseError::QueryFailed,
    }
}

pub fn map_sqlx_error(error: sqlx::Error) -> DatabaseError {
    match error {
        sqlx::Error::PoolTimedOut => DatabaseError::PoolTimedOut,
        sqlx::Error::Io(_) | sqlx::Error::Tls(_) | sqlx::Error::PoolClosed => {
            DatabaseError::ConnectionFailed
        }
        sqlx::Error::RowNotFound => DatabaseError::RowNotFound,
        sqlx::Error::Database(database) => map_sqlstate(database.code().as_deref()),
        _ => DatabaseError::QueryFailed,
    }
}

#[derive(Clone, Copy)]
enum TransactionPhase {
    Begin,
    Commit,
    Rollback,
}

fn map_transaction_error(error: sqlx::Error, phase: TransactionPhase) -> DatabaseError {
    let mapped = map_sqlx_error(error);
    if matches!(
        mapped,
        DatabaseError::AccountUnavailable
            | DatabaseError::Constraint(_)
            | DatabaseError::SerializationFailure
            | DatabaseError::Deadlock
    ) {
        return mapped;
    }
    match phase {
        TransactionPhase::Begin => DatabaseError::TransactionBeginFailed,
        TransactionPhase::Commit => DatabaseError::TransactionCommitFailed,
        TransactionPhase::Rollback => DatabaseError::TransactionRollbackFailed,
    }
}

pub fn duration_setting(value: &str) -> Result<std::time::Duration, DatabaseError> {
    let normalized = value.trim();
    if normalized == "0" {
        return Ok(std::time::Duration::ZERO);
    }
    let (number, multiplier) = if let Some(number) = normalized.strip_suffix("ms") {
        (number, 1_u64)
    } else if let Some(number) = normalized.strip_suffix('s') {
        (number, 1_000)
    } else if let Some(number) = normalized.strip_suffix("min") {
        (number, 60_000)
    } else {
        return Err(DatabaseError::QueryFailed);
    };
    let number = u64::from_str(number.trim()).map_err(|_| DatabaseError::QueryFailed)?;
    number
        .checked_mul(multiplier)
        .map(std::time::Duration::from_millis)
        .ok_or(DatabaseError::QueryFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_publicly_relevant_sqlstates_without_database_details() {
        assert_eq!(
            map_sqlstate(Some("P0E01")),
            DatabaseError::AccountUnavailable
        );
        assert_eq!(
            map_sqlstate(Some("23505")),
            DatabaseError::Constraint(ConstraintKind::Unique)
        );
        assert_eq!(
            map_sqlstate(Some("23503")),
            DatabaseError::Constraint(ConstraintKind::ForeignKey)
        );
        assert_eq!(
            map_sqlstate(Some("40001")),
            DatabaseError::SerializationFailure
        );
        assert_eq!(map_sqlstate(Some("XX000")), DatabaseError::QueryFailed);
    }

    #[test]
    fn parses_postgres_timeout_settings_without_loss() {
        assert_eq!(
            duration_setting("15000ms"),
            Ok(std::time::Duration::from_secs(15))
        );
        assert_eq!(
            duration_setting("30s"),
            Ok(std::time::Duration::from_secs(30))
        );
        assert_eq!(
            duration_setting("1min"),
            Ok(std::time::Duration::from_secs(60))
        );
        assert_eq!(duration_setting("0"), Ok(std::time::Duration::ZERO));
        assert_eq!(duration_setting("private"), Err(DatabaseError::QueryFailed));
    }
}
