use std::collections::HashSet;

use serde_json::Value;
use skaf_docs_model::{
    Document, InlineObject, Pos, StoryRef,
    control::{ControlRange, walk_controls},
};

use super::{MARKER, p};
use crate::{CmdError, Session};

pub(super) fn allocate_id(doc: &Document, count: usize) -> i64 {
    let mut used = HashSet::new();
    for blocks in std::iter::once(&doc.body).chain(doc.parts.values().map(|part| &part.blocks)) {
        walk_controls(blocks, &mut |control| {
            if let Some(id) = control.id {
                used.insert(id);
            }
        });
    }
    let mut current = 1_000_000 + used.len() as i64;
    while (0..count).any(|distance| used.contains(&(current + distance as i64))) {
        current += 1;
    }
    current
}

pub(super) fn target(editor: &Session, args: &Value) -> Result<ControlRange, CmdError> {
    if let Some(name) = p::str(args, "control") {
        let local = editor.sel.drag.end.story;
        let fallback = (local != StoryRef::Body).then_some(StoryRef::Body);
        return [Some(local), fallback]
            .into_iter()
            .flatten()
            .find_map(|story| {
                editor
                    .doc
                    .control_ranges(story)
                    .into_iter()
                    .filter(|range| [range.control.tag.as_str(), range.control.title.as_str()].contains(&name))
                    .min_by(|left, right| left.start.cmp(&right.start))
            })
            .ok_or_else(|| CmdError::Failed(format!("The content control named {name:?} was not found.")));
    }
    let position = args.get("at").and_then(crate::cmd::parse_pos);
    let at = position.as_ref().unwrap_or(&editor.sel.drag.end);
    if let Some(selected) = editor.doc.control_at(at) {
        return Ok(selected);
    }

    let lookup_adjacent = || {
        let para = editor.doc.para_at(at)?;
        if matches!(para.object_at(at.off), Some(InlineObject::ControlStart { .. })) {
            return editor.doc.control_at(&Pos { off: at.off + MARKER, ..at.clone() });
        }
        let previous = at.off.checked_sub(MARKER)?;
        if matches!(para.object_at(previous), Some(InlineObject::ControlEnd)) {
            return editor.doc.control_at(&Pos { off: previous, ..at.clone() });
        }
        None
    };
    lookup_adjacent().ok_or_else(|| CmdError::Disabled("Place the selection within a content control.".into()))
}
