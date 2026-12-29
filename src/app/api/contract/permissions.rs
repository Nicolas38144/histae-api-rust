use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use sha2::{Digest, Sha256};

pub(super) struct Sessions {
    pub id: Uuid,
    pub recent: String,
    pub older: String,
}

pub(super) async fn sessions(resources: &ApiResources, config: &AppConfig) -> Sessions {
    // Match the disposable HTTP configuration used by the moderation fixtures.
    assert!(!config.admin_auth.secure_cookie);
    let pool = resources.database.pool();
    let id = Uuid::new_v4();
    let credential = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_account (user_id,role,phone_number_hash,phone_number_encrypted)
                 VALUES ($1,'admin',$2,$3)",
    )
    .bind(id)
    .bind(format!("routes-{id}"))
    .bind(Vec::<u8>::new())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO admin_webauthn_credential
                 (id,user_id,credential_id,public_key,device_type,backed_up,name)
                 VALUES ($1,$2,$3,$4,'singleDevice',false,'Fixture')",
    )
    .bind(credential)
    .bind(id)
    .bind(credential.simple().to_string())
    .bind(vec![1_u8])
    .execute(pool)
    .await
    .unwrap();
    let session = |minutes: i32| async move {
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).unwrap();
        let token = URL_SAFE_NO_PAD.encode(secret);
        sqlx::query("INSERT INTO admin_session
                     (user_id,credential_id,token_hash,authenticated_at,idle_expires_at,absolute_expires_at)
                     VALUES ($1,$2,$3,now()-make_interval(mins => $4),now()+interval '30 minutes',now()+interval '8 hours')")
            .bind(id).bind(credential).bind(Sha256::digest(token.as_bytes()).to_vec()).bind(minutes)
            .execute(pool).await.unwrap();
        format!("{}={token}", config.admin_auth.cookie_name)
    };
    Sessions {
        id,
        recent: session(0).await,
        older: session(20).await,
    }
}

// Use well-formed examples so a validation error cannot count as a role denial.
pub(super) fn payload(path: &str) -> Value {
    match path {
        "/api/admin/users/:id/role" => json!({"role":"user"}),
        "/api/admin/users/:id/complimentary-premium" => json!({"enabled":false}),
        "/api/admin/sms-safety" => json!({"suspended":false,"version":100}),
        "/api/admin/legal/content" => json!({
            "action":"discard","slug":"terms-of-use","draft_revision":Uuid::new_v4(),
            "expected_version":null
        }),
        "/api/admin/legal/documents" => json!({
            "consent_type":"terms_of_service_acceptance","expected_version":null,
            "document_date":null,"document_version":"fixture","review_reference":"fixture"
        }),
        "/api/admin/legal/documents/explicit-mode" => json!({
            "consent_type":"terms_of_service_acceptance","expected_version":"fixture",
            "expected_require_explicit":false,"require_explicit":true,"reason":"fixture"
        }),
        "/api/admin/legal/documents/review-reference" => json!({
            "consent_type":"terms_of_service_acceptance","expected_version":"fixture",
            "expected_review_reference":null,"review_reference":"fixture"
        }),
        "/api/admin/store-billing/finance" => json!({
            "provider":"google_play","report_id":"fixture","rows":[{"row_id":"line1",
            "paid_at":"2025-01-01T00:00:00Z","currency":"EUR","gross_cents":500,"net_cents":425}]
        }),
        _ => json!({}),
    }
}

pub(super) async fn verify(
    app: &Router,
    config: &AppConfig,
    method: &str,
    path: &str,
    access: &str,
    sessions: &Sessions,
) {
    if path.starts_with("/api/admin/") && access != "Cérémonie" && method != "GET" {
        let repeated = Request::builder()
            .method(method)
            .uri(example(path))
            .header(header::ORIGIN, &config.admin_auth.origin)
            .header(header::ORIGIN, &config.admin_auth.origin)
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(repeated).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {path}");
        assert_error(response, "invalid_admin_request_origin", path).await;
    }
    if access.ends_with(" (récente)") {
        let response = request(app, config, method, path, Some(&sessions.older)).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        assert_error(response, "admin_reauthentication_required", path).await;
    }
    if access.starts_with("Superadmin") {
        let response = request(app, config, method, path, Some(&sessions.recent)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {path}");
        let code = if path == "/api/admin/auth/monitoring" {
            "admin_permission_denied"
        } else {
            "admin_action_forbidden"
        };
        assert_error(response, code, path).await;
    }
}

pub(super) async fn google_notification(app: &Router) {
    let path = "/api/billing/google-play/webhook";
    let repeated = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer fixture.test.only")
        .header(header::AUTHORIZATION, "Bearer fixture.test.only")
        .body(Body::from(
            r#"{"message":{"messageId":"fixture","data":"e30="}}"#,
        ))
        .unwrap();
    let response = app.clone().oneshot(repeated).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_error(response, "invalid_store_purchase", path).await;
}
