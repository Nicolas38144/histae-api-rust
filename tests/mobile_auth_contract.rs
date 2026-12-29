use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use histae_api_rust::config::{Environment, JwtConfig, LimitPolicy, SecretString, TrustProxy};
use histae_api_rust::http::health::{DependencyProbe, ProbeFuture, Readiness};
use histae_api_rust::http::rate_limit::RateLimiter;
use histae_api_rust::http::router::{HttpState, build_router};
use histae_api_rust::identity::mobile::domain::{
    AccountRole, ActiveAccount, MobileSessionIdentity, MobileSessionRow, RotationOutcome,
    SessionCursor,
};
use histae_api_rust::identity::mobile::http::{MobileAuthState, routes};
use histae_api_rust::identity::mobile::refresh_recovery::{RefreshRecovery, RefreshRotation};
use histae_api_rust::identity::mobile::service::MobileAuthService;
use histae_api_rust::identity::mobile::store::{MobileSessionStore, SessionStoreFuture};
use histae_api_rust::identity::mobile::tokens::{NewRefreshToken, TokenService};
use histae_api_rust::infra::postgres::DatabaseError;
use serde_json::{Value, json};
use tower::ServiceExt as _;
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
struct FakeStore {
    state: Arc<Mutex<FakeState>>,
}

#[derive(Clone)]
struct FakeState {
    account: Option<ActiveAccount>,
    rotation: RotationOutcome,
    rotations: usize,
    logout: bool,
    rows: Vec<MobileSessionRow>,
    revoke: Option<u64>,
}

impl FakeStore {
    fn new(account: ActiveAccount) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                account: Some(account),
                rotation: RotationOutcome::Invalid,
                rotations: 0,
                logout: false,
                rows: Vec::new(),
                revoke: Some(0),
            })),
        }
    }
}

impl MobileSessionStore for FakeStore {
    fn rotate_recoverable(
        &self,
        jti: Uuid,
        hash: String,
        next: NewRefreshToken,
        _recovery: RefreshRecovery,
    ) -> SessionStoreFuture<'_, RefreshRotation> {
        Box::pin(async move {
            self.rotate(jti, hash, next)
                .await
                .map(RefreshRotation::outcome)
        })
    }

    fn create(
        &self,
        user_id: Uuid,
        _token: NewRefreshToken,
    ) -> SessionStoreFuture<'_, Option<MobileSessionIdentity>> {
        let session_id = session_id();
        Box::pin(async move {
            Ok(Some(MobileSessionIdentity {
                review_expires_at: None,
                user_id,
                session_id,
            }))
        })
    }

    fn rotate(
        &self,
        _jti: Uuid,
        _hash: String,
        _next: NewRefreshToken,
    ) -> SessionStoreFuture<'_, RotationOutcome> {
        Box::pin(async move {
            self.state
                .lock()
                .map(|mut state| {
                    state.rotations += 1;
                    state.rotation
                })
                .map_err(|_| DatabaseError::QueryFailed)
        })
    }

    fn logout(
        &self,
        _user_id: Uuid,
        _session_id: Uuid,
        _jti: Uuid,
        _hash: String,
        _device_id: Option<Uuid>,
    ) -> SessionStoreFuture<'_, bool> {
        Box::pin(async move {
            self.state
                .lock()
                .map(|state| state.logout)
                .map_err(|_| DatabaseError::QueryFailed)
        })
    }

    fn list(
        &self,
        _user_id: Uuid,
        _limit: u32,
        _cursor: Option<SessionCursor>,
    ) -> SessionStoreFuture<'_, Vec<MobileSessionRow>> {
        Box::pin(async move {
            self.state
                .lock()
                .map(|state| state.rows.clone())
                .map_err(|_| DatabaseError::QueryFailed)
        })
    }

    fn revoke(
        &self,
        _user_id: Uuid,
        _current_session_id: Uuid,
        _target_id: Option<Uuid>,
    ) -> SessionStoreFuture<'_, Option<u64>> {
        Box::pin(async move {
            self.state
                .lock()
                .map(|state| state.revoke)
                .map_err(|_| DatabaseError::QueryFailed)
        })
    }

    fn active_account(
        &self,
        _user_id: Uuid,
        _session_id: Uuid,
    ) -> SessionStoreFuture<'_, Option<ActiveAccount>> {
        Box::pin(async move {
            self.state
                .lock()
                .map(|state| state.account.clone())
                .map_err(|_| DatabaseError::QueryFailed)
        })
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

fn account() -> ActiveAccount {
    ActiveAccount {
        preferred_language: histae_api_rust::localization::Language::Fr,
        user_id: user_id(),
        role: AccountRole::User,
        is_banned: false,
        onboarding_complete: false,
    }
}

fn app(store: FakeStore) -> (Router, TokenService) {
    app_with_language(store, None)
}

fn app_with_language(
    store: FakeStore,
    localization: Option<histae_api_rust::localization::LocalizationService>,
) -> (Router, TokenService) {
    let tokens = TokenService::new(jwt_config());
    let service = MobileAuthService::new(tokens.clone(), Arc::new(store));
    let rate_key = SecretString::new("hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh".to_owned());
    let limiter = RateLimiter::memory(&rate_key);
    let policy = LimitPolicy {
        max: 30,
        window: Duration::from_secs(900),
    };
    let readiness = Readiness::new(Arc::new(Probe), Arc::new(Probe), Arc::new(Probe));
    let http_state = HttpState::new(
        readiness,
        Environment::Test,
        &TrustProxy::Disabled,
        &[],
        limiter.clone(),
        LimitPolicy {
            max: 100,
            window: Duration::from_secs(60),
        },
    )
    .expect("valid HTTP state");
    let auth = MobileAuthState::new(service, limiter.clone(), policy.clone());
    let mut router = routes(auth.clone());
    let http_state = if let Some(localization) = localization {
        router = router.merge(histae_api_rust::localization::http::routes(
            histae_api_rust::localization::http::LanguageHttpState {
                service: localization.clone(),
                limiter,
                policy,
            },
            auth,
        ));
        http_state.with_localization(localization)
    } else {
        http_state
    };
    (build_router(router, http_state), tokens)
}

async fn json_body(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    serde_json::from_slice(&bytes).expect("JSON response")
}

fn request(method: &str, uri: &str, bearer: Option<&str>, body: &str) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder.body(Body::from(body.to_owned())).expect("request")
}

#[tokio::test]
async fn me_rechecks_the_session_and_preserves_authentication_errors() {
    let store = FakeStore::new(account());
    let (app, tokens) = app(store.clone());
    let missing = app
        .clone()
        .oneshot(request("GET", "/api/auth/me", None, ""))
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(missing).await["error"]["code"],
        "authentication_required"
    );

    let invalid = app
        .clone()
        .oneshot(request("GET", "/api/auth/me", Some("invalid"), ""))
        .await
        .expect("response");
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(invalid).await["error"]["code"],
        "invalid_or_expired_access_token"
    );

    let access = tokens
        .access_token(user_id(), session_id())
        .expect("access token");
    let mut ambiguous = request("GET", "/api/auth/me", Some(&access), "");
    ambiguous
        .headers_mut()
        .append(header::AUTHORIZATION, "Bearer other".parse().unwrap());
    let rejected = app.clone().oneshot(ambiguous).await.unwrap();
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(rejected).await["error"]["code"],
        "authentication_required"
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/api/auth/me", Some(&access), ""))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({ "user_id": user_id(), "onboarding_complete": false })
    );

    store.state.lock().expect("state").account = None;
    let revoked = app
        .clone()
        .oneshot(request("GET", "/api/auth/me", Some(&access), ""))
        .await
        .expect("response");
    assert_eq!(
        json_body(revoked).await["error"]["code"],
        "authentication_required"
    );

    let mut banned_account = account();
    banned_account.is_banned = true;
    store.state.lock().expect("state").account = Some(banned_account);
    let banned = app
        .oneshot(request("GET", "/api/auth/me", Some(&access), ""))
        .await
        .expect("response");
    assert_eq!(banned.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(banned).await["error"]["code"],
        "account_unavailable"
    );
}

#[tokio::test]
async fn auth_precedes_body_validation_and_refresh_is_strict() {
    let store = FakeStore::new(account());
    let (app, tokens) = app(store);
    let unauthenticated = app
        .clone()
        .oneshot(request("POST", "/api/auth/logout", None, "{}"))
        .await
        .expect("response");
    assert_eq!(
        json_body(unauthenticated).await["error"]["code"],
        "authentication_required"
    );

    let access = tokens
        .access_token(user_id(), session_id())
        .expect("access token");
    let bad_logout = app
        .clone()
        .oneshot(request(
            "POST",
            "/api/auth/logout",
            Some(&access),
            r#"{"refresh_token":"short","admin":true}"#,
        ))
        .await
        .expect("response");
    assert_eq!(bad_logout.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(bad_logout).await["error"]["code"],
        "invalid_request_body"
    );

    for body in [
        r#"{"refresh_token":"short"}"#,
        r#"{"refresh_token":"short","unknown":true}"#,
        &format!(r#"{{"refresh_token":"{}"}}"#, "a".repeat(129)),
    ] {
        let response = app
            .clone()
            .oneshot(request("POST", "/api/auth/refresh", None, body))
            .await
            .expect("response");
        let payload = json_body(response).await;
        assert!(matches!(
            payload["error"]["code"].as_str(),
            Some("invalid_or_expired_refresh_token" | "invalid_request_body")
        ));
    }
}

#[tokio::test]
async fn refresh_recovery_requires_a_single_matching_uuid_key() {
    let store = FakeStore::new(account());
    store.state.lock().expect("state").rotation = RotationOutcome::Rotated(MobileSessionIdentity {
        review_expires_at: None,
        user_id: user_id(),
        session_id: session_id(),
    });
    let observed = store.clone();
    let (app, tokens) = app(store);
    let parent = tokens.new_refresh_token().expect("parent");
    let key = Uuid::new_v4().to_string();
    let body = json!({ "refresh_token": parent.plain, "recovery_id": key }).to_string();
    let mut valid = request("POST", "/api/auth/refresh", None, &body);
    valid
        .headers_mut()
        .insert("idempotency-key", key.parse().unwrap());
    let response = app.clone().oneshot(valid).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(json_body(response).await["refresh_token"].is_string());
    for header in [
        None,
        Some("invalid".to_owned()),
        Some(Uuid::new_v4().to_string()),
    ] {
        let mut invalid = request("POST", "/api/auth/refresh", None, &body);
        if let Some(header) = header {
            invalid
                .headers_mut()
                .insert("idempotency-key", header.parse().unwrap());
        }
        let response = app.clone().oneshot(invalid).await.expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(response).await["error"]["code"],
            "invalid_idempotency_key"
        );
    }
    let mut duplicate = request("POST", "/api/auth/refresh", None, &body);
    duplicate
        .headers_mut()
        .append("idempotency-key", key.parse().unwrap());
    duplicate
        .headers_mut()
        .append("idempotency-key", key.parse().unwrap());
    assert_eq!(
        app.clone()
            .oneshot(duplicate)
            .await
            .expect("response")
            .status(),
        StatusCode::BAD_REQUEST
    );
    // Header-only recovery is rejected: clients must explicitly opt in through
    // both fields so an older server cannot silently consume an unsafe retry.
    let mut header_only = request(
        "POST",
        "/api/auth/refresh",
        None,
        &json!({"refresh_token":parent.plain}).to_string(),
    );
    header_only
        .headers_mut()
        .insert("idempotency-key", key.parse().unwrap());
    assert_eq!(
        app.clone()
            .oneshot(header_only)
            .await
            .expect("response")
            .status(),
        StatusCode::BAD_REQUEST
    );
    for recovery_id in [
        json!(null),
        json!(false),
        json!("not-a-uuid"),
        json!(Uuid::nil()),
    ] {
        let mut invalid = request(
            "POST",
            "/api/auth/refresh",
            None,
            &json!({"refresh_token":parent.plain,"recovery_id":recovery_id}).to_string(),
        );
        invalid
            .headers_mut()
            .insert("idempotency-key", key.parse().unwrap());
        assert_eq!(
            app.clone()
                .oneshot(invalid)
                .await
                .expect("response")
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(observed.state.lock().expect("state").rotations, 1);
}

#[tokio::test]
async fn session_pagination_dates_and_errors_match_the_nest_contract() {
    let store = FakeStore::new(account());
    let first = session_id();
    let second = Uuid::new_v4();
    let third = Uuid::new_v4();
    let at = time::macros::datetime!(2026-09-20 12:34:56 UTC)
        + time::SignedDuration::microseconds(123_456);
    store.state.lock().expect("state").rows = vec![
        MobileSessionRow {
            id: first,
            created_at: at,
            last_refreshed_at: at,
            expires_at: at,
            cursor_at: "2026-09-20T12:34:56.123456Z".to_owned(),
        },
        MobileSessionRow {
            id: second,
            created_at: at,
            last_refreshed_at: at,
            expires_at: at,
            cursor_at: "2026-09-20T12:34:56.123456Z".to_owned(),
        },
        MobileSessionRow {
            id: third,
            created_at: at,
            last_refreshed_at: at,
            expires_at: at,
            cursor_at: "2026-09-20T12:34:56.123456Z".to_owned(),
        },
    ];
    let (app, tokens) = app(store.clone());
    let access = tokens.access_token(user_id(), first).expect("access token");
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/api/auth/sessions?limit=2",
            Some(&access),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let payload = json_body(response).await;
    assert_eq!(payload["sessions"].as_array().map(Vec::len), Some(2));
    assert_eq!(payload["sessions"][0]["current"], true);
    assert_eq!(
        payload["sessions"][0]["created_at"],
        "2026-09-20T12:34:56.123Z"
    );
    assert!(payload["next_cursor"].is_string());

    let invalid_query = app
        .clone()
        .oneshot(request(
            "GET",
            "/api/auth/sessions?limit=0",
            Some(&access),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(invalid_query).await["error"]["code"],
        "invalid_session_query"
    );
    let invalid_cursor = app
        .clone()
        .oneshot(request(
            "GET",
            "/api/auth/sessions?cursor=invalid",
            Some(&access),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(invalid_cursor).await["error"]["code"],
        "invalid_cursor"
    );

    let mut bad_id = Uuid::new_v4().to_string();
    bad_id.replace_range(14..15, "1");
    let bad_id = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/api/auth/sessions/{bad_id}"),
            Some(&access),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(
        json_body(bad_id).await["error"]["code"],
        "invalid_session_id"
    );

    store.state.lock().expect("state").revoke = Some(0);
    let absent = app
        .oneshot(request(
            "DELETE",
            &format!("/api/auth/sessions/{second}"),
            Some(&access),
            "",
        ))
        .await
        .expect("response");
    assert_eq!(absent.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_body(absent).await["error"]["code"],
        "session_not_found"
    );
}

#[tokio::test]
async fn logout_all_requires_literal_true_and_returns_the_revoked_count() {
    let store = FakeStore::new(account());
    store.state.lock().expect("state").revoke = Some(3);
    let (app, tokens) = app(store);
    let access = tokens
        .access_token(user_id(), session_id())
        .expect("access token");
    let rejected = app
        .clone()
        .oneshot(request(
            "POST",
            "/api/auth/logout-all",
            Some(&access),
            r#"{"confirm":false}"#,
        ))
        .await
        .expect("response");
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);

    let response = app
        .oneshot(request(
            "POST",
            "/api/auth/logout-all",
            Some(&access),
            r#"{"confirm":true}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, json!({ "revoked_sessions": 3 }));
}

#[tokio::test]
async fn session_limit_accepts_class_transformer_numeric_strings() {
    let (app, tokens) = app(FakeStore::new(account()));
    let access = tokens.access_token(user_id(), session_id()).expect("token");
    for limit in ["20", "0x14", "2e1", "20.0", "0b10100", "0o24"] {
        let response = app
            .clone()
            .oneshot(request(
                "GET",
                &format!("/api/auth/sessions?limit={limit}"),
                Some(&access),
                "",
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "{limit}");
    }
    for limit in ["20.5", "0", "101", "0xZZ"] {
        let response = app
            .clone()
            .oneshot(request(
                "GET",
                &format!("/api/auth/sessions?limit={limit}"),
                Some(&access),
                "",
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{limit}");
    }
}

#[derive(Default)]
struct LanguageStore(Mutex<histae_api_rust::localization::Language>);
impl histae_api_rust::localization::store::LocalizationStore for LanguageStore {
    fn language(
        &self,
        _id: Uuid,
    ) -> histae_api_rust::localization::store::LocalizationFuture<
        '_,
        histae_api_rust::localization::Language,
    > {
        Box::pin(async { Ok(*self.0.lock().expect("language")) })
    }
    fn set_language(
        &self,
        _actor: histae_api_rust::identity::mobile::MobileActor,
        language: histae_api_rust::localization::Language,
    ) -> histae_api_rust::localization::store::LocalizationFuture<
        '_,
        histae_api_rust::localization::Language,
    > {
        Box::pin(async move {
            *self.0.lock().expect("language") = language;
            Ok(language)
        })
    }
    fn catalog(
        &self,
    ) -> histae_api_rust::localization::store::LocalizationFuture<
        '_,
        histae_api_rust::localization::catalog::CatalogSnapshot,
    > {
        Box::pin(async { Ok(Default::default()) })
    }
}

#[tokio::test]
async fn language_settings_require_an_active_session_but_not_onboarding() {
    use histae_api_rust::localization::{Language, LocalizationService};
    let settings = Arc::new(LanguageStore::default());
    let session = FakeStore::new(account()); // This account has not completed onboarding.
    let (app, tokens) = app_with_language(
        session.clone(),
        Some(LocalizationService::new(settings.clone())),
    );
    let access = tokens.access_token(user_id(), session_id()).expect("token");
    let path = "/api/users/me/language";
    let unauthorized = app
        .clone()
        .oneshot(request("PATCH", path, None, r#"{"language":"it"}"#))
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(*settings.0.lock().expect("language"), Language::Fr);
    for body in [
        r#"{"language":"de"}"#,
        r#"{"language":"en-US"}"#,
        r#"{"language":"it","user_id":"other"}"#,
    ] {
        let response = app
            .clone()
            .oneshot(request("PATCH", path, Some(&access), body))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            path,
            Some(&access),
            r#"{"language":"it"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_LANGUAGE], "it");
    assert_eq!(json_body(response).await, json!({"language":"it"}));
    let response = app
        .clone()
        .oneshot(request("GET", path, Some(&access), ""))
        .await
        .expect("response");
    assert_eq!(json_body(response).await, json!({"language":"it"}));
    session.state.lock().expect("state").account = None;
    let response = app
        .oneshot(request(
            "PATCH",
            path,
            Some(&access),
            r#"{"language":"en"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(*settings.0.lock().expect("language"), Language::It);
}
