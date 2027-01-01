//! Dispatch editor commands and settle their changes once validation succeeds.

use std::{
    collections::BTreeMap,
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
};

use document::{Document, Pos, StoryRef, para::OBJ, props::CharProps};

use super::ime_state::ImeCaretState;
use super::snapshot_types::RunSnapshot;
use super::{DOCUMENT_IDS, Selection, Session};
use crate::{CmdError, CmdResult, CommandSpec, ImeEditOutcome};
use serde_json::Value;

type Prepared<'a> = &'a mut dyn FnMut(&mut Session) -> CmdResult;

struct EditBefore {
    state: RunSnapshot,
    pending_props: Option<CharProps>,
    returns_to: Option<Selection>,
    search_range: Option<(Pos, Pos)>,
    body_epoch: u64,
    dirty: bool,
    revision: u64,
}

impl EditBefore {
    fn capture(editor: &Session) -> Self {
        Self {
            state: RunSnapshot { doc: editor.doc.clone(), selection: editor.sel.clone(), edits: editor.edits.clone(), column: editor.column_selection.block().cloned() },
            pending_props: editor.pending_props().cloned(),
            returns_to: editor.header_footer.position.return_to().cloned(),
            search_range: editor.find.results_selection.clone(),
            body_epoch: editor.ime_body_epoch,
            dirty: editor.dirty,
            revision: editor.rev,
        }
    }

    fn restore_state(editor: &mut Session, state: RunSnapshot) {
        let RunSnapshot { doc, selection, edits, column } = state;
        (editor.doc, editor.sel, editor.edits) = (doc, selection, edits);
        editor.column_selection.replace_block(column);
    }

    fn no_edit(&self, editor: &Session, math_bold: Option<bool>) -> bool {
        let RunSnapshot { doc, selection, column, .. } = &self.state;
        self.pending_props.as_ref() == editor.pending_props()
            && doc.same_content(&editor.doc)
            && selection == &editor.sel
            && column.as_ref() == editor.column_selection.block()
            && editor.math.as_ref().is_none_or(|active| active.bold == math_bold)
            && editor.md_source.as_ref().is_none_or(|source| !source.is_pending())
    }
}

struct Replacement {
    versions: Vec<(String, String, Document)>,
    path: Option<std::path::PathBuf>,
    name: Option<String>,
    id: u64,
    password: Option<crate::io::Password>,
    dirty: bool,
    bibliography: String,
    merge_preview: bool,
}

impl Replacement {
    fn if_applicable(editor: &Session, id: &str, params: &Value) -> Option<Self> {
        let replaces = match id {
            "mailings.finish" => crate::p::str(params, "path").is_none(),
            "review.compare" | "review.combine" | "mailings.envelopes" | "mailings.labels" => true,
            _ => false,
        };
        replaces.then(|| Self {
            versions: editor.versions.clone(),
            path: editor.path.clone(),
            name: editor.file_name.clone(),
            id: editor.document_id,
            password: editor.password.clone(),
            dirty: editor.dirty,
            bibliography: editor.bib_style.clone(),
            merge_preview: editor.merge.preview,
        })
    }

    fn restore(self, editor: &mut Session) {
        editor.versions = self.versions;
        (editor.path, editor.file_name) = (self.path, self.name);
        (editor.document_id, editor.dirty) = (self.id, self.dirty);
        (editor.password, editor.bib_style, editor.merge.preview) = (self.password, self.bibliography, self.merge_preview);
    }
}

struct PreviousCommand {
    home: u64,
    first_new_id: super::documents::NewDocumentBoundary,
    move_source: Option<crate::cmd::moves::PendingMove>,
    default_language: Option<String>,
    notified_ime: bool,
    blocks: Option<BTreeMap<String, document::edit::Fragment>>,
}

impl PreviousCommand {
    fn restore_shared(self, editor: &mut Session) {
        editor.autocap = None;
        editor.input_report.changed = self.notified_ime;
        editor.prefs.default_language = self.default_language;
        if let Some(blocks) = self.blocks {
            editor.building_blocks = blocks;
        }
    }
}

struct AppliedCommand {
    selection: Selection,
    saved_edit_endpoint: Option<Selection>,
    before_ime: ImeCaretState,
    revision: u64,
    undo_mark: u64,
    undo: UndoGroup,
}

#[derive(PartialEq, Eq)]
enum UndoGroup {
    Skipped,
    Reused,
    Opened,
}

impl Session {
    pub fn run(&mut self, id: &str, params: &Value) -> CmdResult {
        self.dispatch(id, params, None)
    }

    pub fn run_prepared_edit(&mut self, id: &str, params: &Value, mut apply: impl FnMut(&mut Session) -> CmdResult) -> CmdResult {
        self.dispatch(id, params, Some(&mut apply))
    }

    fn dispatch(&mut self, id: &str, params: &Value, prepared: Option<Prepared<'_>>) -> CmdResult {
        if self.md_source.is_some()
            && let Some(spec) = self.registry.get(id)
        {
            crate::cmd::md_source::before_command(self, id, spec.mutates)?;
        }
        self.drop_stale_carried();
        self.drop_stale_pronoun();
        let home = self.document_id;
        let saved_pending = self.pending_formatting();
        let saved_selection = self.sel.clone();
        let outcome = self.transaction(home, id, params, prepared);

        if self.sel != saved_selection && !review_navigation(id) {
            self.review_target = None;
        }
        if outcome.is_ok() {
            self.finish_pending_formatting_edit(saved_pending);
            self.drop_stale_pronoun();
        } else if self.document_id == home {
            self.replace_pending_formatting(saved_pending);
        }
        outcome
    }

    fn transaction(&mut self, home: u64, id: &str, params: &Value, prepared: Option<Prepared<'_>>) -> CmdResult {
        let first_new_id = DOCUMENT_IDS.boundary();
        self.input_report.edit = ImeEditOutcome::default();
        let join = self.undo_join.consume(id, &self.sel);
        let registry = self.registry.clone();
        let spec = registry.get(id).ok_or_else(|| CmdError::Unknown(id.into()))?;
        if (spec.mutates && !review_action(id)) || selection_command(id) {
            self.review_target = None;
        }
        if let Some(reason) = (spec.enabled)(self) {
            return Err(CmdError::Disabled(format!("{id}: {reason}")));
        }
        let protected = spec.mutates && crate::cmd::protect::check_before(self, id, params)?;
        let mut previous = PreviousCommand {
            home,
            first_new_id,
            move_source: self.pending_move.clone(),
            default_language: self.prefs.default_language.clone(),
            notified_ime: self.input_report.changed,
            blocks: protected.then(|| self.building_blocks.clone()),
        };
        let force_tracking = spec.mutates && self.doc.settings.protection.as_deref() == Some("trackedChanges") && !self.doc.settings.track_changes;
        if force_tracking {
            self.doc.settings.track_changes = true;
        }
        self.record_for_repeat(spec, id, params);
        let equation = self.math.clone();
        let equation_exit = self.equation_exit;
        let equation_selection = equation.as_ref().map(|_| self.sel.clone());
        self.exit_equation(id);

        let mut before = spec.mutates.then(|| EditBefore::capture(self));
        let math_bold = self.math.as_ref().and_then(|active| active.bold);
        let replacement = Replacement::if_applicable(self, id, params);
        let undo = self.open_undo(spec, join);
        if (spec.mutates || history_command(id)) && !matches!(id, "edit.cut" | "edit.paste" | "edit.pasteSpecial") {
            self.pending_move = None;
        }
        let command = AppliedCommand {
            selection: self.sel.clone(),
            saved_edit_endpoint: self.edit_after.take(),
            before_ime: self.current_ime_caret_state(),
            revision: self.rev,
            undo_mark: self.undo_steps_so_far(),
            undo,
        };
        let outer_template = mem::take(&mut self.pending_template);
        let _anchor_scope = spec.mutates.then(|| self.suspend_text_box_anchor_reuse_for_command());
        let mut outcome = self.call_handler(id, spec, params, prepared);

        let changed_document = self.document_id != previous.home;
        let opened_on_failure = outcome.is_err() && self.order.iter().any(|&id| previous.first_new_id.includes(id));
        let elsewhere = changed_document || opened_on_failure;
        if protected
            && !elsewhere
            && outcome.is_ok()
            && let Some(saved) = &before
            && !crate::cmd::protect::outside_unchanged(&saved.state.doc, &self.doc, &self.author)
        {
            outcome = Err(CmdError::Disabled(format!("{id} can modify only the editable regions of a protected document")));
        }
        if elsewhere {
            self.edit_after = command.saved_edit_endpoint;
            self.pending_template = outer_template;
            if outcome.is_err()
                && force_tracking
                && let Some(saved) = &mut before
            {
                saved.state.doc.settings.track_changes = false;
            }
            self.finish_switch(previous, before, &outcome);
            return outcome;
        }

        if let Err(error) = self.commit_template(id, outer_template, outcome.is_ok()) {
            outcome = Err(error);
        }
        match &outcome {
            Ok(_) => self.finish_edit(id, spec, before, replacement.is_some(), math_bold, command),
            Err(error) => {
                self.edit_after = command.saved_edit_endpoint;
                self.input_report.edit = ImeEditOutcome::default();
                self.pending_move = previous.move_source.take();
                previous.restore_shared(self);
                if let Some(replacement) = replacement {
                    replacement.restore(self);
                }
                if let Some(mut saved) = before {
                    if force_tracking {
                        saved.state.doc.settings.track_changes = false;
                    }
                    self.ime_body_epoch = saved.body_epoch;
                    self.header_footer.position.set_return(saved.returns_to);
                    EditBefore::restore_state(self, saved.state);
                    self.find.results_selection = saved.search_range;
                    self.dirty = saved.dirty;
                    self.restore_rev(saved.revision);
                    if command.undo == UndoGroup::Opened {
                        self.join_anchor = false;
                    }
                }
                self.math = equation;
                self.equation_exit = equation_exit;
                if let Some(selection) = equation_selection {
                    self.sel = selection;
                }
                self.status = error.to_string();
            }
        }
        outcome
    }

    fn open_undo(&mut self, spec: &CommandSpec, join: bool) -> UndoGroup {
        let typing = matches!(spec.id, "text.insert" | "equation.type");
        if (spec.mutates && !typing) || (!spec.mutates && spec.id.starts_with("caret.")) {
            self.close_typing();
        }
        if !spec.mutates || spec.id == "view.markdownSourceText" {
            return UndoGroup::Skipped;
        }
        if join && self.join_anchor && self.can_undo() {
            return UndoGroup::Reused;
        }
        if self.checkpoint(if typing { "Typing" } else { spec.label }) { UndoGroup::Opened } else { UndoGroup::Reused }
    }

    fn exit_equation(&mut self, id: &str) {
        use super::EquationExit;
        let leaves = id.starts_with("text.") || selection_command(id) || (id.starts_with("edit.paste") && id != "edit.pasteFormat");
        self.equation_exit = match self.math.as_ref() {
            None => EquationExit::Outside,
            Some(_) if !leaves => EquationExit::Continuing,
            Some(active) => {
                let mut position = active.at.clone();
                position.off = position.off.saturating_add(OBJ.len_utf8());
                self.math = None;
                self.sel = Selection::caret(position);
                EquationExit::AfterObject
            }
        };
    }

    fn call_handler(&mut self, id: &str, spec: &CommandSpec, params: &Value, mut prepared: Option<Prepared<'_>>) -> CmdResult {
        self.run_depth = self.run_depth.saturating_add(1);
        let result = catch_unwind(AssertUnwindSafe(|| {
            if let Some(member) = crate::cmd::canvas::member_command(self, id, params) {
                return member;
            }
            crate::cmd::column::dispatch(
                self,
                id,
                spec.mutates,
                |editor, value| match prepared.as_mut() {
                    Some(apply) => apply(editor),
                    None => (spec.run)(editor, value),
                },
                params,
            )
        }));
        self.run_depth = self.run_depth.saturating_sub(1);
        result.unwrap_or_else(|panic| {
            let message =
                if let Some(s) = panic.downcast_ref::<String>() { s.as_str() } else { panic.downcast_ref::<&str>().copied().unwrap_or_default() };
            Err(CmdError::Failed(format!("{id} panicked: {message}")))
        })
    }

    fn record_for_repeat(&mut self, spec: &CommandSpec, id: &str, params: &Value) {
        if id.ends_with(".setDefault") || matches!(id, "defaults.reset" | "edit.undo" | "edit.redo" | "edit.repeat") {
            return;
        }
        let recording = self.recording.is_some() && !matches!(id, "tools.recordMacro" | "tools.macros") && (spec.mutates || selection_command(id));
        if !(spec.mutates || recording) {
            return;
        }
        let mut sanitized = params.clone();
        if let Some(object) = sanitized.as_object_mut() {
            object.remove("password");
        }
        if recording && let Some((_, commands)) = self.recording.as_mut() {
            commands.push((id.to_owned(), sanitized.clone()));
        }
        if spec.mutates {
            self.last_command = Some((id.to_owned(), sanitized));
        }
    }

    fn commit_template(&mut self, id: &str, earlier: Vec<crate::cmd::defaults::TemplateEdit>, succeeded: bool) -> Result<(), CmdError> {
        let changes = mem::replace(&mut self.pending_template, earlier);
        if changes.is_empty() || !succeeded {
            return Ok(());
        }
        if self.run_depth != 0 {
            self.pending_template.extend(changes);
            return Ok(());
        }
        let committed = catch_unwind(AssertUnwindSafe(|| crate::cmd::defaults::commit_template(self, changes)));
        committed.unwrap_or_else(|_| Err(CmdError::Failed(format!("{id} failed to update the Normal template"))))
    }

    fn finish_edit(
        &mut self,
        id: &str,
        spec: &CommandSpec,
        mut before: Option<EditBefore>,
        replaces: bool,
        math_bold: Option<bool>,
        command: AppliedCommand,
    ) {
        if let Some(saved) = before.as_ref() {
            crate::cmd::fmt_revisions::record(self, id, &saved.state.doc);
            self.doc.ensure_nonempty();
            self.doc.prune_text_boxes();
        }
        let unchanged =
            |editor: &Session, baseline: &Option<EditBefore>| !replaces && baseline.as_ref().is_some_and(|saved| saved.no_edit(editor, math_bold));
        let changes_doc = spec.mutates && !unchanged(self, &before);
        if changes_doc {
            self.touch();
        }
        let moved_connectors = spec.mutates && crate::cmd::connectors::reroutes_after(id) && crate::cmd::connectors::reroute(self);
        if moved_connectors {
            self.touch();
        }
        let no_edit = spec.mutates && !changes_doc && !moved_connectors && unchanged(self, &before);
        if no_edit && let Some(saved) = before.as_mut() {
            self.edits = mem::take(&mut saved.state.edits);
            self.dirty = saved.dirty;
            let touched = self.rev;
            self.restore_rev(saved.revision);
            crate::cmd::draw::rekey_lasso(self, touched, saved.revision);
            if command.undo == UndoGroup::Opened {
                self.join_anchor = false;
            }
        }

        self.clamp_selection();
        let endpoint = mem::replace(&mut self.edit_after, command.saved_edit_endpoint).unwrap_or_else(|| self.sel.clone());
        if spec.mutates
            && !no_edit
            && !matches!(id, "edit.undo" | "edit.redo" | "view.markdownSourceText")
            && command.undo_mark == self.undo_steps_so_far()
        {
            self.record_edit_location(command.undo == UndoGroup::Opened, id == "document.setText", &command.selection, &endpoint);
        }
        if id == "document.setText" {
            if self.find.results_selection.as_ref().is_some_and(|(start, _)| start.story == StoryRef::Body) {
                self.find.clear_results();
            }
        } else if !no_edit && let Some(saved) = before.as_mut() {
            self.adjust_results_selection(&saved.state.doc, Some(&command.selection), Some(&endpoint), saved.search_range.take());
        }

        self.report_ime(spec.mutates, no_edit, command.before_ime);
        if self.in_header_footer() {
            if command.selection.drag.end.story == StoryRef::Body {
                self.header_footer.position.set_return(Some(command.selection.clone()));
            }
        } else if command.selection.drag.end.story != StoryRef::Body {
            self.header_footer.position.set_section(None);
        }
        let new_selection = self.sel != command.selection;
        if !spec.mutates && new_selection {
            self.close_typing();
        }
        if spec.mutates && !no_edit && !matches!(id, "edit.undo" | "edit.redo") {
            self.note_edit();
        }
        crate::cmd::outline::after_command(self, &command.selection, self.rev != command.revision);

        let moved_after_outline = self.sel != command.selection;
        if (spec.mutates || moved_after_outline) && !retains_objects(id, moved_after_outline) {
            self.also_selected.clear();
        }
        if id != "select.member" && (moved_after_outline || selection_command(id) || history_command(id)) {
            self.member = None;
        }
        let original = before.as_ref().map(|saved| &saved.state.doc);
        self.note_typing(id, original, &command.selection);
        if id == "text.insert"
            && !no_edit
            && let Some(document) = original
        {
            self.note_text_layout_edit(document, command.revision, &command.selection);
        }
    }

    fn report_ime(&mut self, mutates: bool, no_edit: bool, before: ImeCaretState) {
        let moved = !self.ime_caret_matches(&before);
        if self.input_report.finish(moved, mutates && !no_edit) {
            self.input_report.changed |= !self.ime_origin && !no_edit;
            // When the caret stays put, the transaction already owns a copy.
            self.refresh_ime_receipt(if moved { self.current_ime_caret_state() } else { before });
        }
    }

    fn finish_switch(&mut self, mut previous: PreviousCommand, before: Option<EditBefore>, result: &CmdResult) {
        self.input_report.edit = ImeEditOutcome::default();
        if let Err(error) = result {
            if self.is_open(previous.home) {
                let _ = self.switch_document(previous.home);
                let opened: Vec<_> = self.order.iter().copied().filter(|&id| previous.first_new_id.includes(id) && id != previous.home).collect();
                for id in opened {
                    let _ = self.close_document(id);
                }
                if let Some(saved) = before {
                    EditBefore::restore_state(self, saved.state);
                }
                self.pending_move = previous.move_source.take();
            }
            previous.restore_shared(self);
            self.status = error.to_string();
            return;
        }
        self.put_back_parked(previous.home, before.map(|saved| saved.state));
        self.clamp_selection();
        self.refresh_ime_receipt(self.current_ime_caret_state());
        if !self.ime_origin {
            self.input_report.changed = true;
        }
    }
}

fn selection_command(id: &str) -> bool {
    id.starts_with("caret.") || id.starts_with("select.")
}

fn history_command(id: &str) -> bool {
    matches!(id, "edit.undo" | "edit.undoTo" | "edit.redo")
}

fn review_action(id: &str) -> bool {
    matches!(id, "review.accept" | "review.reject" | "review.acceptAndNext" | "review.rejectAndNext")
}

fn review_navigation(id: &str) -> bool {
    review_action(id) || matches!(id, "review.nextChange" | "review.previousChange")
}

fn retains_objects(id: &str, changed_selection: bool) -> bool {
    if matches!(id, "select.addObject" | "arrange.ungroup") {
        return true;
    }
    if changed_selection {
        return false;
    }
    match id.split_once('.') {
        Some(("arrange", command)) => matches!(command, "rotate" | "rotation"),
        Some(("shape", command)) => matches!(command, "fill" | "effects" | "outline" | "size" | "rotation" | "alignText" | "textDirection"),
        Some(("picture", command)) => matches!(
            command,
            "size"
                | "reset"
                | "corrections"
                | "color"
                | "iconColor"
                | "effects"
                | "transparency"
                | "removeBackground"
                | "compress"
                | "style"
                | "border"
        ),
        _ => false,
    }
}
