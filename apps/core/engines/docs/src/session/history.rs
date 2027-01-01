//! Undo and redo exchange the same document snapshot in opposite directions.

use std::{collections::VecDeque, mem, sync::Arc};

use document::edit::{Fragment, document_radio_form_ids};
use document::para::OBJ;
use document::{Document, InlineObject, Paragraph, Pos, StoryRef};

use super::Session;
use super::doc_state::{MAX_UNDO, Selection, UNDO_LIST_MAX, Undo, next_math_session};

const TYPING: &str = "Typing";

/// One command consumes all outstanding requests. The request follows the
/// input owner when a window or document is parked.
#[derive(Clone, Default)]
pub(crate) struct UndoJoin {
    command: bool,
    equation: bool,
    composition: Option<Selection>,
}

impl UndoJoin {
    pub(super) fn consume(&mut self, id: &str, selection: &Selection) -> bool {
        let request = mem::take(self);
        if request.command {
            return true;
        }
        match id {
            "equation.type" | "equation.backspace" => request.equation,
            "text.insert" => request.composition.as_ref() == Some(selection),
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Undo,
    Redo,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum TypingGroup {
    #[default]
    Closed,
    Open,
}

/// Snapshots on either side of `cursor` describe the operations immediately
/// before and after the live state. Crossing an entry updates it in place.
#[derive(Clone, Default)]
pub(crate) struct EditHistory {
    entries: Arc<VecDeque<Arc<Undo>>>,
    cursor: usize,
    evicted: u64,
    pub(super) typing: TypingGroup,
}

impl EditHistory {
    fn index(&self, direction: Direction) -> Option<usize> {
        match direction {
            Direction::Undo => self.cursor.checked_sub(1),
            Direction::Redo => (self.cursor < self.entries.len()).then_some(self.cursor),
        }
    }

    fn next(&self, direction: Direction) -> Option<&Undo> {
        let index = self.index(direction)?;
        Some(self.entries[index].as_ref())
    }

    fn recent(&mut self) -> Option<&mut Undo> {
        let index = self.index(Direction::Undo)?;
        let entry = &mut Arc::make_mut(&mut self.entries)[index];
        Some(Arc::make_mut(entry))
    }

    fn record(&mut self, snapshot: Undo) {
        let timeline = Arc::make_mut(&mut self.entries);
        timeline.insert(self.cursor, Arc::new(snapshot));
        self.cursor += 1;
        self.trim_history();
    }

    // Automatic edits can preserve the future. Crossing such an edit can
    // overflow either side even if the most recent checkpoint fit the limit.
    fn trim_history(&mut self) {
        if self.cursor > MAX_UNDO {
            let excess = self.cursor - MAX_UNDO;
            Arc::make_mut(&mut self.entries).drain(..excess);
            self.evicted = self.evicted.saturating_add(excess as u64);
            self.cursor = MAX_UNDO;
        }
        let keep = self.cursor + MAX_UNDO;
        if self.entries.len() > keep {
            Arc::make_mut(&mut self.entries).truncate(keep);
        }
    }

    fn remove_past_from(&mut self, start: usize) {
        if start < self.cursor {
            let timeline = Arc::make_mut(&mut self.entries);
            timeline.drain(start..self.cursor);
            self.cursor = start;
        }
    }

    fn clear_redo(&mut self) {
        if self.cursor < self.entries.len() {
            if self.cursor == 0 {
                self.entries = Arc::default();
            } else {
                Arc::make_mut(&mut self.entries).truncate(self.cursor);
            }
        }
    }

    fn label(&self, direction: Direction) -> Option<&str> {
        let position = self.index(direction)?;
        Some(&self.entries[position].label)
    }

    fn labels(&self, limit: usize) -> impl Iterator<Item = &str> {
        self.entries.iter().take(self.cursor).rev().take(limit).map(|entry| entry.label.as_str())
    }

    pub(crate) fn depth(&self) -> usize {
        self.cursor
    }

    fn mark(&self) -> u64 {
        self.evicted.saturating_add(self.cursor as u64)
    }
}

impl Direction {
    fn from_redo(redo: bool) -> Self {
        if redo { Self::Redo } else { Self::Undo }
    }
}

impl Session {
    /// Reserve IDs in the open document, its snapshots, and local fragments before paste.
    pub(crate) fn remap_pasted_radio_forms(&self, pasted: &mut Fragment) -> document::Result<()> {
        let identity = self.document_id();
        if !pasted.needs_radio_form_remap(identity) {
            return Ok(());
        }
        let snapshots = self.edits.entries.iter().map(|item| &item.doc);
        let mut reserved = document_radio_form_ids(std::iter::once(&self.doc).chain(snapshots));
        let recent = self.clip_history.items().iter().map(|item| &item.fragment);
        for source in self.clipboard.iter().chain(recent).chain(self.building_blocks.values()) {
            source.reserve_local_radio_forms(identity, &mut reserved);
        }
        pasted.remap_pasted_radio_forms(identity, reserved)
    }

    fn waiting_math_bold(&self) -> Option<(Pos, bool)> {
        let equation = self.math.as_ref()?;
        Some((equation.at.clone(), equation.bold?))
    }

    fn append_history(&mut self, snapshot: Undo) {
        self.edits.record(snapshot);
        self.join_anchor = true;
    }

    /// Return true when this edit starts a new history entry.
    pub fn checkpoint(&mut self, label: &str) -> bool {
        let typing = label == TYPING;
        if typing && self.typing_open() {
            return false;
        }
        self.edits.clear_redo();
        self.append_history(Undo {
            label: label.into(),
            doc: self.doc.clone(),
            sel: self.sel.clone(),
            formatting: self.pending_formatting(),
            column: self.column_selection.block().cloned(),
            math_bold: self.waiting_math_bold(),
            edit_before: Some(self.sel.clone()),
            edit_after: None,
            replaces_body: false,
        });
        self.edits.typing = if typing { TypingGroup::Open } else { TypingGroup::Closed };
        true
    }

    pub(super) fn record_edit_location(&mut self, new_entry: bool, replaces_body: bool, before: &Selection, after: &Selection) {
        let Some(snapshot) = self.edits.recent() else { return };
        if new_entry {
            snapshot.edit_before = Some(before.clone());
            snapshot.edit_after = Some(after.clone());
            snapshot.replaces_body = replaces_body;
            return;
        }

        // Joined edits map a scoped search only if their original paragraphs agree.
        snapshot.replaces_body |= replaces_body;
        let same_paragraph = snapshot
            .edit_before
            .as_ref()
            .is_some_and(|origin| (origin.drag.end.story, &origin.drag.end.path) == (before.drag.end.story, &before.drag.end.path));
        snapshot.edit_after = same_paragraph.then(|| after.clone());
        if !same_paragraph {
            snapshot.edit_before = None;
        }
    }

    pub(crate) fn drop_last_undo_step(&mut self) {
        if let Some(index) = self.edits.index(Direction::Undo) {
            self.edits.remove_past_from(index);
        }
    }

    /// Record an automatic transformation using the state just before it ran.
    pub fn push_undo(&mut self, label: &str, doc: Document, sel: Selection) {
        if self.edits.next(Direction::Undo).is_some_and(|entry| entry.edit_before.is_some())
            && let Some(entry) = self.edits.recent()
        {
            entry.edit_after = Some(sel.clone());
        }
        self.append_history(Undo {
            label: label.into(),
            doc,
            edit_before: Some(sel.clone()),
            edit_after: Some(self.sel.clone()),
            replaces_body: false,
            sel,
            formatting: self.pending_formatting(),
            column: None,
            math_bold: self.waiting_math_bold(),
        });
        self.close_typing();
    }

    pub fn stroke_undo_keeps_selection(&self) -> bool {
        self.stroke_keeps_selection(Direction::Undo)
    }

    pub fn stroke_redo_keeps_selection(&self) -> bool {
        self.stroke_keeps_selection(Direction::Redo)
    }

    fn stroke_keeps_selection(&self, direction: Direction) -> bool {
        let Some(step) = self.edits.next(direction) else { return false };
        if self.registry.get("draw.stroke").is_none_or(|command| command.label != step.label) {
            return false;
        }
        let live = (&self.doc, &self.sel);
        let saved = (&step.doc, &step.sel);
        let ((before, a), (after, b)) = match direction {
            Direction::Undo => (saved, live),
            Direction::Redo => (live, saved),
        };
        let same = |old, new| same_stroke_endpoint(before, after, old, new);
        same(&a.drag.start, &b.drag.start) && (a.is_collapsed() && b.is_collapsed() || same(&a.drag.end, &b.drag.end))
    }

    pub fn undo_depth(&self) -> usize {
        self.edits.depth()
    }

    pub(crate) fn undo_steps_so_far(&self) -> u64 {
        self.undo_mark()
    }

    pub fn undo_mark(&self) -> u64 {
        self.edits.mark()
    }

    pub fn merge_undo_since(&mut self, mark: u64) {
        let retained = mark.saturating_sub(self.edits.evicted).saturating_add(1);
        if let Ok(index) = usize::try_from(retained) {
            self.edits.remove_past_from(index);
        }
    }

    pub fn revert_since(&mut self, mark: u64) {
        let history = &self.edits;
        if mark < history.evicted {
            return;
        }
        let depth = history.mark();
        for _ in mark..depth {
            if !self.undo() {
                break;
            }
        }
        self.edits.clear_redo();
    }

    pub fn undo_steps(&mut self, count: usize) -> usize {
        // A preceding undo can change protection. Check the next entry
        // against the newly restored document before each transition.
        for done in 0..count {
            if self.step_lifts_protection(false) || !self.undo() {
                return done;
            }
        }
        count
    }

    pub fn undo(&mut self) -> bool {
        let depth = self.undo_mark();
        if let Some(exception) = self.autocap.take().filter(|entry| entry.depth == depth) {
            exception.add_exceptions(&mut self.prefs.autocorrect);
        }
        self.apply_history(Direction::Undo)
    }

    pub fn redo(&mut self) -> bool {
        self.apply_history(Direction::Redo)
    }

    pub fn step_lifts_protection(&self, redo: bool) -> bool {
        self.edits.next(Direction::from_redo(redo)).is_some_and(|entry| crate::cmd::protect::protection_lifted(&self.doc, &entry.doc))
    }

    fn apply_history(&mut self, direction: Direction) -> bool {
        self.close_typing();
        let Some(index) = self.edits.index(direction) else { return false };
        let history = &mut self.edits;
        let entry = &mut Arc::make_mut(&mut history.entries)[index];
        let previous = Arc::make_mut(entry);

        // The same slot can be crossed in the other direction. Only clone an
        // entry when a command checkpoint or preview still has a reference to it.
        mem::swap(&mut self.doc, &mut previous.doc);
        mem::swap(&mut self.sel, &mut previous.sel);
        mem::swap(&mut self.formatting, &mut previous.formatting);
        previous.column = self.column_selection.replace_block(previous.column.take());
        mem::swap(&mut previous.edit_before, &mut previous.edit_after);
        previous.math_bold = exchange_math_bold(self.math.as_mut(), previous.math_bold.take());
        history.cursor = match direction {
            Direction::Undo => index,
            Direction::Redo => index + 1,
        };

        let bounds = self.find.results_selection.clone();
        if previous.replaces_body && bounds.as_ref().is_some_and(|(start, _)| start.story == StoryRef::Body) {
            self.find.clear_results();
        } else if bounds.is_some() {
            let entry = Arc::clone(entry);
            self.adjust_results_selection(&entry.doc, entry.edit_before.as_ref(), entry.edit_after.as_ref(), bounds);
        }
        self.edits.trim_history();
        self.note_body_replaced();
        if let Some(equation) = &mut self.math {
            if let Some(session) = next_math_session() {
                equation.session = session;
            } else {
                self.math = None;
            }
        }
        self.touch();
        true
    }

    pub fn reset_history(&mut self) {
        let evicted = self.edits.evicted;
        self.edits = EditHistory { evicted, ..Default::default() };
        self.join_anchor = false;
        self.autocap = None;
    }

    pub fn clear_versions(&mut self) {
        self.versions.clear();
    }
}

impl Session {
    pub fn can_undo(&self) -> bool {
        self.edits.index(Direction::Undo).is_some()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.edits.label(Direction::Undo)
    }

    pub fn undo_history(&self) -> Vec<&str> {
        self.edits.labels(UNDO_LIST_MAX).collect()
    }

    pub fn undo_labels(&self) -> Vec<String> {
        self.edits.labels(self.edits.depth()).map(str::to_owned).collect()
    }

    pub fn can_redo(&self) -> bool {
        self.edits.index(Direction::Redo).is_some()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.edits.label(Direction::Redo)
    }

    /// Record zoom and the document's latest save metadata.
    pub fn stamp_save(&mut self) {
        let settings = &mut self.doc.settings;
        settings.zoom = crate::cmd::view::saved_zoom(&self.view);
        let timestamp = crate::cmd::saved_iso();
        let meta = &mut self.doc.core;
        if meta.created.is_empty() {
            meta.created.push_str(&timestamp);
        }
        timestamp.clone_into(&mut meta.modified);
        meta.last_modified_by.clone_from(&self.author);
        meta.revision = meta.revision.saturating_add(1);
    }
}

impl Session {
    pub fn typing_open(&self) -> bool {
        self.edits.typing == TypingGroup::Open
    }

    pub fn continue_typing(&mut self) {
        if self.edits.label(Direction::Undo) == Some(TYPING) {
            self.edits.typing = TypingGroup::Open;
        }
    }

    pub fn close_typing(&mut self) {
        self.edits.typing = TypingGroup::Closed;
    }

    /// Request that the next command use the existing undo entry.
    pub fn join_next_undo(&mut self) {
        self.undo_join.command = true;
    }

    /// Permit a replacement to share the preceding equation deletion.
    pub fn join_next_equation_edit(&mut self) {
        self.undo_join.equation = true;
    }

    pub fn clear_equation_join(&mut self) {
        self.undo_join.equation = false;
    }

    /// Only share the deletion's history entry at its current endpoints.
    pub fn join_next_ime_text_replacement(&mut self) {
        let selection = &self.sel;
        let saved = &mut self.undo_join.composition;
        if let Some(previous) = saved {
            previous.clone_from(selection);
        } else {
            saved.replace(selection.clone());
        }
    }

    pub fn ime_text_join_pending(&self) -> bool {
        self.undo_join.composition.is_some()
    }

    pub fn clear_ime_joins(&mut self) {
        self.clear_ime_text_join();
        self.clear_equation_join();
    }

    pub fn clear_ime_text_join(&mut self) {
        self.undo_join.composition.take();
    }
}

fn exchange_math_bold(equation: Option<&mut super::MathEdit>, saved: Option<(Pos, bool)>) -> Option<(Pos, bool)> {
    let current = equation?;
    let replacement = saved.and_then(|(at, bold)| (at == current.at).then_some(bold));
    mem::replace(&mut current.bold, replacement).map(|bold| (current.at.clone(), bold))
}

fn same_stroke_endpoint(before: &Document, after: &Document, old: &Pos, new: &Pos) -> bool {
    if (&old.path, old.story) != (&new.path, new.story) {
        return false;
    }
    if old.story != StoryRef::Body {
        return old.off == new.off;
    }
    let (Some(a), Some(b)) = (before.para_at(old), after.para_at(new)) else { return false };
    if a.text == b.text && a.objects == b.objects {
        return old.off == new.off;
    }
    only_inserted_shape(a, b).is_some_and(|at| {
        let delta = if old.off > at { OBJ.len_utf8() } else { 0 };
        old.off.checked_add(delta) == Some(new.off)
    })
}

fn only_inserted_shape(before: &Paragraph, after: &Paragraph) -> Option<usize> {
    if after.objects.len().checked_sub(before.objects.len()) != Some(1) || after.text.len().checked_sub(before.text.len()) != Some(OBJ.len_utf8()) {
        return None;
    }
    let shared = before.objects.iter().zip(&after.objects).take_while(|(left, right)| left == right).count();
    let (offset, extra) = after.objects_with_offsets().nth(shared)?;
    let duplicates_previous = shared.checked_sub(1).and_then(|index| after.objects.get(index)) == Some(extra);
    if duplicates_previous || !matches!(extra, InlineObject::Shape { .. }) || before.objects[shared..] != after.objects[shared + 1..] {
        return None;
    }
    let (old_prefix, old_suffix) = before.text.split_at_checked(offset)?;
    let (new_prefix, new_suffix) = after.text.split_at_checked(offset)?;
    (old_prefix == new_prefix && new_suffix.strip_prefix(OBJ) == Some(old_suffix)).then_some(offset)
}

#[cfg(test)]
mod timeline_tests {
    use super::*;

    #[test]
    fn automatic_edits_bound_both_sides_and_keep_the_nearest_snapshot() {
        let mut editor = Session::new(Document::from_text("start"));
        for step in 0..=MAX_UNDO {
            let label = step.to_string();
            editor.push_undo(&label, editor.doc.clone(), editor.sel.clone());
            assert!(editor.undo());
            assert_eq!(editor.redo_label(), Some(label.as_str()));
        }
        assert_eq!(editor.edits.entries.len(), MAX_UNDO);
        assert_eq!(editor.undo_depth(), 0);
        editor.push_undo("insert", editor.doc.clone(), editor.sel.clone());
        for _ in 0..MAX_UNDO {
            assert!(editor.redo());
        }
        assert!(!editor.redo());
        assert_eq!(editor.undo_mark(), MAX_UNDO as u64 + 1);
        assert_eq!(editor.undo_depth(), MAX_UNDO);
        assert_eq!(editor.undo_label(), Some("1"));
        assert_eq!(editor.edits.entries.len(), MAX_UNDO);
    }

    #[test]
    fn merging_past_edits_preserves_future_until_the_next_checkpoint() {
        let story = StoryRef::Body;
        let mut edit = Session::new(Document::from_text("draft"));
        let mark = edit.undo_mark();

        assert!(edit.checkpoint("A"));
        edit.doc = Document::from_text("first");
        assert!(edit.checkpoint("B"));
        edit.doc = Document::from_text("second");
        assert!(edit.checkpoint("C"));
        edit.doc = Document::from_text("third");

        assert!(edit.undo());
        assert_eq!(edit.doc.plain_text(story), "second");
        edit.merge_undo_since(mark);
        assert_eq!(edit.undo_labels(), ["A"]);
        assert_eq!(edit.redo_label(), Some("C"));
        let preview = edit.edits.clone();

        assert!(edit.redo());
        assert_eq!(edit.doc.plain_text(story), "third");
        assert_eq!(preview.label(Direction::Redo), Some("C"));
        assert!(edit.undo());
        assert_eq!(edit.doc.plain_text(story), "second");
        edit.push_undo("Automatic", Document::from_text("uncorrected second"), edit.sel.clone());
        assert_eq!(edit.redo_label(), Some("C"));

        assert!(edit.checkpoint("New branch"));
        edit.doc = Document::from_text("different third");
        assert!(!edit.redo());
        assert!(edit.undo());
        assert_eq!(edit.doc.plain_text(story), "second");
        assert!(edit.undo());
        assert_eq!(edit.doc.plain_text(story), "uncorrected second");
        assert!(edit.undo());
        assert_eq!(edit.doc.plain_text(story), "draft");
        assert!(!edit.undo());
    }
}
