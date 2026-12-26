//! Retain a bounded prefix from a native drawing sequence.

use serde::{Deserialize, Deserializer, de::SeqAccess, de::Visitor};
use std::fmt;

pub(crate) fn read_prefix<'de, D, Item>(
    decoder: D,
    limit: usize,
    item_name: &'static str,
    keep: fn(Item) -> Option<Item>,
) -> Result<Vec<Item>, D::Error>
where
    D: Deserializer<'de>,
    Item: Deserialize<'de>,
{
    struct Prefix<Item> {
        limit: usize,
        item_name: &'static str,
        keep: fn(Item) -> Option<Item>,
    }

    impl<'de, Item: Deserialize<'de>> Visitor<'de> for Prefix<Item> {
        type Value = Vec<Item>;

        fn expecting(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(output, "a drawing sequence of {}", self.item_name)
        }

        fn visit_seq<S: SeqAccess<'de>>(self, mut source: S) -> Result<Self::Value, S::Error> {
            let mut retained = Vec::with_capacity(source.size_hint().unwrap_or(0).min(self.limit));
            while let Some(item) = source.next_element::<Item>()? {
                if retained.len() < self.limit
                    && let Some(item) = (self.keep)(item)
                {
                    if retained.len() == retained.capacity() {
                        let additional = retained.len().max(4).min(self.limit - retained.len());
                        retained.reserve_exact(additional);
                    }
                    retained.push(item);
                }
            }
            Ok(retained)
        }
    }

    decoder.deserialize_seq(Prefix { limit, item_name, keep })
}
