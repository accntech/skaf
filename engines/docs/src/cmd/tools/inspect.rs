//! Inspect the current document and remove selected categories of information.
//! Reports retain a limited preview. Deletion always visits the full document.
use crate::{CmdError, CmdResult, Session};
use serde_json::{Value, json};
use skaf_docs_model::{Block, Blocks, Document, InlineObject, Paragraph, PartKind, Path, Pos, StoryRef};
use std::{collections::BTreeSet, ops::Range};

const PREVIEW: usize = 1000;
const NOTE_CHARS: usize = 1000;

pub(super) fn accessibility(editor: &mut Session, _: &Value) -> CmdResult {
    let findings = crate::cmd::accessibility::check(&editor.doc);
    let issues = findings.as_slice();
    #[derive(serde::Serialize)]
    struct Report<'a, T> {
        issues: &'a [T],
        ok: bool,
    }
    let report = Report { issues, ok: issues.is_empty() };
    serde_json::to_value(report).map_err(|error| CmdError::Failed(error.to_string()))
}

pub(super) fn inspect_doc(editor: &mut Session, request: &Value) -> CmdResult {
    let categories: Vec<_> = request["remove"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if editor.doc.settings.track_changes && !categories.is_empty() {
        return Err(CmdError::Disabled("Turn off change tracking before removing the content.".into()));
    }
    let before = Inspection::read(&editor.doc).report(&editor.doc);
    let mut notes = Vec::new();
    let mut cleaned = false;
    for &category in &categories {
        match category {
            "hidden" => {
                cleaned = true;
                // Other commands may already have changed the document. Never
                // apply offsets retained from the original inspection.
                remove_hidden(&mut editor.doc, &mut notes)?;
            }
            "properties" => {
                let metadata = &mut editor.doc.core;
                let title = std::mem::take(&mut metadata.title);
                *metadata = Default::default();
                metadata.title = title;
            }
            "comments" => {
                editor.run("review.deleteComment", &json!({"all":true}))?;
            }
            "headers" => {
                for command in ["insert.removeHeader", "insert.removeFooter"] {
                    editor.run(command, &json!({}))?;
                }
            }
            "revisions" => {
                editor.run("review.acceptAll", &json!({}))?;
            }
            _ => (),
        }
    }
    editor.clamp_selection();
    let mut remaining = Vec::new();
    if cleaned {
        let scan = Inspection::read(&editor.doc);
        remaining = scan.examples;
        remaining.extend(scan.warnings);
    }
    let mut response = json!({"removed":categories});
    response["found"] = before;
    response["residual"] = Value::Array(remaining);
    response["removedNotes"] = Value::Array(notes);
    Ok(response)
}

fn stories(doc: &Document) -> impl Iterator<Item = StoryRef> + '_ {
    std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part))
}

fn label(doc: &Document, story: StoryRef) -> &'static str {
    let StoryRef(Some(key)) = story else { return "body" };
    let Some(part) = doc.parts.get(&key) else { return "unknown" };
    match part.kind {
        PartKind::Comment => "comment",
        PartKind::TextBox => "textBox",
        PartKind::Endnote => "endnote",
        PartKind::Footnote => "footnote",
        PartKind::Header => "header",
        PartKind::Footer => "footer",
    }
}

#[derive(Default)]
struct Inspection {
    revisions: usize,
    hidden: usize,
    examples: Vec<Value>,
    warnings: Vec<Value>,
}

impl Inspection {
    fn report(self, doc: &Document) -> Value {
        let headers = doc.parts.values().filter(|part| matches!(part.kind, PartKind::Footer | PartKind::Header)).count();
        let mut summary = json!({
            "headers":headers, "comments":doc.comments.len(), "revisions":self.revisions,
            "properties":!(doc.core.creator.is_empty() && doc.core.last_modified_by.is_empty()),
            "hiddenCount":self.hidden, "truncated":self.hidden > self.examples.len(),
            "hiddenText": self.hidden > 0,
        });
        summary["hidden"] = Value::Array(self.examples);
        summary["unsupported"] = Value::Array(self.warnings);
        summary
    }

    fn read(doc: &Document) -> Self {
        let mut result = Self::default();
        for story in stories(doc) {
            let kind = label(doc, story);
            for path in doc.para_paths(story) {
                let Some(para) = doc.para(story, &path) else { continue };
                if story == StoryRef::Body && para.runs.iter().any(|r| r.props.del.is_some() || r.props.ins.is_some()) {
                    result.revisions += 1;
                }
                spans(doc, story, &path, para, |range, _| {
                    result.hidden += 1;
                    if result.examples.len() < PREVIEW {
                        let text = para.text.get(range).unwrap_or_default();
                        result.examples.push(match story {
                            StoryRef::Body => json!({"text":text,"story":kind}),
                            StoryRef(Some(id)) => json!({"text":text,"part":id,"story":kind}),
                        });
                    }
                });
                if para.objects.is_empty() {
                    continue;
                }
                for (offset, object) in para.objects_with_offsets() {
                    let InlineObject::Opaque { format, xml, .. } = object else { continue };
                    if xml.contains("vanish") && !doc.styles.resolve_char(para.props.style.as_deref(), para.props_of_char(offset)).hidden {
                        result.warnings.push(json!({
                            "format": format, "object":"opaque", "story":kind,
                            "reason":"An object retained from the source file contains hidden text."
                        }));
                    }
                }
            }
            if let Some(body) = doc.story(story) {
                result.check_tables(doc, kind, body, 0);
            }
        }
        result
    }

    fn check_tables(&mut self, doc: &Document, kind: &str, blocks: &Blocks, depth: usize) {
        if depth > 32 {
            return;
        }
        for block in blocks {
            let Some(table) = block.as_table() else { continue };
            if let Some(id) = table.props.style.as_deref()
                && let Some(style) = doc.styles.table_style(id)
            {
                let regions = &style.parts;
                let styles = [
                    &style.text.run,
                    &regions.header_chr,
                    &regions.total_chr,
                    &regions.first_col_chr,
                    &regions.last_col_chr,
                    &regions.band_chr,
                    &regions.col_band_chr,
                ];
                if styles.into_iter().any(|item| item.hidden == Some(true)) {
                    self.warnings.push(json!({"style":id, "story":kind, "object":"table",
                        "reason":"The inspector skips text hidden by a table style."}));
                }
            }
            for cell in table.rows.iter().flat_map(|row| &row.cells) {
                self.check_tables(doc, kind, &cell.blocks, depth + 1);
            }
        }
    }
}

fn is_boundary(object: &InlineObject) -> bool {
    matches!(object, InlineObject::ControlEnd | InlineObject::ControlStart { .. })
}

// A final paragraph, section boundary or separator between adjacent tables
// must survive even if all its text can be cleared.
fn can_drop(doc: &Document, story: StoryRef, path: &Path, para: &Paragraph) -> bool {
    if para.section.is_some() || para.objects_with_offsets().any(|(_, obj)| is_boundary(obj)) {
        return false;
    }
    let Some(blocks) = doc.container(story, path) else { return false };
    let at = path.last();
    let Some(next) = blocks.get(at.saturating_add(1)) else { return false };
    let table = |block: &std::sync::Arc<Block>| block.as_table().is_some();
    !table(next) || !at.checked_sub(1).and_then(|i| blocks.get(i)).is_some_and(table)
}

// Coalesce hidden runs as they arrive. A whole paragraph can be decided at
// its mark, because no earlier group could have ended without a visible run.
fn spans(doc: &Document, story: StoryRef, path: &Path, para: &Paragraph, mut visit: impl FnMut(Range<usize>, bool)) {
    let style = para.props.style.as_deref();
    let mut objects = para.objects_with_offsets().peekable();
    let mut publish = |range: Range<usize>, drop: bool| {
        let Some(text) = para.text.get(range.clone()) else { return };
        let mut visible = drop || text.chars().any(|ch| ch != '\u{fffc}');
        if !visible && !text.is_empty() {
            while let Some((off, obj)) = objects.next_if(|(off, _)| *off < range.end) {
                visible |= off >= range.start && !obj.is_marker();
            }
        }
        if visible {
            visit(range, drop);
        }
    };
    let mut start = None;
    let mut whole = true;
    for (interval, properties) in para.run_ranges() {
        if interval.is_empty() {
            continue;
        }
        if doc.styles.resolve_char(style, properties).hidden {
            start.get_or_insert(interval.start);
        } else {
            whole = false;
            if let Some(from) = start.take() {
                publish(from..interval.start, false);
            }
        }
    }
    if whole && doc.styles.resolve_char(style, &para.mark).hidden {
        publish(0..para.len(), can_drop(doc, story, path, para));
    } else if let Some(from) = start {
        publish(from..para.len(), false);
    }
}

fn remove_hidden(doc: &mut Document, notes: &mut Vec<Value>) -> Result<(), CmdError> {
    let mut candidates = BTreeSet::new();
    let order: Vec<_> = stories(doc).collect();
    let mut cuts = Vec::new();
    for &story in order.iter().rev() {
        for path in doc.para_paths(story).into_iter().rev() {
            let Some(para) = doc.para(story, &path) else { continue };
            let mut erase = false;
            spans(doc, story, &path, para, |range, drop| {
                erase |= drop;
                cuts.push((range, false));
            });
            if cuts.is_empty() {
                continue;
            }
            // Join two ordered lists rather than searching the paragraph for
            // each note reference and each control boundary separately.
            if !para.objects.is_empty() {
                let mut objects = para.objects_with_offsets().peekable();
                for (range, controlled) in &mut cuts {
                    while let Some((off, obj)) = objects.next_if(|(off, _)| *off < range.end) {
                        if off < range.start {
                            continue;
                        }
                        *controlled |= is_boundary(obj);
                        if let InlineObject::NoteRef { id, .. } = obj {
                            candidates.insert(*id);
                        }
                    }
                }
            }
            if erase {
                doc.container_mut(story, &path)?.remove(path.last());
                cuts.clear();
                continue;
            }
            while let Some((range, controlled)) = cuts.pop() {
                if controlled {
                    let pos = |off| Pos::new(story, path.clone(), off);
                    doc.delete_range(&pos(range.start), &pos(range.end))?;
                } else {
                    doc.para_mut(story, &path)?.delete(range.start, range.end)?;
                }
            }
        }
    }

    // A note referenced from another story remains live. Its own self
    // reference is just the number shown next to the note.
    for story in order {
        if candidates.is_empty() {
            return Ok(());
        }
        for path in doc.para_paths(story) {
            let Some(para) = doc.para(story, &path) else { continue };
            for (_, obj) in para.objects_with_offsets() {
                if let InlineObject::NoteRef { id, .. } = obj
                    && story != StoryRef::part(*id)
                {
                    candidates.remove(id);
                }
            }
        }
    }
    for id in candidates {
        if !doc.parts.get(&id).is_some_and(|part| matches!(part.kind, PartKind::Endnote | PartKind::Footnote)) {
            continue;
        }
        if notes.len() < PREVIEW {
            let story = StoryRef::part(id);
            let mut text = doc.plain_text(story);
            text.retain(|ch| ch != '\u{fffc}');
            let preview = text.trim();
            let end = preview.char_indices().nth(NOTE_CHARS).map_or(preview.len(), |(off, _)| off);
            notes.push(json!({"text":&preview[..end], "part":id, "kind":label(doc,story)}));
        }
        doc.parts.remove(&id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_keeps_live_notes_and_reports_orphans_once() {
        for shared in [false, true] {
            let mut editor = Session::new(Document::from_text("Reference"));
            let text = "水".repeat(NOTE_CHARS + 3);
            let id = editor.run("references.footnote", &json!({"text":text})).unwrap()["id"].as_u64().unwrap() as u32;
            let para = editor.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
            let (offset, reference) = para.objects_with_offsets().next().map(|(off, obj)| (off, obj.clone())).unwrap();
            para.format(offset, offset + '\u{fffc}'.len_utf8(), &|style| style.hidden = Some(true)).unwrap();
            if shared {
                para.push_object(reference, &Default::default());
            }
            let result = editor.run("file.inspect", &json!({"remove":["hidden","hidden"]})).unwrap();
            assert_eq!(result["found"]["hiddenCount"], 1);
            assert_eq!(result["residual"], json!([]));
            assert_eq!(editor.doc.parts.contains_key(&id), shared);
            let deleted = result["removedNotes"].as_array().unwrap();
            if shared {
                assert!(deleted.is_empty());
            } else {
                assert_eq!(deleted.len(), 1);
                assert_eq!(deleted[0]["part"], id);
                assert_eq!(deleted[0]["text"], "水".repeat(NOTE_CHARS));
            }
        }
    }
}
