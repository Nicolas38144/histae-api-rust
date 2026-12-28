use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::hash::{BuildHasher as _, RandomState};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

use axum::http::StatusCode;
use hmac::{Hmac, KeyInit as _, Mac};
use sha2::Sha256;

use crate::config::{LimitPolicy, SecretString};
use crate::infra::redis::{FixedWindowIncrement, RedisService};

use super::error::ApiError;

pub type StoreFuture<'a> =
    Pin<Box<dyn Future<Output = Result<FixedWindowIncrement, StoreError>> + Send + 'a>>;

pub trait FixedWindowStore: Send + Sync {
    fn increment<'a>(&'a self, key: &'a str, window: Duration) -> StoreFuture<'a>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StoreError;

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("rate_limit_store_unavailable")
    }
}

impl std::error::Error for StoreError {}

impl FixedWindowStore for RedisService {
    fn increment<'a>(&'a self, key: &'a str, window: Duration) -> StoreFuture<'a> {
        Box::pin(async move {
            self.increment_fixed_window(key, window)
                .await
                .map_err(|_| StoreError)
        })
    }
}

#[derive(Clone)]
pub struct RateLimiter {
    key: Arc<[u8]>,
    backend: Backend,
}

#[derive(Clone)]
enum Backend {
    Memory(Arc<MemoryStore>),
    External(Arc<dyn FixedWindowStore>),
}

const SHARDS: usize = 32;
const MAX_ENTRIES_PER_SHARD: usize = 2_048;
const CLEANUP_BUDGET: usize = 16;

#[derive(Default)]
struct MemoryStore {
    hash: RandomState,
    shards: [Mutex<MemoryState>; SHARDS],
}

#[derive(Default)]
struct MemoryState {
    entries: HashMap<Arc<str>, MemoryEntry>,
    expirations: BTreeSet<(Instant, Arc<str>)>,
}

struct MemoryEntry {
    count: u64,
    expires_at: Instant,
}

impl MemoryStore {
    async fn increment(
        &self,
        key: String,
        window: Duration,
    ) -> Result<FixedWindowIncrement, ApiError> {
        let index = self.hash.hash_one(&key) as usize & (SHARDS - 1);
        let mut shard = self.shards.get(index).ok_or_else(unavailable)?.lock().await;
        shard.increment(&key, window, Instant::now())
    }
}

impl MemoryState {
    fn increment(
        &mut self,
        key: &str,
        window: Duration,
        now: Instant,
    ) -> Result<FixedWindowIncrement, ApiError> {
        // Each live key owns exactly one deadline. Never evict a live quota.
        for _ in 0..CLEANUP_BUDGET {
            if self.expirations.first().is_none_or(|(end, _)| *end > now) {
                break;
            }
            if let Some((_, expired)) = self.expirations.pop_first() {
                self.entries.remove(&expired);
            }
        }
        // The requested key may still be in a backlog of simultaneous expirations.
        if self
            .entries
            .get(key)
            .is_some_and(|entry| entry.expires_at <= now)
            && let Some((old, entry)) = self.entries.remove_entry(key)
        {
            self.expirations.remove(&(entry.expires_at, old));
        }
        if let Some(entry) = self.entries.get_mut(key) {
            entry.count = entry.count.checked_add(1).ok_or_else(unavailable)?;
            let remaining = entry.expires_at.saturating_duration_since(now);
            return Ok(FixedWindowIncrement {
                count: entry.count,
                ttl_millis: i64::try_from(remaining.as_nanos().div_ceil(1_000_000))
                    .map_err(|_| unavailable())?,
            });
        }
        if self.entries.len() >= MAX_ENTRIES_PER_SHARD {
            return Err(unavailable());
        }
        let expires_at = now.checked_add(window).ok_or_else(unavailable)?;
        let ttl_millis = i64::try_from(window.as_millis()).map_err(|_| unavailable())?;
        let key: Arc<str> = Arc::from(key);
        self.expirations.insert((expires_at, Arc::clone(&key)));
        self.entries.insert(
            key,
            MemoryEntry {
                count: 1,
                expires_at,
            },
        );
        Ok(FixedWindowIncrement {
            count: 1,
            ttl_millis,
        })
    }
}

impl RateLimiter {
    pub fn memory(key: &SecretString) -> Self {
        Self {
            key: Arc::from(key.expose_secret().as_bytes()),
            backend: Backend::Memory(Arc::new(MemoryStore::default())),
        }
    }

    pub fn redis(key: &SecretString, redis: RedisService) -> Self {
        Self::with_store(key, Arc::new(redis))
    }

    pub fn with_store(key: &SecretString, store: Arc<dyn FixedWindowStore>) -> Self {
        Self {
            key: Arc::from(key.expose_secret().as_bytes()),
            backend: Backend::External(store),
        }
    }

    pub async fn enforce(
        &self,
        name: &str,
        identity: &str,
        policy: &LimitPolicy,
        error_code: &'static str,
    ) -> Result<(), ApiError> {
        let storage_key = self.storage_key(name, identity)?;
        let window_ms = i64::try_from(policy.window.as_millis()).map_err(|_| unavailable())?;
        if window_ms == 0 || !policy.window.subsec_nanos().is_multiple_of(1_000_000) {
            return Err(unavailable());
        }
        let result = match &self.backend {
            Backend::Memory(store) => store.increment(storage_key, policy.window).await?,
            Backend::External(store) => store
                .increment(&storage_key, policy.window)
                .await
                .map_err(|_| unavailable())?,
        };
        // Negative PTTL means missing key or missing expiry. Zero is the final millisecond.
        if result.count == 0 || result.ttl_millis < 0 {
            return Err(unavailable());
        }
        if result.count > policy.max {
            let seconds = (result.ttl_millis as u64).div_ceil(1_000).max(1);
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                error_code,
                "Too many requests were sent. Please try again later.",
            )
            .with_retry_after(seconds));
        }
        Ok(())
    }

    fn storage_key(&self, name: &str, identity: &str) -> Result<String, ApiError> {
        let mut hmac = Hmac::<Sha256>::new_from_slice(&self.key).map_err(|_| unavailable())?;
        hmac.update(name.as_bytes());
        hmac.update(b":");
        hmac.update(identity.as_bytes());
        let digest = hmac.finalize().into_bytes();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            write!(&mut hex, "{byte:02x}").map_err(|_| unavailable())?;
        }
        Ok(format!("histae:rate-limit:{name}:{hex}"))
    }
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "rate_limit_unavailable",
        "Request protection is temporarily unavailable.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SecretString {
        SecretString::new("0123456789abcdef0123456789abcdef".to_owned())
    }

    #[tokio::test]
    async fn memory_window_matches_the_nest_limit_and_retry_after_contract() {
        let limiter = RateLimiter::memory(&key());
        let policy = LimitPolicy {
            max: 1,
            window: Duration::from_millis(10_000),
        };
        assert_eq!(
            limiter
                .enforce(
                    "messages",
                    "raw-user-id",
                    &policy,
                    "message_rate_limit_exceeded"
                )
                .await,
            Ok(())
        );
        let error = limiter
            .enforce(
                "messages",
                "raw-user-id",
                &policy,
                "message_rate_limit_exceeded",
            )
            .await
            .expect_err("second request must be limited");
        assert_eq!(error.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error.code(), "message_rate_limit_exceeded");
    }

    #[test]
    fn saturation_never_evicts_active_quotas_and_expiry_is_bounded() {
        let mut state = MemoryState::default();
        let now = Instant::now();
        let window = Duration::from_secs(2);
        for id in 0..MAX_ENTRIES_PER_SHARD {
            state.increment(&id.to_string(), window, now).unwrap();
        }
        assert_eq!(
            state.increment("new", window, now).unwrap_err(),
            unavailable()
        );
        let next = state
            .increment("0", window, now + Duration::from_micros(1))
            .unwrap();
        assert_eq!((next.count, next.ttl_millis), (2, 2000));
        let reset = state.increment("999", window, now + window).unwrap();
        assert_eq!(reset.count, 1);
        assert_eq!(state.entries.len(), MAX_ENTRIES_PER_SHARD - CLEANUP_BUDGET);
        assert_eq!(state.expirations.len(), state.entries.len());
    }

    #[tokio::test]
    async fn concurrent_callers_share_the_same_counter() {
        let limiter = RateLimiter::memory(&key());
        let mut calls = tokio::task::JoinSet::new();
        for _ in 0..32 {
            let limiter = limiter.clone();
            calls.spawn(async move {
                let policy = LimitPolicy {
                    max: 3,
                    window: Duration::from_secs(60),
                };
                limiter
                    .enforce("messages", "same", &policy, "limited")
                    .await
            });
        }
        let mut accepted = 0;
        while let Some(call) = calls.join_next().await {
            match call.unwrap() {
                Ok(()) => accepted += 1,
                Err(error) => assert_eq!(error.status(), StatusCode::TOO_MANY_REQUESTS),
            }
        }
        assert_eq!(accepted, 3);
    }

    #[test]
    fn hashes_the_identity_before_constructing_the_storage_key() {
        let limiter = RateLimiter::memory(&key());
        let storage_key = limiter
            .storage_key("messages", "raw-user-id")
            .expect("fixture key is valid");
        assert!(storage_key.starts_with("histae:rate-limit:messages:"));
        assert!(!storage_key.contains("raw-user-id"));
        assert_eq!(storage_key.len(), "histae:rate-limit:messages:".len() + 64);
    }
}
