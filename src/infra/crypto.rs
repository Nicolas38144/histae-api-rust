use std::fmt;

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::config::SecretString;

const AES_KEY_BYTES: usize = 32;
const GCM_NONCE_BYTES: usize = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CryptoError {
    InvalidKey,
    RandomUnavailable,
    EncryptionFailed,
}

impl CryptoError {
    pub fn safe_code(self) -> &'static str {
        match self {
            Self::InvalidKey => "crypto_invalid_key",
            Self::RandomUnavailable => "crypto_random_unavailable",
            Self::EncryptionFailed => "crypto_encryption_failed",
        }
    }
}

impl fmt::Display for CryptoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.safe_code())
    }
}

impl std::error::Error for CryptoError {}

pub fn parse_phone_key(value: &SecretString) -> Result<[u8; AES_KEY_BYTES], CryptoError> {
    parse_phone_key_bytes(value.expose_secret())
}

pub fn encrypt_phone(phone: &str, key: &SecretString) -> Result<Vec<u8>, CryptoError> {
    let mut nonce = [0_u8; GCM_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| CryptoError::RandomUnavailable)?;
    encrypt_phone_with_nonce(phone, key, nonce)
}

pub fn encrypt_phone_with_nonce(
    phone: &str,
    key: &SecretString,
    nonce: [u8; GCM_NONCE_BYTES],
) -> Result<Vec<u8>, CryptoError> {
    let key = parse_phone_key(key)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| CryptoError::InvalidKey)?;
    let ciphertext = cipher
        .encrypt((&nonce).into(), phone.as_bytes())
        .map_err(|_| CryptoError::EncryptionFailed)?;
    let mut output = nonce.to_vec();
    output
        .try_reserve_exact(ciphertext.len())
        .map_err(|_| CryptoError::EncryptionFailed)?;
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

pub fn hmac_sha256(value: &str, key: &SecretString) -> Result<String, CryptoError> {
    let key = parse_phone_key(key)?;
    let mut hmac =
        <Hmac<Sha256> as Mac>::new_from_slice(&key).map_err(|_| CryptoError::InvalidKey)?;
    hmac.update(value.as_bytes());
    Ok(hex_lower(&hmac.finalize().into_bytes()))
}

pub(crate) fn decrypt_phone(value: &[u8], key: &SecretString) -> Result<String, CryptoError> {
    let (nonce, ciphertext) = value
        .split_first_chunk::<GCM_NONCE_BYTES>()
        .ok_or(CryptoError::EncryptionFailed)?;
    let cipher =
        Aes256Gcm::new_from_slice(&parse_phone_key(key)?).map_err(|_| CryptoError::InvalidKey)?;
    let plaintext = cipher
        .decrypt(nonce.into(), ciphertext)
        .map_err(|_| CryptoError::EncryptionFailed)?;
    String::from_utf8(plaintext).map_err(|_| CryptoError::EncryptionFailed)
}

pub fn sha256_hex(value: &[u8]) -> String {
    use sha2::Digest as _;
    hex_lower(&Sha256::digest(value))
}

/// Purpose-bound encryption for provider references; ciphertexts cannot be
/// substituted for phone ciphertexts even though the key is shared.
pub fn seal_secret(
    value: &str,
    key: &SecretString,
    purpose: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let mut nonce = [0_u8; GCM_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| CryptoError::RandomUnavailable)?;
    let key = parse_phone_key(key)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| CryptoError::InvalidKey)?;
    let encrypted = cipher
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: value.as_bytes(),
                aad: purpose,
            },
        )
        .map_err(|_| CryptoError::EncryptionFailed)?;
    Ok([nonce.as_slice(), encrypted.as_slice()].concat())
}

pub fn open_secret(
    value: &[u8],
    key: &SecretString,
    purpose: &[u8],
) -> Result<String, CryptoError> {
    if value.len() < GCM_NONCE_BYTES + 16 {
        return Err(CryptoError::EncryptionFailed);
    }
    let key = parse_phone_key(key)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| CryptoError::InvalidKey)?;
    let (nonce, ciphertext) = value
        .split_first_chunk::<GCM_NONCE_BYTES>()
        .ok_or(CryptoError::EncryptionFailed)?;
    let bytes = cipher
        .decrypt(
            nonce.into(),
            Payload {
                msg: ciphertext,
                aad: purpose,
            },
        )
        .map_err(|_| CryptoError::EncryptionFailed)?;
    String::from_utf8(bytes).map_err(|_| CryptoError::EncryptionFailed)
}

fn parse_phone_key_bytes(value: &str) -> Result<[u8; AES_KEY_BYTES], CryptoError> {
    if value.len() == AES_KEY_BYTES * 2 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return crate::shared::validation::decode_hex_key(value).ok_or(CryptoError::InvalidKey);
    }
    value
        .as_bytes()
        .try_into()
        .map_err(|_| CryptoError::InvalidKey)
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    // All production inputs are SHA-256 digests. Formatting u8 into String
    // cannot fail and the fixed capacity avoids a second allocation.
    let mut output = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector_key() -> SecretString {
        SecretString::new("0123456789abcdef0123456789abcdef".to_owned())
    }

    #[test]
    fn matches_the_node_aes_gcm_and_hmac_vectors() {
        let encrypted = encrypt_phone_with_nonce(
            "+33612345678",
            &vector_key(),
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        )
        .expect("valid vector");
        assert_eq!(
            hex_lower(&encrypted),
            "000102030405060708090a0b06d6884ae82ae1989dea4686e0811700184cb36989c103eb58b6a3b5"
        );
        assert_eq!(
            hmac_sha256("+33612345678", &vector_key()).as_deref(),
            Ok("08a3ca6b31cfb0ff0370784f7851bd0cd87000c5f0b92c408fc7657bf8b00cc7")
        );
    }

    #[test]
    fn preserves_raw_and_hex_phone_key_rules() {
        assert_eq!(
            parse_phone_key(&SecretString::new("a".repeat(32))),
            Ok([b'a'; 32])
        );
        assert_eq!(
            parse_phone_key(&SecretString::new("ab".repeat(32))),
            Ok([0xab; 32])
        );
        assert_eq!(
            parse_phone_key(&SecretString::new("short".to_owned())),
            Err(CryptoError::InvalidKey)
        );
    }
}
