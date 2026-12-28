use std::io::Read;

use super::{ConfigError, Environment, EnvironmentSource, JwtConfig, SecretString};
use crate::shared::validation::phone_key;

const KEY: &str = "DISCOVERY_CURSOR_KEY";
const FILE: &str = "DISCOVERY_CURSOR_KEY_FILE";

pub(super) fn cursor_key(
    source: &EnvironmentSource,
    environment: Environment,
    jwt: &JwtConfig,
    encryption: &[u8; 32],
    hash: &[u8; 32],
) -> Result<SecretString, ConfigError> {
    let direct = source.value(KEY)?.filter(|s| !s.is_empty());
    let path = source.value(FILE)?.filter(|s| !s.is_empty());
    let raw = match (direct, path) {
        (Some(_), Some(_)) => return Err(ConfigError::conflict(KEY)),
        (Some(value), None) => value,
        (None, Some(path)) => {
            let mut value = String::new();
            std::fs::File::open(path)
                .and_then(|file| file.take(67).read_to_string(&mut value))
                .map_err(|_| ConfigError::invalid(FILE))?;
            if value.len() > 66 {
                return Err(ConfigError::invalid(FILE));
            }
            value.trim_end_matches(['\r', '\n']).to_owned()
        }
        (None, None) if environment == Environment::Production => {
            return Err(ConfigError::missing(KEY));
        }
        (None, None) => {
            // Local, single-process development only. No fallback to a signing secret.
            let mut entropy = [0; 32];
            getrandom::fill(&mut entropy).map_err(|_| ConfigError::invalid(KEY))?;
            crate::infra::crypto::sha256_hex(&entropy)
        }
    };
    let bytes = phone_key(&raw)
        .filter(|_| raw.len() == 64)
        .ok_or_else(|| ConfigError::invalid(KEY))?;
    if bytes == *encryption
        || bytes == *hash
        || jwt
            .verification_keys
            .values()
            .any(|key| phone_key(key.expose_secret()) == Some(bytes))
    {
        return Err(ConfigError::conflict(KEY));
    }
    // Reject obvious repeated placeholders. Actual entropy requires a CSPRNG.
    if bytes
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        < 12
    {
        return Err(ConfigError::invalid(KEY));
    }
    Ok(SecretString::new(raw.to_ascii_lowercase()))
}
