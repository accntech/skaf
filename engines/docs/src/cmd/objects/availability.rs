//! Object-command availability based on the active drawing and selected range.
use super::select::{any_target, current_drawing, first_drawing, selected_marker};
use super::{GraphicKind, InlineObject, Session, StoryRef};
use skaf_docs_model::PartKind;

const NO_PICTURE: &str = "select a picture first";
const NO_OBJECT: &str = "Select the picture or shape before using this command.";
const NO_SHAPE: &str = "select a shape first";
pub(super) const FROZEN: &str = "Moving and resizing charts or diagrams is unavailable.";
pub(super) const INK_GROUP: &str = "Ungrouping is unavailable while the group contains Word ink.";

fn picture(object: &InlineObject) -> bool {
    matches!(object, InlineObject::Image { .. })
}

pub(super) fn movable(object: &InlineObject) -> bool {
    match object {
        InlineObject::Graphic { .. } => false,
        drawing => drawing.is_drawing(),
    }
}

fn shape(object: &InlineObject) -> bool {
    matches!(object, InlineObject::Shape { .. })
}

pub(super) fn is_shape_or_canvas(object: &InlineObject) -> bool {
    shape(object) || object.is_canvas()
}

pub(super) fn movable_story(editor: &Session, story: StoryRef) -> bool {
    match story.0 {
        None => true,
        Some(id) => editor.doc.parts.get(&id).is_some_and(|part| matches!(part.kind, PartKind::Header | PartKind::Footer)),
    }
}

pub(super) fn has_picture(editor: &Session) -> Option<&'static str> {
    match first_drawing(editor) {
        Some(InlineObject::Image { .. }) => None,
        _ => Some(NO_PICTURE),
    }
}

pub fn has_picture_format_target(editor: &Session) -> bool {
    if first_drawing(editor).is_some_and(picture) {
        return true;
    }
    let allow_multiple = !editor.sel.is_collapsed() || !editor.also_selected.is_empty();
    allow_multiple && any_target(editor, picture)
}

pub(super) fn has_any_picture(editor: &Session) -> Option<&'static str> {
    if has_picture_format_target(editor) {
        return None;
    }
    Some(NO_PICTURE)
}

pub(super) fn has_shape(editor: &Session) -> Option<&'static str> {
    match current_drawing(editor) {
        Some(InlineObject::Shape { .. }) => None,
        _ => Some(NO_SHAPE),
    }
}

pub(super) fn has_any_shape(editor: &Session) -> Option<&'static str> {
    if any_target(editor, shape) { None } else { Some(NO_SHAPE) }
}

pub(crate) fn has_shape_or_canvas(editor: &Session) -> Option<&'static str> {
    if any_target(editor, is_shape_or_canvas) {
        return None;
    }
    Some(NO_SHAPE)
}

pub(super) fn holds_ink(object: &InlineObject) -> bool {
    let InlineObject::Group { children, .. } = object else { return false };
    children.iter().any(|child| matches!(&child.obj, InlineObject::Graphic { graphic, .. } if graphic.kind == GraphicKind::Ink))
}

pub(super) fn has_group(editor: &Session) -> Option<&'static str> {
    match first_drawing(editor) {
        Some(drawing @ InlineObject::Group { .. }) if drawing.is_canvas() => Some("Select a group outside the canvas to ungroup it."),
        Some(drawing @ InlineObject::Group { .. }) if holds_ink(drawing) => Some(INK_GROUP),
        Some(InlineObject::Group { .. }) => None,
        _ => Some("select a group first"),
    }
}

pub(super) fn can_group(editor: &Session) -> Option<&'static str> {
    // One valid secondary marker is enough. Duplicate markers never form a group.
    let enabled = selected_marker(editor).is_some_and(|(primary, _)| {
        editor.also_selected.iter().any(|marker| {
            marker != primary && editor.doc.para_at(marker).and_then(|para| para.object_at(marker.off)).is_some_and(InlineObject::is_drawing)
        })
    });
    if enabled {
        return None;
    }
    Some("Shift-click to select two or more pictures or shapes.")
}

enum Positioning {
    Move,
    Place,
    Resize,
    Floating,
}

fn position_unavailable(editor: &Session, operation: Positioning) -> Option<&'static str> {
    if matches!(operation, Positioning::Place | Positioning::Floating) && crate::cmd::canvas::active_member(editor).is_some() {
        return match operation {
            Positioning::Place => Some("Use the drawing canvas to position this shape."),
            _ => None,
        };
    }
    if matches!(operation, Positioning::Resize)
        && let Some(InlineObject::Graphic { graphic, .. }) = first_drawing(editor)
        && (graphic.chart.is_some() || graphic.smart_art.is_some())
    {
        return None;
    }
    let floating = matches!(operation, Positioning::Floating);
    let missing = if floating { "Select a floating picture or shape before arranging it." } else { NO_OBJECT };
    match current_drawing(editor) {
        Some(InlineObject::Graphic { .. }) => Some(FROZEN),
        Some(drawing) if !floating || drawing.is_floating() => None,
        _ => Some(missing),
    }
}

pub(super) fn has_object(editor: &Session) -> Option<&'static str> {
    if current_drawing(editor).is_some() { None } else { Some(NO_OBJECT) }
}

pub(super) fn has_placeable(editor: &Session) -> Option<&'static str> {
    position_unavailable(editor, Positioning::Place)
}

pub(super) fn has_sizable(editor: &Session) -> Option<&'static str> {
    position_unavailable(editor, Positioning::Resize)
}

pub(super) fn has_movable(editor: &Session) -> Option<&'static str> {
    position_unavailable(editor, Positioning::Move)
}

pub(super) fn has_floating(editor: &Session) -> Option<&'static str> {
    position_unavailable(editor, Positioning::Floating)
}

pub(super) fn has_any_movable(editor: &Session) -> Option<&'static str> {
    if any_target(editor, movable) {
        return None;
    }
    position_unavailable(editor, Positioning::Move)
}
