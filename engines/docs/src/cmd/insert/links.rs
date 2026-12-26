use std::borrow::Cow;
use std::collections::HashSet;

use skaf_docs_model::para::{COLUMN_BREAK, LINE_BREAK, OBJ, PAGE_BREAK};
use skaf_docs_model::{Document, Paragraph, Path};

use super::{CharProps, CmdError, CmdResult, InlineObject, Pos, Selection, Session, StoryRef, Value, json, p, sel_result};

const HYPERLINK_STYLE: &str = "Hyperlink";
const MAX_ADDRESS_BYTES: usize = 4096;
const BREAKS_OR_OBJECT: [char; 7] = [LINE_BREAK, '\r', '\u{2029}', '\u{b}', PAGE_BREAK, COLUMN_BREAK, OBJ];
const BOOKMARK_NAME_CHARS: usize = 40;
const MARK_LEN: usize = OBJ.len_utf8();

pub(super) fn link_targets(s: &mut Session, _: &Value) -> CmdResult {
    #[derive(serde::Serialize)]
    struct Heading {
        block: usize,
        level: u8,
        text: String,
    }

    let headings: Vec<_> = crate::cmd::references::headings(s).into_iter().map(|(block, level, text, _)| Heading { block, level, text }).collect();
    let mut visible = Vec::new();
    let mut unique = HashSet::new();
    let first = s.doc.start_of(StoryRef::Body);
    let last = s.doc.end_of(StoryRef::Body);
    s.doc.find_paragraph_between(&first, &last, |_, para| {
        for (_, item) in para.objects_with_offsets() {
            if let InlineObject::BookmarkStart { name } = item
                && !name.starts_with('_')
                && unique.insert(name.as_str())
            {
                visible.push(name.as_str());
            }
        }
        None::<()>
    });
    Ok(json!({"top": true, "headings": headings, "bookmarks": visible}))
}

struct Destination<'a> {
    address: Cow<'a, str>,
    label: Cow<'a, str>,
}

impl<'a> Destination<'a> {
    fn select(s: &mut Session, params: &'a Value) -> Result<Option<Self>, CmdError> {
        if let Some(url) = p::str(params, "url") {
            return Ok(Some(Self { address: url.into(), label: url.into() }));
        }
        if p::bool(params, "top") == Some(true) {
            return Ok(Some(Self { address: "#_top".into(), label: "Top of the Document".into() }));
        }
        if let Some(name) = p::str(params, "bookmark") {
            if bookmark_start(&s.doc, name).is_none() {
                return Err(CmdError::Params(format!("The bookmark named `{name}` was not found.")));
            }
            return Ok(Some(Self { address: format!("#{name}").into(), label: name.into() }));
        }
        let Some(block) = p::u64(params, "heading") else { return Ok(None) };
        let Some((index, _, heading, leading)) = crate::cmd::references::headings(s).into_iter().find(|(index, ..)| *index as u64 == block) else {
            return Err(CmdError::Params(format!("Choose a heading. Block {block} has another role.")));
        };
        let anchor = crate::cmd::references::toc_bookmark(s, index, leading)?;
        Ok(Some(Self { address: format!("#{anchor}").into(), label: heading.into() }))
    }

    fn style(&self, props: &mut CharProps) {
        if props.link.as_deref() != Some(self.address.as_ref()) {
            clear_link_details(props);
        }
        props.style = Some(HYPERLINK_STYLE.to_owned());
        props.link = Some(self.address.to_string());
    }
}

// A replacement destination must not inherit the previous external frame,
// tooltip, sub-location or visit history.
pub(super) fn clear_link_details(props: &mut CharProps) {
    props.link_target_frame = None;
    props.link_tooltip = None;
    props.link_location = None;
    props.link_history = None;
}

pub(super) fn link(s: &mut Session, params: &Value) -> CmdResult {
    let Some(target) = Destination::select(s, params)? else {
        s.push_ui_request(json!({"open": "link"}));
        return sel_result(s);
    };
    if target.address.is_empty() || target.address.len() > MAX_ADDRESS_BYTES {
        return Err(CmdError::Params("Supply a URL of 1 to 4096 UTF-8 bytes.".into()));
    }
    let display = p::str(params, "text");
    let mut warning = None;
    if s.sel.is_collapsed() {
        let mut properties = s.typing_props();
        target.style(&mut properties);
        let cursor = s.doc.insert_text(&s.sel.drag.end, display.unwrap_or(&target.label), &properties)?;
        finish_insertion(s, cursor);
    } else if let Some(replacement) = display.filter(|text| can_replace_selection(s, text)) {
        crate::cmd::paste_text(s, replacement)?;
        let end = s.sel.drag.end.clone();
        let start = Pos { off: end.off.saturating_sub(replacement.len()), ..end.clone() };
        s.doc.format_range(&start, &end, &|props| target.style(props))?;
        finish_insertion(s, end);
    } else {
        if display.is_some_and(|display| !display.is_empty() && single_line_text(s) != Some(display) && s.selected_text() != display) {
            warning = Some("The link uses the selected text as its label.");
        }
        let (start, end) = s.sel.ordered();
        s.doc.format_range(&start, &end, &|props| target.style(props))?;
    }
    let mut result = sel_result(s)?;
    if let Some(message) = warning {
        s.status = message.into();
        result["warning"] = json!(message);
    }
    Ok(result)
}

fn finish_insertion(s: &mut Session, pos: Pos) {
    s.sel = Selection::caret(pos);
    s.pending = Some(CharProps::default());
}

fn single_line_text(s: &Session) -> Option<&str> {
    let (start, end) = s.sel.ordered();
    if start.story != end.story || start.path != end.path || s.column_segments().is_some_and(|segments| !segments.is_empty()) {
        return None;
    }
    s.doc.para_at(&start)?.text.get(start.off..end.off).filter(|text| !text.contains(BREAKS_OR_OBJECT))
}

/// Whether the selection can be represented in a link dialog's text field.
pub fn selection_is_one_line(s: &Session) -> bool {
    single_line_text(s).is_some()
}

fn can_replace_selection(s: &Session, proposed: &str) -> bool {
    if proposed.is_empty() || proposed.len() > MAX_ADDRESS_BYTES || proposed.contains(BREAKS_OR_OBJECT) {
        return false;
    }
    let Some(existing) = single_line_text(s) else { return false };
    if existing == proposed {
        return false;
    }
    let (start, end) = s.sel.ordered();
    // Field results are owned by their fields, even when the selected text has no marker itself.
    !s.doc.field_ranges(start.story).iter().any(|field| field.start < end && start <= field.end)
}

pub fn bookmark_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    (first == '_' || first.is_alphabetic())
        && chars.enumerate().all(|(index, c)| index < BOOKMARK_NAME_CHARS - 1 && (c == '_' || c.is_alphanumeric()))
}

fn bookmark_start(doc: &Document, name: &str) -> Option<Pos> {
    let story = StoryRef::Body;
    for path in doc.para_paths(story) {
        let Some(paragraph) = doc.para(story, &path).filter(|p| !p.objects.is_empty()) else { continue };
        if let Some((offset, _)) =
            paragraph.objects_with_offsets().find(|(_, item)| matches!(item, InlineObject::BookmarkStart { name: existing } if existing == name))
        {
            return Some(Pos::new(story, path, offset));
        }
    }
    None
}

pub fn bookmark_range(doc: &Document, name: &str) -> Option<(Pos, Pos)> {
    let start = bookmark_start(doc, name)?;
    Some(bookmark_span(doc, name, &start))
}

/// Locate the end mark following the given start, within its story.
pub fn bookmark_span(doc: &Document, name: &str, start: &Pos) -> (Pos, Pos) {
    let following_start = Pos { off: start.off.saturating_add(MARK_LEN), ..start.clone() };
    if let Some(off) = doc.para_at(start).and_then(|p| bookmark_end_in_paragraph(p, name, Some(start.off))) {
        return (following_start, Pos { off, ..start.clone() });
    }
    let paths = doc.para_paths(start.story);
    let end = paths.binary_search(&start.path).ok().and_then(|index| {
        paths.into_iter().skip(index + 1).find_map(|path| {
            let off = bookmark_end_in_paragraph(doc.para(start.story, &path)?, name, None)?;
            Some(Pos::new(start.story, path, off))
        })
    });
    let end = end.unwrap_or_else(|| following_start.clone());
    (following_start, end)
}

pub(crate) fn bookmark_end_in_paragraph(para: &Paragraph, name: &str, after: Option<usize>) -> Option<usize> {
    for (offset, item) in para.objects_with_offsets() {
        if after.is_some_and(|from| offset <= from) {
            continue;
        }
        if let InlineObject::BookmarkEnd { name: label } = item
            && name == label
        {
            return Some(offset);
        }
    }
    None
}

struct BookmarkEdit {
    story: StoryRef,
    path: Path,
    markers: Vec<(usize, usize)>,
}

fn bookmark_edits(doc: &Document, name: &str) -> (bool, Vec<BookmarkEdit>) {
    let mut exists = false;
    let mut edits = Vec::new();
    for story in std::iter::once(StoryRef::Body).chain(doc.parts.keys().map(|&id| StoryRef::part(id))) {
        for path in doc.para_paths(story) {
            let Some(paragraph) = doc.para(story, &path).filter(|p| !p.objects.is_empty()) else { continue };
            let markers: Vec<_> = paragraph
                .objects_with_offsets()
                .enumerate()
                .filter_map(|(index, (offset, item))| match item {
                    InlineObject::BookmarkStart { name: existing } if existing == name => {
                        exists = true;
                        Some((offset, index))
                    }
                    InlineObject::BookmarkEnd { name: existing } if existing == name => Some((offset, index)),
                    _ => None,
                })
                .collect();
            if !markers.is_empty() {
                edits.push(BookmarkEdit { story, path, markers });
            }
        }
    }
    (exists, edits)
}

fn remove_markers(paragraph: &mut Paragraph, edits: &[(usize, usize)]) -> Result<(), CmdError> {
    if let [(offset, _)] = edits {
        return Ok(paragraph.delete(*offset, offset + MARK_LEN)?);
    }
    let empty_mark = (paragraph.len() == edits.len().saturating_mul(MARK_LEN)).then(|| paragraph.props_of_char(0).clone());
    let mut original_index = 0;
    let mut removed = edits.iter().peekable();
    paragraph.objects.retain(|_| {
        let drop = removed.next_if(|(_, index)| *index == original_index).is_some();
        original_index += 1;
        !drop
    });
    let mut original_offset = 0;
    let mut removed = edits.iter().peekable();
    paragraph.text.retain(|scalar| {
        let drop = removed.next_if(|(offset, _)| *offset == original_offset).is_some();
        original_offset += scalar.len_utf8();
        !drop
    });
    let mut original_end: usize = 0;
    let mut removed = edits.iter().peekable();
    for run in &mut paragraph.runs {
        original_end = original_end.saturating_add(run.len);
        while removed.next_if(|(offset, _)| *offset < original_end).is_some() {
            run.len = run.len.saturating_sub(MARK_LEN);
        }
    }
    if let Some(mut formatting) = empty_mark {
        // Repeated deletion would leave the first marker's formatting on the paragraph mark.
        formatting.ins = paragraph.mark.ins;
        formatting.del = paragraph.mark.del;
        formatting.fmt_change = paragraph.mark.fmt_change.take();
        paragraph.mark = formatting;
    }
    paragraph.normalize();
    paragraph.touch();
    Ok(())
}

fn apply_bookmark_edits(s: &mut Session, edits: &[BookmarkEdit]) -> Result<(), CmdError> {
    for edit in edits {
        let paragraph = s.doc.para_mut(edit.story, &edit.path)?;
        remove_markers(paragraph, &edit.markers)?;
        for endpoint in [&mut s.sel.drag.start, &mut s.sel.drag.end] {
            if endpoint.story == edit.story && endpoint.path == edit.path {
                let count = edit.markers.partition_point(|(offset, _)| *offset < endpoint.off);
                endpoint.off = endpoint.off.saturating_sub(count * MARK_LEN);
            }
        }
    }
    s.clamp_selection();
    Ok(())
}

pub(super) fn delete_bookmark(s: &mut Session, params: &Value) -> CmdResult {
    let name = p::req_str(params, "name")?.trim();
    let (exists, edits) = bookmark_edits(&s.doc, name);
    if !exists {
        return Err(CmdError::Params(format!("The bookmark named `{name}` was not found.")));
    }
    apply_bookmark_edits(s, &edits)?;
    sel_result(s)
}

pub(super) fn bookmark(s: &mut Session, params: &Value) -> CmdResult {
    let label = p::req_str(params, "name")?.trim();
    if !bookmark_name_ok(label) {
        return Err(CmdError::Params("Start a bookmark name with a letter or underscore. Use up to 40 letters, digits and underscores.".into()));
    }
    let (_, previous) = bookmark_edits(&s.doc, label);
    apply_bookmark_edits(s, &previous)?;
    let (begin, end) = s.sel.ordered();
    let boundaries = [(end, InlineObject::BookmarkEnd { name: label.into() }), (begin, InlineObject::BookmarkStart { name: label.into() })];
    let props = CharProps::default();
    for (pos, marker) in boundaries {
        s.doc.insert_object(&pos, marker, &props)?;
    }
    sel_result(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_an_external_link_drops_its_old_target_metadata() {
        let mut properties = CharProps {
            link: Some("https://example.org".into()),
            link_target_frame: Some(std::sync::Arc::new("_blank".into())),
            link_tooltip: Some("Old title".into()),
            link_location: Some("Old section".into()),
            ..Default::default()
        };
        let same = Destination { address: "https://example.org".into(), label: "Report".into() };
        same.style(&mut properties);
        assert!(properties.link_target_frame.is_some());
        Destination { address: "#summary".into(), label: "Summary".into() }.style(&mut properties);
        assert_eq!(properties.link.as_deref(), Some("#summary"));
        assert!(properties.link_target_frame.is_none());
        assert!(properties.link_tooltip.is_none());
        assert!(properties.link_location.is_none());
    }
}
