use histae_api_rust::shared::clock::Clock;
use time::OffsetDateTime;

pub struct FixedClock(pub OffsetDateTime);

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}
