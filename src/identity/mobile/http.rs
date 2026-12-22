use crate::localization::http::Locale;
use axum::body::Bytes;
use axum::extract::{Extension, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant, Version};

use super::account::{MobileLoginError, MobileLoginService};
use super::otp::requests::{OtpRequestService, RequestError};
use super::otp::{OtpError, OtpService};
use super::service::{AuthenticatedMobile as AuthenticatedIdentity, MobileAuthError};
use super::service::{MobileAuthService, MobileSessionPage, TokenPair};
use super::sweego::{SweegoWebhookError, SweegoWebhookHeaders, SweegoWebhookService};
use crate::config::LimitPolicy;
use crate::http::callbacks::SWEEGO_WEBHOOK;
use crate::http::error::ApiError;
use crate::http::extract::{ApiDto, ValidatedJson, ValidatedPath, ValidatedQuery};
use crate::http::lifecycle::ClientIp;
use crate::http::rate_limit::RateLimiter;
use crate::http::router::HttpState;

#[derive(Clone)]
pub struct MobileAuthState {
    service: MobileAuthService,
    limiter: RateLimiter,
    session_policy: LimitPolicy,
}

impl MobileAuthState {
    pub fn new(
        service: MobileAuthService,
        limiter: RateLimiter,
        session_policy: LimitPolicy,
    ) -> Self {
        Self {
            service,
            limiter,
            session_policy,
        }
    }
}

pub fn routes(state: MobileAuthState) -> Router<HttpState> {
    Router::new()
        .route("/api/auth/me", get(me))
        .route("/api/auth/refresh", post(refresh))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/sessions", get(sessions))
        .route("/api/auth/sessions/{id}", delete(revoke_session))
        .route("/api/auth/logout-all", post(logout_all))
        .layer(Extension(state))
}

#[derive(Clone)]
pub struct OtpHttpState {
    otp: OtpService,
    login: MobileLoginService,
    limiter: RateLimiter,
    policy: LimitPolicy,
    requests: OtpRequestService,
    require_challenge: bool,
}

impl OtpHttpState {
    pub fn new(
        otp: OtpService,
        login: MobileLoginService,
        limiter: RateLimiter,
        policy: LimitPolicy,
        requests: OtpRequestService,
    ) -> Self {
        Self {
            otp,
            login,
            limiter,
            policy,
            requests,
            require_challenge: false,
        }
    }

    pub fn with_required_challenge(mut self, required: bool) -> Self {
        self.require_challenge = required;
        self
    }
}

pub fn otp_routes(state: OtpHttpState) -> Router<HttpState> {
    Router::new()
        .route("/api/auth/otp/send", post(send_otp))
        .route("/api/auth/otp/verify", post(verify_otp))
        .layer(Extension(state))
}

#[derive(Clone)]
pub struct SweegoHttpState {
    webhooks: SweegoWebhookService,
    limiter: RateLimiter,
    policy: LimitPolicy,
}

impl SweegoHttpState {
    pub fn new(webhooks: SweegoWebhookService, limiter: RateLimiter, policy: LimitPolicy) -> Self {
        Self {
            webhooks,
            limiter,
            policy,
        }
    }
}

pub fn sweego_routes(state: SweegoHttpState) -> Router<HttpState> {
    Router::new()
        .route(SWEEGO_WEBHOOK, post(sweego_webhook))
        .layer(Extension(state))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendOtpBody {
    phone_number: String,
    #[serde(default)]
    registration: bool,
    #[serde(default)]
    challenge_bound: bool,
}

impl ApiDto for SendOtpBody {}

#[derive(Serialize)]
struct SendOtpResponse {
    message: &'static str,
    resend_after_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    challenge_id: Option<Uuid>,
}

async fn send_otp(
    Extension(state): Extension<OtpHttpState>,
    Extension(ClientIp(client_ip)): Extension<ClientIp>,
    headers: HeaderMap,
    locale: Locale,
    ValidatedJson(body): ValidatedJson<SendOtpBody>,
) -> Result<(StatusCode, Json<SendOtpResponse>), ApiError> {
    if state.require_challenge && !body.challenge_bound {
        return Err(otp_challenge_required());
    }
    let phone = OtpService::canonical_phone(&body.phone_number).map_err(otp_error)?;
    let phone_key = state
        .otp
        .rate_limit_key(&phone, OtpError::InvalidPhone)
        .map_err(otp_error)?;
    state
        .limiter
        .enforce(
            "otp-mobile-send-ip",
            &client_ip.to_string(),
            &state.policy,
            "otp_rate_limit_exceeded",
        )
        .await?;
    state
        .limiter
        .enforce(
            "otp-mobile-send-phone",
            &phone_key,
            &state.policy,
            "otp_rate_limit_exceeded",
        )
        .await?;
    let idempotency_key = single_header(
        &headers,
        const { header::HeaderName::from_static("idempotency-key") },
    );
    // Invalid inputs and queued requests consume the same quotas independently
    // of whether an account exists. Eligibility is never queried here.
    let id = OtpService::parse_idempotency_key(idempotency_key.as_deref()).map_err(otp_error)?;
    // Keep a durable review signup/login intent, without an SMS payload or job.
    let receipt = if state.login.is_review_phone(&phone) {
        state
            .requests
            .record_review(
                phone_key,
                id,
                body.registration,
                locale.anonymous().language,
                body.challenge_bound,
            )
            .await
            .map_err(otp_request_error)?
    } else {
        // Exactly the same durable write for both real and suppressed requests.
        // Account eligibility and the provider call only run in the outbox worker.
        state
            .requests
            .enqueue(
                &phone,
                phone_key,
                id,
                body.registration,
                locale.anonymous().language,
                body.challenge_bound,
            )
            .await
            .map_err(otp_request_error)?
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(SendOtpResponse {
            message: "Verification code request accepted.",
            resend_after_seconds: receipt.resend_after_seconds,
            challenge_id: receipt.challenge_id,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyOtpBody {
    phone_number: String,
    otp: String,
    challenge_id: Option<Uuid>,
}

impl ApiDto for VerifyOtpBody {}

async fn verify_otp(
    Extension(state): Extension<OtpHttpState>,
    Extension(ClientIp(client_ip)): Extension<ClientIp>,
    ValidatedJson(body): ValidatedJson<VerifyOtpBody>,
) -> Result<Json<TokenPair>, ApiError> {
    state
        .limiter
        .enforce(
            "otp-mobile-verify-ip",
            &client_ip.to_string(),
            &state.policy,
            "otp_rate_limit_exceeded",
        )
        .await?;
    if state.require_challenge && body.challenge_id.is_none() {
        return Err(otp_challenge_required());
    }
    if body.challenge_id.is_some_and(|id| {
        id.get_version() != Some(Version::Random) || id.get_variant() != Variant::RFC4122
    }) {
        return Err(otp_error(OtpError::InvalidOtpRequest));
    }
    // The review account uses a reusable code and retains an independent
    // phone quota even when an intent UUID was provided.
    if state.login.is_review_phone(&body.phone_number) {
        let phone_key = state
            .otp
            .rate_limit_key(&body.phone_number, OtpError::InvalidOtpRequest)
            .map_err(otp_error)?;
        state
            .limiter
            .enforce(
                "otp-review-verify-phone",
                &phone_key,
                &state.policy,
                "otp_rate_limit_exceeded",
            )
            .await?;
    }
    state
        .login
        .verify(&body.phone_number, &body.otp, body.challenge_id)
        .await
        .map(Json)
        .map_err(login_error)
}

fn otp_challenge_required() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "otp_challenge_required",
        "Use a verification request bound to its challenge.",
    )
}

#[derive(Serialize)]
struct WebhookResponse {
    received: bool,
}

async fn sweego_webhook(
    Extension(state): Extension<SweegoHttpState>,
    Extension(ClientIp(client_ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WebhookResponse>, ApiError> {
    state
        .limiter
        .enforce(
            "sms-webhook",
            &client_ip.to_string(),
            &state.policy,
            "sms_webhook_rate_limit_exceeded",
        )
        .await?;
    let webhook_headers = SweegoWebhookHeaders {
        id: single_header(&headers, const { HeaderName::from_static("webhook-id") }),
        timestamp: single_header(
            &headers,
            const { HeaderName::from_static("webhook-timestamp") },
        ),
        signature: single_header(
            &headers,
            const { HeaderName::from_static("webhook-signature") },
        ),
    };
    state
        .webhooks
        .handle(&body, &webhook_headers)
        .await
        .map_err(sweego_error)?;
    Ok(Json(WebhookResponse { received: true }))
}

fn single_header(headers: &HeaderMap, name: HeaderName) -> Option<String> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok().map(str::to_owned)
}

fn otp_request_error(error: RequestError) -> ApiError {
    match error {
        RequestError::Conflict => otp_error(OtpError::IdempotencyConflict),
        RequestError::Cooldown(seconds) => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "otp_resend_too_soon",
            "Please wait before requesting another code.",
        )
        .with_retry_after(seconds),
        RequestError::Database(_) => ApiError::internal(),
    }
}

fn otp_error(error: OtpError) -> ApiError {
    match error {
        OtpError::InvalidPhone => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_phone_number",
            "The phone number must be a French number in E.164 format (+33).",
        ),
        OtpError::InvalidOtpRequest => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_otp_request",
            "The phone number or verification code is invalid.",
        ),
        OtpError::InvalidOtp => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_or_expired_otp",
            "The verification code is invalid or expired.",
        ),
        OtpError::InvalidIdempotencyKey => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_idempotency_key",
            "The Idempotency-Key header must contain a UUID v4.",
        ),
        OtpError::IdempotencyConflict => ApiError::new(
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "The idempotency key was already used for another request.",
        ),
        OtpError::DeliveryUnavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "otp_delivery_unavailable",
            "The verification code could not be delivered.",
        ),
        OtpError::PhoneRateLimited => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "otp_rate_limit_exceeded",
            "Too many verification code requests. Please try again later.",
        )
        .with_retry_after(60),
        OtpError::DeliveryUnknown => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "otp_delivery_unknown",
            "The verification code delivery is not yet confirmed.",
        ),
        OtpError::Internal => ApiError::internal(),
    }
}

fn login_error(error: MobileLoginError) -> ApiError {
    match error {
        MobileLoginError::Otp(error) => otp_error(error),
        MobileLoginError::AccountUnavailable => ApiError::new(
            StatusCode::FORBIDDEN,
            "account_unavailable",
            "This account is unavailable.",
        ),
        MobileLoginError::AccountCreationConflict => ApiError::new(
            StatusCode::CONFLICT,
            "account_creation_conflict",
            "Account creation conflicts with an ongoing operation. Please try again.",
        ),
        MobileLoginError::Internal => ApiError::internal(),
    }
}

fn sweego_error(error: SweegoWebhookError) -> ApiError {
    match error {
        SweegoWebhookError::InvalidSignature => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_sweego_signature",
            "The SMS webhook signature is invalid.",
        ),
        SweegoWebhookError::InvalidEvent => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_sweego_event",
            "The SMS event is invalid.",
        ),
        SweegoWebhookError::Conflict => ApiError::new(
            StatusCode::CONFLICT,
            "sweego_delivery_conflict",
            "The SMS event does not match the delivery.",
        ),
        SweegoWebhookError::Disabled => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "sweego_webhook_unavailable",
            "SMS delivery tracking is not configured.",
        ),
        SweegoWebhookError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "sweego_webhook_unavailable",
            "SMS delivery tracking is temporarily unavailable.",
        ),
    }
}

#[derive(Clone, Debug)]
pub struct AuthenticatedMobile(pub AuthenticatedIdentity);

impl<S> FromRequestParts<S> for AuthenticatedMobile
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let bearer = bearer_token(parts)?;
        let Extension(auth_state) = Extension::<MobileAuthState>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::internal())?;
        auth_state
            .service
            .authenticate(&bearer)
            .await
            .map(Self)
            .map_err(api_error)
    }
}

#[derive(Clone, Debug)]
pub struct OnboardedMobile(pub AuthenticatedIdentity);

impl<S> FromRequestParts<S> for OnboardedMobile
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let AuthenticatedMobile(identity) =
            AuthenticatedMobile::from_request_parts(parts, state).await?;
        if !identity.account.onboarding_complete {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "onboarding_incomplete",
                "The current terms and privacy notice must be acknowledged before using this route.",
            ));
        }
        Ok(Self(identity))
    }
}

fn bearer_token(parts: &Parts) -> Result<String, ApiError> {
    let value = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let mut segments = value.split_whitespace();
    let scheme = segments.next();
    let token = segments.next();
    if !scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
        || token.is_none()
        || segments.next().is_some()
    {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "A valid Bearer Authorization header is required.",
        ));
    }
    token.map(str::to_owned).ok_or_else(|| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "A valid Bearer Authorization header is required.",
        )
    })
}

#[derive(Serialize)]
struct MeResponse {
    user_id: Uuid,
    onboarding_complete: bool,
}

async fn me(AuthenticatedMobile(identity): AuthenticatedMobile) -> Json<MeResponse> {
    Json(MeResponse {
        user_id: identity.account.user_id,
        onboarding_complete: identity.account.onboarding_complete,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshBody {
    refresh_token: String,
    #[serde(
        default,
        deserialize_with = "crate::shared::validation::deserialize_optional_uuid"
    )]
    recovery_id: Option<Uuid>,
}

impl ApiDto for RefreshBody {
    fn is_valid(&self) -> bool {
        self.refresh_token.chars().count() <= 128
    }
}

async fn refresh(
    Extension(state): Extension<MobileAuthState>,
    Extension(ClientIp(client_ip)): Extension<ClientIp>,
    headers: HeaderMap,
    ValidatedJson(body): ValidatedJson<RefreshBody>,
) -> Result<Json<TokenPair>, ApiError> {
    state
        .limiter
        .enforce(
            "refresh",
            &client_ip.to_string(),
            &state.session_policy,
            "refresh_rate_limit_exceeded",
        )
        .await?;
    let key_name = const { HeaderName::from_static("idempotency-key") };
    let attempt = if headers.contains_key(&key_name) {
        let raw = single_header(&headers, key_name);
        Some(OtpService::parse_idempotency_key(raw.as_deref()).map_err(otp_error)?)
    } else {
        None
    };
    if body.recovery_id != attempt {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_idempotency_key",
            "The recovery ID must match Idempotency-Key.",
        ));
    }
    state
        .service
        .refresh_with_attempt(&body.refresh_token, attempt)
        .await
        .map(Json)
        .map_err(api_error)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogoutBody {
    refresh_token: String,
    #[serde(
        default,
        deserialize_with = "crate::shared::validation::deserialize_optional_uuid"
    )]
    device_id: Option<Uuid>,
}

impl ApiDto for LogoutBody {
    fn is_valid(&self) -> bool {
        self.refresh_token.chars().count() <= 128 && self.device_id.is_none_or(valid_uuid_all)
    }
}

async fn logout(
    AuthenticatedMobile(identity): AuthenticatedMobile,
    Extension(state): Extension<MobileAuthState>,
    ValidatedJson(body): ValidatedJson<LogoutBody>,
) -> Result<impl IntoResponse, ApiError> {
    session_rate_limit(&state, identity.account.user_id).await?;
    state
        .service
        .logout(
            identity.account.user_id,
            identity.session_id,
            &body.refresh_token,
            body.device_id,
        )
        .await
        .map_err(api_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionQuery {
    #[serde(
        default = "default_limit",
        deserialize_with = "crate::shared::validation::deserialize_query_u32"
    )]
    limit: u32,
    cursor: Option<String>,
}

impl ApiDto for SessionQuery {
    const ERROR_CODE: &'static str = "invalid_session_query";
    const ERROR_MESSAGE: &'static str = "The session query is invalid.";

    fn is_valid(&self) -> bool {
        (1..=100).contains(&self.limit)
            && self
                .cursor
                .as_ref()
                .is_none_or(|value| value.chars().count() <= 512)
    }
}

const fn default_limit() -> u32 {
    20
}

async fn sessions(
    AuthenticatedMobile(identity): AuthenticatedMobile,
    Extension(state): Extension<MobileAuthState>,
    ValidatedQuery(query): ValidatedQuery<SessionQuery>,
) -> Result<Json<MobileSessionPage>, ApiError> {
    session_rate_limit(&state, identity.account.user_id).await?;
    state
        .service
        .list_sessions(
            identity.account.user_id,
            identity.session_id,
            query.limit,
            query.cursor.as_deref(),
        )
        .await
        .map(Json)
        .map_err(api_error)
}

#[derive(Deserialize)]
struct SessionPath {
    #[serde(deserialize_with = "crate::shared::validation::deserialize_uuid")]
    id: Uuid,
}

impl ApiDto for SessionPath {
    const ERROR_CODE: &'static str = "invalid_session_id";
    const ERROR_MESSAGE: &'static str = "The session ID must be a UUID v4.";

    fn is_valid(&self) -> bool {
        self.id.get_version() == Some(Version::Random) && self.id.get_variant() == Variant::RFC4122
    }
}

async fn revoke_session(
    AuthenticatedMobile(identity): AuthenticatedMobile,
    Extension(state): Extension<MobileAuthState>,
    ValidatedPath(path): ValidatedPath<SessionPath>,
) -> Result<impl IntoResponse, ApiError> {
    session_rate_limit(&state, identity.account.user_id).await?;
    state
        .service
        .revoke_session(identity.account.user_id, identity.session_id, path.id)
        .await
        .map_err(api_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogoutAllBody {
    confirm: bool,
}

impl ApiDto for LogoutAllBody {
    fn is_valid(&self) -> bool {
        self.confirm
    }
}

#[derive(Serialize)]
struct LogoutAllResponse {
    revoked_sessions: u64,
}

async fn logout_all(
    AuthenticatedMobile(identity): AuthenticatedMobile,
    Extension(state): Extension<MobileAuthState>,
    ValidatedJson(_body): ValidatedJson<LogoutAllBody>,
) -> Result<Json<LogoutAllResponse>, ApiError> {
    session_rate_limit(&state, identity.account.user_id).await?;
    let revoked_sessions = state
        .service
        .logout_all(identity.account.user_id, identity.session_id)
        .await
        .map_err(api_error)?;
    Ok(Json(LogoutAllResponse { revoked_sessions }))
}

async fn session_rate_limit(state: &MobileAuthState, user_id: Uuid) -> Result<(), ApiError> {
    state
        .limiter
        .enforce(
            "mobile-sessions",
            &user_id.hyphenated().to_string(),
            &state.session_policy,
            "session_rate_limit_exceeded",
        )
        .await
}

fn valid_uuid_all(value: Uuid) -> bool {
    crate::shared::validation::uuid_all(value)
}

fn api_error(error: MobileAuthError) -> ApiError {
    match error {
        MobileAuthError::InvalidRefreshToken => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_or_expired_refresh_token",
            "The refresh token is invalid, expired, or already used.",
        ),
        MobileAuthError::InvalidAccessToken => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_or_expired_access_token",
            "The access token is invalid or expired.",
        ),
        MobileAuthError::AuthenticationRequired => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "A valid access token is required.",
        ),
        MobileAuthError::AccountUnavailable => ApiError::new(
            StatusCode::FORBIDDEN,
            "account_unavailable",
            "This account is unavailable.",
        ),
        MobileAuthError::AccountCheckFailed => ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "account_check_failed",
            "The account could not be verified.",
        ),
        MobileAuthError::SessionNotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "The mobile session could not be found.",
        ),
        MobileAuthError::InvalidCursor => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
            "The pagination cursor is invalid.",
        ),
        MobileAuthError::Internal => ApiError::internal(),
    }
}
