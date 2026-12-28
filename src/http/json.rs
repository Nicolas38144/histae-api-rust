//! Parse the wire representation once. Limit structural overhead independently
//! from the byte budget and never collapse duplicate keys before DTO validation.
use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

// A full store finance report has 1,000 objects with five fields each.
const MAX_VALUES: usize = 16_384;

#[derive(Clone)]
pub(super) struct ParsedJson(pub Value);

impl ParsedJson {
    pub fn parse(bytes: &[u8]) -> serde_json::Result<Self> {
        let mut input = serde_json::Deserializer::from_slice(bytes);
        let value = Budget(MAX_VALUES).deserialize(&mut input)?;
        input.end()?;
        Ok(Self(value))
    }
}

struct Budget(usize);

impl<'de> DeserializeSeed<'de> for &mut Budget {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<Value, D::Error> {
        self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| D::Error::custom("too many JSON values"))?;
        input.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for &mut Budget {
    type Value = Value;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(&mut *self)? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = map.next_value_seed(&mut *self)?;
            if values.insert(key, value).is_some() {
                return Err(A::Error::custom("duplicate JSON field"));
            }
        }
        Ok(Value::Object(values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_duplicate_keys_trailing_input_and_excessive_structure() {
        for input in [r#"{"a":{"b":1,"\u0062":2}}"#, "true false", "[0,]"] {
            assert!(ParsedJson::parse(input.as_bytes()).is_err());
        }
        let input = format!("[{}null]", "0,".repeat(MAX_VALUES - 1));
        assert!(ParsedJson::parse(input.as_bytes()).is_err());
        let sample = br#"{"a":[true,null,-1,2.1,3,"x"]}"#;
        assert_eq!(
            ParsedJson::parse(sample).unwrap().0,
            serde_json::from_slice::<Value>(sample).unwrap()
        );
    }
}
