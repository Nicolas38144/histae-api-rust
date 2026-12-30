//! Exercise the real assembly, with only disposable PostgreSQL state and a local storage probe.
mod budget;
mod pagination;
mod permissions;

use super::ApiResources;
use crate::config::{AppConfig, EnvironmentSource};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    routing::head,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    time::Duration,
};
use tower::ServiceExt;
use uuid::Uuid;

const MATRIX: &str = include_str!("../../../docs/api/route-checks.md");

fn test_config(storage: String) -> AppConfig {
    assert_eq!(
        env::var("HISTAE_TEST_ROUTES_ISOLATED").as_deref(),
        Ok("true")
    );
    let mut settings: Vec<_> = [
        "POSTGRES_HOST",
        "POSTGRES_PORT",
        "POSTGRES_DB",
        "POSTGRES_USER",
        "POSTGRES_PASSWORD",
        "JWT_SECRET",
        "PHONE_HASH_KEY",
        "PHONE_ENCRYPTION_KEY",
    ]
    .into_iter()
    .map(|name| (name, env::var(name).expect(name)))
    .collect();
    settings.extend([
        ("ENV", "test".into()),
        ("RATE_LIMIT_STORE", "memory".into()),
        ("RATE_LIMIT_GLOBAL", "2000".into()),
        ("SMS_PROVIDER", "disabled".into()),
        ("OBJECT_STORAGE_ENDPOINT", storage),
    ]);
    let config = AppConfig::from_source(&EnvironmentSource::from_pairs(settings)).unwrap();
    assert_eq!(config.postgres.host, "127.0.0.1");
    assert_eq!(config.postgres.database, "histae-dev");
    assert_eq!(config.postgres.user, "histae_app");
    config
}

fn example(path: &str) -> String {
    if path == "/api/admin/legal/content" {
        return format!("{path}?slug=terms-of-use");
    }
    if path == "/api/admin/legal/documents/history" {
        return format!("{path}?slug=terms-of-use&section=editions");
    }
    if path == "/api/public/legal" {
        return format!("{path}?slug=terms-of-use&language=fr");
    }
    if path == "/api/billing/store-products" {
        return format!("{path}?provider=app_store");
    }
    path.split('/')
        .map(|s| {
            if s.starts_with(':') {
                Uuid::new_v4().to_string()
            } else {
                s.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

async fn request(
    app: &Router,
    config: &AppConfig,
    method: &str,
    path: &str,
    cookie: Option<&str>,
) -> axum::response::Response {
    let mut builder = Request::builder().method(method).uri(example(path));
    if path.starts_with("/api/admin/") {
        builder = builder.header(header::ORIGIN, &config.admin_auth.origin);
    } else if path.starts_with("/api/web/") {
        builder = builder.header(header::ORIGIN, &config.web_account.origin);
    }
    if let Some(value) = cookie {
        builder = builder.header(header::COOKIE, value);
    }
    let body = if cookie.is_some() && matches!(method, "PATCH" | "POST") {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(permissions::payload(path).to_string())
    } else if method == "POST" && !path.ends_with("/login/options") {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from("{}")
    } else {
        Body::empty()
    };
    let id = Uuid::new_v4().to_string();
    let request = builder.header("x-request-id", &id).body(body).unwrap();
    let response = tokio::time::timeout(Duration::from_secs(8), app.clone().oneshot(request))
        .await
        .unwrap_or_else(|_| panic!("timeout: {method} {path}"))
        .unwrap();
    for (name, value) in [
        ("cache-control", "no-store"),
        ("x-request-id", id.as_str()),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
    ] {
        assert_eq!(
            response.headers().get(name).and_then(|v| v.to_str().ok()),
            Some(value),
            "{method} {path}: {name}"
        );
    }
    response
}

async fn local_fixture() -> (AppConfig, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = test_config(format!("http://{}", listener.local_addr().unwrap()));
    let storage = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().fallback(head(|| async { StatusCode::OK })),
        )
        .await
        .unwrap()
    });
    (config, storage)
}

#[tokio::test]
async fn assembled_routes() {
    let (config, storage) = local_fixture().await;
    let resources = ApiResources::connect(&config).await.unwrap();
    let app = resources.router(&config).unwrap();
    permissions::google_notification(&app).await;
    let sessions = permissions::sessions(&resources, &config).await;
    pagination::admin_events(&app, &config, &resources, &sessions).await;
    let mut methods = BTreeMap::<_, BTreeSet<_>>::new();
    let mut errors = Vec::new();
    let mut count = 0;
    for line in MATRIX
        .lines()
        .filter(|line| line.starts_with("| ") && line.contains("| `/"))
    {
        let row: Vec<_> = line.split('|').map(str::trim).collect();
        let method = row[1];
        let path = row[2].trim_matches('`');
        let expected = row[4].parse::<u16>().unwrap();
        let allowed = methods.entry(path).or_default();
        assert!(allowed.insert(method));
        if method == "GET" {
            allowed.insert("HEAD");
        }
        count += 1;
        permissions::verify(&app, &config, method, path, row[3], &sessions).await;
        let response = request(&app, &config, method, path, None).await;
        let status = response.status();
        if method == "GET" {
            let head = request(&app, &config, "HEAD", path, None).await;
            assert_eq!(head.status(), status, "HEAD {path}");
            assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
        }
        let logout = path == "/api/web/account/session" && method == "DELETE";
        assert_eq!(
            response.headers().contains_key(header::SET_COOKIE),
            logout,
            "{method} {path}"
        );
        if logout {
            assert!(
                response.headers()[header::SET_COOKIE]
                    .to_str()
                    .unwrap()
                    .split(';')
                    .any(|p| p.trim() == "Max-Age=0")
            );
        }
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let code = if status == StatusCode::NO_CONTENT {
            assert!(bytes.is_empty());
            "—".to_owned()
        } else {
            let json: Value = serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| panic!("expected JSON: {method} {path}"));
            if status.is_success() {
                assert!(json.is_object(), "{method} {path}");
                if path == "/api/legal/documents" {
                    assert_eq!(json["documents"].as_array().unwrap().len(), 4);
                }
                "—".to_owned()
            } else {
                assert!(json["error"]["message"].is_string(), "{method} {path}");
                json["error"]["code"].as_str().unwrap().to_owned()
            }
        };
        if status.as_u16() != expected || code != row[5] {
            errors.push(format!(
                "{method} {path}: {} {code}, expected {expected} {}",
                status.as_u16(),
                row[5]
            ));
        }
    }
    assert_eq!(count, 170);
    for (path, allowed) in methods {
        let response = request(&app, &config, "OPTIONS", path, None).await;
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
        let actual: BTreeSet<_> = response.headers()[header::ALLOW]
            .to_str()
            .unwrap()
            .split(',')
            .map(str::trim)
            .collect();
        assert_eq!(actual, allowed, "{path}");
        assert_error(response, "method_not_allowed", path).await;
    }
    sqlx::query("DELETE FROM user_account WHERE user_id = $1")
        .bind(sessions.id)
        .execute(resources.database.pool())
        .await
        .unwrap();
    resources.realtime.shutdown();
    resources.close().await;
    storage.abort();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

async fn assert_error(response: axum::response::Response, code: &str, path: &str) {
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["error"]["code"], code, "{path}");
}
