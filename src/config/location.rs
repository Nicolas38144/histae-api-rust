use std::time::Duration;

use super::{ConfigError, EnvironmentSource, validation::duration};

const FRESHNESS: &str = "LOCATION_FRESHNESS_TTL";
const DISCOVERY: &str = "DISCOVERY_LOCATION_TTL";
const RETENTION: &str = "DISCOVERY_LOCATION_RETENTION_TTL";
const MAX_RETENTION: Duration = Duration::from_secs(86_400);

#[derive(Clone, Copy, Debug)]
pub struct LocationPolicy {
    pub(crate) freshness: Duration,
    pub(crate) discovery: Duration,
    pub(crate) retention: Duration,
}

impl Default for LocationPolicy {
    fn default() -> Self {
        Self {
            freshness: Duration::from_secs(3_600),
            discovery: MAX_RETENTION,
            retention: MAX_RETENTION,
        }
    }
}

pub(super) fn load(source: &EnvironmentSource) -> Result<LocationPolicy, ConfigError> {
    let read = |name, default| {
        let value = source.value(name)?;
        let parsed = value
            .as_deref()
            .filter(|value| !value.is_empty())
            .map_or(Ok(default), |value| duration(value, name))?;
        if parsed.subsec_nanos() != 0 || parsed > MAX_RETENTION {
            return Err(ConfigError::invalid(name));
        }
        Ok(parsed)
    };
    let defaults = LocationPolicy::default();
    let freshness = read(FRESHNESS, defaults.freshness)?;
    let discovery = read(DISCOVERY, defaults.discovery)?;
    let retention = read(RETENTION, defaults.retention)?;
    if discovery > retention {
        return Err(ConfigError::conflict(DISCOVERY));
    }
    if freshness > discovery {
        return Err(ConfigError::conflict(FRESHNESS));
    }
    Ok(LocationPolicy {
        freshness,
        discovery,
        retention,
    })
}
