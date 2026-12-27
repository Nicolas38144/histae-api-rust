use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BlockedUser {
    pub user_id: Uuid,
    pub firstname: Option<String>,
    pub photo: Option<String>,
    pub blocked_at: String,
}

#[derive(Clone, Copy, Debug)]
pub struct BlockPage {
    pub limit: u16,
    pub before: Option<(OffsetDateTime, Uuid)>,
}

#[derive(Clone, Debug)]
pub struct BlockedUserRow {
    pub user_id: Uuid,
    pub firstname: Option<String>,
    pub blocked_at: OffsetDateTime,
}

impl From<BlockedUserRow> for BlockedUser {
    fn from(row: BlockedUserRow) -> Self {
        Self {
            user_id: row.user_id,
            firstname: row.firstname,
            photo: None,
            blocked_at: crate::shared::datetime::wire_millis(row.blocked_at),
        }
    }
}
