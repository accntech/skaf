//! Construct one editing environment around an independently owned document.
use super::{DocState, Document, Registry, Session};
use crate::doc_state::MAX_UI_REQUESTS;
use serde_json::Value;
use std::sync::{Arc, LazyLock};

// Registry entries contain only static metadata and function pointers. Sharing
// these tables must never retain an open document or a user's preferences.
static COMMANDS: LazyLock<Arc<Registry>> = LazyLock::new(|| Arc::new(crate::cmd::registry()));

impl Session {
    pub fn new(document: Document) -> Self {
        Self::with_registry(document, Arc::clone(&COMMANDS))
    }

    pub(super) fn with_registry(document: Document, registry: Arc<Registry>) -> Self {
        let first = DocState::new(document, 1, Default::default());
        Self {
            registry,
            order: vec![first.id()],
            others: Default::default(),
            untitled_count: first.untitled,
            document_id: first.document_id,
            proof_review: first.proof_review,
            untitled: first.untitled,
            doc: first.doc,
            path: first.path,
            file_name: first.file_name,
            disk_stamp: first.disk_stamp,
            originals: first.originals,
            md_file: first.md_file,
            md_source: first.md_source,
            dirty: first.dirty,
            autosave: first.autosave,
            versions: first.versions,
            password: first.password,
            modern_odf_encryption: first.modern_odf_encryption,
            password_rev: first.password_rev,
            protect_facts: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            recovery: None,
            #[cfg(not(target_arch = "wasm32"))]
            recovery_slot: first.recovery_slot,

            // Undo and composition must belong to the same document generation.
            rev: first.rev,
            made_rev: first.made_rev,
            edits: first.edits,
            join_anchor: first.join_anchor,
            undo_join: first.undo_join,
            autocap: first.autocap,
            typing: first.typing,
            ime_body_epoch: first.ime_body_epoch,
            ime_state_revision: None,
            ime_state_seen: None,
            ime_origin: false,
            input_report: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            ime_state_exhausted: false,

            // Navigation, selection and view caches.
            sel: first.sel,
            also_selected: first.also_selected,
            pending: first.pending,
            pending_at: first.pending_at,
            pending_move: first.pending_move,
            goal_x: first.goal_x,
            column: first.column,
            column_mode: first.column_mode,
            recent_places: first.recent_places,
            widened: first.widened,
            find: first.find,
            hf_section: first.hf_section,
            hf_return: first.hf_return,
            new_header_parts: first.new_header_parts,
            view: first.view,
            page_hint: first.page_hint,
            layout: first.layout,
            cache: first.cache,
            text_layout_edit: None,
            windows: Default::default(),
            format_state: Default::default(),
            text_box_anchor_epoch: Some(0),
            text_box_anchor_reads: Default::default(),
            review_target: None,
            member: None,
            edit_after: None,

            // Per-document editing tools.
            bib_style: first.bib_style,
            merge: first.merge,
            picture_looks: first.picture_looks,
            math: first.math,
            math_left: false,
            math_normal_text: false,
            math_latex: false,

            // User state never travels with a document.
            prefs: Default::default(),
            system_region: Default::default(),
            editing_lang: None,
            read_aloud: Default::default(),
            user_dict_path: None,
            default_user_dict_path: None,
            normal_store: None,
            pending_template: Vec::new(),
            author: String::from("Skaf Docs User"),
            initials: String::new(),
            building_blocks: Default::default(),
            last_highlight: document::props::Highlight::Yellow,
            painter: None,
            copied_format: None,
            clipboard: None,
            clip_history: Default::default(),
            clipboard_html: String::new(),
            clipboard_rtf: String::new(),
            clipboard_text: String::new(),
            clipboard_styles: None,
            ribbon: Default::default(),
            status: String::new(),
            findings: None,
            ui_requests: Vec::new(),
            last_command: None,
            run_depth: 0,
            recording: None,
            macros: Default::default(),
            keymap: Default::default(),
        }
    }

    /// A host may enqueue messages directly. Restore the bound in one drain
    /// even when more than one old request needs to be discarded.
    pub fn push_ui_request(&mut self, request: Value) {
        let queue = &mut self.ui_requests;
        if queue.len() >= MAX_UI_REQUESTS {
            queue.drain(..=queue.len() - MAX_UI_REQUESTS);
        }
        queue.push(request);
    }

    pub(crate) fn persist_user_dictionary(&self, removed: &[String]) {
        // The dictionary writer checks the exact path for both read and
        // write access while holding its merge lock.
        if let Some(target) = &self.user_dict_path
            && let Err(reason) = crate::custom_dict::save_custom_dictionary(target, removed)
        {
            log::warn!("Could not persist dictionary changes. {reason}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_commands_keeps_session_data_private() {
        let mut left = Session::new(Document::from_text("A"));
        let right = Session::new(Document::from_text("B"));
        assert!(Arc::ptr_eq(&left.registry, &right.registry));
        assert_ne!(left.document_id, right.document_id);
        left.clipboard_text.push('A');
        assert!(right.clipboard_text.is_empty());
        left.ui_requests = (0..MAX_UI_REQUESTS * 2).map(Value::from).collect();
        left.push_ui_request(Value::Null);
        assert_eq!(left.ui_requests.len(), MAX_UI_REQUESTS);
        assert_eq!(left.ui_requests.first(), Some(&Value::from(MAX_UI_REQUESTS + 1)));
        assert_eq!(left.ui_requests.last(), Some(&Value::Null));
        assert!(right.ui_requests.is_empty());
    }
}
