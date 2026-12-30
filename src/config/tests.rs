use super::validation::trust_proxy;
use super::*;

#[test]
fn postgres_main_pool_respects_smaller_requests_and_caps_legacy_values() {
    let load = |values: &[(&str, &str)]| database::load(&base(values), Environment::Test);
    assert_eq!(load(&[]).unwrap().max_connections, 12);
    for (raw, expected) in [
        ("", 12),
        ("1", 1),
        (" 8 ", 8),
        ("12", 12),
        ("13", 12),
        ("20", 12),
        ("30", 12),
        ("200", 12),
    ] {
        let config = load(&[("POSTGRES_POOL_MAX", raw)]).unwrap();
        assert_eq!(config.max_connections, expected, "{raw}");
    }
    for raw in ["0", "-1", "201", "invalid"] {
        assert!(load(&[("POSTGRES_POOL_MAX", raw)]).is_err(), "{raw}");
    }
}

#[test]
fn legal_production_configuration_only_requires_four_public_https_urls() {
    let urls = [
        ("TERMS_OF_SERVICE_URL", "https://example.org/terms"),
        ("PRIVACY_POLICY_URL", "https://example.org/privacy"),
        (
            "SENSITIVE_DATA_CONSENT_URL",
            "https://example.org/sensitive",
        ),
        ("LOCATION_CONSENT_URL", "https://example.org/location"),
    ];
    let validate =
        |values: &[(&str, &str)]| validation::legal_config(&base(values), Environment::Production);
    assert!(validate(&urls).is_ok());
    for i in 0..urls.len() {
        for invalid in ["", "http://example.org", "https://user:pass@example.org"] {
            let mut input = urls;
            input[i].1 = invalid;
            assert!(validate(&input).is_err());
        }
    }
}

#[test]
fn location_policy_uses_separate_bounded_durations() {
    let standard = AppConfig::from_source(&base(&[])).unwrap().location;
    assert_eq!(standard.freshness.as_secs(), 3600);
    assert_eq!(standard.discovery.as_secs(), 86400);
    assert_eq!(standard.retention.as_secs(), 86400);
    let custom = AppConfig::from_source(&base(&[
        ("LOCATION_FRESHNESS_TTL", "30m"),
        ("DISCOVERY_LOCATION_TTL", "12h"),
        ("DISCOVERY_LOCATION_RETENTION_TTL", "18h"),
    ]))
    .unwrap()
    .location;
    assert_eq!(custom.freshness.as_secs(), 1800);
    assert_eq!(custom.discovery.as_secs(), 43200);
    assert_eq!(custom.retention.as_secs(), 64800);
    for (name, value) in [
        ("LOCATION_FRESHNESS_TTL", "1ms"),
        ("LOCATION_FRESHNESS_TTL", "15h"),
        ("DISCOVERY_LOCATION_TTL", "30m"),
        ("DISCOVERY_LOCATION_RETENTION_TTL", "25h"),
        ("DISCOVERY_LOCATION_RETENTION_TTL", "12h"),
    ] {
        let result =
            AppConfig::from_source(&base(&[("DISCOVERY_LOCATION_TTL", "14h"), (name, value)]));
        assert!(result.is_err(), "{name}={value}");
    }
}

#[test]
fn environment_debug_never_exposes_keys_or_values() {
    let secret = uuid::Uuid::new_v4().to_string();
    let source = EnvironmentSource::from_pairs([("PRIVATE_TEST_KEY", secret.as_str())]);
    let debug = format!("{source:?}");
    assert!(debug.contains("entry_count: 1"));
    assert!(!debug.contains(&secret));
    assert!(!debug.contains("PRIVATE_TEST_KEY"));
}

fn base(overrides: &[(&str, &str)]) -> EnvironmentSource {
    let mut values = vec![
        ("ENV", "test"),
        ("JWT_SECRET", "jjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjj"),
        ("PHONE_ENCRYPTION_KEY", "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"),
        ("PHONE_HASH_KEY", "hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh"),
        ("POSTGRES_HOST", "localhost"),
        ("POSTGRES_USER", "postgres"),
        ("POSTGRES_PASSWORD", "test-password"),
        ("POSTGRES_DB", "histae-test"),
        ("RATE_LIMIT_STORE", "memory"),
        ("SMS_PROVIDER", "disabled"),
    ];
    values.extend_from_slice(overrides);
    EnvironmentSource::from_pairs(values)
}

#[test]
fn loads_compatible_defaults_without_exposing_secrets() {
    let config = AppConfig::from_source(&base(&[]))
        .unwrap_or_else(|error| panic!("unexpected safe config failure: {error}"));
    assert_eq!(config.port, 8080);
    assert!(config.play_review.is_none());
    assert!(!config.store_billing.apple_enabled);
    assert!(!config.store_billing.google_enabled);
    assert_eq!(config.web_account.origin, "http://localhost:3000");
    assert!(!config.web_account.secure_cookie);
    assert_eq!(
        config.object_storage.endpoint.as_str(),
        "http://storage.histae.localhost:8333/"
    );
    assert_eq!(config.admin_auth.origin, "http://localhost:5173");
    assert!(!config.admin_auth.secure_cookie);
    assert_eq!(config.admin_auth.cookie_name, "histae_admin_session");
    assert_eq!(
        format!("{:?}", config.jwt.secret),
        "SecretString([REDACTED])"
    );
    assert!(!format!("{config:?}").contains("jjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjj"));
}

#[test]
fn play_review_is_explicit_fails_closed_and_redacts_both_credentials() {
    let phone = "+33639981234";
    let code = "482951";
    let config = AppConfig::from_source(&base(&[
        ("GOOGLE_PLAY_REVIEW_ENABLED", "true"),
        ("GOOGLE_PLAY_REVIEW_PHONE_NUMBER", phone),
        ("GOOGLE_PLAY_REVIEW_OTP", code),
        ("GOOGLE_PLAY_REVIEW_EXPIRES_AT", "2030-04-01T12:00:00Z"),
    ]))
    .expect("valid review configuration");
    assert!(config.play_review.is_some());
    let debug = format!("{config:?}");
    assert!(!debug.contains(phone));
    assert!(!debug.contains(code));
    let review = config.play_review.as_ref().expect("configured");
    assert!(!debug.contains(review.cycle_hash.expose_secret()));
    let rotated = AppConfig::from_source(&base(&[
        ("GOOGLE_PLAY_REVIEW_ENABLED", "true"),
        ("GOOGLE_PLAY_REVIEW_PHONE_NUMBER", phone),
        ("GOOGLE_PLAY_REVIEW_OTP", "591682"),
        ("GOOGLE_PLAY_REVIEW_EXPIRES_AT", "2030-04-01T12:00:00Z"),
    ]))
    .expect("valid rotated credentials")
    .play_review
    .expect("configured");
    assert!(review.cycle_hash.expose_secret() != rotated.cycle_hash.expose_secret());
    for expiry in ["", "2030-04-01", "2030-04-01T12:00:00"] {
        let error = AppConfig::from_source(&base(&[
            ("GOOGLE_PLAY_REVIEW_ENABLED", "true"),
            ("GOOGLE_PLAY_REVIEW_PHONE_NUMBER", phone),
            ("GOOGLE_PLAY_REVIEW_OTP", code),
            ("GOOGLE_PLAY_REVIEW_EXPIRES_AT", expiry),
        ]))
        .expect_err("expiry with timezone required");
        assert_eq!(error.variable, "GOOGLE_PLAY_REVIEW_EXPIRES_AT");
    }
    for (phone, code, variable) in [
        ("+33612345678", code, "GOOGLE_PLAY_REVIEW_PHONE_NUMBER"),
        ("+3363998123", code, "GOOGLE_PLAY_REVIEW_PHONE_NUMBER"),
        ("+3363998123é", code, "GOOGLE_PLAY_REVIEW_PHONE_NUMBER"),
        (phone, "12345", "GOOGLE_PLAY_REVIEW_OTP"),
        (phone, "1234567", "GOOGLE_PLAY_REVIEW_OTP"),
        (phone, "12345a", "GOOGLE_PLAY_REVIEW_OTP"),
        ("", code, "GOOGLE_PLAY_REVIEW_PHONE_NUMBER"),
        (phone, "", "GOOGLE_PLAY_REVIEW_OTP"),
    ] {
        let error = AppConfig::from_source(&base(&[
            ("GOOGLE_PLAY_REVIEW_ENABLED", "true"),
            ("GOOGLE_PLAY_REVIEW_PHONE_NUMBER", phone),
            ("GOOGLE_PLAY_REVIEW_OTP", code),
        ]))
        .expect_err("invalid review credentials");
        assert_eq!(error.variable, variable);
        assert!(!error.to_string().contains(phone) || phone.is_empty());
    }
    assert!(
        AppConfig::from_source(&base(&[
            ("GOOGLE_PLAY_REVIEW_ENABLED", "false"),
            ("GOOGLE_PLAY_REVIEW_PHONE_NUMBER", phone),
            ("GOOGLE_PLAY_REVIEW_OTP", code),
        ]))
        .expect("disabled review")
        .play_review
        .is_none()
    );
}

#[test]
fn sms_budget_defaults_and_emergency_switch_are_bounded() {
    let config = AppConfig::from_source(&base(&[])).expect("defaults");
    assert_eq!(config.sms.safety.hourly_per_phone, 5);
    assert_eq!(config.sms.safety.daily_per_phone, 10);
    assert_eq!(config.sms.safety.hourly_global, 100);
    assert_eq!(config.sms.safety.daily_global, 500);
    assert_eq!(
        config.sms.resend_cooldown,
        std::time::Duration::from_secs(60)
    );
    assert!(!config.sms.safety.suspended);
    assert!(
        AppConfig::from_source(&base(&[("SMS_SENDING_SUSPENDED", "true")]))
            .expect("switch")
            .sms
            .safety
            .suspended
    );
    for (key, value) in [
        ("SMS_MAX_PER_PHONE_HOUR", "0"),
        ("SMS_MAX_PER_PHONE_DAY", "4"),
        ("SMS_MAX_GLOBAL_HOUR", "0"),
        ("SMS_MAX_GLOBAL_DAY", "99"),
        ("OTP_RESEND_COOLDOWN", "59s"),
        ("SMS_ALERT_SPIKE_5M", "0"),
        ("SMS_SENDING_SUSPENDED", "yes"),
    ] {
        assert_eq!(
            AppConfig::from_source(&base(&[(key, value)]))
                .expect_err("invalid policy")
                .variable,
            key
        );
    }
}

#[test]
fn resend_cooldown_cannot_outlive_the_code() {
    assert_eq!(
        AppConfig::from_source(&base(&[("OTP_TTL", "60s"), ("OTP_RESEND_COOLDOWN", "61s")]))
            .expect_err("cooldown longer than code lifetime")
            .variable,
        "OTP_RESEND_COOLDOWN"
    );
}

#[test]
fn https_admin_origins_use_host_secure_cookies_in_development_and_test() {
    for environment in ["development", "test"] {
        let config = AppConfig::from_source(&base(&[
            ("ENV", environment),
            ("ADMIN_WEBAUTHN_ORIGIN", "https://dashboard.histae.test"),
        ]))
        .expect("valid HTTPS admin configuration");
        assert!(config.admin_auth.secure_cookie);
        assert_eq!(config.admin_auth.cookie_name, "__Host-histae_admin_session");
        #[cfg(feature = "webauthn-probe")]
        {
            let cookie =
                crate::identity::admin::http::session_cookie("test-token", &config.admin_auth);
            assert!(cookie.contains("; Secure"));
            assert!(cookie.contains("; HttpOnly; SameSite=Strict"));
            assert!(cookie.contains("; Path=/;"));
            assert!(!cookie.contains("Domain="));
            let expired = crate::identity::admin::http::expired_session_cookie(&config.admin_auth);
            assert!(expired.starts_with("__Host-histae_admin_session="));
            assert!(expired.contains("Max-Age=0"));
            assert!(expired.ends_with("; Secure"));
        }
    }
}

#[test]
fn rejects_invalid_and_conflicting_secrets_without_echoing_values() {
    let source = base(&[("PHONE_HASH_KEY", "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")]);
    let error = AppConfig::from_source(&source).expect_err("same key material must fail");
    assert_eq!(error.kind, ConfigErrorKind::Conflict);
    assert!(!error.to_string().contains("eeee"));
    let short = AppConfig::from_source(&base(&[("JWT_SECRET", "private-short-secret")]))
        .expect_err("short jwt secret must fail");
    assert_eq!(short.variable, "JWT_SECRET");
    assert!(!short.to_string().contains("private-short-secret"));
}

#[test]
fn accepts_hex_phone_keys_and_bounded_previous_jwt_keys() {
    let config = AppConfig::from_source(&base(&[
        (
            "PHONE_ENCRYPTION_KEY",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ),
        (
            "JWT_PREVIOUS_KEYS",
            "{\"old\":\"old-signing-secret-that-is-at-least-32-bytes\"}",
        ),
    ]))
    .unwrap_or_else(|error| panic!("unexpected safe config failure: {error}"));
    assert_eq!(config.jwt.verification_keys.len(), 2);
}

#[test]
fn applies_production_transport_and_provider_constraints() {
    let error = AppConfig::from_source(&base(&[("ENV", "production")]))
        .expect_err("incomplete production config must fail");
    assert!(matches!(
        error.kind,
        ConfigErrorKind::Invalid | ConfigErrorKind::Missing
    ));
    assert_eq!(
        trust_proxy("true", Environment::Production),
        Err(ConfigError::invalid("TRUST_PROXY"))
    );
}

#[test]
fn validates_bounds_and_url_origins() {
    assert_eq!(
        AppConfig::from_source(&base(&[("PORT", "0")]))
            .expect_err("zero port")
            .variable,
        "PORT"
    );
    assert_eq!(
        AppConfig::from_source(&base(&[(
            "CORS_ORIGINS",
            "http://localhost:5173,http://localhost:5173"
        )]))
        .expect_err("duplicate origin")
        .variable,
        "CORS_ORIGINS"
    );
    assert_eq!(
        AppConfig::from_source(&base(&[("DATA_EXPORT_MAX_CONCURRENCY", "17")]))
            .expect_err("unbounded concurrency")
            .variable,
        "DATA_EXPORT_MAX_CONCURRENCY"
    );
}

#[test]
fn accepts_the_complete_production_provider_configuration() {
    let mut settings = vec![
        ("ENV", "production"),
        ("PHONE_HASH_KEY", "0123456789abcdef0123456789abcdef"),
        ("PHONE_ENCRYPTION_KEY", "fedcba9876543210fedcba9876543210"),
        ("JWT_SECRET", "test-signing-key-with-at-least-32-bytes"),
        (
            "DISCOVERY_CURSOR_KEY",
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
        ),
        ("MOBILE_OTP_REQUIRE_CHALLENGE", "false"),
        ("POSTGRES_SSLMODE", "require"),
        ("RATE_LIMIT_STORE", "valkey"),
        ("VALKEY_ADDR", "redis.internal:6380"),
        ("VALKEY_TLS", "true"),
        ("VALKEY_PASSWORD", "valkey-password"),
        ("VALKEY_DB", "5"),
        ("VALKEY_CONNECT_TIMEOUT", "3s"),
        ("VALKEY_COMMAND_TIMEOUT", "700ms"),
        ("OBJECT_STORAGE_ENDPOINT", "https://storage.histae.test"),
        ("OBJECT_STORAGE_ACCESS_KEY", "object-access"),
        ("OBJECT_STORAGE_SECRET_KEY", "object-secret"),
        ("SMS_PROVIDER", "sweego"),
        ("SWEEGO_API_KEY", "sweego-key"),
        ("SWEEGO_SMS_SENDER_ID", "Histae"),
        ("TERMS_OF_SERVICE_URL", "https://histae.test/terms"),
        ("PRIVACY_POLICY_URL", "https://histae.test/privacy"),
        (
            "SENSITIVE_DATA_CONSENT_URL",
            "https://histae.test/sensitive",
        ),
        ("LOCATION_CONSENT_URL", "https://histae.test/location"),
        ("ADMIN_WEBAUTHN_ORIGIN", "https://admin.histae.test"),
        ("ADMIN_WEBAUTHN_RP_ID", "admin.histae.test"),
    ];
    let check = |values: &[(&str, &str)]| AppConfig::from_source(&base(values));
    assert_eq!(
        check(&settings).unwrap_err(),
        ConfigError::missing("DATA_EXPORT_SPOOL_DIR")
    );
    settings.push(("DATA_EXPORT_SPOOL_DIR", "/var/lib/histae-exports"));
    assert_eq!(
        check(&settings).unwrap_err(),
        ConfigError::missing("PHOTO_CODEC_SOCKET")
    );
    settings.push(("PHOTO_CODEC_SOCKET", "relative.sock"));
    assert_eq!(
        check(&settings).unwrap_err(),
        ConfigError::invalid("PHOTO_CODEC_SOCKET")
    );
    settings.push(("PHOTO_CODEC_SOCKET", "/run/histae/codec.sock"));
    let config = check(&settings)
        .unwrap_or_else(|error| panic!("unexpected safe production failure: {error}"));
    assert_eq!(config.environment, Environment::Production);
    assert!(config.mobile_otp_require_challenge);
    assert!(config.postgres.tls);
    assert_eq!(config.sms.provider, SmsProvider::Sweego);
    assert_eq!(config.rate_limit.store, RateLimitStore::Valkey);
    assert_eq!(config.redis.address, "redis.internal:6380");
    assert!(config.redis.tls);
    assert_eq!(config.redis.db, 5);
    assert_eq!(config.redis.connect_timeout.as_secs(), 3);
    assert_eq!(config.redis.command_timeout.as_millis(), 700);
    assert_eq!(config.admin_auth.cookie_name, "__Host-histae_admin_session");
}

#[test]
fn rejects_the_obsolete_redis_rate_limit_store() {
    let error = AppConfig::from_source(&base(&[("RATE_LIMIT_STORE", "redis")]))
        .expect_err("the Valkey store uses its new configuration value");
    assert_eq!(error.variable, "RATE_LIMIT_STORE");
}

#[test]
fn enforces_provider_credentials_and_metrics_secret_independence() {
    let fcm = AppConfig::from_source(&base(&[("PUSH_PROVIDER", "fcm")]))
        .expect_err("FCM without a complete service account must fail");
    assert_eq!(fcm.variable, "FIREBASE_SERVICE_ACCOUNT");

    let metrics = AppConfig::from_source(&base(&[
        ("METRICS_ENABLED", "true"),
        ("METRICS_TOKEN", "jjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjj"),
    ]))
    .expect_err("metrics token must be independent");
    assert_eq!(metrics.kind, ConfigErrorKind::Conflict);

    let shared = "valkey-and-metrics-shared-secret";
    let metrics = AppConfig::from_source(&base(&[
        ("METRICS_ENABLED", "true"),
        ("METRICS_TOKEN", shared),
        ("VALKEY_PASSWORD", shared),
    ]))
    .expect_err("metrics token must be independent of the Valkey password");
    assert_eq!(metrics.kind, ConfigErrorKind::Conflict);
}

#[test]
fn accepts_explicit_proxy_networks_and_cors_origins() {
    let config = AppConfig::from_source(&base(&[
        ("TRUST_PROXY", "127.0.0.1,10.0.0.0/8,2001:db8::/32"),
        (
            "CORS_ORIGINS",
            "https://admin.histae.test,http://localhost:5173",
        ),
    ]))
    .unwrap_or_else(|error| panic!("unexpected safe network configuration failure: {error}"));
    assert!(matches!(config.trust_proxy, TrustProxy::Networks(ref entries) if entries.len() == 3));
    assert_eq!(config.cors_origins.len(), 2);
}

#[test]
fn advertising_defaults_to_disabled_and_requires_well_formed_ad_units() {
    assert!(
        !AppConfig::from_source(&base(&[]))
            .unwrap()
            .advertising
            .enabled
    );
    assert!(AppConfig::from_source(&base(&[("ADVERTISING_PROVIDER", "admob")])).is_err());
    let config = AppConfig::from_source(&base(&[
        ("ADVERTISING_PROVIDER", "admob"),
        (
            "ADMOB_ANDROID_REWARDED_AD_UNIT",
            "ca-app-pub-3940256099942544/5224354917",
        ),
        (
            "ADMOB_IOS_REWARDED_AD_UNIT",
            "ca-app-pub-3940256099942544/1712485313",
        ),
    ]))
    .unwrap();
    assert!(config.advertising.enabled);
    assert_eq!(config.advertising.reward_item, "continuation_credit");
    assert!(config.advertising.native_feed.is_none());
}

#[test]
fn native_feed_ads_use_the_same_provider_as_rewarded_ads() {
    let android_unit = "ca-app-pub-1234567890123456/2247696110";
    let rewarded_android = "ca-app-pub-1234567890123456/5224354917";
    let rewarded_ios = "ca-app-pub-1234567890123456/1712485313";
    let disabled = AppConfig::from_source(&base(&[
        ("ADVERTISING_PROVIDER", "disabled"),
        ("ADMOB_ANDROID_NATIVE_FEED_AD_UNIT", android_unit),
    ]))
    .expect("disabled provider with a native unit");
    assert!(!disabled.advertising.enabled);
    assert!(disabled.advertising.native_feed.is_none());

    let config = AppConfig::from_source(&base(&[
        ("ADVERTISING_PROVIDER", "admob"),
        ("ADMOB_ANDROID_REWARDED_AD_UNIT", rewarded_android),
        ("ADMOB_IOS_REWARDED_AD_UNIT", rewarded_ios),
        ("ADMOB_ANDROID_NATIVE_FEED_AD_UNIT", android_unit),
    ]))
    .expect("valid Android native unit");
    let native_feed = config.advertising.native_feed.expect("enabled placement");

    assert!(config.advertising.enabled);
    assert_eq!(native_feed.android_ad_unit.as_deref(), Some(android_unit));
    assert_eq!(native_feed.ios_ad_unit, None);
    let same_unit = AppConfig::from_source(&base(&[
        ("ADVERTISING_PROVIDER", "admob"),
        ("ADMOB_ANDROID_REWARDED_AD_UNIT", rewarded_android),
        ("ADMOB_IOS_REWARDED_AD_UNIT", rewarded_ios),
        ("ADMOB_ANDROID_NATIVE_FEED_AD_UNIT", rewarded_android),
    ]))
    .expect_err("native and rewarded placements require distinct units");
    assert_eq!(same_unit.variable, "ADMOB_ANDROID_NATIVE_FEED_AD_UNIT");
    assert_eq!(same_unit.kind, ConfigErrorKind::Conflict);

    let production_error = super::advertising::load(
        &base(&[
            ("ADVERTISING_PROVIDER", "admob"),
            ("ADMOB_ANDROID_REWARDED_AD_UNIT", rewarded_android),
            ("ADMOB_IOS_REWARDED_AD_UNIT", rewarded_ios),
            (
                "ADMOB_IOS_NATIVE_FEED_AD_UNIT",
                "ca-app-pub-3940256099942544/2247696110",
            ),
        ]),
        Environment::Production,
    )
    .expect_err("production refuses Google test units");
    assert_eq!(production_error.variable, "ADMOB_IOS_NATIVE_FEED_AD_UNIT");
    assert_eq!(production_error.kind, ConfigErrorKind::Invalid);
}

#[test]
fn translated_legal_urls_are_validated_and_report_the_actual_document_language() {
    use crate::{localization::Language, profiles::domain::ConsentType};
    let config = AppConfig::from_source(&base(&[(
        "TERMS_OF_SERVICE_URL_EN",
        "https://legal.example.org/en/terms",
    )]))
    .expect("configuration");
    assert_eq!(
        config.legal_translations.resolve(
            ConsentType::TermsOfServiceAcceptance,
            "https://legal.example.org/fr/terms",
            Language::En
        ),
        ("https://legal.example.org/en/terms".into(), Language::En)
    );
    assert_eq!(
        config
            .legal_translations
            .resolve(
                ConsentType::TermsOfServiceAcceptance,
                "https://legal.example.org/fr/terms",
                Language::It
            )
            .1,
        Language::Fr
    );
    for url in [
        "http://legal.example.org/en/terms",
        "https://user:password@legal.example.org/en/terms",
        "file:///tmp/terms",
    ] {
        let error = AppConfig::from_source(&base(&[("TERMS_OF_SERVICE_URL_EN", url)]))
            .expect_err("unsafe URL");
        assert_eq!(error.variable, "TERMS_OF_SERVICE_URL_EN");
        assert!(!error.to_string().contains(url));
    }
}

#[test]
fn rejects_unbounded_proxy_trust_and_invalid_database_settings() {
    for value in ["0.0.0.0/0", "::/0", "127.0.0.1,", "not-an-ip"] {
        assert!(trust_proxy(value, Environment::Production).is_err());
    }
    for (name, value) in [
        ("POSTGRES_SSLMODE", "requre"),
        ("POSTGRES_STATEMENT_TIMEOUT", "2147483648ms"),
        ("POSTGRES_IDLE_TRANSACTION_TIMEOUT", "0ms"),
    ] {
        assert_eq!(
            AppConfig::from_source(&base(&[(name, value)]))
                .unwrap_err()
                .variable,
            name
        );
    }
}

#[test]
fn cursor_keys_must_be_independent_and_production_requires_one() {
    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const NAME: &str = "DISCOVERY_CURSOR_KEY";
    let config = AppConfig::from_source(&base(&[(NAME, KEY)])).unwrap();
    assert_eq!(config.discovery_cursor_key.expose_secret(), KEY);
    assert!(!format!("{config:?}").contains(KEY));
    assert_eq!(
        discovery::cursor_key(
            &base(&[]),
            Environment::Production,
            &config.jwt,
            &[1; 32],
            &[2; 32]
        )
        .unwrap_err(),
        ConfigError::missing(NAME)
    );
    for overrides in [
        vec![(NAME, "bad")],
        vec![(
            NAME,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )],
        vec![(NAME, KEY), ("DISCOVERY_CURSOR_KEY_FILE", "/unreadable")],
        vec![(NAME, KEY), ("JWT_SECRET", KEY)],
        vec![(NAME, KEY), ("PHONE_HASH_KEY", KEY)],
        vec![(NAME, KEY), ("PHONE_ENCRYPTION_KEY", KEY)],
    ] {
        assert_eq!(
            AppConfig::from_source(&base(&overrides))
                .unwrap_err()
                .variable,
            NAME
        );
    }
    let path = std::env::temp_dir().join(format!("histae-key-{}", uuid::Uuid::new_v4()));
    let file = base(&[("DISCOVERY_CURSOR_KEY_FILE", path.to_str().unwrap())]);
    assert!(AppConfig::from_source(&file).is_err());
    std::fs::write(&path, format!("{KEY}\n")).unwrap();
    assert_eq!(
        AppConfig::from_source(&file)
            .unwrap()
            .discovery_cursor_key
            .expose_secret(),
        KEY
    );
    std::fs::write(&path, format!("{KEY}\nmore")).unwrap();
    assert!(AppConfig::from_source(&file).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn rejects_obvious_production_key_placeholders_including_encoded_bytes() {
    for value in [
        "00".repeat(32),
        "ab".repeat(16),
        "REPLACE_WITH_STRONG_SECRET_BEFORE_DEPLOYMENT".to_owned(),
    ] {
        assert_eq!(
            validation::validate_production_key(&value, "JWT_SECRET"),
            Err(ConfigError::invalid("JWT_SECRET"))
        );
    }
}
