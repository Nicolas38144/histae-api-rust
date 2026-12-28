use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use uuid::Uuid;

use super::cursor::FeedCursorCodec;
use super::domain::{
    DiscoveryCursor, DiscoverySettings, DiscoveryStatus, FeedCandidate, SwipeDecision,
};
use super::store::{DiscoveryRepository, DiscoveryStoreError, SwipeStore};
use crate::infra::postgres::DatabaseError;
use crate::infra::postgres_locks::AccountActivityError;
use crate::matches::domain::PublicMatch;
use crate::matches::service::{MatchError, MatchEventPublisher};
use crate::shared::datetime::wire_millis;

const MAX_FEED_BATCHES: usize = 6;
const MAX_FEED_CANDIDATES: usize = 1_024;
const FEED_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscoveryError {
    InvalidFeedRequest,
    InvalidCursor,
    InvalidSwipeRequest,
    NotReady,
    CandidateNotFound,
    SwipeAlreadyRecorded,
    Unavailable,
    Database(DatabaseError),
    AccountActivity(AccountActivityError),
    Match(MatchError),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = match self {
            Self::InvalidFeedRequest => "invalid_feed_request",
            Self::InvalidCursor => "invalid_cursor",
            Self::InvalidSwipeRequest => "invalid_swipe_request",
            Self::NotReady => "discovery_not_ready",
            Self::CandidateNotFound => "discovery_candidate_not_found",
            Self::SwipeAlreadyRecorded => "swipe_already_recorded",
            Self::Unavailable => "discovery_unavailable",
            Self::Database(error) => error.safe_code(),
            Self::AccountActivity(error) => error.safe_code(),
            Self::Match(_) => "match_error",
        };
        formatter.write_str(code)
    }
}

impl std::error::Error for DiscoveryError {}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FeedPage {
    pub profiles: Vec<FeedCandidate>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SwipeResponse {
    pub decision: SwipeDecision,
    pub matched: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#match: Option<PublicMatch>,
}

#[derive(Clone)]
pub struct DiscoveryService {
    repository: Arc<dyn DiscoveryRepository>,
    swipes: Arc<dyn SwipeStore>,
    events: Arc<dyn MatchEventPublisher>,
    cursors: FeedCursorCodec,
}

impl DiscoveryService {
    pub fn new(
        repository: Arc<dyn DiscoveryRepository>,
        swipes: Arc<dyn SwipeStore>,
        events: Arc<dyn MatchEventPublisher>,
        cursors: FeedCursorCodec,
    ) -> Self {
        Self {
            repository,
            swipes,
            events,
            cursors,
        }
    }

    pub async fn settings(&self, user_id: Uuid) -> Result<DiscoverySettings, DiscoveryError> {
        self.repository
            .paused(user_id)
            .await
            .map(|paused| DiscoverySettings { paused })
            .map_err(repository_error)
    }

    pub async fn set_paused(
        &self,
        actor: crate::identity::mobile::MobileActor,
        paused: bool,
    ) -> Result<DiscoverySettings, DiscoveryError> {
        self.repository
            .set_paused(actor, paused)
            .await
            .map(|paused| DiscoverySettings { paused })
            .map_err(repository_error)
    }

    pub async fn status(&self, user_id: Uuid) -> Result<DiscoveryStatus, DiscoveryError> {
        let row = self
            .repository
            .status(user_id)
            .await
            .map_err(repository_error)?;
        let required_actions = row.required_actions();
        Ok(DiscoveryStatus {
            ready: required_actions.is_empty(),
            required_actions,
            presence_expires_at: row.location.discovery_until.map(wire_millis),
            location: row.location,
        })
    }

    pub async fn feed(
        &self,
        user_id: Uuid,
        limit: u32,
        raw_cursor: Option<&str>,
    ) -> Result<FeedPage, DiscoveryError> {
        if !(1..=100).contains(&limit) {
            return Err(DiscoveryError::InvalidFeedRequest);
        }
        tokio::time::timeout(FEED_TIMEOUT, self.select_page(user_id, limit, raw_cursor))
            .await
            .map_err(|_| DiscoveryError::Unavailable)?
    }

    async fn select_page(
        &self,
        user_id: Uuid,
        limit: u32,
        raw_cursor: Option<&str>,
    ) -> Result<FeedPage, DiscoveryError> {
        let mut cursor = match self.cursors.decode(user_id, raw_cursor) {
            Ok(cursor) => cursor,
            Err(error) => {
                // Preserve prerequisite-error precedence for malformed cursors.
                self.require_ready(user_id).await?;
                return Err(error);
            }
        };
        let mut seen: HashSet<Uuid> = cursor.iter().map(|position| position.id).collect();
        let mut visible = Vec::with_capacity((limit as usize).saturating_add(1));
        let mut batch_size = limit.saturating_add(1);
        let maximum_batch = 50_u32.max(batch_size.saturating_mul(4));
        let mut remaining = MAX_FEED_CANDIDATES;
        let mut exhausted = false;
        for _ in 0..MAX_FEED_BATCHES {
            if remaining == 0 || visible.len() > limit as usize {
                break;
            }
            let requested = batch_size.min(remaining as u32);
            let batch = match self.repository.feed_batch(user_id, requested, cursor).await {
                Ok(batch) => batch,
                Err(_) => {
                    // Resolve the former readiness/candidate error distinction
                    // on failures, keeping the normal path to one selection.
                    self.require_ready(user_id).await?;
                    return Err(DiscoveryError::Unavailable);
                }
            };
            if !batch.ready {
                return Err(DiscoveryError::NotReady);
            }
            let count = batch.candidates.len();
            if count > requested as usize {
                return Err(DiscoveryError::Unavailable);
            }
            remaining = remaining.saturating_sub(count);
            exhausted = count < requested as usize;
            let mut candidates = Vec::with_capacity(count);
            for row in batch.candidates {
                if !row.distance_km.is_finite()
                    || row.distance_km < 0.0
                    || cursor.is_some_and(|last| {
                        (row.distance_km, row.user_id) <= (last.distance_km, last.id)
                    })
                {
                    return Err(DiscoveryError::Unavailable);
                }
                cursor = Some(DiscoveryCursor {
                    distance_km: row.distance_km,
                    id: row.user_id,
                });
                // A position change may move a previously seen profile past the boundary.
                if seen.insert(row.user_id) {
                    candidates.push(row);
                }
            }
            if !candidates.is_empty() {
                // SQL filters the snapshot. Keep the second read for intervening swipes.
                let ids = candidates.iter().map(|row| row.user_id).collect();
                let swiped = self
                    .swipes
                    .swiped_target_ids(user_id, ids)
                    .await
                    .map_err(|_| DiscoveryError::Unavailable)?;
                visible.extend(
                    candidates
                        .into_iter()
                        .filter(|row| !swiped.contains(&row.user_id)),
                );
            }
            if exhausted {
                break;
            }
            batch_size = batch_size.saturating_mul(2).min(maximum_batch);
        }

        // Do not skip the lookahead row. If only excluded rows remain when the
        // scan budget runs out, resume after the last examined candidate.
        let resume = if visible.len() > limit as usize {
            visible.truncate(limit as usize);
            visible.last().map(|row| DiscoveryCursor {
                distance_km: row.distance_km,
                id: row.user_id,
            })
        } else if exhausted {
            None
        } else {
            cursor
        };
        let next_cursor = resume
            .map(|value| self.cursors.encode(user_id, value))
            .transpose()?;
        Ok(FeedPage {
            profiles: visible.into_iter().map(FeedCandidate::from).collect(),
            next_cursor,
        })
    }

    pub async fn swipe(
        &self,
        actor: crate::identity::mobile::MobileActor,
        target_id: Uuid,
        decision: SwipeDecision,
    ) -> Result<SwipeResponse, DiscoveryError> {
        let actor_id = actor.user_id;
        if actor_id.is_nil() || target_id.is_nil() || actor_id == target_id {
            return Err(DiscoveryError::InvalidSwipeRequest);
        }
        // Only the store can evaluate eligibility on the snapshot that writes
        // the decision and potentially creates a match.
        let recorded = self
            .swipes
            .record(actor, target_id, decision)
            .await
            .map_err(swipe_error)?;
        if !recorded.created && recorded.decision != decision {
            return Err(DiscoveryError::SwipeAlreadyRecorded);
        }
        let matched = recorded.matched;
        if let Some((item, true)) = &matched {
            self.events.created(item).await;
        }
        Ok(SwipeResponse {
            decision,
            matched: matched.is_some(),
            r#match: matched.map(|m| m.0),
        })
    }

    async fn require_ready(&self, user_id: Uuid) -> Result<(), DiscoveryError> {
        let ready = self
            .repository
            .is_ready(user_id)
            .await
            .map_err(repository_error)?;
        if ready {
            Ok(())
        } else {
            Err(DiscoveryError::NotReady)
        }
    }
}

fn repository_error(error: DiscoveryStoreError) -> DiscoveryError {
    match error {
        DiscoveryStoreError::Match(err) => DiscoveryError::Match(err.into()),
        DiscoveryStoreError::NotReady => DiscoveryError::NotReady,
        DiscoveryStoreError::CandidateNotFound => DiscoveryError::CandidateNotFound,
        DiscoveryStoreError::Database(error) => DiscoveryError::Database(error),
        DiscoveryStoreError::AccountActivity(error) => DiscoveryError::AccountActivity(error),
        DiscoveryStoreError::InvalidStoredData => {
            DiscoveryError::Database(DatabaseError::QueryFailed)
        }
    }
}

fn swipe_error(error: DiscoveryStoreError) -> DiscoveryError {
    match error {
        DiscoveryStoreError::Match(err) => DiscoveryError::Match(err.into()),
        DiscoveryStoreError::NotReady => DiscoveryError::NotReady,
        DiscoveryStoreError::CandidateNotFound => DiscoveryError::CandidateNotFound,
        DiscoveryStoreError::AccountActivity(error) => DiscoveryError::AccountActivity(error),
        DiscoveryStoreError::Database(error @ DatabaseError::SessionRevoked) => {
            DiscoveryError::Database(error)
        }
        DiscoveryStoreError::Database(_) | DiscoveryStoreError::InvalidStoredData => {
            DiscoveryError::Unavailable
        }
    }
}
