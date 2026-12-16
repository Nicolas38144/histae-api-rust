use histae_api_rust::matches::store::MatchActor;
use uuid::Uuid;

pub fn actor(user_id: Uuid) -> MatchActor {
    MatchActor {
        user_id,
        session_id: user_id,
        access_expires_at_seconds: u64::MAX,
    }
}
