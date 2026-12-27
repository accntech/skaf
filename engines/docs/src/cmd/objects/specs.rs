use super::arrange::{MAX_OFFSET, align_on_page, bounds, copy_to, move_with_text, position_on_page, unalign};
use super::availability::{
    can_group, has_any_movable, has_any_picture, has_any_shape, has_floating, has_group, has_movable, has_object, has_picture, has_placeable,
    has_shape, has_shape_or_canvas, has_sizable, is_shape_or_canvas,
};
use super::embedded::{has_embedded_file, save_embedded};
use super::group::{add_object, group, ungroup};
use super::picture::{
    FrameSelection, border_picture, change_picture, color, compress, corrections, crop, cropped_original_size, each_picture, effects, icon_color,
    remove_background_command, reset, size, style_picture, transparency,
};
use super::select::{
    alt_text, edit_obj, object_at_index, objects_list, select_object, with_float, with_floats_matching, with_movable_floats, with_obj,
};
use super::shape::{NO_TEXT_BOX, can_link, has_text_box, link_text_box, set_text_body, shape_effects, shape_outline, text_box_target};
use super::{CmdError, CommandSpec, InlineObject, Spin, TextVert, VAlign, Wrap, WrapText, json, p, sel_result};
use crate::{CmdResult, Session};
use serde::Deserialize;
use serde_json::Value;

/// Register picture editing, object placement, and shape actions in their
/// command browser order. The shape group also covers text boxes and canvases.
pub fn specs() -> Vec<CommandSpec> {
    picture_commands().into_iter().chain(arrangement_commands()).chain(shape_commands()).collect()
}

fn picture_commands() -> impl IntoIterator<Item = CommandSpec> {
    [
        CommandSpec::new("picture.size", "Set image dimensions", "Picture Format › Size", size)
            .params(
                r#"{"width"?: pt, "height"?: pt, "lockAspect"?: bool, "scale"?: percent, "original"?: bool}  (Use 1–4000 pt for a new dimension. Supply one dimension to preserve proportions, or set lockAspect to false. Scaling uses the current size by default. Set original to use the cropped source at 96 ppi, or use original alone to restore that size. Proportional sizing reduces both dimensions to fit the limit. Untouched dimensions keep their values, including zero for a line.)"#,
            )
            .when(has_sizable),
        CommandSpec::new("picture.crop", "Crop image", "Picture Format › Size", crop)
            .params(
                r#"{"left"?: fraction, "top"?: fraction, "right"?: fraction, "bottom"?: fraction, "width"?: pt, "height"?: pt}  (Each edge defaults to zero. Crop up to 0.95 of the source per axis, leaving at least 5% visible. Optional display dimensions change with the crop in one undo step. A floating image shifts with its left and top edges to keep the retained pixels in place.)"#,
            )
            .when(has_picture),
        // Scripts can still address picture descriptions by the older command name.
        CommandSpec::new("picture.altText", "Describe image", "Picture Format › Accessibility", picture_alt_text)
        .params(r#"Describe the object in "text". Optionally supply a "title" or mark the object as "decorative" with a boolean."#)
        .when(has_picture),
        CommandSpec::new("object.altText", "Describe object", "Shape Format › Accessibility", alt_text)
            .params(r#"{"text"?: string, "title"?: string, "decorative"?: bool}  (Edit accessibility details for a selected shape, picture, chart, group or text box.)"#)
            .when(has_object),
        CommandSpec::new("object.saveEmbedded", "Save Embedded File As", "Picture Context Menu", save_embedded)
            .pure()
            .params(r#"{"path"?: string} → {saved, path?, name, part?, bytes?}  (Extract the embedded bytes under their original filename. Omit path to pick a destination. Links, OLE storage, OpenDocument files and ordinary pictures cannot be extracted. The destination cannot refer to any open document, even through an alias.)"#)
            .when(has_embedded_file),
        CommandSpec::new("picture.corrections", "Adjust light and sharpness", "Picture Format › Adjust", corrections)
        .params(r#"Set any of "brightness", "contrast" and "sharpen" with a value from -100 to 100."#)
        .when(has_any_picture),
        CommandSpec::new("picture.color", "Adjust image color", "Picture Format › Adjust", color)
        .params(r#"Choose grayscale, sepia, washout, blackAndWhite, saturation or tint for "mode". Optional "saturation" ranges from 0 to 400."#)
        .when(has_any_picture),
        CommandSpec::new("picture.iconColor", "Icon Color", "Picture Format › Adjust", icon_color)
        .params(r#"{"color": "RRGGBB"}"#)
        .when(has_any_picture),
        CommandSpec::new("picture.effects", "Add image effects", "Picture Format › Adjust", effects)
        .params(r#"{"effect": "blur|sharpen|invert|posterize|pixelate|none"}  (Choose one picture effect or clear it with none.)"#)
        .when(has_any_picture),
        CommandSpec::new("picture.transparency", "Adjust image opacity", "Picture Format › Adjust", transparency)
        .params(r#"{"percent": 0..100}"#)
        .when(has_any_picture),
        CommandSpec::new("picture.removeBackground", "Isolate foreground", "Picture Format › Adjust", remove_background_command)
        .params(r#"{"tolerance"?: 0..255}"#)
        .when(has_any_picture),
        CommandSpec::new("picture.compress", "Reduce image size", "Picture Format › Adjust", compress)
        .params(r#"{"maxPixels"?: n}"#)
        .when(has_any_picture),
        CommandSpec::new("picture.reset", "Restore original image", "Picture Format › Adjust", |s, v| each_picture(s, |s| reset(s, v))).when(has_any_picture),
        CommandSpec::new("picture.change", "Replace image", "Picture Format › Adjust", change_picture)
        .params(r#"Specify the replacement using a file "path" or base64 image "data"."#)
        .when(has_picture),
        CommandSpec::new("picture.style", "Apply image style", "Picture Format › Picture Styles", style_picture)
        .params(r#"{"style": "simpleFrame|thickFrame|rounded|softEdge|shadow"}  (Apply a new preset to both styling and border.)"#)
        .when(has_any_picture),
        CommandSpec::new("picture.border", "Set image border", "Picture Format › Picture Styles", border_picture)
        .params(r#"{"color"?: "RRGGBB", "width"?: px}  (Set a new outline for this picture.)"#)
        .when(has_any_picture),
    ]
}

fn arrangement_commands() -> impl IntoIterator<Item = CommandSpec> {
    const GROUP: &str = "Layout › Arrange";
    fn assign_layer<const FRONT: bool>(session: &mut Session, _: &Value) -> CmdResult {
        let layer = if FRONT { Wrap::InFrontOfText } else { Wrap::BehindText };
        with_float(session, |object| object.wrap = layer)
    }

    [
        CommandSpec::new("arrange.rotate", "Turn or flip", "Layout › Arrange", rotate_increment)
        .params(r#"{"direction": "right|left|flipVertical|flipHorizontal"}  (Mirror or turn the selected picture, shape or text box by a quarter turn. Pixel data is unchanged.)"#)
        .when(has_any_movable),
        CommandSpec::new("arrange.rotation", "Set rotation angle", "Layout › Arrange", rotate_exact)
        .params(r#"{"degrees": number, "flipH"?: bool, "flipV"?: bool}  (Set the clockwise angle of a picture, shape or text box. Angles wrap after each full turn.)"#)
        .when(has_any_movable),
        CommandSpec::new("arrange.wrap", "Choose text wrapping", "Layout › Arrange", wrap_mode)
        .params(r#"Set "wrap" to inline, square, tight, through, topAndBottom, behindText or inFrontOfText."#)
        .when(has_placeable),
        CommandSpec::new("arrange.wrapText", "Wrap Text Sides", "Layout › Arrange", wrap_sides)
        .params(r#"{"side": "bothSides|left|right|largest"}  (Choose where text can wrap in Square, Tight or Through mode. The largest option picks the wider gap separately on each line.)"#)
        .when(has_placeable),
        CommandSpec::new("arrange.moveWithText", "Move with Text", "Layout › Arrange › Wrap Text", |s, v| move_with_text(s, p::bool(v, "value").unwrap_or(true)))
            .params(r#"{"value": bool}  (Enable to follow the paragraph vertically. Disable to keep the current page position.)"#)
            .when(|s| has_placeable(s).or_else(|| has_floating(s))),
        CommandSpec::new("arrange.position", "Place on page", GROUP, position_on_page)
        .params(r#"{"preset"?: "topLeft|topCenter|topRight|middleLeft|middleCenter|middleRight|bottomLeft|bottomCenter|bottomRight", "x"?: pt, "y"?: pt}  (Pick an anchor on the page or enter offsets in points.)"#)
        .when(has_placeable),
        CommandSpec::new("arrange.bringForward", "Move forward one layer", GROUP, assign_layer::<true>).when(has_placeable),
        CommandSpec::new("arrange.sendBackward", "Move back one layer", GROUP, assign_layer::<false>).when(has_placeable),
        CommandSpec::new("arrange.align", "Align selected items", GROUP, align_on_page)
        .params(r#"{"value": "left|center|right"}  (Choose the horizontal reference edge or center.)"#)
        .when(has_placeable),
        CommandSpec::new("arrange.selectionPane", "Manage selection", "Layout › Arrange", objects_list).pure(),
        CommandSpec::new("arrange.bounds", "Move or Resize", "Layout › Arrange", bounds)
            .params(r#"{"width"?: pt, "height"?: pt, "x"?: pt, "y"?: pt, "page"?: n, "to"?: Pos}  (Set the top left corner in points on the current page or a zero-based page index. Coordinates make inline objects float. Use to for an inline move to a text position.)"#)
            .when(has_movable),
        CommandSpec::new("arrange.copyTo", "Copy to", "Layout › Arrange", copy_to)
            .params(r#"{"x": pt, "y": pt, "page"?: n} | {"to": Pos}  (Select the duplicate at the specified top left corner, or use to for an inline duplicate. The clipboard and original object stay intact.)"#)
            .when(has_placeable),
        CommandSpec::new("arrange.nudge", "Nudge", "Layout › Arrange", nudge)
        .params(r#"{"dx"?: pt, "dy"?: pt}"#)
        .when(has_floating),
        CommandSpec::new("arrange.group", "Group selected items", "Layout › Arrange", group)
            .params(r#"{}  (Combine the active picture, shape or text box with the objects added through select.addObject.)"#)
            .when(can_group),
        CommandSpec::new("arrange.ungroup", "Ungroup", "Layout › Arrange", ungroup).when(has_group),
        CommandSpec::new("select.addObject", "Add Object to Selection", "Home › Editing › Select", add_object)
            .params(r#"{"pos"?: Pos, "index"?: n, "objects"?: [Pos | n]}  (Supply a position or a Selection Pane index for each object. The first object starts the selection if needed.)"#)
            .pure(),
        CommandSpec::new("select.objects", "Select drawing items", "Home › Editing › Select", select_index)
        .params(r#"{"index"?: n}"#)
        .pure(),
    ]
}

fn canvas_command(
    id: &'static str,
    title: &'static str,
    section: &'static str,
    run: fn(&mut Session, &Value) -> CmdResult,
    arguments: &'static str,
) -> CommandSpec {
    CommandSpec::new(id, title, section, run).when(has_shape_or_canvas).params(arguments)
}

fn shape_commands() -> impl IntoIterator<Item = CommandSpec> {
    [
        canvas_command(
            "shape.outline", "Set shape stroke", "Shape Format › Shape Styles", shape_outline,
            r#"{"color"?: "RRGGBB" | null, "width"?: pt, "compound"?: "sng|dbl|thickThin|thinThick|tri", "dash"?: "solid|dot|dash|lgDash|dashDot|lgDashDot|lgDashDotDot|sysDash|sysDot|sysDashDot|sysDashDotDot", "cap"?: "flat|rnd|sq", "arrow"?: "none|start|end|both", "startArrow"?: "none|triangle|stealth|diamond|oval|arrow"|{"kind": string, "width"?: "sm|med|lg", "length"?: "sm|med|lg"}|null, "endArrow"?: "none|triangle|stealth|diamond|oval|arrow"|{"kind": string, "width"?: "sm|med|lg", "length"?: "sm|med|lg"}|null}  (Edit the outline of the selected shapes or the border of a canvas.)"#,
        ),
        canvas_command(
            "shape.size", "Size", "Shape Format › Size",
            |editor, args| FrameSelection::Shapes.resize(editor, args, cropped_original_size),
            r#"{"width"?: pt, "height"?: pt, "lockAspect"?: bool, "scale"?: percent}  (Resize the selected shapes, canvases and text boxes by length or percentage. This includes the box being edited.)"#,
        ),
        canvas_command(
            "shape.rotation", "Rotation", "Shape Format › Arrange",
            |editor, args| run_rotation(editor, args, is_shape_or_canvas),
            r#"{"degrees": number, "flipH"?: bool, "flipV"?: bool}  (Rotate or mirror all selected shapes, canvases and text boxes, including the box being edited.)"#,
        ),
        CommandSpec::new("shape.effects", "Add shape effects", "Shape Format › Shape Styles", shape_effects)
            .params(
                r#"{"shadow"?: preset|{"preset"?, "color"?: "RRGGBB", "transparency"?: %, "blur"?: pt, "distance"?: pt, "angle"?: deg}|null, "glow"?: pt|{"color"?: "RRGGBB", "size"?: pt, "transparency"?: %}|null, "softEdge"?: pt|null}  (Each selected shape keeps any effect you omit. Choose offsetCenter, offsetLeft, offsetRight, offsetTop, offsetBottom, offsetTopLeft, offsetTopRight, offsetBottomLeft or offsetBottomRight for a shadow.)"#,
            )
            .when(has_any_shape),
        CommandSpec::new("shape.change", "Change Shape", "Shape Format › Insert Shapes", change_shape)
        .params(r#"{"kind": string}"#)
        .when(has_shape),
        text_box_command("shape.textDirection","Orient shape text",set_direction)
            .params(r#"{"dir": "horz|vert|vert270|wordArtVert"}  (Set box text horizontally, rotate it clockwise or counterclockwise, or stack the characters.)"#).when(has_text_box),
        text_box_command("shape.alignText","Position shape text",align_text)
            .params(r#"{"anchor": "t|ctr|b"}  (Choose the first, middle or last position in the direction of line progression.)"#).when(has_text_box),
        text_box_command("shape.link","Connect text boxes",link_text_box)
            .params(r#"{"target": Pos | n}  (Identify an empty overflow box by text position or Selection Pane index.)"#).when(can_link),
        text_box_command("shape.breakLink","Break Link",break_link)
            .params(r#"{}  (Stop text flow here. Later boxes resume displaying their own content.)"#).when(has_next_box),
    ]
}

fn picture_alt_text(editor: &mut Session, args: &Value) -> CmdResult {
    p::req_str(args, "text")?;
    alt_text(editor, args)
}

fn rotate_increment(editor: &mut Session, args: &Value) -> CmdResult {
    let transform = match p::str(args, "direction") {
        None | Some("right") => Spin::new(90., false, false),
        Some("left") => Spin::new(270., false, false),
        Some("flipH" | "flipHorizontal") => Spin::new(0., true, false),
        Some("flipV" | "flipVertical") => Spin::new(0., false, true),
        Some(direction) => return Err(CmdError::Params(format!("unknown direction `{direction}`"))),
    };
    with_movable_floats(editor, |position| position.set_spin(position.spin().within(transform)))
}

fn run_rotation(editor: &mut Session, args: &Value, eligible: impl Fn(&InlineObject) -> bool) -> CmdResult {
    let degrees = p::req_f32(args, "degrees")?;
    let mirror = (p::bool(args, "flipH"), p::bool(args, "flipV"));
    with_floats_matching(editor, eligible, |frame| {
        let previous = frame.spin();
        let next = Spin::new(degrees, mirror.0.unwrap_or(previous.flip_h()), mirror.1.unwrap_or(previous.flip_v()));
        frame.set_spin(next);
    })
}

fn rotate_exact(editor: &mut Session, args: &Value) -> CmdResult {
    run_rotation(editor, args, |object| object.is_drawing() && !matches!(object, InlineObject::Graphic { .. }))
}

fn wrap_mode(editor: &mut Session, args: &Value) -> CmdResult {
    let mode = args.get("wrap").map(Wrap::deserialize).transpose().map_err(|error| CmdError::Params(error.to_string()))?.unwrap_or(Wrap::Square);
    with_float(editor, |frame| frame.wrap = mode)
}

fn wrap_sides(editor: &mut Session, args: &Value) -> CmdResult {
    let requested = p::str(args, "side").unwrap_or("bothSides");
    let side = WrapText::from_ooxml(requested).ok_or_else(|| CmdError::Params(format!("unknown side {requested:?}")))?;
    with_float(editor, |frame| frame.wrap_text = side)
}

fn nudge(editor: &mut Session, args: &Value) -> CmdResult {
    let [dx, dy] = ["dx", "dy"].map(|axis| p::f32(args, axis).unwrap_or(0.).clamp(-MAX_OFFSET, MAX_OFFSET));
    match crate::cmd::canvas::member_nudge(editor, dx, dy) {
        Some(result) => result,
        None => {
            unalign(editor)?;
            with_float(editor, |frame| {
                (frame.x, frame.y) = ((frame.x + dx).clamp(-MAX_OFFSET, MAX_OFFSET), (frame.y + dy).clamp(-MAX_OFFSET, MAX_OFFSET));
            })
        }
    }
}

fn select_index(editor: &mut Session, args: &Value) -> CmdResult {
    let marker = usize::try_from(p::u64(args, "index").unwrap_or_default()).ok().and_then(|index| object_at_index(editor, index));
    select_object(editor, &marker.ok_or_else(|| CmdError::Failed("no such object".into()))?);
    sel_result(editor)
}

fn change_shape(editor: &mut Session, args: &Value) -> CmdResult {
    use document::para::ShapeKind;
    let replacement = args
        .get("kind")
        .map(ShapeKind::deserialize)
        .transpose()
        .map_err(|error| CmdError::Params(error.to_string()))?
        .unwrap_or(ShapeKind::Rectangle);
    with_obj(editor, |item| {
        if let InlineObject::Shape { kind, extra, .. } = item {
            *kind = replacement;
            extra.odf_geometry = None;
        }
    })
}

fn set_direction(editor: &mut Session, args: &Value) -> CmdResult {
    let orientation = match p::str(args, "dir") {
        None | Some("horz" | "horizontal") => TextVert::Horz,
        Some("vert" | "rotate90") => TextVert::Vert,
        Some("vert270" | "rotate270") => TextVert::Vert270,
        Some("wordArtVert" | "stacked") => TextVert::Stacked,
        Some(name) => return Err(CmdError::Params(format!("unknown text direction `{name}`"))),
    };
    set_text_body(editor, |body| body.vert = orientation)
}

fn align_text(editor: &mut Session, args: &Value) -> CmdResult {
    let alignment = match p::str(args, "anchor") {
        None | Some("t" | "top") => VAlign::Top,
        Some("ctr" | "middle" | "center") => VAlign::Center,
        Some("b" | "bottom") => VAlign::Bottom,
        Some(name) => return Err(CmdError::Params(format!("unknown text alignment `{name}`"))),
    };
    set_text_body(editor, |body| body.anchor = alignment)
}

fn break_link(editor: &mut Session, _: &Value) -> CmdResult {
    let (anchor, part) = text_box_target(editor).ok_or_else(|| CmdError::Disabled(NO_TEXT_BOX.into()))?;
    let body = &mut editor.doc.parts.get_mut(&part).ok_or_else(|| CmdError::Failed("text box vanished".into()))?.body;
    body.next.take().ok_or_else(|| CmdError::Disabled("This text box has no link to remove.".into()))?;
    edit_obj(editor, &anchor, |_| {})?;
    Ok(json!({"textBox": part}))
}

fn text_box_command(id: &'static str, label: &'static str, action: fn(&mut Session, &Value) -> CmdResult) -> CommandSpec {
    CommandSpec::new(id, label, "Shape Format › Text", action)
}

fn has_next_box(editor: &Session) -> Option<&'static str> {
    let linked = text_box_target(editor).and_then(|(_, key)| editor.doc.parts.get(&key)).is_some_and(|part| part.body.next.is_some());
    (!linked).then_some("Select a text box with an outgoing link.")
}
