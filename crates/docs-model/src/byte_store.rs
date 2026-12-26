//! Native documents store binary parts as base64. Older writers emitted byte arrays.
//! Decode each part directly into the document's shared storage.
use base64::{Engine, display::Base64Display, engine::general_purpose::STANDARD};
use serde::{
    Deserializer, Serialize, Serializer,
    de::{self, Deserialize, MapAccess, SeqAccess, Visitor},
    ser::SerializeMap,
};
use std::{collections::BTreeMap, fmt, sync::Arc};

type Parts = BTreeMap<String, Arc<Vec<u8>>>;

struct EncodedPart<'a> {
    display: Base64Display<'a, 'static, base64::engine::GeneralPurpose>,
}

impl Serialize for EncodedPart<'_> {
    fn serialize<S: Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        output.collect_str(&self.display)
    }
}

pub(crate) fn serialize<S: Serializer>(parts: &Parts, output: S) -> Result<S::Ok, S::Error> {
    let mut entries = output.serialize_map(Some(parts.len()))?;
    for (key, payload) in parts {
        entries.serialize_entry(key, &EncodedPart { display: Base64Display::new(payload, &STANDARD) })?;
    }
    entries.end()
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Parts, D::Error> {
    input.deserialize_map(PartMap)
}

struct PartMap;
struct Content;

impl<'de> Visitor<'de> for PartMap {
    type Value = Parts;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("named binary parts")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Parts, A::Error> {
        let mut result = Parts::default();
        while let Some(name) = entries.next_key::<String>()? {
            let DecodedPart(part) = entries.next_value()?;
            result.insert(name, part);
        }
        Ok(result)
    }
}

struct DecodedPart(Arc<Vec<u8>>);

impl<'de> Deserialize<'de> for DecodedPart {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(Content)
    }
}

impl<'de> Visitor<'de> for Content {
    type Value = DecodedPart;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a base64 payload or a sequence of unsigned bytes")
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
        // Reject impossible lengths before reserving memory for the decoded payload.
        if !text.len().is_multiple_of(4) {
            return Err(E::custom("invalid base64 length"));
        }
        let mut dest = Vec::new();
        dest.try_reserve_exact(text.len() / 4 * 3).map_err(E::custom)?;
        STANDARD.decode_vec(text, &mut dest).map_err(E::custom)?;
        Ok(DecodedPart(Arc::new(dest)))
    }
    fn visit_byte_buf<E: de::Error>(self, owned: Vec<u8>) -> Result<Self::Value, E> {
        Ok(DecodedPart(Arc::new(owned)))
    }
    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
        self.visit_byte_buf(bytes.to_vec())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut numbers: A) -> Result<Self::Value, A::Error> {
        let mut dest = Vec::new();
        while let Some(value) = numbers.next_element::<u8>()? {
            if dest.len() == dest.capacity() {
                dest.try_reserve(1).map_err(de::Error::custom)?;
            }
            dest.push(value);
        }
        Ok(DecodedPart(Arc::new(dest)))
    }
}

#[cfg(test)]
mod tests {
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    struct Archive(#[serde(with = "super")] super::Parts);

    #[test]
    fn canonical_output_from_mixed_input() {
        let archive: Archive = serde_json::from_str(r#"{"two":[77,97],"three":"TWFu","zero":[]}"#).unwrap();
        assert_eq!(serde_json::to_string(&archive).unwrap(), r#"{"three":"TWFu","two":"TWE=","zero":""}"#);
    }

    #[test]
    fn all_lengths_through_first_byte_cycle() {
        let mut input = Archive(super::Parts::default());
        for len in 0..=256 {
            input.0.insert(len.to_string(), std::sync::Arc::new((0..len).map(|n| n as u8).collect()));
        }
        let bytes = serde_json::to_vec(&input).unwrap();
        assert_eq!(serde_json::from_slice::<Archive>(&bytes).unwrap().0, input.0);
    }

    #[test]
    fn invalid_parts_fail_without_coercion() {
        for raw in ["1", "[256]", "[null]", "[-3]", "[0.5]", "false", "{}", r#"["a"]"#, r#""ABC""#, r#""bad!""#, r#""x==y""#, r#""--__""#] {
            assert!(serde_json::from_str::<Archive>(&format!(r#"{{"test":{raw}}}"#)).is_err(), "{raw}");
        }
        assert!(serde_json::from_str::<Archive>("[]").is_err());
    }
}
