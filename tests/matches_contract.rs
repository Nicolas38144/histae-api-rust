#[path = "support/match_actor.rs"]
mod match_actor;
use histae_api_rust::matches::store::MatchActor;
use match_actor::actor;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use chrono::{DateTime, TimeZone as _, Utc};
use histae_api_rust::config::{Environment, JwtConfig, LimitPolicy, SecretString, TrustProxy};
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
use histae_api_rust::matches::domain::{
    ContinuationResult, CursorMessageRow, EffectivePlan, LastMessageRow, MatchCommandResult,
    MatchEnd, MatchRecord, MatchStatus, MessageCreation, MessageCreationResult, MessageRead,
    MessageRecord, PageCursor, PhotoRevealConsent, UserMatchRow,
};
use histae_api_rust::matches::http::{MatchHttpState, routes};
use histae_api_rust::matches::service::{MatchService, NoopMatchEventPublisher};
use histae_api_rust::matches::store::{
    MatchMessageStore, MatchStore, MatchStoreError, MatchStoreFuture,
};
use histae_api_rust::profiles::domain::Sex;
use histae_api_rust::profiles::service::{ProfilePhotoUrlFuture, ProfilePhotoUrlProvider};
use histae_api_rust::shared::clock::Clock;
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
struct AuthStore {
    account: ActiveAccount,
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
        _terms_version: Arc<str>,
        _privacy_version: Arc<str>,
    ) -> SessionStoreFuture<'_, Option<ActiveAccount>> {
        let account = self.account.clone();
        Box::pin(async move { Ok(Some(account)) })
    }
}

#[derive(Clone)]
struct FakeMatchStore {
    state: Arc<Mutex<MatchState>>,
}

#[derive(Clone)]
struct MatchState {
    rows: Vec<UserMatchRow>,
    reveal: MatchCommandResult<bool>,
    continuation: ContinuationResult,
    plan: EffectivePlan,
    usage: i32,
    message_rows: Vec<CursorMessageRow>,
    message_creation: MessageCreationResult,
    single_read: MatchCommandResult<Option<MessageRead>>,
    through_read: MatchCommandResult<Option<MessageRead>>,
    created_content: Option<String>,
    created_message_id: Option<Uuid>,
    created_key: Option<Uuid>,
    calls: usize,
}

impl FakeMatchStore {
    fn new(row: UserMatchRow) -> Self {
        let message = MessageRecord {
            id: Uuid::new_v4(),
            match_id: row.record.id,
            sender_id: row.other_user_id,
            content: "Bonjour".to_owned(),
            created_at: row.record.created_at,
            read_at: None,
        };
        let participants = [row.record.user1_id, row.record.user2_id];
        Self {
            state: Arc::new(Mutex::new(MatchState {
                rows: vec![row],
                reveal: MatchCommandResult::Available(false),
                continuation: ContinuationResult::Pending,
                plan: EffectivePlan {
                    plan: "free".to_owned(),
                    weekly_credits: Some(2),
                },
                usage: 1,
                message_rows: vec![CursorMessageRow {
                    message: message.clone(),
                    cursor_at: "2030-01-01T12:00:00.000000Z".to_owned(),
                }],
                message_creation: MessageCreationResult::Available(MessageCreation {
                    message: message.clone(),
                    participant_ids: participants,
                    created: true,
                }),
                single_read: MatchCommandResult::Available(Some(MessageRead {
                    updated_count: 1,
                    participant_ids: participants,
                    read_through_message_id: message.id,
                })),
                through_read: MatchCommandResult::Available(Some(MessageRead {
                    updated_count: 3,
                    participant_ids: participants,
                    read_through_message_id: message.id,
                })),
                created_content: None,
                created_message_id: None,
                created_key: None,
                calls: 0,
            })),
        }
    }

    fn calls(&self) -> usize {
        self.state.lock().expect("match state").calls
    }
}

impl MatchStore for FakeMatchStore {
    fn create(&self, _record: MatchRecord) -> MatchStoreFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn find_by_pair(
        &self,
        _user1_id: Uuid,
        _user2_id: Uuid,
    ) -> MatchStoreFuture<'_, Option<MatchRecord>> {
        Box::pin(async { Ok(None) })
    }

    fn list_for_user(
        &self,
        _user_id: Uuid,
        _limit: u32,
        _offset: u32,
        _cursor: Option<PageCursor>,
    ) -> MatchStoreFuture<'_, Vec<UserMatchRow>> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            Ok(state.rows.clone())
        })
    }

    fn record_reveal(
        &self,
        _match_id: Uuid,
        _actor: MatchActor,
        consent: PhotoRevealConsent,
    ) -> MatchStoreFuture<'_, MatchCommandResult<bool>> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            Ok(match state.reveal.clone() {
                MatchCommandResult::Available(value) => {
                    MatchCommandResult::Available(consent.is_granted() && value)
                }
                MatchCommandResult::Unavailable(reason) => MatchCommandResult::Unavailable(reason),
            })
        })
    }

    fn record_end(
        &self,
        match_id: Uuid,
        actor: MatchActor,
    ) -> MatchStoreFuture<'_, Option<MatchEnd>> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            let Some(row) = state.rows.iter_mut().find(|row| {
                row.record.id == match_id
                    && [row.record.user1_id, row.record.user2_id].contains(&actor.user_id)
            }) else {
                return Ok(None);
            };
            let changed = row.record.status != MatchStatus::Ended;
            row.record.status = MatchStatus::Ended;
            Ok(Some(MatchEnd {
                participant_ids: [row.record.user1_id, row.record.user2_id],
                changed,
            }))
        })
    }

    fn participant_ids(
        &self,
        match_id: Uuid,
        user_id: Uuid,
    ) -> MatchStoreFuture<'_, Option<[Uuid; 2]>> {
        Box::pin(async move {
            let state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            Ok(state
                .rows
                .iter()
                .find(|row| {
                    row.record.id == match_id
                        && [row.record.user1_id, row.record.user2_id].contains(&user_id)
                })
                .map(|row| [row.record.user1_id, row.record.user2_id]))
        })
    }

    fn quota_snapshot(
        &self,
        _user_id: Uuid,
        _now: DateTime<Utc>,
    ) -> MatchStoreFuture<'_, histae_api_rust::matches::domain::ContinuationQuota> {
        Box::pin(async move {
            let state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            let free = state
                .plan
                .weekly_credits
                .map(|limit| (i32::from(limit) - state.usage).max(0))
                .unwrap_or(0);
            Ok(histae_api_rust::matches::domain::ContinuationQuota {
                plan: state.plan.plan.clone(),
                used: state.usage,
                weekly_limit: state.plan.weekly_credits.map(|_| 5),
                remaining: state.plan.weekly_credits.map(|_| free),
                weekly_credits: i32::from(state.plan.weekly_credits.unwrap_or(0)),
                free_remaining: free,
                advertising_balance: 0,
                advertising_remaining: 0,
                reserved: 0,
                advertising_stock_limit: 3,
            })
        })
    }

    fn record_continuation(
        &self,
        _match_id: Uuid,
        _actor: MatchActor,
        _credit_cost: i32,
    ) -> MatchStoreFuture<'_, ContinuationResult> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            Ok(state.continuation)
        })
    }
}

impl MatchMessageStore for FakeMatchStore {
    fn messages_for_user(
        &self,
        _match_id: Uuid,
        _actor: MatchActor,
        _limit: u32,
        _offset: u32,
        _cursor: Option<PageCursor>,
    ) -> MatchStoreFuture<'_, MatchCommandResult<Vec<CursorMessageRow>>> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            Ok(MatchCommandResult::Available(state.message_rows.clone()))
        })
    }

    fn create_message(
        &self,
        message_id: Uuid,
        _match_id: Uuid,
        _actor: MatchActor,
        content: String,
        idempotency_key: Uuid,
    ) -> MatchStoreFuture<'_, MessageCreationResult> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            state.created_content = Some(content);
            state.created_message_id = Some(message_id);
            state.created_key = Some(idempotency_key);
            Ok(state.message_creation.clone())
        })
    }

    fn mark_message_read(
        &self,
        _match_id: Uuid,
        _message_id: Uuid,
        _actor: MatchActor,
    ) -> MatchStoreFuture<'_, MatchCommandResult<Option<MessageRead>>> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            Ok(state.single_read.clone())
        })
    }

    fn mark_messages_read_through(
        &self,
        _match_id: Uuid,
        _message_id: Uuid,
        _actor: MatchActor,
    ) -> MatchStoreFuture<'_, MatchCommandResult<Option<MessageRead>>> {
        Box::pin(async move {
            let mut state = self
                .state
                .lock()
                .map_err(|_| MatchStoreError::Database(DatabaseError::QueryFailed))?;
            state.calls += 1;
            Ok(state.through_read.clone())
        })
    }
}

#[derive(Clone)]
struct PhotoUrls;

impl ProfilePhotoUrlProvider for PhotoUrls {
    fn url_for_key(&self, object_key: Option<String>) -> ProfilePhotoUrlFuture<'_> {
        Box::pin(async move { Ok(object_key.map(|key| format!("https://photos.invalid/{key}"))) })
    }
}

#[derive(Clone, Copy)]
struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

fn row() -> UserMatchRow {
    let match_id = Uuid::new_v4();
    let other_user_id = Uuid::new_v4();
    let message_id = Uuid::new_v4();
    let created_at = Utc
        .with_ymd_and_hms(2030, 1, 1, 12, 0, 0)
        .single()
        .expect("date");
    UserMatchRow {
        record: MatchRecord {
            id: match_id,
            user1_id: user_id().min(other_user_id),
            user2_id: user_id().max(other_user_id),
            status: MatchStatus::Active,
            expires_at: Utc
                .with_ymd_and_hms(2030, 1, 2, 12, 0, 0)
                .single()
                .expect("date"),
            purge_after: None,
            continuation_initiator_id: None,
            created_at,
            last_message_at: Some(created_at),
        },
        cursor_at: "2030-01-01T12:00:00.000000Z".to_owned(),
        other_user_id,
        other_firstname: "Ariane".to_owned(),
        other_age: 29,
        other_sex: Some(Sex::Female),
        other_bio: Some("Bio approved".to_owned()),
        other_photo: Some(format!(
            "profile-photos/{other_user_id}/{}.webp",
            Uuid::new_v4()
        )),
        other_traits: vec!["calm".to_owned()],
        other_profile_answers: vec![json!({
            "question_id": Uuid::new_v4(),
            "question": "A question?",
            "answer": "An approved answer",
            "position": 1
        })],
        my_revealed: true,
        photos_revealed: true,
        my_continued: false,
        unread_count: 1,
        last_message: Some(LastMessageRow {
            id: message_id,
            sender_id: other_user_id,
            content: "hello".to_owned(),
            created_at,
            read_at: None,
        }),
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

fn app(store: FakeMatchStore, onboarded: bool) -> (axum::Router, String) {
    app_with_message_limit(store, onboarded, 60)
}

fn app_with_message_limit(
    store: FakeMatchStore,
    onboarded: bool,
    message_limit: u64,
) -> (axum::Router, String) {
    let account = ActiveAccount {
        preferred_language: histae_api_rust::localization::Language::Fr,
        user_id: user_id(),
        role: AccountRole::User,
        is_banned: false,
        onboarding_complete: onboarded,
    };
    let tokens = TokenService::new(jwt_config());
    let auth_service = MobileAuthService::new(
        tokens.clone(),
        Arc::new(AuthStore { account }),
        "terms-v1".to_owned(),
        "privacy-v1".to_owned(),
    );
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
    .expect("HTTP state");
    let access_token = tokens
        .access_token(user_id(), session_id())
        .expect("access token");
    let clock = Utc
        .with_ymd_and_hms(2030, 1, 1, 12, 0, 0)
        .single()
        .expect("date");
    let service = MatchService::new(
        Arc::new(store.clone()),
        Arc::new(store),
        Arc::new(PhotoUrls),
        Arc::new(NoopMatchEventPublisher),
        Arc::new(FixedClock(clock)),
    );
    (
        build_router(
            routes(
                MatchHttpState::new(
                    service,
                    limiter,
                    LimitPolicy {
                        max: message_limit,
                        window: Duration::from_secs(60),
                    },
                ),
                auth_state,
            ),
            http_state,
        ),
        access_token,
    )
}

fn request(method: &str, uri: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if uri.ends_with("/continue") {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"credit_cost":1}"#))
            .expect("request")
    } else {
        builder.body(Body::empty()).expect("request")
    }
}

fn json_request(
    method: &str,
    uri: &str,
    token: Option<&str>,
    idempotency_key: Option<&str>,
    body: &str,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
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
async fn lists_the_exact_public_projection_and_signs_only_the_projected_photo() {
    let expected = row();
    let store = FakeMatchStore::new(expected.clone());
    let (app, token) = app(store, true);
    let response = app
        .oneshot(request("GET", "/api/matches/me", Some(&token)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let object_key = expected.other_photo.as_ref().expect("photo key");
    assert_eq!(
        json_body(response).await,
        json!({
            "matches": [{
                "id": expected.record.id,
                "status": "active",
                "archived": false,
                "expires_at": "2030-01-02T12:00:00.000Z",
                "created_at": "2030-01-01T12:00:00.000Z",
                "last_message_at": "2030-01-01T12:00:00.000Z",
                "other_user": {
                    "user_id": expected.other_user_id,
                    "firstname": "Ariane",
                    "age": 29,
                    "sex": "female",
                    "bio": "Bio approved",
                    "traits": ["calm"],
                    "photo": format!("https://photos.invalid/{object_key}"),
                    "profile_answers": expected.other_profile_answers
                },
                "my_revealed": true,
                "photos_revealed": true,
                "my_continued": false,
                "unread_count": 1,
                "last_message": {
                    "id": expected.last_message.as_ref().expect("message").id,
                    "sender_id": expected.other_user_id,
                    "content": "hello",
                    "created_at": "2030-01-01T12:00:00.000Z",
                    "read_at": null
                }
            }],
            "next_cursor": null
        })
    );
}

#[tokio::test]
async fn preserves_reveal_continuation_and_quota_responses() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    store.state.lock().expect("state").reveal = MatchCommandResult::Available(true);
    store.state.lock().expect("state").continuation = ContinuationResult::Confirmed;
    let (app, token) = app(store, true);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/reveal"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({
            "message": "Both participants agreed to reveal their profile photos.",
            "photos_revealed": true
        })
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/continue"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({
            "message": "Both participants agreed to continue the match.",
            "match_confirmed": true
        })
    );

    let response = app
        .oneshot(request(
            "GET",
            "/api/users/me/continuation-quota",
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await,
        json!({"plan":"free","used":1,"weekly_limit":5,"remaining":1,"weekly_credits":2,"free_remaining":1,"advertising_balance":0,"advertising_remaining":0,"reserved":0,"advertising_stock_limit":3})
    );
}

#[tokio::test]
async fn rejects_unauthenticated_invalid_and_not_onboarded_requests_before_storage() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    let (router, token) = app(store.clone(), true);

    let unauthenticated = router
        .clone()
        .oneshot(request("GET", "/api/matches/me", None))
        .await
        .expect("response");
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let invalid_query = router
        .clone()
        .oneshot(request("GET", "/api/matches/me?limit=101", Some(&token)))
        .await
        .expect("response");
    assert_eq!(invalid_query.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(invalid_query).await,
        json!({"error": {"code": "invalid_pagination", "message": "Pagination parameters are invalid."}})
    );

    let invalid_path = router
        .oneshot(request(
            "PATCH",
            "/api/matches/not-an-id/reveal",
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(invalid_path.status(), StatusCode::BAD_REQUEST);
    assert_eq!(store.calls(), 0);

    let (not_onboarded, token) = app(store.clone(), false);
    let response = not_onboarded
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/continue"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(store.calls(), 0);
}

#[tokio::test]
async fn maps_expiration_and_quota_failures_to_the_nest_contract() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    store.state.lock().expect("state").reveal = MatchCommandResult::Unavailable(
        histae_api_rust::matches::domain::MatchAvailabilityFailure::Expired,
    );
    store.state.lock().expect("state").continuation = ContinuationResult::QuotaReached;
    let (app, token) = app(store, true);

    let expired = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/reveal"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(expired.status(), StatusCode::GONE);
    assert_eq!(
        json_body(expired).await,
        json!({"error": {"code": "match_expired", "message": "This match has expired."}})
    );

    let quota = app
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/continue"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(quota.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(quota).await,
        json!({"error": {
            "code": "continuation_quota_reached",
            "message": "No continuation credit is available, or the weekly limit has been reached."
        }})
    );
}

#[tokio::test]
async fn lists_and_sends_messages_with_the_exact_public_contract() {
    let store = FakeMatchStore::new(row());
    let state = store.state.lock().expect("state").clone();
    let match_id = state.rows[0].record.id;
    let expected_message = state.message_rows[0].message.clone();
    let key = Uuid::new_v4();
    let (app, token) = app(store.clone(), true);

    let listed = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/api/matches/{match_id}/messages?limit=20"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(
        json_body(listed).await,
        json!({
            "messages": [{
                "id": expected_message.id,
                "match_id": match_id,
                "sender_id": expected_message.sender_id,
                "content": "Bonjour",
                "created_at": "2030-01-01T12:00:00.000Z"
            }],
            "next_cursor": null
        })
    );

    let sent = app
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&format!(
                "  {}  ",
                key.hyphenated().to_string().to_uppercase()
            )),
            r#"{"content":"  Bonjour  "}"#,
        ))
        .await
        .expect("response");
    assert_eq!(sent.status(), StatusCode::CREATED);
    assert_eq!(
        json_body(sent).await,
        json!({
            "id": expected_message.id,
            "match_id": match_id,
            "sender_id": expected_message.sender_id,
            "content": "Bonjour",
            "created_at": "2030-01-01T12:00:00.000Z"
        })
    );
    let state = store.state.lock().expect("state");
    assert_eq!(state.created_content.as_deref(), Some("Bonjour"));
    assert_eq!(state.created_message_id.unwrap().get_version_num(), 7);
    assert_eq!(state.created_key, Some(key));
}

#[tokio::test]
async fn rejects_invalid_message_bodies_keys_and_cursor_combinations() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    let valid_key = Uuid::new_v4();
    let (app, token) = app(store.clone(), true);

    let invalid_body = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&valid_key.hyphenated().to_string()),
            r#"{"content":42}"#,
        ))
        .await
        .expect("response");
    assert_eq!(invalid_body.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(invalid_body).await,
        json!({"error": {"code": "invalid_message_payload", "message": "The message request body is invalid."}})
    );

    let invalid_key = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some("not-a-key"),
            r#"{"content":"Bonjour"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(invalid_key.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(invalid_key).await,
        json!({"error": {
            "code": "invalid_idempotency_key",
            "message": "The Idempotency-Key header must contain a UUID v4."
        }})
    );

    let maximum = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&Uuid::new_v4().to_string()),
            &json!({"content": "🦀".repeat(500)}).to_string(),
        ))
        .await
        .expect("response");
    assert_eq!(maximum.status(), StatusCode::CREATED);
    let too_long = "🦀".repeat(501);
    let invalid_content = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&valid_key.hyphenated().to_string()),
            &json!({"content": too_long}).to_string(),
        ))
        .await
        .expect("response");
    assert_eq!(invalid_content.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(invalid_content).await,
        json!({"error": {"code": "invalid_message_request", "message": "The message request is invalid."}})
    );

    let cursor_with_offset = app
        .oneshot(request(
            "GET",
            &format!("/api/matches/{match_id}/messages?cursor=abc&offset=1"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(cursor_with_offset.status(), StatusCode::BAD_REQUEST);
    assert_eq!(store.calls(), 1, "only the 500-character message is stored");
}

#[tokio::test]
async fn enforces_the_dedicated_message_rate_limit_before_a_second_write() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    let (app, token) = app_with_message_limit(store.clone(), true, 1);

    let first = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&Uuid::new_v4().hyphenated().to_string()),
            r#"{"content":"first"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(first.status(), StatusCode::CREATED);

    let limited = app
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&Uuid::new_v4().hyphenated().to_string()),
            r#"{"content":"second"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        limited
            .headers()
            .get(header::RETRY_AFTER)
            .expect("retry-after"),
        "60"
    );
    assert_eq!(
        json_body(limited).await,
        json!({"error": {
            "code": "message_rate_limit_exceeded",
            "message": "Too many requests were sent. Please try again later."
        }})
    );
    assert_eq!(store.calls(), 1);
}

#[tokio::test]
async fn marks_received_messages_read_through_and_keeps_the_legacy_route() {
    let store = FakeMatchStore::new(row());
    let state = store.state.lock().expect("state").clone();
    let match_id = state.rows[0].record.id;
    let message_id = state.message_rows[0].message.id;
    let (app, token) = app(store, true);

    let grouped = app
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/matches/{match_id}/messages/read"),
            Some(&token),
            None,
            &json!({"read_through_message_id": message_id}).to_string(),
        ))
        .await
        .expect("response");
    assert_eq!(grouped.status(), StatusCode::OK);
    assert_eq!(
        json_body(grouped).await,
        json!({"updated_count": 3, "read_through_message_id": message_id})
    );

    let legacy = app
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/messages/{message_id}/read"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(legacy.status(), StatusCode::OK);
    assert_eq!(
        json_body(legacy).await,
        json!({"message": "message marked as read"})
    );
}

#[tokio::test]
async fn maps_message_conflicts_missing_messages_and_unavailable_matches() {
    let store = FakeMatchStore::new(row());
    let state = store.state.lock().expect("state").clone();
    let match_id = state.rows[0].record.id;
    let message_id = state.message_rows[0].message.id;
    let key = Uuid::new_v4();
    store.state.lock().expect("state").message_creation =
        MessageCreationResult::IdempotencyConflict;
    store.state.lock().expect("state").single_read = MatchCommandResult::Available(None);
    store.state.lock().expect("state").through_read = MatchCommandResult::Unavailable(
        histae_api_rust::matches::domain::MatchAvailabilityFailure::InvalidState,
    );
    let (app, token) = app(store, true);

    let conflict = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/matches/{match_id}/messages"),
            Some(&token),
            Some(&key.hyphenated().to_string()),
            r#"{"content":"different"}"#,
        ))
        .await
        .expect("response");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(conflict).await,
        json!({"error": {
            "code": "idempotency_key_conflict",
            "message": "The idempotency key was already used for another request."
        }})
    );

    let missing = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/api/matches/{match_id}/messages/{message_id}/read"),
            Some(&token),
        ))
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let unavailable = app
        .oneshot(json_request(
            "PATCH",
            &format!("/api/matches/{match_id}/messages/read"),
            Some(&token),
            None,
            &json!({"read_through_message_id": message_id}).to_string(),
        ))
        .await
        .expect("response");
    assert_eq!(unavailable.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(unavailable).await,
        json!({"error": {
            "code": "messaging_not_available",
            "message": "Messaging is not available for this match."
        }})
    );
}

#[tokio::test]
async fn ending_a_match_is_authenticated_validated_and_idempotent() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    let endpoint = format!("/api/matches/{match_id}/end");
    let (app, token) = app(store.clone(), true);

    for (path, authorization, status, code) in [
        (
            endpoint.clone(),
            None,
            StatusCode::UNAUTHORIZED,
            "authentication_required",
        ),
        (
            "/api/matches/not-a-uuid/end".to_owned(),
            Some(token.as_str()),
            StatusCode::BAD_REQUEST,
            "invalid_match_id",
        ),
        (
            format!("/api/matches/{}/end", Uuid::new_v4()),
            Some(token.as_str()),
            StatusCode::NOT_FOUND,
            "match_not_found",
        ),
    ] {
        let response = app
            .clone()
            .oneshot(request("PATCH", &path, authorization))
            .await
            .expect("response");
        assert_eq!(response.status(), status);
        assert_eq!(json_body(response).await["error"]["code"], code);
    }
    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(request("PATCH", &endpoint, Some(&token)))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            json_body(response).await,
            json!({"message": "match ended", "status": "ended"})
        );
    }
    assert_eq!(
        store.state.lock().expect("state").rows[0].record.status,
        MatchStatus::Ended
    );
}

#[tokio::test]
async fn ending_a_match_preserves_onboarding_and_participant_authorization() {
    let mut foreign = row();
    foreign.record.user1_id = Uuid::new_v4();
    foreign.record.user2_id = Uuid::new_v4();
    let endpoint = format!("/api/matches/{}/end", foreign.record.id);
    let store = FakeMatchStore::new(foreign);
    let (restricted, token) = app(store.clone(), false);
    let response = restricted
        .oneshot(request("PATCH", &endpoint, Some(&token)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(response).await["error"]["code"],
        "onboarding_incomplete"
    );
    assert_eq!(store.calls(), 0);
    let (authorized, token) = app(store.clone(), true);
    let response = authorized
        .oneshot(request("PATCH", &endpoint, Some(&token)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_body(response).await["error"]["code"],
        "match_not_found"
    );
    assert_eq!(
        store.state.lock().expect("state").rows[0].record.status,
        MatchStatus::Active
    );
}

#[tokio::test]
async fn ending_a_match_publishes_only_one_status_event_to_both_participants() {
    use histae_api_rust::infra::redis::RedisService;
    use histae_api_rust::notifications::delivery::MobileDeliveryService;
    use histae_api_rust::notifications::sse::{MobileEventType, RealtimeService};
    let row = row();
    let participants = [row.record.user1_id, row.record.user2_id];
    let match_id = row.record.id;
    let store = FakeMatchStore::new(row);
    let realtime = RealtimeService::connect(RedisService::disabled())
        .await
        .expect("realtime");
    let mut events = realtime.subscribe();
    let service = MatchService::new(
        Arc::new(store.clone()),
        Arc::new(store),
        Arc::new(PhotoUrls),
        Arc::new(MobileDeliveryService::new(realtime)),
        Arc::new(FixedClock(Utc::now())),
    );
    service
        .end(match_id, actor(participants[0]))
        .await
        .expect("end");
    service
        .end(match_id, actor(participants[1]))
        .await
        .expect("repeat end");
    for participant in participants {
        let event = events.try_recv().expect("event");
        assert_eq!(event.kind, MobileEventType::MatchUpdated);
        assert_eq!(event.user_id, participant.to_string());
        assert_eq!(
            serde_json::to_value(event.data).expect("JSON"),
            json!({"match_id": match_id, "status": "ended"})
        );
    }
    assert!(
        events.try_recv().is_err(),
        "retries must not republish the end event"
    );
}

#[tokio::test]
async fn continuation_choices_stay_private_and_confirmed_retries_do_not_repeat_events() {
    use histae_api_rust::{
        infra::redis::RedisService,
        notifications::{delivery::MobileDeliveryService, sse::RealtimeService},
    };
    let row = row();
    let match_id = row.record.id;
    let participants = [row.record.user1_id, row.record.user2_id];
    let store = FakeMatchStore::new(row);
    let realtime = RealtimeService::connect(RedisService::disabled())
        .await
        .expect("realtime");
    let mut events = realtime.subscribe();
    let service = MatchService::new(
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(PhotoUrls),
        Arc::new(MobileDeliveryService::new(realtime)),
        Arc::new(FixedClock(Utc::now())),
    );
    store.state.lock().expect("state").continuation = ContinuationResult::Pending;
    assert!(
        !service
            .continue_match(match_id, actor(participants[0]), 1)
            .await
            .expect("pending")
    );
    assert!(
        events.try_recv().is_err(),
        "the first choice must not notify the partner"
    );
    store.state.lock().expect("state").continuation = ContinuationResult::Confirmed;
    assert!(
        service
            .continue_match(match_id, actor(participants[1]), 1)
            .await
            .expect("confirmed")
    );
    for participant in participants {
        let event = events.try_recv().expect("confirmation");
        assert_eq!(event.user_id, participant.to_string());
        assert_eq!(
            serde_json::to_value(event.data).expect("JSON"),
            json!({"match_id":match_id,"match_confirmed":true})
        );
    }
    store.state.lock().expect("state").continuation = ContinuationResult::AlreadyConfirmed;
    assert!(
        service
            .continue_match(match_id, actor(participants[0]), 1)
            .await
            .expect("retry")
    );
    assert!(
        events.try_recv().is_err(),
        "retries must not republish confirmation"
    );
}

#[tokio::test]
async fn continuation_requires_an_explicit_bounded_credit_cost_before_storage() {
    let row = row();
    let endpoint = format!("/api/matches/{}/continue", row.record.id);
    let store = FakeMatchStore::new(row);
    let (app, token) = app(store.clone(), true);
    for body in [
        "{}",
        r#"{"credit_cost":2}"#,
        r#"{"credit_cost":-1}"#,
        r#"{"credit_cost":"1"}"#,
        r#"{"credit_cost":1,"watched":true}"#,
    ] {
        let response = app
            .clone()
            .oneshot(json_request("PATCH", &endpoint, Some(&token), None, body))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(store.calls(), 0);
}

#[tokio::test]
async fn list_projects_elapsed_windows_before_maintenance_runs() {
    let row = row();
    let id = row.record.id;
    let initial_deadline = row.record.expires_at;
    let store = FakeMatchStore::new(row);
    for (now, status) in [
        (
            initial_deadline + chrono::TimeDelta::hours(1),
            MatchStatus::AwaitingContinuation,
        ),
        (
            initial_deadline + chrono::TimeDelta::hours(25),
            MatchStatus::Expired,
        ),
    ] {
        let service = MatchService::new(
            Arc::new(store.clone()),
            Arc::new(store.clone()),
            Arc::new(PhotoUrls),
            Arc::new(NoopMatchEventPublisher),
            Arc::new(FixedClock(now)),
        );
        let page = service.list(user_id(), 20, 0, None).await.expect("list");
        assert_eq!(page.items[0].id, id);
        assert_eq!(page.items[0].status, status);
        assert_eq!(
            page.items[0].expires_at,
            (initial_deadline + chrono::TimeDelta::hours(24))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        );
    }
}

#[tokio::test]
async fn list_uses_the_injected_clock_to_project_confirmed_inactivity() {
    let mut row = row();
    row.record.status = MatchStatus::Confirmed;
    let now = row.record.created_at;
    row.record.expires_at = now + chrono::TimeDelta::days(30);
    let deadline = row.record.expires_at;
    let store = FakeMatchStore::new(row);

    for (at, archived) in [
        (
            now + chrono::TimeDelta::days(10) - chrono::TimeDelta::microseconds(1),
            false,
        ),
        (now + chrono::TimeDelta::days(10), true),
        (now + chrono::TimeDelta::days(23), true),
    ] {
        let service = MatchService::new(
            Arc::new(store.clone()),
            Arc::new(store.clone()),
            Arc::new(PhotoUrls),
            Arc::new(NoopMatchEventPublisher),
            Arc::new(FixedClock(at)),
        );
        let page = service.list(user_id(), 20, 0, None).await.expect("list");
        assert_eq!(page.items[0].archived, archived);
        assert_eq!(page.items[0].status, MatchStatus::Confirmed);
        assert_eq!(
            page.items[0].inactivity_expires_at,
            Some(deadline.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        );
        let payload = serde_json::to_value(&page.items[0]).expect("public match");
        assert!(payload.get("user1_id").is_none());
        assert!(payload.get("user2_id").is_none());
    }
    assert_eq!(
        store.state.lock().expect("state").rows[0].record.expires_at,
        deadline
    );
}

#[tokio::test]
async fn withdrawal_is_authenticated_idempotent_and_preserves_the_match() {
    let store = FakeMatchStore::new(row());
    let match_id = store.state.lock().expect("state").rows[0].record.id;
    store.state.lock().expect("state").reveal = MatchCommandResult::Available(true);
    let (router, token) = app(store.clone(), true);
    let path = format!("/api/matches/{match_id}/reveal");
    let denied = router
        .clone()
        .oneshot(request("DELETE", &path, None))
        .await
        .expect("response");
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(store.state.lock().expect("state").calls, 0);
    for _ in 0..2 {
        let response = router
            .clone()
            .oneshot(request("DELETE", &path, Some(&token)))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["photos_revealed"], false);
    }
    assert_eq!(
        store.state.lock().expect("state").rows[0].record.status,
        MatchStatus::Active
    );
}
