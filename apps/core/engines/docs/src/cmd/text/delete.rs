//! Deletion units share revision, placeholder and paragraph-boundary handling.
use super::{COLUMN_BREAK, NumRef, OBJ, PAGE_BREAK, Value};
use crate::session::PendingFormatting;
use crate::{
    CmdError, CmdResult, ImeEditOutcome, Selection, Session,
    cmd::{self, SelectionDelete, controls, sel_result},
};
use document::{Block, Paragraph, PartKind, Pos, StoryRef, props::CharProps};

pub(in crate::cmd) fn delete_text_selection_effect(s: &mut Session) -> Result<SelectionDelete, CmdError> {
    let (left, right) = s.sel.ordered();
    let local = left.story == right.story && left.path == right.path;
    let ordinary = local && s.doc.para_at(&left).and_then(|p| p.text.get(left.off..right.off)).is_some_and(|part| !part.contains(OBJ));
    // Defer the story traversal until an actual anchor might disappear.
    let repair =
        !ordinary && !s.doc.settings.track_changes && s.doc.parts.values().any(|part| part.kind == PartKind::TextBox && part.body.next.is_some());
    let boxes = repair.then(|| s.doc.shown_text_boxes());
    let outcome = cmd::replacement::delete_bounds(s, left, &right)?;
    if let Some(original) = boxes {
        cmd::repair_deleted_text_boxes(s, &original)
    }
    Ok(outcome)
}

fn ime(s: &mut Session, content_changed: bool, state_changed: bool, transformed: bool) {
    s.set_ime_edit_outcome(ImeEditOutcome { content_changed, state_changed, transformed, selection_changed: false, classified: true });
}

fn erase_selected(s: &mut Session, notify: bool, advance: Option<(usize, usize)>) -> Result<bool, CmdError> {
    let outcome = delete_text_selection_effect(s)?;
    let changed = outcome.changed();
    if s.doc.settings.track_changes
        && let Some((before, width)) = advance
        && let Some(after) = s.doc.para_at(outcome.position())
    {
        // Existing text can stay in the paragraph as a deletion revision.
        // The author's own uncommitted insertion can disappear immediately.
        let retained = width.saturating_sub(before.saturating_sub(after.len()));
        let mut caret = outcome.into_position();
        caret.off = caret.off.saturating_add(retained);
        s.sel = Selection::caret(caret);
    }
    if notify {
        ime(s, changed, changed, false)
    }
    Ok(changed)
}

fn carry(para: &Paragraph, from: usize, end: usize) -> Option<CharProps> {
    let text = para.text.get(from..end)?;
    if text.is_empty() || text.contains([PAGE_BREAK, COLUMN_BREAK, OBJ]) {
        return None;
    }
    let mut result = para.props_of_char(from).unlinked().without_symbol();
    result.ins = None;
    result.del = None;
    result.fmt_change = None;
    if matches!(result.style.as_deref(), Some("EndnoteReference" | "FootnoteReference")) {
        result.style = None
    }
    Some(result)
}

fn previous_character(s: &mut Session, end: Pos) -> CmdResult {
    let Some(p) = s.doc.para_at(&end) else { return sel_result(s) };
    let left = Pos { off: p.backspace_from(end.off), ..end.clone() };
    let formatting = carry(p, left.off, end.off);
    let undo_pronoun = s.autocap.as_ref().and_then(|history| history.pronoun_before_separator(&left, &end, s.undo_steps_so_far())).filter(|start| {
        p.text
            .get(start.off..end.off)
            .is_some_and(|piece| piece.len() == 2 && piece.starts_with('I') && piece.ends_with([' ', ',', '.', ';', ':', '!', '?']))
    });
    let changed = if let Some(begin) = undo_pronoun {
        let original = p.props_of_char(begin.off);
        if original.link.is_some() {
            s.set_pending_props(original.clone());
        } else {
            s.clear_pending_formatting();
        }
        s.sel = Selection::new(begin.clone(), end.clone());
        let inserted = cmd::type_text_effect(s, "i");
        s.clear_pending_formatting();
        let effect = inserted?;
        if let Some(history) = &mut s.autocap {
            history.note_backspace(&begin, &end)
        }
        let (content_changed, state_changed) = effect.receipt();
        ime(s, content_changed, state_changed, true);
        content_changed
    } else {
        if let Some(history) = &mut s.autocap {
            history.note_backspace(&left, &end)
        }
        s.sel = Selection::new(left.clone(), end);
        erase_selected(s, true, None)?
    };
    if changed && s.sel.is_collapsed() && s.sel.drag.end == left {
        s.carry_formatting(formatting, left);
    }
    sel_result(s)
}

fn join(s: &mut Session, left: Pos, right: Pos, forward: bool) -> Result<(), CmdError> {
    if s.doc.settings.track_changes {
        let size = || s.doc.container(left.story, &left.path).map(|blocks| blocks.len());
        let before = forward.then(size);
        s.sel = Selection::new(left.clone(), right.clone());
        cmd::delete_selection(s)?;
        if before.is_some_and(|n| n == s.doc.container(left.story, &left.path).map(|blocks| blocks.len()))
            && s.doc.para_at(&left).is_some_and(|p| p.mark.del.is_some())
        {
            s.sel = Selection::caret(right)
        }
    } else {
        if !forward {
            for span in s.doc.control_ranges(right.story) {
                if span.start.path == right.path && span.start.off == right.off {
                    controls::check_edit(s, &span.content_start(), &span.end)?;
                }
            }
            controls::check_delete(s, &left, &right)?;
        }
        s.sel = Selection::caret(s.doc.delete_range(&left, &right)?)
    }
    Ok(())
}

fn back(s: &mut Session) -> CmdResult {
    s.goal_x = None;
    let saved = s.replace_pending_formatting(PendingFormatting::None);
    if !s.sel.is_collapsed() {
        erase_selected(s, true, None)?;
        return sel_result(s);
    }
    let mut point = s.sel.drag.end.clone();
    let Some(para) = s.doc.para_at(&point) else { return sel_result(s) };
    let prefix = para.text.get(..point.off).unwrap_or("");
    if !prefix.is_empty()
        && prefix.chars().all(|c| c == OBJ)
        && !para.objects_with_offsets().take_while(|(off, _)| *off < point.off).any(|(_, obj)| !obj.is_marker() && !obj.is_floating())
    {
        point.off = 0;
    }
    if point.off != 0 {
        return previous_character(s, point);
    }
    let props = &para.props;
    let listed = props.style.as_deref() == Some("ListParagraph");
    let positive = |n: Option<f32>| n.is_some_and(|x| x > 0.);
    let index = point.path.last();
    if let Some(number) = props.numbering.filter(|item| item.num() != 0) {
        let indent = s.doc.numbering.level(number.num(), number.level()).map(|level| level.indent);
        let p = s.doc.para_mut(point.story, &point.path)?;
        let style = &mut p.props;
        if listed {
            if style.indent_left.is_none() && style.indent_left_chars.unwrap_or_default() == 0. {
                style.indent_left = indent
            }
            if style.indent_first.is_none() && style.indent_first_chars.unwrap_or_default() == 0. {
                style.indent_first = Some(0.)
            }
        }
        style.numbering = Some(NumRef::new(0, 0));
        p.touch();
    } else if listed {
        cmd::leave_list(s.doc.para_mut(point.story, &point.path)?);
    } else if positive(props.indent_first) || positive(props.indent_first_chars) {
        let p = s.doc.para_mut(point.story, &point.path)?;
        p.props.cancel_char_indents(false, false, true);
        p.props.indent_first = Some(0.);
        p.touch();
    } else if super::enter_tab::tab_indent_on(s) && (positive(props.indent_left) || positive(props.indent_left_chars)) {
        return cmd::para::outdent(s, &Value::Null);
    } else if let Some(i) = index.checked_sub(1) {
        let path = point.path.with_last(i);
        let story = point.story;
        match s.doc.block(story, &path) {
            Some(Block::Text(prev)) => join(s, Pos::new(story, path, prev.len()), point, false)?,
            Some(Block::Grid(_)) => {
                // A nested table can share its outer index with adjacent cells.
                if let Some(path) = s.doc.prev_para(story, &point.path).filter(|last| last.0.starts_with(&path.0)) {
                    let off = s.doc.para(story, &path).map_or(0, Paragraph::len);
                    if para.is_empty() && s.doc.container(story, &point.path).is_some_and(|blocks| blocks.len() > index + 1) {
                        s.doc.remove_block(story, &point.path)?;
                    }
                    s.sel = Selection::caret(Pos::new(story, path, off));
                }
            }
            None => {}
        }
    } else {
        s.replace_pending_formatting(saved);
    }
    sel_result(s)
}

pub(super) fn backspace(s: &mut Session, _: &Value) -> CmdResult {
    let result = back(s)?;
    controls::restore_placeholder(s)?;
    let at = &s.sel.drag.end;
    if let Some(span) = s.doc.control_at(at)
        && span.control.showing_placeholder
    {
        s.replace_pending_formatting(PendingFormatting::None);
    }
    Ok(result)
}

fn erase_forward(s: &mut Session, word: bool) -> CmdResult {
    if !word {
        s.goal_x = None;
        s.clear_pending_formatting();
    }
    let start = s.sel.drag.end.clone();
    if !s.sel.is_collapsed() {
        erase_selected(s, true, None)?;
    } else if let Some(p) = s.doc.para_at(&start) {
        let len = p.len();
        let story = start.story;
        if start.off < len {
            let off = if word { p.word_end(start.off) } else { p.next_boundary(start.off) };
            let bytes = off.saturating_sub(start.off);
            let focus = Pos { off, ..start.clone() };
            s.sel = Selection::new(start, focus);
            erase_selected(s, !word, Some((len, bytes)))?;
        } else if let Some(index) = start.path.last().checked_add(1) {
            let next = start.path.with_last(index);
            match s.doc.block(story, &next) {
                Some(Block::Text(_)) => join(s, start, Pos::new(story, next, 0), true)?,
                Some(Block::Grid(_)) if p.is_empty() && index > 1 => {
                    s.doc.remove_block(story, &start.path)?;
                    let mut path = start.paragraph.path;
                    path.0.extend([0, 0, 0]);
                    s.sel = Selection::caret(Pos::new(story, path, 0));
                }
                None if story == StoryRef::Body && start.path.0.len() == 1 && !s.doc.settings.track_changes => {
                    s.doc.remove_section_break(start.path.last());
                }
                _ => {}
            }
        }
    }
    let reply = sel_result(s)?;
    controls::restore_placeholder(s)?;
    Ok(reply)
}
pub(super) fn delete(s: &mut Session, _: &Value) -> CmdResult {
    erase_forward(s, false)
}
pub(super) fn delete_word_fwd(s: &mut Session, v: &Value) -> CmdResult {
    if !s.sel.is_collapsed() {
        return delete(s, v);
    }
    let pos = &s.sel.drag.end;
    let Some(p) = s.doc.para_at(pos) else { return sel_result(s) };
    erase_forward(s, pos.off < p.len())
}

fn erase_left(s: &mut Session, v: &Value, sentence: bool) -> CmdResult {
    if !s.sel.is_collapsed() {
        return backspace(s, v);
    }
    let mut end = s.sel.drag.end.clone();
    let Some(para) = s.doc.para_at(&end) else { return sel_result(s) };
    let off = if sentence {
        end.off = para.clamp(end.off);
        let Some((last, _)) = para.text[..end.off].char_indices().next_back() else { return sel_result(s) };
        para.sentence_at(last).0
    } else {
        if end.off == 0 {
            return backspace(s, v);
        }
        let off = para.word_start(end.off);
        s.replace_pending_formatting(PendingFormatting::None);
        off
    };
    s.sel = Selection::new(Pos { off, ..end.clone() }, end);
    erase_selected(s, false, None)?;
    controls::restore_placeholder(s)?;
    sel_result(s)
}
pub(super) fn delete_sentence_back(s: &mut Session, v: &Value) -> CmdResult {
    erase_left(s, v, true)
}
pub(super) fn delete_word_back(s: &mut Session, v: &Value) -> CmdResult {
    erase_left(s, v, false)
}
