use crate::localization::http::Locale;
use axum::extract::Extension;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

use super::domain::{DiscoverySettings, DiscoveryStatus, SwipeDecision};
use super::service::{DiscoveryError, DiscoveryService, FeedPage, SwipeResponse};
use crate::billing::service::BillingService;
use crate::config::{LimitPolicy, NativeFeedAdsConfig};
use crate::http::error::ApiError;
use crate::http::extract::{ApiDto, ValidatedJson, ValidatedQuery};
use crate::http::rate_limit::RateLimiter;
use crate::http::router::HttpState;
use crate::identity::mobile::http::{MobileAuthState, OnboardedMobile};
use crate::matches::service::MatchError;
use crate::operations::metrics::OperationalMetrics;
use crate::shared::text::validator_js_length;

#[derive(Clone)]
pub struct DiscoveryHttpState {
    service: DiscoveryService,
    limiter: RateLimiter,
    feed_policy: LimitPolicy,
    swipe_policy: LimitPolicy,
    native_ads: Option<(Arc<BillingService>, NativeFeedAdsConfig)>,
    metrics: Option<Arc<OperationalMetrics>>,
}

impl DiscoveryHttpState {
    pub fn new(
        service: DiscoveryService,
        limiter: RateLimiter,
        feed_policy: LimitPolicy,
        swipe_policy: LimitPolicy,
    ) -> Self {
        Self {
            service,
            limiter,
            feed_policy,
            swipe_policy,
            native_ads: None,
            metrics: None,
        }
    }

    pub fn with_metrics(mut self, metrics: Arc<OperationalMetrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    pub fn with_native_ads(
        mut self,
        billing: Arc<BillingService>,
        config: Option<NativeFeedAdsConfig>,
    ) -> Self {
        self.native_ads = config.map(|units| (billing, units));
        self
    }
}

pub fn routes(state: DiscoveryHttpState, auth: MobileAuthState) -> Router<HttpState> {
    Router::new()
        .route("/api/users/me/discovery-status", get(status))
        .route(
            "/api/users/me/discovery-settings",
            get(settings).patch(update_settings),
        )
        .route("/api/feed", get(feed))
        .route("/api/swipes", post(swipe))
        .layer(Extension(state))
        .layer(Extension(auth))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverySettingsBody {
    paused: bool,
}

impl ApiDto for DiscoverySettingsBody {
    const ERROR_CODE: &'static str = "invalid_discovery_settings";
    const ERROR_MESSAGE: &'static str = "The discovery settings are invalid.";
    fn is_valid(&self) -> bool {
        true
    }
}

async fn settings(
    OnboardedMobile(identity): OnboardedMobile,
    Extension(state): Extension<DiscoveryHttpState>,
) -> Result<Json<DiscoverySettings>, ApiError> {
    state
        .limiter
        .enforce(
            "discovery-settings",
            &identity.account.user_id.to_string(),
            &state.feed_policy,
            "discovery_settings_rate_limit_exceeded",
        )
        .await?;
    state
        .service
        .settings(identity.account.user_id)
        .await
        .map(Json)
        .map_err(discovery_error)
}

async fn update_settings(
    OnboardedMobile(identity): OnboardedMobile,
    Extension(state): Extension<DiscoveryHttpState>,
    ValidatedJson(body): ValidatedJson<DiscoverySettingsBody>,
) -> Result<Json<DiscoverySettings>, ApiError> {
    state
        .limiter
        .enforce(
            "discovery-settings",
            &identity.account.user_id.to_string(),
            &state.feed_policy,
            "discovery_settings_rate_limit_exceeded",
        )
        .await?;
    state
        .service
        .set_paused(identity.account.user_id, body.paused)
        .await
        .map(Json)
        .map_err(discovery_error)
}

async fn status(
    OnboardedMobile(identity): OnboardedMobile,
    Extension(state): Extension<DiscoveryHttpState>,
) -> Result<Json<DiscoveryStatus>, ApiError> {
    state
        .service
        .status(identity.account.user_id)
        .await
        .map(Json)
        .map_err(discovery_error)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedQuery {
    limit: Option<String>,
    cursor: Option<String>,
}

impl FeedQuery {
    fn limit(&self) -> Option<u32> {
        let Some(value) = &self.limit else {
            return Some(20);
        };
        let number = crate::shared::validation::javascript_number(value)?;
        if !number.is_finite() || number.fract() != 0.0 || !(1.0..=100.0).contains(&number) {
            return None;
        }
        Some(number as u32)
    }
}

impl ApiDto for FeedQuery {
    const ERROR_CODE: &'static str = "invalid_feed_query";
    const ERROR_MESSAGE: &'static str = "The feed query is invalid.";

    fn is_valid(&self) -> bool {
        self.limit().is_some()
            && self
                .cursor
                .as_ref()
                .is_none_or(|value| validator_js_length(value) <= 512)
    }
}

const NATIVE_AD_PROFILE_INTERVAL: u8 = 15;

#[derive(Serialize)]
struct NativeAdPlacement {
    every_profiles: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    android_ad_unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ios_ad_unit: Option<String>,
}

#[derive(Serialize)]
struct FeedResponse {
    #[serde(flatten)]
    page: FeedPage,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_ad: Option<NativeAdPlacement>,
}

async fn feed(
    OnboardedMobile(identity): OnboardedMobile,
    Extension(state): Extension<DiscoveryHttpState>,
    locale: Locale,
    ValidatedQuery(query): ValidatedQuery<FeedQuery>,
) -> Result<Json<FeedResponse>, ApiError> {
    state
        .limiter
        .enforce(
            "feed",
            &identity.account.user_id.to_string(),
            &state.feed_policy,
            "feed_rate_limit_exceeded",
        )
        .await?;
    let locale = locale.for_account(&identity.account);
    let mut page = state
        .service
        .feed(
            identity.account.user_id,
            query.limit().ok_or_else(invalid_feed_query)?,
            query.cursor.as_deref(),
        )
        .await
        .map_err(discovery_error)?;
    let catalog = locale.catalog(false).await?;
    for profile in &mut page.profiles {
        catalog.trait_names(&mut profile.traits, locale.language);
        for answer in &mut profile.profile_answers {
            catalog.question(answer.question_id, &mut answer.question, locale.language);
        }
    }
    // A failed entitlement lookup suppresses ads without preventing discovery.
    let native_ad = match state.native_ads {
        Some((billing, units))
            if billing
                .subscription(identity.account.user_id)
                .await
                .is_ok_and(|subscription| subscription.plan == "free") =>
        {
            Some(NativeAdPlacement {
                every_profiles: NATIVE_AD_PROFILE_INTERVAL,
                android_ad_unit: units.android_ad_unit,
                ios_ad_unit: units.ios_ad_unit,
            })
        }
        _ => None,
    };
    if let Some(metrics) = state.metrics {
        metrics.record_discovery_page(
            page.profiles.len(),
            query.cursor.as_deref().is_none_or(str::is_empty),
        );
    }
    Ok(Json(FeedResponse { page, native_ad }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSwipeBody {
    target_user_id: String,
    decision: SwipeDecision,
}

impl CreateSwipeBody {
    fn target_user_id(&self) -> Option<Uuid> {
        canonical_uuid(&self.target_user_id)
    }
}

impl ApiDto for CreateSwipeBody {
    const ERROR_CODE: &'static str = "invalid_swipe_payload";
    const ERROR_MESSAGE: &'static str = "The swipe request body is invalid.";

    fn is_valid(&self) -> bool {
        self.target_user_id().is_some()
    }
}

async fn swipe(
    OnboardedMobile(identity): OnboardedMobile,
    Extension(state): Extension<DiscoveryHttpState>,
    ValidatedJson(body): ValidatedJson<CreateSwipeBody>,
) -> Result<(StatusCode, Json<SwipeResponse>), ApiError> {
    state
        .limiter
        .enforce(
            "swipes",
            &identity.account.user_id.to_string(),
            &state.swipe_policy,
            "swipe_rate_limit_exceeded",
        )
        .await?;
    let target_id = body.target_user_id().ok_or_else(invalid_swipe_payload)?;
    state
        .service
        .swipe(identity.account.user_id, target_id, body.decision)
        .await
        .map(|response| (StatusCode::CREATED, Json(response)))
        .map_err(discovery_error)
}

fn canonical_uuid(value: &str) -> Option<Uuid> {
    let parsed = Uuid::parse_str(value).ok()?;
    (value.len() == 36
        && [8, 13, 18, 23]
            .iter()
            .all(|index| value.as_bytes()[*index] == b'-')
        && parsed.hyphenated().to_string().eq_ignore_ascii_case(value)
        && crate::shared::validation::uuid_all(parsed))
    .then_some(parsed)
}

fn invalid_feed_query() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "invalid_feed_query",
        "The feed query is invalid.",
    )
}

fn invalid_swipe_payload() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "invalid_swipe_payload",
        "The swipe request body is invalid.",
    )
}

fn discovery_error(error: DiscoveryError) -> ApiError {
    match error {
        DiscoveryError::InvalidFeedRequest => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_feed_request",
            "The feed request is invalid.",
        ),
        DiscoveryError::InvalidCursor => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
            "The pagination cursor is invalid.",
        ),
        DiscoveryError::InvalidSwipeRequest => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_swipe_request",
            "The swipe request is invalid.",
        ),
        DiscoveryError::NotReady => ApiError::new(
            StatusCode::CONFLICT,
            "discovery_not_ready",
            "A complete profile, preferences, current consents and a fresh location are required for discovery.",
        ),
        DiscoveryError::CandidateNotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            "discovery_candidate_not_found",
            "The discovery candidate is not available.",
        ),
        DiscoveryError::SwipeAlreadyRecorded => ApiError::new(
            StatusCode::CONFLICT,
            "swipe_already_recorded",
            "A different swipe decision was already recorded for this user.",
        ),
        DiscoveryError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "discovery_unavailable",
            "Discovery is temporarily unavailable.",
        ),
        DiscoveryError::Database(error) => error.into(),
        DiscoveryError::AccountActivity(error) => error.into(),
        DiscoveryError::Match(error) => match_error(error),
    }
}

fn match_error(error: MatchError) -> ApiError {
    match error {
        MatchError::InvalidRequest => ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_match_request",
            "The match request is invalid.",
        ),
        MatchError::Blocked => ApiError::new(
            StatusCode::CONFLICT,
            "match_blocked",
            "A match cannot be created between blocked users.",
        ),
        MatchError::CandidateNotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            "discovery_candidate_not_found",
            "The discovery candidate is no longer available.",
        ),
        MatchError::Database(error) => error.into(),
        _ => ApiError::internal(),
    }
}
