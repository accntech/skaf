//! Resolve object markers for selection, formatting and the selection pane.
use super::{CmdError, CmdResult, Float, InlineObject, Pos, Selection, Session, Spin, StoryRef, Value, Wrap, json, p};
use skaf_docs_model::{Path, para::OBJ};
use std::collections::HashSet;

const MARKER: usize = OBJ.len_utf8();
pub(crate) const MAX_TARGET_OBJECTS: usize = 10_000;

fn drawing_at<'a>(editor: &'a Session, marker: &Pos) -> Option<&'a InlineObject> {
    editor.doc.para_at(marker)?.object_at(marker.off).filter(|object| object.is_drawing())
}

pub(in crate::cmd) fn selected_marker(editor: &Session) -> Option<(&Pos, &InlineObject)> {
    let (start, end) = editor.sel.ordered_refs();
    let same_line = start.story == end.story && start.path == end.path;
    if same_line && start.off.checked_add(MARKER) == Some(end.off) {
        return Some((start, drawing_at(editor, start)?));
    }
    None
}

pub fn object_selection(editor: &Session) -> Option<(Pos, &InlineObject)> {
    let (marker, drawing) = selected_marker(editor)?;
    Some((marker.to_owned(), drawing))
}

/// Stop as soon as the consumer has enough drawings. Selected paragraphs
/// arrive with a borrowed path and document reference from the range walk.
fn visit_selection<'a>(editor: &'a Session, cap: usize, mut stop: impl FnMut(StoryRef, &[u32], usize, &'a InlineObject) -> bool) {
    if let Some((marker, _, item)) = crate::cmd::canvas::selected_member(editor) {
        stop(marker.story, &marker.path.0, marker.off, item);
        return;
    }

    let (start, end) = editor.sel.ordered_refs();
    if start == end {
        let Some(paragraph) = editor.doc.para_at(start) else { return };
        // A marker immediately to the left takes precedence over one at the caret.
        for candidate in [start.off.checked_sub(MARKER), Some(start.off)].into_iter().flatten() {
            if let Some(item) = paragraph.object_at(candidate).filter(|object| object.is_drawing()) {
                stop(start.story, &start.path.0, candidate, item);
                return;
            }
        }
        return;
    }

    let mut remaining = cap.max(1);
    editor.doc.find_paragraph_between(start, end, |route, paragraph| {
        let lower = if route == start.path.0 { start.off } else { 0 };
        let upper = if route == end.path.0 { end.off } else { usize::MAX };
        for (offset, item) in paragraph.objects_with_offsets().take_while(|(offset, _)| *offset < upper) {
            if offset < lower || !item.is_drawing() {
                continue;
            }
            remaining -= 1;
            if stop(start.story, route, offset, item) || remaining == 0 {
                return Some(());
            }
        }
        None
    });
}

pub(super) fn first_selected(editor: &Session) -> Option<(Pos, &InlineObject)> {
    let mut found = None;
    visit_selection(editor, 1, |story, path, offset, item| {
        found = Some((Pos::new(story, Path(path.into()), offset), item));
        true
    });
    found
}

pub(in crate::cmd) fn first_drawing(editor: &Session) -> Option<&InlineObject> {
    let mut found = None;
    visit_selection(editor, 1, |_, _, _, item| {
        found = Some(item);
        true
    });
    found
}

pub fn selected(editor: &Session) -> Option<(Pos, InlineObject)> {
    first_selected(editor).map(|(position, item)| (position, item.clone()))
}

pub fn selected_all(editor: &Session, max: usize) -> Vec<(Pos, InlineObject)> {
    let mut found = Vec::new();
    visit_selection(editor, if editor.sel.is_collapsed() { 1 } else { max }, |story, path, offset, item| {
        found.push((Pos::new(story, Path(path.into()), offset), item.clone()));
        false
    });
    found
}

pub fn min_size(object: &InlineObject) -> f32 {
    match object {
        InlineObject::Shape { story: Some(_), .. } => 18.0,
        _ => 4.0,
    }
}

pub(crate) fn select_object(editor: &mut Session, marker: &Pos) {
    editor.sel = Selection::new(marker.clone(), Pos { off: marker.off.saturating_add(MARKER), ..marker.clone() });
}

pub(super) fn obj_size(object: &InlineObject) -> (f32, f32) {
    let Some((width, height, _)) = object.frame() else {
        return (0.0, 0.0);
    };
    (width, height)
}

pub(super) fn alt_text(editor: &mut Session, args: &Value) -> CmdResult {
    let label = p::str(args, "text");
    let title = p::str(args, "title").map(skaf_docs_model::para::cap_alt);
    let decorative = p::bool(args, "decorative");
    if matches!((label, &title, decorative), (None, None, None)) {
        return Err(CmdError::Params("Include any of `text`, `title` and `decorative`.".into()));
    }
    with_obj(editor, |object| {
        if let Some(value) = label {
            object.set_alt_text(value);
        }
        let Some(placement) = object.float_mut() else { return };
        let details = &mut placement.alt;
        if let Some(value) = &title {
            details.title.clone_from(value)
        }
        details.decorative = decorative.unwrap_or(details.decorative);
    })
}

fn current(editor: &Session) -> Option<(Pos, &InlineObject)> {
    first_selected(editor).or_else(|| active_text_box(editor))
}

fn active_text_box(editor: &Session) -> Option<(Pos, &InlineObject)> {
    if let Some((marker, _, drawing)) = crate::cmd::canvas::text_box_member(editor) {
        return Some((marker, drawing));
    }
    let (marker, expected) = super::shape::text_box_target(editor)?;
    let drawing = drawing_at(editor, &marker)?;
    match drawing {
        InlineObject::Shape { story: Some(part), .. } if *part == expected => Some((marker, drawing)),
        _ => None,
    }
}

pub(super) fn current_drawing(editor: &Session) -> Option<&InlineObject> {
    first_drawing(editor).or_else(|| active_text_box(editor).map(|(_, drawing)| drawing))
}

pub fn selected_or_text_box(editor: &Session) -> Option<(Pos, InlineObject)> {
    current(editor).map(|(marker, object)| (marker, object.clone()))
}

/// A guard can stop on the first match without allocating or copying the object.
pub(super) fn visit_targets<'a>(editor: &'a Session, pred: impl Fn(&InlineObject) -> bool, mut stop: impl FnMut(Pos, &'a InlineObject) -> bool) {
    walk_targets(editor, pred, |story, path, offset, item| stop(Pos::new(story, Path(path.into()), offset), item));
}

fn walk_targets<'a>(
    editor: &'a Session,
    pred: impl Fn(&InlineObject) -> bool,
    mut stop: impl FnMut(StoryRef, &[u32], usize, &'a InlineObject) -> bool,
) {
    if let Some((marker, _, member)) = crate::cmd::canvas::active_member(editor) {
        if pred(member) {
            stop(marker.story, &marker.path.0, marker.off, member);
        }
        return;
    }
    let mut selected = false;
    let mut matching = false;
    let mut stopped = false;
    let mut visited = HashSet::new();
    let cap = if editor.sel.is_collapsed() { 1 } else { MAX_TARGET_OBJECTS };
    visit_selection(editor, cap, |story, path, offset, item| {
        selected = true;
        if pred(item) {
            matching = true;
            if !editor.also_selected.is_empty() {
                visited.insert(Pos::new(story, Path(path.into()), offset));
            }
            stopped = stop(story, path, offset, item);
        }
        stopped
    });
    if stopped {
        return;
    }
    for (marker, item) in picked(editor) {
        if pred(item) && visited.insert(marker.clone()) {
            matching = true;
            if stop(marker.story, &marker.path.0, marker.off, item) {
                return;
            }
        }
    }
    if !selected
        && !matching
        && let Some((marker, item)) = active_text_box(editor)
        && pred(item)
    {
        stop(marker.story, &marker.path.0, marker.off, item);
    }
}

pub(super) fn any_target(editor: &Session, pred: impl Fn(&InlineObject) -> bool) -> bool {
    let mut found = false;
    walk_targets(editor, pred, |_, _, _, _| {
        found = true;
        true
    });
    found
}

pub fn target_objects(editor: &Session, pred: impl Fn(&InlineObject) -> bool) -> Vec<(Pos, InlineObject)> {
    let mut objects = Vec::new();
    visit_targets(editor, pred, |marker, item| {
        objects.push((marker, item.clone()));
        false
    });
    objects
}

pub(super) fn with_obj(editor: &mut Session, update: impl Fn(&mut InlineObject)) -> CmdResult {
    let (marker, _) = current(editor).ok_or_else(|| CmdError::Disabled("Select a picture or a shape first.".into()))?;
    let value = edit_and_read(editor, &marker, update, |item| serde_json::to_value(item).unwrap_or(Value::Null))?;
    Ok(Value::Object(serde_json::Map::from_iter([("object".into(), value)])))
}

pub fn edit_obj(editor: &mut Session, marker: &Pos, update: impl Fn(&mut InlineObject)) -> Result<InlineObject, CmdError> {
    edit_and_read(editor, marker, update, InlineObject::clone)
}

/// Project the result while the object is borrowed. Command replies can
/// serialize in place even when the object owns a large drawing group.
fn edit_and_read<T>(
    editor: &mut Session,
    marker: &Pos,
    update: impl Fn(&mut InlineObject),
    read: impl Fn(&InlineObject) -> T,
) -> Result<T, CmdError> {
    let apply = |item: &mut InlineObject| {
        update(item);
        read(item)
    };
    match crate::cmd::canvas::edit_member_object(editor, marker, apply) {
        Some(outcome) => outcome,
        None => {
            let line = editor.doc.para_mut(marker.story, &marker.path)?;
            let Some(reply) = line.object_at_mut(marker.off).map(apply) else {
                return Err(CmdError::Failed("The requested object has been removed.".into()));
            };
            line.touch();
            Ok(reply)
        }
    }
}

pub(super) fn edit_float(editor: &mut Session, marker: &Pos, update: impl Fn(&mut Float)) -> Result<InlineObject, CmdError> {
    edit_obj(editor, marker, |item| item.float_mut().into_iter().for_each(&update))
}

fn apply_wrap(item: &mut InlineObject, update: impl Fn(&mut Float)) {
    let Some(layout) = item.float_mut() else { return };
    let previous = layout.wrap;
    update(layout);
    if previous == Wrap::Inline && layout.wrap != Wrap::Inline && layout.dist == 0.0 {
        layout.dist = 9.0;
    }
}

pub(super) fn with_float(editor: &mut Session, update: impl Fn(&mut Float)) -> CmdResult {
    let Some((marker, _)) = current(editor) else {
        return Err(CmdError::Disabled("Select a picture or a shape first.".into()));
    };
    let value = edit_and_read(editor, &marker, |item| apply_wrap(item, &update), |item| serde_json::to_value(item).unwrap_or(Value::Null))?;
    Ok(json!({ "object": value }))
}

pub(super) fn with_floats_matching(editor: &mut Session, pred: impl Fn(&InlineObject) -> bool, update: impl Fn(&mut Float)) -> CmdResult {
    let mut targets = Vec::new();
    visit_targets(editor, pred, |marker, _| {
        targets.push(marker);
        false
    });
    let count = targets.len();
    let last = targets.pop().ok_or_else(|| CmdError::Disabled("Select a picture or a shape first.".into()))?;
    let apply = |item: &mut InlineObject| apply_wrap(item, &update);
    for marker in targets {
        edit_and_read(editor, &marker, apply, |_| ())?;
    }
    let value = edit_and_read(editor, &last, apply, |item| serde_json::to_value(item).unwrap_or(Value::Null))?;
    Ok(json!({ "object": value, "count": count }))
}

pub(super) fn with_movable_floats(editor: &mut Session, update: impl Fn(&mut Float)) -> CmdResult {
    with_floats_matching(editor, super::availability::movable, update)
}

fn picked(editor: &Session) -> impl Iterator<Item = (&Pos, &InlineObject)> {
    let active = selected_marker(editor).is_some();
    editor.also_selected.iter().filter(move |_| active).filter_map(|marker| drawing_at(editor, marker).map(|item| (marker, item)))
}

pub fn picked_objects(editor: &Session) -> Vec<Pos> {
    let Some((first, _)) = object_selection(editor) else { return Vec::new() };
    let mut markers = Vec::with_capacity(editor.also_selected.len().saturating_add(1));
    let mut seen = HashSet::new();
    seen.insert(first.clone());
    markers.push(first);
    for (marker, _) in picked(editor) {
        if seen.insert(marker.clone()) {
            markers.push(marker.clone());
        }
    }
    markers
}

pub(super) fn object_ref(editor: &Session, value: &Value) -> Result<Pos, CmdError> {
    let marker = if let Some(index) = value.as_u64() {
        usize::try_from(index).ok().and_then(|index| object_at_index(editor, index))
    } else {
        crate::cmd::parse_pos(value)
    };
    marker
        .filter(|marker| super::availability::movable_story(editor, marker.story) && drawing_at(editor, marker).is_some())
        .ok_or_else(|| CmdError::Params("The chosen position has neither a picture nor a shape.".into()))
}

pub(super) fn shown_members(group: &InlineObject, [x, y, w, h]: [f32; 4]) -> Vec<([f32; 4], Spin, &InlineObject)> {
    let [x, y, w, h] = [x, y, w, h].map(skaf_docs_geom::finite);
    let spin = |item: &InlineObject| item.frame().map(|(_, _, geometry)| geometry.spin()).unwrap_or_default();
    let parent = spin(group);
    let center = (x + w * 0.5, y + h * 0.5);
    group
        .group_rects(x, y, w, h)
        .into_iter()
        .map(|([left, top, width, height], item)| {
            let (cx, cy) = parent.apply(center.0, center.1, left + width * 0.5, top + height * 0.5);
            ([cx - width * 0.5, cy - height * 0.5, width, height], spin(item).within(parent), item)
        })
        .collect()
}

fn find_body_object<'a, T>(editor: &'a Session, mut test: impl FnMut(&[u32], usize, &'a InlineObject) -> Option<T>) -> Option<T> {
    let story = StoryRef::Body;
    let doc = &editor.doc;
    doc.find_paragraph_between(&doc.start_of(story), &doc.end_of(story), |route, paragraph| {
        paragraph.objects_with_offsets().filter(|(_, item)| item.is_drawing()).find_map(|(off, item)| test(route, off, item))
    })
}

pub(super) fn object_at_index(editor: &Session, index: usize) -> Option<Pos> {
    let mut remaining = index;
    find_body_object(editor, |route, offset, _| {
        if remaining == 0 {
            return Some(Pos::new(StoryRef::Body, Path(route.into()), offset));
        }
        remaining -= 1;
        None
    })
}

#[cfg(test)]
pub(crate) fn all_objects(editor: &Session) -> Vec<(Pos, InlineObject)> {
    let mut objects = Vec::new();
    find_body_object(editor, |route, offset, item| {
        let marker = Pos::new(StoryRef::Body, Path(route.into()), offset);
        objects.push((marker, item.clone()));
        None::<()>
    });
    objects
}

pub(super) fn objects_list(editor: &mut Session, _: &Value) -> CmdResult {
    let mut entries = Vec::new();
    find_body_object(editor, |route, offset, object| {
        let marker = Pos::new(StoryRef::Body, Path(route.into()), offset);
        let index = entries.len();
        let number = index + 1;
        let (kind, name) = match object {
            InlineObject::Image { alt, .. } if !alt.is_empty() => ("picture", alt.clone()),
            InlineObject::Image { .. } => ("picture", format!("Picture {number}")),
            InlineObject::Shape { kind, .. } => ("shape", format!("{kind:?} {number}")),
            InlineObject::Graphic { graphic, .. } => ("graphic", format!("{:?} {number}", graphic.kind)),
            InlineObject::Group { .. } => ("group", format!("Group {number}")),
            _ => ("object", format!("Object {number}")),
        };
        let hidden = object.frame().is_some_and(|(_, _, geometry)| geometry.hidden);
        entries.push(
            json!({ "index": index, "kind": kind, "name": name, "pos": crate::cmd::pos_json(&marker), "size": obj_size(object), "hidden": hidden }),
        );
        None::<()>
    });
    Ok(Value::Array(entries))
}
