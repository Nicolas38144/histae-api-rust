use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use histae_api_rust::billing::domain::{BillingError, SubscriptionView};
use histae_api_rust::billing::service::BillingService;
use histae_api_rust::billing::store::{BillingStore, BillingStoreFuture};
use histae_api_rust::config::{
    Environment, JwtConfig, LimitPolicy, LocationPolicy, NativeFeedAdsConfig, SecretString,
    TrustProxy,
};
use histae_api_rust::discovery::cursor::FeedCursorCodec;
use histae_api_rust::discovery::domain::{
    DiscoveryCandidateRow, DiscoveryCursor, DiscoveryLocation, DiscoveryStatusRow, RecordedSwipe,
    SwipeDecision, SwipeRecord,
};
use histae_api_rust::discovery::http::{DiscoveryHttpState, routes};
use histae_api_rust::discovery::service::{DiscoveryError, DiscoveryService};
use histae_api_rust::discovery::store::{
    DiscoveryRepository, DiscoveryStoreError, DiscoveryStoreFuture, SwipeStore,
};
use histae_api_rust::http::health::{DependencyProbe, ProbeFuture, Readiness};
use histae_api_rust::http::rate_limit::RateLimiter;
use histae_api_rust::http::router::{HttpState, build_router};
use histae_api_rust::identity::mobile::domain::{
    AccountRole, ActiveAccount, MobileSessionIdentity, MobileSessionRow, RotationOutcome,
    SessionCursor,
};
use histae_api_rust::identity::mobile::http::MobileAuthState;
use histae_api_rust::identity::mobile::service::MobileAuthService;
use histae_api_rust::identity::mobile::store::{MobileSessionStore, SessionStoreFuture};
use histae_api_rust::identity::mobile::tokens::{NewRefreshToken, TokenService};
use histae_api_rust::infra::postgres::DatabaseError;
use histae_api_rust::matches::domain::{MatchStatus, PublicMatch};
use histae_api_rust::matches::service::NoopMatchEventPublisher;
use histae_api_rust::profiles::domain::Sex;
use histae_api_rust::shared::clock::SystemClock;
use serde_json::{Value, json};
use time::OffsetDateTime;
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
struct AuthStore;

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
        Box::pin(async {
            Ok(Some(ActiveAccount {
                preferred_language: histae_api_rust::localization::Language::Fr,
                user_id: user_id(),
                role: AccountRole::User,
                is_banned: false,
                onboarding_complete: true,
            }))
        })
    }
}

#[derive(Clone)]
struct FakeRepository {
    paused: Arc<AtomicBool>,
    ready: bool,
    candidates: Vec<DiscoveryCandidateRow>,
}

impl DiscoveryRepository for FakeRepository {
    fn paused(&self, _: Uuid) -> DiscoveryStoreFuture<'_, bool> {
        Box::pin(async move { Ok(self.paused.load(Ordering::SeqCst)) })
    }
    fn set_paused(
        &self,
        _: histae_api_rust::identity::mobile::MobileActor,
        paused: bool,
    ) -> DiscoveryStoreFuture<'_, bool> {
        Box::pin(async move {
            self.paused.store(paused, Ordering::SeqCst);
            Ok(paused)
        })
    }

    fn status(&self, _user_id: Uuid) -> DiscoveryStoreFuture<'_, DiscoveryStatusRow> {
        let ready = self.ready;
        Box::pin(async move {
            let now = OffsetDateTime::now_utc();
            Ok(DiscoveryStatusRow {
                paused: self.paused.load(Ordering::SeqCst),
                has_profile: ready,
                has_sex: ready,
                has_approved_photo: ready,
                has_preferences: ready,
                has_sensitive_consent: ready,
                has_location_consent: ready,
                location: DiscoveryLocation::from_observation(
                    ready.then_some(now),
                    now,
                    ready,
                    LocationPolicy::default(),
                )
                .expect("valid observation deadline"),
            })
        })
    }

    fn is_ready(&self, _user_id: Uuid) -> DiscoveryStoreFuture<'_, bool> {
        let ready = self.ready && !self.paused.load(Ordering::SeqCst);
        Box::pin(async move { Ok(ready) })
    }

    fn candidate_batch(
        &self,
        _user_id: Uuid,
        limit: u32,
        cursor: Option<DiscoveryCursor>,
        target_id: Option<Uuid>,
    ) -> DiscoveryStoreFuture<'_, Vec<DiscoveryCandidateRow>> {
        let candidates = self.candidates.clone();
        Box::pin(async move {
            Ok(candidates
                .into_iter()
                .filter(|candidate| {
                    target_id.is_none_or(|target| candidate.user_id == target)
                        && cursor.is_none_or(|cursor| {
                            (candidate.distance_km, candidate.user_id)
                                > (cursor.distance_km, cursor.id)
                        })
                })
                .take(limit as usize)
                .collect())
        })
    }
}

#[derive(Clone, Default)]
struct FakeSwipes {
    repository: Option<FakeRepository>,
    fail_once: Arc<AtomicBool>,
    rows: Arc<Mutex<HashMap<(Uuid, Uuid), SwipeDecision>>>,
}

impl SwipeStore for FakeSwipes {
    fn record(
        &self,
        actor: histae_api_rust::identity::mobile::MobileActor,
        target_id: Uuid,
        decision: SwipeDecision,
    ) -> DiscoveryStoreFuture<'_, RecordedSwipe> {
        let actor_id = actor.user_id;
        Box::pin(async move {
            if let Some(repository) = &self.repository {
                if !repository.is_ready(actor_id).await? {
                    return Err(DiscoveryStoreError::NotReady);
                }
                if repository
                    .candidate_batch(actor_id, 1, None, Some(target_id))
                    .await?
                    .is_empty()
                {
                    return Err(DiscoveryStoreError::CandidateNotFound);
                }
            }
            let mut rows = self
                .rows
                .lock()
                .map_err(|_| DiscoveryStoreError::InvalidStoredData)?;
            let existing = rows.get(&(actor_id, target_id)).copied();
            let matched = if decision == SwipeDecision::Like
                && existing != Some(SwipeDecision::Pass)
                && rows.get(&(target_id, actor_id)) == Some(&SwipeDecision::Like)
            {
                if self.fail_once.swap(false, Ordering::SeqCst) {
                    return Err(DiscoveryStoreError::Database(DatabaseError::QueryFailed));
                }
                let now = OffsetDateTime::now_utc();
                Some((
                    PublicMatch {
                        id: Uuid::new_v4(),
                        user1_id: actor_id.min(target_id),
                        user2_id: actor_id.max(target_id),
                        status: MatchStatus::Active,
                        archived: false,
                        inactivity_expires_at: None,
                        expires_at: histae_api_rust::shared::datetime::rfc3339(now),
                        purge_after: None,
                        created_at: histae_api_rust::shared::datetime::rfc3339(now),
                        last_message_at: None,
                    },
                    existing.is_none(),
                ))
            } else {
                None
            };
            rows.entry((actor_id, target_id)).or_insert(decision);
            Ok(RecordedSwipe {
                created: existing.is_none(),
                decision: existing.unwrap_or(decision),
                matched,
            })
        })
    }

    fn find(
        &self,
        actor_id: Uuid,
        target_id: Uuid,
    ) -> DiscoveryStoreFuture<'_, Option<SwipeRecord>> {
        Box::pin(async move {
            let rows = self
                .rows
                .lock()
                .map_err(|_| DiscoveryStoreError::InvalidStoredData)?;
            Ok(rows
                .get(&(actor_id, target_id))
                .map(|decision| SwipeRecord {
                    actor_id,
                    target_id,
                    decision: *decision,
                    swiped_at: OffsetDateTime::now_utc(),
                }))
        })
    }

    fn swiped_target_ids(
        &self,
        actor_id: Uuid,
        target_ids: Vec<Uuid>,
    ) -> DiscoveryStoreFuture<'_, HashSet<Uuid>> {
        Box::pin(async move {
            let rows = self
                .rows
                .lock()
                .map_err(|_| DiscoveryStoreError::InvalidStoredData)?;
            Ok(target_ids
                .into_iter()
                .filter(|target| rows.contains_key(&(actor_id, *target)))
                .collect())
        })
    }
}

fn cursor_codec() -> FeedCursorCodec {
    FeedCursorCodec::new(
        &SecretString::new("cursor-key-for-discovery-tests".repeat(2)),
        Arc::new(SystemClock),
    )
    .expect("cursor codec")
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

fn candidate(id: Uuid, distance_km: f64) -> DiscoveryCandidateRow {
    DiscoveryCandidateRow {
        user_id: id,
        firstname: "Ariane".to_owned(),
        age: 30,
        sex: Sex::Female,
        bio: Some("Bio approuvée".to_owned()),
        distance_km,
        traits: vec!["Curieuse".to_owned()],
        profile_answers: Vec::new(),
    }
}

fn app(
    ready: bool,
    candidates: Vec<DiscoveryCandidateRow>,
    swipes: FakeSwipes,
) -> (axum::Router, String) {
    app_with_pause(ready, candidates, swipes, Arc::new(AtomicBool::new(false)))
}

fn app_with_pause(
    ready: bool,
    candidates: Vec<DiscoveryCandidateRow>,
    swipes: FakeSwipes,
    paused: Arc<AtomicBool>,
) -> (axum::Router, String) {
    app_with_feed_ads(ready, candidates, swipes, paused, None)
}

fn app_with_feed_ads(
    ready: bool,
    candidates: Vec<DiscoveryCandidateRow>,
    swipes: FakeSwipes,
    paused: Arc<AtomicBool>,
    billing: Option<Result<Option<SubscriptionView>, BillingError>>,
) -> (axum::Router, String) {
    replica(
        FakeRepository {
            paused,
            ready,
            candidates,
        },
        swipes,
        billing,
        jwt_config(),
        cursor_codec(),
    )
}

fn replica(
    repository: FakeRepository,
    swipes: FakeSwipes,
    billing: Option<Result<Option<SubscriptionView>, BillingError>>,
    jwt: JwtConfig,
    cursors: FeedCursorCodec,
) -> (axum::Router, String) {
    let tokens = TokenService::new(jwt);
    let auth = MobileAuthService::new(tokens.clone(), Arc::new(AuthStore));
    let limiter = RateLimiter::memory(&SecretString::new(
        "rate-limit-secret-0123456789abcdef".to_owned(),
    ));
    let policy = LimitPolicy {
        max: 100,
        window: Duration::from_secs(60),
    };
    let auth_state = MobileAuthState::new(auth, limiter.clone(), policy.clone());
    let service = DiscoveryService::new(
        Arc::new(repository.clone()),
        Arc::new(FakeSwipes {
            repository: Some(repository),
            ..swipes
        }),
        Arc::new(NoopMatchEventPublisher),
        cursors,
    );
    let mut discovery_state =
        DiscoveryHttpState::new(service, limiter.clone(), policy.clone(), policy.clone());
    if let Some(billing) = billing {
        discovery_state = discovery_state.with_native_ads(
            Arc::new(BillingService::new(
                Arc::new(FakeBilling(billing)),
                Arc::new(SystemClock),
            )),
            Some(NativeFeedAdsConfig {
                android_ad_unit: Some("ca-app-pub-3940256099942544/2247696110".to_owned()),
                ios_ad_unit: None,
            }),
        );
    }
    let readiness = Readiness::new(Arc::new(Probe), Arc::new(Probe), Arc::new(Probe));
    let http_state = HttpState::new(
        readiness,
        Environment::Test,
        &TrustProxy::Disabled,
        &[],
        limiter,
        policy,
    )
    .unwrap_or_else(|_| unreachable!());
    let token = tokens
        .access_token(user_id(), session_id())
        .unwrap_or_else(|_| unreachable!());
    (
        build_router(routes(discovery_state, auth_state), http_state),
        token,
    )
}

struct FakeBilling(Result<Option<SubscriptionView>, BillingError>);

impl BillingStore for FakeBilling {
    fn effective_subscription_for_user(
        &self,
        _: Uuid,
        _: OffsetDateTime,
    ) -> BillingStoreFuture<'_, Option<SubscriptionView>> {
        Box::pin(async { self.0.clone() })
    }
}

async fn json_response(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap_or_else(|_| unreachable!());
    serde_json::from_slice(&bytes).unwrap_or_else(|_| unreachable!())
}

#[tokio::test]
async fn requires_mobile_authentication() {
    let (app, _) = app(true, Vec::new(), FakeSwipes::default());
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/feed")
                .body(Body::empty())
                .unwrap_or_else(|_| unreachable!()),
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_response(response).await,
        json!({"error":{"code":"authentication_required","message":"A valid Bearer Authorization header is required."}})
    );
}

#[tokio::test]
async fn exposes_status_feed_and_created_swipe_contracts() {
    let target = Uuid::new_v4();
    let (app, token) = app(
        true,
        vec![candidate(target, 1.23456)],
        FakeSwipes::default(),
    );
    let status_response = app
        .clone()
        .oneshot(authenticated(
            "/api/users/me/discovery-status",
            "GET",
            &token,
            None,
        ))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(status_response.status(), StatusCode::OK);
    assert_eq!(json_response(status_response).await["ready"], true);

    let feed_response = app
        .clone()
        .oneshot(authenticated("/api/feed?limit=1", "GET", &token, None))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(feed_response.status(), StatusCode::OK);
    let feed = json_response(feed_response).await;
    assert_eq!(feed["profiles"][0]["user_id"], target.to_string());
    assert_eq!(feed["profiles"][0]["distance_km"], 5.0);
    assert!(feed.get("native_ad").is_none());

    let swipe_response = app
        .oneshot(authenticated(
            "/api/swipes",
            "POST",
            &token,
            Some(json!({"target_user_id":target,"decision":"like"})),
        ))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(swipe_response.status(), StatusCode::CREATED);
    assert_eq!(
        json_response(swipe_response).await,
        json!({"decision":"like","matched":false})
    );
}

#[tokio::test]
async fn native_ad_metadata_requires_a_confirmed_free_subscription() {
    let premium = SubscriptionView {
        plan: "premium",
        access_granted: true,
        ..SubscriptionView::free()
    };
    for (subscription, eligible) in [
        (Ok(None), true),
        (Ok(Some(premium)), false),
        (Err(BillingError::InvalidStoredData), false),
    ] {
        let (app, token) = app_with_feed_ads(
            true,
            vec![candidate(Uuid::new_v4(), 1.23456)],
            FakeSwipes::default(),
            Arc::new(AtomicBool::new(false)),
            Some(subscription),
        );
        let response = app
            .oneshot(authenticated("/api/feed", "GET", &token, None))
            .await
            .expect("feed response");
        assert_eq!(response.status(), StatusCode::OK);
        let feed = json_response(response).await;
        if eligible {
            assert_eq!(
                feed["native_ad"],
                json!({
                    "every_profiles": 15,
                    "android_ad_unit": "ca-app-pub-3940256099942544/2247696110"
                })
            );
        } else {
            assert!(feed.get("native_ad").is_none());
        }
        assert_eq!(feed["profiles"].as_array().expect("profiles").len(), 1);
    }
}

#[tokio::test]
async fn encrypted_feed_cursors_paginate_without_exposing_precise_distances() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let (app, token) = app(
        true,
        vec![candidate(first, 1.23456), candidate(second, 1.23459)],
        FakeSwipes::default(),
    );
    let response = app
        .clone()
        .oneshot(authenticated("/api/feed?limit=1", "GET", &token, None))
        .await
        .expect("first page");
    assert_eq!(response.status(), StatusCode::OK);
    let page = json_response(response).await;
    assert_eq!(page["profiles"][0]["user_id"], first.to_string());
    assert_eq!(page["profiles"][0]["distance_km"], 5.0);
    let cursor = page["next_cursor"].as_str().expect("next cursor");
    let decoded = URL_SAFE_NO_PAD.decode(cursor).expect("base64");
    assert!(serde_json::from_slice::<Value>(&decoded).is_err());

    let response = app
        .clone()
        .oneshot(authenticated(
            &format!("/api/feed?limit=1&cursor={cursor}"),
            "GET",
            &token,
            None,
        ))
        .await
        .expect("second page");
    assert_eq!(response.status(), StatusCode::OK);
    let next = json_response(response).await;
    assert_eq!(next["profiles"][0]["user_id"], second.to_string());
    assert_eq!(next["profiles"][0]["distance_km"], 5.0);
    assert!(next["next_cursor"].is_null());

    let mut modified = decoded;
    *modified.last_mut().expect("tag") ^= 1;
    let response = app
        .oneshot(authenticated(
            &format!("/api/feed?cursor={}", URL_SAFE_NO_PAD.encode(modified)),
            "GET",
            &token,
            None,
        ))
        .await
        .expect("tampered cursor");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_response(response).await["error"]["code"],
        "invalid_cursor"
    );
}

#[tokio::test]
async fn rejects_invalid_payload_missing_candidate_and_immutable_change() {
    let target = Uuid::new_v4();
    let swipes = FakeSwipes::default();
    swipes
        .rows
        .lock()
        .unwrap_or_else(|_| unreachable!())
        .insert((user_id(), target), SwipeDecision::Pass);
    let (app, token) = app(true, vec![candidate(target, 1.0)], swipes);

    let invalid = app
        .clone()
        .oneshot(authenticated(
            "/api/swipes",
            "POST",
            &token,
            Some(json!({"target_user_id":"bad","decision":"super-like"})),
        ))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_response(invalid).await["error"]["code"],
        "invalid_swipe_payload"
    );

    let conflict = app
        .clone()
        .oneshot(authenticated(
            "/api/swipes",
            "POST",
            &token,
            Some(json!({"target_user_id":target,"decision":"like"})),
        ))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_response(conflict).await["error"]["code"],
        "swipe_already_recorded"
    );

    let missing = Uuid::new_v4();
    let missing_response = app
        .oneshot(authenticated(
            "/api/swipes",
            "POST",
            &token,
            Some(json!({"target_user_id":missing,"decision":"like"})),
        ))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(missing_response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_response(missing_response).await["error"]["code"],
        "discovery_candidate_not_found"
    );
}

#[tokio::test]
async fn rejects_discovery_when_prerequisites_are_missing() {
    let (app, token) = app(false, Vec::new(), FakeSwipes::default());
    let status_response = app
        .clone()
        .oneshot(authenticated(
            "/api/users/me/discovery-status",
            "GET",
            &token,
            None,
        ))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(status_response.status(), StatusCode::OK);
    assert_eq!(
        json_response(status_response).await["required_actions"],
        json!([
            "profile",
            "preferences",
            "photo",
            "sensitive_data_consent",
            "location_consent",
            "fresh_presence"
        ])
    );

    let response = app
        .oneshot(authenticated("/api/feed", "GET", &token, None))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_response(response).await["error"]["code"],
        "discovery_not_ready"
    );
}

#[tokio::test]
async fn adaptive_feed_refills_after_concurrent_swipes_without_skipping_pages() {
    let rows: Vec<_> = (0..160)
        .map(|index| candidate(Uuid::new_v4(), 1.0 + index as f64 * 0.001))
        .collect();
    let swipes = FakeSwipes::default();
    for row in &rows[..100] {
        swipes
            .rows
            .lock()
            .expect("swipes")
            .insert((user_id(), row.user_id), SwipeDecision::Pass);
    }
    // The repository deliberately returns these rows: they represent decisions
    // committed after its snapshot and caught by the service's recheck.
    let service = DiscoveryService::new(
        Arc::new(FakeRepository {
            paused: Arc::new(AtomicBool::new(false)),
            ready: true,
            candidates: rows.clone(),
        }),
        Arc::new(swipes),
        Arc::new(NoopMatchEventPublisher),
        cursor_codec(),
    );
    let mut cursor = None;
    let mut actual = Vec::new();
    for _ in 0..5 {
        let page = service
            .feed(user_id(), 20, cursor.as_deref())
            .await
            .expect("feed");
        actual.extend(page.profiles.iter().map(|row| row.user_id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        actual,
        rows[100..]
            .iter()
            .map(|row| row.user_id)
            .collect::<Vec<_>>()
    );
    assert!(cursor.is_none());
}

#[tokio::test]
async fn unready_feed_keeps_precedence_over_an_invalid_cursor() {
    let service = DiscoveryService::new(
        Arc::new(FakeRepository {
            paused: Arc::new(AtomicBool::new(false)),
            ready: false,
            candidates: vec![],
        }),
        Arc::new(FakeSwipes::default()),
        Arc::new(NoopMatchEventPublisher),
        cursor_codec(),
    );
    assert_eq!(
        service.feed(user_id(), 20, Some("invalid")).await,
        Err(DiscoveryError::NotReady)
    );
}

struct FailedCombinedRepository {
    readiness_failed: bool,
}

impl DiscoveryRepository for FailedCombinedRepository {
    fn paused(&self, _: Uuid) -> DiscoveryStoreFuture<'_, bool> {
        Box::pin(async { Err(DatabaseError::QueryFailed.into()) })
    }
    fn set_paused(
        &self,
        _: histae_api_rust::identity::mobile::MobileActor,
        _: bool,
    ) -> DiscoveryStoreFuture<'_, bool> {
        Box::pin(async { Err(DatabaseError::QueryFailed.into()) })
    }

    fn feed_batch(
        &self,
        _: Uuid,
        _: u32,
        _: Option<DiscoveryCursor>,
    ) -> DiscoveryStoreFuture<'_, histae_api_rust::discovery::domain::DiscoveryBatch> {
        Box::pin(async { Err(DatabaseError::QueryFailed.into()) })
    }

    fn status(&self, _: Uuid) -> DiscoveryStoreFuture<'_, DiscoveryStatusRow> {
        Box::pin(async { Err(DatabaseError::QueryFailed.into()) })
    }

    fn is_ready(&self, _: Uuid) -> DiscoveryStoreFuture<'_, bool> {
        Box::pin(async move {
            if self.readiness_failed {
                Err(DatabaseError::QueryFailed.into())
            } else {
                Ok(true)
            }
        })
    }

    fn candidate_batch(
        &self,
        _: Uuid,
        _: u32,
        _: Option<DiscoveryCursor>,
        _: Option<Uuid>,
    ) -> DiscoveryStoreFuture<'_, Vec<DiscoveryCandidateRow>> {
        Box::pin(async { Err(DatabaseError::QueryFailed.into()) })
    }
}

#[tokio::test]
async fn combined_feed_preserves_readiness_and_candidate_failure_categories() {
    for (readiness_failed, expected) in [
        (false, DiscoveryError::Unavailable),
        (true, DiscoveryError::Database(DatabaseError::QueryFailed)),
    ] {
        let service = DiscoveryService::new(
            Arc::new(FailedCombinedRepository { readiness_failed }),
            Arc::new(FakeSwipes::default()),
            Arc::new(NoopMatchEventPublisher),
            cursor_codec(),
        );
        assert_eq!(service.feed(user_id(), 20, None).await, Err(expected));
    }
}

#[tokio::test]
async fn identical_like_replay_recovers_after_match_creation_failure() {
    let target = Uuid::new_v4();
    let swipes = FakeSwipes::default();
    swipes
        .rows
        .lock()
        .unwrap_or_else(|_| unreachable!())
        .insert((target, user_id()), SwipeDecision::Like);
    swipes.fail_once.store(true, Ordering::SeqCst);
    let service = DiscoveryService::new(
        Arc::new(FakeRepository {
            paused: Arc::new(AtomicBool::new(false)),
            ready: true,
            candidates: vec![candidate(target, 1.0)],
        }),
        Arc::new(swipes.clone()),
        Arc::new(NoopMatchEventPublisher),
        cursor_codec(),
    );

    let first = service
        .swipe(
            histae_api_rust::identity::mobile::MobileActor {
                user_id: user_id(),
                session_id: Uuid::new_v4(),
                access_expires_at_seconds: u64::MAX,
            },
            target,
            SwipeDecision::Like,
        )
        .await;
    assert!(matches!(first, Err(DiscoveryError::Unavailable)));
    assert!(
        !swipes
            .rows
            .lock()
            .unwrap()
            .contains_key(&(user_id(), target))
    );

    let replay = service
        .swipe(
            histae_api_rust::identity::mobile::MobileActor {
                user_id: user_id(),
                session_id: Uuid::new_v4(),
                access_expires_at_seconds: u64::MAX,
            },
            target,
            SwipeDecision::Like,
        )
        .await
        .unwrap_or_else(|_| unreachable!());
    assert!(replay.matched);
    assert!(replay.r#match.is_some());
}

fn authenticated(uri: &str, method: &str, token: &str, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .unwrap_or_else(|_| unreachable!())
}

#[tokio::test]
async fn discovery_pause_is_authenticated_persistent_and_blocks_new_discovery() {
    let target = Uuid::new_v4();
    let paused = Arc::new(AtomicBool::new(false));
    let (app, token) = app_with_pause(
        true,
        vec![candidate(target, 1.0)],
        FakeSwipes::default(),
        paused.clone(),
    );
    let route = "/api/users/me/discovery-settings";
    let response = app
        .clone()
        .oneshot(authenticated(route, "GET", &token, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_response(response).await, json!({"paused": false}));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(route)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"paused":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(!paused.load(Ordering::SeqCst));
    for invalid in [
        json!({}),
        json!({"paused": null}),
        json!({"paused": "true"}),
        json!({"paused": true, "user_id": target}),
    ] {
        let response = app
            .clone()
            .oneshot(authenticated(route, "PATCH", &token, Some(invalid)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!paused.load(Ordering::SeqCst));
    }
    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(authenticated(
                route,
                "PATCH",
                &token,
                Some(json!({"paused": true})),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_response(response).await, json!({"paused": true}));
    }
    let response = app
        .clone()
        .oneshot(authenticated(
            "/api/users/me/discovery-status",
            "GET",
            &token,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        json_response(response).await["required_actions"],
        json!(["resume_discovery"])
    );
    for (route, method, body) in [
        ("/api/feed", "GET", None),
        (
            "/api/swipes",
            "POST",
            Some(json!({"target_user_id": target, "decision": "like"})),
        ),
    ] {
        let response = app
            .clone()
            .oneshot(authenticated(route, method, &token, body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_response(response).await["error"]["code"],
            "discovery_not_ready"
        );
    }
    let response = app
        .clone()
        .oneshot(authenticated(
            route,
            "PATCH",
            &token,
            Some(json!({"paused": false})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .oneshot(authenticated("/api/feed", "GET", &token, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_response(response).await["profiles"][0]["user_id"],
        target.to_string()
    );
}

fn bounded_feed(rows: Vec<DiscoveryCandidateRow>, swipes: FakeSwipes) -> DiscoveryService {
    DiscoveryService::new(
        Arc::new(FakeRepository {
            paused: Arc::new(AtomicBool::new(false)),
            ready: true,
            candidates: rows,
        }),
        Arc::new(swipes),
        Arc::new(NoopMatchEventPublisher),
        cursor_codec(),
    )
}

// At Flutter's limit of 20, each page scans 21 + 42 + 4 × 84 candidates.
const MOBILE_PAGE_BUDGET: usize = 21 + 42 + 4 * 84;

fn two_empty_pages() -> (FakeRepository, FakeSwipes, Uuid) {
    // Model swipes committed between selection and the second read of each batch.
    const EXCLUDED: usize = 2 * MOBILE_PAGE_BUDGET;
    let candidates: Vec<_> = (0..=EXCLUDED as u32)
        .map(|i| candidate(Uuid::new_v4(), 1.0 + f64::from(i) * 0.001))
        .collect();
    let expected = candidates.last().unwrap().user_id;
    let swipes = FakeSwipes::default();
    swipes.rows.lock().unwrap().extend(
        candidates[..EXCLUDED]
            .iter()
            .map(|row| ((user_id(), row.user_id), SwipeDecision::Pass)),
    );
    let repository = FakeRepository {
        paused: Arc::new(AtomicBool::new(false)),
        ready: true,
        candidates,
    };
    (repository, swipes, expected)
}

#[tokio::test]
async fn mobile_feed_resumes_empty_pages_across_replicas_and_key_rotations() {
    let (repository, swipes, expected) = two_empty_pages();
    let instance = |jwt, cursors| replica(repository.clone(), swipes.clone(), None, jwt, cursors);
    let (first, token) = instance(jwt_config(), cursor_codec());
    let (second, _) = instance(jwt_config(), cursor_codec());
    let new_secret = SecretString::new("rotated-jwt-for-discovery-tests".repeat(2));
    let rotated = JwtConfig {
        secret: new_secret.clone(),
        active_kid: "secondary".to_owned(),
        verification_keys: BTreeMap::from([("secondary".to_owned(), new_secret)]),
        ..jwt_config()
    };
    let (after_jwt, new_token) = instance(rotated, cursor_codec());
    let (after_cursor, _) = instance(
        jwt_config(),
        FeedCursorCodec::new(
            &SecretString::new("rotated-feed-key-for-tests".repeat(2)),
            Arc::new(SystemClock),
        )
        .unwrap(),
    );

    let mut uri = "/api/feed?limit=20".to_owned();
    for (index, router) in [first, second].into_iter().enumerate() {
        let response = router
            .oneshot(authenticated(&uri, "GET", &token, None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page = json_response(response).await;
        assert_eq!(page["profiles"], json!([]));
        let cursor = page["next_cursor"].as_str().unwrap();
        let boundary = cursor_codec()
            .decode(user_id(), Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            boundary.id,
            repository.candidates[(index + 1) * MOBILE_PAGE_BUDGET - 1].user_id
        );
        uri = format!("/api/feed?limit=20&cursor={cursor}");
    }
    let old_auth = after_jwt
        .clone()
        .oneshot(authenticated(&uri, "GET", &token, None))
        .await
        .unwrap();
    assert_eq!(old_auth.status(), StatusCode::UNAUTHORIZED);
    let response = after_jwt
        .oneshot(authenticated(&uri, "GET", &new_token, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let last = json_response(response).await;
    assert_eq!(last["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(last["profiles"][0]["user_id"], expected.to_string());
    assert!(last["next_cursor"].is_null());

    let invalid = after_cursor
        .oneshot(authenticated(&uri, "GET", &token, None))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_response(invalid).await["error"]["code"],
        "invalid_cursor"
    );
}

#[tokio::test]
#[ignore = "requires the prepared Flutter checkout in the release contracts workflow"]
async fn flutter_follows_empty_feed_pages() {
    let (repository, swipes, expected) = two_empty_pages();
    let (router, token) = replica(repository, swipes, None, jwt_config(), cursor_codec());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let status = tokio::process::Command::new("flutter")
        .current_dir(std::env::var_os("HISTAE_TEST_APP_DIR").expect("temporary Flutter checkout"))
        .env("HISTAE_TEST_FEED_PORT", port.to_string())
        .env("HISTAE_TEST_FEED_TOKEN", token)
        .env("HISTAE_TEST_FEED_EXPECTED", expected.to_string())
        .args(["test", "--no-pub", "test/feed_pages_test.dart"])
        .kill_on_drop(true)
        .status()
        .await
        .expect("run Flutter contract");
    server.abort();
    assert!(status.success(), "Flutter feed contract failed");
}

#[tokio::test]
async fn empty_bounded_page_resumes_after_the_last_excluded_candidate() {
    // Limit one exhausts six batches (2, 4, 8, 16, 32, 50). Limit 100
    // reaches the candidate cap before the batch cap.
    for (limit, excluded) in [(1, 112), (100, 1024)] {
        let rows: Vec<_> = (0..=excluded)
            .map(|i| candidate(Uuid::new_v4(), 1.0 + f64::from(i) * 0.001))
            .collect();
        let swipes = FakeSwipes::default();
        for row in &rows[..excluded as usize] {
            swipes
                .rows
                .lock()
                .unwrap()
                .insert((user_id(), row.user_id), SwipeDecision::Pass);
        }
        let last = rows[excluded as usize].user_id;
        let boundary = rows[excluded as usize - 1].user_id;
        let service = bounded_feed(rows, swipes);
        let first = service.feed(user_id(), limit, None).await.unwrap();
        assert!(first.profiles.is_empty());
        let cursor = first.next_cursor.expect("scan budget exhausted");
        assert_eq!(
            cursor_codec()
                .decode(user_id(), Some(&cursor))
                .unwrap()
                .unwrap()
                .id,
            boundary
        );
        let next = service.feed(user_id(), limit, Some(&cursor)).await.unwrap();
        assert_eq!(next.profiles.len(), 1);
        assert_eq!(next.profiles[0].user_id, last);
        assert!(next.next_cursor.is_none());
    }
}

#[tokio::test]
async fn moving_rows_do_not_repeat_and_non_progressing_batches_are_rejected() {
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let service = bounded_feed(
        vec![
            candidate(first, 1.0),
            candidate(first, 1.5),
            candidate(second, 2.0),
        ],
        FakeSwipes::default(),
    );
    let page = service.feed(user_id(), 1, None).await.unwrap();
    assert_eq!(page.profiles[0].user_id, first);
    let cursor = page.next_cursor.unwrap();
    let page = service.feed(user_id(), 1, Some(&cursor)).await.unwrap();
    assert_eq!(page.profiles[0].user_id, second);
    assert!(page.next_cursor.is_none());
    let service = bounded_feed(
        vec![candidate(first, 1.0), candidate(first, 1.0)],
        FakeSwipes::default(),
    );
    assert_eq!(
        service.feed(user_id(), 1, None).await,
        Err(DiscoveryError::Unavailable)
    );
}
