pub mod account;
pub mod domain;
pub mod http;
pub mod otp;
pub mod pg;
pub mod phone_blocklist;
pub mod play_review;
pub mod refresh_recovery;
pub mod service;
pub mod sms_safety;
pub mod store;
pub mod sweego;
pub mod tokens;

use uuid::Uuid;

/// Authentication context supplied by the mobile extractor, never by the request body.
#[derive(Clone, Copy, Debug)]
pub struct MobileActor {
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub access_expires_at_seconds: u64,
}

impl service::AuthenticatedMobile {
    pub fn actor(&self) -> MobileActor {
        MobileActor {
            user_id: self.account.user_id,
            session_id: self.session_id,
            access_expires_at_seconds: self.access_expires_at_seconds,
        }
    }
}
