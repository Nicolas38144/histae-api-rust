use crate::infra::postgres::{DatabaseError, map_sqlx_error};
use crate::matches::domain::{
    MATCH_PURGE_DAYS, MatchAvailabilityFailure, MatchCommandResult, MatchRecord, MatchStatus,
};
use crate::matches::store::MatchActor;
use crate::matches::store::MatchStoreError;
use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// Lock order: match, accounts in UUID order, session. Read the database
/// clock after the last wait. A later logout must wait for this transaction.
pub(super) async fn lock_session(
    connection: &mut PgConnection,
    actor: MatchActor,
) -> Result<DateTime<Utc>, MatchStoreError> {
    let (expires_at, now) = sqlx::query_as::<_, (DateTime<Utc>, DateTime<Utc>)>(
        "WITH family AS MATERIALIZED (
            SELECT expires_at FROM refresh_token_family
            WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL FOR SHARE
         )
         SELECT expires_at, clock_timestamp() FROM family",
    )
    .bind(actor.session_id)
    .bind(actor.user_id)
    .fetch_optional(connection)
    .await
    .map_err(map_sqlx_error)?
    .ok_or(MatchStoreError::SessionRevoked)?;
    if expires_at <= now || now.timestamp().unsigned_abs() >= actor.access_expires_at_seconds {
        return Err(MatchStoreError::SessionRevoked);
    }
    Ok(now)
}

pub(super) async fn lock_available_match(
    connection: &mut PgConnection,
    match_id: Uuid,
    actor: MatchActor,
) -> Result<MatchCommandResult<MatchRecord>, MatchStoreError> {
    let row = sqlx::query(
        "SELECT id, user1_id, user2_id, status, expires_at, purge_after,
                  continuation_initiator_id, created_at, last_message_at
           FROM match_init
             WHERE id = $1 AND (user1_id = $2 OR user2_id = $2)
             AND EXISTS (
               SELECT 1 FROM user_account a JOIN user_account b
                 ON b.is_review_account=a.is_review_account
                 WHERE a.user_id=match_init.user1_id AND b.user_id=match_init.user2_id
             )
             AND NOT EXISTS (
               SELECT 1 FROM user_block
               WHERE (blocker_id = match_init.user1_id AND blocked_id = match_init.user2_id)
                  OR (blocker_id = match_init.user2_id AND blocked_id = match_init.user1_id)
             )
             AND NOT EXISTS (
               SELECT 1 FROM user_account
               WHERE user_id IN (match_init.user1_id, match_init.user2_id)
                 AND (deleted_at IS NOT NULL OR is_banned)
             )
           FOR UPDATE",
    )
    .bind(match_id)
    .bind(actor.user_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?;
    let Some(row) = row else {
        return Ok(MatchCommandResult::Unavailable(
            MatchAvailabilityFailure::NotFound,
        ));
    };
    let mut record = map_match_record(&row).map_err(MatchStoreError::from)?;
    crate::identity::pg_guards::lock_eligible_accounts(
        connection,
        &[record.user1_id, record.user2_id],
        None,
    )
    .await?;
    let now = lock_session(connection, actor).await?;
    if record.status == MatchStatus::Confirmed && record.expires_at <= now {
        // Access expires at the deadline even when the bounded purge job is late.
        sqlx::query("UPDATE match_init SET status='ended',purge_after=$2 WHERE id=$1")
            .bind(match_id)
            .bind(now)
            .execute(connection)
            .await
            .map_err(map_sqlx_error)?;
        return Ok(MatchCommandResult::Unavailable(
            MatchAvailabilityFailure::Expired,
        ));
    }
    if record.status == MatchStatus::Active && record.expires_at <= now {
        let opened = sqlx::query(
            "UPDATE match_init
             SET status = 'awaiting_continuation', expires_at = expires_at + INTERVAL '24 hours'
             WHERE id = $1
             RETURNING id, user1_id, user2_id, status, expires_at, purge_after,
                       continuation_initiator_id, created_at, last_message_at",
        )
        .bind(match_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?;
        record = map_match_record(&opened).map_err(MatchStoreError::from)?;
    }
    if record.status == MatchStatus::AwaitingContinuation && record.expires_at <= now {
        sqlx::query("UPDATE match_init SET status = 'expired', purge_after = $2 WHERE id = $1")
            .bind(match_id)
            .bind(now + TimeDelta::days(MATCH_PURGE_DAYS))
            .execute(&mut *connection)
            .await
            .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?;
        sqlx::query("DELETE FROM continuation_reservation WHERE match_id=$1")
            .bind(match_id)
            .execute(connection)
            .await
            .map_err(map_sqlx_error)?;
        return Ok(MatchCommandResult::Unavailable(
            MatchAvailabilityFailure::Expired,
        ));
    }
    if !matches!(
        record.status,
        MatchStatus::Active | MatchStatus::AwaitingContinuation | MatchStatus::Confirmed
    ) {
        return Ok(MatchCommandResult::Unavailable(
            MatchAvailabilityFailure::InvalidState,
        ));
    }
    Ok(MatchCommandResult::Available(record))
}

pub(super) fn parse_status(value: String) -> Result<MatchStatus, MatchStoreError> {
    MatchStatus::parse(&value).ok_or(MatchStoreError::Database(DatabaseError::QueryFailed))
}

pub(super) fn map_match_record(row: &sqlx::postgres::PgRow) -> Result<MatchRecord, DatabaseError> {
    let status: String = row.try_get("status").map_err(map_sqlx_error)?;
    Ok(MatchRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        user1_id: row.try_get("user1_id").map_err(map_sqlx_error)?,
        user2_id: row.try_get("user2_id").map_err(map_sqlx_error)?,
        status: MatchStatus::parse(&status).ok_or(DatabaseError::QueryFailed)?,
        expires_at: row.try_get("expires_at").map_err(map_sqlx_error)?,
        purge_after: row.try_get("purge_after").map_err(map_sqlx_error)?,
        continuation_initiator_id: row
            .try_get("continuation_initiator_id")
            .map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        last_message_at: row.try_get("last_message_at").map_err(map_sqlx_error)?,
    })
}
