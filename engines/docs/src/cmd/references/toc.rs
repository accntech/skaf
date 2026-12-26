//! Create and refresh a contents field and its generated body paragraphs.
use super::{CmdError, CmdResult, FieldCode, Selection, Session, TabAlign, TabLeader, TabStop, Value, delete_selection, p, sel_result};
use skaf_docs_model::{Block, CharProps, FieldRange, InlineObject, Paragraph, Path, Pos, StoryRef, para::OBJ};
use std::fmt::Write;
mod outline;
mod pagination;

pub(super) const MAX_TOC_TITLE: usize = 1024;
const BODY: StoryRef = StoryRef::Body;
const TITLE: &str = "TOCHeading";

pub fn level_range(input: &str) -> Option<(u8, u8)> {
    let parse = |part: &str| part.trim().parse::<u8>().ok().map(|n| n.clamp(1, 9));
    let mut bounds = input.split('-');
    let left = parse(bounds.next()?)?;
    let right = if let Some(last) = bounds.next() { parse(last)? } else { left };
    Some(if right < left { (right, left) } else { (left, right) })
}
pub fn leader(kind: &str) -> TabLeader {
    match kind {
        "middleDot" => TabLeader::MiddleDot,
        "underscore" => TabLeader::Underscore,
        "hyphen" => TabLeader::Hyphen,
        "none" => TabLeader::None,
        _ => TabLeader::Dot,
    }
}

pub fn toc_instr(args: &Value) -> String {
    let span = format!("\"1-{}\"", p::u64(args, "levels").unwrap_or(3).clamp(1, 9));
    let enabled = |key| p::bool(args, key) != Some(false);
    let mut field = String::from("TOC");
    if enabled("headingStyles") {
        field.push_str(" \\o ");
        field.push_str(&span);
    }
    if enabled("hyperlinks") {
        field.push_str(" \\h");
    }
    field.push_str(" \\z");
    if enabled("outlineLevels") {
        field.push_str(" \\u");
    }
    if p::bool(args, "tcFields") == Some(true) {
        field.push_str(" \\f \\l ");
        field.push_str(&span);
    }
    if !enabled("pageNumbers") {
        field.push_str(" \\n ");
        field.push_str(&span);
    } else if !enabled("rightAlign") {
        field.push_str(" \\p \" \"");
    }
    if let Some(name) = p::str(args, "bookmark").map(str::trim).filter(|s| !s.is_empty()) {
        let name: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '\\')).take(40).collect();
        if !name.is_empty() {
            let _ = write!(field, " \\b \"{name}\"");
        }
    }
    if p::bool(args, "preserveTabs") == Some(true) {
        field.push_str(" \\w");
    }
    if p::bool(args, "preserveBreaks") == Some(true) {
        field.push_str(" \\x");
    }
    if let Some(styles) = args.get("styleLevels").and_then(Value::as_object) {
        let mut started = false;
        for (id, rank) in styles.iter().take(64) {
            let Some(rank) = rank.as_u64() else { continue };
            let key: String = id.chars().filter(|ch| !['\\', ',', '"'].contains(ch)).take(64).collect();
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            field.push_str(if started { "," } else { " \\t \"" });
            let _ = write!(field, "{key},{}", rank.clamp(1, 9));
            started = true;
        }
        if started {
            field.push('"');
        }
    }
    field
}

pub(super) fn heading_style_level(line: &Paragraph) -> Option<u8> {
    let style = line.props.style.as_ref()?;
    let rank = style.strip_prefix("Heading")?.trim().parse().ok()?;
    matches!(rank, 1..=9).then_some(rank)
}
pub(crate) fn headings(editor: &Session) -> Vec<(usize, u8, String, usize)> {
    let all = FieldCode::parse(r#"TOC \u \o "1-9""#);
    outline::scan(editor, &all, true).into_iter().map(|row| (row.path.last(), row.rank, row.title, row.byte)).collect()
}
pub(crate) fn toc_bookmark(editor: &mut Session, index: usize, start: usize) -> Result<String, CmdError> {
    pagination::Anchors::default().link(editor, &Path::top(index), start)
}

fn top(editor: &Session, index: usize) -> Option<&Paragraph> {
    editor.doc.body.get(index)?.as_para()
}
fn entry_style(line: &Paragraph) -> bool {
    line.props.style.as_deref().is_some_and(|style| style != TITLE && style.starts_with("TOC"))
}
fn contents(code: &str) -> bool {
    let parsed = FieldCode::parse(code);
    parsed.name == "TOC" && !parsed.is_table_of_figures()
}
fn instruction(line: &Paragraph) -> Option<&str> {
    line.objects.iter().find_map(|obj| {
        if let InlineObject::Field { instr, .. } = obj
            && contents(instr)
        {
            return Some(instr.as_str());
        }
        None
    })
}
fn field(instr: String, result: String) -> InlineObject {
    InlineObject::Field { instr, result, form: String::new(), dirty: false, code: false, locked: false }
}
fn clear_field(editor: &mut Session, index: usize, replace: Option<&str>) -> Result<(), CmdError> {
    let line = editor.doc.para_mut(BODY, &Path::top(index))?;
    for item in &mut line.objects {
        if let InlineObject::Field { instr, result, dirty, .. } = item
            && contents(instr)
        {
            result.clear();
            if let Some(code) = replace {
                instr.clear();
                instr.push_str(code);
                *dirty = false;
            }
        }
    }
    line.touch();
    Ok(())
}

pub(super) fn toc_range(editor: &Session) -> Option<(usize, usize)> {
    let blocks = &editor.doc.body;
    let begin = blocks.iter().position(|block| block.as_para().and_then(instruction).is_some())?;
    let count = blocks[begin + 1..].iter().take_while(|b| b.as_para().is_some_and(entry_style)).count();
    Some((begin, begin + count))
}

fn external(editor: &Session) -> Option<FieldRange> {
    editor
        .doc
        .field_ranges(BODY)
        .into_iter()
        .find(|field| !field.locked && field.depth == 0 && field.start.path.depth() == 0 && field.end.path.depth() == 0 && contents(&field.instr))
}

pub fn caret_in_toc(editor: &Session) -> bool {
    let cursor = &editor.sel.drag.end;
    if cursor.story != BODY || cursor.path.depth() != 0 {
        return false;
    }
    toc_range(editor)
        .or_else(|| external(editor).map(|range| (range.start.path.last(), range.end.path.last())))
        .is_some_and(|(a, b)| (a..=b).contains(&cursor.path.last()))
}

pub(super) fn cached_toc_tabs(editor: &Session) -> Vec<(String, Vec<TabStop>)> {
    let range = match toc_range(editor) {
        Some((head, last)) => head + 1..last + 1,
        None => match external(editor) {
            None => return vec![],
            Some(raw) => raw.start.path.last()..raw.end.path.last() + 1,
        },
    };
    let mut found = std::collections::HashSet::new();
    let mut stored = Vec::new();
    for block in editor.doc.body.get(range).unwrap_or_default() {
        let Some(line) = block.as_para().filter(|line| entry_style(line)) else { continue };
        if let (Some(stops), Some(id)) = (&line.props.tabs, &line.props.style)
            && stops.iter().any(pagination::usable)
            && found.insert(id.as_str())
        {
            stored.push((id.clone(), stops.clone()));
        }
    }
    stored
}

fn normalize(editor: &mut Session) -> Result<Option<(usize, usize)>, CmdError> {
    if let Some(found) = toc_range(editor) {
        return Ok(Some(found));
    }
    let Some(range) = external(editor) else { return Ok(None) };
    let mut end = range.markers.end;
    end.off = end.off.checked_add(OBJ.len_utf8()).ok_or_else(|| CmdError::Failed("invalid field boundary".into()))?;
    let font = editor.doc.para_at(&range.markers.start).map(|p| p.props_of_char(range.markers.start.off).clone()).unwrap_or_default();
    let mut start = editor.doc.delete_range(&range.markers.start, &end)?;
    let empty = |line: &Paragraph| {
        line.is_empty()
            || entry_style(line) && line.text.chars().all(|ch| ch == OBJ) && line.objects.iter().all(|obj| matches!(obj, InlineObject::ControlEnd))
    };
    if start.path.depth() == 0
        && editor.doc.para_at(&start).is_some_and(empty)
        && let Some(previous) = start.path.last().checked_sub(1)
        && let Some(line) = top(editor, previous)
        && (line.props.style.as_deref() == Some(TITLE) || line.is_empty() && line.objects.is_empty())
    {
        let offset = line.len();
        editor.doc.remove_block(BODY, &start.path)?;
        start = Pos::body(previous, offset);
    }
    let paragraph_end = editor.doc.insert_object(&start, field(range.instr.trim().into(), String::new()), &font)?;
    if editor.doc.para_at(&paragraph_end).is_some_and(|line| line.len() > paragraph_end.off) {
        editor.doc.split_paragraph(&paragraph_end)?;
    }
    editor.clamp_selection();
    Ok(toc_range(editor))
}

fn preceding_title(editor: &Session, head: usize) -> Option<usize> {
    let prior = head.checked_sub(1)?;
    let line = top(editor, prior)?;
    (line.props.style.as_deref() == Some(TITLE) && line.section.is_none() && instruction(line).is_none()).then_some(prior)
}
fn separate_title(editor: &Session, head: usize) -> Option<usize> {
    let index = preceding_title(editor, head)?;
    let line = top(editor, head)?;
    if line.section.is_none() || line.text.chars().any(|ch| ch != OBJ) {
        return None;
    }
    line.objects
        .iter()
        .all(|item| match item {
            InlineObject::BookmarkStart { .. } | InlineObject::BookmarkEnd { .. } | InlineObject::ControlEnd => true,
            InlineObject::Field { instr, .. } => contents(instr),
            _ => false,
        })
        .then_some(index)
}

pub(super) fn remove_toc(editor: &mut Session, head: usize, last: usize) -> Result<usize, CmdError> {
    let from = preceding_title(editor, head).unwrap_or(head);
    let keep_break = separate_title(editor, head).is_none() && top(editor, head).is_some_and(|line| line.section.is_some());
    editor.doc.body.drain(head + 1..last + 1);
    if keep_break {
        let line = editor.doc.para_mut(BODY, &Path::top(head))?;
        let section = line.section.take();
        *line = Paragraph { section, ..Paragraph::new() };
    } else {
        editor.doc.remove_block(BODY, &Path::top(head))?;
    }
    if from != head {
        editor.doc.remove_block(BODY, &Path::top(from))?;
    }
    Ok(from + usize::from(keep_break))
}

fn place(editor: &mut Session) -> Result<usize, CmdError> {
    let point = delete_selection(editor)?;
    if point.story != BODY || point.path.depth() != 0 {
        return Err(CmdError::Failed("Insert the table of contents in the main text.".into()));
    }
    if point.off == 0 || editor.doc.para_at(&point).is_some_and(Paragraph::is_empty) {
        return Ok(point.path.last());
    }
    Ok(editor.doc.split_paragraph(&point)?.path.last())
}

fn move_past(editor: &mut Session) -> Result<(), CmdError> {
    use crate::cmd::citations::{starts_generated_list, wrapped_list};
    let Some((_, last)) = toc_range(editor) else { return Ok(()) };
    let index = last + 1;
    if top(editor, index).is_none_or(starts_generated_list) || wrapped_list(editor, index).is_some() {
        editor.doc.insert_block(BODY, &Path::top(index), Block::Text(Paragraph::new()))?;
        update_toc(editor)?;
    }
    if let Some((_, end)) = toc_range(editor) {
        let mut first = 0;
        if let Some(line) = top(editor, end + 1) {
            for (pos, item) in line.objects_with_offsets() {
                if pos != first || !item.is_marker() {
                    break;
                }
                first += OBJ.len_utf8();
            }
        }
        editor.sel = Selection::caret(Pos::body(end + 1, first));
    }
    editor.clamp_selection();
    Ok(())
}

pub(super) fn insert_toc(editor: &mut Session, args: &Value) -> CmdResult {
    if p::str(args, "bookmark")
        .map(str::trim)
        .is_some_and(|s| !s.is_empty() && (s.chars().nth(40).is_some() || s.chars().any(|c| c.is_control() || matches!(c, '"' | '\\'))))
    {
        return Err(CmdError::Params("Use a bookmark name of up to 40 characters without quotes or backslashes".into()));
    }
    let label = p::str(args, "title");
    if label.is_some_and(|title| title.chars().nth(MAX_TOC_TITLE).is_some()) {
        return Err(CmdError::Params(format!("Limit `title` to {MAX_TOC_TITLE} characters.")));
    }
    let tabs = cached_toc_tabs(editor);
    let existing = normalize(editor)?;
    let change = args.as_object().is_some_and(|map| !map.is_empty());
    let code = toc_instr(args);
    let span = match existing {
        Some(span) if !change => {
            pagination::rebuild(editor, span, None, &tabs)?;
            return sel_result(editor);
        }
        Some((first, last)) if separate_title(editor, first).is_some() => {
            clear_field(editor, first, Some(&code))?;
            if let Some(title) = label {
                let prior = editor.doc.para_mut(BODY, &Path::top(first - 1))?;
                let mut updated = Paragraph::with_text(title, prior.props_of_char(0).clone());
                updated.props = std::mem::take(&mut prior.props);
                updated.mark = std::mem::take(&mut prior.mark);
                *prior = updated;
            }
            (first, last)
        }
        _ => {
            let index = match existing {
                Some((first, last)) => remove_toc(editor, first, last)?,
                None => place(editor)?,
            };
            crate::cmd::para::ensure_builtin_style(editor, TITLE);
            let font = CharProps::default();
            let mut line = Paragraph::with_text(label.unwrap_or("Contents"), font.clone()).styled(TITLE);
            line.insert_object(line.len(), field(code, String::new()), &font)?;
            editor.doc.insert_block(BODY, &Path::top(index), Block::Text(line))?;
            (index, index)
        }
    };
    let kind = leader(p::str(args, "tabLeader").unwrap_or_default());
    pagination::rebuild(editor, span, Some(kind), &tabs)?;
    move_past(editor)?;
    sel_result(editor)
}

pub fn update_toc(editor: &mut Session) -> Result<(), CmdError> {
    let tabs = cached_toc_tabs(editor);
    if let Some(span) = normalize(editor)? {
        pagination::rebuild(editor, span, None, &tabs)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use skaf_docs_model::{Document, para_block};

    fn region() -> Session {
        let mut doc = Document::new();
        let heading = |s: &str| Paragraph::with_text(s, CharProps::default()).styled("Heading1");
        let mut first = heading("skip α\tβ");
        let mut last = heading("Ω end");
        first.insert_object(5, InlineObject::BookmarkStart { name: "PartA".into() }, &CharProps::default()).unwrap();
        last.insert_object(2, InlineObject::BookmarkEnd { name: "PartA".into() }, &CharProps::default()).unwrap();
        doc.body = vec![
            para_block(Paragraph::new()),
            para_block(heading("Before")),
            para_block(first),
            para_block(heading("one\ntwo")),
            para_block(last),
            para_block(heading("After")),
        ];
        Session::new(doc)
    }

    #[test]
    fn toc_bookmark_clips_unicode_boundaries_and_honors_spacing_switches() {
        let e = region();
        for (settings, expected) in [
            (json!({"bookmark":"PartA"}), vec!["α β", "one two", "Ω"]),
            (json!({"bookmark":"PartA","preserveTabs":true,"preserveBreaks":true}), vec!["α\tβ", "one\ntwo", "Ω"]),
            (json!({"bookmark":"Absent"}), vec![]),
        ] {
            let code = FieldCode::parse(&toc_instr(&settings));
            let actual = outline::scan(&e, &code, false).into_iter().map(|item| item.title).collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn bookmarked_toc_reopens_with_the_same_scope() {
        let mut e = region();
        e.run("references.toc", &json!({"bookmark":"PartA","pageNumbers":false,"hyperlinks":false})).unwrap();
        let bytes = skaf_docs_docx::write(&e.doc).unwrap();
        let mut reopened = Session::new(crate::io::open_bytes("scoped.docx", &bytes).unwrap());
        update_toc(&mut reopened).unwrap();
        let (head, last) = toc_range(&reopened).unwrap();
        let labels = (head + 1..=last).map(|n| top(&reopened, n).unwrap().plain_text()).collect::<Vec<_>>();
        assert_eq!(labels, ["α β", "one two", "Ω"]);
    }

    #[test]
    fn toc_id_wraparound_avoids_existing_bookmarks() {
        let mut doc = Document::from_text("A\nB\nC");
        for (row, key) in [(0, "_Toc18446744073709551615"), (1, "_Toc000000001")] {
            let name = key.to_owned();
            doc.insert_object(&Pos::body(row, 1), InlineObject::BookmarkEnd { name: name.clone() }, &CharProps::default()).unwrap();
            doc.insert_object(&Pos::body(row, 0), InlineObject::BookmarkStart { name }, &CharProps::default()).unwrap();
        }
        let mut e = Session::new(doc);
        assert_eq!(toc_bookmark(&mut e, 2, 0).unwrap(), "_Toc000000002");
        assert_eq!(toc_bookmark(&mut e, 2, 0).unwrap(), "_Toc000000002");
        assert_eq!(e.doc.bookmarks().len(), 3);
    }
}
