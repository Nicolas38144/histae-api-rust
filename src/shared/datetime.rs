//! UTC conversions shared by HTTP, event payloads and PostgreSQL cursors.
use std::fmt;

use serde::Serializer;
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

pub(crate) fn signed_between(later: OffsetDateTime, earlier: OffsetDateTime) -> SignedDuration {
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

pub(crate) fn from_unix_millis(value: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(value).checked_mul(1_000_000)?).ok()
}

pub(crate) fn from_unix_micros(value: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(value).checked_mul(1_000)?).ok()
}

// Each format is a persisted or public contract. Automatic precision keeps
// whole groups of three digits, unlike the default RFC 3339 formatter.
#[derive(Clone, Copy)]
enum Layout {
    Millis,
    Micros,
    Json,
    ReviewCycle,
    #[cfg(any(test, feature = "webauthn-probe"))]
    SupportEvent,
}

struct Timestamp(OffsetDateTime, Layout);

impl fmt::Display for Timestamp {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(at, layout) = *self;
        let utc = at.checked_to_offset(UtcOffset::UTC).unwrap_or(at);
        let date = utc.date();
        let (h, m, s, ns) = utc.time().as_hms_nano();
        let (separator, suffix) = match layout {
            #[cfg(any(test, feature = "webauthn-probe"))]
            Layout::SupportEvent => (' ', " UTC"),
            Layout::ReviewCycle => ('T', "+00:00"),
            _ => ('T', "Z"),
        };
        write!(out, "{date}{separator}{h:02}:{m:02}:{s:02}")?;
        match layout {
            Layout::Millis => write!(out, ".{:03}", utc.millisecond())?,
            Layout::Micros => write!(out, ".{:06}", utc.microsecond())?,
            _ if ns == 0 => {}
            _ if ns.is_multiple_of(1_000_000) => write!(out, ".{:03}", utc.millisecond())?,
            _ if ns.is_multiple_of(1_000) => write!(out, ".{:06}", utc.microsecond())?,
            _ => write!(out, ".{ns:09}")?,
        }
        // Keep the actual offset if a Rust caller supplies an instant outside UTC's range.
        if utc.offset().is_utc() {
            out.write_str(suffix)
        } else {
            write!(out, "{}", utc.offset())
        }
    }
}

pub fn wire_millis(at: OffsetDateTime) -> String {
    Timestamp(at, Layout::Millis).to_string()
}

pub(crate) fn wire_micros(at: OffsetDateTime) -> String {
    Timestamp(at, Layout::Micros).to_string()
}

pub fn rfc3339(at: OffsetDateTime) -> String {
    Timestamp(at, Layout::Json).to_string()
}

pub(crate) fn cycle_timestamp(at: OffsetDateTime) -> String {
    Timestamp(at, Layout::ReviewCycle).to_string()
}

#[cfg(any(test, feature = "webauthn-probe"))]
pub(crate) fn support_event_timestamp(at: OffsetDateTime) -> String {
    Timestamp(at, Layout::SupportEvent).to_string()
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

pub(crate) mod timestamp {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};
    use time::OffsetDateTime;

    use super::{Layout, Timestamp, parse_timestamp};

    pub fn serialize<S: Serializer>(
        value: &OffsetDateTime,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&Timestamp(*value, Layout::Json))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<OffsetDateTime, D::Error> {
        parse_timestamp(&String::deserialize(input)?).map_err(D::Error::custom)
    }
}

pub(crate) mod optional_timestamp {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};
    use time::OffsetDateTime;

    use super::{parse_timestamp, timestamp};

    pub fn serialize<S: Serializer>(
        value: &Option<OffsetDateTime>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(at) => timestamp::serialize(at, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        input: D,
    ) -> Result<Option<OffsetDateTime>, D::Error> {
        Option::<String>::deserialize(input)?
            .as_deref()
            .map(parse_timestamp)
            .transpose()
            .map_err(D::Error::custom)
    }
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
    fn json_preserves_missing_and_null_options_and_normalizes_offsets() {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Payload {
            #[serde(with = "timestamp")]
            at: OffsetDateTime,
            #[serde(default, with = "optional_timestamp")]
            until: Option<OffsetDateTime>,
        }

        for extra in ["", r#","until":null"#] {
            let input = format!(r#"{{"at":"2030-01-01T01:00:00+01:00"{extra}}}"#);
            let payload: Payload = serde_json::from_str(&input).unwrap();
            assert_eq!(
                serde_json::to_string(&payload).unwrap(),
                r#"{"at":"2030-01-01T00:00:00Z","until":null}"#
            );
        }
        let input = r#"{"at":"2030-01-01T00:00:00Z","until":"2030-01-02T00:00:00.123400Z"}"#;
        let payload: Payload = serde_json::from_str(input).unwrap();
        assert_eq!(serde_json::to_string(&payload).unwrap(), input);
        assert!(serde_json::from_str::<Payload>(r#"{"at":null}"#).is_err());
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
