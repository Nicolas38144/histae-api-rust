use super::*;
use crate::shared::{cursor, datetime::parse_timestamp};

pub(super) async fn admin_events(
    app: &Router,
    config: &AppConfig,
    resources: &ApiResources,
    sessions: &permissions::Sessions,
) {
    // All three events share a millisecond. The first pair also needs the UUID tie-breaker.
    let mut ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    ids.sort_unstable_by(|a, b| b.cmp(a));
    let pool = resources.database.pool();
    for (id, fraction) in ids.into_iter().zip(["123900", "123900", "123100"]) {
        let at = parse_timestamp(&format!("2100-01-01T00:00:00.{fraction}Z")).unwrap();
        sqlx::query(
            "INSERT INTO admin_auth_event (id, user_id, event_type, created_at)
                     VALUES ($1, $2, 'login_succeeded', $3)",
        )
        .bind(id)
        .bind(sessions.id)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outbox_event
                     (id, event_type, aggregate_id, status, attempts, dead_lettered_at)
                     VALUES ($1, 'notification.push', $1, 'dead_letter', 10, $2)",
        )
        .bind(id)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    for (path, key) in [
        ("/api/admin/auth/events", "id"),
        ("/api/admin/outbox/dead-letters", "event_id"),
    ] {
        let mut query = format!("{path}?limit=1");
        for (index, id) in ids.into_iter().enumerate() {
            let response = request(app, config, "GET", &query, Some(&sessions.recent)).await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            let page: Value = serde_json::from_slice(&body).unwrap();
            let events = page["events"].as_array().unwrap();
            assert_eq!(events.len(), 1, "{path} page {index}");
            assert_eq!(events[0][key], id.to_string());
            if index + 1 == ids.len() {
                assert_eq!(page.get("next_cursor"), Some(&Value::Null));
            } else {
                let next = page["next_cursor"].as_str().unwrap();
                query = format!("{path}?limit=1&cursor={next}");
            }
        }
        let legacy = cursor::encode("2100-01-01T00:00:00.124Z", ids[0]).unwrap();
        let query = format!("{path}?limit=1&cursor={legacy}");
        let response = request(app, config, "GET", &query, Some(&sessions.recent)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let page: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(page["events"][0][key], ids[0].to_string());
    }

    sqlx::query("DELETE FROM outbox_event WHERE id = ANY($1)")
        .bind(ids.as_slice())
        .execute(pool)
        .await
        .unwrap();
}
