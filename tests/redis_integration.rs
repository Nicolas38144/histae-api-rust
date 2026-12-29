#![cfg(feature = "redis-integration")]

use std::time::Duration;

use histae_api_rust::config::{RedisConfig, SecretString};
use histae_api_rust::infra::redis::RedisService;
use histae_api_rust::notifications::sse::{MobileEventType, RealtimeService};
use serde_json::{Map, json};
use tokio::sync::mpsc;
use tokio::time;
use uuid::Uuid;

fn test_config() -> RedisConfig {
    RedisConfig {
        address: std::env::var("HISTAE_TEST_VALKEY_ADDR")
            .unwrap_or_else(|_| "127.0.0.1:6379".to_owned()),
        password: SecretString::new(
            std::env::var("HISTAE_TEST_VALKEY_PASSWORD").unwrap_or_default(),
        ),
        db: 15,
        tls: false,
        connect_timeout: Duration::from_secs(2),
        command_timeout: Duration::from_secs(1),
        root_certificate: None,
    }
}

fn assert_loopback_target(address: &str) {
    let host = address.rsplit_once(':').map(|(host, _)| host);
    assert!(
        matches!(host, Some("127.0.0.1" | "localhost" | "::1")),
        "Redis integration tests refuse non-loopback targets"
    );
}

#[tokio::test]
async fn fixed_window_health_and_pubsub_work_against_real_redis() {
    let config = test_config();
    assert_loopback_target(&config.address);
    let redis = RedisService::connect(&config, true)
        .await
        .expect("connect to the dedicated local Redis test database");
    redis.check().await.expect("Redis PING");

    let unique = Uuid::new_v4();
    let key = format!("histae:test:s07:window:{unique}");
    let first = redis
        .increment_fixed_window(&key, Duration::from_secs(2))
        .await
        .expect("first fixed-window increment");
    let second = redis
        .increment_fixed_window(&key, Duration::from_secs(30))
        .await
        .expect("second fixed-window increment");
    assert_eq!(first.count, 1);
    assert_eq!(second.count, 2);
    assert!((1..=2_000).contains(&first.ttl_millis));
    assert!((1..=first.ttl_millis).contains(&second.ttl_millis));

    let channel = format!("histae:test:s07:channel:{unique}");
    let (sender, mut receiver) = mpsc::channel(4);
    let subscription = redis
        .subscribe(channel.clone(), sender)
        .await
        .expect("subscribe with a dedicated Redis connection");
    redis
        .publish(&channel, "contract-message")
        .await
        .expect("publish through the shared connection manager");
    let message = time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("Pub/Sub delivery timeout")
        .expect("subscription remained open");
    assert_eq!(message, "contract-message");
    subscription.close().await;

    // The second increment must not extend the original window to 30 seconds.
    time::sleep(Duration::from_millis(second.ttl_millis as u64 + 50)).await;
    let renewed = redis
        .increment_fixed_window(&key, Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(renewed.count, 1);
    assert!((1..=2_000).contains(&renewed.ttl_millis));
}

#[tokio::test]
async fn realtime_events_cross_instances_without_replay() {
    let config = test_config();
    assert_loopback_target(&config.address);
    let redis = RedisService::connect(&config, true)
        .await
        .expect("connect to the dedicated local Redis test database");
    let publisher = RealtimeService::connect(redis.clone())
        .await
        .expect("start publisher relay");
    let subscriber = RealtimeService::connect(redis)
        .await
        .expect("start subscriber relay");
    let user_id = Uuid::new_v4();
    let match_id = Uuid::new_v4();
    let mut events = subscriber.subscribe();
    publisher
        .emit(
            &[user_id],
            MobileEventType::MatchCreated,
            Map::from_iter([("match_id".to_owned(), json!(match_id))]),
        )
        .await
        .expect("publish realtime event");
    let event = time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("multi-instance event timeout")
        .expect("subscriber stayed connected");
    assert_eq!(event.user_id, user_id.to_string());
    assert_eq!(event.kind, MobileEventType::MatchCreated);
    assert_eq!(event.data.get("match_id"), Some(&json!(match_id)));
}

#[tokio::test]
async fn overflow_interrupts_even_when_the_queue_cannot_accept_a_signal() {
    let config = test_config();
    assert_loopback_target(&config.address);
    let redis = RedisService::connect(&config, true)
        .await
        .expect("local Valkey");
    let channel = format!("histae:test:overflow:{}", Uuid::new_v4());
    let (tx, mut rx) = mpsc::channel(1);
    let subscription = redis
        .subscribe(channel.clone(), tx)
        .await
        .expect("subscribe");
    for message in ["first", "revocation", "later"] {
        redis.publish(&channel, message).await.expect("publish");
    }
    time::timeout(Duration::from_secs(2), subscription.interrupted())
        .await
        .expect("loss signal");
    assert_eq!(rx.recv().await.as_deref(), Some("first"));
    assert!(rx.recv().await.is_none());
    subscription.close().await;
}

#[tokio::test]
async fn relay_recovers_from_socket_loss_and_malformed_payload() {
    assert_eq!(
        std::env::var("HISTAE_TEST_VALKEY_ISOLATED").as_deref(),
        Ok("true"),
        "run bash scripts/verify-local-services.sh with a disposable Valkey"
    );
    use histae_api_rust::notifications::sse::MOBILE_EVENTS_CHANNEL;
    use tokio::net::{TcpListener, TcpStream};
    let mut config = test_config();
    assert_loopback_target(&config.address);
    let publisher = RedisService::connect(&config, true).await.expect("Valkey");
    let target = config.address.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    config.address = listener.local_addr().expect("address").to_string();
    let (control, mut offline) = tokio::sync::watch::channel(false);
    let proxy = tokio::spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                changed=offline.changed()=>{
                    if changed.is_err(){break}
                    if *offline.borrow(){clients.abort_all();}
                }
                Ok((mut incoming,_))=listener.accept()=>{
                    if *offline.borrow(){continue}
                    let address=target.clone();
                    clients.spawn(async move {
                        if let Ok(mut outgoing)=TcpStream::connect(address).await {
                            let _=tokio::io::copy_bidirectional(&mut incoming,&mut outgoing).await;
                        }
                    });
                }
                Some(_)=clients.join_next(),if !clients.is_empty()=>{}
            }
        }
    });
    let subscriber =
        RealtimeService::connect(RedisService::connect(&config, true).await.expect("proxy"))
            .await
            .expect("subscribe");
    let mut events = subscriber.subscribe();
    let wait_for = |expected| {
        let relay = subscriber.clone();
        async move {
            time::timeout(Duration::from_secs(6), async {
                while relay.relay_available() != expected {
                    time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("relay transition");
        }
    };
    control.send(true).expect("interrupt");
    wait_for(false).await;
    time::sleep(Duration::from_millis(500)).await;
    assert!(!subscriber.relay_available());
    let resumed = time::Instant::now();
    control.send(false).expect("resume");
    wait_for(true).await;
    eprintln!("Relay recovered in {:?}", resumed.elapsed());
    publisher
        .publish(MOBILE_EVENTS_CHANNEL, "invalid")
        .await
        .expect("malformed fixture");
    wait_for(false).await;
    wait_for(true).await;
    // The health probe on the subscriber connection must not tear down an idle subscription.
    time::sleep(Duration::from_secs(11)).await;
    let user = Uuid::new_v4();
    subscriber
        .emit(&[user], MobileEventType::MatchesInvalidated, Map::new())
        .await
        .expect("recovered publisher");
    let event = time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("delivery")
        .expect("event");
    assert_eq!(event.user_id, user.to_string());
    assert!(events.try_recv().is_err());
    subscriber.shutdown();
    assert!(!subscriber.relay_available());
    drop(control);
    proxy.await.expect("proxy shutdown");
}
