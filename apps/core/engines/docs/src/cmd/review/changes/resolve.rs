//! Apply decisions to original byte ranges and repair selections after joins.
use super::{ReviewTarget, Scope, fmt_revisions, history, nav_change, next_or_current};
use crate::{CmdError, CmdResult, Selection, Session, cmd, p};
use serde_json::Value;
use document::{
    Block, CharProps, DocError, Document, InlineObject, Paragraph, Path, Pos, StoryRef, Table,
    para::{OBJ, Run},
};
use std::{collections::BTreeSet, ops::Range, sync::Arc};

#[derive(Clone, Copy)]
struct Decision<'a> {
    accept: bool,
    // In a partial selection, keep text carrying both kinds of revision
    // unless the deletion belongs to a move with both endpoints selected.
    selected_moves: Option<&'a BTreeSet<u32>>,
}

impl Decision<'_> {
    fn discards(self, props: &CharProps) -> bool {
        if self.accept {
            props.del.is_some_and(|id| props.ins.is_none() || self.selected_moves.is_none_or(|moves| moves.contains(&id)))
        } else {
            props.ins.is_some()
        }
    }

    fn finish(self, formatting: &mut CharProps) {
        formatting.ins = None;
        formatting.del = None;
        fmt_revisions::resolve_char(formatting, self.accept);
    }
}

fn tracked(props: &CharProps) -> bool {
    props.ins.is_some() || props.del.is_some() || props.fmt_change.is_some()
}

fn tracked_paragraph(para: &Paragraph) -> bool {
    para.props.fmt_change.is_some() || para.props.num_change.is_some()
}

fn tracked_section(para: &Paragraph) -> bool {
    para.section.as_ref().is_some_and(|section| section.fmt_change.is_some())
}

fn clear_mark(para: &mut Paragraph, decision: Decision<'_>) {
    let changed = tracked(&para.mark) || tracked_section(para);
    if !changed {
        return;
    }
    decision.finish(&mut para.mark);
    if let Some(section) = &mut para.section {
        fmt_revisions::resolve_section(section, decision.accept);
    }
    para.touch();
}

fn style_reset(para: &mut Paragraph, decision: Decision<'_>) {
    if tracked_paragraph(para) {
        fmt_revisions::resolve_para(&mut para.props, decision.accept);
        para.touch();
    }
}

/// Validate the source offsets before copying a shared paragraph or
/// applying its formatting and text changes.
struct TextResolution {
    removed: Vec<Range<usize>>,
    selected: Range<usize>,
}

impl TextResolution {
    fn plan(para: &Paragraph, selected: Range<usize>, decision: Decision<'_>) -> Result<Option<Self>, CmdError> {
        if selected.is_empty() {
            return Ok(None);
        }
        let mut result = None::<Self>;
        for (range, props) in para.run_ranges() {
            if range.start >= selected.end {
                break;
            }
            let begin = range.start.max(selected.start);
            let end = range.end.min(selected.end);
            if begin >= end || !tracked(props) {
                continue;
            }
            for offset in [begin, end] {
                if !para.text.is_char_boundary(offset) {
                    return Err(DocError::BadOffset(offset).into());
                }
            }
            let operation = result.get_or_insert_with(|| Self { selected: selected.clone(), removed: Vec::new() });
            if decision.discards(props) {
                if let Some(last) = operation.removed.last_mut().filter(|span| span.end == begin) {
                    last.end = end;
                } else {
                    operation.removed.push(begin..end);
                }
            }
        }
        Ok(result)
    }
}

fn apply_text(para: &mut Paragraph, resolution: TextResolution, decision: Decision<'_>) {
    let TextResolution { removed, selected: selection } = resolution;
    // The model preserves the first run's formatting when every byte is
    // removed. The prior mark still owns its own revision and section.
    if removed.first().is_some_and(|bytes| bytes.start == 0 && bytes.end == para.len()) {
        let mut inherited = para.props_of_char(0).clone();
        inherited.ins = para.mark.ins;
        inherited.del = para.mark.del;
        inherited.fmt_change = para.mark.fmt_change.take();
        para.mark = inherited;
    }

    let mut next = 0usize;
    if selection.start == 0 && selection.end >= para.len() {
        // Full paragraphs keep the run allocation. Normalization compacts
        // zero-length and identical entries once, after the text pass.
        for run in &mut para.runs {
            if run.len == 0 || !tracked(&run.props) {
                continue;
            }
            if decision.discards(&run.props) {
                run.len = 0;
            } else {
                decision.finish(&mut run.props);
            }
        }
    } else {
        let mut stitched = Vec::with_capacity(para.runs.len().saturating_add(2));
        for mut run in para.runs.drain(..) {
            let start = next;
            next = next.saturating_add(run.len);
            let left = start.max(selection.start);
            let right = next.min(selection.end);
            if left >= right || !tracked(&run.props) {
                stitched.push(run);
                continue;
            }
            if left > start {
                stitched.push(Run::new(left - start, run.props.clone()));
            }
            let suffix = next - right;
            if decision.discards(&run.props) {
                if suffix != 0 {
                    run.len = suffix;
                    stitched.push(run);
                }
            } else if suffix == 0 {
                run.len = right - left;
                decision.finish(&mut run.props);
                stitched.push(run);
            } else {
                let mut format = run.props.clone();
                decision.finish(&mut format);
                stitched.extend([Run::new(right - left, format), Run::new(suffix, run.props)]);
            }
        }
        para.runs = stitched;
    }
    if !removed.is_empty() {
        // Walk placeholders before changing text so the object order still
        // corresponds to the original offsets.
        let mut spans = removed.iter().peekable();
        let mut markers = para.text.match_indices(OBJ);
        para.objects.retain(|_| {
            let Some((offset, _)) = markers.next() else { return true };
            while spans.peek().is_some_and(|bytes| bytes.end <= offset) {
                spans.next();
            }
            spans.peek().is_none_or(|bytes| bytes.start > offset)
        });
        if let [range] = removed.as_slice() {
            para.text.replace_range(range.clone(), "");
        } else {
            let mut offset = 0;
            let mut spans = removed.iter().peekable();
            para.text.retain(|character| {
                let begin = offset;
                offset += character.len_utf8();
                while spans.peek().is_some_and(|range| range.end <= begin) {
                    spans.next();
                }
                spans.peek().is_none_or(|range| range.start > begin)
            });
        }
    }
    para.normalize();
    para.touch();
}

enum ParagraphEnd {
    Exclude,
    Include,
}

struct ParagraphEdit {
    bytes: Range<usize>,
    own_format: bool,
    end: ParagraphEnd,
}

/// Return the prefix length if the following paragraph changes address.
fn edit_paragraph(
    editor: &mut Session,
    story: StoryRef,
    path: &Path,
    edit: ParagraphEdit,
    decision: Decision<'_>,
) -> Result<Option<usize>, CmdError> {
    let Some(prior) = editor.doc.para(story, path) else { return Ok(None) };
    let on_mark = !matches!(edit.end, ParagraphEnd::Exclude);
    let text = TextResolution::plan(prior, edit.bytes, decision)?;
    let pending = text.is_some() || edit.own_format && tracked_paragraph(prior) || on_mark && (tracked(&prior.mark) || tracked_section(prior));
    if !pending {
        return Ok(None);
    }
    let para = editor.doc.para_mut(story, path)?;
    if edit.own_format {
        style_reset(para, decision);
    }
    if let Some(operation) = text {
        apply_text(para, operation, decision);
    }
    if !on_mark {
        return Ok(None);
    }
    let drop_mark = decision.discards(&para.mark);
    let mut mark_changed = false;
    if tracked_section(para) {
        if let Some(section) = &mut para.section {
            fmt_revisions::resolve_section(section, decision.accept);
        }
        mark_changed = true;
    }
    if para.mark.fmt_change.is_some() {
        fmt_revisions::resolve_char(&mut para.mark, decision.accept);
        mark_changed = true;
    }
    let prefix = para.len();
    if mark_changed {
        para.touch();
    }
    if drop_mark {
        let erase_empty_section =
            prefix == 0 && story == StoryRef::Body && path.0.len() == 1 && para.section.is_some() && cmd::has_next_para(editor, story, path);
        if erase_empty_section {
            editor.doc.remove_section_break(path.last());
        }
        if cmd::remove_empty_para(editor, story, path)? {
            return Ok(Some(0));
        }
        if cmd::join_next_para(editor, story, path)? {
            return Ok(Some(prefix));
        }
    }
    clear_mark(editor.doc.para_mut(story, path)?, decision);
    Ok(None)
}

fn erase_terminal(editor: &mut Session, story: StoryRef, path: &Path) -> Result<bool, CmdError> {
    let has_other_paragraph =
        editor.doc.container(story, path).is_some_and(|blocks| blocks.iter().filter(|block| block.as_para().is_some()).take(2).count() == 2);
    let empty = editor.doc.para(story, path).is_some_and(|para| para.is_empty() && para.section.is_none());
    if has_other_paragraph && empty {
        editor.doc.remove_block(story, path)?;
        return Ok(true);
    }
    Ok(false)
}

fn offset_after(doc: &Document, point: &Pos, decision: Decision<'_>) -> usize {
    let Some(para) = doc.para_at(point) else { return point.off };
    para.run_ranges()
        .take_while(|(span, _)| span.start < point.off)
        .filter(|(_, props)| decision.discards(props))
        .fold(point.off, |byte, (span, _)| byte.saturating_sub(span.end.min(point.off) - span.start))
}

fn adjust_endpoints(editor: &mut Session, story: StoryRef, edited: &Path, prefix: usize, offsets: &mut [usize; 2]) {
    let parent = edited.parent();
    for (cursor, off) in [&mut editor.sel.drag.start, &mut editor.sel.drag.end].into_iter().zip(offsets) {
        if cursor.story != story || !cursor.path.0.starts_with(parent) {
            continue;
        }
        let Some(&sibling) = cursor.path.0.get(parent.len()) else { continue };
        if sibling as usize > edited.last() {
            let mut path = cursor.path.clone();
            path.0[parent.len()] -= 1;
            if editor.doc.para(story, &path).is_none() {
                continue;
            }
            if &path == edited {
                *off = off.saturating_add(prefix);
            }
            cursor.path = path;
        } else if &cursor.path == edited {
            *off = (*off).min(prefix);
        } else {
            continue;
        }
        cursor.off = *off;
    }
}

fn resolve_styles(doc: &mut Document, decision: Decision<'_>) {
    if doc.styles.styles.iter().any(|style| style.chr_change.is_some() || style.para_change.is_some()) {
        for style in &mut Arc::make_mut(&mut doc.styles).styles {
            fmt_revisions::resolve_style(style, decision.accept);
        }
    }
}

pub(in crate::cmd::review) fn resolve_all_then(editor: &mut Session, args: &Value, accept: bool) -> CmdResult {
    let decision = Decision { accept, selected_moves: None };
    let mut offsets = [&editor.sel.drag.start, &editor.sel.drag.end].map(|cursor| offset_after(&editor.doc, cursor, decision));
    [editor.sel.drag.start.off, editor.sel.drag.end.off] = offsets;
    let other_stories: Vec<_> = editor.doc.parts.keys().copied().map(StoryRef::part).collect();
    for story in std::iter::once(StoryRef::Body).chain(other_stories) {
        let mut pending = Vec::new();
        editor.doc.visit_paragraphs(story, |route, para| {
            if tracked(&para.mark) || tracked_section(para) || tracked_paragraph(para) || para.runs.iter().any(|run| tracked(&run.props)) {
                pending.push(Path(route.to_vec()));
            }
        });
        for path in pending.into_iter().rev() {
            let len = editor.doc.para(story, &path).map_or(0, Paragraph::len);
            let trailing = editor.doc.para(story, &path).is_some_and(|para| decision.discards(&para.mark))
                && editor.doc.block(story, &path.with_last(path.last().saturating_add(1))).is_none();
            let end = ParagraphEnd::Include;
            let edit = ParagraphEdit { bytes: 0..len, own_format: true, end };
            if let Some(prefix) = edit_paragraph(editor, story, &path, edit, decision)? {
                adjust_endpoints(editor, story, &path, prefix, &mut offsets);
            } else if trailing && erase_terminal(editor, story, &path)? {
                for (cursor, offset) in [&mut editor.sel.drag.start, &mut editor.sel.drag.end].into_iter().zip(&mut offsets) {
                    if cursor.story == story && cursor.path == path {
                        cursor.off = usize::MAX;
                        *cursor = editor.doc.clamp(cursor);
                        *offset = cursor.off;
                    }
                }
            }
        }
    }
    let doc = &mut editor.doc;
    for blocks in std::iter::once(doc.body.as_mut_slice()).chain(doc.parts.values_mut().map(|part| part.blocks.as_mut_slice())) {
        fmt_revisions::resolve_containers(blocks, accept, 0);
    }
    fmt_revisions::resolve_section(&mut doc.last_section, accept);
    resolve_styles(doc, decision);
    for separators in [&mut doc.footnote_separators, &mut doc.endnote_separators] {
        for blocks in [&mut separators.separator, &mut separators.continuation_separator, &mut separators.continuation_notice].into_iter().flatten() {
            for block in blocks.iter_mut() {
                let Some(para) = block.as_para() else { continue };
                if !(tracked_paragraph(para) || tracked(&para.mark) || tracked_section(para) || para.runs.iter().any(|run| tracked(&run.props))) {
                    continue;
                }
                if let Block::Text(para) = Arc::make_mut(block) {
                    style_reset(para, decision);
                    if let Some(operation) = TextResolution::plan(para, 0..para.len(), decision)? {
                        apply_text(para, operation, decision);
                    }
                    clear_mark(para, decision);
                }
            }
            fmt_revisions::resolve_containers(blocks, accept, 0);
        }
    }
    history::compact(doc);
    if p::bool(args, "stopTracking").unwrap_or(false) {
        doc.settings.track_changes = false;
    }
    editor.clamp_selection();
    super::sel_result(editor)
}

fn resolve_cell(editor: &mut Session, story: StoryRef, path: &Path, accept: bool, scope: Option<Scope>) -> Result<bool, CmdError> {
    let Some((key, r, c)) = path.cell() else { return Ok(false) };
    let Some(table) = editor.doc.table(story, &key) else { return Ok(false) };
    let Some(row) = table.rows.get(r) else { return Ok(false) };
    let Some(cell) = row.cells.get(c) else { return Ok(false) };
    let matches = |layer| scope.is_none_or(|selected| layer == selected);
    let table_changed = matches(Scope::Table) && table.props.fmt_change.is_some();
    let row_changed = matches(Scope::Row) && row.props.fmt_change.is_some();
    let cell_changed = matches(Scope::Cell) && cell.props.fmt_change.is_some();
    let merge_changed = matches(Scope::Merge) && cell.props.merge_change.is_some();
    if !(table_changed || row_changed || cell_changed || merge_changed) {
        return Ok(false);
    }
    let table: &mut Table = editor.doc.table_mut(story, &key)?;
    if table_changed {
        fmt_revisions::resolve_table(table, accept);
    }
    let row = &mut table.rows[r];
    if row_changed {
        fmt_revisions::resolve_row(row, accept);
    }
    let cell = &mut row.cells[c];
    if cell_changed {
        let keep_merge = cell.props.merge_change;
        fmt_revisions::resolve_cell(cell, accept);
        if !merge_changed {
            cell.props.merge_change = keep_merge;
        }
    }
    if merge_changed {
        cell.props.merge_change = None;
    }
    Ok(true)
}

fn resolve_target(editor: &mut Session, target: ReviewTarget, accept: bool) -> Result<bool, CmdError> {
    if let Some(key) = target.style_key {
        let changed = |style: &document::styles::Style| {
            style.id == key
                && [style.para_change.as_ref().map(|r| r.edit.revision), style.chr_change.as_ref().map(|r| r.edit.revision)]
                    .contains(&Some(target.revision))
        };
        if !editor.doc.styles.styles.iter().any(changed) {
            return Ok(false);
        }
        for style in &mut Arc::make_mut(&mut editor.doc.styles).styles {
            if changed(style) {
                fmt_revisions::resolve_style_rev(style, target.revision, accept);
            }
        }
        return Ok(true);
    }
    if target.scope == Some(Scope::FinalSection) {
        let section = &mut editor.doc.last_section;
        if section.fmt_change.as_ref().is_some_and(|change| change.edit.revision == target.revision) {
            fmt_revisions::resolve_section(section, accept);
            return Ok(true);
        }
        return Ok(false);
    }
    let pos = target.selection.drag.start;
    resolve_cell(editor, pos.story, &pos.path, accept, target.scope)
}

fn revision_span(para: &Paragraph, byte: usize) -> Option<Range<usize>> {
    type Marks = (Option<u32>, Option<u32>);
    struct Before {
        marks: Marks,
        start: usize,
        comment: bool,
    }
    let mut earlier: Option<Before> = None;
    let mut prior: Option<Before> = None;
    let mut open: Option<(Marks, Range<usize>)> = None;
    let mut bridged = false;
    let mut objects = para.objects_with_offsets().peekable();
    for (bytes, props) in para.run_ranges() {
        let marks = (props.ins, props.del);
        while objects.peek().is_some_and(|(offset, _)| *offset < bytes.start) {
            objects.next();
        }
        let comment = objects.peek().is_some_and(|(offset, object)| {
            *offset == bytes.start && matches!(object, InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. })
        });
        if let Some((selected, span)) = &mut open {
            if marks == *selected {
                span.end = bytes.end;
                bridged = false;
            } else if comment && !bridged {
                bridged = true;
            } else {
                break;
            }
            continue;
        }
        if bytes.start > byte {
            break;
        }
        let left = prior
            .as_ref()
            .filter(|before| before.marks == marks)
            .or_else(|| prior.as_ref().filter(|before| before.comment).and(earlier.as_ref().filter(|before| before.marks == marks)))
            .map_or(bytes.start, |before| before.start);
        if (bytes.start..=bytes.end).contains(&byte) && tracked(props) {
            if marks == (None, None) {
                return Some(bytes);
            }
            open = Some((marks, left..bytes.end));
        }
        earlier = prior.replace(Before { marks, start: left, comment });
    }
    open.map(|(_, span)| span)
}

pub(crate) fn inline_change_at(session: &Session, at: &Pos) -> bool {
    session.doc.para_at(at).is_some_and(|para| {
        revision_span(para, at.off).is_some()
            || (at.off == para.len() && (tracked(&para.mark) || tracked_section(para)))
            || tracked_paragraph(para)
    })
}
pub(in crate::cmd::review) fn resolve_sel_then(editor: &mut Session, args: &Value, accept: bool) -> CmdResult {
    let advance = p::bool(args, "next").unwrap_or(false);
    if let Some(target) = editor.review_target.take().filter(|target| target.active(editor))
        && resolve_target(editor, target, accept)?
    {
        return next_or_current(editor, advance);
    }
    let (mut left, mut right) = editor.sel.ordered();
    let ranged = left != right;
    let entire_body = ranged && left == editor.doc.start_of(StoryRef::Body) && right == editor.doc.end_of(StoryRef::Body);
    let (mut mark, mut format) = (false, false);
    if !ranged {
        if let Some(para) = editor.doc.para_at(&left) {
            if let Some(span) = revision_span(para, left.off) {
                (left.off, right.off) = (span.start, span.end);
            } else {
                mark = left.off == para.len() && (tracked(&para.mark) || tracked_section(para));
                format = !mark && tracked_paragraph(para);
            }
        }
        if left == right && !mark && !format {
            if resolve_cell(editor, left.story, &left.path, accept, None)? {
                return next_or_current(editor, advance);
            }
            return nav_change(editor, 1);
        }
    }
    let (linked, paired) = cmd::moves::selected_moves(editor, &left, &right, mark.then_some(&left.path));
    let decision = Decision { accept, selected_moves: Some(&paired) };
    let story = left.story;
    for path in editor.doc.paths_between(&left, &right).into_iter().rev() {
        let first = if path == left.path { left.off } else { 0 };
        let last = if path == right.path { right.off } else { editor.doc.para(story, &path).map_or(0, Paragraph::len) };
        let end = if path != right.path || mark { ParagraphEnd::Include } else { ParagraphEnd::Exclude };
        let edit = ParagraphEdit { bytes: first..last, own_format: format || ranged && (path != right.path || last > first), end };
        edit_paragraph(editor, story, &path, edit, decision)?;
        if ranged {
            resolve_cell(editor, story, &path, accept, None)?;
        }
    }
    cmd::moves::resolve(editor, &linked, accept)?;
    if entire_body {
        resolve_styles(&mut editor.doc, decision);
    }
    editor.sel = Selection::caret(left);
    editor.clamp_selection();
    next_or_current(editor, advance)
}
