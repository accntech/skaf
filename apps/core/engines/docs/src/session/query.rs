//! Read editor context and keep search ranges attached to their document text.

use std::{
    collections::VecDeque,
    ops::Range,
    sync::{Arc, Mutex, PoisonError},
};

use document::{Block, Cell, Document, PartKind, Path, Pos, StoryRef, Table};
use layout::display::BalloonMode;

use super::doc_state::{CellRange, ColumnBlock, EDIT_MARKS, Selection};
use super::{Session, ViewMode, untitled_name};

mod region;
mod revision;
mod statistics;
mod typing;
pub(crate) use typing::PendingFormatting;

type AnchorCache = Arc<Mutex<TextBoxAnchorReads>>;

#[derive(Default)]
pub(super) struct TextBoxAnchorReads {
    last: Option<(AnchorKey, Option<Pos>)>,
    readers: usize,
    mutations: usize,
}

#[derive(PartialEq, Eq)]
struct AnchorKey {
    owner: u64,
    version: u64,
    generation: u64,
    part: u32,
}

#[derive(Clone, Copy)]
enum AnchorAccess {
    ReadPass,
    Edit,
}

struct AnchorScope {
    cache: AnchorCache,
    access: AnchorAccess,
}

impl AnchorScope {
    fn begin(cache: &AnchorCache, access: AnchorAccess) -> Self {
        let mut state = cache.lock().unwrap_or_else(PoisonError::into_inner);
        match access {
            AnchorAccess::ReadPass => state.readers += 1,
            AnchorAccess::Edit => {
                state.mutations += 1;
                state.last = None;
            }
        }
        Self { cache: Arc::clone(cache), access }
    }
}

impl Drop for AnchorScope {
    fn drop(&mut self) {
        let mut state = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        match self.access {
            AnchorAccess::ReadPass => {
                state.readers -= 1;
                if state.readers == 0 {
                    state.last = None;
                }
            }
            AnchorAccess::Edit => state.mutations -= 1,
        }
    }
}

/// Go Back keeps its own cursor, independent of the active selection.
#[derive(Default)]
pub(super) struct RecentPlaces {
    marks: VecDeque<Pos>,
    next: usize,
}

impl RecentPlaces {
    fn note(&mut self, position: &Pos) {
        if let Some(last) = self.marks.back_mut().filter(|mark| (mark.story, &mark.path) == (position.story, &position.path)) {
            last.clone_from(position);
        } else {
            self.marks.push_back(position.clone());
            if self.marks.len() > EDIT_MARKS {
                self.marks.pop_front();
            }
        }
        self.next = 0;
    }

    fn walk(&mut self, doc: &Document, current: &Pos) -> Option<Pos> {
        let count = self.marks.len();
        for _ in 0..count {
            let position = doc.clamp(&self.marks[count - self.next - 1]);
            self.next += 1;
            if self.next == count {
                self.next = 0;
            }
            if &position != current || count == 1 {
                return Some(position);
            }
        }
        self.marks.back().map(|last| doc.clamp(last))
    }
}

impl Session {
    /// Reuse one anchor lookup during a host drawing pass.
    pub fn reuse_text_box_anchors(&self) -> impl Drop + use<> {
        AnchorScope::begin(&self.text_box_anchor_reads, AnchorAccess::ReadPass)
    }

    pub(super) fn suspend_text_box_anchor_reuse_for_command(&self) -> impl Drop + use<> {
        AnchorScope::begin(&self.text_box_anchor_reads, AnchorAccess::Edit)
    }

    pub(crate) fn text_box_anchor(&self, part: u32) -> Option<Pos> {
        let resolve = || self.doc.text_box_anchor(part);
        let Some(generation) = self.text_box_anchor_epoch else { return resolve() };
        let key = AnchorKey { owner: self.document_id, version: self.rev, generation, part };
        let mut state = self.text_box_anchor_reads.lock().unwrap_or_else(PoisonError::into_inner);
        if state.readers == 0 || state.mutations != 0 {
            drop(state);
            return resolve();
        }
        if let Some((_, at)) = state.last.as_ref().filter(|(prior, _)| *prior == key) {
            return at.clone();
        }
        let found = resolve();
        state.last = Some((key, found.clone()));
        found
    }

    pub(super) fn note_edit(&mut self) {
        self.recent_places.note(&self.sel.drag.end);
    }

    /// Cycle through stored edit positions to the next valid point.
    pub fn go_back(&mut self) -> Option<Pos> {
        self.recent_places.walk(&self.doc, &self.sel.drag.end)
    }

    fn selected_column_block(&self) -> Option<&ColumnBlock> {
        self.column_selection.block().filter(|column| column.sel == self.sel)
    }

    pub fn column_segments(&self) -> Option<&[(Pos, Pos)]> {
        let column = self.selected_column_block()?.view();
        if column.cells.is_some_and(|range| range.stream) { None } else { Some(column.segments) }
    }

    pub fn has_style_selection(&self) -> bool {
        self.selected_column_block().is_some_and(|block| block.axes.is_none())
    }

    pub fn cell_range(&self) -> Option<&CellRange> {
        self.selected_column_block()?.cells.as_ref()
    }

    pub fn sel_ends(&self) -> &Selection {
        self.widened.as_ref().and_then(|expanded| expanded.original_for(&self.sel)).unwrap_or(&self.sel)
    }

    pub fn selects_whole_story(&self) -> bool {
        let (start, end) = self.sel.ordered();
        let story = self.story();
        start == self.doc.start_of(story) && end == self.doc.end_of(story)
    }

    pub fn in_header_footer(&self) -> bool {
        self.story().0.and_then(|id| self.doc.parts.get(&id)).is_some_and(|part| matches!(part.kind, PartKind::Header | PartKind::Footer))
    }

    pub fn find_results(&mut self) -> &[(Pos, Pos)] {
        match self.find.results_revision {
            Some((version, story)) if version != self.rev => {
                let mut matches = crate::cmd::edit::search(self, story).unwrap_or_default();
                if let Some((start, end)) = &self.find.results_selection {
                    matches.retain(|(a, b)| a >= start && b <= end);
                }
                self.find.replace_navigation(self.rev, story, matches);
            }
            _ => {}
        }
        &self.find.results
    }

    pub(crate) fn adjust_results_selection(
        &mut self,
        before: &Document,
        sel_before: Option<&Selection>,
        sel_after: Option<&Selection>,
        bounds: Option<(Pos, Pos)>,
    ) {
        if self.find.results_selection.is_none() {
            return;
        }
        let Some((start, end)) = bounds else { return };
        let mapped = map_bounds(before, &self.doc, sel_before.zip(sel_after), [start, end]);
        if let Some(bounds) = mapped {
            self.find.results_selection = Some(bounds);
        } else {
            self.find.clear_results();
        }
    }

    pub fn find_highlights(&mut self) -> &[(Pos, Pos)] {
        if !self.find.highlight {
            return &[];
        }
        if self.find.current_body_results(self.rev) {
            return &self.find.results;
        }
        let version = self.rev;
        if self.find.highlights.as_ref().is_none_or(|(revision, _)| *revision != version) {
            self.find.highlights = Some((version, crate::cmd::edit::search(self, StoryRef::Body).unwrap_or_default()));
        }
        match &self.find.highlights {
            Some((_, matches)) => matches,
            None => &[],
        }
    }

    fn balloons_for(&self, mode: ViewMode) -> bool {
        if mode != ViewMode::Print || self.view.multi_page || self.view.comments_pane {
            return false;
        }
        self.view.show_markup && self.prefs.markup.balloons != BalloonMode::Inline
    }

    pub fn balloons_shown(&self) -> bool {
        !self.view.read_mode && self.balloons_for(self.view.mode)
    }

    pub fn revisions_in_balloons(&self) -> bool {
        !self.view.read_mode && self.revision_balloons_for(self.view.mode)
    }

    pub(super) fn revision_balloons_for(&self, mode: ViewMode) -> bool {
        let options = &self.prefs.markup;
        options.insertions_deletions && options.balloons == BalloonMode::Revisions && self.balloons_for(mode)
    }

    pub fn user_initials(&self) -> String {
        let explicit = self.initials.trim();
        if !explicit.is_empty() {
            return explicit.into();
        }
        self.author.split_whitespace().filter_map(|name| name.chars().next()).collect()
    }

    /// Name and full path for filename fields. For an unsaved document use its assigned name.
    pub fn resolved_filenames(&self) -> (String, String) {
        let Some(path) = self.path.as_deref() else {
            let name = self.file_name.clone().unwrap_or_else(|| untitled_name(self.untitled));
            return (name.clone(), name);
        };
        (path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(), path.to_string_lossy().into_owned())
    }
}

#[derive(Clone, Copy)]
struct EditLocation<'a> {
    before: &'a [u32],
    after: &'a [u32],
    byte: usize,
}

impl<'a> EditLocation<'a> {
    fn for_story(story: StoryRef, (before, after): (&'a Selection, &'a Selection)) -> Option<Self> {
        if before.drag.end.story != story || after.drag.end.story != story {
            return None;
        }
        let before = (&before.drag.start).min(&before.drag.end);
        let after = (&after.drag.start).min(&after.drag.end);
        Some(Self { before: &before.path.0, after: &after.path.0, byte: before.off.min(after.off) })
    }

    fn first_change(self, axis: usize) -> Option<usize> {
        Some((*self.before.get(axis)?).min(*self.after.get(axis)?) as usize)
    }

    fn within(self, before: &[u32], after: &[u32]) -> Option<Self> {
        Some(Self { before: self.before.strip_prefix(before)?, after: self.after.strip_prefix(after)?, byte: self.byte })
    }
}

fn map_bounds(before: &Document, after: &Document, caret: Option<(&Selection, &Selection)>, [start, end]: [Pos; 2]) -> Option<(Pos, Pos)> {
    let story = start.story;
    if end.story != story {
        return None;
    }
    let previous = before.story(story)?;
    let current = after.story(story)?;
    let location = caret.and_then(|pair| EditLocation::for_story(story, pair));
    let translate = |position: Pos, right_edge| {
        let (path, off) = map_block_path(previous, current, &position.path.0, position.off, right_edge, location)?;
        Some(Pos::new(story, Path(path), off))
    };
    let start = translate(start, false)?;
    let end = translate(end, true)?;
    (start < end).then_some((start, end))
}

struct Changed {
    prior: Range<usize>,
    current: Range<usize>,
}

impl Changed {
    fn unchanged_index(&self, old: usize) -> Option<usize> {
        if old < self.prior.start { Some(old) } else { self.current.end.checked_add(old.checked_sub(self.prior.end)?) }
    }

    fn single_replacement(&self) -> bool {
        self.prior.len() == 1 && self.current.len() == 1
    }
}

/// Narrow an edit by trimming equal blocks on both sides. When repeated content
/// makes its location ambiguous, keep the existing selection only with a caret hint.
fn changed_slice<T>(
    before: &[T],
    after: &[T],
    limit: Option<usize>,
    same_allocation: impl Fn(&T, &T) -> bool,
    equal: impl Fn(&T, &T) -> bool,
) -> Option<Changed> {
    let matches = |(left, right): (&T, &T)| same_allocation(left, right) || equal(left, right);
    let min_len = before.len().min(after.len());
    let exact = before.len() == after.len() && before.iter().zip(after).all(matches);
    let prefix = if exact {
        before.len()
    } else {
        before
            .iter()
            .zip(after)
            .enumerate()
            .take_while(|(index, (left, right))| same_allocation(left, right) || (limit.is_none_or(|cap| *index < cap) && equal(left, right)))
            .count()
    };
    let reverse_pairs = || before.iter().rev().zip(after.iter().rev());
    let suffix = reverse_pairs().take(min_len - prefix).take_while(|&(a, b)| matches((a, b))).count();
    if limit.is_none()
        && !exact
        && before.iter().zip(after).take(prefix).any(|(left, right)| !same_allocation(left, right))
        && prefix + reverse_pairs().take_while(|&(a, b)| matches((a, b))).count() > min_len
    {
        return None;
    }
    Some(Changed { prior: prefix..before.len() - suffix, current: prefix..after.len() - suffix })
}

fn same_cell_storage(before: &Cell, after: &Cell) -> bool {
    before.blocks.len() == after.blocks.len() && before.blocks.iter().zip(&after.blocks).all(|(a, b)| Arc::ptr_eq(a, b))
}

fn same_cell_content(before: &Cell, after: &Cell) -> bool {
    before.blocks == after.blocks
}

fn map_block_path(
    before: &[Arc<Block>],
    after: &[Arc<Block>],
    path: &[u32],
    byte: usize,
    is_end: bool,
    hint: Option<EditLocation<'_>>,
) -> Option<(Vec<u32>, usize)> {
    let (&head, rest) = path.split_first()?;
    let index = head as usize;
    before.get(index)?;
    let change = changed_slice(before, after, hint.and_then(|hint| hint.first_change(0)), Arc::ptr_eq, |a, b| a == b)?;
    if let Some(existing) = change.unchanged_index(index) {
        let mut updated = path.to_vec();
        updated[0] = u32::try_from(existing).ok()?;
        return Some((updated, byte));
    }

    let previous = &before[change.prior.clone()];
    let current = &after[change.current.clone()];
    let replacement = u32::try_from(change.current.start).ok()?;
    if let ([a], [b]) = (previous, current) {
        let inside = hint.and_then(|hint| hint.within(&[head], &[replacement]));
        match (&**a, &**b) {
            (Block::Text(a), Block::Text(b)) if rest.is_empty() => {
                let byte = map_offset(&a.text, &b.text, byte, is_end, inside.map(|hint| hint.byte))?;
                return Some((vec![replacement], byte));
            }
            (Block::Grid(a), Block::Grid(b)) => {
                let (mut path, byte) = map_table_path(a, b, rest, byte, is_end, inside)?;
                path.insert(0, replacement);
                return Some((path, byte));
            }
            _ => return None,
        }
    }

    if !rest.is_empty() {
        return None;
    }
    match (previous, current) {
        ([original], [a, b]) => {
            let old = &original.as_para()?.text;
            let left = &a.as_para()?.text;
            let right = &b.as_para()?.text;
            if old.strip_prefix(left)? != right {
                return None;
            }
            if byte < left.len() || (byte == left.len() && is_end) {
                Some((vec![replacement], byte))
            } else {
                Some((vec![replacement.checked_add(1)?], byte - left.len()))
            }
        }
        ([a, b], [merged]) => {
            let head = &a.as_para()?.text;
            let tail = &b.as_para()?.text;
            if merged.as_para()?.text.strip_prefix(head)? != tail {
                return None;
            }
            let byte = if index == change.prior.start { byte } else { head.len().checked_add(byte)? };
            Some((vec![replacement], byte))
        }
        _ => None,
    }
}

fn map_table_path(
    before: &Table,
    after: &Table,
    path: &[u32],
    byte: usize,
    is_end: bool,
    hint: Option<EditLocation<'_>>,
) -> Option<(Vec<u32>, usize)> {
    let &[row, cell, ref block_path @ ..] = path else { return None };
    if block_path.is_empty() {
        return None;
    }
    let row_index = row as usize;
    let cell_index = cell as usize;
    let prior = &before.rows.get(row_index)?.cells;
    prior.get(cell_index)?;
    let rows = changed_slice(&before.rows, &after.rows, hint.and_then(|h| h.first_change(0)), |_, _| false, |a, b| a == b)?;
    if let Some(row) = rows.unchanged_index(row_index) {
        let mut updated = path.to_vec();
        updated[0] = u32::try_from(row).ok()?;
        return Some((updated, byte));
    }
    if !rows.single_replacement() {
        return None;
    }
    let new_row = u32::try_from(rows.current.start).ok()?;
    let current = &after.rows[new_row as usize].cells;
    let hint = hint.and_then(|h| h.within(&[row], &[new_row]));
    let cells = changed_slice(prior, current, hint.and_then(|h| h.first_change(0)), same_cell_storage, same_cell_content)?;
    if let Some(cell) = cells.unchanged_index(cell_index) {
        let mut updated = path.to_vec();
        updated[0] = new_row;
        updated[1] = u32::try_from(cell).ok()?;
        return Some((updated, byte));
    }
    if !cells.single_replacement() {
        return None;
    }
    let new_cell = u32::try_from(cells.current.start).ok()?;
    let hint = hint.and_then(|h| h.within(&[cell], &[new_cell]));
    let (nested, byte) = map_block_path(&prior[cell_index].blocks, &current[new_cell as usize].blocks, block_path, byte, is_end, hint)?;
    let mut updated = Vec::with_capacity(2 + nested.len());
    updated.extend([new_row, new_cell]);
    updated.extend(nested);
    Some((updated, byte))
}

fn equal_start(before: &str, after: &str) -> usize {
    let mut byte_count = before.bytes().zip(after.bytes()).take_while(|(a, b)| a == b).count();
    while !before.is_char_boundary(byte_count) || !after.is_char_boundary(byte_count) {
        byte_count -= 1;
    }
    byte_count
}

fn equal_end(before: &str, after: &str) -> usize {
    let mut byte_count = before.bytes().rev().zip(after.bytes().rev()).take_while(|(a, b)| a == b).count();
    while !before.is_char_boundary(before.len() - byte_count) || !after.is_char_boundary(after.len() - byte_count) {
        byte_count -= 1;
    }
    byte_count
}

/// Translate a byte offset across a single contiguous edit. A range end stays
/// before an insertion at that exact offset; a range start follows the insertion.
fn map_offset(before: &str, after: &str, byte: usize, is_end: bool, hint: Option<usize>) -> Option<usize> {
    if !before.is_char_boundary(byte) {
        return None;
    }
    if before == after {
        return Some(byte);
    }

    let first = equal_start(before, after);
    let tail = equal_end(&before[first..], &after[first..]);
    let (start, tail) = if let Some(caret) = hint {
        if caret < first && before.is_char_boundary(caret) && after.is_char_boundary(caret) {
            let earlier_tail = equal_end(&before[caret..], &after[caret..]);
            if earlier_tail > tail { (caret, earlier_tail) } else { (first, tail) }
        } else {
            (first, tail)
        }
    } else {
        let shared = before.len().min(after.len());
        let last = equal_end(before, after);
        if first + last > shared && (shared - last..=before.len() - tail).contains(&byte) {
            return None;
        }
        (first, tail)
    };

    let old_end = before.len() - tail;
    let new_end = after.len() - tail;
    if byte < start || (start < old_end && byte == start) || (start == old_end && byte == start && is_end) {
        Some(byte)
    } else if byte >= old_end {
        new_end.checked_add(byte - old_end)
    } else if is_end {
        Some(start)
    } else {
        Some(new_end)
    }
}
#[cfg(test)]
mod anchor_cache_tests {
    use super::*;
    use document::CharProps;
    use serde_json::json;

    fn editor_with_anchor() -> (Session, u32) {
        let mut editor = Session::new(Document::from_text("Page"));
        let result = editor.run("insert.textBox", &json!({"text": "Note"})).unwrap();
        let part = result["story"].as_u64().and_then(|value| u32::try_from(value).ok()).unwrap();
        (editor, part)
    }

    fn move_anchor(editor: &mut Session, prefix: &str) {
        editor.doc.insert_text(&Pos::body(0, 0), prefix, &CharProps::default()).unwrap();
    }

    #[test]
    fn mutating_command_reads_anchor_again_after_body_edit_before_touch() {
        let (mut editor, part) = editor_with_anchor();
        editor.registry =
            Arc::new(crate::Registry::new(vec![crate::CommandSpec::new("test.changeAnchor", "Move the anchor", "Test", |working, params| {
                let part = params["part"].as_u64().and_then(|value| u32::try_from(value).ok()).unwrap();
                let version = working.rev();
                let first = working.text_box_anchor(part).unwrap();
                move_anchor(working, "Shift ");
                let second = working.text_box_anchor(part).unwrap();
                assert_eq!(working.rev(), version);
                assert_eq!(second.off, first.off + "Shift ".len());
                Ok(json!(second))
            })]));
        let _scope = editor.reuse_text_box_anchors();
        let original = editor.text_box_anchor(part).unwrap();
        let version = editor.rev();
        let result = editor.run("test.changeAnchor", &json!({"part": part})).unwrap();
        let final_anchor = editor.text_box_anchor(part).unwrap();
        assert_ne!(editor.rev(), version);
        assert_eq!(result, json!(final_anchor));
        assert_eq!(final_anchor.off, original.off + 6);
    }

    #[test]
    fn read_passes_can_end_outside_their_creation_order() {
        let (editor, part) = editor_with_anchor();
        let first = editor.reuse_text_box_anchors();
        let second = editor.reuse_text_box_anchors();
        assert!(editor.text_box_anchor(part).is_some());
        drop(first);
        assert!(editor.text_box_anchor(part).is_some());
        drop(second);
        let state = editor.text_box_anchor_reads.lock().unwrap();
        assert_eq!(state.readers, 0);
        assert!(state.last.is_none());
    }

    #[test]
    fn scoped_text_box_anchors_refresh_after_rollback_and_revision_reuse() {
        let (mut editor, part) = editor_with_anchor();
        let state = (editor.rev(), editor.doc.clone());
        let _outer = editor.reuse_text_box_anchors();

        move_anchor(&mut editor, "Temporary change ");
        editor.touch();
        let intermediate = (editor.rev(), editor.text_box_anchor(part).unwrap());
        let nested = editor.reuse_text_box_anchors();
        assert_eq!(editor.text_box_anchor(part).as_ref(), Some(&intermediate.1));

        editor.doc = state.1;
        editor.restore_rev(state.0);
        move_anchor(&mut editor, "New ");
        editor.touch();
        assert_eq!(editor.rev(), intermediate.0);
        let live = editor.doc.text_box_anchor(part).unwrap();
        assert_ne!(live.off, intermediate.1.off);
        assert_eq!(editor.text_box_anchor(part).as_ref(), Some(&live));
        drop(nested);
        assert_eq!(editor.text_box_anchor(part), Some(live));
    }
}
