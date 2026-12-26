//! Paragraph entry, table traversal and indentation.
use super::{
    CmdError, CmdResult, NumRef, Pos, Selection, Session, Value, autoformat as auto, delete_selection, sel_result, split_para, type_text, unicode,
};
use crate::cmd::{controls, para, tools};
use skaf_docs_model::{Document, Path};

pub const MAX_TYPED_PARAGRAPHS: usize = 10_000;

fn sample(s: &Session) -> Option<String> {
    let caret = &s.sel.drag.end;
    let p = s.doc.para_at(caret)?;
    if !s.sel.is_collapsed() || caret.off != p.len() {
        return None;
    }
    let (function, arguments) = p.text.strip_suffix(')')?.split_once('(')?;
    if arguments.contains(['(', ')']) {
        return None;
    }
    let sentences = match function {
        "=rand" => [
            "A blank page is a good place to sketch a route.",
            "Draw a line from the old station to the river.",
            "Leave a little space below the bridge for a note about the tide.",
        ],
        "=lorem" => [
            "Lorem ipsum dolor sit amet, consectetur adipiscing elit.",
            "Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.",
            "Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.",
        ],
        _ => return None,
    };
    fn amount(token: &str) -> Option<usize> {
        token.trim().parse().ok().filter(|n| (1..=200).contains(n))
    }
    let (rows, columns) = arguments.split_once(',').unwrap_or((arguments, "3"));
    let (paragraphs, count) = amount(rows).zip(amount(columns)).unwrap_or((5, 3));
    let mut unit = String::new();
    for i in 0..count {
        if i > 0 {
            unit.push(' ')
        }
        unit.push_str(sentences[i % sentences.len()]);
    }
    unit.push('\r');
    Some(unit.repeat(paragraphs))
}

pub(super) fn line_break(s: &mut Session, _: &Value) -> CmdResult {
    if controls::refuses_paragraph(s) { sel_result(s) } else { unicode::insert_break(s, '\n') }
}
pub(super) fn new_paragraph(s: &mut Session, _: &Value) -> CmdResult {
    if !controls::refuses_paragraph(s) && crate::cmd::objects::object_selection(s).is_none() {
        enter(s, true)?;
    }
    sel_result(s)
}

// A final delimiter creates an empty paragraph. Recognize CRLF without copying
// the input or combining otherwise consecutive paragraph marks.
fn paragraphs(text: &str) -> impl Iterator<Item = &str> {
    let mut pending = Some(text);
    std::iter::from_fn(move || {
        let value = pending.take()?;
        if let Some(i) = value.find(['\r', '\n', '\u{2029}']) {
            let (line, rest) = value.split_at(i);
            pending = Some(if let Some(after) = rest.strip_prefix("\r\n") { after } else { &rest[rest.chars().next()?.len_utf8()..] });
            Some(line)
        } else {
            Some(value)
        }
    })
}

pub(super) fn insert_paragraphs(s: &mut Session, text: &str) -> CmdResult {
    let count = paragraphs(text).count();
    if count > MAX_TYPED_PARAGRAPHS {
        return Err(CmdError::Params(format!("text.insert: `text` has {count} lines; type at most {MAX_TYPED_PARAGRAPHS} paragraphs per call")));
    }
    let overwrite = auto::typing_options(s, text);
    for (i, content) in paragraphs(text).enumerate() {
        if i != 0 {
            if controls::refuses_paragraph(s) {
                return Err(CmdError::Disabled("Enter the text without paragraph breaks in this content control.".into()));
            }
            enter(s, false)?;
        }
        if !content.is_empty() {
            auto::type_with_overtype_caret(s, content, overwrite)?;
        }
    }
    sel_result(s)
}

struct Snapshot(Document, Selection);
impl Snapshot {
    fn capture(s: &Session) -> Self {
        Self(s.doc.clone(), s.sel.clone())
    }
    fn swap(&mut self, s: &mut Session) {
        std::mem::swap(&mut self.0, &mut s.doc);
        std::mem::swap(&mut self.1, &mut s.sel);
    }
    // Ctrl+Z first removes automatic formatting, leaving the typed Enter.
    // Run the ordinary split on a separate version and restore even on error.
    fn with_break(mut self, s: &mut Session, at: &Pos) -> Result<Self, CmdError> {
        self.swap(s);
        let split = split_para(s, at);
        self.swap(s);
        self.1 = Selection::caret(split?);
        Ok(self)
    }
    fn record(self, s: &mut Session) {
        s.push_undo("AutoFormat", self.0, self.1)
    }
}

fn enter(s: &mut Session, interactive: bool) -> Result<(), CmdError> {
    controls::prepare_edit(s)?;
    if let Some(content) = sample(s) {
        let mut anchor = s.sel.drag.end.clone();
        anchor.off = 0;
        s.sel.drag.start = anchor;
        return type_text(s, &content);
    }
    let at = delete_selection(s)?;
    if let Some(rule) = auto::EnterAutoFormat::recognize(s, &at) {
        let original = interactive.then(|| Snapshot::capture(s).with_break(s, &at)).transpose()?;
        rule.apply(s, &at)?;
        s.goal_x = None;
        if let Some(undo) = original {
            undo.record(s)
        }
        return Ok(());
    }
    let correcting = at.off != 0 && s.sel.is_collapsed();
    let emphasis = correcting && tools::has_emphasis(s, true);
    let original = (correcting && (interactive || emphasis)).then(|| Snapshot::capture(s));
    if correcting {
        tools::autocorrect_word(s, true)?;
    }
    let undo = original
        .filter(|before| emphasis || before.0.para_at(&before.1.drag.end) != s.doc.para_at(&before.1.drag.end))
        .map(|before| before.with_break(s, &at))
        .transpose()?;
    let from = if correcting { s.sel.drag.end.clone() } else { at };
    let next = split_para(s, &from)?;
    if emphasis && let Some(before) = &undo {
        let mut style = before.0.para_at(&before.1.drag.end).map(|p| p.mark.clone()).unwrap_or_default();
        let paragraph = s.doc.para_mut(next.story, &next.path)?;
        style.ins = paragraph.mark.ins;
        style.del = paragraph.mark.del;
        style.fmt_change = paragraph.mark.fmt_change.take();
        paragraph.mark = style;
        paragraph.touch();
    }
    s.sel = Selection::caret(next);
    s.goal_x = None;
    if let Some(snapshot) = undo {
        snapshot.record(s);
        if !emphasis {
            let level = s.undo_steps_so_far();
            if let Some(word) = s.autocap.as_mut() {
                word.commit_depth(level)
            }
        }
    }
    if correcting {
        tools::AutoCap::clear_uncommitted(&mut s.autocap)
    }
    Ok(())
}

fn move_cell(s: &mut Session, table: Path, row: usize, col: usize, reverse: bool) -> CmdResult {
    let story = s.sel.drag.end.story;
    let Some(grid) = s.doc.table(story, &table) else { return unicode::ins_char(s, '\t') };
    let (r, c) = match (reverse, col) {
        (true, 0) if row == 0 => return sel_result(s),
        (true, 0) => (row - 1, grid.rows.get(row - 1).map_or(0, |prior| prior.cells.len().saturating_sub(1))),
        (true, _) => (row, col - 1),
        _ if grid.rows.get(row).is_some_and(|line| col + 1 < line.cells.len()) => (row, col + 1),
        _ => (row + 1, 0),
    };
    if r >= grid.rows.len() {
        let grid = s.doc.table_mut(story, &table)?;
        grid.insert_row(r, row);
        if r >= grid.rows.len() {
            return sel_result(s);
        }
    }
    let mut path = table.clone();
    path.0.extend([r as u32, c as u32, 0]);
    let anchor = Pos::new(story, path, 0);
    s.sel = if reverse {
        Selection::caret(anchor)
    } else {
        let focus = s.doc.last_in_cell(story, &table, r, c).unwrap_or_else(|| anchor.clone());
        Selection::new(anchor, focus)
    };
    sel_result(s)
}

pub(super) fn tab_indent_on(s: &Session) -> bool {
    let enabled = &s.prefs.autocorrect;
    enabled.tab_indent && enabled.enabled && (!s.doc.settings.protect_formatting || !crate::cmd::protect::enforced(&s.doc))
}

fn adjust_level(s: &mut Session, at: &Pos, mut number: NumRef, back: bool) -> CmdResult {
    let p = s.doc.para_mut(at.story, &at.path)?;
    let old = number.level();
    number.set_level(if back { old.saturating_sub(1) } else { old.saturating_add(1).min(8) });
    p.props.numbering = Some(number);
    if old != number.level() {
        para::drop_direct_indents(&mut p.props)
    }
    p.touch();
    sel_result(s)
}

fn handle_tab(s: &mut Session, back: bool) -> CmdResult {
    let pos = s.sel.drag.end.clone();
    if let Some((table, row, col)) = pos.path.cell() {
        return move_cell(s, table, row, col, back);
    }
    let paragraph = s.doc.para_at(&pos);
    let explicit = paragraph.and_then(|p| p.props.numbering);
    if (back || (pos.off == 0 && s.sel.is_collapsed()))
        && let Some(n) = explicit.filter(|n| n.num() != 0)
    {
        return adjust_level(s, &pos, n, back);
    }
    if back {
        return para::outdent(s, &Value::Null);
    }
    if !s.sel.is_collapsed() {
        let (from, to) = s.sel.ordered();
        if from.path != to.path || (from.off == 0 && paragraph.is_some_and(|p| p.len() == to.off)) {
            return para::indent(s, &Value::Null);
        }
    } else if tab_indent_on(s)
        && let Some(p) = paragraph.filter(|p| !p.is_empty())
    {
        let resolved = s.doc.styles.resolve_para(&p.props);
        let list = resolved.numbering.filter(|n| n.num() != 0);
        if pos.off == 0 && list.is_none() {
            if resolved.indent_first != 0. || resolved.indent_chars[2] != 0. {
                return para::indent(s, &Value::Null);
            }
            let distance = s.doc.settings.default_tab.max(1.);
            let target = s.doc.para_mut(pos.story, &pos.path)?;
            target.props.indent_first = Some(distance);
            target.props.cancel_char_indents(false, false, true);
            target.touch();
            return sel_result(s);
        }
        if pos.off != 0 && s.layout().line_bounds(&pos, s.page_hint).is_some_and(|(start, _)| start == pos) {
            if explicit.is_none()
                && let Some(n) = list
            {
                return adjust_level(s, &pos, n, false);
            }
            return para::indent(s, &Value::Null);
        }
    }
    unicode::ins_char(s, '\t')
}

pub(super) fn tab(s: &mut Session, _: &Value) -> CmdResult {
    handle_tab(s, false)
}
pub(super) fn back_tab(s: &mut Session, _: &Value) -> CmdResult {
    handle_tab(s, true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn paragraph_boundaries_do_not_merge_blank_lines() {
        let lines = super::paragraphs("🍋\r\n\n山\r\r\n\u{2029}").collect::<Vec<_>>();
        assert_eq!(lines, ["🍋", "", "山", "", "", ""]);
    }
}
