#[path = "support/sse.rs"]
mod sse;
use axum::body::to_bytes;
use axum::http::{StatusCode, header};
use futures_util::StreamExt as _;
use histae_api_rust::notifications::sse::{SessionActivity, SessionActivityFuture};
use histae_api_rust::{infra::redis::RedisService, notifications::sse::RealtimeService};
use serde_json::Value;
use sse::{request, user_id};
use std::sync::Arc;
use std::time::Duration;
use tokio::time;
use tower::ServiceExt as _;
use uuid::Uuid;
struct ActiveSession;

impl SessionActivity for ActiveSession {
    fn revision(&self, _user_id: Uuid, _session_id: Uuid) -> SessionActivityFuture<'_> {
        Box::pin(async { Ok(Some(Default::default())) })
    }
}

async fn app() -> (axum::Router, String) {
    app_with_onboarding(true).await
}

async fn app_with_onboarding(onboarded: bool) -> (axum::Router, String) {
    sse::with_sessions(onboarded, Arc::new(ActiveSession)).await
}

#[tokio::test]
async fn requires_mobile_authentication() {
    let (app, _) = app().await;
    let response = app
        .oneshot(request(None))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap_or_else(|_| unreachable!());
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| unreachable!());
    assert_eq!(body["error"]["code"], "authentication_required");
}

#[tokio::test]
async fn opens_the_nest_compatible_event_stream_with_an_initial_connected_event() {
    let (app, token) = app().await;
    let response = app
        .oneshot(request(Some(&token)))
        .await
        .unwrap_or_else(|_| unreachable!());
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    let mut body = response.into_body().into_data_stream();
    let chunk = time::timeout(Duration::from_secs(1), body.next())
        .await
        .unwrap_or_else(|_| unreachable!())
        .unwrap_or_else(|| unreachable!())
        .unwrap_or_else(|_| unreachable!());
    let text = std::str::from_utf8(&chunk).unwrap_or_else(|_| unreachable!());
    assert!(text.contains("event: connected"));
    assert!(text.contains("server_time"));
    assert!(!text.contains(&user_id().to_string()));
}

#[tokio::test]
async fn incomplete_onboarding_cannot_open_an_event_stream() {
    let (app, token) = app_with_onboarding(false).await;
    let response = app.oneshot(request(Some(&token))).await.expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = to_bytes(response.into_body(), 4096).await.expect("body");
    let body: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(body["error"]["code"], "onboarding_incomplete");
}

#[tokio::test]
async fn an_account_has_a_bounded_number_of_open_streams_and_can_reconnect() {
    let (app, token) = app().await;
    let mut streams = Vec::new();
    for _ in 0..3 {
        let stream = app
            .clone()
            .oneshot(request(Some(&token)))
            .await
            .expect("stream");
        assert_eq!(stream.status(), StatusCode::OK);
        streams.push(stream);
    }
    let rejected = app
        .clone()
        .oneshot(request(Some(&token)))
        .await
        .expect("limit");
    assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(rejected.headers()["retry-after"], "5");
    drop(streams.pop());
    let reopened = app
        .oneshot(request(Some(&token)))
        .await
        .expect("new stream");
    assert_eq!(reopened.status(), StatusCode::OK);
}

/// Keep a reference measurement for the former global fanout. The matching
/// targeted test uses 512 admission slots, 512 events and the same buffer.
#[tokio::test]
async fn global_observers_measure_the_previous_filtering_cost() {
    use histae_api_rust::notifications::sse::MobileEventType;
    let service = RealtimeService::connect(RedisService::disabled())
        .await
        .expect("local");
    let recipient = Uuid::new_v4();
    let mut connections: Vec<_> = (0..512).map(|_| service.subscribe()).collect();
    let mut filtered = 0;
    for _ in 0..512 {
        service
            .emit(
                &[recipient],
                MobileEventType::MatchesInvalidated,
                Default::default(),
            )
            .await
            .expect("emit");
        for (index, receiver) in connections.iter_mut().enumerate() {
            let event = receiver.try_recv().expect("broadcast");
            if index >= 3 && event.user_id == recipient.to_string() {
                filtered += 1;
            }
        }
    }
    assert_eq!(filtered, 260_608);
}
