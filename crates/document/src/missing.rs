//! Diagnostics for image relationships. Tracking a warning must not mark a document dirty.
use std::{
    collections::{BTreeMap, HashSet},
    hash::{Hash, Hasher},
    sync::Arc,
};

pub const MAX_MISSING_PICTURES: usize = 256;
pub const MAX_PICTURE_NAME_CHARS: usize = 1024;

crate::file_choices::native_choices! {
    #[derive(Hash)]
    MissingPictureReason using Slots5 {
        MissingPart = N0: "MissingPart",
        ExternalTarget = N1: "ExternalTarget",
        LinkOnly = N2: "LinkOnly",
        Undecodable = N3: "Undecodable",
        UnsupportedFormat = N4: "UnsupportedFormat",
    }
}

impl MissingPictureReason {
    const REASONS: [(Self, &'static str, &'static str); 5] = [
        (Self::MissingPart, "missing_part", "missing part"),
        (Self::ExternalTarget, "external_target", "external target"),
        (Self::LinkOnly, "link_only", "link only"),
        (Self::Undecodable, "undecodable", "undecodable"),
        (Self::UnsupportedFormat, "unsupported_format", "unsupported format"),
    ];
    pub fn from_code(s: &str) -> Option<Self> {
        Self::REASONS.iter().find(|r| r.1 == s).map(|r| r.0)
    }
    pub fn code(self) -> &'static str {
        Self::REASONS[self.ordinal()].1
    }
    pub fn label(self) -> &'static str {
        Self::REASONS[self.ordinal()].2
    }
}

/// A failed image relationship, localized to its package part and story.
#[derive(Debug, Clone, Hash, PartialEq, Eq, serde::Deserialize)]
#[serde(from = "PictureFields")]
pub struct MissingPicture {
    source: PictureSource,
    pub reason: MissingPictureReason,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct PictureSource {
    part: String,
    story: String,
}

impl MissingPicture {
    pub fn new(part: String, story: String, reason: MissingPictureReason) -> Self {
        Self { source: PictureSource { part, story }, reason }
    }

    pub fn part(&self) -> &str {
        &self.source.part
    }

    pub fn story(&self) -> &str {
        &self.source.story
    }

    /// Qualify a story when copying a diagnostic from an embedded document.
    pub fn qualify_story(&mut self, container: &str) {
        self.source.story = format!("{container} > {}", self.source.story);
    }
}

impl serde::Serialize for MissingPicture {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let mut fields = serializer.serialize_struct("MissingPicture", 3)?;
        fields.serialize_field("part", self.part())?;
        fields.serialize_field("story", self.story())?;
        fields.serialize_field("reason", &self.reason)?;
        fields.end()
    }
}

#[derive(serde::Deserialize)]
#[serde(rename = "MissingPicture")]
struct PictureFields {
    part: String,
    story: String,
    reason: MissingPictureReason,
}

impl From<PictureFields> for MissingPicture {
    fn from(fields: PictureFields) -> Self {
        Self::new(fields.part, fields.story, fields.reason)
    }
}

#[derive(Debug, Default, Clone)]
pub struct MissingPictures {
    pub list: Vec<MissingPicture>,
    pub truncated: bool,
    pub total: u64,
    pub main: String,
    pub part_names: BTreeMap<u32, Arc<str>>,
    pub media_parts: BTreeMap<String, String>,
    indices: std::collections::HashMap<u64, usize>,
    omitted: HashSet<u64>,
    chunks: HashSet<String>,
}

pub fn picture_hash(item: &MissingPicture) -> u64 {
    let mut state = std::hash::DefaultHasher::new();
    item.hash(&mut state);
    state.finish()
}

impl MissingPictures {
    pub fn add_unlisted(&mut self, chunk: &str, n: u64) {
        if n != 0 && !self.chunks.contains(chunk) {
            self.chunks.insert(chunk.to_owned());
            self.total = self.total.saturating_add(n);
        }
    }

    pub fn push(&mut self, mut item: MissingPicture) {
        for text in [&mut item.source.part, &mut item.source.story] {
            if text.len() > MAX_PICTURE_NAME_CHARS {
                if let Some((end, _)) = text.char_indices().nth(MAX_PICTURE_NAME_CHARS) {
                    text.truncate(end);
                }
                text.shrink_to_fit();
            }
        }
        let key = picture_hash(&item);
        if let Some(&slot) = self.indices.get(&key)
            && (self.list.get(slot) == Some(&item) || self.list.contains(&item))
        {
            return;
        }
        if self.list.len() < MAX_MISSING_PICTURES {
            self.indices.insert(key, self.list.len());
            self.list.push(item);
        } else {
            self.truncated = true;
            if !self.omitted.insert(key) {
                return;
            }
        }
        self.total = self.total.saturating_add(1);
    }
}

impl PartialEq for MissingPictures {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

#[test]
fn labels_and_utf8_truncation_are_stable() {
    let mut diagnostics = MissingPictures::default();
    for (kind, code, label) in MissingPictureReason::REASONS {
        assert_eq!(kind.label(), label);
        assert_eq!(MissingPictureReason::from_code(code), Some(kind));
        let item = MissingPicture::new("é".repeat(1100), String::new(), kind);
        diagnostics.push(item.clone());
        diagnostics.push(item);
    }
    assert_eq!(diagnostics.total, 5);
    assert_eq!(diagnostics.list[0].part().chars().count(), 1024);
}
