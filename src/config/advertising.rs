use super::{
    AdvertisingConfig, ConfigError, Environment, EnvironmentSource, NativeFeedAdsConfig,
    validation::boolean,
};

const REWARDED_ANDROID: &str = "ADMOB_ANDROID_REWARDED_AD_UNIT";
const REWARDED_IOS: &str = "ADMOB_IOS_REWARDED_AD_UNIT";
const NATIVE_ANDROID: &str = "ADMOB_ANDROID_NATIVE_FEED_AD_UNIT";
const NATIVE_IOS: &str = "ADMOB_IOS_NATIVE_FEED_AD_UNIT";
const NATIVE_ENABLED: &str = "ADMOB_NATIVE_FEED_ENABLED";

pub(super) fn load(
    source: &EnvironmentSource,
    environment: Environment,
) -> Result<AdvertisingConfig, ConfigError> {
    let enabled = match source.or("ADVERTISING_PROVIDER", "disabled")?.as_str() {
        "disabled" => false,
        "admob" => true,
        _ => return Err(ConfigError::invalid("ADVERTISING_PROVIDER")),
    };
    let android_ad_unit = source.or(REWARDED_ANDROID, "")?;
    let ios_ad_unit = source.or(REWARDED_IOS, "")?;
    let reward_item = source.or("ADMOB_REWARD_ITEM", "continuation_credit")?;
    if enabled {
        validate_unit(&android_ad_unit, REWARDED_ANDROID, environment)?;
        validate_unit(&ios_ad_unit, REWARDED_IOS, environment)?;
        if reward_item.is_empty()
            || reward_item.len() > 64
            || !reward_item
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(ConfigError::invalid("ADMOB_REWARD_ITEM"));
        }
    }

    let native_feed = if boolean(
        source.value(NATIVE_ENABLED)?.as_deref(),
        false,
        NATIVE_ENABLED,
    )? {
        let native_unit = |name| -> Result<Option<String>, ConfigError> {
            let unit = source.or(name, "")?;
            if unit.is_empty() {
                return Ok(None);
            }
            validate_unit(&unit, name, environment)?;
            if unit == android_ad_unit || unit == ios_ad_unit {
                return Err(ConfigError::conflict(name));
            }
            Ok(Some(unit))
        };
        let android = native_unit(NATIVE_ANDROID)?;
        let ios = native_unit(NATIVE_IOS)?;
        match (&android, &ios) {
            (None, None) => return Err(ConfigError::invalid(NATIVE_ENABLED)),
            (Some(android), Some(ios)) if android == ios => {
                return Err(ConfigError::conflict(NATIVE_IOS));
            }
            _ => {}
        }
        Some(NativeFeedAdsConfig {
            android_ad_unit: android,
            ios_ad_unit: ios,
        })
    } else {
        None
    };
    Ok(AdvertisingConfig {
        enabled,
        android_ad_unit,
        ios_ad_unit,
        reward_item,
        native_feed,
    })
}

fn validate_unit(
    unit: &str,
    variable: &'static str,
    environment: Environment,
) -> Result<(), ConfigError> {
    let valid = unit
        .strip_prefix("ca-app-pub-")
        .and_then(|value| value.split_once('/'))
        .is_some_and(|(publisher, slot)| {
            publisher.len() == 16
                && publisher.bytes().all(|byte| byte.is_ascii_digit())
                && slot.len() == 10
                && slot.bytes().all(|byte| byte.is_ascii_digit())
                && (environment != Environment::Production || publisher != "3940256099942544")
        });
    valid
        .then_some(())
        .ok_or_else(|| ConfigError::invalid(variable))
}
