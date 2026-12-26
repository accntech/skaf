//! Validate every typed field in a style patch and locate invalid values.

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, DeserializeSeed, EnumAccess, Error, IntoDeserializer, MapAccess, SeqAccess, VariantAccess, Visitor},
};
use serde_json::{Value, map::Iter};

use crate::CmdError;

type DecodeError = serde_json::Error;
type Decoded<T> = Result<T, DecodeError>;
const MAX_DEPTH: usize = 64;

pub(super) fn read<T: DeserializeOwned>(value: &Value, section: &str) -> Result<T, CmdError> {
    let root = Checked { value, address: section.to_owned(), depth: 0 };
    T::deserialize(root).map_err(|error| CmdError::Params(located(section, error).to_string()))
}

struct Checked<'a> {
    value: &'a Value,
    address: String,
    depth: usize,
}

impl<'a> Checked<'a> {
    fn nested(value: &'a Value, address: String, depth: usize) -> Decoded<Self> {
        if depth > MAX_DEPTH {
            Err(DecodeError::custom(format!("`{address}`: style formatting exceeds the nesting limit")))
        } else {
            Ok(Self { value, address, depth })
        }
    }

    fn object<'de, V: Visitor<'de>>(&self, visitor: V, map: &'a serde_json::Map<String, Value>) -> Decoded<V::Value> {
        visitor.visit_map(Members { iter: map.iter(), field: None, address: &self.address, depth: self.depth + 1 })
    }
}

fn located(address: &str, error: DecodeError) -> DecodeError {
    if error.to_string().strip_prefix('`').and_then(|message| message.strip_prefix(address)).is_some_and(|suffix| suffix.starts_with(['`', '.', '[']))
    {
        error
    } else {
        DecodeError::custom(format!("`{address}`: {error}"))
    }
}

fn invalid_field(address: &str, field: &str, names: &[&str]) -> DecodeError {
    let expected = match names {
        [] => "there are no fields".into(),
        [name] => format!("expected `{name}`"),
        [a, b] => format!("expected `{a}` or `{b}`"),
        many => format!("expected one of {}", many.iter().map(|item| format!("`{item}`")).collect::<Vec<_>>().join(", ")),
    };
    DecodeError::custom(format!("`{address}`: unknown field `{field}`, {expected}"))
}

fn validate_keys(address: &str, value: &Value, names: &[&str]) -> Decoded<()> {
    if let Some(key) = value.as_object().and_then(|map| map.keys().find(|key| !names.contains(&key.as_str()))) {
        return Err(invalid_field(address, key, names));
    }
    Ok(())
}

fn check_text_fill(fill: &Value, address: &str, depth: usize) -> Decoded<()> {
    let tag = fill.get("type").or_else(|| fill.get(0)).unwrap_or(&Value::Null);
    let accepted: &[&str] = match (tag.as_str(), tag.as_u64()) {
        (Some("none"), _) | (_, Some(0)) => &["type"],
        (Some("solid"), _) | (_, Some(1)) => &["type", "color", "transparency"],
        (Some("gradient"), _) | (_, Some(2)) => &["type", "stops", "angle"],
        _ => return Ok(()),
    };
    validate_keys(address, fill, accepted)?;
    if accepted.contains(&"stops")
        && let Some(stops) = fill.get("stops").or_else(|| fill.get(1)).and_then(Value::as_array)
    {
        for (i, value) in stops.iter().enumerate() {
            let position = format!("{address}.stops[{i}]");
            let wrapper = Checked::nested(value, position.clone(), depth + 1)?;
            skaf_docs_model::wordart::GradStop::deserialize(wrapper).map_err(|error| located(&position, error))?;
        }
    }
    Ok(())
}

struct Elements<'a> {
    iter: std::iter::Enumerate<std::slice::Iter<'a, Value>>,
    address: &'a str,
    depth: usize,
}

impl<'de> SeqAccess<'de> for Elements<'_> {
    type Error = DecodeError;

    fn next_element_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Decoded<Option<S::Value>> {
        self.iter
            .next()
            .map(|(index, value)| {
                let address = format!("{}[{index}]", self.address);
                let item = Checked::nested(value, address.clone(), self.depth)?;
                seed.deserialize(item).map_err(|error| located(&address, error))
            })
            .transpose()
    }
}

struct Members<'a> {
    iter: Iter<'a>,
    field: Option<(&'a str, &'a Value)>,
    address: &'a str,
    depth: usize,
}

impl<'de> MapAccess<'de> for Members<'_> {
    type Error = DecodeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Decoded<Option<K::Value>> {
        self.field = self.iter.next().map(|(key, value)| (key.as_str(), value));
        self.field.map(|(name, _)| seed.deserialize(name.into_deserializer())).transpose()
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Decoded<S::Value> {
        let (name, value) = self.field.take().ok_or_else(|| DecodeError::custom("missing map value"))?;
        let address = format!("{}.{name}", self.address);
        let value = Checked::nested(value, address.clone(), self.depth)?;
        seed.deserialize(value).map_err(|error| located(&address, error))
    }
}

struct Tagged<'a> {
    label: &'a str,
    data: Checked<'a>,
}

impl<'de> EnumAccess<'de> for Tagged<'_> {
    type Error = DecodeError;
    type Variant = Self;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Decoded<(S::Value, Self)> {
        let label = seed.deserialize(self.label.into_deserializer()).map_err(|error| located(&self.data.address, error))?;
        Ok((label, self))
    }
}

impl<'de> VariantAccess<'de> for Tagged<'_> {
    type Error = DecodeError;

    fn unit_variant(self) -> Decoded<()> {
        <()>::deserialize(self.data.value)
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Decoded<S::Value> {
        let field = format!("{}.{}", self.data.address, self.label);
        seed.deserialize(Checked::nested(self.data.value, field.clone(), self.data.depth)?).map_err(|error| located(&field, error))
    }

    fn tuple_variant<V: Visitor<'de>>(self, length: usize, visitor: V) -> Decoded<V::Value> {
        let field = format!("{}.{}", self.data.address, self.label);
        Checked::nested(self.data.value, field.clone(), self.data.depth)?.deserialize_tuple(length, visitor).map_err(|error| located(&field, error))
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Decoded<V::Value> {
        let field = format!("{}.{}", self.data.address, self.label);
        Checked::nested(self.data.value, field.clone(), self.data.depth)?
            .deserialize_struct("", fields, visitor)
            .map_err(|error| located(&field, error))
    }
}

impl<'de> Deserializer<'de> for Checked<'_> {
    type Error = DecodeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Decoded<V::Value> {
        match self.value {
            Value::Object(map) => self.object(visitor, map),
            Value::Array(items) => visitor.visit_seq(Elements { iter: items.iter().enumerate(), address: &self.address, depth: self.depth + 1 }),
            Value::Null => visitor.visit_unit(),
            Value::Bool(flag) => visitor.visit_bool(*flag),
            Value::String(text) => visitor.visit_str(text),
            Value::Number(number) => number.deserialize_any(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Decoded<V::Value> {
        match self.value {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Decoded<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], visitor: V) -> Decoded<V::Value> {
        match self.value {
            Value::String(label) => visitor.visit_enum(label.as_str().into_deserializer()).map_err(|error| located(&self.address, error)),
            Value::Object(map) if map.len() == 1 => {
                let Some((label, item)) = map.iter().next() else { return self.deserialize_any(visitor) };
                let tagged = Tagged { label, data: Checked::nested(item, self.address, self.depth + 1)? };
                visitor.visit_enum(tagged)
            }
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(self, name: &'static str, fields: &'static [&'static str], visitor: V) -> Decoded<V::Value> {
        // Internally tagged enum visitors can buffer values, bypassing the
        // structural map checks. Validate the fill before that visitor runs.
        if name == "TextEffects" {
            let fill = if let Some(positions) = self.value.as_array() {
                fields.iter().position(|name| *name == "fill").and_then(|index| positions.get(index))
            } else {
                self.value.get("fill")
            };
            if let Some(fill) = fill {
                check_text_fill(fill, &format!("{}.fill", self.address), self.depth + 1)?;
            }
        }
        validate_keys(&self.address, self.value, fields)?;
        self.deserialize_any(visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map identifier ignored_any
    }
}
