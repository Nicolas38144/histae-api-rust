use std::{sync::Arc, time::Duration};

use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    NewOtpRequest, OtpRequestReceipt, OtpRequestStore, PendingOtpRequest, RequestError,
    RequestFuture,
};
use crate::{
    infra::postgres::{Database, DatabaseError, map_sqlx_error},
    localization::Language,
    outbox::{
        pg::PgOutboxRepository,
        types::{NewOutboxEvent, OutboxEventType},
    },
};

type OtpReceiptRow = (String, Vec<u8>, bool, String, Option<Uuid>);

type ExistingRequestRow = (String, bool, String, OffsetDateTime, Option<Uuid>);

#[derive(Clone)]
pub struct PgOtpRequestStore {
    database: Database,
    outbox: Arc<PgOutboxRepository>,
}

impl PgOtpRequestStore {
    pub fn new(database: Database) -> Self {
        Self {
            outbox: Arc::new(PgOutboxRepository::new(database.clone())),
            database,
        }
    }
}

impl OtpRequestStore for PgOtpRequestStore {
    fn enqueue(
        &self,
        request: NewOtpRequest,
    ) -> RequestFuture<'_, OtpRequestReceipt, RequestError> {
        Box::pin(async move {
            let outbox = Arc::clone(&self.outbox);
            self.database
                .transaction(|connection| {
                    Box::pin(
                        async move { enqueue_locked(connection, Some(&outbox), request).await },
                    )
                })
                .await
        })
    }

    fn record_review(
        &self,
        request: NewOtpRequest,
    ) -> RequestFuture<'_, OtpRequestReceipt, RequestError> {
        Box::pin(async move {
            self.database
                .transaction(|connection| {
                    Box::pin(async move { enqueue_locked(connection, None, request).await })
                })
                .await
        })
    }

    fn pending(&self, id: Uuid) -> RequestFuture<'_, Option<PendingOtpRequest>> {
        Box::pin(async move {
            let row: Option<OtpReceiptRow> = sqlx::query_as(
                "SELECT phone_hash, encrypted_phone, registration, language, challenge_id FROM mobile_otp_request r
                 WHERE id=$1 AND encrypted_phone IS NOT NULL AND expires_at > clock_timestamp()
                 AND (r.challenge_id IS NOT NULL OR NOT EXISTS (
                     SELECT 1 FROM mobile_otp_request newer WHERE newer.phone_hash=r.phone_hash
                     AND newer.challenge_id IS NULL AND (newer.created_at,newer.id) > (r.created_at,r.id)))"
            ).bind(id).fetch_optional(self.database.acquire().await?.as_mut()).await.map_err(map_sqlx_error)?;
            row.map(
                |(phone_hash, encrypted_phone, registration, language, challenge_id)| {
                    let language = Language::parse(&language).ok_or(DatabaseError::QueryFailed)?;
                    Ok(PendingOtpRequest {
                        id,
                        phone_hash,
                        encrypted_phone,
                        registration,
                        challenge_id,
                        language,
                    })
                },
            )
            .transpose()
        })
    }

    fn finish(&self, id: Uuid) -> RequestFuture<'_, ()> {
        Box::pin(async move {
            sqlx::query("UPDATE mobile_otp_request SET encrypted_phone=NULL WHERE id=$1")
                .bind(id)
                .execute(self.database.acquire().await?.as_mut())
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }
}

async fn enqueue_locked(
    connection: &mut PgConnection,
    outbox: Option<&PgOutboxRepository>,
    request: NewOtpRequest,
) -> Result<OtpRequestReceipt, RequestError> {
    // Key first, then phone: identical intents serialize across instances and
    // conflicting reuse cannot race a new enqueue. Keep both locks in this transaction.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 6837821))")
        .bind(request.id.to_string())
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    let existing: Option<ExistingRequestRow> = sqlx::query_as(
        "SELECT phone_hash, registration, language, resend_at, challenge_id FROM mobile_otp_request WHERE id=$1",
    )
    .bind(request.id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    let now = database_now(connection).await?;
    if let Some((hash, registration, language, resend_at, challenge_id)) = existing {
        if hash != request.phone_hash
            || registration != request.registration
            || language != request.language.as_str()
            || challenge_id.is_some() != request.challenge_bound
        {
            return Err(RequestError::Conflict);
        }
        return Ok(OtpRequestReceipt {
            resend_after_seconds: seconds_until(resend_at, now),
            challenge_id,
        });
    }

    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 6837822))")
        .bind(&request.phone_hash)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    // Read again after the phone lock: waiting for it must not extend a cooldown.
    let now = database_now(connection).await?;
    let resend_at: Option<OffsetDateTime> = sqlx::query_scalar(
        "SELECT max(resend_at) FROM mobile_otp_request WHERE phone_hash=$1 AND resend_at > $2",
    )
    .bind(&request.phone_hash)
    .bind(now)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if let Some(deadline) = resend_at {
        return Err(RequestError::Cooldown(seconds_until(deadline, now)));
    }

    let challenge_id = request
        .challenge_bound
        .then(crate::shared::id::v4)
        .transpose()
        .map_err(DatabaseError::from)?;
    insert_request(connection, &request, now, outbox.is_some(), challenge_id).await?;
    if let Some(outbox) = outbox {
        outbox
            .enqueue(
                connection,
                &NewOutboxEvent::empty(OutboxEventType::MobileOtpSend, request.id),
            )
            .await?;
    }
    purge_expired(connection, now).await?;
    Ok(OtpRequestReceipt {
        resend_after_seconds: request.cooldown.as_secs(),
        challenge_id,
    })
}

async fn database_now(connection: &mut PgConnection) -> Result<OffsetDateTime, DatabaseError> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(connection)
        .await
        .map_err(map_sqlx_error)
}

async fn insert_request(
    connection: &mut PgConnection,
    request: &NewOtpRequest,
    now: OffsetDateTime,
    send_sms: bool,
    challenge_id: Option<Uuid>,
) -> Result<(), DatabaseError> {
    sqlx::query(
        "INSERT INTO mobile_otp_request(id,phone_hash,encrypted_phone,registration,language,created_at,expires_at,resend_at,challenge_id)
         VALUES($1,$2,$3,$4,$5,$6,$6 + make_interval(secs => $7::double precision),$6 + make_interval(secs => $8::double precision),$9)",
    ).bind(request.id).bind(&request.phone_hash).bind(send_sms.then_some(&request.encrypted_phone)).bind(request.registration)
        .bind(request.language.as_str()).bind(now).bind(request.ttl.as_secs_f64()).bind(request.cooldown.as_secs_f64())
        .bind(challenge_id)
        .execute(connection).await.map_err(map_sqlx_error)?;
    Ok(())
}

async fn purge_expired(
    connection: &mut PgConnection,
    now: OffsetDateTime,
) -> Result<(), DatabaseError> {
    // Retain metadata for the code lifetime; erase payloads on dispatch or maintenance.
    sqlx::query("DELETE FROM mobile_otp_request WHERE id IN (SELECT id FROM mobile_otp_request WHERE expires_at <= $1 AND resend_at <= $1 ORDER BY expires_at,id LIMIT 1000 FOR UPDATE SKIP LOCKED)")
        .bind(now).execute(connection).await.map_err(map_sqlx_error)?;
    Ok(())
}

fn seconds_until(deadline: OffsetDateTime, now: OffsetDateTime) -> u64 {
    let milliseconds = crate::shared::datetime::signed_between(deadline, now)
        .whole_milliseconds()
        .max(0) as u64;
    milliseconds.div_ceil(Duration::from_secs(1).as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_is_rounded_up_and_expired_deadlines_never_underflow() {
        let now = OffsetDateTime::from_unix_timestamp(1_000).expect("timestamp");
        for (milliseconds, expected) in [
            (-1_000, 0),
            (0, 0),
            (1, 1),
            (999, 1),
            (1_000, 1),
            (1_001, 2),
        ] {
            assert_eq!(
                seconds_until(now + time::SignedDuration::milliseconds(milliseconds), now),
                expected
            );
        }
    }
}
