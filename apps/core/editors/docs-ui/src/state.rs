//! Editable drafts, search and native text input for a single Docs tab.
use gpui::{Entity, FocusHandle, Task, UniformListScrollHandle};
use gpui_component::input::TextareaState;
use skaf_docs::Selection;
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};
use ui::InputState;
pub struct ReviewState {
    pub inspector_comment: Entity<TextareaState>,
    pub visible_comments: usize,
    pub requested_comment: Option<(u32, FocusHandle)>,
    pub review_filter: CommentFilter,
    pub reply_drafts: BTreeMap<(u32, u32), Entity<InputState>>,
    pub edit_drafts: BTreeMap<(u32, u32), Entity<InputState>>,
    pub expanded_comments: HashSet<u32>,
    pub confirm_bulk_changes: Option<bool>,
}

pub struct FindState {
    pub inspector_find: Entity<InputState>,
    pub replacement: Entity<InputState>,
    // Replace mode uses exact matches. Restore the Find preference when leaving it.
    pub fuzzy_before_replace: Option<bool>,
    pub pending_inspector_find: Option<Task<()>>,
    pub find_results_scroll: UniformListScrollHandle,
}

pub struct ImeState {
    pub input_epoch: u64,
    pub preedit: String,
    pub composition: Option<WordComposition>,
}

pub struct WordComposition {
    pub source: Selection,
    pub replacement: Selection,
    pub revision: u64,
    pub selected: Range<usize>,
}

impl WordComposition {
    pub fn origin(&self) -> skaf_docs::doc::Pos {
        self.replacement.ordered().0
    }

    pub fn is_current(&self, session: &skaf_docs::Session) -> bool {
        self.revision == session.rev() && self.source == session.sel
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommentFilter {
    #[default]
    Open,
    Resolved,
}
