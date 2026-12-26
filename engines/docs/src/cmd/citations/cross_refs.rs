//! Locate reference targets and anchor inserted fields to their text.

use std::collections::HashSet;

use super::{CharProps, CmdError, CmdResult, Document, InlineObject, Paragraph, Pos, Selection, Session, StoryRef, Value, delete_selection, json, p};
use crate::cmd::references::{bookmark_text, page_label};
use skaf_docs_model::para::OBJ;

const MARK_BYTES: usize = OBJ.len_utf8();

fn matching_target(doc: &Document, category: &str, target: &str) -> Result<(String, Pos), CmdError> {
    let matches = |text: &str| text.starts_with(target);
    let found = if category == "bookmark" {
        doc.bookmarks().into_iter().find(|(name, _)| matches(name))
    } else {
        body_targets(doc, category).find(|(text, _)| matches(text))
    };
    found.ok_or_else(|| CmdError::Params(format!("no {category} `{target}`")))
}

pub(super) fn cross_ref(session: &mut Session, params: &Value) -> CmdResult {
    let category = p::str(params, "to").unwrap_or("heading");
    let Some(target) = p::str(params, "target") else {
        return Ok(Value::Array(ref_targets(session, category).into_iter().map(|(text, _)| Value::String(text)).collect()));
    };
    let (text, target_pos) = matching_target(&session.doc, category, target)?;
    let mode = p::str(params, "show").unwrap_or("text");
    let result = match mode {
        "page" => {
            let after_breaks = Pos { off: leading_breaks(&session.doc, &target_pos), ..target_pos.clone() };
            page_label(session, &after_breaks)
        }
        "number" => text.split_once(':').map_or(text.as_str(), |(number, _)| number).trim().to_owned(),
        "aboveBelow" => if target_pos < session.sel.drag.end { "above" } else { "below" }.into(),
        _ if category == "bookmark" => bookmark_text(&session.doc, &text).unwrap_or_default(),
        _ => text.clone(),
    };

    let typing = session.typing_props();
    let inserted_at = delete_selection(session)?;
    let (anchor, field_pos) = if category == "bookmark" {
        (text, inserted_at)
    } else {
        let (_, shifted) = matching_target(&session.doc, category, target)?;
        ensure_bookmark(&mut session.doc, &shifted, inserted_at, mode == "number")?
    };
    let name = if mode == "page" { "PAGEREF" } else { "REF" };
    let field = InlineObject::Field {
        instr: format!(r"{name} {anchor} \h"),
        result: result.clone(),
        code: false,
        locked: false,
        dirty: false,
        form: String::new(),
    };
    session.sel = Selection::caret(session.doc.insert_object(&field_pos, field, &typing)?);
    Ok(json!({"inserted": result}))
}

fn label_fragment(fragment: Option<&str>) -> Option<String> {
    let segment = fragment?;
    let visible = if segment.contains(OBJ) { segment.replace(OBJ, "") } else { segment.to_owned() };
    let trimmed = visible.trim();
    trimmed.chars().any(char::is_alphanumeric).then(|| trimmed.to_owned())
}

pub(super) fn caption_label(para: &Paragraph, displayed: &str) -> Option<String> {
    let mut earliest = None;
    let mut previous_end = 0;
    for (offset, object) in para.objects_with_offsets() {
        let InlineObject::Field { instr, .. } = object else { continue };
        let before_fields = *earliest.get_or_insert(offset);
        let mut words = instr.split_whitespace();
        if words.next().is_some_and(|name| name.eq_ignore_ascii_case("SEQ")) {
            let candidate = label_fragment(para.text.get(..before_fields))
                .or_else(|| label_fragment(para.text.get(previous_end..offset)))
                .or_else(|| words.next().map(|identifier| identifier.replace('_', " ")))?;
            return (candidate.chars().take(41).count() <= 40).then_some(candidate);
        }
        previous_end = offset + MARK_BYTES;
    }
    let label = displayed.get(..displayed.find(|c: char| c.is_ascii_digit())?)?.trim();
    (!label.is_empty() && label.chars().take(41).count() <= 40).then(|| label.to_owned())
}

pub(super) fn is_caption(doc: &Document, para: &Paragraph) -> bool {
    let Some(id) = para.props.style.as_deref() else { return false };
    id == "Caption" || doc.styles.chain(id).iter().any(|style| style.id == "Caption")
}

fn body_paragraphs(doc: &Document) -> impl Iterator<Item = (&Paragraph, Pos)> {
    doc.para_paths(StoryRef::Body).into_iter().filter_map(move |path| {
        let para = doc.para(StoryRef::Body, &path)?;
        Some((para, Pos::new(StoryRef::Body, path, 0)))
    })
}

pub fn caption_labels(session: &Session) -> Vec<String> {
    let doc = &session.doc;
    let mut seen = HashSet::new();
    body_paragraphs(doc)
        .filter(|(para, _)| is_caption(doc, para))
        .filter_map(|(para, _)| caption_label(para, &para.plain_text()))
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

fn body_targets<'a>(doc: &'a Document, category: &'a str) -> impl Iterator<Item = (String, Pos)> + 'a {
    let custom = category.strip_prefix("label:");
    let builtin = match category {
        "figure" => Some("Figure"),
        "table" => Some("Table"),
        "equation" => Some("Equation"),
        _ => None,
    };
    body_paragraphs(doc).filter_map(move |(para, position)| {
        if custom.is_some() || builtin.is_some() {
            if custom == Some("") || !is_caption(doc, para) {
                return None;
            }
            let displayed = para.plain_text();
            let recognized =
                if let Some(label) = builtin { displayed.starts_with(label) } else { caption_label(para, &displayed).as_deref() == custom };
            recognized.then_some((displayed, position))
        } else {
            doc.styles.resolve_para(&para.props).outline_level?;
            let displayed = para.plain_text();
            let trimmed = displayed.trim();
            (!trimmed.is_empty()).then(|| (trimmed.to_owned(), position))
        }
    })
}

pub fn ref_targets(session: &Session, category: &str) -> Vec<(String, Pos)> {
    if category == "bookmark" { session.doc.bookmarks() } else { body_targets(&session.doc, category).collect() }
}

pub(crate) fn leading_breaks(doc: &Document, position: &Pos) -> usize {
    let Some(para) = doc.para(position.story, &position.path) else { return 0 };
    let mut marks = para.objects.iter();
    let mut end = 0;
    for (offset, ch) in para.text.char_indices() {
        match ch {
            '\u{000c}' => end = offset + ch.len_utf8(),
            OBJ if matches!(marks.next(), Some(InlineObject::BookmarkStart { .. } | InlineObject::BookmarkEnd { .. })) => (),
            _ => break,
        }
    }
    end
}

fn reuse_reference(para: &Paragraph, start: usize, number_only: bool) -> Option<&str> {
    for offset in [start, 0] {
        let Some(InlineObject::BookmarkStart { name }) = para.object_at(offset) else { continue };
        if name.starts_with("_Ref")
            && para.objects_with_offsets().any(|(offset, object)| {
                let closing_mark = matches!(object, InlineObject::BookmarkEnd { name: end } if end == name);
                closing_mark
                    && para.text.get(offset + MARK_BYTES..).is_some_and(|tail| if number_only { tail.starts_with(':') } else { tail.is_empty() })
            })
        {
            return Some(name);
        }
    }
    None
}

fn ensure_bookmark(doc: &mut Document, target: &Pos, mut cursor: Pos, number_only: bool) -> Result<(String, Pos), CmdError> {
    let para = doc.para_at(target).ok_or_else(|| CmdError::Params("The referenced target has been removed.".into()))?;
    let end = (if number_only { para.text.find(':') } else { None }).unwrap_or_else(|| para.len());
    let start = leading_breaks(doc, target).min(end);
    if let Some(existing) = reuse_reference(para, start, number_only) {
        return Ok((existing.to_owned(), cursor));
    }

    let latest = doc.bookmarks().iter().filter_map(|(name, _)| name.strip_prefix("_Ref")?.parse::<u64>().ok()).max().unwrap_or(0);
    let counter = latest.saturating_add(1);
    let name = format!("_Ref{counter:09}");
    let style = CharProps::default();
    for (off, marker) in [(end, InlineObject::BookmarkEnd { name: name.clone() }), (start, InlineObject::BookmarkStart { name: name.clone() })] {
        doc.insert_object(&Pos { off, ..target.clone() }, marker, &style)?;
    }
    if cursor.story == target.story && cursor.path == target.path {
        let markers_before = if cursor.off >= end { 2 } else { usize::from(cursor.off > start) };
        cursor.off = cursor.off.saturating_add(markers_before * MARK_BYTES);
    }
    Ok((name, cursor))
}
