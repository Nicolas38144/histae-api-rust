//! Request-local proof shared by administrative transactions. The extractor
//! installs the server-derived identity only after validating the cookie and
//! origin. Never move an administrative mutation to a detached task.
use super::service::AuthenticatedAdmin;
use crate::{
    http::error::ApiError,
    infra::postgres::{DatabaseError, map_sqlx_error},
};
use axum::{
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use sqlx::PgConnection;
use std::cell::Cell;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(crate) struct Permit {
    pub actor: Uuid,
    pub session: Uuid,
    credential: Uuid,
    role: crate::identity::admin_role::AdminRole,
    recent_ms: Option<i64>,
}

#[derive(Default)]
struct RequestGuard {
    permit: Cell<Option<Permit>>,
    failure: Cell<Option<&'static str>>,
}

tokio::task_local! { static REQUEST: RequestGuard; }

pub(crate) async fn scope(request: Request, next: Next) -> Response {
    // Administrative routes also include GET /api/matches/{userId}. Only
    // authentication extractors can install a permit, never the URL itself.
    REQUEST
        .scope(RequestGuard::default(), async {
            let response = next.run(request).await;
            match REQUEST.with(|r| r.failure.get()) {
                Some("forbidden") => ApiError::new(
                    StatusCode::FORBIDDEN,
                    "admin_action_forbidden",
                    "This administrator action is not allowed.",
                )
                .into_response(),
                Some("reauthenticate") => ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "admin_reauthentication_required",
                    "A recent WebAuthn authentication is required.",
                )
                .into_response(),
                Some(_) => ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "admin_session_invalid",
                    "The administrator session is invalid or expired.",
                )
                .into_response(),
                None => response,
            }
        })
        .await
}

impl Permit {
    pub fn new(actor: &AuthenticatedAdmin, recent_ms: Option<i64>) -> Self {
        Self {
            actor: actor.user_id,
            session: actor.session_id,
            credential: actor.credential_id,
            role: actor.role,
            recent_ms,
        }
    }
    pub fn install(self) -> Result<(), ApiError> {
        REQUEST
            .try_with(|r| r.permit.set(Some(self)))
            .map_err(|_| ApiError::internal())
    }
    pub async fn check(self, connection: &mut PgConnection) -> Result<(), DatabaseError> {
        let result: String = sqlx::query_scalar("SELECT public.fct_admin_guard($1,$2,$3,$4,$5)")
            .bind(self.actor)
            .bind(self.session)
            .bind(self.credential)
            .bind(self.role.as_str())
            .bind(self.recent_ms)
            .fetch_one(connection)
            .await
            .map_err(map_sqlx_error)?;
        let reason = match result.as_str() {
            "ok" => return Ok(()),
            "forbidden" => "forbidden",
            "reauthenticate" => "reauthenticate",
            _ => "session_invalid",
        };
        let _ = REQUEST.try_with(|r| r.failure.set(Some(reason)));
        Err(DatabaseError::SessionRevoked)
    }
}

/// Last database statement before commit. No network side effects here.
/// Public ceremonies, background jobs and mobile transactions have no permit.
pub(crate) async fn before_commit(connection: &mut PgConnection) -> Result<(), DatabaseError> {
    if let Some(permit) = REQUEST.try_with(|r| r.permit.get()).ok().flatten() {
        permit.check(connection).await?;
    }
    Ok(())
}
