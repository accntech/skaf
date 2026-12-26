//! Revision commands. The index describes live changes and the decision pass
//! edits their original ranges before pruning unreferenced history.
use super::{CmdResult, Selection, Session, Value, fmt_revisions, json, pos_json, sel_result};
use skaf_docs_model::{Document, Path, Pos, StoryRef};

mod balloons;
mod history;
mod index;
mod options;
mod resolve;

pub use balloons::{DELETION_TEXT_CHARS, DeletionBalloon, deletion_balloons, has_deletions};
pub use index::{format_changes, has_format_changes, move_changes};
pub use options::tracking_json;
pub(super) use resolve::{resolve_all_then, resolve_sel_then};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Table,
    Row,
    Cell,
    Merge,
    FinalSection,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReviewTarget {
    document: u64,
    selection: Selection,
    style_key: Option<String>,
    revision: u32,
    pub(crate) scope: Option<Scope>,
}

impl ReviewTarget {
    fn active(&self, editor: &Session) -> bool {
        self.document == editor.document_id() && self.selection == editor.sel
    }

    fn identifies(&self, entry: &index::Entry) -> bool {
        self.revision == entry.revision
            && self.style_key == entry.style
            && self.scope == entry.scope
            && (self.style_key.is_some() || self.selection.drag.start == entry.start)
    }
}

fn set_selection(editor: &mut Session, entry: index::Entry) {
    let selection = Selection::new(entry.start, entry.end);
    editor.review_target = (entry.scope.is_some() || entry.style.is_some()).then(|| ReviewTarget {
        document: editor.document_id(),
        selection: selection.clone(),
        revision: entry.revision,
        style_key: entry.style,
        scope: entry.scope,
    });
    editor.sel = selection;
}

pub(super) fn nav_change(editor: &mut Session, direction: i32) -> CmdResult {
    let entries = index::entries(editor, false);
    let forward = direction > 0;
    let current = editor.review_target.as_ref().filter(|target| target.active(editor));
    let current_order = current.and_then(|target| entries.iter().position(|entry| target.identifies(entry)));
    let (left, right) = editor.sel.ordered();
    let select = current_order
        .and_then(|order| if forward { order.checked_add(1).filter(|&i| i < entries.len()) } else { order.checked_sub(1) })
        .or_else(|| {
            if forward {
                entries.iter().position(|entry| entry.start >= right && (entry.start > left || entry.end > right)).or(Some(0))
            } else {
                entries
                    .iter()
                    .rposition(|entry| entry.end <= left && (entry.end < right || entry.start < left))
                    .or_else(|| entries.len().checked_sub(1))
            }
        });
    if let Some(entry) = select.and_then(|i| entries.into_iter().nth(i)) {
        set_selection(editor, entry);
    }
    sel_result(editor)
}

fn next_or_current(editor: &mut Session, advance: bool) -> CmdResult {
    if advance {
        let mut entries = index::entries(editor, false);
        let (left, _) = editor.sel.ordered();
        let i = entries.iter().position(|entry| entry.start >= left).unwrap_or(0);
        if i < entries.len() {
            set_selection(editor, entries.swap_remove(i));
        }
    }
    sel_result(editor)
}

pub(super) fn list_changes(editor: &mut Session, _: &Value) -> CmdResult {
    let records = index::entries(editor, true).into_iter().map(|entry| {
        let revision = editor.doc.revisions.get(entry.revision as usize);
        let mut item = json!({
            "kind": entry.kind.name(),
            "start": pos_json(&entry.start),
            "end": pos_json(&entry.end),
            "text": editor.doc.copy_range(&entry.start, &entry.end).plain_text(),
            "author": revision.map(|record| &record.author),
            "date": revision.map(|record| record.instant().to_string()),
        });
        let description = match entry.kind {
            index::Kind::Format => {
                let label = fmt_revisions::describe(&entry.properties);
                item["props"] = Value::Array(entry.properties);
                Some(label)
            }
            index::Kind::Merge => Some("Merged cells".into()),
            index::Kind::Split => Some("Split cells".into()),
            index::Kind::MoveSource | index::Kind::MoveDestination => revision.and_then(|record| record.move_name.as_ref()).map(|name| {
                item["move"] = json!(name);
                if entry.kind == index::Kind::MoveSource { "Moved from" } else { "Moved to" }.into()
            }),
            _ => None,
        };
        if let Some(description) = description {
            item["description"] = Value::String(description);
        }
        item
    });
    Ok(Value::Array(records.collect()))
}

pub(super) fn tracking_options(editor: &mut Session, args: &Value) -> CmdResult {
    options::update(editor, args)
}

fn position(story: StoryRef, path: &[u32], byte: usize) -> Pos {
    Pos::new(story, Path(path.to_vec()), byte)
}

fn after(doc: &Document, start: &Pos) -> Pos {
    let next = start.path.with_last(start.path.last().saturating_add(1));
    if doc.para(start.story, &next).is_some() { Pos::new(start.story, next, 0) } else { start.clone() }
}
