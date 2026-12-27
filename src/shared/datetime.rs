//! UTC conversions shared by HTTP, event payloads and PostgreSQL cursors.
use serde::{Deserialize, Deserializer, Serializer, de::Error as _};
use time::{
    Date, OffsetDateTime, SignedDuration, UtcOffset, format_description::well_known::Rfc3339,
    macros::format_description,
};

pub fn parse_date(value: &str) -> Result<Date, time::error::Parse> {
    Date::parse(value, format_description!("[year]-[month]-[day]"))
}

pub fn parse_timestamp(value: &str) -> Result<OffsetDateTime, time::Error> {
    // time accepts any single byte here. The HTTP contract only accepts T, t or a space.
    if !matches!(value.as_bytes().get(10), Some(b'T' | b't' | b' ')) {
        return Err(time::error::ParseFromDescription::InvalidComponent("separator").into());
    }
    let parsed = OffsetDateTime::parse(value, &Rfc3339)?;
    if parsed.offset().whole_hours().unsigned_abs() > 23 {
        return Err(time::error::ConversionRange.into());
    }
    parsed
        .checked_to_offset(UtcOffset::UTC)
        .ok_or(time::error::ConversionRange.into())
}

pub fn signed_between(later: OffsetDateTime, earlier: OffsetDateTime) -> SignedDuration {
    // Even the full range of calendar dates fits in SignedDuration's i64 seconds.
    SignedDuration::nanoseconds_i128(
        later
            .unix_timestamp_nanos()
            .saturating_sub(earlier.unix_timestamp_nanos()),
    )
}

// Floor rather than truncate for instants before 1970. All supported years fit i64.
pub fn unix_millis(at: OffsetDateTime) -> i64 {
    at.unix_timestamp_nanos().div_euclid(1_000_000) as i64
}

pub fn unix_micros(at: OffsetDateTime) -> i64 {
    at.unix_timestamp_nanos().div_euclid(1_000) as i64
}

pub fn from_unix_millis(value: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(value).checked_mul(1_000_000)?).ok()
}

pub fn from_unix_micros(value: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(value).checked_mul(1_000)?).ok()
}

// Each format is a persisted or public contract. Automatic precision keeps
// whole groups of three digits, unlike the default RFC 3339 formatter.
enum Layout {
    Millis,
    Micros,
    Json,
    ReviewCycle,
    #[cfg(any(test, feature = "webauthn-probe"))]
    SupportEvent,
}

fn timestamp(at: OffsetDateTime, layout: Layout) -> String {
    let utc = at.checked_to_offset(UtcOffset::UTC).unwrap_or(at);
    let date = utc.date();
    let (h, m, s, ns) = utc.time().as_hms_nano();
    let (separator, suffix) = match layout {
        #[cfg(any(test, feature = "webauthn-probe"))]
        Layout::SupportEvent => (' ', " UTC"),
        Layout::ReviewCycle => ('T', "+00:00"),
        _ => ('T', "Z"),
    };
    // Only possible for a non-UTC instant beyond the supported calendar.
    // The parser rejects these, but Rust callers may construct one directly.
    let offset;
    let suffix = if utc.offset().is_utc() {
        suffix
    } else {
        offset = utc.offset().to_string();
        &offset
    };
    let (fraction, digits) = match layout {
        Layout::Millis => (u32::from(utc.millisecond()), 3),
        Layout::Micros => (utc.microsecond(), 6),
        _ if ns == 0 => return format!("{date}{separator}{h:02}:{m:02}:{s:02}{suffix}"),
        _ if ns.is_multiple_of(1_000_000) => (u32::from(utc.millisecond()), 3),
        _ if ns.is_multiple_of(1_000) => (utc.microsecond(), 6),
        _ => (ns, 9),
    };
    format!("{date}{separator}{h:02}:{m:02}:{s:02}.{fraction:0digits$}{suffix}")
}

pub fn wire_millis(at: OffsetDateTime) -> String {
    timestamp(at, Layout::Millis)
}

pub(crate) fn wire_micros(at: OffsetDateTime) -> String {
    timestamp(at, Layout::Micros)
}

pub fn rfc3339(at: OffsetDateTime) -> String {
    timestamp(at, Layout::Json)
}

pub(crate) fn cycle_timestamp(at: OffsetDateTime) -> String {
    timestamp(at, Layout::ReviewCycle)
}

#[cfg(any(test, feature = "webauthn-probe"))]
pub(crate) fn support_event_timestamp(at: OffsetDateTime) -> String {
    timestamp(at, Layout::SupportEvent)
}

pub(crate) fn serialize_date<S: Serializer>(
    value: &Date,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

pub(crate) fn serialize_optional_date<S: Serializer>(
    value: &Option<Date>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(date) => serializer.collect_str(date),
        None => serializer.serialize_none(),
    }
}

pub(crate) fn serialize_timestamp<S: Serializer>(
    value: &OffsetDateTime,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&rfc3339(*value))
}

pub(crate) fn serialize_optional_timestamp<S: Serializer>(
    value: &Option<OffsetDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(at) => serialize_timestamp(at, serializer),
        None => serializer.serialize_none(),
    }
}

pub(crate) fn deserialize_timestamp<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<OffsetDateTime, D::Error> {
    parse_timestamp(&String::deserialize(input)?).map_err(D::Error::custom)
}

pub(crate) fn deserialize_optional_timestamp<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<OffsetDateTime>, D::Error> {
    Option::<String>::deserialize(input)?
        .map(|s| parse_timestamp(&s).map_err(D::Error::custom))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn wire_precision_and_review_cycle_are_stable_across_offsets() {
        for (fraction, expected) in [
            ("", ""),
            (".000", ""),
            (".1", ".100"),
            (".1234", ".123400"),
            (".123456", ".123456"),
            (".1234567", ".123456700"),
        ] {
            let at = parse_timestamp(&format!("2028-03-01T00:15:00{fraction}+01:00")).unwrap();
            assert_eq!(at.offset(), UtcOffset::UTC);
            assert_eq!(
                support_event_timestamp(at),
                format!("2028-02-29 23:15:00{expected} UTC")
            );
            assert_eq!(rfc3339(at), format!("2028-02-29T23:15:00{expected}Z"));
            assert_eq!(
                cycle_timestamp(at),
                format!("2028-02-29T23:15:00{expected}+00:00")
            );
        }
        let at = datetime!(2028-02-29 23:15:00.001002999 UTC);
        assert_eq!(wire_millis(at), "2028-02-29T23:15:00.001Z");
        assert_eq!(wire_micros(at), "2028-02-29T23:15:00.001002Z");
    }

    #[test]
    fn invalid_timestamps_and_unrepresentable_offsets_are_rejected() {
        for invalid in [
            "2030-01-01_12:00:00Z",
            "2026-02-29T00:00:00Z",
            "2030-01-01T12:00:00",
            "2030-01-01T12:00:00+24:00",
            "9999-12-31T23:59:59-01:00",
        ] {
            assert!(parse_timestamp(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn negative_unix_fractions_floor_and_out_of_range_inputs_fail() {
        let at = datetime!(1969-12-31 23:59:59.999999999 UTC);
        assert_eq!(unix_millis(at), -1);
        assert_eq!(unix_micros(at), -1);
        assert_eq!(
            from_unix_millis(-1),
            Some(datetime!(1969-12-31 23:59:59.999 UTC))
        );
        assert_eq!(
            from_unix_micros(-1),
            Some(datetime!(1969-12-31 23:59:59.999999 UTC))
        );
        for value in [i64::MIN, i64::MAX] {
            assert!(from_unix_millis(value).is_none());
            assert!(from_unix_micros(value).is_none());
        }
    }
}
