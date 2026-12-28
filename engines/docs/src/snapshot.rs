//! Rollback records for editing and the per-document layout cache.
use crate::doc_state::{ColumnBlock, FindState, Selection};
use document::{Document, Pos, props::CharProps};
use layout::{DocLayout, HideDeleted, NumeralMode, TypingWord, ViewMode, outline::OutlineView};
use std::sync::Arc;

use crate::session::EditHistory;

/// Preview state. Share the bounded command records so previews can evict
/// or extend any number of entries without losing the original undo chain.
pub struct EditSnapshot {
    pub(super) doc: Document,
    pub(super) dirty: bool,
    pub(super) find: FindState,
    pub(super) sel: Selection,
    pub(super) pending_at: Option<Pos>,
    pub(super) pending: Option<CharProps>,
    pub(super) ime_body_epoch: u64,
    pub(super) join_anchor: bool,
    pub(super) undo_join: crate::session::UndoJoin,
    pub(super) edits: EditHistory,
}

impl EditSnapshot {
    pub fn undo_depth(&self) -> usize {
        self.edits.depth()
    }

    pub fn doc(&self) -> &Document {
        &self.doc
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }
}

/// Commands can change either undo stack, including existing entries.
pub(super) struct RunSnapshot {
    pub(super) doc: Document,
    pub(super) selection: Selection,
    pub(super) edits: EditHistory,
    pub(super) column: Option<ColumnBlock>,
}

/// Properties shared by a full layout and a possible incremental update.
/// Print pages have their own paper size, independent of the viewport.
#[derive(Clone, PartialEq)]
pub(super) struct ViewKey {
    pub mode: ViewMode,
    pub width: Option<f32>,
    pub height: f32,
    pub spacing: Option<u32>,
    pub outline: Option<OutlineView>,
    pub numeral: NumeralMode,
    pub deleted: (bool, HideDeleted, bool),
    pub shown: (bool, bool),
    pub autofill_fields: bool,
    pub proofing: bool,
    pub proof: layout::ProofOptions,
}

#[derive(Clone)]
pub(super) struct LayoutEntry {
    pub revision: (u64, u64),
    pub view: ViewKey,
    pub typing: Option<TypingWord>,
    pub pages: Arc<DocLayout>,
}

impl LayoutEntry {
    pub fn matches(&self, view: &ViewKey, revision: (u64, u64), typing: Option<TypingWord>) -> bool {
        self.revision == revision && self.typing == typing && &self.view == view
    }
}

/// The active view and one alternate view at the same revision.
pub(super) type LayoutSlots = [Option<LayoutEntry>; 2];
