use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use redis::{
    Client, ConnectionAddr, IntoConnectionInfo, ProtocolVersion, RedisConnectionInfo,
    TlsCertificates,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time;
use tokio_util::sync::CancellationToken;

use super::tls::read_certificate_bundle;
use crate::config::RedisConfig;

const MAX_ROOT_CERTIFICATE_BYTES: u64 = 1_048_576;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RedisError {
    Disabled,
    InvalidConfiguration,
    ConnectionFailed,
    CommandTimedOut,
    CommandFailed,
    SubscriptionFailed,
}

impl RedisError {
    pub fn safe_code(self) -> &'static str {
        match self {
            Self::Disabled => "redis_disabled",
            Self::InvalidConfiguration => "redis_invalid_configuration",
            Self::ConnectionFailed => "redis_connection_failed",
            Self::CommandTimedOut => "redis_command_timed_out",
            Self::CommandFailed => "redis_command_failed",
            Self::SubscriptionFailed => "redis_subscription_failed",
        }
    }
}

impl fmt::Display for RedisError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.safe_code())
    }
}

impl std::error::Error for RedisError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedWindowIncrement {
    pub count: u64,
    pub ttl_millis: i64,
}

#[derive(Clone)]
pub struct RedisService {
    inner: Option<Arc<RedisInner>>,
}

#[derive(Clone)]
struct RedisInner {
    metrics: crate::operations::metrics::DependencyMetrics,
    client: Client,
    manager: ConnectionManager,
    command_timeout: Duration,
}

impl RedisService {
    pub fn disabled() -> Self {
        Self { inner: None }
    }

    pub async fn connect(config: &RedisConfig, enabled: bool) -> Result<Self, RedisError> {
        if !enabled {
            return Ok(Self::disabled());
        }
        let client = build_client(config)?;
        let manager_config = ConnectionManagerConfig::new()
            .set_min_delay(Duration::from_millis(100))
            .set_exponent_base(2.0)
            .set_max_delay(Duration::from_secs(2))
            .set_number_of_retries(5)
            .set_connection_timeout(Some(config.connect_timeout))
            .set_response_timeout(Some(config.command_timeout));
        let manager = time::timeout(
            config.connect_timeout,
            ConnectionManager::new_with_config(client.clone(), manager_config),
        )
        .await
        .map_err(|_| RedisError::ConnectionFailed)?
        .map_err(|_| RedisError::ConnectionFailed)?;
        Ok(Self {
            inner: Some(Arc::new(RedisInner {
                metrics: Default::default(),
                client,
                manager,
                command_timeout: config.command_timeout,
            })),
        })
    }

    pub fn with_metrics(
        mut self,
        metrics: std::sync::Arc<crate::operations::metrics::OperationalMetrics>,
    ) -> Self {
        if let Some(inner) = &mut self.inner {
            Arc::make_mut(inner).metrics =
                crate::operations::metrics::DependencyMetrics::new(metrics);
        }
        self
    }

    pub fn enabled(&self) -> bool {
        self.inner.is_some()
    }

    pub async fn increment_fixed_window(
        &self,
        key: &str,
        window: Duration,
    ) -> Result<FixedWindowIncrement, RedisError> {
        let inner = self.inner()?;
        let window_millis =
            i64::try_from(window.as_millis()).map_err(|_| RedisError::InvalidConfiguration)?;
        if window_millis == 0 || !window.subsec_nanos().is_multiple_of(1_000_000) {
            return Err(RedisError::InvalidConfiguration);
        }
        let mut manager = inner.manager.clone();
        let (count, _, ttl_millis): (u64, bool, i64) = command_with_timeout(inner, async move {
            // NX assigns a deadline once without extending the current window.
            redis::pipe()
                .atomic()
                .cmd("INCR")
                .arg(key)
                .cmd("PEXPIRE")
                .arg(key)
                .arg(window_millis)
                .arg("NX")
                .cmd("PTTL")
                .arg(key)
                .query_async(&mut manager)
                .await
        })
        .await?;
        Ok(FixedWindowIncrement { count, ttl_millis })
    }

    pub async fn check(&self) -> Result<(), RedisError> {
        let Some(inner) = &self.inner else {
            return Ok(());
        };
        let mut manager = inner.manager.clone();
        let response: String = command_with_timeout(inner, async move {
            redis::cmd("PING").query_async(&mut manager).await
        })
        .await?;
        if response == "PONG" {
            Ok(())
        } else {
            Err(RedisError::CommandFailed)
        }
    }

    pub async fn publish(&self, channel: &str, message: &str) -> Result<u64, RedisError> {
        let inner = self.inner()?;
        let mut manager = inner.manager.clone();
        command_with_timeout(inner, async move {
            redis::cmd("PUBLISH")
                .arg(channel)
                .arg(message)
                .query_async(&mut manager)
                .await
        })
        .await
    }

    pub async fn subscribe(
        &self,
        channel: String,
        messages: mpsc::Sender<String>,
    ) -> Result<RedisSubscription, RedisError> {
        let inner = self.inner()?;
        let mut pubsub = time::timeout(inner.command_timeout, inner.client.get_async_pubsub())
            .await
            .map_err(|_| RedisError::CommandTimedOut)?
            .map_err(|_| RedisError::SubscriptionFailed)?;
        time::timeout(inner.command_timeout, pubsub.subscribe(channel.clone()))
            .await
            .map_err(|_| RedisError::CommandTimedOut)?
            .map_err(|_| RedisError::SubscriptionFailed)?;

        let cancellation = CancellationToken::new();
        let task_cancellation = cancellation.clone();
        let command_timeout = inner.command_timeout;
        let lost = CancellationToken::new();
        let guard = lost.clone().drop_guard();
        let task = tokio::spawn(async move {
            let _guard = guard;
            let (mut commands, mut stream) = pubsub.split();
            // The subscription task runs on the timed service runtime.
            // A fixed nonzero period satisfies Tokio's interval precondition.
            let mut probe = time::interval(Duration::from_secs(10));
            probe.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            probe.reset();
            loop {
                tokio::select! {
                    biased;
                    _ = task_cancellation.cancelled() => break,
                    _ = messages.closed() => break,
                    _ = probe.tick() => {
                        // Require a SUBSCRIBE acknowledgement on this connection.
                        if !matches!(time::timeout(command_timeout,commands.subscribe(&channel)).await,Ok(Ok(()))) {
                            tracing::warn!(target: "histae", event_code="redis_subscription_probe_failed");
                            break;
                        }
                    }
                    message = stream.next() => {
                        let Some(message) = message else { break; };
                        let Ok(payload) = message.get_payload::<String>() else {
                            tracing::warn!(target: "histae", event_code="redis_invalid_payload");
                            break;
                        };
                        if let Err(error)=messages.try_send(payload) {
                            if matches!(error,mpsc::error::TrySendError::Full(_)) {
                                SUBSCRIBER_OVERFLOW.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
                                tracing::warn!(target: "histae", event_code="redis_subscriber_failed",error_code="subscriber_backpressure");
                            }
                            break;
                        }
                    }
                }
            }
        });
        Ok(RedisSubscription {
            cancellation,
            lost,
            task: Some(task),
        })
    }

    fn inner(&self) -> Result<&RedisInner, RedisError> {
        self.inner.as_deref().ok_or(RedisError::Disabled)
    }
}

pub(crate) static SUBSCRIBER_OVERFLOW: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

pub struct RedisSubscription {
    pub(crate) lost: CancellationToken,
    cancellation: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl RedisSubscription {
    pub async fn interrupted(&self) {
        self.lost.cancelled().await;
    }

    pub async fn close(mut self) {
        self.cancellation.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for RedisSubscription {
    fn drop(&mut self) {
        self.cancellation.cancel();
        self.task.take();
    }
}

async fn command_with_timeout<T>(
    inner: &RedisInner,
    operation: impl Future<Output = redis::RedisResult<T>>,
) -> Result<T, RedisError> {
    inner
        .metrics
        .observe("redis", "redis_command_failed", async {
            time::timeout(inner.command_timeout, operation)
                .await
                .map_err(|_| RedisError::CommandTimedOut)?
                .map_err(|_| RedisError::CommandFailed)
        })
        .await
}

fn build_client(config: &RedisConfig) -> Result<Client, RedisError> {
    let (host, port) = parse_address(&config.address)?;
    let address = if config.tls {
        ConnectionAddr::TcpTls {
            host,
            port,
            insecure: false,
            tls_params: None,
        }
    } else {
        ConnectionAddr::Tcp(host, port)
    };
    let mut settings = RedisConnectionInfo::default()
        .set_db(i64::from(config.db))
        .set_protocol(ProtocolVersion::RESP2);
    let password = config.password.expose_secret();
    if !password.is_empty() {
        settings = settings.set_password(password);
    }
    let connection_info = address
        .into_connection_info()
        .map_err(|_| RedisError::InvalidConfiguration)?
        .set_redis_settings(settings);

    if config.tls {
        let root_cert = config
            .root_certificate
            .as_ref()
            .map(|path| {
                read_certificate_bundle(path, MAX_ROOT_CERTIFICATE_BYTES)
                    .map_err(|_| RedisError::InvalidConfiguration)
            })
            .transpose()?;
        Client::build_with_tls(
            connection_info,
            TlsCertificates {
                client_tls: None,
                root_cert,
            },
        )
        .map_err(|_| RedisError::InvalidConfiguration)
    } else {
        Client::open(connection_info).map_err(|_| RedisError::InvalidConfiguration)
    }
}

fn parse_address(address: &str) -> Result<(String, u16), RedisError> {
    let Some((host, port)) = address.rsplit_once(':') else {
        return Err(RedisError::InvalidConfiguration);
    };
    let port = port
        .parse::<u16>()
        .map_err(|_| RedisError::InvalidConfiguration)?;
    if host.is_empty() {
        return Err(RedisError::InvalidConfiguration);
    }
    Ok((host.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SecretString;

    #[test]
    fn valkey_client_keeps_verified_tls_and_resp2_authentication() {
        let config = RedisConfig {
            address: "valkey:6379".to_owned(),
            password: SecretString::new("test@password:/?#".to_owned()),
            db: 7,
            tls: true,
            connect_timeout: Duration::from_secs(2),
            command_timeout: Duration::from_secs(1),
            root_certificate: None,
        };
        let client = build_client(&config).expect("build TLS client without connecting");
        let info = client.get_connection_info();
        assert!(matches!(
            info.addr(),
            ConnectionAddr::TcpTls {
                host,
                port: 6379,
                insecure: false,
                ..
            } if host == "valkey"
        ));
        let settings = info.redis_settings();
        assert_eq!(settings.db(), 7);
        assert_eq!(settings.protocol(), ProtocolVersion::RESP2);
        assert_eq!(settings.password(), Some("test@password:/?#"));
    }

    #[test]
    fn parses_the_validated_host_and_port_without_accepting_partial_values() {
        assert_eq!(
            parse_address("redis.internal:6379"),
            Ok(("redis.internal".to_owned(), 6379))
        );
        assert_eq!(
            parse_address("redis.internal"),
            Err(RedisError::InvalidConfiguration)
        );
        assert_eq!(
            parse_address("redis.internal:70000"),
            Err(RedisError::InvalidConfiguration)
        );
    }

    #[tokio::test]
    async fn disabled_redis_is_ready_but_refuses_data_operations() {
        let redis = RedisService::disabled();
        assert_eq!(redis.check().await, Ok(()));
        assert_eq!(
            redis
                .increment_fixed_window("key", Duration::from_secs(1))
                .await,
            Err(RedisError::Disabled)
        );
    }
}
