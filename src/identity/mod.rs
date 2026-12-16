#[cfg(feature = "webauthn-probe")]
pub mod admin;
pub mod admin_role;
pub mod mobile;
pub(crate) mod pg_guards;
pub mod web;

/// Only routes shared with the website accept a web session.
#[derive(Clone)]
pub enum AccountActor {
    Mobile(mobile::MobileActor),
    Web {
        user_id: uuid::Uuid,
        token_hash: String,
    },
}
impl AccountActor {
    pub fn user_id(&self) -> uuid::Uuid {
        match self {
            Self::Mobile(actor) => actor.user_id,
            Self::Web { user_id, .. } => *user_id,
        }
    }
}
