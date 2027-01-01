//! Handle a committed input event once. Formatting changes have their own
//! undo state so the first Undo restores the literal keystroke.
use super::{
    Block, Border, BorderStyle, CmdError, CmdResult, ListKind, NumRef, OBJ, Path, Pos, Selection, Session, StoryRef, Table, Value, delete_selection,
    p, sel_result, split_para, type_text_effect,
};
use crate::{
    ImeEditOutcome,
    cmd::{self, InsertEffect, tools},
};
use document::{
    Paragraph,
    cluster::{cluster_count, is_cluster_boundary, next_cluster, prev_cluster},
    numbering::{Counters, Level, NumberingIndex},
    section::NumFormat,
};
use std::sync::Arc;

pub(crate) fn smart_quote(left: Option<char>, typed: char) -> Option<&'static str> {
    let (start, finish, nested) = match typed {
        '\'' => ("‘", "’", '“'),
        '"' => ("“", "”", '‘'),
        _ => return None,
    };
    let opening = left.is_none_or(|c| c.is_whitespace() || c == nested || "([{<«‹„‚–—".contains(c));
    Some(if opening { start } else { finish })
}

fn leading_cluster(prefix: &str) -> &str {
    &prefix[prev_cluster(prefix, prefix.len())..]
}

pub(super) fn typing_options(s: &mut Session, text: &str) -> bool {
    if !s.sel.is_collapsed() {
        if !s.prefs.typing_replaces_selection {
            s.sel = Selection::caret(s.sel.ordered().0)
        }
        return false;
    }
    if !s.prefs.overtype || text.contains(['\n', '\r', '\u{b}', '\u{2029}']) {
        return false;
    }
    let at = &s.sel.drag.end;
    let Some(para) = s.doc.para_at(at) else { return false };
    let Some(prefix) = para.text.get(..at.off) else { return false };
    let tail = leading_cluster(prefix);
    // A combining mark can extend the cluster already on the left. It
    // should not consume a character to the right of the caret.
    let units = if tail.is_ascii() && text.is_ascii() {
        text.len()
    } else {
        let mut combined = String::with_capacity(tail.len() + text.len());
        combined.push_str(tail);
        combined.push_str(text);
        cluster_count(&combined).saturating_sub(cluster_count(tail))
    };
    let mut limit = at.off;
    for _ in 0..units {
        let next = next_cluster(&para.text, limit);
        if next <= limit || para.text[limit..next].contains(OBJ) {
            break;
        }
        limit = next;
    }
    if limit == at.off {
        return false;
    }
    s.sel.drag.start = Pos { off: limit, ..at.clone() };
    true
}

fn still_composing(prefix: &str) -> bool {
    let mut probe = leading_cluster(prefix).to_owned();
    let boundary = probe.len();
    for continuation in ['क', '😀'] {
        probe.truncate(boundary);
        probe.push(continuation);
        if !is_cluster_boundary(&probe, boundary) {
            return true;
        }
    }
    false
}
pub(super) fn type_with_overtype_caret(s: &mut Session, text: &str, replace: bool) -> Result<InsertEffect, CmdError> {
    let effect = type_text_effect(s, text)?;
    if replace && let Some(offset) = completed_cluster_end(s) {
        let caret = s.sel.drag.end.clone();
        s.move_carried_formatting(|anchor| {
            if *anchor == caret {
                anchor.off = offset;
            }
        });
        s.sel = Selection::caret(Pos { off: offset, ..caret });
    }
    Ok(effect)
}

fn completed_cluster_end(session: &Session) -> Option<usize> {
    let cursor = &session.sel.drag.end;
    let text = &session.doc.para_at(cursor)?.text;
    if is_cluster_boundary(text, cursor.off) || text.get(..cursor.off).is_some_and(still_composing) {
        return None;
    }
    Some(next_cluster(text, cursor.off))
}

fn quote_input(s: &Session, text: &str) -> Option<&'static str> {
    let options = &s.prefs.autocorrect;
    if !options.enabled || !options.smart_quotes || !matches!(text, "'" | "\"") {
        return None;
    }
    let caret = &s.sel.drag.end;
    let preceding = s.doc.para_at(caret)?.text.get(..caret.off)?;
    smart_quote(preceding.chars().next_back(), text.chars().next()?)
}

pub(super) fn insert(s: &mut Session, v: &Value) -> CmdResult {
    let text = p::req_str(v, "text")?;
    if p::bool(v, "paragraphs") == Some(true) {
        return super::enter_tab::insert_paragraphs(s, text);
    }
    let raw = p::bool(v, "raw") == Some(true);
    let replacing = typing_options(s, text);
    let collapsed = s.sel.is_collapsed();
    let quote = if raw { None } else { quote_input(s, text) };
    let result = type_with_overtype_caret(s, quote.unwrap_or(text), replacing)?;
    let (content_changed, state_changed) = result.receipt();
    let mut report = ImeEditOutcome { classified: true, content_changed, state_changed, transformed: quote.is_some(), selection_changed: false };
    if !raw && matches!(text, " " | "," | "." | ";" | ":" | "!" | "?") && after_separator(s, text == " ", collapsed)? {
        report.content_changed = true;
        report.state_changed = true;
        report.transformed = true;
    }
    s.set_ime_edit_outcome(report);
    sel_result(s)
}

fn after_separator(s: &mut Session, space: bool, collapsed: bool) -> Result<bool, CmdError> {
    let typed = s.sel.clone();
    let pos = &typed.drag.end;
    // Taking a shared reference to the block avoids eagerly duplicating a
    // long paragraph on every space. Most separators make no changes.
    let original = s.doc.container(pos.story, &pos.path).and_then(|blocks| blocks.get(pos.path.last())).cloned();
    let listed = space && s.prefs.autocorrect.enabled && start_list(s)?;
    let mut changed = listed;
    if !listed {
        if !waiting_for_list_marker(s) {
            tools::autocorrect(s).inspect_err(|_| s.autocap = None)?;
        }
        if space && s.prefs.autocorrect.enabled {
            if s.prefs.autocorrect.dashes {
                changed = punctuation(s, false).inspect_err(|_| s.autocap = None)?
            }
            if collapsed && s.prefs.autocorrect.double_space_period {
                punctuation(s, true)?;
            }
        }
    }
    if let Some(block) = original
        && let Some(literal) = block.as_para()
        && Some(literal) != s.doc.para_at(pos)
    {
        changed = true;
        let mut unformatted = s.doc.clone();
        if let Ok(destination) = unformatted.para_mut(pos.story, &pos.path) {
            destination.clone_from(literal);
            destination.touch();
            s.push_undo("AutoFormat", unformatted, typed);
            let depth = s.undo_steps_so_far();
            if let Some(history) = s.autocap.as_mut() {
                history.commit_depth(depth)
            }
        }
    }
    tools::AutoCap::clear_uncommitted(&mut s.autocap);
    Ok(changed)
}

fn waiting_for_list_marker(s: &mut Session) -> bool {
    if !s.prefs.autocorrect.enabled {
        return false;
    }
    let caret = s.sel.drag.end.clone();
    let Some((prefix, current)) = list_marker_input(s, &caret) else { return false };
    // Keep a lowercase Roman starter intact until the following space.
    if prefix == "i." && current.is_none() && s.prefs.autocorrect.numbering {
        return true;
    }
    matching_list(s, &caret, current, &prefix, true).is_some()
}

fn list_marker_input(s: &Session, caret: &Pos) -> Option<(String, Option<NumRef>)> {
    let flags = &s.prefs.autocorrect;
    if !flags.bullets && !flags.numbering {
        return None;
    }
    let paragraph = s.doc.para_at(caret)?;
    let prefix = paragraph.text.get(..caret.off)?;
    if prefix.is_empty() || prefix.len() > 256 {
        return None;
    }
    let current = s.doc.styles.resolve_para(&paragraph.props).numbering.filter(|reference| reference.num() != 0);
    if current.is_some() && paragraph.len() != caret.off {
        return None;
    }
    Some((prefix.to_owned(), current))
}

fn marker(input: &str) -> Option<(ListKind, Option<u32>)> {
    let kind = match input {
        "A." => ListKind::UpperLetter,
        "a)" => ListKind::LowerLetter,
        "a." => ListKind::LowerLetterDot,
        "I." => ListKind::Outline,
        "i." => ListKind::LowerRoman,
        "->" => ListKind::marker('➔'),
        "=>" => ListKind::marker('⇨'),
        ">" => ListKind::marker('➢'),
        "-" => ListKind::marker('-'),
        "*" => ListKind::Bullet,
        _ => {
            let (digits, kind) = if let Some(digits) = input.strip_suffix('.') {
                (digits, ListKind::Numbered)
            } else {
                (input.strip_suffix(')')?, ListKind::NumberedParen)
            };
            if !digits.bytes().all(|byte| byte.is_ascii_digit()) || (digits.len() > 1 && digits.starts_with('0')) {
                return None;
            }
            let start: u32 = digits.parse().ok()?;
            return (start <= 100_000).then_some((kind, Some(start)));
        }
    };
    Some((kind, None))
}
fn start_list(s: &mut Session) -> Result<bool, CmdError> {
    let caret = s.sel.drag.end.clone();
    let Some((typed, existing)) = list_marker_input(s, &caret) else { return Ok(false) };
    let Some(label) = typed.strip_suffix(' ').filter(|label| !label.trim().is_empty()) else { return Ok(false) };
    let reference = if let Some(reference) = matching_list(s, &caret, existing, label, false) {
        reference
    } else {
        if existing.is_some() {
            return Ok(false);
        }
        let Some((kind, start)) = marker(label) else { return Ok(false) };
        let flags = &s.prefs.autocorrect;
        if !(if kind.is_bullet() { flags.bullets } else { flags.numbering }) {
            return Ok(false);
        }
        let numbering = Arc::make_mut(&mut s.doc.numbering);
        let id = numbering.try_add_list(kind)?;
        if let Some(start) = start.filter(|&start| start != 1)
            && let Some(instance) = numbering.nums.last_mut()
        {
            instance.start_overrides.push((0, start));
        }
        NumRef::new(id, 0)
    };
    let target = s.doc.para_mut(caret.story, &caret.path)?;
    target.delete(0, caret.off)?;
    if existing != Some(reference) {
        target.props.numbering = Some(reference);
        if existing.is_none() && matches!(target.props.style.as_deref(), None | Some("Normal")) {
            target.props.style = Some("ListParagraph".into())
        }
    }
    s.sel = Selection::caret(Pos { off: 0, ..caret });
    Ok(true)
}

fn preceding_list(s: &Session, caret: &Pos) -> Option<(Pos, NumRef)> {
    let siblings = s.doc.container(caret.story, &caret.path)?;
    let (index, reference) = siblings
        .get(..caret.path.last())?
        .iter()
        .enumerate()
        .rev()
        .map_while(|(index, block)| block.as_para().filter(|p| p.section.is_none()).map(|p| (index, p)))
        .find_map(|(index, p)| s.doc.styles.resolve_para(&p.props).numbering.filter(|n| n.num() != 0).map(|n| (index, n)))?;
    let mut anchor = Pos { off: 0, ..caret.clone() };
    *anchor.path.0.last_mut()? = u32::try_from(index).ok()?;
    Some((anchor, reference))
}

fn label_enabled(s: &Session, level: &Level) -> bool {
    let flags = &s.prefs.autocorrect;
    match level.format {
        NumFormat::Bullet => flags.bullets && level.picture.is_none(),
        NumFormat::None => false,
        _ => flags.numbering,
    }
}

fn label_matches(label: &str, typed: &str, prefix: bool) -> bool {
    if prefix { label.starts_with(typed) } else { label == typed }
}

// Check the literal parts of each template before replaying the counters.
fn possible_label(level: &Level, typed: &str, prefix: bool) -> bool {
    if level.format == NumFormat::Bullet {
        return label_matches(&level.text, typed, prefix);
    }
    // Numbered labels render at most 64 characters of template text.
    let end = level.text.char_indices().nth(64).map_or(level.text.len(), |(offset, _)| offset);
    let template = &level.text[..end];
    let placeholders =
        || template.as_bytes().windows(2).enumerate().filter_map(|(offset, pair)| matches!(pair, [b'%', b'1'..=b'9']).then_some(offset));
    let Some(first) = placeholders().next() else {
        return label_matches(template, typed, prefix);
    };
    let before = &template[..first];
    if prefix && before.starts_with(typed) {
        return true;
    }
    if !typed.starts_with(before) {
        return false;
    }
    let after = &template[placeholders().next_back().unwrap_or(first) + 2..];
    if typed.contains(char::is_whitespace)
        && !template.contains(char::is_whitespace)
        && level.custom_format.is_none()
        && matches!(
            level.format,
            NumFormat::Decimal | NumFormat::UpperLetter | NumFormat::LowerLetter | NumFormat::UpperRoman | NumFormat::LowerRoman
        )
    {
        return false;
    }
    prefix || (typed.len() >= before.len() + after.len() && typed.ends_with(after))
}

fn matching_list(s: &mut Session, caret: &Pos, existing: Option<NumRef>, typed: &str, prefix: bool) -> Option<NumRef> {
    if typed.trim().is_empty() || (!s.prefs.autocorrect.bullets && !s.prefs.autocorrect.numbering) || s.doc.numbering.nums.is_empty() {
        return None;
    }
    if let Some(reference) = existing
        && let Some(level) = s.doc.numbering.level(reference.num(), reference.level())
        && label_enabled(s, level)
        && (possible_label(level, typed, prefix) || (level.format == NumFormat::Bullet && typed.chars().count() <= level.text.chars().count()))
    {
        let anchor = Pos { off: 0, ..caret.clone() };
        if s.layout().paragraph_label_at(&anchor, s.page_hint).is_some_and(|label| label_matches(label, typed, prefix)) {
            return Some(reference);
        }
    }
    let (anchor, prior) = preceding_list(s, caret)?;
    if existing.is_some_and(|reference| reference.num() != prior.num()) {
        return None;
    }
    if let Some(level) = s.doc.numbering.level(prior.num(), prior.level())
        && level.format == NumFormat::Bullet
        && label_enabled(s, level)
        && (possible_label(level, typed, prefix) || typed.chars().count() == 1)
        && s.layout().paragraph_label_at(&anchor, s.page_hint).is_some_and(|label| label_matches(label, typed, prefix))
    {
        return Some(prior);
    }
    // Standard starters may restart a list. Only the current level can
    // claim them unless the new paragraph already displays that marker.
    let allow_level_change = marker(typed).is_none();
    let candidates: Vec<_> = std::iter::once(prior.level())
        .chain((0..9).filter(|&level| level != prior.level()))
        .filter(|&level| level == prior.level() || allow_level_change)
        .filter(|&depth| {
            s.doc.numbering.level(prior.num(), depth).is_some_and(|level| label_enabled(s, level) && possible_label(level, typed, prefix))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let numbering = &s.doc.numbering;
    let definitions = NumberingIndex::new(numbering);
    let template = definitions.abstract_of(prior.num())?.id;
    let mut counters = Counters::default();
    s.doc.visit_paragraphs(caret.story, |path, paragraph| {
        if path >= caret.path.0.as_slice() {
            return;
        }
        if let Some(reference) = s.doc.styles.resolve_para(&paragraph.props).numbering.filter(|n| n.num() != 0)
            && definitions.abstract_of(reference.num()).is_some_and(|record| record.id == template)
        {
            counters.next_label_indexed(&definitions, reference.num(), reference.level());
        }
        if paragraph.section.is_some() {
            counters.section_break(numbering);
        }
    });
    candidates
        .into_iter()
        .find(|&level| {
            counters.clone().next_label_indexed(&definitions, prior.num(), level).is_some_and(|(label, _)| label_matches(&label, typed, prefix))
        })
        .map(|level| NumRef::new(prior.num(), level))
}

fn dash(prefix: &str) -> Option<(usize, usize, &'static str)> {
    if !prefix.ends_with(' ') {
        return None;
    }
    let words = prefix.trim_end();
    if let Some((left, _)) = words.rsplit_once(' ') {
        for marker in [" --", " -"] {
            if let Some(before) = left.strip_suffix(marker) {
                return Some((before.len() + 1, left.len(), "–"));
            }
        }
    }
    let (before, _) = words.rsplit_once("--")?;
    (!before.is_empty() && !before.ends_with(' ')).then_some((before.len(), before.len() + 2, "—"))
}
fn period(prefix: &str) -> Option<(usize, usize, &'static str)> {
    let base = prefix.strip_suffix("  ")?;
    let c = base.chars().next_back()?;
    (c.is_alphanumeric() || ")]}\"'”’»›".contains(c)).then_some((base.len(), base.len() + 1, "."))
}
fn punctuation(s: &mut Session, dot: bool) -> Result<bool, CmdError> {
    let mut pos = s.sel.drag.end.clone();
    let Some(before) = s.doc.para_at(&pos).and_then(|p| p.text.get(..pos.off)) else { return Ok(false) };
    let change = if dot { period(before) } else { dash(before) };
    let Some((start, end, new)) = change else { return Ok(false) };
    let p = s.doc.para_mut(pos.story, &pos.path)?;
    let style = p.props_at(if dot { end } else { start }).clone().without_symbol();
    p.delete(start, end)?;
    p.insert_text(start, new, &style)?;
    pos.off = pos.off - (end - start) + new.len();
    s.sel = Selection::caret(pos);
    Ok(true)
}

pub(super) enum EnterAutoFormat {
    Border(Border),
    Table { weights: Vec<usize>, total: usize },
    Heading(u8),
}

fn previous(at: &Pos) -> Option<Path> {
    at.path.last().checked_sub(1).map(|i| at.path.with_last(i))
}

fn horizontal_rule(text: &str) -> Option<Border> {
    use BorderStyle::{Dotted, Double, Single, Thick, Triple, Wave};
    let &first = text.as_bytes().first()?;
    let (style, width) = match first {
        b'#' => (Triple, 0.75),
        b'~' => (Wave, 0.75),
        b'*' => (Dotted, 2.25),
        b'=' => (Double, 0.75),
        b'_' => (Thick, 1.5),
        b'-' => (Single, 0.75),
        _ => return None,
    };
    (text.len() >= 3 && text.bytes().all(|b| b == first)).then_some(Border { style, color: None, metrics: From::from((width, 1.)) })
}

fn table_rule(text: &str) -> Option<EnterAutoFormat> {
    let pattern = text.strip_prefix('+')?.strip_suffix('+')?;
    let mut weights = Vec::new();
    let mut total = 0;
    for column in pattern.split('+') {
        if column.is_empty() || weights.len() >= document::table::MAX_COLS || !column.bytes().all(|byte| byte == b'-') {
            return None;
        }
        // Disjoint byte lengths are bounded by the original string length.
        total += column.len();
        weights.push(column.len());
    }
    Some(EnterAutoFormat::Table { weights, total })
}

fn heading(s: &Session, at: &Pos, current: &Paragraph) -> Option<u8> {
    let source = s.doc.para(at.story, &previous(at)?)?;
    if !source.objects.is_empty() || source.section.is_some() || source.run_ranges().any(|(_, c)| c.del.is_some()) {
        return None;
    }
    let label = source.text.trim_start_matches('\t');
    let indent = source.len() - label.len();
    if indent > 2
        || !label.ends_with(char::is_alphanumeric)
        || label.starts_with(char::is_whitespace)
        || label.contains(char::is_control)
        || label.split_whitespace().nth(5).is_some()
    {
        return None;
    }
    for p in [source, current] {
        if !matches!(p.props.style.as_deref(), None | Some("Normal")) {
            return None;
        }
        let style = s.doc.styles.resolve_para(&p.props);
        if style.outline_level.is_some() || style.numbering.is_some_and(|n| n.num() != 0) {
            return None;
        }
    }
    let level = (indent + 1) as u8;
    let locked = s.doc.settings.protect_formatting
        && cmd::protect::enforced(&s.doc)
        && s.doc.styles.get(&format!("Heading{level}")).is_some_and(|style| style.locked);
    (!locked).then_some(level)
}

impl EnterAutoFormat {
    pub(super) fn recognize(s: &Session, at: &Pos) -> Option<Self> {
        let prefs = &s.prefs.autocorrect;
        if !prefs.enabled {
            return None;
        }
        let p = s.doc.para_at(at)?;
        let root = at.story == StoryRef::Body && at.path.0.len() == 1;
        if p.is_empty() {
            return if root && prefs.heading_styles { heading(s, at, p).map(Self::Heading) } else { None };
        }
        if at.off != p.len() {
            return None;
        }
        // Avoid style resolution for ordinary typing.
        let rule = if root && p.text.starts_with('+') {
            table_rule(&p.text)?
        } else if prefs.border_lines {
            Self::Border(horizontal_rule(&p.text)?)
        } else {
            return None;
        };
        if s.doc.styles.resolve_para(&p.props).numbering.is_some_and(|n| n.num() != 0) || p.run_ranges().any(|(_, props)| props.del.is_some()) {
            return None;
        }
        Some(rule)
    }

    pub(super) fn apply(self, s: &mut Session, at: &Pos) -> Result<(), CmdError> {
        let position = match self {
            Self::Heading(level) => {
                let Some(path) = previous(at) else { return Ok(()) };
                let Some(prior) = s.doc.para(at.story, &path).cloned() else { return Ok(()) };
                let offset = prior.len() - prior.text.trim_start_matches('\t').len();
                remove_prefix(s, Pos::new(at.story, path.clone(), offset))?;
                cmd::para::set_heading(s, at.story, &path, Some(level))?;
                if s.doc.para(at.story, &path).is_some_and(|p| p.text != prior.text) {
                    cmd::fmt_revisions::record_para_props(s, at.story, &path, &prior.props)?;
                }
                at.clone()
            }
            Self::Border(line) => {
                remove_prefix(s, at.clone())?;
                let after = Pos { off: s.doc.para_at(at).map_or(0, Paragraph::len), ..at.clone() };
                let prior = previous(at).filter(|path| s.doc.para(at.story, path).is_some());
                let target = prior.as_ref().unwrap_or(&at.path);
                let p = s.doc.para_mut(at.story, target)?;
                let old = prior.is_none().then(|| p.props.clone());
                p.props.borders.get_or_insert_with(Default::default).outer[2] = Some(line);
                p.touch();
                if let Some(before) = old {
                    let start = split_para(s, &after)?;
                    let next = s.doc.para_mut(start.story, &start.path)?;
                    next.props.borders = None;
                    next.touch();
                    cmd::fmt_revisions::record_para_props(s, at.story, &at.path, &before)?;
                    start
                } else {
                    after
                }
            }
            Self::Table { weights, total } => {
                let section = s.doc.section_index_of(at.path.last());
                let available = s.doc.sections().get(section).map_or(468., |(_, style)| style.text_width()).max(36.);
                let mut table = Table::new(1, weights.len(), available);
                if let Some(row) = table.rows.first_mut() {
                    for ((cell, slot), weight) in row.cells.iter_mut().zip(&mut table.grid).zip(weights) {
                        *slot = (available * weight as f32 / total as f32).max(6.);
                        cell.props.width = Some(*slot);
                    }
                }
                remove_prefix(s, at.clone())?;
                s.doc.insert_block(at.story, &at.path, Block::Grid(table))?;
                let mut first = at.path.clone();
                first.0.extend([0, 0, 0]);
                Pos::new(at.story, first, 0)
            }
        };
        s.sel = Selection::caret(position);
        Ok(())
    }
}
fn remove_prefix(s: &mut Session, end: Pos) -> Result<(), CmdError> {
    s.sel = Selection::new(Pos { off: 0, ..end.clone() }, end);
    delete_selection(s)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn punctuation_uses_utf8_byte_positions_and_only_completed_words() {
        assert_eq!(dash("水 -- abc "), Some((4, 6, "–")));
        assert_eq!(dash("🪶--é "), Some((4, 6, "—")));
        assert_eq!(dash("water - "), None);
        assert_eq!(period("旅  "), Some((3, 4, ".")));
        assert_eq!(period("旅?  "), None);
    }
    #[test]
    fn table_markup_limits_and_empty_cells() {
        let row = format!("{}+", "+-".repeat(document::table::MAX_COLS));
        assert!(matches!(table_rule(&row), Some(EnterAutoFormat::Table { weights, total })
            if weights.len() == document::table::MAX_COLS && total == weights.len()));
        assert!(table_rule(&format!("{row}-+")).is_none());
        assert!(table_rule("+-++-+").is_none());
        assert!(matches!(table_rule("+--+----+"), Some(EnterAutoFormat::Table { weights, total: 6 }) if weights == [2, 4]));
    }
}
