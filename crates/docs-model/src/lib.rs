//! Editing and interchange types for Skaf Docs.
//!
//! A position selects a story, a path through its tables and a byte offset.
//! The main story lives in [Document::body]. Other stories are keyed by part
//! number. Cloned snapshots share blocks, media, lists and styles until edited.
#![allow(clippy::type_complexity, reason = "Document APIs expose nested table and story iterators")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use document::MediaIndex;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

pub const APPLICATION_NAME: &str = "Skaf Docs";

// Data shared across both record layouts. Reuse these types at the reader
// boundary so importing a paragraph can move the whole vector of runs.
pub use skaf_code_pages as encoding;
#[cfg(feature = "reader-schema")]
pub use skaf_docs_equations::{math, math_latex, math_linear, math_symbols, math_tree, symbol_fonts};
pub use skaf_docs_geom as geom;
#[cfg(feature = "reader-schema")]
pub use skaf_docs_model::{effects, fill, wordart};
#[cfg(not(feature = "reader-schema"))]
pub mod effects;
#[cfg(not(feature = "reader-schema"))]
pub mod fill;
#[cfg(not(feature = "reader-schema"))]
pub mod math;
#[cfg(not(feature = "reader-schema"))]
pub mod math_edit;
#[cfg(not(feature = "reader-schema"))]
pub mod math_latex;
#[cfg(not(feature = "reader-schema"))]
pub mod math_linear;
#[cfg(not(feature = "reader-schema"))]
pub mod math_symbols;
#[cfg(not(feature = "reader-schema"))]
pub mod symbol_fonts;
#[cfg(not(feature = "reader-schema"))]
pub mod wordart;

// Document storage and traversal.
mod block;
mod byte_store;
mod compare;
mod document;
mod error;
mod file_choices;
mod geometry_list;
mod missing;
mod native_record;
mod parts;
mod position;
mod review;
mod settings;
mod text_walk;
pub mod walk;
pub use block::para_block;
pub use block::{Block, Blocks, BoxBudget, MAX_TEXT_BOX_DEPTH};
pub use error::{DocError, Result};
pub use missing::{MAX_MISSING_PICTURES, MissingPicture, MissingPictureReason, MissingPictures, picture_hash};
pub use parts::{MAX_LINKED_BOXES, MAX_TEXT_BOX_INSET, NoteSeparators, Part, PartKind, PermRange, TEXT_BOX_INSET, TextBody, TextRelief, free_id};
pub use position::{Path, Pos, StoryRef};
pub use review::{AUTO_TEXT_GALLERY, BuildingBlock, Comment, QUICK_PARTS_GALLERY, Revision, RevisionKind};
pub use settings::{
    COMPAT_MODE_CURRENT, CoreProps, CustomProp, DEFAULT_GRID, DEFAULT_HYPHENATION_ZONE, LEGACY_COMPAT_MODE, OdfLayout, PagePicture, Settings, Source,
    THEME_COLORS, Watermark, Zoom, ZoomFit,
};
pub use text_walk::{PARA_WALK_DEPTH, count_chars, count_chars_no_spaces, count_words, walk_between};

// Editing and text layout.
pub mod bidi;
mod cjk_numbers;
pub mod cluster;
pub mod collate;
pub mod control;
pub mod edit;
pub mod eq;
pub mod fields;
pub mod font_kind;
pub mod ime_text;
pub mod legacy_form;
pub mod link;
pub mod locale_number;
pub mod numbering;
pub mod para;
pub mod props;
pub mod resolve;
pub mod section;
pub mod shrink;
pub mod styles;
pub mod table;
pub mod work;
pub mod wrap;

pub use self::{
    control::{ContentControl, ControlKind, ControlLock, ControlRange, ControlWrap},
    fields::FieldRange,
    numbering::{ListKind, Numbering},
    para::{InlineObject, Paragraph, Run},
    props::{Align, CharProps, ParaProps, Rgb, TextColor},
    section::SectionProps,
    shrink::FitState,
    styles::{Style, StyleKind, StyleSheet},
    table::{Cell, Row, Table},
};

// Drawing content and file readers.
pub mod chart;
pub mod connector;
pub mod freeform;
pub mod graphic;
pub mod line_dash;
pub mod picfx;
pub mod smart_art;

pub mod cfb_guard;
pub mod interop;
pub mod kept;
mod reader;
mod reader_styles;
pub mod zip_guard;

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_log;
#[cfg(test)]
mod tests;

/// Reference-counted file contents indexed by internal name.
type Assets = BTreeMap<String, Arc<Vec<u8>>>;

// Keep recovery and content comparisons tied to the same typed document.
macro_rules! document_state {
    (
        saved {
            $($(#[$property:meta])* $key:literal => $field:ident: $ty:ty $(=> $equal:expr)?,)+
        },
        transient {
            $($visibility:vis $temp:ident: $temp_ty:ty,)+
        },
        cached {
            $($cache:ident: $cache_ty:ty,)+
        }
    ) => {
        /// Editable stories and their shared settings and resources.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(default)]
        pub struct Document {
            $(
                $(#[$property])*
                #[serde(rename = $key)]
                pub $field: $ty,
            )+
            $(
                #[serde(skip)]
                $cache: $cache_ty,
            )+
            $(
                #[serde(skip)]
                $visibility $temp: $temp_ty,
            )+
        }

        impl PartialEq for Document {
            fn eq(&self, other: &Self) -> bool {
                true $(&& self.$field == other.$field)+ $(&& self.$temp == other.$temp)+
            }
        }

        impl Document {
            /// Determine whether two snapshots have the same editable content.
            pub fn same_content(&self, other: &Self) -> bool {
                true $(&& document_state!(@same self.$field, other.$field $(, $equal)?))+
            }
        }
    };
    (@same $left:expr, $right:expr, $equal:expr) => {
        ($equal)(&$left, &$right)
    };
    (@same $left:expr, $right:expr) => {
        $left == $right
    };
}

// Fields remain in recovery order. A custom comparator can short-circuit
// shared subtrees and byte buffers. Snapshot UI state is excluded.
document_state! {
    saved {
        "body" => body: Blocks => compare::same_blocks,
        "lastSection" => last_section: SectionProps,
        "parts" => parts: BTreeMap<u32, Part> => compare::same_parts,
        /// Style and list edits use copy-on-write to keep undo snapshots small.
        "styles" => styles: Arc<StyleSheet> => compare::same_shared,
        "numbering" => numbering: Arc<Numbering> => compare::same_shared,
        "comments" => comments: BTreeMap<u32, Comment>,
        "revisions" => revisions: Vec<Revision>,
        "settings" => settings: Settings,
        "core" => core: CoreProps,
        "sources" => sources: Vec<Source>,
        "customProps" => custom_props: Vec<CustomProp>,
        #[serde(skip_serializing_if = "NoteSeparators::is_empty")]
        "footnoteSeparators" => footnote_separators: NoteSeparators,
        #[serde(skip_serializing_if = "NoteSeparators::is_empty")]
        "endnoteSeparators" => endnote_separators: NoteSeparators,
        #[serde(with = "byte_store", skip_serializing_if = "Assets::is_empty")]
        "media" => media: Assets => compare::same_bytes,
        /// Parts that the originating format can write back unchanged.
        #[serde(with = "byte_store", skip_serializing_if = "Assets::is_empty")]
        "passthrough" => passthrough: Assets => compare::same_bytes,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        "glossary" => glossary: Vec<BuildingBlock> => compare::same_glossary,
        #[serde(skip_serializing_if = "Option::is_none")]
        "fitState" => fit_state: Option<FitState> => |_: &Option<FitState>, _: &Option<FitState>| true,
    },
    transient {
        pub kept: kept::Kept,
        pub missing_pictures: MissingPictures,
        pub skipped_parts: Vec<String>,
    },
    cached {
        media_index: MediaIndex,
        embedded_fonts: FontRegistration,
    }
}

// The opaque registration keeps the platform font handles alive while any
// reader still holds a snapshot. Its identity has no bearing on document edits.
#[derive(Default, Clone)]
struct FontRegistration {
    handle: Option<Arc<dyn Send + Sync>>,
}
impl std::fmt::Debug for FontRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontRegistration").field("active", &self.handle.is_some()).finish()
    }
}
impl Document {
    pub fn retain_embedded_fonts(&mut self, registration: impl 'static + Send + Sync) {
        self.embedded_fonts.handle = Some(Arc::new(registration));
    }
}
