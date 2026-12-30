//! Hold the planned peak simultaneously on the disposable PostgreSQL server.
use super::{ApiResources, StatusCode, local_fixture, request};
use crate::config::{PostgresConfig, SecretString};
use crate::infra::{
    postgres::Database,
    postgres_locks::{AccountActivityError, AccountActivityPool},
};
use futures_util::future::join_all;
use std::env;
use tokio::{sync::oneshot, task::JoinSet};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn role(base: &PostgresConfig, user: &str, password_key: &str) -> PostgresConfig {
    PostgresConfig {
        user: user.into(),
        password: SecretString::new(env::var(password_key).expect(password_key)),
        ..base.clone()
    }
}

async fn hold_locks(
    pool: &AccountActivityPool,
    release: &CancellationToken,
    tasks: &mut JoinSet<()>,
) {
    assert_eq!(pool.pool_stats().max, 4);
    for _ in 0..pool.pool_stats().max {
        let pool = pool.clone();
        let release = release.clone();
        let (ready, held) = oneshot::channel();
        tasks.spawn(async move {
            pool.try_exclusive(Uuid::new_v4(), |_| {
                Box::pin(async move {
                    ready.send(()).unwrap();
                    release.cancelled().await;
                    Ok::<_, AccountActivityError>(())
                })
            })
            .await
            .unwrap();
        });
        held.await.unwrap();
    }
}

#[tokio::test]
async fn three_api_instances() {
    let (config, storage) = local_fixture().await;
    let pg = &config.postgres;
    assert_eq!(pg.max_connections, 12);
    let release = CancellationToken::new();
    let mut locks = JoinSet::new();
    let mut apis = Vec::new();
    let mut held = Vec::new();
    let mut last_slots = Vec::new();
    for _ in 0..3 {
        let api = ApiResources::connect(&config).await.unwrap();
        let router = api.router(&config).unwrap();
        hold_locks(&api.activity, &release, &mut locks).await;
        for _ in 1..api.database.pool_stats().max {
            held.push(api.database.acquire().await.unwrap());
        }
        last_slots.push(api.database.acquire().await.unwrap());
        assert!(api.database.pool().try_acquire().is_none());
        apis.push((api, router));
    }

    let outbox = role(pg, "histae_outbox", "HISTAE_TEST_OUTBOX_PASSWORD");
    let activity = AccountActivityPool::connect(&outbox).await.unwrap();
    hold_locks(&activity, &release, &mut locks).await;
    let maintenance = role(pg, "histae_maintenance", "HISTAE_TEST_MAINTENANCE_PASSWORD");
    let mut sync = role(pg, "histae_phone_sync", "PHONE_SYNC_TEST_PASSWORD");
    sync.max_connections = 2;
    let mut migrate = role(pg, "histae_migrate", "HISTAE_TEST_MIGRATE_PASSWORD");
    migrate.max_connections = 1;
    // Simulate one admin bootstrap and five other unprivileged clients.
    let clients = PostgresConfig {
        max_connections: 6,
        ..pg.clone()
    };
    let mut databases = Vec::new();
    for settings in [outbox, maintenance, sync, migrate, clients] {
        let db = Database::connect(&settings).await.unwrap();
        for _ in 0..db.pool_stats().max {
            held.push(db.acquire().await.unwrap());
        }
        databases.push(db);
    }

    // Count from an already occupied slot, without a privileged observer.
    let (ordinary, sessions): (i32, i64) = sqlx::query_as(
        "SELECT current_setting('max_connections')::int
              - current_setting('superuser_reserved_connections')::int
              - current_setting('reserved_connections')::int, count(*)
         FROM pg_stat_activity WHERE datname = current_database() AND usename IS NOT NULL",
    )
    .fetch_one(&mut *held[0])
    .await
    .unwrap();
    assert_eq!((ordinary, sessions), (97, 85));

    // A scrape must retain the local gauges even if every SQL slot is
    // occupied. A separate probe remains queued while the scrape times out.
    let api = &apis[0].0;
    let renderer = api.metrics_renderer(config.sms.otp_ttl);
    {
        let mut probe = std::pin::pin!(api.database.ping());
        assert!(futures_util::poll!(&mut probe).is_pending());
        let metrics = renderer.render().await.unwrap();
        for sample in [
            "histae_metrics_collection_success 0",
            r#"histae_dependency_enabled{dependency="redis"} 0"#,
            r#"histae_dependency_enabled{dependency="sweego"} 0"#,
            r#"histae_dependency_enabled{dependency="postgres"} 1"#,
            "histae_postgres_pool_connections{state=\"active\"} 12",
            "histae_postgres_pool_connections{state=\"waiting\"} 1",
            "histae_postgres_pool_max_connections 12",
        ] {
            assert!(metrics.contains(sample), "{sample}");
        }
    }
    assert_eq!(api.database.pool_stats().waiting, 0);

    // Reuse one slot per API while every other connection stays occupied.
    drop(last_slots);
    let responses = join_all(
        apis.iter()
            .map(|(_, router)| request(router, &config, "GET", "/health/ready", None)),
    )
    .await;
    for response in responses {
        assert_eq!(response.status(), StatusCode::OK);
    }
    let metrics = renderer.render().await.unwrap();
    assert!(metrics.contains("histae_metrics_collection_success 1"));
    for job in ["matches", "photos", "privacy", "outbox"] {
        assert!(metrics.contains(&format!(
            "histae_maintenance_missing{{maintenance_job=\"{job}\"}}"
        )));
    }
    assert!(!metrics.contains("maintenance_job=\"billing\""));
    drop(renderer);
    release.cancel();
    locks.join_all().await;
    drop(held);
    activity.close().await;
    for db in databases {
        db.close().await;
    }
    for (api, router) in apis {
        drop(router);
        api.realtime.shutdown();
        api.close().await;
    }
    storage.abort();
}
