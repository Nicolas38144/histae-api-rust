//! Account and consent locks shared by transactional user actions.
use crate::infra::postgres::{DatabaseError, map_sqlx_error};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

/// Serialize pair creation and blocking before either transaction locks a match.
/// This also covers a match row that is not visible until its creator commits.
pub(crate) async fn lock_user_pair(
    connection: &mut PgConnection,
    first: Uuid,
    second: Uuid,
) -> Result<(), DatabaseError> {
    let (first, second) = if first < second {
        (first, second)
    } else {
        (second, first)
    };
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 86302005))")
        .bind(format!("{first}:{second}"))
        .execute(connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn lock_publications(connection: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query("SELECT public.fct_lock_publications()")
        .execute(connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn lock_published_onboarding(
    connection: &mut PgConnection,
    actor: Uuid,
) -> Result<(), DatabaseError> {
    lock_publications(connection).await?;
    if !sqlx::query_scalar::<_, bool>("SELECT public.fct_published_onboarding_current($1)")
        .bind(actor)
        .fetch_one(connection)
        .await
        .map_err(map_sqlx_error)?
    {
        return Err(DatabaseError::AccountUnavailable);
    }
    Ok(())
}

pub(crate) async fn lock_eligible_accounts(
    connection: &mut PgConnection,
    users: &[Uuid],
    require_onboarding: bool,
) -> Result<(), DatabaseError> {
    let accounts = sqlx::query(
        "SELECT user_id,role,is_banned,deleted_at
         FROM user_account
         WHERE user_id=ANY($1)
         ORDER BY user_id FOR SHARE",
    )
    .bind(users)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    if accounts.len() != users.len() {
        return Err(DatabaseError::AccountUnavailable);
    }
    if require_onboarding {
        lock_publications(connection).await?;
    }
    for account in accounts {
        if account
            .try_get::<bool, _>("is_banned")
            .map_err(map_sqlx_error)?
            || account
                .try_get::<Option<OffsetDateTime>, _>("deleted_at")
                .map_err(map_sqlx_error)?
                .is_some()
        {
            return Err(DatabaseError::AccountUnavailable);
        }
        if require_onboarding
            && account
                .try_get::<String, _>("role")
                .map_err(map_sqlx_error)?
                == "user"
        {
            let id: Uuid = account.try_get("user_id").map_err(map_sqlx_error)?;
            // The partial unique index allows one active grant per user and kind.
            let grants = sqlx::query_scalar::<_, String>(
                "SELECT c.consent_type FROM user_consent c
                 JOIN public.legal_publication p USING (consent_type, document_version)
                 WHERE c.user_id=$1 AND c.granted AND c.withdrawn_at IS NULL
                   AND c.consent_type IN ('terms_of_service_acceptance', 'privacy_notice_acknowledgement')
                 FOR SHARE OF c",
            )
            .bind(id)
            .fetch_all(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
            if grants.len() != 2 {
                return Err(DatabaseError::AccountUnavailable);
            }
        }
    }
    Ok(())
}

/// Lock order: match, accounts in UUID order, session. Read the database
/// clock after the last wait. A later logout must wait for this transaction.
pub(crate) async fn lock_session(
    connection: &mut PgConnection,
    actor: super::mobile::MobileActor,
) -> Result<OffsetDateTime, DatabaseError> {
    let (expires_at, now) = sqlx::query_as::<_, (OffsetDateTime, OffsetDateTime)>(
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
    .ok_or(DatabaseError::SessionRevoked)?;
    if expires_at <= now || now.unix_timestamp().unsigned_abs() >= actor.access_expires_at_seconds {
        return Err(DatabaseError::SessionRevoked);
    }
    Ok(now)
}

/// For commands that do not already hold an account lock.
pub(crate) async fn lock_actor(
    connection: &mut PgConnection,
    actor: super::mobile::MobileActor,
) -> Result<(), DatabaseError> {
    lock_eligible_accounts(connection, &[actor.user_id], false).await?;
    lock_session(connection, actor).await?;
    Ok(())
}

pub(crate) async fn lock_account_session(
    connection: &mut PgConnection,
    actor: &super::AccountActor,
) -> Result<(), DatabaseError> {
    match actor {
        super::AccountActor::Mobile(mobile) => {
            lock_session(connection, *mobile).await?;
        }
        super::AccountActor::Web {
            user_id,
            token_hash,
        } => {
            let active: bool = sqlx::query_scalar(
                "WITH current_session AS MATERIALIZED (
                    SELECT expires_at FROM web_account_session
                    WHERE token_hash=$1 AND user_id=$2 FOR SHARE
                )
                SELECT EXISTS (SELECT FROM current_session WHERE expires_at>clock_timestamp())",
            )
            .bind(token_hash)
            .bind(user_id)
            .fetch_one(connection)
            .await
            .map_err(map_sqlx_error)?;
            if !active {
                return Err(DatabaseError::SessionRevoked);
            }
        }
    }
    Ok(())
}

pub(crate) async fn lock_active_owner(
    connection: &mut PgConnection,
    user_id: Uuid,
) -> Result<(), DatabaseError> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM user_account
         WHERE user_id=$1 AND NOT is_banned AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(connection)
    .await
    .map_err(map_sqlx_error)?
    .ok_or(DatabaseError::AccountUnavailable)?;
    Ok(())
}
