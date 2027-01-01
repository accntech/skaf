//! Keep each open document's working state available while another document is active.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::PendingFormatting;
use document::{Document, Pos, StoryRef};
use layout::LayoutCache;
use serde::Serialize;
use serde_json::json;

use super::{ColumnSelectionState, FindState, LayoutSlots, MathEdit, Selection, Session, TypedWord, ViewState, Widened, doc_bib_style};
use crate::CmdError;

/// ID allocation and dispatch marks read the same process-local sequence.
pub(super) struct DocumentIds(AtomicU64);

impl DocumentIds {
    pub(super) fn allocate(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed)
    }

    /// Test a newly opened tab against the ID sequence visible at dispatch.
    pub(super) fn boundary(&self) -> NewDocumentBoundary {
        NewDocumentBoundary(self.0.load(Ordering::Relaxed))
    }
}

pub(super) struct NewDocumentBoundary(u64);
impl NewDocumentBoundary {
    pub(super) fn includes(&self, id: u64) -> bool {
        id >= self.0
    }
}

pub(super) static DOCUMENT_IDS: DocumentIds = DocumentIds(AtomicU64::new(1));

pub(super) fn untitled_name(number: u32) -> String {
    use std::fmt::Write as _;
    let mut label = String::with_capacity("Document".len() + 3);
    let index = number.max(1);
    let _ = write!(&mut label, "Document{index}");
    label
}

/// The editing state of an open document when it is parked in a session.
pub struct DocState {
    // Identity and file state.
    pub(super) document_id: u64,
    pub(super) proof_review: crate::cmd::review::proofing::ReviewExceptions,
    pub(super) untitled: u32,
    pub(super) rev: u64,
    pub(super) made_rev: u64,
    pub(super) dirty: bool,
    pub(super) path: Option<PathBuf>,
    pub(super) disk_stamp: Option<crate::io::FileStamp>,
    pub(super) file_name: Option<String>,
    pub(super) password: Option<crate::io::Password>,
    pub(super) modern_odf_encryption: bool,
    pub(super) password_rev: u64,
    pub(super) ime_body_epoch: u64,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) recovery_slot: crate::recovery::Slot,
    // Current view and cursor.
    pub(super) doc: Document,
    pub(super) view: ViewState,
    pub(super) sel: Selection,
    pub(super) formatting: PendingFormatting,
    pub(super) goal_x: Option<f32>,
    pub(super) page_hint: usize,
    pub(super) also_selected: Vec<Pos>,
    pub(super) column_selection: ColumnSelectionState,
    pub(super) widened: Option<Widened>,
    pub(super) header_footer: super::HeaderFooterEditing,
    pub(super) recent_places: super::query::RecentPlaces,
    pub(super) math: Option<MathEdit>,
    // Undo and command state.
    pub(super) edits: super::EditHistory,
    pub(super) undo_join: super::UndoJoin,
    pub(super) join_anchor: bool,
    pub(super) autocap: Option<crate::cmd::tools::AutoCap>,
    pub(super) pending_move: Option<crate::cmd::moves::PendingMove>,
    // Search, layout and document features.
    pub(super) find: FindState,
    pub(super) typing: Option<TypedWord>,
    pub(super) cache: LayoutCache,
    pub(super) layout: LayoutSlots,
    pub(super) versions: Vec<(String, String, Document)>,
    pub(super) md_source: Option<crate::cmd::md_source::MdSource>,
    pub(super) md_file: crate::cmd::md_source::FileText,
    pub(super) originals: std::collections::HashMap<String, String>,
    pub(super) picture_looks: std::collections::HashMap<String, crate::cmd::objects::PictureLook>,
    pub(super) bib_style: String,
    pub(super) autosave: bool,
    pub(super) merge: crate::cmd::mailings::MergeState,
}

impl DocState {
    pub(super) fn new(doc: Document, untitled: u32, view: ViewState) -> Self {
        let id = DOCUMENT_IDS.allocate();
        let version = 1;
        let selection = Selection::caret(doc.start_of(StoryRef::Body));
        let bibliography = doc_bib_style(&doc);
        Self {
            document_id: id,
            proof_review: Default::default(),
            untitled,
            rev: version,
            made_rev: version,
            dirty: Default::default(),
            path: Default::default(),
            disk_stamp: Default::default(),
            file_name: Default::default(),
            password: Default::default(),
            modern_odf_encryption: false,
            password_rev: Default::default(),
            ime_body_epoch: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            recovery_slot: Default::default(),
            doc,
            view,
            sel: selection,
            formatting: Default::default(),
            goal_x: Default::default(),
            page_hint: Default::default(),
            also_selected: Default::default(),
            column_selection: Default::default(),
            widened: Default::default(),
            header_footer: Default::default(),
            recent_places: Default::default(),
            math: Default::default(),
            edits: Default::default(),
            undo_join: Default::default(),
            join_anchor: Default::default(),
            autocap: Default::default(),
            pending_move: Default::default(),
            find: Default::default(),
            typing: Default::default(),
            cache: LayoutCache::new(),
            layout: Default::default(),
            versions: Default::default(),
            md_source: Default::default(),
            md_file: Default::default(),
            originals: Default::default(),
            picture_looks: Default::default(),
            bib_style: bibliography,
            autosave: true,
            merge: Default::default(),
        }
    }

    /// Return the tab key used to switch to this document. An active document
    /// exposes the same key through [`Session::document_id`].
    pub fn id(&self) -> u64 {
        self.document_id
    }

    fn info(&self) -> DocInfo<std::borrow::Cow<'_, str>, &FsPath> {
        DocInfo::tab(self.document_id, &self.doc, self.path.as_deref(), self.file_name.as_deref(), self.untitled, self.dirty, false)
    }
}

/// Use stable tab keys for lookups and preserve the parked visit order used
/// when opening paths and scheduling recovery copies.
#[derive(Default)]
pub(super) struct ParkedTabs {
    rows: Vec<DocState>,
    by_id: HashMap<u64, usize>,
}

enum DocumentLocation<'a> {
    Active,
    Parked(&'a DocState),
    Closed,
}

fn no_open_document(id: u64) -> CmdError {
    CmdError::Params(format!("No open document matches {id}"))
}

impl ParkedTabs {
    fn get(&self, id: u64) -> Option<&DocState> {
        self.rows.get(*self.by_id.get(&id)?)
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut DocState> {
        self.rows.get_mut(*self.by_id.get(&id)?)
    }

    fn take(&mut self, id: u64) -> Result<DocState, CmdError> {
        let index = self.by_id.remove(&id).ok_or_else(|| no_open_document(id))?;
        let item = self.rows.swap_remove(index);
        if let Some(moved) = self.rows.get(index) {
            self.by_id.insert(moved.id(), index);
        }
        Ok(item)
    }

    fn park(&mut self, item: DocState) {
        let existing = self.by_id.insert(item.id(), self.rows.len());
        debug_assert!(existing.is_none());
        self.rows.push(item);
    }
}

/// Metadata for a document tab, listed in opening order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocInfo<Title = String, Location = PathBuf> {
    pub id: u64,
    pub title: Title,
    pub path: Option<Location>,
    #[serde(flatten)]
    pub state: TabState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TabState {
    pub dirty: bool,
    pub active: bool,
}

impl<Title, Location> std::ops::Deref for DocInfo<Title, Location> {
    type Target = TabState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl<'a> DocInfo<std::borrow::Cow<'a, str>, &'a FsPath> {
    fn tab(id: u64, doc: &'a Document, path: Option<&'a FsPath>, name: Option<&'a str>, untitled: u32, dirty: bool, active: bool) -> Self {
        use std::borrow::Cow;
        let core_name = (!doc.core.title.is_empty()).then_some(doc.core.title.as_str());
        let title = path
            .map(|path| path.file_stem().unwrap_or(path.as_os_str()).to_string_lossy())
            .or_else(|| name.or(core_name).map(Cow::Borrowed))
            .unwrap_or_else(|| Cow::Owned(untitled_name(untitled)));
        Self { id, title, path, state: TabState { dirty, active } }
    }

    fn owned(self) -> DocInfo {
        DocInfo { id: self.id, title: self.title.into_owned(), path: self.path.map(FsPath::to_path_buf), state: self.state }
    }
}

// Exhaustive patterns ensure each new field has an explicit owner. The parked list
// names each field once, then expands into both the binding and the transfer.
macro_rules! exchange {
    ($live:ident, $parked:ident; [$($(#[$saved_attr:meta])* $saved:ident,)*]; [$($(#[$live_attr:meta])* $local:ident,)*]) => {{
        let Session { formatting: _, $($(#[$saved_attr])* $saved,)* $($(#[$live_attr])* $local: _,)* } = $live;
        let DocState { formatting: _, $($(#[$saved_attr])* $saved: _,)* } = $parked;
        $($(#[$saved_attr])* std::mem::swap($saved, &mut $parked.$saved);)*
    }};
}

impl Session {
    fn exchange_document(&mut self, parked: &mut DocState) {
        parked.formatting = self.replace_pending_formatting(std::mem::take(&mut parked.formatting));
        exchange!(self, parked; [
            document_id,
            proof_review,
            untitled,
            rev,
            made_rev,
            dirty,
            path,
            disk_stamp,
            file_name,
            password,
            modern_odf_encryption,
            password_rev,
            ime_body_epoch,
            #[cfg(not(target_arch = "wasm32"))]
            recovery_slot,
            doc,
            view,
            sel,
            goal_x,
            page_hint,
            also_selected,
            column_selection,
            widened,
            header_footer,
            recent_places,
            math,
            edits,
            undo_join,
            join_anchor,
            autocap,
            pending_move,
            find,
            typing,
            cache,
            layout,
            versions,
            md_source,
            md_file,
            originals,
            picture_looks,
            bib_style,
            autosave,
            merge,
        ]; [
            review_target,
            user_dict_path,
            normal_store,
            pending_template,
            run_depth,
            default_user_dict_path,
            clipboard,
            clipboard_styles,
            clipboard_text,
            clipboard_html,
            clipboard_rtf,
            clip_history,
            registry,
            author,
            initials,
            painter,
            copied_format,
            windows,
            status,
            last_command,
            recording,
            macros,
            building_blocks,
            ui_requests,
            read_aloud,
            prefs,
            system_region,
            keymap,
            findings,
            ribbon,
            editing_lang,
            equation_exit,
            math_latex,
            math_normal_text,
            last_highlight,
            protect_facts,
            format_state,
            text_box_anchor_reads,
            text_box_anchor_epoch,
            ime_receipt,
            input_report,
            ime_origin,
            member,
            edit_after,
            others,
            order,
            untitled_count,
            #[cfg(not(target_arch = "wasm32"))]
            recovery,
            text_layout_edit,

        ]);
        self.member = None;
    }

    fn locate_document(&self, id: u64) -> DocumentLocation<'_> {
        if id == self.document_id { DocumentLocation::Active } else { self.others.get(id).map_or(DocumentLocation::Closed, DocumentLocation::Parked) }
    }

    /// Restore a parked document and keep Read Aloud attached to its owner.
    pub fn switch_document(&mut self, id: u64) -> Result<(), CmdError> {
        match self.locate_document(id) {
            DocumentLocation::Active => return Ok(()),
            DocumentLocation::Closed => return Err(no_open_document(id)),
            DocumentLocation::Parked(_) => {}
        }
        let mut incoming = self.others.take(id)?;
        crate::cmd::md_source::apply(self);
        self.exchange_document(&mut incoming);
        self.others.park(incoming);
        self.view.follow_prefs(&self.prefs);
        Ok(())
    }

    fn remove_parked(&mut self, id: u64) -> Result<(), CmdError> {
        let removed = self.others.take(id)?;
        self.order.retain(|&entry| entry != id);
        self.forget_recovery_copy(removed);
        Ok(())
    }

    pub fn is_open(&self, id: u64) -> bool {
        !matches!(self.locate_document(id), DocumentLocation::Closed)
    }

    pub fn document_dirty(&self, id: u64) -> bool {
        match self.locate_document(id) {
            DocumentLocation::Active => self.dirty,
            DocumentLocation::Parked(document) => document.dirty,
            DocumentLocation::Closed => false,
        }
    }

    pub fn documents(&self) -> Vec<DocInfo> {
        self.document_tabs().map(DocInfo::owned).collect()
    }

    pub(crate) fn document_tabs(&self) -> impl Iterator<Item = DocInfo<std::borrow::Cow<'_, str>, &FsPath>> {
        self.order.iter().filter_map(move |&id| match self.locate_document(id) {
            DocumentLocation::Active => {
                Some(DocInfo::tab(id, &self.doc, self.path.as_deref(), self.file_name.as_deref(), self.untitled, self.dirty, true))
            }
            DocumentLocation::Parked(document) => Some(document.info()),
            DocumentLocation::Closed => None,
        })
    }

    /// Activate a tab and end any reading of a different document.
    pub fn activate(&mut self, id: u64) -> Result<(), CmdError> {
        self.switch_document(id).map(|()| self.stop_reading_elsewhere())
    }

    pub fn add_document(&mut self, document: Document) -> u64 {
        let number = self.reserve_untitled_number();
        self.open_alongside(document, number)
    }

    pub(crate) fn add_opened_document(&mut self, document: Document) -> u64 {
        self.open_alongside(document, 0)
    }

    fn reserve_untitled_number(&mut self) -> u32 {
        self.untitled_count = self.untitled_count.saturating_add(1);
        self.untitled_count
    }

    fn fresh_state(&self, mut doc: Document, number: u32, inherit_preferences: bool) -> DocState {
        doc.ensure_nonempty();
        let mut view = self.view.clone();
        view.outline.collapsed.clear();
        if inherit_preferences {
            view.follow_prefs(&self.prefs);
        }
        DocState::new(doc, number, view)
    }

    fn open_alongside(&mut self, document: Document, number: u32) -> u64 {
        crate::cmd::md_source::apply(self);
        let mut incoming = self.fresh_state(document, number, true);
        let id = incoming.id();
        self.exchange_document(&mut incoming);
        self.others.park(incoming);
        self.order.push(id);
        self.stop_reading_elsewhere();
        id
    }

    fn forget_recovery_copy(&mut self, closed: DocState) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(id) = closed.recovery_slot.into_record_id()
            && let Some(store) = self.recovery.as_mut()
        {
            store.close(id);
        }
        #[cfg(target_arch = "wasm32")]
        drop(closed);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn recovery_docs(&mut self) -> impl Iterator<Item = crate::recovery::DocRecovery<'_>> {
        use crate::recovery::DocRecovery;
        let active = DocRecovery {
            doc: &self.doc,
            id: self.document_id,
            path: self.path.as_deref(),
            rev: self.rev,
            wants_copy: self.dirty && self.password.is_none(),
            slot: &mut self.recovery_slot,
        };
        let parked = self.others.rows.iter_mut().map(|file| DocRecovery {
            doc: &file.doc,
            id: file.document_id,
            path: file.path.as_deref(),
            rev: file.rev,
            wants_copy: file.dirty && file.password.is_none(),
            slot: &mut file.recovery_slot,
        });
        std::iter::once(active).chain(parked)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn recovery_slots(&self) -> impl Iterator<Item = (bool, u64, &crate::recovery::Slot)> {
        let parked = self.others.rows.iter().map(|file| (&file.recovery_slot, file.dirty, file.password.is_none(), file.rev));
        let open = std::iter::once((&self.recovery_slot, self.dirty, self.password.is_none(), self.rev));
        open.chain(parked).map(|(slot, modified, unencrypted, revision)| (modified && unencrypted, revision, slot))
    }

    /// Close a document after the caller has resolved any unsaved work.
    pub fn close_document(&mut self, id: u64) -> Result<(), CmdError> {
        match self.locate_document(id) {
            DocumentLocation::Active => {}
            DocumentLocation::Parked(_) => return self.remove_parked(id),
            DocumentLocation::Closed => return Err(no_open_document(id)),
        }
        let neighbor = self.order.windows(2).find_map(|pair| match (pair[0], pair[1]) {
            (previous, current) if current == id => Some(previous),
            (current, following) if current == id => Some(following),
            _ => None,
        });
        if let Some(next) = neighbor {
            self.switch_document(next)?;
            self.remove_parked(id)?;
        } else {
            let blank = self.normal_document();
            let number = self.reserve_untitled_number();
            let mut replacement = self.fresh_state(blank, number, false);
            self.order.clear();
            self.order.push(replacement.id());
            crate::cmd::md_source::apply(self);
            self.exchange_document(&mut replacement);
            self.forget_recovery_copy(replacement);
        }
        self.stop_reading_elsewhere();
        Ok(())
    }

    pub fn release_untitled_name(&mut self) {
        if self.untitled == 0 || self.untitled != self.untitled_count || !self.is_untouched_blank() {
            return;
        }
        self.untitled_count -= 1;
        self.untitled = 0;
    }

    pub fn is_untouched_blank(&self) -> bool {
        self.used_because().is_none()
    }

    pub(crate) fn used_because(&self) -> Option<&'static str> {
        let checks = [
            (self.path.is_some(), "it has a file"),
            (self.file_name.is_some(), "it has a name"),
            (self.dirty, "it has unsaved changes"),
            (self.can_undo() || self.can_redo(), "its history contains undo or redo entries"),
            (self.rev != self.made_rev, "edits were made after creation"),
        ];
        if let Some((_, explanation)) = checks.into_iter().find(|(used, _)| *used) {
            return Some(explanation);
        }
        let has_text = self.doc.paragraph_count() > 1 || !self.doc.plain_text(StoryRef::Body).trim().is_empty();
        has_text.then_some("it has text")
    }

    /// Dispatch or answer work in a background tab and return to the former active tab.
    pub fn with_document<R>(&mut self, id: u64, handle: impl FnOnce(&mut Session) -> R) -> Result<R, CmdError> {
        let home = self.document_id;
        self.switch_document(id)?;
        let queued = std::mem::take(&mut self.ui_requests);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(self)));
        self.restore_tab_requests(queued, (home != id).then_some(id));
        let returned = if self.document_id != home && self.others.get(home).is_some() { self.switch_document(home) } else { Ok(()) };
        match outcome {
            Ok(value) => {
                returned?;
                Ok(value)
            }
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    fn restore_tab_requests(&mut self, queued: Vec<serde_json::Value>, owner: Option<u64>) {
        let requested = std::mem::replace(&mut self.ui_requests, queued);
        for mut item in requested {
            if let Some(id) = owner
                && let Some(fields) = item.as_object_mut()
            {
                fields.entry("document").or_insert_with(|| json!(id));
            }
            self.push_ui_request(item);
        }
    }

    pub fn find_open(&self, path: &FsPath) -> Option<u64> {
        let canonical = crate::io::canonical(path);
        self.order.iter().copied().find(|id| {
            let current = if *id == self.document_id { self.path.as_deref() } else { self.others.get(*id).and_then(|file| file.path.as_deref()) };
            current.is_some_and(|opened| opened == path || canonical.as_ref().is_some_and(|file| crate::io::canonical(opened).as_ref() == Some(file)))
        })
    }

    pub fn open_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        paths.extend(self.path.iter().cloned());
        paths.extend(self.others.rows.iter().filter_map(|document| document.path.clone()));
        paths
    }

    fn stop_reading_elsewhere(&mut self) {
        let Some(reading) = self.read_aloud.document else { return };
        if reading != self.document_id && self.read_aloud.state() != crate::speech::State::Stopped {
            self.read_aloud.stop();
        }
    }

    /// Restore the original editing state after a command opens another document.
    pub(super) fn put_back_parked(&mut self, id: u64, before: Option<super::RunSnapshot>) {
        let Some(super::RunSnapshot { doc, selection, edits, column }) = before else { return };
        if id == self.document_id {
            if self.doc == doc {
                self.sel = selection;
                self.edits = edits;
                self.column_selection.replace_block(column);
            }
            return;
        }
        if let Some(editing) = self.others.get_mut(id)
            && editing.doc == doc
        {
            (editing.sel, editing.edits) = (selection, edits);
            editing.column_selection.replace_block(column);
        }
    }
}

#[test]
fn a_background_handler_panic_restores_the_active_tab_and_pending_requests() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let mut editor = Session::new(Document::new());
    let background = editor.document_id();
    let active = editor.add_document(Document::from_text("Keep editing"));
    editor.push_ui_request(json!({"open": "host"}));
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let _ = editor.with_document(background, |working| {
            working.push_ui_request(json!({"open": "from background"}));
            panic!("test unwinding");
        });
    }));
    assert!(outcome.is_err());
    assert_eq!(editor.document_id(), active);
    assert_eq!(editor.ui_requests, [json!({"open":"host"}), json!({"open":"from background", "document":background})]);
}
