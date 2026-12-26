//! Editing drawing canvases and the shapes and pictures they contain.

use serde_json::{Value, json};
use skaf_docs_geom::Rect;
use skaf_docs_model::para::{CanvasStyle, Float, GroupChild, InlineObject, MAX_GROUP_CHILDREN, OBJ};
use skaf_docs_model::{Block, PartKind, Pos, StoryRef};

use super::objects::{first_drawing, selected_marker};
use super::{delete_selection, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

const MIN_SIDE: f32 = 9.0;
const MAX_SIDE: f32 = 4000.0;
const SELECT_CANVAS: &str = "Select the drawing canvas before using this command.";
const MEMBER_SELECTED: &str = "The current selection belongs to the drawing canvas.";

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasMember {
    sel: Selection,
    pub index: usize,
}

pub fn selected_canvas(editor: &Session) -> Option<(Pos, &InlineObject)> {
    let (marker, item) = selected_marker(editor)?;
    members(item)?;
    Some((marker.to_owned(), item))
}

fn members(item: &InlineObject) -> Option<&[GroupChild]> {
    match item {
        InlineObject::Group { children, canvas: Some(_), .. } => Some(children),
        _ => None,
    }
}

pub fn selected_member(editor: &Session) -> Option<(Pos, usize, &InlineObject)> {
    let picked = editor.member.as_ref()?;
    if picked.sel != editor.sel {
        return None;
    }
    let (position, canvas) = selected_canvas(editor)?;
    let child = members(canvas)?.get(picked.index)?;
    pickable(child).then_some((position, picked.index, &child.obj))
}

pub fn text_box_member(editor: &Session) -> Option<(Pos, usize, &InlineObject)> {
    let StoryRef(Some(id)) = editor.sel.drag.end.story else { return None };
    if editor.doc.parts.get(&id)?.kind != PartKind::TextBox || first_drawing(editor).is_some() {
        return None;
    }
    let mut marker = editor.text_box_anchor(id)?;
    marker.off = marker.off.checked_sub(OBJ.len_utf8())?;
    let canvas = editor.doc.para_at(&marker)?.object_at(marker.off)?;
    let (index, child) = members(canvas)?
        .iter()
        .enumerate()
        .find(|(_, child)| pickable(child) && matches!(child.obj, InlineObject::Shape { story: Some(part), .. } if part == id))?;
    Some((marker, index, &child.obj))
}

pub(crate) fn active_member(editor: &Session) -> Option<(Pos, usize, &InlineObject)> {
    if let Some(selected) = selected_member(editor) {
        return Some(selected);
    }
    text_box_member(editor)
}

pub(crate) fn check_member_replacement(editor: &Session) -> Result<(), CmdError> {
    match selected_member(editor) {
        None => Ok(()),
        Some(_) => Err(CmdError::Disabled(MEMBER_SELECTED.into())),
    }
}

pub fn pickable(child: &GroupChild) -> bool {
    match &child.obj {
        InlineObject::Group { .. } => false,
        object => object.is_drawing() && object.frame().is_none_or(|(_, _, frame)| !frame.hidden),
    }
}

fn has_canvas(editor: &Session) -> Option<&'static str> {
    selected_canvas(editor).is_none().then_some(SELECT_CANVAS)
}
fn insert_blocked(editor: &Session) -> Option<&'static str> {
    let StoryRef(Some(id)) = editor.sel.drag.end.story else { return None };
    (editor.doc.parts.get(&id)?.kind == PartKind::TextBox).then_some("Insert the drawing canvas outside the text box.")
}

pub fn specs() -> Vec<CommandSpec> {
    type Action = fn(&mut Session, &Value) -> CmdResult;

    let listed: [(&str, &str, Action, &str); 5] = [
        ("canvas.fit", "Fit", fit, r#"{} Fit the canvas around its members and move them into the top-left corner."#),
        ("canvas.expand", "Expand", expand, r#"{"by"?: pt (36 by default)} Add space below and to the right and include all members."#),
        ("canvas.scale", "Scale Drawing", scale, r#"{"factor": number (0.1 to 10)} Resize the canvas and its members together."#),
        (
            "select.member",
            "Select Canvas Member",
            select_member,
            r#"{"index": integer | null} Select an individual member for formatting, positioning or clipboard operations. Null selects the canvas."#,
        ),
        (
            "canvas.member",
            "Canvas Member",
            member,
            r#"{"index"?: integer, "x"?: pt, "y"?: pt, "width"?: pt, "height"?: pt, "delete"?: bool} Read all members or update one. Positions are relative to the canvas."#,
        ),
    ];
    let create = CommandSpec::new("insert.canvas", "Add drawing canvas", "Insert › Illustrations", insert)
        .params(r#"{"width"?: pt (432 by default), "height"?: pt (216 by default), "fill"?: "RRGGBB", "outline"?: "RRGGBB"} Add an inline canvas for shapes, pictures and text boxes."#)
        .when(insert_blocked);
    std::iter::once(create)
        .chain(listed.into_iter().map(|(id, label, run, help)| {
            let spec = CommandSpec::new(id, label, "Shape Format › Drawing Canvas", run).params(help).when(has_canvas);
            if id == "select.member" { spec.pure() } else { spec }
        }))
        .collect()
}

fn insert(editor: &mut Session, args: &Value) -> CmdResult {
    use skaf_docs_model::{fill::Fill, props::Rgb};

    let width = frame_side(p::f32(args, "width").unwrap_or(432.0));
    let height = frame_side(p::f32(args, "height").unwrap_or(216.0));
    let rgb = |key| p::str(args, key).and_then(Rgb::parse);
    let style = CanvasStyle { fill: rgb("fill").map(Fill::solid), stroke: rgb("outline"), stroke_width: 0.75 };
    let object =
        InlineObject::Group { w: width, h: height, ch_w: width, ch_h: height, children: Vec::new(), canvas: Some(style), float: Float::default() };
    let props = editor.typing_props();
    let anchor = delete_selection(editor)?;
    let focus = editor.doc.insert_object(&anchor, object, &props)?;
    editor.sel = Selection::new(anchor, focus);
    sel_result(editor)
}

fn frame_side(value: f32) -> f32 {
    skaf_docs_geom::finite(value).clamp(MIN_SIDE, MAX_SIDE)
}

fn coord(value: f32) -> f32 {
    skaf_docs_geom::finite(value).clamp(-MAX_SIDE, MAX_SIDE)
}

fn member_side(value: f32, min: f32) -> f32 {
    skaf_docs_geom::finite(value).clamp(min, MAX_SIDE)
}

fn canvas_position(editor: &Session) -> Result<Pos, CmdError> {
    selected_canvas(editor).map(|(position, _)| position).ok_or_else(|| CmdError::Disabled(SELECT_CANVAS.into()))
}

fn canvas_at<'a>(editor: &'a Session, anchor: &Pos) -> Result<&'a InlineObject, CmdError> {
    editor
        .doc
        .para_at(anchor)
        .and_then(|paragraph| paragraph.object_at(anchor.off))
        .filter(|o| o.is_canvas())
        .ok_or_else(|| CmdError::Failed("The requested drawing canvas has been removed.".into()))
}

fn update_canvas<T>(
    editor: &mut Session,
    anchor: &Pos,
    edit: impl FnOnce(&mut [f32; 2], &mut Vec<GroupChild>) -> Result<T, CmdError>,
) -> Result<T, CmdError> {
    let paragraph = editor.doc.para_mut(anchor.story, &anchor.path)?;
    let canvas = paragraph.object_at_mut(anchor.off).ok_or_else(|| CmdError::Failed("The requested object has been removed.".into()))?;
    let InlineObject::Group { w, h, ch_w, ch_h, children, canvas: Some(_), .. } = canvas else {
        return Err(CmdError::Disabled(SELECT_CANVAS.into()));
    };
    let mut frame = [*w, *h];
    let out = edit(&mut frame, children)?;
    let [width, height] = frame.map(frame_side);
    (*w, *h, *ch_w, *ch_h) = (width, height, width, height);
    paragraph.touch();
    editor.touch();
    Ok(out)
}

fn object_value(object: &InlineObject) -> Value {
    serde_json::to_value(object).unwrap_or(Value::Null)
}

fn canvas_result(editor: &Session, anchor: &Pos) -> CmdResult {
    Ok(json!({"object": object_value(canvas_at(editor, anchor)?)}))
}

pub fn add_member(editor: &mut Session, mut object: InlineObject) -> Result<Option<usize>, CmdError> {
    let Some((position, canvas)) = selected_canvas(editor) else { return Ok(None) };
    let InlineObject::Group { w, h, children, .. } = canvas else { return Ok(None) };
    let index = children.len();
    if index >= MAX_GROUP_CHILDREN {
        return Err(CmdError::Failed("The canvas has reached its drawing limit.".into()));
    }
    let (ow, oh, _) = object.frame().ok_or_else(|| CmdError::Params("Choose an object that is a picture or shape.".into()))?;
    let [cw, ch] = [*w, *h].map(frame_side);
    let [ow, oh] = [ow, oh].map(skaf_docs_geom::finite);
    let factor = (cw / ow.max(1.0)).min(ch / oh.max(1.0)).min(1.0);
    let [width, height] = [ow, oh].map(|side| (side * factor).max(1.0));
    let stagger = 12.0 * (index % 6) as f32;
    let centre = |available: f32| (available * 0.5 + stagger).clamp(0.0, available.max(0.0));
    object.set_size(width, height);
    if let Some(placement) = object.float_mut() {
        *placement = Float::default();
    }
    let item = GroupChild { x: centre(cw - width), y: centre(ch - height), obj: object };
    update_canvas(editor, &position, |_, items| {
        items.push(item);
        Ok(())
    })?;
    Ok(Some(index))
}

fn extents(children: &[GroupChild]) -> Option<(f32, f32, f32, f32)> {
    use skaf_docs_geom::finite;

    let mut bounds = None::<(f32, f32, f32, f32)>;
    for child in children {
        let Some((width, height, _)) = child.obj.frame() else { continue };
        let (x, y) = (finite(child.x), finite(child.y));
        let (right, bottom) = (x + finite(width), y + finite(height));
        bounds = Some(match bounds {
            Some((left, top, outer_right, outer_bottom)) => (left.min(x), top.min(y), outer_right.max(right), outer_bottom.max(bottom)),
            None => (x, y, right, bottom),
        });
    }
    bounds
}

fn fit(editor: &mut Session, _: &Value) -> CmdResult {
    let anchor = canvas_position(editor)?;
    update_canvas(editor, &anchor, |frame, items| {
        if let Some((x, y, right, bottom)) = extents(items) {
            *frame = [right - x, bottom - y];
            for child in items {
                child.x = coord(child.x - x);
                child.y = coord(child.y - y);
            }
        }
        Ok(())
    })?;
    canvas_result(editor, &anchor)
}

fn expand(editor: &mut Session, args: &Value) -> CmdResult {
    let anchor = canvas_position(editor)?;
    let amount = p::f32(args, "by").unwrap_or(36.0).clamp(0.0, MAX_SIDE);
    update_canvas(editor, &anchor, |[w, h], items| {
        let (_, _, right, bottom) = extents(items).unwrap_or_default();
        *w = (*w + amount).max(right);
        *h = (*h + amount).max(bottom);
        Ok(())
    })?;
    canvas_result(editor, &anchor)
}

fn scale(editor: &mut Session, args: &Value) -> CmdResult {
    let factor = match p::req_f32(args, "factor")? {
        n @ 0.1..=10. => n,
        _ => return Err(CmdError::Params("Choose a `factor` in the range 0.1–10.".into())),
    };
    let pos = canvas_position(editor)?;
    update_canvas(editor, &pos, |dimensions, children| {
        *dimensions = dimensions.map(|side| side * factor);
        for item in children {
            transform_position(item, |value, _| value * factor);
            let Some((width, height, _)) = item.obj.frame() else { continue };
            let [w, h] = [width, height].map(|n| member_side(n * factor, 1.0));
            item.obj.set_size(w, h);
        }
        Ok(())
    })?;
    canvas_result(editor, &pos)
}

fn transform_position(item: &mut GroupChild, transform: impl Fn(f32, usize) -> f32) {
    for (axis, value) in [&mut item.x, &mut item.y].into_iter().enumerate() {
        *value = coord(transform(*value, axis));
    }
}

fn child_value(index: usize, child: &GroupChild) -> Value {
    let (width, height) = child.obj.frame().map_or((0.0, 0.0), |(w, h, _)| (w, h));
    json!({"index": index, "x": child.x, "y": child.y, "width": width, "height": height})
}

fn bad_index(index: usize, length: usize) -> CmdError {
    CmdError::Params(format!("no member {index} (the canvas has {length})"))
}

fn get_index(args: &Value) -> Option<usize> {
    p::u64(args, "index").and_then(|value| usize::try_from(value).ok())
}

fn member(editor: &mut Session, args: &Value) -> CmdResult {
    let (anchor, canvas) = selected_canvas(editor).ok_or_else(|| CmdError::Disabled(SELECT_CANVAS.into()))?;
    let items = members(canvas).ok_or_else(|| CmdError::Disabled(SELECT_CANVAS.into()))?;
    let Some(index) = get_index(args) else {
        let list = items.iter().enumerate().map(|(index, item)| child_value(index, item)).collect::<Vec<_>>();
        return Ok(json!({"members":list}));
    };
    if index >= items.len() {
        return Err(bad_index(index, items.len()));
    }
    if p::bool(args, "delete").unwrap_or(false) {
        remove_member(editor, &anchor, index)?;
    } else {
        update_canvas(editor, &anchor, |_, items| {
            let child = &mut items[index];
            if let Some(x) = p::f32(args, "x") {
                child.x = coord(x);
            }
            if let Some(y) = p::f32(args, "y") {
                child.y = coord(y);
            }
            if let Some((width, height, _)) = child.obj.frame() {
                child
                    .obj
                    .set_size(member_side(p::f32(args, "width").unwrap_or(width), 1.0), member_side(p::f32(args, "height").unwrap_or(height), 1.0));
            }
            Ok(())
        })?;
    }
    canvas_result(editor, &anchor)
}

fn select_member(editor: &mut Session, args: &Value) -> CmdResult {
    let (_, canvas) = selected_canvas(editor).ok_or_else(|| CmdError::Disabled(SELECT_CANVAS.into()))?;
    let items = members(canvas).ok_or_else(|| CmdError::Disabled(SELECT_CANVAS.into()))?;
    if args.get("index").is_none_or(Value::is_null) {
        editor.member = None;
        return sel_result(editor);
    }
    let index = get_index(args).ok_or_else(|| CmdError::Params("Set `index` to the drawing member number.".into()))?;
    let child = items.get(index).ok_or_else(|| bad_index(index, items.len()))?;
    if !pickable(child) {
        return Err(CmdError::Params(format!("member {index} can't be selected on its own")));
    }
    let mut selected = child_value(index, child);
    selected["object"] = object_value(&child.obj);
    editor.member = Some(CanvasMember { index, sel: editor.sel.clone() });
    Ok(selected)
}

pub(crate) fn member_command(editor: &mut Session, id: &str, _: &Value) -> Option<CmdResult> {
    let (anchor, index, _) = selected_member(editor)?;
    let result = match id {
        "edit.copy" => copy_member(editor, &anchor, index),
        "edit.cut" => copy_member(editor, &anchor, index).and_then(|value| {
            remove_member(editor, &anchor, index)?;
            Ok(value)
        }),
        "text.delete" | "text.backspace" | "text.deleteWordBack" | "text.deleteWordForward" => {
            remove_member(editor, &anchor, index).and_then(|_| sel_result(editor))
        }
        "edit.paste"
        | "edit.pasteText"
        | "edit.pasteMerge"
        | "edit.pasteNestedTable"
        | "edit.pasteSpecial"
        | "edit.pasteClipboardItem"
        | "edit.pasteAllClipboard" => Err(CmdError::Disabled(MEMBER_SELECTED.into())),
        writing if writing.starts_with("text.") && writing != "text.overtype" => Err(CmdError::Disabled(MEMBER_SELECTED.into())),
        _ => return None,
    };
    Some(result)
}

fn copy_member(editor: &mut Session, anchor: &Pos, index: usize) -> CmdResult {
    let mut end = anchor.clone();
    end.off = end.off.checked_add(OBJ.len_utf8()).ok_or_else(|| CmdError::Failed("The selected group member has been removed.".into()))?;
    let mut fragment = editor.doc.copy_range(anchor, &end);
    let copied = fragment
        .blocks
        .iter_mut()
        .find_map(|block| {
            let Block::Text(para) = block else { return None };
            para.objects.iter_mut().find(|object| matches!(object, InlineObject::Group { canvas: Some(_), children, .. } if index < children.len()))
        })
        .ok_or_else(|| CmdError::Failed("The selected group member has been removed.".into()))?;
    if let InlineObject::Group { children, .. } = copied {
        *copied = children.swap_remove(index).obj;
    }
    fragment.media = editor.doc.media_of_blocks(&fragment.blocks);
    let text = fragment.clipboard_text();
    let response = super::edit::copy_result(editor, fragment, text)?;
    if let Some(fragment) = &editor.clipboard {
        editor.clip_history.push(fragment, &editor.clipboard_text);
    }
    Ok(response)
}

fn remove_member(editor: &mut Session, anchor: &Pos, index: usize) -> Result<(), CmdError> {
    let removed = update_canvas(editor, anchor, |_, items| Ok((index < items.len()).then(|| items.remove(index))))?;
    editor.member = None;
    drop(removed);
    Ok(())
}

struct PageFrame {
    rect: Rect,
    scale: (f32, f32),
}

fn edit_member(editor: &mut Session, anchor: &Pos, index: usize, change: impl FnOnce(PageFrame, &mut GroupChild)) -> CmdResult {
    let layout = editor.layout();
    let hit = layout
        .object(anchor, editor.page_hint)
        .ok_or_else(|| CmdError::Failed("The drawing canvas has no position in the current layout.".into()))?;
    let scale = canvas_at(editor, anchor)?.group_scale(hit.rect.w, hit.rect.h);
    let valid = |scale: f32| if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let placement = PageFrame { rect: hit.rect, scale: (valid(scale.0), valid(scale.1)) };
    let value = update_canvas(editor, anchor, |_, items| {
        let child = items.get_mut(index).ok_or_else(|| CmdError::Failed("The selected group member has been removed.".into()))?;
        change(placement, child);
        Ok(object_value(&child.obj))
    })?;
    Ok(json!({"object": value, "pos": super::pos_json(anchor), "member": index}))
}

pub(crate) fn member_bounds(editor: &mut Session, args: &Value) -> Option<CmdResult> {
    let (anchor, index, object) = active_member(editor)?;
    let (w, h, _) = object.frame()?;
    let min = super::objects::min_size(object);
    let position = match [p::f32(args, "x"), p::f32(args, "y")] {
        [Some(x), Some(y)] => Some((x, y)),
        [None, None] => None,
        _ => return Some(Err(CmdError::Params("Supply both `x` and `y`.".into()))),
    };
    if let (Some(_), Some(page)) = (position, p::u64(args, "page").and_then(|page| usize::try_from(page).ok()))
        && editor.layout().object(&anchor, editor.page_hint).is_some_and(|hit| hit.page != page)
    {
        return Some(Err(CmdError::Disabled("Move the shape within its current drawing canvas.".into())));
    }
    Some(edit_member(editor, &anchor, index, |frame, child| {
        let (sx, sy) = frame.scale;
        if let Some((x, y)) = position {
            child.x = coord((x - frame.rect.x) / sx);
            child.y = coord((y - frame.rect.y) / sy);
        }
        let width = member_side(p::f32(args, "width").map_or(w, |n| n / sx), min);
        let height = member_side(p::f32(args, "height").map_or(h, |n| n / sy), min);
        if (width, height) != (w, h) {
            child.obj.set_size(width, height);
        }
    }))
}

pub(crate) fn member_nudge(editor: &mut Session, dx: f32, dy: f32) -> Option<CmdResult> {
    let (anchor, index, _) = active_member(editor)?;
    let shift = |frame: PageFrame, child: &mut GroupChild| {
        let (sx, sy) = frame.scale;
        let distance = [dx / sx, dy / sy];
        transform_position(child, |n, axis| n + distance[axis]);
    };
    Some(edit_member(editor, &anchor, index, shift))
}

pub(crate) fn edit_member_object<T>(editor: &mut Session, position: &Pos, edit: impl FnOnce(&mut InlineObject) -> T) -> Option<Result<T, CmdError>> {
    let (anchor, index, _) = active_member(editor).filter(|(anchor, ..)| anchor == position)?;
    Some(update_canvas(editor, &anchor, |_, items| {
        let child = items.get_mut(index).ok_or_else(|| CmdError::Failed("The selected group member has been removed.".into()))?;
        Ok(edit(&mut child.obj))
    }))
}

pub fn style_mut(object: &mut InlineObject) -> Option<&mut CanvasStyle> {
    if let InlineObject::Group { canvas, .. } = object { canvas.as_mut() } else { None }
}
#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{Document, fill::Fill, para::ShapeKind, props::Rgb};

    fn command(editor: &mut Session, id: &str, args: Value) -> Value {
        editor.run(id, &args).unwrap_or_else(|error| panic!("{id}: {error}"))
    }

    fn empty(editor: &mut Session, id: &str) -> Value {
        command(editor, id, json!({}))
    }

    fn insert_shape(editor: &mut Session, kind: &str, width: f32, height: f32) {
        command(editor, "insert.shape", json!({"kind":kind,"width":width,"height":height}));
    }

    fn preset() -> Session {
        let mut doc = Session::new(Document::new());
        command(&mut doc, "insert.canvas", json!({"width":400,"height":300}));
        for (index, (kind, x, y, w, h)) in [("rectangle", 40, 30, 100.0, 40.0), ("ellipse", 200, 100, 50.0, 50.0)].into_iter().enumerate() {
            insert_shape(&mut doc, kind, w, h);
            command(&mut doc, "canvas.member", json!({"index":index,"x":x,"y":y}));
        }
        doc
    }

    fn body_canvas(editor: &Session) -> &InlineObject {
        editor.doc.body[0].as_para().unwrap().objects.iter().find(|obj| obj.is_canvas()).unwrap()
    }

    fn size(canvas: &InlineObject) -> (f32, f32) {
        let (w, h, _) = canvas.frame().unwrap();
        (w, h)
    }

    fn geometry(editor: &Session) -> Vec<(f32, f32, f32, f32)> {
        members(body_canvas(editor))
            .unwrap()
            .iter()
            .map(|child| {
                let (w, h) = size(&child.obj);
                (child.x, child.y, w, h)
            })
            .collect()
    }

    fn member_color(editor: &Session, index: usize) -> Option<&Fill> {
        let InlineObject::Shape { fill, .. } = &members(body_canvas(editor)).unwrap()[index].obj else { panic!("shape") };
        fill.as_ref()
    }

    fn pick(editor: &mut Session, index: usize) {
        command(editor, "select.member", json!({"index":index}));
    }

    #[test]
    fn insertion_targets_the_canvas_and_preserves_its_frame_and_story() {
        let mut editor = Session::new(Document::new());
        command(&mut editor, "text.insert", json!({"text":"Before canvas "}));
        empty(&mut editor, "insert.canvas");
        assert_eq!(size(body_canvas(&editor)), (432.0, 216.0));
        insert_shape(&mut editor, "ellipse", 100.0, 50.0);
        insert_shape(&mut editor, "star", 60.0, 60.0);
        assert_eq!(geometry(&editor), [(166.0, 83.0, 100.0, 50.0), (198.0, 90.0, 60.0, 60.0)]);
        command(&mut editor, "shape.fill", json!({"color":"FFF2CC"}));
        command(&mut editor, "shape.outline", json!({"color":"1F4E79","width":1.5}));
        let styles = body_canvas(&editor).canvas_style().unwrap();
        assert_eq!(styles.stroke, Some(Rgb(0x1F, 0x4E, 0x79)));
        assert_eq!(styles.stroke_width, 1.5);
        assert_eq!(styles.fill, Some(Fill::solid(Rgb(0xFF, 0xF2, 0xCC))));
        command(&mut editor, "canvas.member", json!({"index":1,"x":10,"y":20,"width":30}));
        assert_eq!(geometry(&editor)[1], (10.0, 20.0, 30.0, 60.0));
        command(&mut editor, "select.objects", json!({"index":0}));
        command(&mut editor, "insert.textBox", json!({"text":"Label"}));
        assert_eq!(editor.doc.body[0].as_para().unwrap().objects.len(), 1);
        assert_eq!(body_canvas(&editor).text_boxes().len(), 1);
        assert!(!editor.layout().pages.is_empty());
    }

    #[test]
    fn fit_expand_and_scale_have_distinct_geometry_and_undo() {
        let mut editor = preset();
        let steps = [
            ("canvas.fit", json!({}), (210.0, 120.0), [(0.0, 0.0, 100.0, 40.0), (160.0, 70.0, 50.0, 50.0)]),
            ("canvas.expand", json!({"by":20}), (230.0, 140.0), [(0.0, 0.0, 100.0, 40.0), (160.0, 70.0, 50.0, 50.0)]),
            ("canvas.scale", json!({"factor":0.5}), (115.0, 70.0), [(0.0, 0.0, 50.0, 20.0), (80.0, 35.0, 25.0, 25.0)]),
        ];
        for (id, args, frame, shapes) in steps {
            command(&mut editor, id, args);
            assert_eq!(size(body_canvas(&editor)), frame);
            assert_eq!(geometry(&editor), shapes);
        }
        let after = editor.doc.clone();
        assert!(editor.run("canvas.scale", &json!({"factor":0})).is_err());
        assert_eq!(editor.doc, after);
        empty(&mut editor, "edit.undo");
        assert_eq!(size(body_canvas(&editor)), (230.0, 140.0));
        assert_eq!(geometry(&editor)[1], (160.0, 70.0, 50.0, 50.0));
    }

    #[test]
    fn changes_to_a_selected_member_do_not_change_its_canvas_or_sibling() {
        let mut editor = preset();
        let in_text = editor.sel.clone();
        assert!(editor.run("select.member", &json!({"index":5})).is_err());
        pick(&mut editor, 1);
        assert_eq!(selected_member(&editor).map(|(_, index, _)| index), Some(1));
        assert_eq!(editor.sel, in_text);
        let initial_fill = member_color(&editor, 0).cloned();
        command(&mut editor, "shape.fill", json!({"color":"EE0000"}));
        assert_eq!(member_color(&editor, 1), Some(&Fill::solid(Rgb(0xEE, 0, 0))));
        assert_eq!(member_color(&editor, 0), initial_fill.as_ref());
        assert!(body_canvas(&editor).canvas_style().unwrap().fill.is_none());
        let (position, _, _) = selected_member(&editor).unwrap();
        let frame = editor.layout().object(&position, 0).unwrap().rect;
        command(&mut editor, "arrange.bounds", json!({"page":0,"x":frame.x+10.0,"y":frame.y+20.0,"width":60,"height":30}));
        assert_eq!(geometry(&editor)[1], (10.0, 20.0, 60.0, 30.0));
        assert_eq!(size(body_canvas(&editor)), (400.0, 300.0));
        command(&mut editor, "arrange.nudge", json!({"dx":6,"dy":-6}));
        assert_eq!(geometry(&editor)[1], (16.0, 14.0, 60.0, 30.0));
        assert!(editor.run("arrange.wrap", &json!({"wrap":"square"})).is_err());

        empty(&mut editor, "edit.copy");
        let copies: Vec<_> = editor.clipboard.as_ref().unwrap().blocks.iter().filter_map(Block::as_para).flat_map(|para| &para.objects).collect();
        assert!(matches!(copies.as_slice(), [InlineObject::Shape { kind: ShapeKind::Ellipse, .. }]));
        empty(&mut editor, "text.delete");
        assert_eq!(geometry(&editor), [(40.0, 30.0, 100.0, 40.0)]);
        assert_eq!(editor.sel, in_text);
        assert!(selected_member(&editor).is_none());
        empty(&mut editor, "edit.undo");
        assert_eq!(geometry(&editor).len(), 2);

        command(&mut editor, "select.objects", json!({"index":0}));
        pick(&mut editor, 0);
        command(&mut editor, "select.member", json!({"index":null}));
        assert!(selected_member(&editor).is_none());
        pick(&mut editor, 0);
        empty(&mut editor, "caret.docEnd");
        assert!(selected_member(&editor).is_none());
        empty(&mut editor, "edit.paste");
        let paragraph = editor.doc.body[0].as_para().unwrap();
        assert!(matches!(paragraph.objects.last(), Some(InlineObject::Shape { kind: ShapeKind::Ellipse, .. })));
    }

    #[test]
    fn member_index_and_canvas_are_stable_during_rejected_edits() {
        let mut editor = preset();
        pick(&mut editor, 1);
        for (id, args) in [
            ("text.insert", json!({"text":"x"})),
            ("text.newParagraph", json!({})),
            ("edit.paste", json!({"text":"x"})),
            ("edit.pasteText", json!({"text":"x"})),
        ] {
            let before = editor.doc.clone();
            assert!(matches!(editor.run(id, &args), Err(CmdError::Disabled(_))), "{id}");
            assert_eq!(editor.doc, before);
            assert_eq!(selected_member(&editor).unwrap().1, 1);
        }
        empty(&mut editor, "text.deleteWordBack");
        assert_eq!(geometry(&editor), [(40.0, 30.0, 100.0, 40.0)]);
        assert!(selected_member(&editor).is_none());
        insert_shape(&mut editor, "ellipse", 50.0, 50.0);
        insert_shape(&mut editor, "rectangle", 20.0, 20.0);
        pick(&mut editor, 1);
        command(&mut editor, "canvas.member", json!({"index":0,"delete":true}));
        assert!(selected_member(&editor).is_none());

        pick(&mut editor, 0);
        let baseline = (editor.doc.clone(), editor.sel.clone(), editor.undo_depth());
        for (id, args) in [
            ("insert.pageBreak", json!({})),
            ("insert.blankPage", json!({})),
            ("insert.table", json!({"rows":1,"cols":1})),
            ("table.quick", json!({})),
            ("insert.equation", json!({})),
            ("insert.symbol", json!({"char":"§"})),
            ("insert.field", json!({"instr":"AUTHOR"})),
        ] {
            let result = editor.run(id, &args);
            assert!(result.is_err(), "{id}");
            if matches!(id, "insert.pageBreak" | "insert.blankPage") {
                assert!(matches!(result, Err(CmdError::Disabled(_))), "{id}");
            }
            assert_eq!((&editor.doc, &editor.sel, editor.undo_depth()), (&baseline.0, &baseline.1, baseline.2));
            assert_eq!(selected_member(&editor).unwrap().1, 0);
        }
        let (position, _, _) = selected_member(&editor).unwrap();
        let hit = editor.layout().object(&position, 0).unwrap();
        let before = geometry(&editor);
        let destination = json!({"page":hit.page+1,"x":hit.rect.x+5.0,"y":hit.rect.y+5.0});
        assert!(matches!(editor.run("arrange.bounds", &destination), Err(CmdError::Disabled(_))));
        assert_eq!(geometry(&editor), before);
        command(&mut editor, "arrange.bounds", json!({"page":hit.page,"x":hit.rect.x+5.0,"y":hit.rect.y+5.0}));
        assert_eq!((geometry(&editor)[0].0, geometry(&editor)[0].1), (5.0, 5.0));
    }
}
