//! Parse and bound request bodies before invoking handlers, including handlers
//! which intentionally do not extract a body. Preserve raw bytes for signatures.
use super::ApiError;
use super::callbacks::{Callback, CallbackSlots};
use axum::{
    RequestExt,
    body::{Body, Bytes, HttpBody, to_bytes},
    extract::{FromRequest, Request, State},
    http::{Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
#[derive(Clone)]
pub(super) struct BodySlots {
    general: Arc<Semaphore>,
    photos: Arc<Semaphore>,
    callbacks: Arc<CallbackSlots>,
}

impl Default for BodySlots {
    fn default() -> Self {
        Self {
            // Both fixed budgets fit Tokio MAX_PERMITS regardless of request sizes.
            general: Arc::new(Semaphore::new(64)),
            photos: Arc::new(Semaphore::new(8)),
            callbacks: Arc::new(CallbackSlots::new(4, 8)),
        }
    }
}

pub async fn middleware(State(slots): State<BodySlots>, request: Request, next: Next) -> Response {
    if matches!(*request.method(), Method::GET | Method::HEAD) {
        // The usual empty GET (including SSE) never acquires an upload slot.
        if request.body().is_end_stream() {
            return next.run(request).await;
        }
        let (parts, body) = request.into_parts();
        return match timeout(BODY_READ_TIMEOUT, to_bytes(body, 0)).await {
            Ok(Ok(_)) => next.run(Request::from_parts(parts, Body::empty())).await,
            Ok(Err(_)) => ApiError::invalid_body().into_response(),
            Err(_) => read_timeout().into_response(),
        };
    }
    let slots = match request.extensions().get::<Callback>() {
        Some(callback) => slots.callbacks.for_callback(*callback),
        None if request.method() == Method::PUT
            && request.uri().path() == "/api/users/me/photo" =>
        {
            &slots.photos
        }
        None => &slots.general,
    };
    // Keep the reservation until the handler finishes, including cancellation.
    let Ok(_slot) = slots.try_acquire() else {
        return ApiError::busy("request_body_capacity_reached").into_response();
    };
    match validate(request).await {
        Ok(request) => next.run(request).await,
        Err(error) => error.into_response(),
    }
}

async fn validate(request: Request) -> Result<Request, ApiError> {
    let (mut parts, body) = request.with_limited_body().into_parts();
    if parts
        .headers
        .get_all(header::CONTENT_TYPE)
        .iter()
        .nth(1)
        .is_some()
    {
        return Err(ApiError::invalid_body());
    }
    let media_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<mime::Mime>().ok())
                .ok_or_else(|| {
                    ApiError::invalid_body_with_status(StatusCode::UNSUPPORTED_MEDIA_TYPE)
                })
        })
        .transpose()?;
    let content_type = media_type.as_ref().map_or("", mime::Mime::essence_str);
    if !content_type.is_empty()
        && !matches!(
            content_type,
            "application/json" | "text/plain" | "multipart/form-data"
        )
    {
        return Err(ApiError::invalid_body_with_status(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ));
    }
    let bytes = timeout(
        BODY_READ_TIMEOUT,
        Bytes::from_request(Request::new(body), &()),
    )
    .await
    .map_err(|_| read_timeout())?
    .map_err(|error| ApiError::invalid_body_with_status(error.status()))?;
    if content_type == "application/json" {
        let value = super::json::ParsedJson::parse(&bytes).map_err(|_| ApiError::invalid_body())?;
        parts.extensions.insert(value);
    } else if (!bytes.is_empty() || !content_type.is_empty())
        && content_type != "text/plain"
        && content_type != "multipart/form-data"
    {
        return Err(ApiError::invalid_body_with_status(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ));
    }
    Ok(Request::from_parts(parts, Body::from(bytes)))
}

fn read_timeout() -> ApiError {
    ApiError::new(
        StatusCode::REQUEST_TIMEOUT,
        "request_body_timeout",
        "The request body took too long to arrive.",
    )
}
