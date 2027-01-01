//! Editor session shared by the UI, automation, and command handlers.

use std::sync::Arc;

use ::layout::{DocLayout, LayoutCache, LayoutOptions, ViewMode};
use document::{Document, Pos, StoryRef, edit::Fragment, props::CharProps};
use serde_json::Value;

use crate::Registry;
use crate::{doc_state, ime as ime_state, locale, prefs, snapshot as snapshot_types, view};

mod documents;
mod history;
mod ime;
mod layout;
mod lifecycle;
mod query;
mod run;
mod snapshot;
mod views;

pub(crate) use doc_state::Widened;
pub use doc_state::{CellRange, ColumnBlock, FindState, MathEdit, Selection, UNDO_LIST_MAX, next_math_session};
pub use documents::{DocInfo, DocState};
pub use locale::{set_system_locale, system_locale};
pub use prefs::Prefs;
pub use snapshot_types::EditSnapshot;
pub use view::{StylesPaneDock, ViewState};
pub use views::WindowView;

use doc_state::{TypedWord, doc_bib_style};
use documents::{DOCUMENT_IDS, untitled_name};
pub(crate) use history::{EditHistory, UndoJoin};
use ime::{ImeReceipt, InputReport};
pub(crate) use query::PendingFormatting;
use snapshot_types::{LayoutSlots, RunSnapshot};

struct AccessibilityResults {
    stamp: (u64, u64),
    values: Vec<Value>,
}

#[derive(Clone, Debug, Default)]
pub(crate) enum ColumnSelectionState {
    #[default]
    Stream,
    Selected(ColumnBlock),
    Extending {
        block: Option<ColumnBlock>,
    },
}

impl ColumnSelectionState {
    pub(crate) fn block(&self) -> Option<&ColumnBlock> {
        match self {
            Self::Stream => None,
            Self::Selected(block) => Some(block),
            Self::Extending { block } => block.as_ref(),
        }
    }

    pub(crate) fn extending(&self) -> bool {
        matches!(self, Self::Extending { .. })
    }

    pub(crate) fn replace_block(&mut self, next: Option<ColumnBlock>) -> Option<ColumnBlock> {
        match self {
            Self::Extending { block } => std::mem::replace(block, next),
            _ => match std::mem::replace(self, next.map_or(Self::Stream, Self::Selected)) {
                Self::Selected(previous) => Some(previous),
                _ => None,
            },
        }
    }

    pub(crate) fn set_extending(&mut self, extending: bool) {
        match (extending, self.extending()) {
            (true, false) => {
                let block = self.replace_block(None);
                *self = Self::Extending { block };
            }
            (false, true) => {
                let block = self.replace_block(None);
                *self = block.map_or(Self::Stream, Self::Selected);
            }
            _ => {}
        }
    }
}

impl Session {
    pub fn column_mode(&self) -> bool {
        self.column_selection.extending()
    }

    pub fn clear_rectangular_selection(&mut self) {
        self.column_selection = ColumnSelectionState::Stream;
    }

    pub fn clear_column_block(&mut self) {
        self.column_selection.replace_block(None);
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum EquationExit {
    #[default]
    Outside,
    Continuing,
    AfterObject,
}

#[derive(Clone, Default)]
pub(crate) enum BandPosition {
    #[default]
    Body,
    ReturnToBody(Selection),
    InSection {
        index: usize,
        return_to: Option<Selection>,
    },
}

impl BandPosition {
    pub(crate) fn from_parts(index: Option<usize>, return_to: Option<Selection>) -> Self {
        match index {
            Some(index) => Self::InSection { index, return_to },
            None => return_to.map_or(Self::Body, Self::ReturnToBody),
        }
    }

    pub(crate) fn section(&self) -> Option<usize> {
        match self {
            Self::InSection { index, .. } => Some(*index),
            _ => None,
        }
    }

    pub(crate) fn return_to(&self) -> Option<&Selection> {
        match self {
            Self::Body => None,
            Self::ReturnToBody(selection) => Some(selection),
            Self::InSection { return_to, .. } => return_to.as_ref(),
        }
    }

    pub(crate) fn take_return(&mut self) -> Option<Selection> {
        match self {
            Self::Body => None,
            Self::InSection { return_to, .. } => return_to.take(),
            Self::ReturnToBody(_) => match std::mem::take(self) {
                Self::ReturnToBody(selection) => Some(selection),
                _ => None,
            },
        }
    }

    pub(crate) fn set_section(&mut self, index: Option<usize>) {
        *self = Self::from_parts(index, self.take_return());
    }

    pub(crate) fn set_return(&mut self, selection: Option<Selection>) {
        *self = Self::from_parts(self.section(), selection);
    }
}

#[derive(Default)]
pub(crate) struct HeaderFooterEditing {
    pub(crate) position: BandPosition,
    // An empty provisional part is removed on leaving; filled parts are retained.
    pub(crate) provisional_parts: Vec<u32>,
}

/// The session owns one editable document at a time and the shared host state.
pub struct Session {
    // Active document and selection.
    /// Active content. Other open documents are parked in DocState.
    pub doc: Document,
    /// Caret or selection for the active document.
    pub sel: Selection,
    pub view: ViewState,
    /// Path used when saving the active document.
    pub path: Option<std::path::PathBuf>,
    /// Name to suggest at Save As for an unsaved document.
    pub file_name: Option<String>,
    /// Known disk metadata for refusing to overwrite an external change.
    pub disk_stamp: Option<crate::io::FileStamp>,
    /// Password supplied by the host for saving this document.
    pub password: Option<crate::io::Password>,
    pub(crate) modern_odf_encryption: bool,
    password_rev: u64,
    pub dirty: bool,
    untitled: u32,
    made_rev: u64,
    rev: u64,
    document_id: u64,
    pub(crate) proof_review: crate::cmd::review::proofing::ReviewExceptions,
    /// Formatting to apply when the user next types.
    formatting: PendingFormatting,
    pub(crate) column_selection: ColumnSelectionState,
    pub(crate) widened: Option<Widened>,
    pub also_selected: Vec<Pos>,
    pub member: Option<crate::cmd::canvas::CanvasMember>,
    pub goal_x: Option<f32>,
    pub page_hint: usize,
    pub(crate) header_footer: HeaderFooterEditing,
    pub(crate) review_target: Option<crate::cmd::review::ReviewTarget>,
    pub(crate) edit_after: Option<Selection>,
    recent_places: query::RecentPlaces,

    // Editing modes, document history and derived results.
    edits: EditHistory,
    undo_join: UndoJoin,
    join_anchor: bool,
    typing: Option<TypedWord>,
    pub(crate) autocap: Option<crate::cmd::tools::AutoCap>,
    pub math: Option<MathEdit>,
    pub(crate) equation_exit: EquationExit,
    pub math_latex: bool,
    pub math_normal_text: bool,
    /// Changes when the IME must detach from the former body.
    ime_body_epoch: u64,
    pub versions: Vec<(String, String, Document)>,
    pub find: FindState,
    pub bib_style: String,
    pub merge: crate::cmd::mailings::MergeState,
    protect_facts: std::sync::Mutex<Option<((u64, u64, String), crate::cmd::protect::Facts)>>,
    pub(crate) format_state: std::sync::Mutex<Option<crate::cmd::format::StateCache>>,
    text_box_anchor_epoch: Option<u64>,
    text_box_anchor_reads: Arc<std::sync::Mutex<query::TextBoxAnchorReads>>,
    cache: LayoutCache,
    layout: LayoutSlots,
    text_layout_edit: Option<layout::TextLayoutEdit>,
    findings: Option<AccessibilityResults>,
    pub md_source: Option<crate::cmd::md_source::MdSource>,
    pub md_file: crate::cmd::md_source::FileText,
    pub originals: std::collections::HashMap<String, String>,
    /// Effects applied to a bitmap, keyed by its media entry.
    pub picture_looks: std::collections::HashMap<String, crate::cmd::objects::PictureLook>,
    pub autosave: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) recovery_slot: crate::recovery::Slot,

    // Documents, windows and operating system input.
    others: documents::ParkedTabs,
    order: Vec<u64>,
    untitled_count: u32,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) recovery: Option<crate::recovery::Recovery>,
    pub windows: crate::cmd::view::Windows,
    /// Process-unique revision for equation and opaque caret receipts.
    ime_receipt: ImeReceipt,
    input_report: InputReport,
    ime_origin: bool,
    /// A non-IME edit remains visible until the host acknowledges it.
    pub read_aloud: crate::speech::ReadAloud,
    pub system_region: units::Region,

    // Shared host preferences and command data.
    pub prefs: Prefs,
    pub editing_lang: Option<String>,
    keymap: crate::keymap::Overrides,
    pub ribbon: crate::RibbonLayout,
    pub registry: Arc<Registry>,
    pub author: String,
    pub initials: String,
    pub(crate) last_highlight: document::props::Highlight,
    pub status: String,
    /// Bounded command requests consumed by the host.
    pub ui_requests: Vec<Value>,
    /// Persistence provided by the host for the Normal template.
    pub normal_store: Option<Arc<dyn crate::normal_template::NormalStore>>,
    /// Template changes to commit when the outer command succeeds.
    pub(crate) pending_template: Vec<crate::cmd::defaults::TemplateEdit>,
    /// Nested commands defer persisted preferences to the outer dispatch.
    pub(crate) run_depth: u32,
    pub user_dict_path: Option<std::path::PathBuf>,
    pub default_user_dict_path: Option<std::path::PathBuf>,
    pub clipboard: Option<Fragment>,
    /// Style definitions captured with the clipboard fragment.
    pub(crate) clipboard_styles: Option<Arc<document::styles::StyleSheet>>,
    pub clipboard_text: String,
    pub clipboard_html: String,
    pub clipboard_rtf: String,
    /// Tracked cut eligible to become a move on the next paste.
    pub pending_move: Option<crate::cmd::moves::PendingMove>,
    pub clip_history: crate::cmd::edit::ClipHistory,
    pub painter: Option<(CharProps, Option<document::props::ParaProps>, bool)>,
    pub copied_format: Option<(CharProps, Option<document::props::ParaProps>)>,
    pub last_command: Option<(String, Value)>,
    pub recording: Option<(String, Vec<(String, Value)>)>,
    pub macros: std::collections::BTreeMap<String, Vec<(String, Value)>>,
    pub building_blocks: std::collections::BTreeMap<String, Fragment>,
}

impl Session {
    pub const USER_DICT_FILE: &str = "custom-dictionary.txt";

    pub fn keymap(&self) -> &crate::keymap::Overrides {
        &self.keymap
    }

    pub fn keymap_mut(&mut self) -> &mut crate::keymap::Overrides {
        &mut self.keymap
    }

    /// Cache suggestions for the working revision. A failed command can reuse a
    /// revision number, so rollback invalidates any suggestions from later revisions.
    pub fn accessibility_findings(&mut self) -> &[Value] {
        let stamp = (self.document_id, self.rev);
        let cached = self.findings.get_or_insert_with(|| AccessibilityResults { stamp, values: crate::cmd::accessibility::check(&self.doc) });
        if cached.stamp != stamp {
            cached.values = crate::cmd::accessibility::check(&self.doc);
            cached.stamp = stamp;
        }
        &cached.values
    }

    /// Remember the last displayed page for a caret in a repeating story.
    pub fn set_page_hint(&mut self, index: usize) {
        self.page_hint = index;
        if !self.in_header_footer() {
            return;
        }
        let StoryRef(Some(part)) = self.sel.drag.end.story else { return };
        let Some(page) = self.cached_layout().and_then(|layout| layout.pages.get(index)) else { return };
        let sections = self.doc.sections();
        let section = page.section.min(sections.len().saturating_sub(1));
        if crate::cmd::page::section_uses_hf_part(&sections, section, part) {
            self.header_footer.position.set_section(Some(section));
        }
    }
}
