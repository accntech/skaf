//! Rollback for speculative commands, plus the document reset path.

use std::sync::PoisonError;

use skaf_docs_model::{Document, InlineObject, StoryRef, math_edit};

use super::doc_state::{Selection, doc_bib_style};
use super::snapshot_types::EditSnapshot;
use super::{DOCUMENT_IDS, Session};

impl Session {
    /// Open or create in place, renewing the document identity while keeping host preferences.
    pub fn set_document(&mut self, mut incoming: Document) {
        let previous_id = self.document_id;
        let id = DOCUMENT_IDS.allocate();
        let document_slot = self.order.iter_mut().find(|entry| **entry == previous_id);
        if let Some(open_id) = document_slot {
            *open_id = id;
        }
        self.document_id = id;
        self.note_body_replaced();

        incoming.ensure_nonempty();
        self.bib_style = doc_bib_style(&incoming);
        self.sel = Selection::caret(incoming.start_of(StoryRef::Body));
        self.doc = incoming;
        self.md_source = None;
        self.md_file = Default::default();

        self.password = None;
        self.disk_stamp = None;
        self.file_name = None;
        self.reset_replaced_selection();
        self.view.outline.collapsed.clear();
        self.view.follow_prefs(&self.prefs);

        // The previous copy stays available in the recovery store.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.recovery_slot = Default::default();
        }

        self.clear_versions();
        self.reset_history();
        self.touch();
        self.made_rev = self.rev;
        self.dirty = false;
        self.relayout();
    }

    fn reset_replaced_selection(&mut self) {
        self.pending_at = None;
        self.pending = None;
        self.typing = None;
        self.math = None;
        self.member = None;
        self.also_selected.clear();
        self.column = None;
        self.column_mode = false;
        self.widened = None;
        self.hf_section = None;
        self.hf_return = None;
        self.new_header_parts.clear();
        self.recent_places = Default::default();
    }

    /// Capture the current document and history for a preview. Keep this
    /// document active until the preview is committed or restored.
    pub fn edit_snapshot(&self) -> EditSnapshot {
        EditSnapshot {
            doc: self.doc.clone(),
            sel: self.sel.clone(),
            dirty: self.dirty,
            pending_at: self.pending_at.clone(),
            pending: self.pending.clone(),
            find: self.find.clone(),
            ime_body_epoch: self.ime_body_epoch,
            join_anchor: self.join_anchor,
            undo_join: self.undo_join.clone(),
            edits: self.edits.clone(),
        }
    }

    /// Swapping the stacks restores even the steps displaced by long previews.
    pub fn restore(&mut self, snapshot: EditSnapshot) {
        self.edits = snapshot.edits;
        self.undo_join = snapshot.undo_join;
        self.join_anchor = snapshot.join_anchor;
        self.ime_body_epoch = snapshot.ime_body_epoch;

        self.doc = snapshot.doc;
        self.sel = snapshot.sel;
        self.find = snapshot.find;
        self.pending_at = snapshot.pending_at;
        self.pending = snapshot.pending;
        self.autocap = None;
        self.also_selected.clear();
        self.member = None;
        self.touch();
        self.dirty = snapshot.dirty;
    }

    pub fn clamp_selection(&mut self) {
        self.sel.drag.start = self.doc.clamp(&self.sel.drag.start);
        self.sel.drag.end = self.doc.clamp(&self.sel.drag.end);
        let Some(equation) = self.math.as_mut() else { return };
        let Some(InlineObject::Equation { math, .. }) = self.doc.para_at(&equation.at).and_then(|p| p.object_at(equation.at.off)) else {
            self.math = None;
            return;
        };
        equation.pos = math_edit::clamp(&math.nodes, &equation.pos);
    }

    pub fn why_disabled(&self, command: &str) -> Option<&'static str> {
        let spec = self.registry.get(command)?;
        if let Some(reason) = (spec.enabled)(self) {
            return Some(reason);
        }
        if let Some(reason) = crate::cmd::md_source::refusal(self, command, spec.mutates) {
            return Some(reason);
        }
        if spec.mutates {
            return crate::cmd::protect::greyed_out(self, command, || self.protect_facts());
        }
        None
    }

    pub(super) fn restore_rev(&mut self, revision: u64) {
        // A handler can refresh Find against its working copy before advancing the revision.
        if let Some((cached, _)) = self.find.results_revision.as_mut() {
            *cached = revision.wrapping_sub(1);
        }
        if self.rev == revision {
            return;
        }
        self.rev = revision;
        fn keep<T>(entry: &mut Option<T>, valid: impl FnOnce(&T) -> bool) {
            if entry.as_ref().is_some_and(|value| !valid(value)) {
                *entry = None;
            }
        }

        keep(&mut self.findings, |cache| cache.stamp == (self.document_id, revision));
        self.text_box_anchor_epoch = self.text_box_anchor_epoch.and_then(|value| value.checked_add(1));
        for entry in &mut self.layout {
            keep(entry, |layout| layout.revision.0 == revision);
        }
        keep(&mut self.find.highlights, |(version, _)| *version == revision);
        keep(self.protect_facts.get_mut().unwrap_or_else(PoisonError::into_inner), |((_, version, _), _)| *version == revision);
        keep(self.format_state.get_mut().unwrap_or_else(PoisonError::into_inner), |format| format.rev() == revision);
    }

    fn protect_facts(&self) -> crate::cmd::protect::Facts {
        let mut cache = self.protect_facts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(((owner, revision, author), result)) = cache.as_ref()
            && (*owner, *revision, author.as_str()) == (self.document_id, self.rev, self.author.as_str())
        {
            return *result;
        }
        let result = crate::cmd::protect::Facts::of(self);
        *cache = Some(((self.document_id, self.rev, self.author.clone()), result));
        result
    }
}
