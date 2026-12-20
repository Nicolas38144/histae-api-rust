use histae_api_rust::profiles::store::{ConsentSnapshot, PublishedEdition};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use chrono::{DateTime, NaiveDate, TimeZone as _, Utc};
use histae_api_rust::config::{
    Environment, JwtConfig, LegalConfig, LimitPolicy, SecretString, TrustProxy,
};
use histae_api_rust::http::health::{DependencyProbe, ProbeFuture, Readiness};
use histae_api_rust::http::rate_limit::RateLimiter;
use histae_api_rust::http::router::{HttpState, build_router};
use histae_api_rust::identity::mobile::MobileActor;
use histae_api_rust::identity::mobile::domain::{
    AccountRole, ActiveAccount, MobileSessionIdentity, MobileSessionRow, RotationOutcome,
    SessionCursor,
};
use histae_api_rust::identity::mobile::http::MobileAuthState;
use histae_api_rust::identity::mobile::service::{MobileAuthService, TokenPair};
use histae_api_rust::identity::mobile::store::{MobileSessionStore, SessionStoreFuture};
use histae_api_rust::identity::mobile::tokens::{NewRefreshToken, TokenService};
use histae_api_rust::infra::postgres::DatabaseError;
use histae_api_rust::profiles::domain::{
    ConsentRecord, ConsentType, ModerationReason, ModerationStatus, Preferences, PreferencesInput,
    PresenceInput, ProfileInput, ProfilePatch, ProfileRecord, Sex, VersionedConsentChange,
    WriteOutcome,
};
use histae_api_rust::profiles::http::{ProfileHttpState, routes};
use histae_api_rust::profiles::service::{
    ProfilePhotoUrlFuture, ProfilePhotoUrlProvider, ProfileService,
};
use histae_api_rust::profiles::store::{ProfileStore, ProfileStoreFuture};
use histae_api_rust::shared::clock::Clock;
use serde_json::{Value, json};
use tower::ServiceExt as _;
use url::Url;
use uuid::Uuid;

fn user_id() -> Uuid {
    static ID: OnceLock<Uuid> = OnceLock::new();
    *ID.get_or_init(Uuid::new_v4)
}

fn session_id() -> Uuid {
    static ID: OnceLock<Uuid> = OnceLock::new();
    *ID.get_or_init(Uuid::new_v4)
}

#[derive(Clone)]
struct Probe;

impl DependencyProbe for Probe {
    fn check(&self) -> ProbeFuture<'_> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Clone)]
struct AuthStore {
    account: Arc<Mutex<Option<ActiveAccount>>>,
}

impl MobileSessionStore for AuthStore {
    fn create(
        &self,
        user_id: Uuid,
        _token: NewRefreshToken,
    ) -> SessionStoreFuture<'_, Option<MobileSessionIdentity>> {
        Box::pin(async move {
            Ok(Some(MobileSessionIdentity {
                review_expires_at: None,
                user_id,
                session_id: session_id(),
            }))
        })
    }

    fn rotate(
        &self,
        _jti: Uuid,
        _hash: String,
        _next: NewRefreshToken,
    ) -> SessionStoreFuture<'_, RotationOutcome> {
        Box::pin(async { Ok(RotationOutcome::Invalid) })
    }

    fn logout(
        &self,
        _user_id: Uuid,
        _session_id: Uuid,
        _jti: Uuid,
        _hash: String,
        _device_id: Option<Uuid>,
    ) -> SessionStoreFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    fn list(
        &self,
        _user_id: Uuid,
        _limit: u32,
        _cursor: Option<SessionCursor>,
    ) -> SessionStoreFuture<'_, Vec<MobileSessionRow>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn revoke(
        &self,
        _user_id: Uuid,
        _current_session_id: Uuid,
        _target_id: Option<Uuid>,
    ) -> SessionStoreFuture<'_, Option<u64>> {
        Box::pin(async { Ok(Some(0)) })
    }

    fn active_account(
        &self,
        _user_id: Uuid,
        _session_id: Uuid,
    ) -> SessionStoreFuture<'_, Option<ActiveAccount>> {
        Box::pin(async move {
            self.account
                .lock()
                .map(|account| account.clone())
                .map_err(|_| DatabaseError::QueryFailed)
        })
    }
}

#[derive(Clone)]
struct FakeProfileStore {
    state: Arc<Mutex<ProfileState>>,
}

#[derive(Clone)]
struct ProfileState {
    unpublished: bool,
    published_terms: Option<String>,
    profile: Option<ProfileRecord>,
    preferences: Option<Preferences>,
    consents: Vec<ConsentRecord>,
    write_outcome: WriteOutcome,
    record_consents: bool,
    database_error: Option<DatabaseError>,
    last_profile: Option<ProfileInput>,
    last_preferences: Option<PreferencesInput>,
    last_presence: Option<PresenceInput>,
    last_consent_changes: Vec<VersionedConsentChange>,
}

impl FakeProfileStore {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(ProfileState {
                unpublished: false,
                published_terms: None,
                profile: None,
                preferences: None,
                consents: Vec::new(),
                write_outcome: WriteOutcome::Updated,
                record_consents: true,
                database_error: None,
                last_profile: None,
                last_preferences: None,
                last_presence: None,
                last_consent_changes: Vec::new(),
            })),
        }
    }

    fn result<T>(state: &ProfileState, value: T) -> Result<T, DatabaseError> {
        state.database_error.map_or(Ok(value), Err)
    }
}

impl ProfileState {
    fn editions(&self) -> Vec<PublishedEdition> {
        if self.unpublished {
            return vec![];
        }
        use chrono::NaiveDate;
        let translations = self
            .published_terms
            .as_ref()
            .filter(|v| v.starts_with("ed-"))
            .map(|v| {
                let fixture: Value =
                    serde_json::from_str(include_str!("contract/shared-profiles.json"))
                        .expect("fixture");
                let edition = &fixture["admin_catalog"]["documents"][0]["editions"][0];
                assert_eq!(edition["version"], v.as_str());
                serde_json::from_value(edition["translations"].clone()).expect("translations")
            })
            .unwrap_or_default();
        vec![
            PublishedEdition {
                translations,
                kind: ConsentType::TermsOfServiceAcceptance,
                version: self
                    .published_terms
                    .clone()
                    .unwrap_or_else(|| "terms-v1".into()),
                date: if self.published_terms.is_none() {
                    NaiveDate::from_ymd_opt(2026, 10, 26)
                } else {
                    None
                },
            },
            PublishedEdition {
                translations: vec![],
                kind: ConsentType::PrivacyNoticeAcknowledgement,
                version: "privacy-v1".into(),
                date: NaiveDate::from_ymd_opt(2026, 9, 30),
            },
            PublishedEdition {
                translations: vec![],
                kind: ConsentType::SensitiveDataConsent,
                version: "sensitive-v1".into(),
                date: None,
            },
            PublishedEdition {
                translations: vec![],
                kind: ConsentType::LocationConsent,
                version: "location-v1".into(),
                date: NaiveDate::from_ymd_opt(2024, 2, 29),
            },
        ]
    }
}

impl ProfileStore for FakeProfileStore {
    fn publications(&self) -> ProfileStoreFuture<'_, Vec<PublishedEdition>> {
        Box::pin(async move {
            let state = self.state.lock().expect("state");
            Ok(state.editions())
        })
    }

    fn find_profile(&self, _user_id: Uuid) -> ProfileStoreFuture<'_, Option<ProfileRecord>> {
        Box::pin(async move {
            let state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            Self::result(&state, state.profile.clone())
        })
    }

    fn patch_profile(
        &self,
        _actor: MobileActor,
        _patch: ProfilePatch,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        Box::pin(async move {
            let state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            Self::result(&state, state.write_outcome)
        })
    }

    fn upsert_profile(
        &self,
        _actor: MobileActor,
        input: ProfileInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        Box::pin(async move {
            let mut state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            state.last_profile = Some(input);
            Self::result(&state, state.write_outcome)
        })
    }

    fn find_preferences(&self, _user_id: Uuid) -> ProfileStoreFuture<'_, Option<Preferences>> {
        Box::pin(async move {
            let state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            Self::result(&state, state.preferences.clone())
        })
    }

    fn upsert_preferences(
        &self,
        _actor: MobileActor,
        input: PreferencesInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        Box::pin(async move {
            let mut state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            state.last_preferences = Some(input);
            Self::result(&state, state.write_outcome)
        })
    }

    fn upsert_presence(
        &self,
        _actor: MobileActor,
        input: PresenceInput,
    ) -> ProfileStoreFuture<'_, WriteOutcome> {
        Box::pin(async move {
            let mut state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            state.last_presence = Some(input);
            Self::result(&state, state.write_outcome)
        })
    }

    fn consent_snapshot(&self, _user_id: Uuid) -> ProfileStoreFuture<'_, ConsentSnapshot> {
        Box::pin(async move {
            let state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            Self::result(
                &state,
                ConsentSnapshot {
                    records: state.consents.clone(),
                    editions: state.editions(),
                },
            )
        })
    }

    fn record_consents(
        &self,
        _actor: histae_api_rust::identity::AccountActor,
        changes: Vec<VersionedConsentChange>,
        _ip_address: String,
        _user_agent: String,
    ) -> ProfileStoreFuture<'_, bool> {
        Box::pin(async move {
            let mut state = self.state.lock().map_err(|_| DatabaseError::QueryFailed)?;
            state.last_consent_changes = changes;
            Self::result(&state, state.record_consents)
        })
    }
}

#[derive(Clone)]
struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

#[derive(Clone)]
struct PhotoUrls;

impl ProfilePhotoUrlProvider for PhotoUrls {
    fn url_for_key(&self, object_key: Option<String>) -> ProfilePhotoUrlFuture<'_> {
        Box::pin(async move {
            Ok(object_key.map(|key| format!("https://storage.example.test/{key}?signed=true")))
        })
    }
}

fn legal() -> LegalConfig {
    LegalConfig {
        terms_url: Url::parse("https://histae.test/legal/terms").expect("terms URL"),
        privacy_url: Url::parse("https://histae.test/legal/privacy").expect("privacy URL"),
        sensitive_data_consent_url: Url::parse("https://histae.test/legal/sensitive-data")
            .expect("sensitive URL"),
        location_consent_url: Url::parse("https://histae.test/legal/location")
            .expect("location URL"),
    }
}

fn jwt_config() -> JwtConfig {
    let secret = SecretString::new("jwt-signing-secret-0123456789abcdef".to_owned());
    JwtConfig {
        secret: secret.clone(),
        active_kid: "primary".to_owned(),
        verification_keys: BTreeMap::from([("primary".to_owned(), secret)]),
        access_ttl: Duration::from_secs(900),
        refresh_ttl: Duration::from_secs(3_600),
    }
}

fn app(store: FakeProfileStore, onboarded: bool) -> (axum::Router, TokenPair) {
    localized_app(
        store,
        onboarded,
        None,
        histae_api_rust::localization::Language::Fr,
    )
}

fn localized_app(
    store: FakeProfileStore,
    onboarded: bool,
    localization: Option<histae_api_rust::localization::LocalizationService>,
    preferred_language: histae_api_rust::localization::Language,
) -> (axum::Router, TokenPair) {
    let account = ActiveAccount {
        preferred_language,
        user_id: user_id(),
        role: AccountRole::User,
        is_banned: false,
        onboarding_complete: onboarded,
    };
    let auth_store = AuthStore {
        account: Arc::new(Mutex::new(Some(account))),
    };
    let tokens = TokenService::new(jwt_config());
    let auth_service = MobileAuthService::new(tokens.clone(), Arc::new(auth_store));
    let limiter = RateLimiter::memory(&SecretString::new(
        "hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh".to_owned(),
    ));
    let auth_state = MobileAuthState::new(
        auth_service,
        limiter.clone(),
        LimitPolicy {
            max: 30,
            window: Duration::from_secs(900),
        },
    );
    let service = ProfileService::new(
        Arc::new(store),
        legal(),
        Arc::new(FixedClock(
            Utc.with_ymd_and_hms(2026, 9, 21, 12, 0, 0)
                .single()
                .expect("clock"),
        )),
        Arc::new(PhotoUrls),
    );
    let readiness = Readiness::new(Arc::new(Probe), Arc::new(Probe), Arc::new(Probe));
    let http_state = HttpState::new(
        readiness,
        Environment::Test,
        &TrustProxy::Disabled,
        &[],
        limiter,
        LimitPolicy {
            max: 100,
            window: Duration::from_secs(60),
        },
    )
    .expect("HTTP state");
    let http_state = if let Some(service) = localization {
        http_state.with_localization(service)
    } else {
        http_state
    };
    let pair = TokenPair {
        access_token: tokens
            .access_token(user_id(), session_id())
            .expect("access token"),
        refresh_token: String::new(),
    };
    (
        build_router(
            routes(ProfileHttpState::new(service), auth_state),
            http_state,
        ),
        pair,
    )
}

fn request(method: &str, uri: &str, token: Option<&str>, body: &str) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder.body(Body::from(body.to_owned())).expect("request")
}

async fn json_body(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    serde_json::from_slice(&bytes).expect("JSON response")
}

#[tokio::test]
async fn archived_catalog_serves_the_shared_immutable_translation() {
    let fixture: Value =
        serde_json::from_str(include_str!("contract/shared-profiles.json")).unwrap();
    let expected = &fixture["admin_catalog"]["documents"][0];
    let version = expected["required_document_version"].as_str().unwrap();
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").published_terms = Some(version.into());
    let (api, _) = app(store, false);
    let response = api
        .oneshot(
            Request::builder()
                .uri("/api/legal/documents")
                .header(header::ACCEPT_LANGUAGE, "it")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let documents = json_body(response).await;
    let terms = &documents["documents"][0];
    let translation = &expected["editions"][0]["translations"][3];
    assert_eq!(terms["required_document_version"], version);
    assert_eq!(terms["document_language"], "it");
    assert_eq!(terms["document_url"], translation["url"]);
    assert_eq!(terms["document_sha256"], translation["sha256"]);
}

#[tokio::test]
async fn legal_documents_are_public_localized_metadata_without_account_reads() {
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").database_error = Some(DatabaseError::QueryFailed);
    let (app, _) = app(store.clone(), false);
    for (requested, language) in [
        (None, "fr"),
        (Some("fr"), "fr"),
        (Some("en"), "en"),
        (Some("es"), "es"),
        (Some("it"), "it"),
        (Some("de, it-IT;q=0.8, en;q=0.5"), "it"),
        (Some("de"), "fr"),
    ] {
        let mut request = Request::builder().uri("/api/legal/documents");
        if let Some(language) = requested {
            request = request.header(header::ACCEPT_LANGUAGE, language);
        }
        let response = app
            .clone()
            .oneshot(
                request
                    .header(header::AUTHORIZATION, "Bearer invalid-token")
                    .body(Body::empty())
                    .expect("public request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::CONTENT_LANGUAGE], language);
        let body = json_body(response).await;
        let documents = body["documents"].as_array().expect("documents");
        assert_eq!(documents.len(), 4);
        for document in documents {
            assert_eq!(document.as_object().expect("document").len(), 5);
            let expected_date = match document["consent_type"].as_str().expect("consent type") {
                "terms_of_service_acceptance" => json!("2026-10-26"),
                "privacy_notice_acknowledgement" => json!("2026-09-30"),
                "location_consent" => json!("2024-02-29"),
                "sensitive_data_consent" => Value::Null,
                other => panic!("unexpected consent type: {other}"),
            };
            assert_eq!(document["document_date"], expected_date);
            assert!(document["consent_type"].is_string());
            assert!(document["required_document_version"].is_string());
            assert!(
                document["document_url"]
                    .as_str()
                    .expect("URL")
                    .starts_with("https://histae.test/")
            );
            // Non-Histae hosts keep the configured French document fallback.
            assert_eq!(document["document_language"], "fr");
            assert!(document.get("granted").is_none());
        }
    }
    assert!(
        store
            .state
            .lock()
            .expect("state")
            .last_consent_changes
            .is_empty()
    );
}

#[tokio::test]
async fn missing_catalog_does_not_expose_placeholders_or_record_grants() {
    let store = FakeProfileStore::new();
    let (app, tokens) = app(store.clone(), false);
    store.state.lock().unwrap().unpublished = true;
    for (method, path, body) in [
        ("GET", "/api/legal/documents", ""),
        ("GET", "/api/users/me/consents", ""),
        (
            "PUT",
            "/api/users/me/consents",
            r#"{"consents":[{"consent_type":"terms_of_service_acceptance","granted":true}]}"#,
        ),
    ] {
        let response = app
            .clone()
            .oneshot(request(method, path, Some(&tokens.access_token), body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            json_body(response).await["error"]["code"],
            "legal_documents_unavailable"
        );
    }
    assert!(store.state.lock().unwrap().last_consent_changes.is_empty());
    let response=app.clone().oneshot(request("PUT","/api/users/me/consents",Some(&tokens.access_token),r#"{"consents":[{"consent_type":"location_consent","granted":false},{"consent_type":"sensitive_data_consent","granted":true}]}"#)).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(store.state.lock().unwrap().last_consent_changes.is_empty());
    let response = app
        .oneshot(request(
            "PUT",
            "/api/users/me/consents",
            Some(&tokens.access_token),
            r#"{"consents":[{"consent_type":"location_consent","granted":false}]}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let state = store.state.lock().unwrap();
    assert_eq!(state.last_consent_changes.len(), 1);
    assert!(state.last_consent_changes[0].document_version.is_none());
}

#[tokio::test]
async fn published_version_updates_both_catalogs_and_rejects_stale_acceptance() {
    let store = FakeProfileStore::new();
    let (app, tokens) = app(store.clone(), false);
    store.state.lock().expect("state").published_terms = Some("terms-v2".into());
    for (path, field) in [
        ("/api/legal/documents", "documents"),
        ("/api/users/me/consents", "consents"),
    ] {
        let response = app
            .clone()
            .oneshot(request("GET", path, Some(&tokens.access_token), ""))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        assert_eq!(body[field][0]["required_document_version"], "terms-v2");
        assert_eq!(body[field][0]["document_language"], "fr");
        assert!(body[field][0].get("review_reference").is_none());
        assert_eq!(body[field][0].get("document_date"), Some(&Value::Null));
    }
    let response = app
        .oneshot(request(
            "PUT",
            "/api/users/me/consents",
            Some(&tokens.access_token),
            r#"{"consents":[{"consent_type":"terms_of_service_acceptance","granted":true,
                "document_version":"terms-v1","document_language":"fr"}]}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(
        store
            .state
            .lock()
            .expect("state")
            .last_consent_changes
            .is_empty()
    );
}

#[tokio::test]
async fn public_documents_match_the_authenticated_consent_requirements() {
    let (app, tokens) = app(FakeProfileStore::new(), false);
    for language in ["fr", "en", "es", "it"] {
        let public = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/legal/documents")
                    .header(header::ACCEPT_LANGUAGE, language)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(public.status(), StatusCode::OK);
        let mut authenticated = request(
            "GET",
            "/api/users/me/consents",
            Some(&tokens.access_token),
            "",
        );
        authenticated
            .headers_mut()
            .insert(header::ACCEPT_LANGUAGE, language.parse().expect("language"));
        let authenticated = app.clone().oneshot(authenticated).await.expect("response");
        assert_eq!(authenticated.status(), StatusCode::OK);
        let public = json_body(public).await;
        let authenticated = json_body(authenticated).await;
        let documents = public["documents"].as_array().expect("documents");
        let consents = authenticated["consents"].as_array().expect("consents");
        assert_eq!(documents.len(), consents.len());
        for (document, consent) in documents.iter().zip(consents) {
            for field in [
                "consent_type",
                "required_document_version",
                "document_url",
                "document_language",
                "document_date",
            ] {
                assert_eq!(document[field], consent[field], "{language}: {field}");
            }
        }
    }
}

#[tokio::test]
async fn document_dates_describe_current_requirements_without_rewriting_old_consent() {
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").consents = vec![ConsentRecord {
        document_confirmed: false,
        consent_type: ConsentType::TermsOfServiceAcceptance,
        granted: true,
        document_version: "terms-v0".to_owned(),
        document_language: histae_api_rust::localization::Language::Fr,
        granted_at: Utc
            .with_ymd_and_hms(2025, 2, 28, 12, 0, 0)
            .single()
            .expect("date"),
    }];
    let (app, tokens) = app(store.clone(), false);
    let response = app
        .oneshot(request(
            "GET",
            "/api/users/me/consents",
            Some(&tokens.access_token),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    let terms = &body["consents"][0];
    assert_eq!(terms["document_version"], "terms-v0");
    assert_eq!(terms["required_document_version"], "terms-v1");
    assert_eq!(terms["document_date"], "2026-10-26");
    assert_eq!(terms["updated_at"], "2025-02-28T12:00:00.000Z");
    assert_eq!(body["onboarding_complete"], false);
    assert_eq!(
        body["required_actions"],
        json!([
            "terms_of_service_acceptance",
            "privacy_notice_acknowledgement"
        ])
    );
    let state = store.state.lock().expect("state");
    assert!(state.last_consent_changes.is_empty());
    assert_eq!(state.consents[0].document_version, "terms-v0");
}

#[tokio::test]
async fn consents_are_available_during_onboarding_and_keep_the_public_shape() {
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").consents = vec![ConsentRecord {
        document_confirmed: false,
        document_language: histae_api_rust::localization::Language::Fr,
        consent_type: ConsentType::TermsOfServiceAcceptance,
        granted: true,
        document_version: "terms-v1".to_owned(),
        granted_at: Utc
            .with_ymd_and_hms(2030, 1, 1, 0, 0, 0)
            .single()
            .expect("date"),
    }];
    let (app, tokens) = app(store, false);
    let response = app
        .oneshot(request(
            "GET",
            "/api/users/me/consents",
            Some(&tokens.access_token),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({
            "consents": [
                {
                    "consent_type": "terms_of_service_acceptance",
                    "granted": true,
                    "document_version": "terms-v1",
                    "accepted_document_language": "fr",
                    "document_language": "fr",
                    "required_document_version": "terms-v1",
                    "document_url": "https://histae.test/legal/terms",
                    "document_date": "2026-10-26",
                    "updated_at": "2030-01-01T00:00:00.000Z"
                },
                {
                    "consent_type": "privacy_notice_acknowledgement",
                    "granted": false,
                    "document_language": "fr",
                    "required_document_version": "privacy-v1",
                    "document_url": "https://histae.test/legal/privacy",
                    "document_date": "2026-09-30"
                },
                {
                    "consent_type": "sensitive_data_consent",
                    "granted": false,
                    "document_language": "fr",
                    "required_document_version": "sensitive-v1",
                    "document_url": "https://histae.test/legal/sensitive-data",
                    "document_date": null
                },
                {
                    "consent_type": "location_consent",
                    "granted": false,
                    "document_language": "fr",
                    "required_document_version": "location-v1",
                    "document_url": "https://histae.test/legal/location",
                    "document_date": "2024-02-29"
                }
            ],
            "onboarding_complete": false,
            "required_actions": ["privacy_notice_acknowledgement"]
        })
    );
}

#[tokio::test]
async fn authentication_and_onboarding_precede_profile_body_validation() {
    let store = FakeProfileStore::new();
    let (incomplete, tokens) = app(store.clone(), false);
    let missing = incomplete
        .clone()
        .oneshot(request("GET", "/api/users/me", None, ""))
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    let incomplete_response = incomplete
        .oneshot(request(
            "PATCH",
            "/api/users/me/profile",
            Some(&tokens.access_token),
            r#"{"unknown":true}"#,
        ))
        .await
        .expect("response");
    assert_eq!(incomplete_response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(incomplete_response).await["error"]["code"],
        "onboarding_incomplete"
    );
}

#[tokio::test]
async fn profile_projection_preserves_identity_when_updating_biography() {
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").profile = Some(ProfileRecord {
        sex_locked: true,
        user_id: user_id(),
        firstname: "Alice".to_owned(),
        birthdate: NaiveDate::from_ymd_opt(1995, 4, 12).expect("date"),
        sex: Some(Sex::Female),
        bio: Some("Contacte-moi".to_owned()),
        photo_object_key: Some(format!(
            "profile-photos/{}/{}.webp",
            user_id(),
            Uuid::new_v4()
        )),
        profile_answers: vec![json!({ "position": 1, "answer": "Une réponse" })],
        bio_moderation_status: Some(ModerationStatus::Pending),
        bio_moderation_reasons: vec![ModerationReason::PersonalContact],
        photo_moderation_status: Some(ModerationStatus::Approved),
        photo_moderation_reasons: Vec::new(),
    });
    let (app, tokens) = app(store.clone(), true);
    let profile = app
        .clone()
        .oneshot(request(
            "GET",
            "/api/users/me",
            Some(&tokens.access_token),
            "",
        ))
        .await
        .expect("response");
    let payload = json_body(profile).await;
    assert_eq!(payload["firstname"], "Alice");
    assert_eq!(payload["birthdate"], "1995-04-12");
    assert_eq!(payload["bio"], "Contacte-moi");
    assert_eq!(payload["moderation"]["bio"]["status"], "pending");
    assert_eq!(
        payload["moderation"]["bio"]["reasons"][0],
        "personal_contact"
    );
    assert!(
        payload["photo"]
            .as_str()
            .is_some_and(|url| url.contains("signed=true"))
    );

    let updated = app
        .oneshot(request(
            "PATCH",
            "/api/users/me/profile",
            Some(&tokens.access_token),
            r#"{"firstname":"  Alice  ","birthdate":"1995-04-12","sex":"female"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(
        json_body(updated).await,
        json!({ "message": "profile updated" })
    );
    let state = store.state.lock().expect("state");
    let saved = state.last_profile.as_ref().expect("profile write");
    assert_eq!(saved.firstname, "Alice");
    assert_eq!(saved.sex, Some(Sex::Female));
    assert_eq!(saved.bio, None);
}

#[tokio::test]
async fn narrow_profile_writes_reject_missing_and_extra_fields() {
    let (app, tokens) = app(FakeProfileStore::new(), true);
    for (field, body, expected) in [
        ("bio", r#"{"bio":null}"#, StatusCode::OK),
        ("bio", r#"{"bio":"hello"}"#, StatusCode::OK),
        ("bio", r#"{}"#, StatusCode::BAD_REQUEST),
        (
            "bio",
            r#"{"bio":"hello","sex":"female"}"#,
            StatusCode::BAD_REQUEST,
        ),
        ("sex", r#"{"sex":"female"}"#, StatusCode::OK),
        ("sex", r#"{"sex":null}"#, StatusCode::BAD_REQUEST),
        (
            "sex",
            r#"{"sex":"female","bio":"hello"}"#,
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let response = app
            .clone()
            .oneshot(request(
                "PATCH",
                &format!("/api/users/me/profile/{field}"),
                Some(&tokens.access_token),
                body,
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), expected);
    }
}

#[tokio::test]
async fn biography_limits_match_flutter_unicode_and_utf8_budgets() {
    let (app, tokens) = app(FakeProfileStore::new(), true);
    for (bio, expected) in [
        ("é".repeat(1_000), StatusCode::OK),
        ("a".repeat(1_001), StatusCode::BAD_REQUEST),
        ("🦀".repeat(501), StatusCode::BAD_REQUEST),
    ] {
        let response = app
            .clone()
            .oneshot(request(
                "PATCH",
                "/api/users/me/profile",
                Some(&tokens.access_token),
                &json!({ "firstname": "Alice", "birthdate": "1995-04-12", "bio": bio }).to_string(),
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), expected);
    }
}

#[tokio::test]
async fn validation_keeps_dto_and_business_error_codes_distinct() {
    let store = FakeProfileStore::new();
    let (app, tokens) = app(store, true);
    let cases = [
        (
            r#"{"firstname":"Alice","birthdate":"1995-04-12","role":"admin"}"#,
            "invalid_profile_payload",
        ),
        (
            r#"{"firstname":"Alice","birthdate":"2000-02-30"}"#,
            "invalid_profile",
        ),
        (
            r#"{"firstname":"Alice","birthdate":"2010-01-01"}"#,
            "invalid_profile",
        ),
    ];
    for (body, code) in cases {
        let response = app
            .clone()
            .oneshot(request(
                "PATCH",
                "/api/users/me/profile",
                Some(&tokens.access_token),
                body,
            ))
            .await
            .expect("response");
        assert_eq!(json_body(response).await["error"]["code"], code);
    }

    let invalid_preferences = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/api/users/me/preferences",
            Some(&tokens.access_token),
            r#"{"min_age":25.5,"max_age":40,"max_distance_km":30,"looking_for":"both"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(invalid_preferences).await["error"]["code"],
        "invalid_preferences"
    );
    let invalid_presence = app
        .oneshot(request(
            "PATCH",
            "/api/users/me/presence",
            Some(&tokens.access_token),
            r#"{"latitude":91,"longitude":2}"#,
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(invalid_presence).await["error"]["code"],
        "invalid_presence"
    );
}

#[tokio::test]
async fn existing_profile_identity_conflicts_are_explicit() {
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").write_outcome = WriteOutcome::IdentityLocked;
    let (app, tokens) = app(store, true);
    let response = app
        .oneshot(request(
            "PATCH",
            "/api/users/me/profile",
            Some(&tokens.access_token),
            r#"{"firstname":"Other","birthdate":"1995-04-12","sex":"male","bio":"Updated bio"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(response).await["error"]["code"],
        "profile_identity_locked"
    );
}

#[tokio::test]
async fn missing_resources_consent_failures_and_late_write_errors_are_stable() {
    let store = FakeProfileStore::new();
    let (app, tokens) = app(store.clone(), true);
    let profile = app
        .clone()
        .oneshot(request(
            "GET",
            "/api/users/me",
            Some(&tokens.access_token),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(profile).await["error"]["code"],
        "profile_not_found"
    );
    let preferences = app
        .clone()
        .oneshot(request(
            "GET",
            "/api/users/me/preferences",
            Some(&tokens.access_token),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(preferences).await["error"]["code"],
        "preferences_not_found"
    );

    store.state.lock().expect("state").write_outcome = WriteOutcome::RequiredConsentMissing;
    let consent = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/api/users/me/presence",
            Some(&tokens.access_token),
            r#"{"latitude":48,"longitude":2}"#,
        ))
        .await
        .expect("response");
    assert_eq!(consent.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(consent).await["error"]["code"],
        "required_consent_missing"
    );

    store.state.lock().expect("state").write_outcome = WriteOutcome::PresenceUpdateLimited;
    let limited = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/api/users/me/presence",
            Some(&tokens.access_token),
            r#"{"latitude":48.856613,"longitude":2.352222}"#,
        ))
        .await
        .expect("response");
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers()["retry-after"], "300");
    assert_eq!(
        json_body(limited).await["error"]["code"],
        "presence_update_limited"
    );
    let stored = store
        .state
        .lock()
        .expect("state")
        .last_presence
        .expect("presence");
    assert_ne!((stored.latitude, stored.longitude), (48.856613, 2.352222));

    {
        let mut state = store.state.lock().expect("state");
        state.write_outcome = WriteOutcome::Updated;
        state.database_error = Some(DatabaseError::AccountUnavailable);
    }
    let unavailable = app
        .oneshot(request(
            "PATCH",
            "/api/users/me/presence",
            Some(&tokens.access_token),
            r#"{"latitude":48,"longitude":2}"#,
        ))
        .await
        .expect("response");
    assert_eq!(unavailable.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(unavailable).await,
        json!({ "error": { "code": "account_unavailable", "message": "An account is no longer available." } })
    );
}

#[tokio::test]
async fn consent_payload_rules_and_version_assignment_are_preserved() {
    let store = FakeProfileStore::new();
    let (app, tokens) = app(store.clone(), false);
    for body in [
        r#"{"consents":[]}"#,
        r#"{"consents":[{"consent_type":"advertising","granted":true}]}"#,
        r#"{"consents":[{"consent_type":"terms_of_service_acceptance","granted":false}]}"#,
        r#"{"consents":[{"consent_type":"location_consent","granted":true},{"consent_type":"location_consent","granted":false}]}"#,
    ] {
        let response = app
            .clone()
            .oneshot(request(
                "PUT",
                "/api/users/me/consents",
                Some(&tokens.access_token),
                body,
            ))
            .await
            .expect("response");
        assert_eq!(
            json_body(response).await["error"]["code"],
            "invalid_consent_payload"
        );
    }
    for body in [
        r#"{"consents":[{"consent_type":"location_consent","granted":true,"document_version":"location-v1","document_language":"fr"},{"consent_type":"sensitive_data_consent","granted":true,"document_version":"stale","document_language":"fr"}]}"#,
        r#"{"consents":[{"consent_type":"location_consent","granted":true,"document_version":"location-v1","document_language":"it"}]}"#,
    ] {
        let response = app
            .clone()
            .oneshot(request(
                "PUT",
                "/api/users/me/consents",
                Some(&tokens.access_token),
                body,
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(
            store
                .state
                .lock()
                .expect("state")
                .last_consent_changes
                .is_empty()
        );
    }
    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            "/api/users/me/consents",
            Some(&tokens.access_token),
            r#"{"consents":[
                {"consent_type":"location_consent","granted":true,"document_version":"location-v1","document_language":"fr"},
                {"consent_type":"sensitive_data_consent","granted":false}
            ]}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    {
        let state = store.state.lock().expect("state");
        let changes = &state.last_consent_changes;
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().any(|c| c.granted && c.document_confirmed));
        assert!(changes.iter().any(|c| !c.granted && !c.document_confirmed));
    }
    let accepted = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/users/me/consents")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", tokens.access_token),
                )
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::USER_AGENT, "Histae/1.0")
                .body(Body::from(
                    r#"{"consents":[{"consent_type":"sensitive_data_consent","granted":true}]}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(accepted.status(), StatusCode::OK);
    let state = store.state.lock().expect("state");
    assert_eq!(state.last_consent_changes.len(), 1);
    assert!(!state.last_consent_changes[0].document_confirmed);
    assert_eq!(
        state.last_consent_changes[0].document_version.as_deref(),
        Some("sensitive-v1")
    );
}

struct CatalogFixture(histae_api_rust::localization::catalog::CatalogSnapshot);
impl histae_api_rust::localization::store::LocalizationStore for CatalogFixture {
    fn language(
        &self,
        _id: Uuid,
    ) -> histae_api_rust::localization::store::LocalizationFuture<
        '_,
        histae_api_rust::localization::Language,
    > {
        panic!("reuse the authenticated projection")
    }
    fn set_language(
        &self,
        _actor: histae_api_rust::identity::mobile::MobileActor,
        _language: histae_api_rust::localization::Language,
    ) -> histae_api_rust::localization::store::LocalizationFuture<
        '_,
        histae_api_rust::localization::Language,
    > {
        panic!("a read must not change the preference")
    }
    fn catalog(
        &self,
    ) -> histae_api_rust::localization::store::LocalizationFuture<
        '_,
        histae_api_rust::localization::catalog::CatalogSnapshot,
    > {
        Box::pin(async { Ok(self.0.clone()) })
    }
}

#[tokio::test]
async fn language_negotiation_keeps_user_content_ids_and_session_guards_intact() {
    use histae_api_rust::localization::{
        Language, LocalizationService,
        catalog::{CatalogSnapshot, Entry},
    };
    let question = Uuid::new_v4();
    let store = FakeProfileStore::new();
    store.state.lock().expect("state").profile = Some(ProfileRecord {
        sex_locked: true,
        user_id: user_id(),
        firstname: "Alice".into(),
        birthdate: NaiveDate::from_ymd_opt(1995, 4, 12).expect("date"),
        sex: None,
        bio: Some("Mon texte personnel".into()),
        photo_object_key: None,
        profile_answers: vec![
            json!({"question_id":question,"question":"Question française ?","answer":"Une réponse personnelle"}),
        ],
        bio_moderation_status: None,
        bio_moderation_reasons: vec![],
        photo_moderation_status: None,
        photo_moderation_reasons: vec![],
    });
    let mut catalog = CatalogSnapshot::default();
    catalog.questions.insert(
        question,
        Entry {
            base: "Question française ?".into(),
            names: [
                (Language::Fr, "Question française ?".into()),
                (Language::En, "English question?".into()),
                (Language::It, "Domanda italiana?".into()),
            ]
            .into(),
            descriptions: Default::default(),
        },
    );
    let (app, tokens) = localized_app(
        store,
        true,
        Some(LocalizationService::new(Arc::new(CatalogFixture(catalog)))),
        Language::It,
    );
    for (header_value, expected, language) in [
        (None, "Domanda italiana?", "it"),
        (Some("en-US,en;q=0.8"), "English question?", "en"),
        (Some("de"), "Question française ?", "fr"),
        (Some("es"), "Question française ?", "es"),
    ] {
        let mut input = request("GET", "/api/users/me", Some(&tokens.access_token), "");
        if let Some(value) = header_value {
            input
                .headers_mut()
                .insert(header::ACCEPT_LANGUAGE, value.parse().expect("header"));
        }
        let response = app.clone().oneshot(input).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LANGUAGE], language);
        assert!(
            response
                .headers()
                .get_all(header::VARY)
                .iter()
                .any(|value| value.to_str().expect("header").contains("Accept-Language"))
        );
        let body = json_body(response).await;
        assert_eq!(body["profile_answers"][0]["question"], expected);
        assert_eq!(
            body["profile_answers"][0]["question_id"],
            question.to_string()
        );
        assert_eq!(
            body["profile_answers"][0]["answer"],
            "Une réponse personnelle"
        );
        assert_eq!(body["bio"], "Mon texte personnel");
    }
    let response = app
        .oneshot(request("GET", "/api/users/me", None, ""))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn late_publication_conflicts_and_revoked_sessions_keep_mobile_errors() {
    for (error, status, code) in [
        (
            DatabaseError::LegalDocumentConflict,
            StatusCode::CONFLICT,
            "legal_document_version_conflict",
        ),
        (
            DatabaseError::SessionRevoked,
            StatusCode::UNAUTHORIZED,
            "authentication_required",
        ),
    ] {
        let store = FakeProfileStore::new();
        let (app, tokens) = app(store.clone(), false);
        store.state.lock().expect("state").database_error = Some(error);
        let response = app.oneshot(request(
            "PUT", "/api/users/me/consents", Some(&tokens.access_token),
            r#"{"consents":[{"consent_type":"location_consent","granted":true,"document_version":"location-v1","document_language":"fr"}]}"#,
        )).await.expect("response");
        assert_eq!(response.status(), status);
        assert_eq!(json_body(response).await["error"]["code"], code);
    }
}
