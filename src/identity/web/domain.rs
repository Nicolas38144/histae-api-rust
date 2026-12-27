use crate::infra::postgres::DatabaseError;
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

pub struct WebChallenge {
    pub id: Uuid,
    pub expires_at: OffsetDateTime,
}
#[derive(Serialize)]
pub struct WebIdentity {
    pub user_id: Uuid,
    pub onboarding_complete: bool,
}
#[derive(Serialize)]
pub struct ChallengeView {
    pub challenge_id: Uuid,
    #[serde(serialize_with = "crate::shared::datetime::serialize_timestamp")]
    pub expires_at: OffsetDateTime,
    pub message: &'static str,
}
#[derive(Debug)]
pub enum WebAccountError {
    InvalidRequest,
    Authentication,
    IdempotencyConflict,
    Internal,
    Database(DatabaseError),
}
impl From<DatabaseError> for WebAccountError {
    fn from(error: DatabaseError) -> Self {
        Self::Database(error)
    }
}
