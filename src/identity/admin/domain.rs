use crate::shared::cursor;
use std::fmt;

use chrono::{DateTime, SecondsFormat, Utc};
use uuid::Uuid;

pub use crate::identity::admin_role::AdminRole;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChallengePurpose {
    BootstrapRegistration,
    AdditionalRegistration,
    Authentication,
}

impl ChallengePurpose {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BootstrapRegistration => "bootstrap_registration",
            Self::AdditionalRegistration => "additional_registration",
            Self::Authentication => "authentication",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BootstrapRow {
    pub id: Uuid,
    pub user_id: Uuid,
}

#[derive(Clone, Debug)]
pub struct ChallengeRow {
    pub created_at: DateTime<Utc>,
    pub initiating_session_id: Option<Uuid>,
    pub ceremony_state: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct CredentialRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub role: AdminRole,
    pub credential_id: String,
    pub public_key: Vec<u8>,
    pub counter: u32,
    pub device_type: String,
    pub backed_up: bool,
    pub transports: Vec<String>,
    pub aaguid: Option<Uuid>,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
pub struct ActiveSessionRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub credential_id: Uuid,
    pub role: AdminRole,
    pub authenticated_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct NewCredential {
    pub credential_id: String,
    pub public_key: Vec<u8>,
    pub counter: u32,
    pub device_type: String,
    pub backed_up: bool,
    pub transports: Vec<String>,
    pub aaguid: Option<Uuid>,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct NewSession {
    pub challenge_created_at: DateTime<Utc>,
    pub token_hash: [u8; 32],
    pub idle_expires_at: DateTime<Utc>,
    pub absolute_expires_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialRevocation {
    Revoked,
    NotFound,
    LastCredential,
}

#[derive(Clone, Debug)]
pub struct SessionSummaryRow {
    pub id: Uuid,
    pub credential_id: Uuid,
    pub credential_name: String,
    pub authenticated_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct AuthEventRow {
    pub id: Uuid,
    pub event_type: String,
    pub credential_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventCursor {
    pub at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdminDomainError {
    InvalidCursor,
}

impl fmt::Display for AdminDomainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidCursor => "invalid_cursor",
        })
    }
}

impl std::error::Error for AdminDomainError {}

pub fn decode_cursor(value: Option<&str>) -> Result<Option<EventCursor>, AdminDomainError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let cursor = cursor::decode_strict(value).ok_or(AdminDomainError::InvalidCursor)?;
    Ok(Some(EventCursor {
        at: cursor.at,
        id: cursor.id,
    }))
}

pub fn encode_cursor(cursor: &EventCursor) -> Result<String, AdminDomainError> {
    cursor::encode(&wire_timestamp(cursor.at), cursor.id)
        .map_err(|_| AdminDomainError::InvalidCursor)
}

pub fn wire_timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}
