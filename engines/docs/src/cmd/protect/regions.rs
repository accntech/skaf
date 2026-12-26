//! Permission markers are stored in the text. Selection offsets must account
//! for their UTF-8 width even when the markers have no visible width.
use super::{Mode, enforced};
use crate::{CmdError, Selection, Session};
use skaf_docs_model::{Document, InlineObject, Path, PermRange, Pos, StoryRef, para::OBJ, props::CharProps};
use std::collections::HashSet;

const WIDTH: usize = OBJ.len_utf8();

pub(super) fn stories(doc: &Document) -> impl Iterator<Item = StoryRef> + '_ {
    std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part))
}

pub(super) fn editable_by(range: &PermRange, author: &str) -> bool {
    range.everyone() || named(&range.audience.editor, author)
}

fn named(editor: &str, author: &str) -> bool {
    !editor.is_empty() && editor.eq_ignore_ascii_case(author.trim())
}

pub(super) fn has_permission(editor: &Session) -> bool {
    stories(&editor.doc).any(|story| {
        editor.doc.any_paragraph(story, |para| {
            para.objects_with_offsets().any(|(_, object)| match object {
                InlineObject::PermStart { group, editor: person, .. } => group.eq_ignore_ascii_case("everyone") || named(person, &editor.author),
                _ => false,
            })
        })
    })
}

pub(super) fn permitted(editor: &Session) -> impl Iterator<Item = PermRange> + '_ {
    editor.doc.perm_ranges().into_iter().filter(|range| editable_by(range, &editor.author))
}

pub(super) fn update(editor: &mut Session, action: &str) -> Result<(), CmdError> {
    if enforced(&editor.doc) {
        return Err(CmdError::Disabled("To change the exceptions, first stop protection.".into()));
    }
    match action {
        "add" => grant(editor),
        "remove" | "removeAll" => revoke(editor, action == "removeAll"),
        _ => Err(CmdError::Params("Choose add, remove or removeAll for `exception`.".into())),
    }
}

fn free_id(doc: &Document) -> Result<u32, CmdError> {
    let mut highest = None;
    let markers = |visit: &mut dyn FnMut(u32)| {
        for story in stories(doc) {
            doc.visit_paragraphs(story, |_, para| {
                for object in &para.objects {
                    if let InlineObject::PermStart { id, .. } | InlineObject::PermEnd { id } = object {
                        visit(*id);
                    }
                }
            });
        }
    };
    markers(&mut |id| highest = highest.max(Some(id)));
    if highest != Some(u32::MAX) {
        return Ok(highest.map_or(0, |last| last + 1));
    }
    let mut used = Vec::new();
    markers(&mut |id| used.push(id));
    skaf_docs_model::free_id(highest, used.into_iter(), 0).ok_or_else(|| CmdError::Failed("no unused permission range id".into()))
}

fn grant(editor: &mut Session) -> Result<(), CmdError> {
    let (from, mut to) = editor.sel.ordered();
    if from == to || from.story != to.story {
        return Err(CmdError::Params("Select the text that should remain editable.".into()));
    }
    // Resolve both endpoints before changing the document.
    for at in [&from, &to] {
        if editor.doc.para_at(at).is_none_or(|paragraph| !paragraph.text.is_char_boundary(at.off)) {
            return Err(CmdError::Params("invalid permission range endpoint".into()));
        }
    }
    let id = free_id(&editor.doc)?;
    let props = CharProps::default();
    editor.doc.insert_object(&to, InlineObject::PermEnd { id }, &props)?;
    let anchor = editor.doc.insert_object(&from, InlineObject::PermStart { id, group: "everyone".into(), editor: String::new() }, &props)?;
    if from.path == to.path {
        to.off += WIDTH;
    }
    editor.sel = Selection::new(anchor, to);
    Ok(())
}

fn revoke(editor: &mut Session, all: bool) -> Result<(), CmdError> {
    let (low, high) = editor.sel.ordered();
    let ids: HashSet<_> = editor
        .doc
        .perm_ranges()
        .into_iter()
        .filter(|range| all || range.start.story == low.story && range.start <= high && low <= range.end)
        .map(|range| range.id)
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let mut edits = Vec::new();
    for story in stories(&editor.doc) {
        editor.doc.visit_paragraphs(story, |path, paragraph| {
            let offsets: Vec<_> = paragraph
                .objects_with_offsets()
                .filter_map(|(off, object)| {
                    let id = match object {
                        InlineObject::PermStart { id, .. } | InlineObject::PermEnd { id } => id,
                        _ => return None,
                    };
                    ids.contains(id).then_some(off)
                })
                .collect();
            if !offsets.is_empty() {
                edits.push((story, Path(path.to_vec()), offsets));
            }
        });
    }
    for (story, path, offsets) in edits {
        let paragraph = editor.doc.para_mut(story, &path)?;
        let mut remaining = offsets.into_iter().rev().peekable();
        while let Some(offset) = remaining.next() {
            let mut start = offset;
            while let Some(adjacent) = remaining.next_if(|earlier| earlier + WIDTH == start) {
                start = adjacent;
            }
            paragraph.delete(start, offset + WIDTH)?;
        }
    }
    editor.clamp_selection();
    Ok(())
}

pub(crate) fn typing_pos(editor: &Session, caret: &Pos) -> Pos {
    if !matches!(Mode::from_document(&editor.doc), Some(Mode::ReadOnly | Mode::Comments)) {
        return caret.clone();
    }
    let Some(paragraph) = editor.doc.para_at(caret) else { return caret.clone() };
    let Some((left, right)) = paragraph.text.split_at_checked(caret.off) else { return caret.clone() };
    if !left.ends_with(OBJ) && !right.starts_with(OBJ) || paragraph.objects.is_empty() {
        return caret.clone();
    }
    let ids: HashSet<u32> = permitted(editor).map(|range| range.id).collect();
    let slot = left.matches(OBJ).count();
    // Older documents can repeat permission IDs across stories. Keep their
    // existing caret behavior while the transaction checks each story's ranges.
    let rightward = paragraph.objects.get(slot..).map_or(0, |objects| {
        right
            .chars()
            .zip(objects)
            .take_while(|(ch, object)| match object {
                InlineObject::PermStart { id, .. } => *ch == OBJ && ids.contains(id),
                _ => false,
            })
            .count()
    });
    let mut target = caret.clone();
    if rightward != 0 {
        target.off += WIDTH * rightward;
    } else if let Some(objects) = paragraph.objects.get(..slot) {
        let leftward = left
            .chars()
            .rev()
            .zip(objects.iter().rev())
            .take_while(|(ch, object)| match object {
                InlineObject::PermEnd { id } => *ch == OBJ && ids.contains(id),
                _ => false,
            })
            .count();
        target.off -= WIDTH * leftward;
    }
    target
}

fn fillable(editor: &Session) -> impl Iterator<Item = (Pos, Pos)> + '_ {
    stories(&editor.doc)
        .flat_map(|story| editor.doc.control_ranges(story))
        .filter_map(|range| range.control.lock.can_edit().then(|| (range.content_start(), range.markers.end)))
}

pub(crate) fn editable_ranges(editor: &Session) -> Option<Vec<(Pos, Pos)>> {
    match Mode::from_document(&editor.doc)? {
        Mode::Forms => Some(fillable(editor).collect()),
        Mode::ReadOnly | Mode::Comments => Some(permitted(editor).map(|range| (range.markers.start, range.markers.end)).collect()),
        Mode::Formatting | Mode::Tracking => None,
    }
}

pub fn next_region(editor: &Session, from: &Pos) -> Option<(Pos, Pos)> {
    // Positions that follow the caret have priority. Choose the earliest
    // position in that group, wrapping to the beginning if the group is empty.
    let earlier = |lhs: &(Pos, Pos), rhs: &(Pos, Pos)| (lhs.0 <= *from, &lhs.0).cmp(&(rhs.0 <= *from, &rhs.0));
    if Mode::from_document(&editor.doc) == Some(Mode::Forms) {
        fillable(editor).min_by(earlier)
    } else {
        permitted(editor).map(|range| (range.markers.start, range.markers.end)).min_by(earlier)
    }
}
