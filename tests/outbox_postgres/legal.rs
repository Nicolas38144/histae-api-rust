//! Exercise the real cookie guard and two independent connection pools against
//! the private database created by the migration fixture.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use histae_api_rust::{
    administration::metrics::{AdminMetricsStore, PgAdminMetricsRepository, RevenuePeriod},
    config::{
        AdminAuthConfig, Environment, JwtConfig, LegalConfig, LimitPolicy, PostgresConfig,
        SecretString, TrustProxy,
    },
    discovery::{pg::PgDiscoveryRepository, store::DiscoveryRepository},
    http::{
        health::{DependencyProbe, ProbeFuture, Readiness},
        rate_limit::RateLimiter,
        router::{HttpState, build_router},
    },
    identity::{
        AccountActor,
        admin::{http::AdminAuthHttpState, pg::AdminAuthRepository, service::AdminAuthService},
        mobile::{
            MobileActor, http::MobileAuthState, pg::MobileSessionRepository,
            service::MobileAuthService, tokens::TokenService,
        },
        web::WebAccountRepository,
    },
    infra::postgres::{Database, DatabaseError},
    localization::Language,
    profiles::{
        domain::{ConsentType, VersionedConsentChange},
        http::{ProfileHttpState, routes as profile_routes},
        pg::PgProfileRepository,
        publication,
        service::{ProfilePhotoUrlFuture, ProfilePhotoUrlProvider, ProfileService},
        store::ProfileStore,
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;

#[path = "../support/discovery_fixture.rs"]
mod discovery_fixture;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ORIGIN: &str = "http://localhost:5173";
const TERMS: &str = "terms_of_service_acceptance";
const LOCATION: &str = "location_consent";

struct Probe;
impl DependencyProbe for Probe {
    fn check(&self) -> ProbeFuture<'_> {
        Box::pin(async { Ok(()) })
    }
}

struct NoPhotoUrls;
impl ProfilePhotoUrlProvider for NoPhotoUrls {
    fn url_for_key(&self, _object_key: Option<String>) -> ProfilePhotoUrlFuture<'_> {
        Box::pin(async { Ok(None) })
    }
}

fn mobile_tokens() -> TokenService {
    let secret = SecretString::new("synthetic-profile-test-signing-key".to_owned());
    TokenService::new(JwtConfig {
        secret: secret.clone(),
        active_kid: "fixture".into(),
        verification_keys: BTreeMap::from([("fixture".into(), secret)]),
        access_ttl: Duration::from_secs(900),
        refresh_ttl: Duration::from_secs(3600),
    })
}

async fn mobile_request(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    payload: Option<Value>,
) -> Result<axum::response::Response> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept-Language", "it");
    let body = if let Some(payload) = payload {
        request = request.header("Content-Type", "application/json");
        Body::from(payload.to_string())
    } else {
        Body::empty()
    };
    Ok(app.clone().oneshot(request.body(body)?).await?)
}

fn router(db: &Database, legal: LegalConfig) -> Router {
    let policy = LimitPolicy {
        max: 100,
        window: Duration::from_secs(60),
    };
    let limiter = RateLimiter::memory(&SecretString::new(
        "test-only-legal-publishing-12345678".to_owned(),
    ));
    let config = AdminAuthConfig {
        origin: ORIGIN.into(),
        rp_id: "localhost".into(),
        rp_name: "Fixture".into(),
        challenge_ttl: Duration::from_secs(300),
        bootstrap_ttl: Duration::from_secs(900),
        session_idle_ttl: Duration::from_secs(1800),
        session_absolute_ttl: Duration::from_secs(3600),
        recent_authentication_ttl: Duration::from_secs(600),
        cookie_name: "histae_admin_session",
        secure_cookie: false,
    };
    let service = AdminAuthService::new(
        Arc::new(AdminAuthRepository::new(db.clone())),
        config.clone(),
    )
    .expect("webauthn");
    let auth = AdminAuthHttpState::new(service, limiter.clone(), policy.clone(), config);
    let mobile_auth = MobileAuthState::new(
        MobileAuthService::new(
            mobile_tokens(),
            Arc::new(MobileSessionRepository::new(db.clone())),
        ),
        limiter.clone(),
        policy.clone(),
    );
    let profiles = ProfileService::new(
        Arc::new(PgProfileRepository::new(db.clone())),
        legal.clone(),
        Arc::new(histae_api_rust::shared::clock::SystemClock),
        Arc::new(NoPhotoUrls),
    );
    let readiness = Readiness::new(Arc::new(Probe), Arc::new(Probe), Arc::new(Probe));
    let state = HttpState::new(
        readiness,
        Environment::Test,
        &TrustProxy::Disabled,
        &[],
        limiter,
        policy,
    )
    .expect("state");
    build_router(
        publication::routes(db.clone(), legal, Default::default(), auth.clone())
            .merge(histae_api_rust::identity::admin::http::routes(auth))
            .merge(profile_routes(ProfileHttpState::new(profiles), mobile_auth)),
        state,
    )
}

async fn read_catalog(app: &Router, status: StatusCode) -> Result<Value> {
    get(app, "/api/admin/legal/documents", status).await
}
async fn get(app: &Router, path: &str, status: StatusCode) -> Result<Value> {
    let response = app
        .clone()
        .oneshot(
            Request::get(path)
                .header("Cookie", format!("histae_admin_session={TOKEN}"))
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), status);
    assert!(!response.headers().contains_key("set-cookie"));
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 1_048_576).await?,
    )?)
}

async fn patch(app: &Router, origin: &str, payload: &Value) -> Result<(u16, String)> {
    patch_path(app, "/api/admin/legal/documents", origin, payload).await
}

async fn correct(app: &Router, origin: &str, payload: &Value) -> Result<(u16, String)> {
    patch_path(
        app,
        "/api/admin/legal/documents/review-reference",
        origin,
        payload,
    )
    .await
}

async fn patch_path(
    app: &Router,
    path: &str,
    origin: &str,
    payload: &Value,
) -> Result<(u16, String)> {
    let response = app
        .clone()
        .oneshot(
            Request::patch(path)
                .header("Cookie", format!("histae_admin_session={TOKEN}"))
                .header("Origin", origin)
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string()))?,
        )
        .await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 65536).await?;
    if status == StatusCode::NO_CONTENT {
        assert!(bytes.is_empty());
        return Ok((204, String::new()));
    }
    let body: Value = serde_json::from_slice(&bytes)?;
    Ok((
        status.as_u16(),
        body["error"]["code"].as_str().unwrap_or_default().into(),
    ))
}

fn publication(kind: &str, expected: &str, version: &str) -> Value {
    json!({"consent_type":kind,"expected_version":expected,"document_version":version,"review_reference":"DPO-test","document_date":null})
}

fn correction(version: &str, previous: Option<&str>, reference: &str) -> Value {
    json!({"consent_type": TERMS, "expected_version":version,
        "expected_review_reference":previous, "review_reference":reference})
}

async fn assert_reference_correction(
    app: &Router,
    replica: &Router,
    c: &mut sqlx::PgConnection,
    actor: Uuid,
) -> Result<()> {
    // All existing evidence, publication records, dates and strictness must remain identical.
    let snapshot = "SELECT jsonb_build_array(
        (SELECT jsonb_agg(to_jsonb(c) ORDER BY event_sequence) FROM user_consent c),
        (SELECT jsonb_agg(to_jsonb(h) ORDER BY consent_type, document_version) FROM legal_publication_history h),
        (SELECT jsonb_agg(to_jsonb(p)-'review_reference' ORDER BY consent_type) FROM legal_publication p))";
    let before: Value = sqlx::query_scalar(snapshot).fetch_one(&mut *c).await?;
    let a = correction(
        "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5",
        Some("DPO-test"),
        "DPO-A",
    );
    let b = correction(
        "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5",
        Some("DPO-test"),
        "DPO-B",
    );
    let (a, b) = tokio::try_join!(correct(app, ORIGIN, &a), correct(replica, ORIGIN, &b))?;
    let (loser, winner) = if a.0 == 204 {
        (b, "DPO-A")
    } else {
        assert_eq!(b.0, 204);
        (a, "DPO-B")
    };
    assert_eq!(loser, (409, "legal_review_reference_conflict".into()));
    assert_eq!(
        sqlx::query_scalar::<_, Value>(snapshot)
            .fetch_one(&mut *c)
            .await?,
        before
    );
    let history: Vec<(String, String, Uuid)> = sqlx::query_as(
        "SELECT previous_reference,review_reference,changed_by FROM legal_review_reference_history
         WHERE consent_type=$1 AND document_version='ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5' AND changed_at IS NOT NULL",
    )
    .bind(TERMS)
    .fetch_all(&mut *c)
    .await?;
    assert_eq!(history, [("DPO-test".into(), winner.into(), actor)]);
    let catalog = read_catalog(replica, StatusCode::OK).await?;
    assert!(
        catalog["documents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|doc| doc["consent_type"] == TERMS && doc["review_reference"] == winner)
    );
    Ok(())
}

async fn public_edition(app: &Router, path: &str, expected: StatusCode) -> Result<Value> {
    // Caddy checks the version with HEAD before the browser fetches the text.
    // Both requests must work without a session.
    let head = app
        .clone()
        .oneshot(Request::head(path).body(Body::empty())?)
        .await?;
    assert_eq!(head.status(), expected);
    assert!(to_bytes(head.into_body(), 0).await?.is_empty());
    let response = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), expected);
    assert!(!response.headers().contains_key("set-cookie"));
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 1_048_576).await?,
    )?)
}

async fn verify_initial_editions(db: &Database) -> Result<()> {
    use histae_api_rust::infra::crypto::sha256_hex;

    // Keep anonymous reads separate from the editor fixture's rate limit.
    let app = router(db, legal());
    let editions: Vec<Value> = serde_json::from_str(include_str!("../../db/005_legal_seed.json"))?;
    assert_eq!(editions.len(), 6);
    for edition in editions {
        let slug = edition["slug"].as_str().unwrap();
        let version = edition["version"].as_str().unwrap();
        for language in ["fr", "en", "es", "it"] {
            let markdown = edition["translations"][language].as_str().unwrap();
            let path =
                format!("/api/public/legal?slug={slug}&language={language}&version={version}");
            let actual = public_edition(&app, &path, StatusCode::OK).await?;
            assert_eq!(
                actual,
                json!({
                    "slug": slug, "language": language, "version": version,
                    "markdown": markdown, "sha256": sha256_hex(markdown.as_bytes()),
                })
            );
        }
    }
    let unknown = format!(
        "/api/public/legal?slug=terms-of-use&language=fr&version=ed-{}",
        "0".repeat(40)
    );
    let error = public_edition(&app, &unknown, StatusCode::NOT_FOUND).await?;
    assert_eq!(error["error"]["code"], "legal_content_not_found");
    Ok(())
}

async fn verify_document_history_pages(app: &Router) -> Result<()> {
    // Each of these histories has exactly two entries in the fixture.
    for (slug, section, kind) in [
        ("terms-of-use", "references", TERMS),
        ("sensitive-data-consent", "modes", "sensitive_data_consent"),
        (
            "sensitive-data-consent",
            "publications",
            "sensitive_data_consent",
        ),
        ("acceptable-use-policy", "editions", "acceptable-use-policy"),
    ] {
        let path =
            format!("/api/admin/legal/documents/history?slug={slug}&section={section}&limit=1");
        let first = get(app, &path, StatusCode::OK).await?;
        let cursor = first["next_cursor"]
            .as_str()
            .ok_or("missing document cursor")?;
        let last = get(app, &format!("{path}&cursor={cursor}"), StatusCode::OK).await?;
        let field = if section == "editions" {
            "slug"
        } else {
            "consent_type"
        };
        for page in [&first, &last] {
            assert_eq!(page["items"].as_array().unwrap().len(), 1);
            assert_eq!(page["items"][0][field], kind);
        }
        assert_ne!(first["items"], last["items"]);
        assert_eq!(last.get("next_cursor"), Some(&Value::Null));
    }
    Ok(())
}

pub(super) async fn exercise(db: &Database, config: &PostgresConfig) -> Result<()> {
    verify_initial_editions(db).await?;
    let other = Database::connect(config).await?;
    let legal = legal();
    let app = router(db, legal.clone());
    let replica = router(&other, legal);
    let mut c = db.acquire().await?;
    sqlx::raw_sql(include_str!("archived-legal.sql"))
        .execute(&mut *c)
        .await?;
    assert!(
        sqlx::query("UPDATE public.legal_translation SET document_sha256=repeat('a',64)")
            .execute(&mut *c)
            .await
            .is_err()
    );
    let actor: Uuid = sqlx::query_scalar(
        "INSERT INTO user_account(role,phone_number_hash,phone_number_encrypted)
        VALUES ('admin','synthetic-publisher',''::bytea) RETURNING user_id",
    )
    .fetch_one(&mut *c)
    .await?;
    let credential: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_webauthn_credential(
          user_id,credential_id,public_key,device_type,backed_up,name)
        VALUES ($1,'synthetic-publisher','x'::bytea,'singleDevice',false,'Fixture') RETURNING id",
    )
    .bind(actor)
    .fetch_one(&mut *c)
    .await?;
    let sid: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_session(user_id,credential_id,token_hash,idle_expires_at,absolute_expires_at)
        VALUES ($1,$2,digest($3::text,'sha256'),now()+interval '30 minutes',now()+interval '1 hour') RETURNING id",
    )
    .bind(actor)
    .bind(credential)
    .bind(TOKEN)
    .fetch_one(&mut *c)
    .await?;
    let lifetime = || {
        sqlx::query_scalar::<_,Value>("SELECT jsonb_build_array(last_seen_at,idle_expires_at,authenticated_at,absolute_expires_at) FROM admin_session WHERE id=$1").bind(sid)
    };
    let before = lifetime().fetch_one(&mut *c).await?;
    get(&app, "/api/admin/auth/session", StatusCode::OK).await?;
    assert_eq!(lifetime().fetch_one(&mut *c).await?, before);
    let renewed = app
        .clone()
        .oneshot(
            Request::post("/api/admin/auth/session/activity")
                .header("Cookie", format!("histae_admin_session={TOKEN}"))
                .header("Origin", ORIGIN)
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(renewed.status(), StatusCode::OK);
    let renewed = lifetime().fetch_one(&mut *c).await?;
    assert_ne!(before[0], renewed[0]);
    assert_eq!(before[2], renewed[2]);
    assert_eq!(before[3], renewed[3]);
    const MODE: &str = "/api/admin/legal/documents/explicit-mode";
    const SCOPED: &str =
        "/api/admin/legal/documents/history?slug=sensitive-data-consent&section=publications";
    get(&app, SCOPED, StatusCode::FORBIDDEN).await?;
    const HISTORY: [&str; 2] = [
        "/api/admin/legal/documents/publications",
        "/api/admin/legal/documents/review-references",
    ];
    let mut mode = json!({"consent_type":"sensitive_data_consent","expected_version":"ed-a5798778b9ee1d82d0a877cccc394256c7fef9f0","expected_require_explicit":true,"require_explicit":false,"confirm_disable":true,"reason":"Temporary compatibility window"});
    for path in HISTORY {
        get(&app, path, StatusCode::FORBIDDEN).await?;
    }
    assert_eq!(patch_path(&app, MODE, ORIGIN, &mode).await?.0, 403);
    let mut first = publication(
        TERMS,
        "terms-v1",
        "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5",
    );
    first["document_date"] = json!("2026-12-17");
    let initial = correction("terms-v1", None, "DPO-initial");
    assert_eq!(correct(&app, ORIGIN, &initial).await?.0, 403);
    get(
        &app,
        "/api/admin/legal/content?slug=terms-of-use",
        StatusCode::FORBIDDEN,
    )
    .await?;
    read_catalog(&app, StatusCode::FORBIDDEN).await?;
    assert_eq!(patch(&app, ORIGIN, &first).await?.0, 403);
    sqlx::query("UPDATE user_account SET role='superadmin' WHERE user_id=$1")
        .bind(actor)
        .execute(&mut *c)
        .await?;
    assert_eq!(correct(&app, "https://wrong.test", &initial).await?.0, 403);
    let mut missing = initial.clone();
    missing["consent_type"] = json!("sensitive_data_consent");
    assert_eq!(correct(&app, ORIGIN, &missing).await?.0, 409);
    assert_eq!(patch(&app, "https://wrong.test", &first).await?.0, 403);
    assert_eq!(
        patch(&app, ORIGIN, &publication(TERMS, "terms-v1", " v2"))
            .await?
            .0,
        400
    );
    sqlx::query(
        "UPDATE admin_session SET authenticated_at=now()-interval '11 minutes' WHERE id=$1",
    )
    .bind(sid)
    .execute(&mut *c)
    .await?;
    assert_eq!(
        patch(&app, ORIGIN, &first).await?,
        (401, "admin_reauthentication_required".into())
    );
    assert_eq!(
        correct(&app, ORIGIN, &initial).await?,
        (401, "admin_reauthentication_required".into())
    );
    let sql = "SELECT fct_publish_legal_document($1,$2,$3,600000,'terms_of_service_acceptance','terms-v1','ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5',NULL,'DPO-1')";
    let direct = || {
        sqlx::query_scalar::<_, String>(sql)
            .bind(actor)
            .bind(sid)
            .bind(credential)
    };
    assert_eq!(direct().fetch_one(&mut *c).await?, "reauthenticate");
    sqlx::query(
        "UPDATE admin_session SET authenticated_at=now(),created_at=now()-interval '1 hour',
          idle_expires_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(sid)
    .execute(&mut *c)
    .await?;
    assert_eq!(direct().fetch_one(&mut *c).await?, "session_invalid");
    assert_eq!(patch(&app, ORIGIN, &first).await?.0, 401);
    sqlx::query("UPDATE admin_session SET idle_expires_at=now()+interval '20 minutes' WHERE id=$1")
        .bind(sid)
        .execute(&mut *c)
        .await?;

    assert_eq!(
        patch(
            &app,
            ORIGIN,
            &publication(TERMS, "terms-v1", "unknown-edition")
        )
        .await?,
        (400, "legal_edition_unknown".into())
    );
    let user: Uuid = sqlx::query_scalar(
        "INSERT INTO user_account(phone_number_hash,phone_number_encrypted)
        VALUES ('synthetic-acceptor',''::bytea) RETURNING user_id",
    )
    .fetch_one(&mut *c)
    .await?;
    sqlx::query(
        "INSERT INTO refresh_token_family(id,user_id,created_at,last_refreshed_at,expires_at)
        VALUES ($1,$1,now(),now(),now()+interval '1 day')",
    )
    .bind(user)
    .execute(&mut *c)
    .await?;
    sqlx::query("INSERT INTO web_account_session(token_hash,user_id) VALUES (encode(digest('fixture','sha256'),'hex'),$1)").bind(user).execute(&mut *c).await?;
    sqlx::query("INSERT INTO user_consent(user_id,consent_type,granted,document_version,document_language,document_confirmed)
        VALUES ($1,'terms_of_service_acceptance',true,'terms-v1','es',true),
               ($1,'privacy_notice_acknowledgement',true,'privacy-v1','es',true),
               ($1,'location_consent',true,'v2','es',true)").bind(user).execute(&mut *c).await?;
    let mobile = MobileSessionRepository::new(other.clone());
    let web = WebAccountRepository::new(other.clone());
    let profiles = PgProfileRepository::new(other.clone());
    // Catalogue lacks sensitive_data_consent. Withdraw an outdated grant
    // without borrowing the current edition or the language of the request.
    sqlx::query("INSERT INTO user_consent(user_id,consent_type,granted,document_version,document_language,document_confirmed) VALUES($1,'sensitive_data_consent',true,'old','es',true)").bind(user).execute(&mut *c).await?;
    let withdraw = || {
        profiles.record_consents(
            AccountActor::Mobile(MobileActor {
                user_id: user,
                session_id: user,
                access_expires_at_seconds: u64::MAX,
            }),
            vec![VersionedConsentChange {
                consent_type: ConsentType::SensitiveDataConsent,
                granted: false,
                document_version: None,
                document_language: Language::Fr,
                document_confirmed: false,
            }],
            String::new(),
            String::new(),
        )
    };
    let token = mobile_tokens()
        .access_token(user, user)
        .map_err(|_| "fixture token")?;
    let response = mobile_request(
        &app,
        &token,
        "PUT",
        "/api/users/me/consents",
        Some(json!({"consents":[{"consent_type":"sensitive_data_consent","granted":false}]})),
    )
    .await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(to_bytes(response.into_body(), 1024).await?.is_empty());
    assert!(withdraw().await?);
    assert_eq!(sqlx::query_as::<_,(i64,i64)>("SELECT count(*),count(*) FILTER(WHERE granted=document_confirmed AND document_language='es' AND document_version='old' AND withdrawn_at IS NOT NULL) FROM user_consent WHERE user_id=$1 AND consent_type='sensitive_data_consent'").bind(user).fetch_one(&mut *c).await?,(2,2));
    let metrics = PgAdminMetricsRepository::new(other.clone());
    let baseline = metrics
        .metrics(RevenuePeriod::AllTime)
        .await?
        .users
        .onboarded;
    let active = || mobile.active_account(user, user);
    assert!(active().await?.unwrap().onboarding_complete);
    assert!(web.identity("fixture").await?.unwrap().onboarding_complete);
    assert_eq!(correct(&app, ORIGIN, &initial).await?.0, 204);
    assert!(active().await?.unwrap().onboarding_complete);
    assert_eq!(patch(&app, ORIGIN, &first).await?.0, 204);
    assert_eq!(
        correct(&app, ORIGIN, &initial).await?,
        (409, "legal_document_version_conflict".into())
    );
    assert_eq!(
        patch(&replica, ORIGIN, &first).await?,
        (409, "legal_document_version_conflict".into())
    );
    assert_eq!(
        patch(
            &replica,
            ORIGIN,
            &publication(
                TERMS,
                "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5",
                "terms-v1"
            )
        )
        .await?,
        (409, "legal_document_version_reused".into())
    );
    assert!(!active().await?.unwrap().onboarding_complete);
    assert_eq!(
        mobile_request(
            &app,
            &token,
            "PATCH",
            "/api/users/me/profile/bio",
            Some(json!({"bio":"Synthetic"}))
        )
        .await?
        .status(),
        StatusCode::FORBIDDEN
    );
    assert!(!web.identity("fixture").await?.unwrap().onboarding_complete);
    assert!(mobile.stream_revision(user, user).await?.is_none());
    assert_eq!(
        metrics
            .metrics(RevenuePeriod::AllTime)
            .await?
            .users
            .onboarded,
        baseline - 1
    );
    let snapshot = profiles.consent_snapshot(user).await?;
    assert!(
        snapshot
            .records
            .iter()
            .any(|r| r.document_version == "terms-v1" && r.granted && r.document_confirmed)
    );
    assert!(snapshot.editions.iter().any(|e| e.version
        == "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5"
        && e.date.unwrap().to_string() == "2026-12-17"));
    let accept = |edition: &str| {
        profiles.record_consents(
            AccountActor::Mobile(MobileActor {
                user_id: user,
                session_id: user,
                access_expires_at_seconds: u64::MAX,
            }),
            vec![VersionedConsentChange {
                consent_type: ConsentType::TermsOfServiceAcceptance,
                document_version: Some(edition.into()),
                granted: true,
                document_confirmed: true,
                document_language: Language::It,
            }],
            String::new(),
            String::new(),
        )
    };
    assert_eq!(
        accept("terms-v1").await,
        Err(DatabaseError::LegalDocumentConflict)
    );
    assert!(accept("ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5").await?);
    assert_reference_correction(&app, &replica, &mut c, actor).await?;
    assert!(mobile.stream_revision(user, user).await?.is_some());
    assert!(active().await?.unwrap().onboarding_complete);
    assert!(web.identity("fixture").await?.unwrap().onboarding_complete);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_consent WHERE user_id=$1 AND document_version='terms-v1'
      AND document_language='es' AND document_confirmed"
        )
        .bind(user)
        .fetch_one(&mut *c)
        .await?,
        1
    );

    // The preceding migration fixture has published v2 in strict mode.
    let discovery = PgDiscoveryRepository::new(other.clone());
    assert!(discovery.status(user).await?.has_location_consent);
    let a = publication(
        LOCATION,
        "v2",
        "ed-1b7b88b1478e803ba3f68cff491697b1ce268b68",
    );
    let b = publication(
        LOCATION,
        "v2",
        "ed-50d1e1a553acf6a29a29b3600217df3c75eadeb0",
    );
    let (a, b) = tokio::try_join!(patch(&app, ORIGIN, &a), patch(&replica, ORIGIN, &b))?;
    assert!(matches!((a.0, b.0), (204, 409) | (409, 204)));
    assert_eq!(
        if a.0 == 409 { a.1 } else { b.1 },
        "legal_document_version_conflict"
    );
    assert!(!discovery.status(user).await?.has_location_consent);
    let current: String = sqlx::query_scalar(
        "SELECT document_version FROM legal_publication
         WHERE consent_type='location_consent' AND require_explicit",
    )
    .fetch_one(&mut *c)
    .await?;
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT fct_confirm_publication('location_consent',$1,false)"
        )
        .bind(&current)
        .fetch_one(&mut *c)
        .await?
    );
    let history: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT consent_type, previous_version, document_version FROM legal_publication_history
         WHERE published_by=$1 AND published_at IS NOT NULL ORDER BY consent_type",
    )
    .bind(actor)
    .fetch_all(&mut *c)
    .await?;
    assert_eq!(
        history,
        [
            (LOCATION.into(), "v2".into(), current),
            (
                TERMS.into(),
                "terms-v1".into(),
                "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5".into()
            ),
        ]
    );
    assert_eq!(
        patch(
            &app,
            ORIGIN,
            &publication(
                TERMS,
                "ed-9c68d13a7b15c49091b946f64af4ffc74dce4db5",
                "ed-461bf4a8317f3da040fcc2ac2f0e491e16523165"
            )
        )
        .await?
        .0,
        204
    );
    assert!(
        profiles.publications().await?.iter().any(|e| e.version
            == "ed-461bf4a8317f3da040fcc2ac2f0e491e16523165"
            && e.date.is_none())
    );
    let catalog = read_catalog(&replica, StatusCode::OK).await?;
    let overview = catalog["overview"].as_array().unwrap();
    assert_eq!(overview.len(), 6);
    assert_eq!(
        overview
            .iter()
            .filter(|row| row["consent_type"].is_null())
            .count(),
        2
    );
    assert!(
        overview
            .iter()
            .all(|row| row.get("translations").is_none() && row.get("draft").is_none())
    );
    let docs = catalog["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 4);
    let kind = "sensitive_data_consent";
    let unpublished = docs.iter().find(|doc| doc["consent_type"] == kind).unwrap();
    assert_eq!(
        unpublished.get("required_document_version"),
        Some(&Value::Null)
    );
    let payload = json!({"consent_type":kind,"expected_version":null,
      "document_version":"ed-a5798778b9ee1d82d0a877cccc394256c7fef9f0","document_date":null,"review_reference":"review-7"});
    assert_eq!(patch(&app, ORIGIN, &payload).await?.0, 204);
    assert_eq!(patch(&replica, ORIGIN, &payload).await?.0, 409);
    let after = read_catalog(&replica, StatusCode::OK).await?;
    let card = after["overview"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["consent_type"] == kind)
        .unwrap();
    // This synthetic translation fixture has no matching immutable Markdown body.
    assert_eq!(card["verified"], false);
    assert!(
        !card["publishable_versions"]
            .as_array()
            .unwrap()
            .contains(&payload["document_version"])
    );
    let scoped = get(&replica, SCOPED, StatusCode::OK).await?;
    assert_eq!(
        scoped["items"][0]["document_version"],
        payload["document_version"]
    );
    assert!(
        scoped["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["consent_type"] == kind)
    );
    get(
        &replica,
        &format!("{SCOPED}&cursor=invalid"),
        StatusCode::BAD_REQUEST,
    )
    .await?;
    get(
        &replica,
        "/api/admin/legal/documents/history?slug=unknown&section=modes",
        StatusCode::BAD_REQUEST,
    )
    .await?;
    assert!(
        after["documents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|doc| doc["consent_type"] == kind
                && doc["required_document_version"]
                    == "ed-a5798778b9ee1d82d0a877cccc394256c7fef9f0"
                && doc["review_reference"] == "review-7"
                && doc["require_explicit"] == true)
    );
    assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM legal_publication_history
       WHERE consent_type=$1 AND previous_version IS NULL AND published_by=$2 AND review_reference='review-7')")
       .bind(kind).bind(actor).fetch_one(&mut *c).await?);
    for path in HISTORY {
        let first = get(&app, &format!("{path}?limit=1"), StatusCode::OK).await?;
        let cursor = first["next_cursor"]
            .as_str()
            .ok_or("missing history cursor")?;
        let next = get(
            &replica,
            &format!("{path}?limit=1&cursor={cursor}"),
            StatusCode::OK,
        )
        .await?;
        assert_eq!(first["items"].as_array().unwrap().len(), 1);
        assert!(next["items"][0].is_object());
        assert_ne!(first["items"][0], next["items"][0]);
        get(&app, &format!("{path}?limit=0"), StatusCode::BAD_REQUEST).await?;
    }
    let snapshot = || {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_agg(to_jsonb(c) ORDER BY event_sequence) FROM user_consent c",
        )
    };
    let before = snapshot().fetch_one(&mut *c).await?;
    mode["confirm_disable"] = json!(false);
    assert_eq!(patch_path(&app, MODE, ORIGIN, &mode).await?.0, 400);
    mode["confirm_disable"] = json!(true);
    let (a, b) = tokio::join!(
        patch_path(&app, MODE, ORIGIN, &mode),
        patch_path(&replica, MODE, ORIGIN, &mode)
    );
    let mut statuses = [a?.0, b?.0];
    statuses.sort();
    assert_eq!(statuses, [204, 409]);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM legal_mode_history WHERE previous_mode AND NOT require_explicit AND changed_by=$1").bind(actor).fetch_one(&mut *c).await?,1);
    assert_eq!(
        patch(
            &app,
            ORIGIN,
            &publication(
                kind,
                "ed-a5798778b9ee1d82d0a877cccc394256c7fef9f0",
                "ed-487eaeb82852d0fb2059c9601fe9df7774f7d070"
            )
        )
        .await?
        .0,
        204
    );
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT fct_confirm_publication('sensitive_data_consent','ed-487eaeb82852d0fb2059c9601fe9df7774f7d070',false)"
        )
        .fetch_one(&mut *c)
        .await?
    );
    mode = json!({"consent_type":kind,"expected_version":"ed-487eaeb82852d0fb2059c9601fe9df7774f7d070","expected_require_explicit":false,"require_explicit":true,"reason":"Migration complete"});
    assert_eq!(patch_path(&app, MODE, ORIGIN, &mode).await?.0, 204);
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT fct_confirm_publication('sensitive_data_consent','ed-487eaeb82852d0fb2059c9601fe9df7774f7d070',false)"
        )
        .fetch_one(&mut *c)
        .await?
    );
    assert_eq!(snapshot().fetch_one(&mut *c).await?, before);

    // The full catalogue is now available. Confirm the current archived terms
    // through the same HTTP handlers used by API clients, including proof readback.
    let response = mobile_request(&app, &token, "GET", "/api/legal/documents", None).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let catalogue: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
    let documents = catalogue["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 4);
    for expected in ConsentType::ALL {
        assert!(
            documents
                .iter()
                .any(|doc| doc["consent_type"] == expected.as_str())
        );
    }
    let shown = documents
        .iter()
        .find(|doc| doc["consent_type"] == TERMS)
        .unwrap();
    assert_eq!(shown["document_language"], "it");
    assert_eq!(shown["document_sha256"].as_str().unwrap().len(), 64);
    let response = mobile_request(
        &app,
        &token,
        "PUT",
        "/api/users/me/consents",
        Some(json!({"consents":[{"consent_type": TERMS,"granted":true,
            "document_version": shown["required_document_version"],
            "document_language": shown["document_language"]}]})),
    )
    .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let result: Value = serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
    assert_eq!(result["onboarding_complete"], true);
    let proof = result["consents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|doc| doc["consent_type"] == TERMS)
        .unwrap();
    assert_eq!(
        proof["document_version"],
        shown["required_document_version"]
    );
    assert_eq!(proof["accepted_document_language"], "it");
    assert_eq!(proof["document_confirmed"], true);
    assert_eq!(proof["document_sha256"], shown["document_sha256"]);
    concurrent_publication(db, config, actor, sid, credential).await?;
    let policy = get(
        &app,
        "/api/public/legal?slug=acceptable-use-policy&language=fr",
        StatusCode::OK,
    )
    .await?;
    exercise_editor(&app, "acceptable-use-policy", policy["version"].clone()).await?;
    // This fixture creates synthetic translations outside the initial archive.
    // Use the real imported text for the next consent publication.
    sqlx::query("UPDATE legal_publication SET document_version='terms-v1' WHERE consent_type=$1")
        .bind(TERMS)
        .execute(&mut *c)
        .await?;
    let proofs = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_agg(to_jsonb(c) ORDER BY c.user_id,c.consent_type) FROM user_consent c",
    )
    .fetch_one(&mut *c)
    .await?;
    exercise_editor(&app, "terms-of-use", json!("terms-v1")).await?;
    verify_document_history_pages(&replica).await?;
    assert_eq!(
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_agg(to_jsonb(c) ORDER BY c.user_id,c.consent_type) FROM user_consent c"
        )
        .fetch_one(&mut *c)
        .await?,
        proofs
    );
    // Revoke while an HTTP rename and a verified additional passkey are in flight.
    use histae_api_rust::identity::admin::{
        domain::{AdminRole, NewCredential},
        service::AuthenticatedAdmin,
        store::AdminAuthStore,
    };
    use sqlx::Connection;
    let mut revoking = c.begin().await?;
    sqlx::query("UPDATE admin_session SET revoked_at=now() WHERE id=$1")
        .bind(sid)
        .execute(&mut *revoking)
        .await?;
    let path = format!("/api/admin/auth/credentials/{credential}");
    let payload = json!({"name":"Should roll back"});
    let rename = patch_path(&app, &path, ORIGIN, &payload);
    tokio::pin!(rename);
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut rename)
            .await
            .is_err()
    );
    let repo = AdminAuthRepository::new(other.clone());
    let register = repo.add_credential(
        AuthenticatedAdmin {
            user_id: actor,
            credential_id: credential,
            session_id: sid,
            role: AdminRole::Superadmin,
            authenticated_at: time::OffsetDateTime::now_utc(),
            expires_at: time::OffsetDateTime::now_utc() + time::SignedDuration::minutes(5),
        },
        600000,
        NewCredential {
            credential_id: "blocked".into(),
            public_key: vec![1],
            counter: 0,
            device_type: "singleDevice".into(),
            backed_up: false,
            transports: vec![],
            aaguid: None,
            name: "Rejected".into(),
        },
    );
    tokio::pin!(register);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut register)
            .await
            .is_err()
    );
    revoking.commit().await?;
    assert_eq!(rename.await?.0, 401);
    assert!(!register.await?);
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM admin_webauthn_credential WHERE user_id=$1")
            .bind(actor)
            .fetch_all(&mut *c)
            .await?;
    assert_eq!(names, ["Fixture"]);
    get(&app, "/api/admin/auth/session", StatusCode::UNAUTHORIZED).await?;
    get(&app, SCOPED, StatusCode::UNAUTHORIZED).await?;
    for path in HISTORY {
        get(&app, path, StatusCode::UNAUTHORIZED).await?;
    }
    assert_eq!(patch(&app, ORIGIN, &first).await?.0, 401);
    assert_eq!(correct(&app, ORIGIN, &initial).await?.0, 401);
    other.close().await;
    Ok(())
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

async fn exercise_editor(app: &Router, slug: &str, expected: Value) -> Result<()> {
    let path = "/api/admin/legal/content";
    let query = format!("{path}?slug={slug}");
    let public = format!("/api/public/legal?slug={slug}&language=fr");
    let original = get(app, &public, StatusCode::OK).await?;
    let texts = json!({"fr":"# Texte\n","en":"# Text\n","es":"# Texto\n","it":"# Testo\n"});
    let mut save = json!({"slug":slug,"expected_version":expected,"draft_revision":null,"action":"save","translations":texts});
    assert_eq!(patch_path(app, path, ORIGIN, &save).await?.0, 204);
    assert_eq!(patch_path(app, path, ORIGIN, &save).await?.0, 409);
    assert_eq!(get(app, &public, StatusCode::OK).await?, original);
    let doc = get(app, &query, StatusCode::OK).await?;
    assert_eq!(doc["draft"]["translations"], texts);
    let mut publish = json!({"slug":slug,"expected_version":expected,"draft_revision":doc["draft"]["revision"],"action":"publish","review_reference":"review-test"});
    assert_eq!(patch_path(app, path, ORIGIN, &publish).await?.0, 400);
    save["action"] = json!("review");
    save["draft_revision"] = doc["draft"]["revision"].clone();
    assert_eq!(patch_path(app, path, ORIGIN, &save).await?.0, 204);
    assert_eq!(patch_path(app, path, ORIGIN, &publish).await?.0, 409);
    let doc = get(app, &query, StatusCode::OK).await?;
    publish["draft_revision"] = doc["draft"]["revision"].clone();
    assert_eq!(patch_path(app, path, ORIGIN, &publish).await?.0, 204);
    assert_eq!(patch_path(app, path, ORIGIN, &publish).await?.0, 409);
    let current = get(app, &public, StatusCode::OK).await?;
    assert_eq!(current["markdown"], texts["fr"]);
    assert_eq!(current["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        get(
            app,
            &format!("{public}&version={}", original["version"].as_str().unwrap()),
            StatusCode::OK
        )
        .await?,
        original
    );
    let published = get(app, &query, StatusCode::OK).await?;
    assert!(published["draft"].is_null());
    assert_eq!(published["active_version"], current["version"]);
    assert_eq!(published["history"].as_array().unwrap().len(), 2);
    Ok(())
}

async fn concurrent_publication(
    db: &Database,
    config: &PostgresConfig,
    admin: Uuid,
    sid: Uuid,
    key: Uuid,
) -> Result<()> {
    use histae_api_rust::{
        discovery::{
            domain::SwipeDecision,
            pg::PgSwipeStore,
            store::{DiscoveryStoreError, SwipeStore},
        },
        infra::postgres_locks::AccountActivityPool,
    };
    use sqlx::Connection;
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    discovery_fixture::ready_user(db, a, 1, 48.85).await?;
    discovery_fixture::ready_user(db, b, 2, 48.85).await?;
    let actor = |id| MobileActor {
        user_id: id,
        session_id: id,
        access_expires_at_seconds: u64::MAX,
    };
    let activity = AccountActivityPool::connect(config).await?;
    let swipes = PgSwipeStore::new(db.clone(), activity.clone());
    swipes.record(actor(a), b, SwipeDecision::Like).await?;
    let mut c = db.acquire().await?;
    // Only users with a registered device get a notification.push job.
    sqlx::query(
        "INSERT INTO device_token(user_id, session_id, token, platform)
                 VALUES($1, $1, 'fixture-match-push', 'android')",
    )
    .bind(a)
    .execute(&mut *c)
    .await?;
    // This suite owns a disposable database. Reject the notification insert
    // after the match and its states have been written.
    sqlx::raw_sql(
        "CREATE FUNCTION reject_test_event() RETURNS trigger LANGUAGE plpgsql AS
           $$ BEGIN RAISE EXCEPTION 'fixture outbox unavailable'; END $$;
         CREATE TRIGGER reject_test_event BEFORE INSERT ON outbox_event
           FOR EACH ROW EXECUTE FUNCTION reject_test_event();",
    )
    .execute(&mut *c)
    .await?;
    let rejected = swipes.record(actor(b), a, SwipeDecision::Like).await;
    sqlx::raw_sql(
        "DROP TRIGGER reject_test_event ON outbox_event; DROP FUNCTION reject_test_event();",
    )
    .execute(&mut *c)
    .await?;
    assert!(
        matches!(rejected, Err(DiscoveryStoreError::Match(_))),
        "unexpected swipe outcome: {rejected:?}"
    );
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT EXISTS(SELECT FROM match_init WHERE $1 IN(user1_id,user2_id))
         AND NOT EXISTS(SELECT FROM match_state WHERE user_id=$1)
         AND NOT EXISTS(SELECT FROM notification WHERE user_id IN ($1,$2) AND type='new_match')
         AND NOT EXISTS(SELECT FROM swipe_decision WHERE actor_id=$1)
         AND EXISTS(SELECT FROM swipe_decision WHERE actor_id=$2 AND target_id=$1)"
        )
        .bind(b)
        .bind(a)
        .fetch_one(&mut *c)
        .await?
    );
    let mut tx = c.begin().await?;
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT fct_publish_legal_document($1,$2,$3,600000,'terms_of_service_acceptance','ed-461bf4a8317f3da040fcc2ac2f0e491e16523165','ed-b89d1e3b545e587183157cd753756c2fa337230a',NULL,'DPO-4')")
        .bind(admin).bind(sid).bind(key).fetch_one(&mut *tx).await?,"published");
    let pending = swipes.record(actor(b), a, SwipeDecision::Like);
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut pending)
            .await
            .is_err()
    );
    tx.commit().await?;
    assert_eq!(pending.await, Err(DiscoveryStoreError::NotReady));
    assert!(sqlx::query_scalar::<_,bool>("SELECT NOT EXISTS(SELECT FROM match_init WHERE $1 IN(user1_id,user2_id)) AND NOT EXISTS(SELECT FROM swipe_decision WHERE actor_id=$1)").bind(b).fetch_one(&mut *c).await?);
    activity.close().await;
    Ok(())
}
