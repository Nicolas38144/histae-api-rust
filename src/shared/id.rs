//! Fallible ID generation. The convenience UUID constructors panic on OS RNG
//! failure. Never retry with a predictable ID or a weaker source of randomness.
use std::{
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::{Builder, Uuid};

#[derive(Debug, Clone, Copy)]
pub(crate) struct IdUnavailable;

pub(crate) fn v4() -> Result<Uuid, IdUnavailable> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| IdUnavailable)?;
    Ok(Builder::from_random_bytes(bytes).into_uuid())
}

// Keep the in-process ordering of Uuid::now_v7, including clock rollback.
// RFC 9562 §6.2, method 1. Randomize a 42-bit counter with a spare high
// bit at the start of each millisecond. Refresh the low 32 bits on every ID.
#[derive(Default)]
struct Sequence(Option<(u64, u64)>);

impl Sequence {
    fn next(&mut self, millis: u64, random: [u8; 12]) -> Result<Uuid, IdUnavailable> {
        let [a, b, c, d, e, f, g, h, i, j, k, l] = random;
        let (ms, n) = match self.0 {
            Some((last, n)) if last >= millis => (last, n.checked_add(1).ok_or(IdUnavailable)?),
            _ => (millis, u64::from_be_bytes([a, b, c, d, e, f, g, h]) >> 23),
        };
        if ms >= (1 << 48) || n >= (1 << 42) {
            return Err(IdUnavailable);
        }
        // Leave the version nibble and the two RFC variant bits to Builder.
        let [_, _, a, b, c, d, e, f] = (((n >> 30) << 32) | (n & 0x3fff_ffff)).to_be_bytes();
        self.0 = Some((ms, n));
        Ok(Builder::from_unix_timestamp_millis(ms, &[a, b, c, d, e, f, i, j, k, l]).into_uuid())
    }
}

pub(crate) fn v7() -> Result<Uuid, IdUnavailable> {
    static SEQUENCE: Mutex<Sequence> = Mutex::new(Sequence(None));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| IdUnavailable)?;
    let millis = u64::try_from(now.as_millis()).map_err(|_| IdUnavailable)?;
    let mut random = [0; 12];
    getrandom::fill(&mut random).map_err(|_| IdUnavailable)?;
    SEQUENCE
        .lock()
        .map_err(|_| IdUnavailable)?
        .next(millis, random)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v7_order_survives_rollback_and_variant_boundary() {
        let mut ids = Sequence(Some((1234, (1 << 30) - 2)));
        let first = ids.next(1234, [255; 12]).unwrap();
        let second = ids.next(1233, [0; 12]).unwrap();
        let third = ids.next(1235, [0; 12]).unwrap();
        assert!(first < second && second < third);
        for id in [first, second, third] {
            assert_eq!(id.get_version_num(), 7);
            assert_eq!(id.get_variant(), uuid::Variant::RFC4122);
        }
        assert_eq!(second.get_timestamp().unwrap().to_unix(), (1, 234_000_000));
        assert_eq!(v4().unwrap().get_version_num(), 4);
    }
    #[test]
    fn exhausted_sequence_never_wraps() {
        let mut ids = Sequence(Some((0, (1 << 42) - 1)));
        assert!(ids.next(0, [0; 12]).is_err());
        assert!(ids.next(1 << 48, [0; 12]).is_err());
        assert!(ids.next(1, [0; 12]).is_ok());
    }
}
