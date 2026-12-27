use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, SignedDuration};
use uuid::Uuid;

use crate::{config::LocationPolicy, profiles::domain::Sex};

pub const SWIPE_RETENTION_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwipeDecision {
    Like,
    Pass,
}

impl SwipeDecision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Like => "like",
            Self::Pass => "pass",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "like" => Some(Self::Like),
            "pass" => Some(Self::Pass),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiscoveryCursor {
    pub distance_km: f64,
    pub id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FeedProfileAnswer {
    pub question_id: Uuid,
    pub code: String,
    pub question: String,
    pub answer: String,
    pub position: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveryCandidateRow {
    pub user_id: Uuid,
    pub firstname: String,
    pub age: i32,
    pub sex: Sex,
    pub bio: Option<String>,
    pub distance_km: f64,
    pub traits: Vec<String>,
    pub profile_answers: Vec<FeedProfileAnswer>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveryBatch {
    pub ready: bool,
    pub candidates: Vec<DiscoveryCandidateRow>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FeedCandidate {
    pub user_id: Uuid,
    pub firstname: String,
    pub age: i32,
    pub sex: Sex,
    pub bio: Option<String>,
    pub distance_km: f64,
    pub traits: Vec<String>,
    pub profile_answers: Vec<FeedProfileAnswer>,
}

impl From<DiscoveryCandidateRow> for FeedCandidate {
    fn from(value: DiscoveryCandidateRow) -> Self {
        Self {
            user_id: value.user_id,
            firstname: value.firstname,
            age: value.age,
            sex: value.sex,
            bio: value.bio,
            // Keep the numeric contract without publishing sub-kilometre ranges.
            // Stored locations are coarse cell centres, including for filtering
            // and ordering; rounding alone would not prevent repeated probing.
            distance_km: (value.distance_km / 5.0).ceil().max(1.0) * 5.0,
            traits: value.traits,
            profile_answers: value.profile_answers,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryRequiredAction {
    Profile,
    Sex,
    Photo,
    Preferences,
    SensitiveDataConsent,
    LocationConsent,
    FreshPresence,
    ResumeDiscovery,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscoveryStatusRow {
    pub paused: bool,
    pub has_profile: bool,
    pub has_sex: bool,
    pub has_approved_photo: bool,
    pub has_preferences: bool,
    pub has_sensitive_consent: bool,
    pub has_location_consent: bool,
    pub location: DiscoveryLocation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryLocationStatus {
    Recent,
    ValidZone,
    Expired,
    Missing,
    ConsentRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DiscoveryLocation {
    pub status: DiscoveryLocationStatus,
    #[serde(serialize_with = "crate::shared::datetime::serialize_optional_timestamp")]
    pub fresh_until: Option<OffsetDateTime>,
    #[serde(serialize_with = "crate::shared::datetime::serialize_optional_timestamp")]
    pub discovery_until: Option<OffsetDateTime>,
}

impl DiscoveryLocation {
    pub fn from_observation(
        updated_at: Option<OffsetDateTime>,
        now: OffsetDateTime,
        consent: bool,
        policy: LocationPolicy,
    ) -> Option<Self> {
        use DiscoveryLocationStatus::*;
        if consent && let Some(updated_at) = updated_at.filter(|at| *at <= now) {
            let fresh_until =
                updated_at.checked_add(SignedDuration::try_from(policy.freshness).ok()?)?;
            let discovery_until =
                updated_at.checked_add(SignedDuration::try_from(policy.discovery).ok()?)?;
            let status = if now >= discovery_until {
                Expired
            } else if now >= fresh_until {
                ValidZone
            } else {
                Recent
            };
            return Some(Self {
                status,
                fresh_until: Some(fresh_until),
                discovery_until: Some(discovery_until),
            });
        }
        Some(Self {
            status: if consent { Missing } else { ConsentRequired },
            fresh_until: None,
            discovery_until: None,
        })
    }

    fn usable(self) -> bool {
        matches!(
            self.status,
            DiscoveryLocationStatus::Recent | DiscoveryLocationStatus::ValidZone
        )
    }
}

impl DiscoveryStatusRow {
    pub fn required_actions(&self) -> Vec<DiscoveryRequiredAction> {
        let mut actions = Vec::new();
        if self.paused {
            actions.push(DiscoveryRequiredAction::ResumeDiscovery);
        }
        if !self.has_profile {
            actions.push(DiscoveryRequiredAction::Profile);
        } else if !self.has_sex {
            actions.push(DiscoveryRequiredAction::Sex);
        }
        if !self.has_preferences {
            actions.push(DiscoveryRequiredAction::Preferences);
        }
        if !self.has_approved_photo {
            actions.push(DiscoveryRequiredAction::Photo);
        }
        if !self.has_sensitive_consent {
            actions.push(DiscoveryRequiredAction::SensitiveDataConsent);
        }
        if !self.has_location_consent {
            actions.push(DiscoveryRequiredAction::LocationConsent);
        }
        if !self.location.usable() {
            actions.push(DiscoveryRequiredAction::FreshPresence);
        }
        actions
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DiscoverySettings {
    pub paused: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct DiscoveryStatus {
    pub ready: bool,
    pub required_actions: Vec<DiscoveryRequiredAction>,
    pub presence_expires_at: Option<String>,
    pub location: DiscoveryLocation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwipeRecord {
    pub actor_id: Uuid,
    pub target_id: Uuid,
    pub decision: SwipeDecision,
    pub swiped_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedSwipe {
    /// The public result and whether to notify the realtime publisher after commit.
    pub matched: Option<(crate::matches::domain::PublicMatch, bool)>,
    pub created: bool,
    pub decision: SwipeDecision,
}

#[cfg(test)]
mod tests {
    #[test]
    fn unrepresentable_location_deadline_is_not_a_valid_location() {
        let now = time::PrimitiveDateTime::MAX.assume_utc();
        assert!(
            DiscoveryLocation::from_observation(Some(now), now, true, LocationPolicy::default())
                .is_none()
        );
    }

    use super::*;

    #[test]
    fn location_boundaries_and_consent_are_checked_independently() {
        use DiscoveryLocationStatus::*;
        let updated_at = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let policy = LocationPolicy::default();
        let hour = SignedDuration::hours(1);
        let day = SignedDuration::hours(24);
        let tick = SignedDuration::microseconds(1);
        for (age, expected, usable) in [
            (SignedDuration::minutes(30), Recent, true),
            (hour - tick, Recent, true),
            (hour, ValidZone, true),
            (hour + tick, ValidZone, true),
            (SignedDuration::hours(2), ValidZone, true),
            (day - tick, ValidZone, true),
            (day, Expired, false),
            (day + tick, Expired, false),
        ] {
            let location = DiscoveryLocation::from_observation(
                Some(updated_at),
                updated_at + age,
                true,
                policy,
            )
            .expect("valid observation deadline");
            assert_eq!(location.status, expected);
            assert_eq!(location.usable(), usable);
            assert_eq!(location.fresh_until, Some(updated_at + hour));
            assert_eq!(location.discovery_until, Some(updated_at + day));
        }
        let revoked =
            DiscoveryLocation::from_observation(Some(updated_at), updated_at, false, policy)
                .expect("valid observation deadline");
        assert_eq!(revoked.status, ConsentRequired);
        assert_eq!(revoked.discovery_until, None);
        assert_eq!(
            DiscoveryLocation::from_observation(None, updated_at, true, policy)
                .expect("valid observation deadline")
                .status,
            Missing
        );
    }

    fn ready_row() -> DiscoveryStatusRow {
        let now = OffsetDateTime::now_utc();
        DiscoveryStatusRow {
            paused: false,
            has_profile: true,
            has_sex: true,
            has_approved_photo: true,
            has_preferences: true,
            has_sensitive_consent: true,
            has_location_consent: true,
            location: DiscoveryLocation::from_observation(
                Some(now),
                now,
                true,
                LocationPolicy::default(),
            )
            .expect("valid observation deadline"),
        }
    }

    #[test]
    fn preserves_required_action_order_and_profile_sex_exclusivity() {
        let mut row = DiscoveryStatusRow {
            paused: true,
            has_profile: false,
            has_sex: false,
            has_approved_photo: false,
            has_preferences: false,
            has_sensitive_consent: false,
            has_location_consent: false,
            location: DiscoveryLocation::from_observation(
                None,
                OffsetDateTime::now_utc(),
                false,
                LocationPolicy::default(),
            )
            .expect("valid observation deadline"),
        };
        assert_eq!(
            row.required_actions(),
            vec![
                DiscoveryRequiredAction::ResumeDiscovery,
                DiscoveryRequiredAction::Profile,
                DiscoveryRequiredAction::Preferences,
                DiscoveryRequiredAction::Photo,
                DiscoveryRequiredAction::SensitiveDataConsent,
                DiscoveryRequiredAction::LocationConsent,
                DiscoveryRequiredAction::FreshPresence,
            ]
        );
        row.has_profile = true;
        assert_eq!(row.required_actions()[1], DiscoveryRequiredAction::Sex);
    }

    #[test]
    fn an_approved_photo_is_an_independent_discovery_requirement() {
        let mut row = ready_row();
        assert!(row.required_actions().is_empty());
        row.has_approved_photo = false;
        assert_eq!(row.required_actions(), vec![DiscoveryRequiredAction::Photo]);
    }
}
