//! Non-body stories and their layout options.
use crate::{Blocks, Pos, props};
use serde::{Deserialize, Serialize};

/// Prefer monotonically increasing identifiers. At wraparound, find the first
/// gap in a compact bitmap. With n occupied values a gap must occur by min + n.
pub fn free_id(largest: Option<u32>, used: impl Iterator<Item = u32>, min: u32) -> Option<u32> {
    match largest {
        None => return Some(min),
        Some(high) if high < u32::MAX => return Some(min.max(high + 1)),
        _ => {}
    }
    let (low, high) = used.size_hint();
    if high == Some(low) && low < 16_777_216 {
        let mut occupied = vec![false; low + 1];
        for id in used {
            if let Some(offset) = id.checked_sub(min)
                && let Some(slot) = occupied.get_mut(offset as usize)
            {
                *slot = true;
            }
        }
        return min.checked_add(occupied.iter().position(|&set| !set)? as u32);
    }
    let occupied: std::collections::BTreeSet<_> = used.filter(|id| *id >= min).collect();
    let mut next = min;
    for present in occupied {
        if next != present {
            break;
        }
        next = next.checked_add(1)?;
    }
    Some(next)
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    PartKind default Header using Slots6 {
        Header = N0: "header",
        Footer = N1: "footer",
        Footnote = N2: "footnote",
        Endnote = N3: "endnote",
        Comment = N4: "comment",
        TextBox = N5: "textBox",
    }
}

// WordprocessingML distinguishes these stories by their note type. Use the
// same declaration for storage and for edit operations that visit each role.
macro_rules! note_separator_stories {
    ($($role:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        pub struct NoteSeparators {
            $(pub $role: Option<Blocks>,)+
        }

        impl NoteSeparators {
            pub fn is_empty(&self) -> bool {
                $(self.$role.is_none())&&+
            }

            pub(crate) fn stories(&self) -> impl Iterator<Item = &Blocks> {
                [$(&self.$role),+].into_iter().filter_map(Option::as_ref)
            }

            pub(crate) fn stories_mut(&mut self) -> impl Iterator<Item = &mut Blocks> {
                [$(&mut self.$role),+].into_iter().filter_map(Option::as_mut)
            }
        }
    };
}

note_separator_stories! {
    separator,
    continuation_separator,
    continuation_notice,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub blocks: Blocks,
    pub placement: PartPlacement,
}

/// Independent of the block list so navigation can read a part's metadata
/// without making its shared blocks mutable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartPlacement {
    pub kind: PartKind,
    pub body: TextBody,
}

impl Part {
    pub fn new(kind: PartKind, blocks: Blocks, body: TextBody) -> Self {
        Self { blocks, placement: PartPlacement { kind, body } }
    }

    pub fn for_kind(kind: PartKind) -> Self {
        Self::new(kind, Vec::new(), TextBody::default())
    }
}

impl std::ops::Deref for Part {
    type Target = PartPlacement;
    fn deref(&self) -> &Self::Target {
        &self.placement
    }
}
impl std::ops::DerefMut for Part {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.placement
    }
}

crate::native_record::native_adapter! {
    Part, SavedStory, "Part",
    wire {
        "kind" => role: PartKind,
        "blocks" => content: Blocks,
        #[serde(default)] "body" => placement: TextBody,
    },
    from record => Self::new(record.role, record.content, record.placement),
    project part {
        "kind" => part.kind,
        "blocks" => &part.blocks,
        "body" => &part.body; !part.body.is_default(),
    }
}

pub const MAX_LINKED_BOXES: usize = 256;
const UNITS_PER_POINT: u32 = 12700;
pub const MAX_TEXT_BOX_INSET: u32 = 1584 * UNITS_PER_POINT;
pub const TEXT_BOX_INSET: [u32; 4] = [91440, 45720, 91440, 45720];

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TextBody {
    #[cfg(not(feature = "reader-schema"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relief: Option<TextRelief>,
    pub vert: props::TextVert,
    pub anchor: props::VAlign,
    pub next: Option<u32>,
    pub inset: Option<[u32; 4]>,
    pub auto_fit: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clip_horizontal: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clip_vertical: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_color: Option<props::Rgb>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub upright: bool,
}

/// Front-facing WordArt with a flat light rig and an accent contour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextRelief {
    pub rotation: i32,
    pub extrusion: u32,
    pub contour: u32,
    pub bevel: [u32; 2],
    pub accent: u8,
    pub shade: u32,
}

impl TextBody {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn insets_pt(&self) -> [f32; 4] {
        let mut result = [0.; 4];
        for (slot, units) in result.iter_mut().zip(self.inset.unwrap_or(TEXT_BOX_INSET)) {
            *slot = units.min(MAX_TEXT_BOX_INSET) as f32 / UNITS_PER_POINT as f32;
        }
        result
    }
}

pub type PermRange = PermissionSpan<String>;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PermissionSpan<Name> {
    pub id: u32,
    pub audience: PermissionAudience<Name>,
    pub markers: crate::position::MarkerPositions,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PermissionAudience<Name> {
    pub group: Name,
    pub editor: Name,
}

impl<Name> PermissionSpan<Name> {
    pub fn new(id: u32, group: Name, editor: Name, start: Pos, end: Pos) -> Self {
        Self { id, audience: PermissionAudience { group, editor }, markers: crate::position::MarkerPositions { start, end } }
    }
}

impl<Name> std::ops::Deref for PermissionSpan<Name> {
    type Target = crate::position::MarkerPositions;
    fn deref(&self) -> &Self::Target {
        &self.markers
    }
}

impl<Name: AsRef<str>> PermissionSpan<Name> {
    pub fn everyone(&self) -> bool {
        "everyone".eq_ignore_ascii_case(self.audience.group.as_ref())
    }
}

#[test]
fn note_roles_keep_storage_names_and_are_all_visited_in_order() {
    let mut notes: NoteSeparators = serde_json::from_str(r#"{"separator":[],"continuationSeparator":[],"continuationNotice":[]}"#).unwrap();
    assert!(!notes.is_empty());
    assert_eq!(notes.stories().count(), 3);
    for (index, story) in notes.stories_mut().enumerate() {
        for _ in 0..index {
            story.push(crate::para_block(crate::Paragraph::default()));
        }
    }
    let saved = serde_json::to_value(&notes).unwrap();
    assert_eq!(saved["separator"].as_array().unwrap().len(), 0);
    assert_eq!(saved["continuationSeparator"].as_array().unwrap().len(), 1);
    assert_eq!(saved["continuationNotice"].as_array().unwrap().len(), 2);
    assert_eq!(serde_json::from_value::<NoteSeparators>(saved).unwrap(), notes);
}

#[test]
fn identifier_wrap_finds_holes_with_duplicate_and_sparse_keys() {
    let data = [u32::MAX, 9, 7, 7, 1];
    assert_eq!(free_id(Some(u32::MAX), data.into_iter(), 7), Some(8));
    assert_eq!(free_id(Some(u32::MAX), data.into_iter().filter(|_| true), 7), Some(8));
    assert_eq!(free_id(Some(u32::MAX), data.into_iter(), u32::MAX), None);
}
