//! Account and consent locks shared by transactional user actions.
use crate::{
    config::LegalConfig,
    infra::postgres::{DatabaseError, map_sqlx_error},
};
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, Row};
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
    legal: Option<&LegalConfig>,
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
    if legal.is_some() {
        lock_publications(connection).await?;
    }
    for account in accounts {
        if account
            .try_get::<bool, _>("is_banned")
            .map_err(map_sqlx_error)?
            || account
                .try_get::<Option<DateTime<Utc>>, _>("deleted_at")
                .map_err(map_sqlx_error)?
                .is_some()
        {
            return Err(DatabaseError::AccountUnavailable);
        }
        if let Some(legal) = legal
            && account
                .try_get::<String, _>("role")
                .map_err(map_sqlx_error)?
                == "user"
        {
            let id: Uuid = account.try_get("user_id").map_err(map_sqlx_error)?;
            let consents = sqlx::query(
                "SELECT consent_type
                 FROM user_consent
                 WHERE user_id=$1 AND granted AND withdrawn_at IS NULL
                   AND ((consent_type='terms_of_service_acceptance'
                         AND document_version = (SELECT public.fct_legal_version('terms_of_service_acceptance', $2)))
                     OR (consent_type='privacy_notice_acknowledgement'
                         AND document_version = (SELECT public.fct_legal_version('privacy_notice_acknowledgement', $3))))
                 FOR SHARE",
            )
        .bind(id)
        .bind(&legal.terms_version)
        .bind(&legal.privacy_version)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
            let mut kinds = std::collections::BTreeSet::new();
            for consent in consents {
                kinds.insert(
                    consent
                        .try_get::<String, _>("consent_type")
                        .map_err(map_sqlx_error)?,
                );
            }
            if kinds.len() != 2 {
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
) -> Result<DateTime<Utc>, DatabaseError> {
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
    .ok_or(DatabaseError::SessionRevoked)?;
    if expires_at <= now || now.timestamp().unsigned_abs() >= actor.access_expires_at_seconds {
        return Err(DatabaseError::SessionRevoked);
    }
    Ok(now)
}

/// For commands that do not already hold an account lock.
pub(crate) async fn lock_actor(
    connection: &mut PgConnection,
    actor: super::mobile::MobileActor,
) -> Result<(), DatabaseError> {
    lock_eligible_accounts(connection, &[actor.user_id], None).await?;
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
