//! Document-owned metadata for comment threads, tracked edits, and Quick Parts.

use super::{Blocks, Document};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Comment {
    #[cfg(feature = "reader-schema")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<String>,

    pub author: String,
    pub initials: String,
    /// Date as displayed by the document reader.
    pub date: String,
    /// Parent ID in the comment map, present for replies.
    pub parent: Option<u32>,
    pub resolved: bool,
    /// Body stored in the document's parts map.
    pub part: u32,
    #[serde(rename = "durableId", skip_serializing_if = "Option::is_none")]
    pub durable_id: Option<String>,
    #[serde(rename = "dateUtc", skip_serializing_if = "Option::is_none")]
    pub date_utc: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum RevisionKind {
    #[default]
    #[serde(rename = "insert")]
    Insert,
    #[serde(rename = "delete")]
    Delete,
    #[serde(rename = "format")]
    Format,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Revision {
    pub kind: RevisionKind,
    pub author: String,
    pub move_name: Option<String>,
    pub timing: RevisionTime,
}

/// Source timestamp and optional normalized timestamp.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct RevisionTime {
    pub local: String,
    pub utc: Option<String>,
}

impl From<(String, Option<String>)> for RevisionTime {
    fn from((local, utc): (String, Option<String>)) -> Self {
        Self { local, utc }
    }
}

mod revision_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Revision", default)]
    struct Input {
        #[serde(rename = "kind")]
        kind: RevisionKind,
        #[serde(rename = "author")]
        author: String,
        #[serde(rename = "date")]
        date: String,
        #[serde(rename = "move_name")]
        move_name: Option<String>,
        #[serde(rename = "date_utc")]
        date_utc: Option<String>,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = Revision::default();
            Self { kind: value.kind, author: value.author, date: value.timing.local, move_name: value.move_name, date_utc: value.timing.utc }
        }
    }

    impl<'de> serde::Deserialize<'de> for Revision {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Revision { kind: record.kind, author: record.author, move_name: record.move_name, timing: From::from((record.date, record.date_utc)) })
        }
    }

    impl serde::Serialize for Revision {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let kind_value = &self.kind;
            let author_value = &self.author;
            let date_value = &self.timing.local;
            let move_name_value = &self.move_name;
            let date_utc_value = &self.timing.utc;
            let mut fields = output
                .serialize_struct("Revision", 3 + usize::from(!Option::is_none(move_name_value)) + usize::from(!Option::is_none(date_utc_value)))?;
            fields.serialize_field("kind", kind_value)?;
            fields.serialize_field("author", author_value)?;
            fields.serialize_field("date", date_value)?;
            if !Option::is_none(move_name_value) {
                fields.serialize_field("move_name", move_name_value)?;
            } else {
                fields.skip_field("move_name")?;
            }
            if !Option::is_none(date_utc_value) {
                fields.serialize_field("date_utc", date_utc_value)?;
            } else {
                fields.skip_field("date_utc")?;
            }
            fields.end()
        }
    }
}

impl Revision {
    pub fn new(kind: RevisionKind, author: impl Into<String>, date: impl Into<String>) -> Self {
        Self { kind, author: author.into(), move_name: None, timing: RevisionTime { local: date.into(), utc: None } }
    }

    /// Record both the local edit time and its UTC equivalent.
    pub fn made_at(kind: RevisionKind, author: impl Into<String>, date: impl Into<String>, utc: impl Into<String>) -> Self {
        let mut entry = Self::new(kind, author, date);
        entry.timing.utc = Some(utc.into());
        entry
    }

    /// Time used to group revisions. It may be a local time from an older file.
    pub fn instant(&self) -> &str {
        match &self.timing.utc {
            Some(utc) => utc.as_str(),
            None => self.timing.local.as_str(),
        }
    }
}

impl Document {
    pub fn move_name(&self, idx: Option<u32>) -> Option<&str> {
        let revision = self.revisions.get(idx? as usize)?;
        revision.move_name.as_deref()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct BuildingBlock {
    pub name: String,
    pub gallery: String,
    pub category: String,
    /// Metadata accompanying the entry under `w:docPartPr`.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub guid: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub style: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub behaviors: Vec<String>,
    /// The reusable portion of the document.
    pub blocks: Blocks,
}

pub const QUICK_PARTS_GALLERY: &str = "docParts";
pub const AUTO_TEXT_GALLERY: &str = "autoTxt";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_comment_records_keep_their_key_order_and_optional_members() {
        let saved = r#"{"author":"Ada","initials":"AL","date":"2025-01-12T09:00:00","parent":9,"resolved":true,"part":22,"durableId":"5e","dateUtc":"2025-01-12T17:00:00Z"}"#;
        let entry: Comment = serde_json::from_str(saved).unwrap();
        assert_eq!(entry.parent, Some(9));
        assert_eq!(entry.durable_id.as_deref(), Some("5e"));
        assert_eq!(serde_json::to_string(&entry).unwrap(), saved);
        let entry: Comment = serde_json::from_str("{}").unwrap();
        assert_eq!(entry, Comment::default());
        assert_eq!(serde_json::to_string(&entry).unwrap(), r#"{"author":"","initials":"","date":"","parent":null,"resolved":false,"part":0}"#);
    }

    #[test]
    fn revision_grouping_prefers_utc_and_handles_old_records() {
        let old = Revision::new(RevisionKind::Format, "Ada", "2025-01-12T09:00:00");
        assert_eq!(old.instant(), "2025-01-12T09:00:00");
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"kind":"format","author":"Ada","date":"2025-01-12T09:00:00"}"#);
        let current = Revision::made_at(RevisionKind::Delete, "Ada", "2025-01-12T09:00:00", "2025-01-12T17:00:00Z");
        assert_eq!(current.instant(), "2025-01-12T17:00:00Z");
        assert_eq!(current.move_name, None);
        let mut doc = Document::default();
        doc.revisions.push(old);
        doc.revisions.push(Revision { move_name: Some("Move_1".into()), ..current });
        assert_eq!(doc.move_name(Some(1)), Some("Move_1"));
        assert_eq!(doc.move_name(Some(0)), None);
        assert_eq!(doc.move_name(Some(u32::MAX)), None);
        assert_eq!(doc.move_name(None), None);
    }

    #[test]
    fn glossary_preserves_unknown_types_and_behaviors() {
        let json = serde_json::json!({"name":"Caption", "gallery":QUICK_PARTS_GALLERY, "category":"General", "types":["futureType"],"behaviors":["futureBehavior"]});
        let part: BuildingBlock = serde_json::from_value(json.clone()).unwrap();
        let saved = serde_json::to_value(&part).unwrap();
        for (key, wanted) in json.as_object().unwrap() {
            assert_eq!(&saved[key], wanted);
        }
        for key in ["description", "guid", "style"] {
            assert!(saved.get(key).is_none());
        }
    }
}
