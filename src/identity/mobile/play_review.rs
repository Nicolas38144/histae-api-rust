//! Reusable, opt-in credentials for the dedicated mobile store review account.
use crate::shared::clock::Clock;
use std::sync::Arc;
use subtle::ConstantTimeEq as _;
use time::OffsetDateTime;
use uuid::Uuid;

use super::otp::{OtpError, OtpService};
use crate::{
    config::{PlayReviewConfig, SecretString},
    infra::crypto::{encrypt_phone, hmac_sha256},
};

#[derive(Clone)]
pub struct NewReviewAccount {
    pub user_id: Uuid,
    pub challenge_id: Option<Uuid>,
    pub phone_hash: String,
    pub encrypted_phone: Vec<u8>,
    pub expires_at: OffsetDateTime,
    pub cycle_hash: SecretString,
}

impl std::fmt::Debug for NewReviewAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewReviewAccount").finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub(super) struct PlayReviewAccess {
    config: PlayReviewConfig,
    hash_key: SecretString,
    encryption_key: SecretString,
    clock: Arc<dyn Clock>,
}

impl PlayReviewAccess {
    pub(super) fn new(
        config: PlayReviewConfig,
        hash_key: SecretString,
        encryption_key: SecretString,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            config,
            hash_key,
            encryption_key,
            clock,
        }
    }

    pub(super) fn matches_phone(&self, input: &str) -> bool {
        OtpService::canonical_phone(input).is_ok_and(|phone| {
            bool::from(
                phone
                    .as_bytes()
                    .ct_eq(self.config.phone_number.expose_secret().as_bytes()),
            )
        })
    }

    pub(super) fn authorize(
        &self,
        phone: &str,
        code: &str,
        challenge_id: Option<Uuid>,
    ) -> Result<NewReviewAccount, OtpError> {
        if !self.matches_phone(phone) || self.config.expires_at <= self.clock.now() {
            return Err(OtpError::InvalidOtp);
        }
        if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(OtpError::InvalidOtpRequest);
        }
        if !bool::from(
            code.as_bytes()
                .ct_eq(self.config.otp.expose_secret().as_bytes()),
        ) {
            return Err(OtpError::InvalidOtp);
        }
        let phone = self.config.phone_number.expose_secret();
        Ok(NewReviewAccount {
            challenge_id,
            user_id: crate::shared::id::v4().map_err(|_| OtpError::Internal)?,
            phone_hash: hmac_sha256(phone, &self.hash_key).map_err(|_| OtpError::Internal)?,
            encrypted_phone: encrypt_phone(phone, &self.encryption_key)
                .map_err(|_| OtpError::Internal)?,
            expires_at: self.config.expires_at,
            cycle_hash: self.config.cycle_hash.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::clock::FixedClock;

    #[test]
    fn review_ends_at_the_exact_clock_deadline() {
        let phone = "+33639981234";
        let code = "482951";
        let expiry = OffsetDateTime::UNIX_EPOCH;
        let access = |now| {
            PlayReviewAccess::new(
                PlayReviewConfig {
                    phone_number: SecretString::new(phone.to_owned()),
                    otp: SecretString::new(code.to_owned()),
                    expires_at: expiry,
                    cycle_hash: SecretString::new("cycle".to_owned()),
                },
                SecretString::new("h".repeat(32)),
                SecretString::new("e".repeat(32)),
                Arc::new(FixedClock(now)),
            )
        };
        let before = access(expiry - time::SignedDuration::SECOND);
        assert!(before.authorize(phone, code, None).is_ok());
        assert!(matches!(
            before.authorize("+33639981235", code, None),
            Err(OtpError::InvalidOtp)
        ));
        assert!(matches!(
            access(expiry).authorize(phone, code, None),
            Err(OtpError::InvalidOtp)
        ));
    }
}
