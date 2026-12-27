use crate::shared::cursor;
pub use crate::shared::datetime::wire_millis as wire_timestamp;
use std::fmt;

use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountRole {
    User,
    Admin,
    Superadmin,
}

impl AccountRole {
    pub fn parse(value: &str) -> Result<Self, DomainError> {
        match value {
            "user" => Ok(Self::User),
            "admin" => Ok(Self::Admin),
            "superadmin" => Ok(Self::Superadmin),
            _ => Err(DomainError::InvalidStoredRole),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveAccount {
    pub preferred_language: crate::localization::Language,
    pub user_id: Uuid,
    pub role: AccountRole,
    pub is_banned: bool,
    pub onboarding_complete: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MobileSessionIdentity {
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub review_expires_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MobileSessionRow {
    pub id: Uuid,
    pub created_at: OffsetDateTime,
    pub last_refreshed_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub cursor_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionCursor {
    pub at: String,
    pub id: Uuid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RotationOutcome {
    Rotated(MobileSessionIdentity),
    Invalid,
    ReplayRevoked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DomainError {
    InvalidCursor,
    InvalidStoredRole,
}

impl fmt::Display for DomainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidCursor => "invalid_cursor",
            Self::InvalidStoredRole => "invalid_stored_role",
        })
    }
}

impl std::error::Error for DomainError {}

pub fn decode_cursor(value: Option<&str>) -> Result<Option<SessionCursor>, DomainError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let cursor = cursor::decode_strict(value).ok_or(DomainError::InvalidCursor)?;
    Ok(Some(SessionCursor {
        at: cursor.original_at,
        id: cursor.id,
    }))
}

pub fn encode_cursor(cursor: &SessionCursor) -> Result<String, DomainError> {
    cursor::encode(&cursor.at, cursor.id).map_err(|_| DomainError::InvalidCursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_matches_the_nest_base64url_shape_and_timestamp_rules() {
        let cursor = SessionCursor {
            at: "2026-09-20T12:34:56.123456Z".to_owned(),
            id: Uuid::new_v4(),
        };
        let encoded = encode_cursor(&cursor).expect("encode cursor");
        assert_eq!(decode_cursor(Some(&encoded)), Ok(Some(cursor)));
        assert_eq!(
            decode_cursor(Some("eyJhdCI6ImJhZCIsImlkIjoibm90LWEtdXVpZCJ9")),
            Err(DomainError::InvalidCursor)
        );
    }
}
