use std::fmt;
use std::sync::Arc;

use serde::Serialize;
use uuid::Uuid;

use super::domain::{ActiveAccount, RotationOutcome, decode_cursor, encode_cursor};
use super::play_review::NewReviewAccount;
use super::refresh_recovery::{RefreshRecovery, RefreshRotation};
use super::store::MobileSessionStore;
use super::tokens::{TokenError, TokenService};
use crate::infra::postgres::DatabaseError;
use crate::shared::datetime::wire_millis;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MobileAuthError {
    InvalidRefreshToken,
    InvalidAccessToken,
    AuthenticationRequired,
    AccountUnavailable,
    AccountCheckFailed,
    SessionNotFound,
    InvalidCursor,
    Internal,
}

impl fmt::Display for MobileAuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidRefreshToken => "invalid_or_expired_refresh_token",
            Self::InvalidAccessToken => "invalid_or_expired_access_token",
            Self::AuthenticationRequired => "authentication_required",
            Self::AccountUnavailable => "account_unavailable",
            Self::AccountCheckFailed => "account_check_failed",
            Self::SessionNotFound => "session_not_found",
            Self::InvalidCursor => "invalid_cursor",
            Self::Internal => "internal_error",
        })
    }
}

impl std::error::Error for MobileAuthError {}

impl From<DatabaseError> for MobileAuthError {
    fn from(_: DatabaseError) -> Self {
        Self::Internal
    }
}

impl From<TokenError> for MobileAuthError {
    fn from(_: TokenError) -> Self {
        Self::Internal
    }
}

#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct TokenPair {
    pub access_token: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for TokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenPair").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedMobile {
    pub account: ActiveAccount,
    pub session_id: Uuid,
    pub access_expires_at_seconds: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MobileSessionView {
    pub id: Uuid,
    pub created_at: String,
    pub last_refreshed_at: String,
    pub expires_at: String,
    pub current: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MobileSessionPage {
    pub sessions: Vec<MobileSessionView>,
    pub next_cursor: Option<String>,
}

#[derive(Clone)]
pub struct MobileAuthService {
    tokens: TokenService,
    sessions: Arc<dyn MobileSessionStore>,
}

impl MobileAuthService {
    pub fn new(tokens: TokenService, sessions: Arc<dyn MobileSessionStore>) -> Self {
        Self { tokens, sessions }
    }

    pub async fn authenticate(
        &self,
        bearer_token: &str,
    ) -> Result<AuthenticatedMobile, MobileAuthError> {
        let verified = self
            .tokens
            .verify_access_token(bearer_token)
            .map_err(|_| MobileAuthError::InvalidAccessToken)?;
        let account = self
            .sessions
            .active_account(verified.user_id, verified.session_id)
            .await
            .map_err(|_| MobileAuthError::AccountCheckFailed)?
            .ok_or(MobileAuthError::AuthenticationRequired)?;
        if account.is_banned {
            return Err(MobileAuthError::AccountUnavailable);
        }
        Ok(AuthenticatedMobile {
            account,
            session_id: verified.session_id,
            access_expires_at_seconds: verified.expires_at_seconds,
        })
    }

    pub async fn issue_token_pair(&self, user_id: Uuid) -> Result<TokenPair, MobileAuthError> {
        let refresh = self.tokens.new_refresh_token()?;
        let refresh_token = refresh.plain.clone();
        let session = self.sessions.create(user_id, refresh).await?;
        self.pair_from_session(session, refresh_token)
    }

    pub(super) async fn issue_review_token_pair(
        &self,
        account: NewReviewAccount,
    ) -> Result<TokenPair, MobileAuthError> {
        let refresh = self.tokens.new_refresh_token()?;
        let refresh_token = refresh.plain.clone();
        let session = self
            .sessions
            .create_review_session(account, refresh)
            .await?;
        self.pair_from_session(session, refresh_token)
    }

    fn pair_from_session(
        &self,
        session: Option<super::domain::MobileSessionIdentity>,
        refresh_token: String,
    ) -> Result<TokenPair, MobileAuthError> {
        let session = session.ok_or(MobileAuthError::AccountUnavailable)?;
        Ok(TokenPair {
            access_token: self.tokens.access_token_with_deadline(
                session.user_id,
                session.session_id,
                session.review_expires_at,
            )?,
            refresh_token,
        })
    }

    pub async fn refresh(&self, raw_token: &str) -> Result<TokenPair, MobileAuthError> {
        self.refresh_with_attempt(raw_token, None).await
    }

    pub async fn refresh_with_attempt(
        &self,
        raw_token: &str,
        attempt: Option<Uuid>,
    ) -> Result<TokenPair, MobileAuthError> {
        let parsed = TokenService::parse_refresh_token(raw_token)
            .ok_or(MobileAuthError::InvalidRefreshToken)?;
        let next = self.tokens.new_refresh_token()?;
        let candidate = next.plain.clone();
        let rotation = if let Some(attempt) = attempt {
            let recovery = RefreshRecovery::new(raw_token, attempt, &candidate)
                .map_err(|_| MobileAuthError::Internal)?;
            self.sessions
                .rotate_recoverable(parsed.jti, parsed.hash, next, recovery)
                .await?
        } else {
            RefreshRotation::outcome(self.sessions.rotate(parsed.jti, parsed.hash, next).await?)
        };
        let (session, refresh_token) = match rotation {
            RefreshRotation::Outcome(RotationOutcome::Rotated(session)) => (session, candidate),
            RefreshRotation::Recovered {
                session,
                refresh_token,
            } => (session, refresh_token.expose_secret().to_owned()),
            RefreshRotation::Outcome(RotationOutcome::Invalid | RotationOutcome::ReplayRevoked) => {
                return Err(MobileAuthError::InvalidRefreshToken);
            }
        };
        Ok(TokenPair {
            access_token: self.tokens.access_token_with_deadline(
                session.user_id,
                session.session_id,
                session.review_expires_at,
            )?,
            refresh_token,
        })
    }

    pub async fn logout(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        raw_token: &str,
        device_id: Option<Uuid>,
    ) -> Result<(), MobileAuthError> {
        let parsed = TokenService::parse_refresh_token(raw_token)
            .ok_or(MobileAuthError::InvalidRefreshToken)?;
        if !self
            .sessions
            .logout(user_id, session_id, parsed.jti, parsed.hash, device_id)
            .await?
        {
            return Err(MobileAuthError::InvalidRefreshToken);
        }
        Ok(())
    }

    pub async fn list_sessions(
        &self,
        user_id: Uuid,
        current_session_id: Uuid,
        limit: u32,
        raw_cursor: Option<&str>,
    ) -> Result<MobileSessionPage, MobileAuthError> {
        if limit == 0 {
            return Err(MobileAuthError::InvalidCursor);
        }
        let cursor = decode_cursor(raw_cursor).map_err(|_| MobileAuthError::InvalidCursor)?;
        let mut rows = self
            .sessions
            .list(
                user_id,
                limit.checked_add(1).ok_or(MobileAuthError::InvalidCursor)?,
                cursor,
            )
            .await?;
        let has_more = rows.len() > limit as usize;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next_cursor = if has_more {
            rows.last()
                .map(|row| {
                    encode_cursor(&super::domain::SessionCursor {
                        at: row.cursor_at.clone(),
                        id: row.id,
                    })
                })
                .transpose()
                .map_err(|_| MobileAuthError::Internal)?
        } else {
            None
        };
        let sessions = rows
            .into_iter()
            .map(|row| MobileSessionView {
                id: row.id,
                created_at: wire_millis(row.created_at),
                last_refreshed_at: wire_millis(row.last_refreshed_at),
                expires_at: wire_millis(row.expires_at),
                current: row.id == current_session_id,
            })
            .collect();
        Ok(MobileSessionPage {
            sessions,
            next_cursor,
        })
    }

    pub async fn revoke_session(
        &self,
        user_id: Uuid,
        current_session_id: Uuid,
        target_id: Uuid,
    ) -> Result<(), MobileAuthError> {
        match self
            .sessions
            .revoke(user_id, current_session_id, Some(target_id))
            .await?
        {
            None => Err(MobileAuthError::InvalidRefreshToken),
            Some(0) => Err(MobileAuthError::SessionNotFound),
            Some(_) => Ok(()),
        }
    }

    pub async fn logout_all(
        &self,
        user_id: Uuid,
        current_session_id: Uuid,
    ) -> Result<u64, MobileAuthError> {
        self.sessions
            .revoke(user_id, current_session_id, None)
            .await?
            .ok_or(MobileAuthError::InvalidRefreshToken)
    }
}
