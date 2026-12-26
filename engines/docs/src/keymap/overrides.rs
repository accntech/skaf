use std::{collections::BTreeMap, fmt};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    ser::{SerializeMap, SerializeSeq, SerializeStruct},
};

use super::chord::MAX_BINDING;

pub(super) const MAX_COMMANDS: usize = 4096;
pub(super) const MAX_KEYS: usize = 16;
pub(super) const MAX_ID: usize = 256;

/// The preference entries that replace a command's built-in shortcuts.
/// An empty entry disables all shortcuts for that command.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Overrides(BTreeMap<String, Vec<String>>);

impl Overrides {
    pub const fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn get(&self, id: &str) -> Option<&[String]> {
        self.0.get(id).map(Vec::as_slice)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.0.iter().map(|(id, keys)| (id.as_str(), keys.as_slice()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn insert(&mut self, id: impl Into<String>, keys: Vec<String>) -> bool {
        let id = id.into();
        if id.len() > MAX_ID || keys.len() > MAX_KEYS || keys.iter().any(|s| s.len() > MAX_BINDING) {
            return false;
        }
        if self.len() == MAX_COMMANDS && !self.0.contains_key(&id) {
            return false;
        }
        self.0.insert(id, keys);
        true
    }

    pub fn remove(&mut self, id: &str) -> Option<Vec<String>> {
        self.0.remove(id)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

// Write each entry from its map pair. The legacy sequence uses named fields
// even though the internal representation is a tuple from map iteration.
struct Assignment<'a>((&'a str, &'a [String]));

impl Serialize for Assignment<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (command, keys) = self.0;
        let mut row = serializer.serialize_struct("Row", 2)?;
        row.serialize_field("command", command)?;
        row.serialize_field("keys", keys)?;
        row.end()
    }
}

impl Serialize for Overrides {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.values().any(|keys| keys.len() > 1 || keys.first().is_some_and(|text| text.trim().is_empty())) {
            let mut sequence = serializer.serialize_seq(Some(self.len()))?;
            for (command, keys) in self.iter() {
                sequence.serialize_element(&Assignment((command, keys)))?;
            }
            sequence.end()
        } else {
            let mut map = serializer.serialize_map(Some(self.len()))?;
            for (id, keys) in self.iter() {
                map.serialize_entry(id, keys.first().map_or("", String::as_str))?;
            }
            map.end()
        }
    }
}

#[derive(Default)]
enum Field {
    #[default]
    Invalid,
    Text(String),
    LongText,
    Keys(Vec<String>),
    Row(String, Vec<String>),
}

impl Field {
    fn keys(self) -> Option<Vec<String>> {
        match self {
            Self::Text(s) if s.trim().is_empty() => Some(Vec::new()),
            Self::Text(s) => Some(vec![s]),
            Self::Keys(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Read {
    Text(usize),
    Shortcuts,
    Row,
}

impl<'de> DeserializeSeed<'de> for Read {
    type Value = Field;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Field, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Read {
    type Value = Field;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("shortcut preference")
    }

    fn visit_str<E>(self, text: &str) -> Result<Field, E> {
        let bound = match self {
            Self::Text(n) => n,
            Self::Shortcuts => MAX_BINDING,
            Self::Row => return Ok(Field::Invalid),
        };
        Ok(if text.len() <= bound { Field::Text(text.to_owned()) } else { Field::LongText })
    }

    fn visit_bool<E>(self, _: bool) -> Result<Field, E> {
        Ok(Field::Invalid)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Field, E> {
        Ok(Field::Invalid)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Field, E> {
        Ok(Field::Invalid)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Field, E> {
        Ok(Field::Invalid)
    }
    fn visit_unit<E>(self) -> Result<Field, E> {
        Ok(Field::Invalid)
    }
    fn visit_none<E>(self) -> Result<Field, E> {
        Ok(Field::Invalid)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Field, A::Error> {
        if !matches!(self, Self::Shortcuts) {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            return Ok(Field::Invalid);
        }
        let mut keys = Vec::new();
        // Count text entries before caps so a long text doesn't expose later entries.
        let mut read = 0;
        while read < MAX_KEYS {
            let Some(value) = seq.next_element_seed(Self::Text(MAX_BINDING))? else {
                return Ok(Field::Keys(keys));
            };
            match value {
                Field::Text(text) => {
                    keys.push(text);
                    read += 1;
                }
                Field::LongText => read += 1,
                _ => {}
            }
        }
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Field::Keys(keys))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Field, A::Error> {
        if !matches!(self, Self::Row) {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            return Ok(Field::Invalid);
        }
        let mut id = None;
        let mut keys = None;
        while let Some(field) = map.next_key_seed(Self::Text(7))? {
            match field {
                Field::Text(name) if name == "command" => {
                    if let Field::Text(value) = map.next_value_seed(Self::Text(MAX_ID))? {
                        id.get_or_insert(value);
                    }
                }
                Field::Text(name) if name == "keys" => {
                    if let Some(value) = map.next_value_seed(Self::Shortcuts)?.keys() {
                        keys.get_or_insert(value);
                    }
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(match (id, keys) {
            (Some(id), Some(keys)) => Field::Row(id, keys),
            _ => Field::Invalid,
        })
    }
}

struct Preferences;

impl<'de> Visitor<'de> for Preferences {
    type Value = Overrides;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a shortcut map or list")
    }

    fn visit_bool<E>(self, _: bool) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }
    fn visit_i64<E>(self, _: i64) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }
    fn visit_u64<E>(self, _: u64) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }
    fn visit_f64<E>(self, _: f64) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }
    fn visit_str<E>(self, _: &str) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }
    fn visit_unit<E>(self) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }
    fn visit_none<E>(self) -> Result<Overrides, E> {
        Ok(Overrides::new())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Overrides, A::Error> {
        let mut overrides = Overrides::new();
        while overrides.len() < MAX_COMMANDS {
            let Some(id) = map.next_key_seed(Read::Text(MAX_ID))? else {
                return Ok(overrides);
            };
            let keys = map.next_value_seed(Read::Shortcuts)?.keys();
            if let (Field::Text(id), Some(keys)) = (id, keys)
                && !overrides.0.contains_key(&id)
            {
                overrides.insert(id, keys);
            }
        }
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(overrides)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Overrides, A::Error> {
        let mut overrides = Overrides::new();
        while overrides.len() < MAX_COMMANDS {
            let Some(value) = seq.next_element_seed(Read::Row)? else {
                return Ok(overrides);
            };
            if let Field::Row(id, keys) = value
                && !overrides.0.contains_key(&id)
            {
                overrides.insert(id, keys);
            }
        }
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(overrides)
    }
}

impl<'de> Deserialize<'de> for Overrides {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Preferences)
    }
}
