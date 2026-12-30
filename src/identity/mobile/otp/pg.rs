use super::{
    domain::*,
    store::{OtpStore, OtpStoreFuture},
};
use crate::{
    identity::mobile::sweego::SmsFailureReason,
    infra::postgres::{Database, DatabaseError, map_sqlx_error},
};
use std::time::Duration;
use uuid::Uuid;

const MAX_MOBILE_VERIFICATION_ATTEMPTS: i32 = 5;

#[derive(Clone)]
pub struct OtpRepository {
    database: Database,
}

impl OtpRepository {
    pub fn new(database: Database) -> Self {
        Self { database }
    }

    async fn begin_impl(&self, input: BeginOtpDelivery) -> Result<OtpDeliveryStart, DatabaseError> {
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    lock_phone(connection, &input.phone_hash).await?;
                    let ttl_millis = duration_millis(input.ttl)?;
                    let settlement_millis = duration_millis(input.settlement)?;
                    let inserted = sqlx::query_scalar::<_, Uuid>(
                        "INSERT INTO otp_verification
                         (id, phone_number_hash, otp_hash, idempotency_key, expires_at, settlement_deadline, language, channel)
                         VALUES ($1, $2, $3, $4,
                           clock_timestamp() + $5 * INTERVAL '1 millisecond',
                           clock_timestamp() + $6 * INTERVAL '1 millisecond', $7, $8)
                         ON CONFLICT (channel, idempotency_key) DO NOTHING RETURNING id",
                    )
                    .bind(input.id)
                    .bind(&input.phone_hash)
                    .bind(&input.otp_hash)
                    .bind(input.idempotency_key)
                    .bind(ttl_millis)
                    .bind(settlement_millis)
                    .bind(input.language.as_str())
                    .bind(input.channel.as_str())
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    if let Some(id) = inserted {
                        return Ok(OtpDeliveryStart::Created(id));
                    }
                    sqlx::query(
                        "UPDATE otp_verification
                         SET delivery_status = 'unknown', delivery_error_code = 'delivery_unknown'
                         WHERE idempotency_key = $1 AND phone_number_hash = $2 AND language = $3 AND channel = $4
                           AND delivery_status = 'pending'
                           AND settlement_deadline <= clock_timestamp()",
                    )
                    .bind(input.idempotency_key)
                    .bind(&input.phone_hash)
                    .bind(input.language.as_str())
                    .bind(input.channel.as_str())
                    .execute(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    let existing = sqlx::query_as::<_, (Uuid, String, String, String, Option<String>)>(
                        "SELECT id, phone_number_hash, delivery_status, language, delivery_error_code
                         FROM otp_verification WHERE idempotency_key = $1 AND channel = $2",
                    )
                    .bind(input.idempotency_key)
                    .bind(input.channel.as_str())
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or(DatabaseError::QueryFailed)?;
                    if existing.1 != input.phone_hash || existing.3 != input.language.as_str() {
                        return Ok(OtpDeliveryStart::Conflict);
                    }
                    if existing.2 == "failed"
                        && let Some(reason) = existing.4.as_deref().and_then(SmsFailureReason::policy_rejection) {
                        return Ok(OtpDeliveryStart::PolicyRejected(reason));
                    }
                    Ok(OtpDeliveryStart::Existing(
                        OtpDeliveryState::parse(&existing.2)?,
                        existing.0,
                    ))
                })
            })
            .await
    }

    async fn mark_accepted_impl(
        &self,
        id: Uuid,
        phone_hash: String,
        transaction_id: String,
        message_id: String,
    ) -> Result<bool, DatabaseError> {
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    let Some(row) = locked_delivery(connection, id, &phone_hash).await? else {
                        return Ok(false);
                    };
                    if !matches_receipt(&row, &message_id, Some(&transaction_id))
                        || row.delivery_status == OtpDeliveryState::Failed
                    {
                        return Ok(false);
                    }
                    activate(connection, &row).await?;
                    let unexpired = sqlx::query_scalar::<_, bool>(
                        "UPDATE otp_verification SET
                           delivery_status = CASE WHEN delivery_status = 'sent' THEN 'sent' ELSE 'accepted' END,
                           provider_transaction_id = $2, provider_message_id = $3,
                           sent_at = COALESCE(sent_at, clock_timestamp()), delivery_error_code = NULL
                         WHERE id = $1 RETURNING expires_at > clock_timestamp()",
                    )
                    .bind(id)
                    .bind(transaction_id)
                    .bind(message_id)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    Ok(unexpired == Some(true))
                })
            })
            .await
    }

    async fn mark_outcome_impl(
        &self,
        id: Uuid,
        phone_hash: String,
        state: OtpDeliveryState,
        reason: SmsFailureReason,
    ) -> Result<OtpDeliveryState, DatabaseError> {
        if !matches!(state, OtpDeliveryState::Unknown | OtpDeliveryState::Failed) {
            return Err(DatabaseError::QueryFailed);
        }
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    let Some(row) = locked_delivery(connection, id, &phone_hash).await? else {
                        return Ok(state);
                    };
                    if !matches!(
                        row.delivery_status,
                        OtpDeliveryState::Pending | OtpDeliveryState::Unknown
                    ) {
                        return Ok(row.delivery_status);
                    }
                    sqlx::query(
                        "UPDATE otp_verification SET delivery_status = $2, delivery_error_code = $3,
                           failed_at = CASE WHEN $2 = 'failed'
                             THEN COALESCE(failed_at, clock_timestamp()) ELSE failed_at END
                         WHERE id = $1",
                    )
                    .bind(id)
                    .bind(state.as_str())
                    .bind(reason.as_str())
                    .execute(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    Ok(state)
                })
            })
            .await
    }

    async fn apply_sms_event_impl(
        &self,
        event: SmsDeliveryEvent,
    ) -> Result<SmsEventOutcome, DatabaseError> {
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    let identity = sqlx::query_scalar::<_, String>(
                        "SELECT phone_number_hash FROM otp_verification
                         WHERE id = $1 AND provider = 'sweego'",
                    )
                    .bind(event.delivery_id)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    let Some(phone_hash) = identity else {
                        return Ok(SmsEventOutcome::Ignored);
                    };
                    let Some(row) =
                        locked_delivery(connection, event.delivery_id, &phone_hash).await?
                    else {
                        return Ok(SmsEventOutcome::Ignored);
                    };
                    if !matches_receipt(
                        &row,
                        &event.message_id,
                        event.transaction_id.as_deref(),
                    ) {
                        return Ok(SmsEventOutcome::Conflict);
                    }
                    if row.delivery_status == OtpDeliveryState::Failed
                        || (row.delivery_status == OtpDeliveryState::Sent
                            && event.kind == SmsEventKind::Sent)
                    {
                        return Ok(SmsEventOutcome::Ignored);
                    }
                    if event.kind == SmsEventKind::Sent {
                        activate(connection, &row).await?;
                    }
                    let state = if event.kind == SmsEventKind::Sent {
                        OtpDeliveryState::Sent
                    } else {
                        OtpDeliveryState::Failed
                    };
                    sqlx::query(
                        "UPDATE otp_verification SET delivery_status = $2,
                           provider_message_id = $3,
                           provider_transaction_id = COALESCE(provider_transaction_id, $4),
                           sent_at = CASE WHEN $2 = 'sent' THEN COALESCE(sent_at, clock_timestamp()) ELSE sent_at END,
                           provider_sent_at = CASE WHEN $2 = 'sent' THEN COALESCE(provider_sent_at, clock_timestamp()) ELSE provider_sent_at END,
                           failed_at = CASE WHEN $2 = 'failed' THEN COALESCE(failed_at, clock_timestamp()) ELSE failed_at END,
                           delivery_error_code = CASE WHEN $2 = 'failed' THEN 'provider_undelivered' ELSE NULL END,
                           last_webhook_at = clock_timestamp()
                         WHERE id = $1",
                    )
                    .bind(event.delivery_id)
                    .bind(state.as_str())
                    .bind(event.message_id)
                    .bind(event.transaction_id)
                    .execute(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    Ok(SmsEventOutcome::Applied)
                })
            })
            .await
    }

    async fn consume_impl(
        &self,
        phone_hash: String,
        otp_hash: String,
        scope: OtpScope,
    ) -> Result<bool, DatabaseError> {
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    lock_phone(connection, &phone_hash).await?;
                    if crate::identity::mobile::phone_blocklist::pg::otp_blocked_on(
                        connection,
                        &phone_hash,
                    )
                    .await?
                    {
                        return Ok(false);
                    }
                    // The phone lock serializes attempts and delivery changes. Web
                    // already reserves attempts in its challenge table.
                    let used = sqlx::query_scalar::<_, bool>(
                        "UPDATE otp_verification SET used = (otp_hash = $2),
                           verification_attempts = verification_attempts + (otp_hash <> $2)::int
                         WHERE phone_number_hash = $1 AND channel = $3
                           AND ($4::uuid IS NULL OR idempotency_key = $4)
                           AND delivery_status IN ('accepted', 'sent')
                           AND used = false AND expires_at > clock_timestamp()
                           AND CASE WHEN channel = 'web' THEN otp_hash = $2 ELSE verification_attempts < $5 END
                         RETURNING used",
                    )
                    .bind(phone_hash)
                    .bind(otp_hash)
                    .bind(scope.channel().as_str())
                    .bind(scope.challenge_id())
                    .bind(MAX_MOBILE_VERIFICATION_ATTEMPTS)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    Ok(used == Some(true))
                })
            })
            .await
    }

    async fn snapshot_impl(&self) -> Result<OtpDeliverySnapshot, DatabaseError> {
        type SnapshotRow = (
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<f64>,
        );
        let row = sqlx::query_as::<_, SnapshotRow>(
            "SELECT count(*) FILTER (WHERE state = 'pending')::int,
               count(*) FILTER (WHERE state = 'accepted')::int,
               count(*) FILTER (WHERE state = 'sent')::int,
               count(*) FILTER (WHERE state = 'failed')::int,
               count(*) FILTER (WHERE state = 'unknown')::int,
               count(*) FILTER (WHERE state = 'accepted' AND last_webhook_at IS NULL)::int,
               max(EXTRACT(EPOCH FROM (statement_timestamp() - created_at)))
                 FILTER (WHERE state IN ('pending', 'unknown', 'accepted'))::float8,
               avg(EXTRACT(EPOCH FROM (sent_at - created_at)) * 1000)::float8,
               avg(EXTRACT(EPOCH FROM (provider_sent_at - created_at)) * 1000)::float8,
               avg(EXTRACT(EPOCH FROM (failed_at - created_at)) * 1000)::float8
             FROM (
               SELECT *, CASE
                 WHEN delivery_status = 'pending' AND settlement_deadline <= statement_timestamp()
                 THEN 'unknown' ELSE delivery_status END AS state
               FROM otp_verification WHERE expires_at > statement_timestamp()
             ) deliveries",
        )
        .fetch_one(self.database.acquire().await?.as_mut())
        .await
        .map_err(map_sqlx_error)?;
        Ok(OtpDeliverySnapshot {
            states: OtpDeliveryStates {
                pending: row.0,
                accepted: row.1,
                sent: row.2,
                failed: row.3,
                unknown: row.4,
            },
            awaiting_callback: row.5,
            oldest_unresolved_age_seconds: row.6,
            average_acceptance_ms: row.7,
            average_sent_callback_ms: row.8,
            average_failure_ms: row.9,
            retention: "otp_expiry",
            handset_delivery: "not_confirmed",
        })
    }
}

impl OtpStore for OtpRepository {
    fn begin(&self, input: BeginOtpDelivery) -> OtpStoreFuture<'_, OtpDeliveryStart> {
        Box::pin(self.begin_impl(input))
    }

    fn mark_accepted(
        &self,
        id: Uuid,
        phone_hash: String,
        transaction_id: String,
        message_id: String,
    ) -> OtpStoreFuture<'_, bool> {
        Box::pin(self.mark_accepted_impl(id, phone_hash, transaction_id, message_id))
    }

    fn mark_outcome(
        &self,
        id: Uuid,
        phone_hash: String,
        state: OtpDeliveryState,
        reason: SmsFailureReason,
    ) -> OtpStoreFuture<'_, OtpDeliveryState> {
        Box::pin(self.mark_outcome_impl(id, phone_hash, state, reason))
    }

    fn apply_sms_event(&self, event: SmsDeliveryEvent) -> OtpStoreFuture<'_, SmsEventOutcome> {
        Box::pin(self.apply_sms_event_impl(event))
    }

    fn consume(
        &self,
        phone_hash: String,
        otp_hash: String,
        scope: OtpScope,
    ) -> OtpStoreFuture<'_, bool> {
        Box::pin(self.consume_impl(phone_hash, otp_hash, scope))
    }

    fn snapshot(&self) -> OtpStoreFuture<'_, OtpDeliverySnapshot> {
        Box::pin(self.snapshot_impl())
    }
}

fn duration_millis(value: Duration) -> Result<i64, DatabaseError> {
    i64::try_from(value.as_millis()).map_err(|_| DatabaseError::QueryFailed)
}

struct DeliveryRow {
    id: Uuid,
    phone_hash: String,
    delivery_status: OtpDeliveryState,
    message_id: Option<String>,
    transaction_id: Option<String>,
    attempt_number: i64,
    used: bool,
    legacy_mobile: bool,
}

async fn lock_phone(
    connection: &mut sqlx::PgConnection,
    phone_hash: &str,
) -> Result<(), DatabaseError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(phone_hash)
        .execute(connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

async fn locked_delivery(
    connection: &mut sqlx::PgConnection,
    id: Uuid,
    phone_hash: &str,
) -> Result<Option<DeliveryRow>, DatabaseError> {
    lock_phone(connection, phone_hash).await?;
    let row = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            Option<String>,
            Option<String>,
            i64,
            bool,
            bool,
        ),
    >(
        "SELECT id, phone_number_hash, delivery_status, provider_message_id,
           provider_transaction_id, attempt_number, used, channel = 'mobile'
         FROM otp_verification
         WHERE id = $1 AND phone_number_hash = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(phone_hash)
    .fetch_optional(connection)
    .await
    .map_err(map_sqlx_error)?;
    row.map(
        |(
            id,
            phone_hash,
            state,
            message_id,
            transaction_id,
            attempt_number,
            used,
            legacy_mobile,
        )| {
            Ok(DeliveryRow {
                id,
                phone_hash,
                delivery_status: OtpDeliveryState::parse(&state)?,
                message_id,
                transaction_id,
                attempt_number,
                used,
                legacy_mobile,
            })
        },
    )
    .transpose()
}

fn matches_receipt(row: &DeliveryRow, message_id: &str, transaction_id: Option<&str>) -> bool {
    row.message_id
        .as_deref()
        .is_none_or(|stored| stored == message_id)
        && row
            .transaction_id
            .as_deref()
            .is_none_or(|stored| transaction_id.is_none_or(|supplied| supplied == stored))
}

async fn activate(
    connection: &mut sqlx::PgConnection,
    row: &DeliveryRow,
) -> Result<(), DatabaseError> {
    if row.used || !row.legacy_mobile {
        return Ok(());
    }
    sqlx::query(
        "UPDATE otp_verification SET used = true WHERE id = $1 AND (
           expires_at <= clock_timestamp() OR EXISTS (
             SELECT 1 FROM otp_verification
             WHERE phone_number_hash = $2 AND channel = 'mobile' AND attempt_number > $3 AND sent_at IS NOT NULL
           )
         )",
    )
    .bind(row.id)
    .bind(&row.phone_hash)
    .bind(row.attempt_number)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "UPDATE otp_verification SET used = true
         WHERE phone_number_hash = $1 AND channel = 'mobile' AND attempt_number < $2 AND used = false
           AND EXISTS (SELECT 1 FROM otp_verification WHERE id = $3 AND used = false)",
    )
    .bind(&row.phone_hash)
    .bind(row.attempt_number)
    .bind(row.id)
    .execute(connection)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}
