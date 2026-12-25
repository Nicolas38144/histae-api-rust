//! Shared base64url cursor format. Each endpoint keeps its own length checks,
//! error codes, timestamp precision and rules for accepting older clients.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

#[derive(Serialize)]
struct Encoded<'a> {
    at: &'a str,
    id: Uuid,
}

pub(crate) fn encode(at: &str, id: Uuid) -> serde_json::Result<String> {
    serde_json::to_vec(&Encoded { at, id }).map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
}

/// The extra row signals another page. The cursor identifies the last row
/// returned to the caller, so the extra row is still visible on the next page.
pub(crate) fn next<T>(
    rows: &[T],
    limit: u32,
    fields: impl FnOnce(&T) -> (&str, Uuid),
) -> serde_json::Result<Option<String>> {
    let limit = limit as usize;
    if rows.len() <= limit {
        return Ok(None);
    }
    rows.get(..limit)
        .and_then(|page| page.last())
        .map(fields)
        .map(|(at, id)| encode(at, id))
        .transpose()
}

fn decode<T: DeserializeOwned>(value: &str) -> Option<T> {
    let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn parse_timestamp(value: &str) -> Option<DateTime<Utc>> {
    let (date, fraction) = value.strip_suffix('Z')?.rsplit_once('.')?;
    if date.len() != 19
        || !(3..=6).contains(&fraction.len())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|at| at.to_utc())
}

#[derive(Deserialize)]
struct Wire {
    at: String,
    id: String,
}

/// List endpoints allow extra JSON fields but require the hyphenated UUID.
pub(crate) fn decode_page(value: &str) -> Option<(DateTime<Utc>, Uuid)> {
    let Wire { at, id } = decode(value)?;
    let id = crate::shared::validation::hyphenated_uuid(&id)?;
    if !crate::shared::validation::is_versioned_uuid(id) {
        return None;
    }
    Some((parse_timestamp(&at)?, id))
}

/// Sessions and privacy requests accept the UUID spellings understood by
/// uuid::Uuid, reject unknown fields and preserve the original mobile timestamp.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictWire {
    at: String,
    id: String,
}

pub(crate) struct StrictCursor {
    pub at: DateTime<Utc>,
    pub original_at: String,
    pub id: Uuid,
}

pub(crate) fn decode_strict(value: &str) -> Option<StrictCursor> {
    let StrictWire { at, id } = decode(value)?;
    let id = Uuid::parse_str(&id).ok()?;
    if !crate::shared::validation::is_versioned_uuid(id) {
        return None;
    }
    Some(StrictCursor {
        at: parse_timestamp(&at)?,
        original_at: at,
        id,
    })
}

/// Dead letters accept any hyphenated UUID and only milliseconds or microseconds.
pub(crate) fn decode_dead_letter(value: &str) -> Option<(DateTime<Utc>, Uuid)> {
    let Wire { at, id } = decode(value)?;
    if !matches!(at.len(), 24 | 27) {
        return None;
    }
    Some((
        parse_timestamp(&at)?,
        crate::shared::validation::hyphenated_uuid(&id)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2030-01-01T00:00:00.123456Z";
    const ID: &str = "01890b2e-fdad-7a8a-9938-983499b61c46";

    #[test]
    fn cursor_bytes_and_page_boundaries_remain_compatible() {
        let id = Uuid::parse_str(ID).unwrap();
        let rows = [id, Uuid::nil()];
        let expected = URL_SAFE_NO_PAD.encode(format!(r#"{{"at":"{AT}","id":"{ID}"}}"#));
        assert_eq!(
            next(&rows, 1, |id| (AT, *id)).unwrap(),
            Some(expected.clone())
        );
        assert_eq!(decode_page(&expected).unwrap().1, id);
        for limit in [0, 2, u32::MAX] {
            assert_eq!(next(&rows, limit, |id| (AT, *id)).unwrap(), None);
        }
        assert_eq!(next::<Uuid>(&[], 1, |id| (AT, *id)).unwrap(), None);
    }

    #[test]
    fn policies_preserve_distinct_uuid_spelling_and_unknown_field_rules() {
        let extended = URL_SAFE_NO_PAD.encode(format!(r#"{{"at":"{AT}","id":"{ID}","extra":1}}"#));
        assert!(decode_page(&extended).is_some());
        assert!(decode_dead_letter(&extended).is_some());
        assert!(decode_strict(&extended).is_none());
        let compact = ID.replace('-', "");
        let raw = URL_SAFE_NO_PAD.encode(format!(r#"{{"at":"{AT}","id":"{compact}"}}"#));
        assert!(decode_page(&raw).is_none());
        assert!(decode_dead_letter(&raw).is_none());
        assert_eq!(decode_strict(&raw).unwrap().original_at, AT);
        for id in [
            Uuid::nil(),
            Uuid::max(),
            Uuid::parse_str("01890b2e-fdad-9a8a-9938-983499b61c46").unwrap(),
            Uuid::parse_str("01890b2e-fdad-7a8a-0938-983499b61c46").unwrap(),
        ] {
            let raw = encode(AT, id).unwrap();
            assert!(decode_dead_letter(&raw).is_some());
            assert!(decode_strict(&raw).is_none());
            assert!(decode_page(&raw).is_none());
        }
    }

    #[test]
    fn precision_and_invalid_inputs_keep_their_previous_contract() {
        let id = Uuid::parse_str(ID).unwrap();
        for digits in 2..=7 {
            let at = format!("2030-01-01T00:00:00.{}Z", "1".repeat(digits));
            let value = encode(&at, id).unwrap();
            assert_eq!(decode_page(&value).is_some(), (3..=6).contains(&digits));
            assert_eq!(decode_strict(&value).is_some(), (3..=6).contains(&digits));
            assert_eq!(
                decode_dead_letter(&value).is_some(),
                matches!(digits, 3 | 6)
            );
        }
        for invalid in [
            "!".into(),
            URL_SAFE_NO_PAD.encode("{}"),
            URL_SAFE_NO_PAD.encode(format!(r#"{{"at":"{AT}","id":"{ID}","id":"{ID}"}}"#)),
            format!("{}=", encode(AT, id).unwrap()),
            encode("2030-02-31T12:00:00.000Z", id).unwrap(),
            encode("2030-01-01T12:00:00.000+00:00", id).unwrap(),
        ] {
            assert!(decode_page(&invalid).is_none());
            assert!(decode_strict(&invalid).is_none());
            assert!(decode_dead_letter(&invalid).is_none());
        }
    }
}
