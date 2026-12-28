//! Shape commands that format geometry effects or edit a text-box story.
use super::select::{edit_obj, first_selected, object_at_index, picked_objects, target_objects};
use super::{CmdError, CmdResult, InlineObject, Pos, Rgb, Session, StoryRef, TextBody, Value, json, p};
use document::{
    MAX_LINKED_BOXES, PartKind,
    effects::{Glow, Shadow, ShapeEffects},
    para::OBJ,
};

pub(super) const NO_TEXT_BOX: &str = "select a text box first";
const LINKED: &str = "Remove the existing text box link before adding a new one.";

fn box_part(editor: &Session, item: &InlineObject) -> Option<u32> {
    let InlineObject::Shape { story: Some(part), .. } = item else { return None };
    editor.doc.parts.get(part).filter(|record| record.kind == PartKind::TextBox).map(|_| *part)
}

fn story_target(editor: &Session) -> Option<(Pos, u32)> {
    let StoryRef(Some(id)) = editor.sel.drag.end.story else { return None };
    if editor.doc.parts.get(&id)?.kind != PartKind::TextBox {
        return None;
    }
    let mut marker = editor.text_box_anchor(id)?;
    marker.off = marker.off.checked_sub(OBJ.len_utf8())?;
    Some((marker, id))
}

/// Return the selected shape's text box or the text box the caret is editing.
pub fn text_box_target(editor: &Session) -> Option<(Pos, u32)> {
    first_selected(editor).and_then(|(marker, item)| box_part(editor, item).map(|id| (marker, id))).or_else(|| story_target(editor))
}

/// All selected text boxes, or the caret's text box if there is no object selection.
pub fn text_box_targets(editor: &Session) -> Vec<(Pos, u32)> {
    let selected = target_objects(editor, |item| box_part(editor, item).is_some());
    if selected.is_empty() && first_selected(editor).is_none() && picked_objects(editor).is_empty() {
        return story_target(editor).into_iter().collect();
    }
    selected.into_iter().filter_map(|(marker, item)| box_part(editor, &item).map(|id| (marker, id))).collect()
}

pub(super) fn has_text_box(editor: &Session) -> Option<&'static str> {
    text_box_targets(editor).is_empty().then_some(NO_TEXT_BOX)
}

pub(crate) fn set_text_body(editor: &mut Session, apply: impl Fn(&mut TextBody)) -> CmdResult {
    let mut response = None;
    for (marker, id) in text_box_targets(editor) {
        let part = editor.doc.parts.get_mut(&id).ok_or_else(|| CmdError::Failed("The requested text box has been removed.".into()))?;
        apply(&mut part.body);
        response = Some((id, part.body));
        edit_obj(editor, &marker, |_| {})?;
    }
    let (id, body) = response.ok_or_else(|| CmdError::Disabled(NO_TEXT_BOX.into()))?;
    Ok(json!({ "textBox": id, "body": body }))
}

pub(super) fn can_link(editor: &Session) -> Option<&'static str> {
    match text_box_target(editor) {
        Some((_, id)) => editor.doc.parts.get(&id).and_then(|part| part.body.next).map(|_| LINKED),
        None => Some(NO_TEXT_BOX),
    }
}

pub(super) fn link_text_box(editor: &mut Session, args: &Value) -> CmdResult {
    let (source_marker, source) = text_box_target(editor).ok_or_else(|| CmdError::Disabled(NO_TEXT_BOX.into()))?;
    let requested = args.get("target").ok_or_else(|| CmdError::Params("Identify the receiving text box in `target`.".into()))?;
    let target_marker = if let Some(index) = requested.as_u64() {
        usize::try_from(index).ok().and_then(|index| object_at_index(editor, index))
    } else {
        crate::cmd::parse_pos(requested)
    }
    .ok_or_else(|| CmdError::Params("The chosen position has no object.".into()))?;
    let target = editor
        .doc
        .para_at(&target_marker)
        .and_then(|paragraph| paragraph.object_at(target_marker.off))
        .and_then(|item| box_part(editor, item))
        .ok_or_else(|| CmdError::Params("Choose a text box as the target.".into()))?;
    if editor.doc.parts.get(&source).and_then(|part| part.body.next).is_some() {
        return Err(CmdError::Failed(LINKED.into()));
    }

    let chains = editor.doc.text_box_chains();
    let source_chain = chains.iter().find(|chain| chain.contains(&source));
    if target == source || source_chain.is_some_and(|chain| chain.contains(&target)) {
        return Err(CmdError::Failed("Link to a text box outside this box's existing chain.".into()));
    }
    if editor.doc.parts.values().any(|part| part.kind == PartKind::TextBox && part.body.next == Some(target)) {
        return Err(CmdError::Failed("The destination already receives text from another box.".into()));
    }
    let source_boxes = source_chain.map_or(1, Vec::len);
    let target_boxes = chains.iter().find(|chain| chain.first() == Some(&target)).map_or(1, Vec::len);
    if source_boxes + target_boxes > MAX_LINKED_BOXES {
        return Err(CmdError::Failed(format!("a text box chain can contain at most {MAX_LINKED_BOXES} boxes")));
    }
    if !editor.doc.story_is_empty(StoryRef::part(target)) {
        return Err(CmdError::Failed("Choose an empty text box to receive the linked text.".into()));
    }

    if let Some(part) = editor.doc.parts.get_mut(&source) {
        part.body.next = Some(target);
    }
    for marker in [&source_marker, &target_marker] {
        edit_obj(editor, marker, |_| {})?;
    }
    Ok(json!({ "textBox": source, "next": target }))
}

fn color(args: &Value, default: Rgb) -> Rgb {
    p::str(args, "color").and_then(Rgb::parse).unwrap_or(default)
}

fn named_shadow(name: &str) -> Result<Shadow, CmdError> {
    Shadow::preset(name).ok_or_else(|| CmdError::Params(format!("unknown shadow preset `{name}`")))
}

fn shadow(value: &Value) -> Result<Option<Shadow>, CmdError> {
    let result = match value {
        Value::Null | Value::Bool(false) => None,
        Value::Bool(true) => Some(Shadow::default()),
        Value::String(name) if name == "none" => None,
        Value::String(name) => Some(named_shadow(name)?),
        Value::Object(_) => {
            let preset = p::str(value, "preset").map_or_else(|| Ok(Shadow::default()), named_shadow)?;
            Some(Shadow {
                color: color(value, preset.color),
                transparency: p::f32(value, "transparency").unwrap_or(preset.transparency),
                blur: p::f32(value, "blur").unwrap_or(preset.blur),
                distance: p::f32(value, "distance").unwrap_or(preset.distance),
                angle: p::f32(value, "angle").unwrap_or(preset.angle),
                rot_with_shape: preset.rot_with_shape,
            })
        }
        _ => return Err(CmdError::Params("Use a preset name, an object or null for `shadow`.".into())),
    };
    Ok(result)
}

fn glow(value: &Value) -> Result<Option<Glow>, CmdError> {
    let default = Glow::default();
    let result = match value {
        Value::Null | Value::Bool(false) => None,
        Value::Bool(true) => Some(default),
        Value::Number(size) => Some(default.with_radius(size.as_f64().unwrap_or_default() as f32)),
        Value::Object(_) => Some(Glow::new(
            color(value, default.color),
            p::f32(value, "size").unwrap_or(default.falloff.radius),
            p::f32(value, "transparency").unwrap_or(default.falloff.transparency),
        )),
        _ => return Err(CmdError::Params("Give `glow` as points, an object or null.".into())),
    };
    Ok(result)
}

/// Apply a tri-state patch. Omitted keys retain the shape's existing settings.
struct Effects {
    shadow: Option<Option<Shadow>>,
    glow: Option<Option<Glow>>,
    soft_edge: Option<Option<f32>>,
}

impl Effects {
    fn read(args: &Value) -> Result<Self, CmdError> {
        let shadow = args.get("shadow").map(shadow).transpose()?;
        let glow = args.get("glow").map(glow).transpose()?;
        let soft_edge = match args.get("softEdge") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::Number(size)) => Some(size.as_f64().map(|value| value as f32)),
            _ => return Err(CmdError::Params("Set `softEdge` to a radius in points or null.".into())),
        };
        Ok(Self { shadow, glow, soft_edge })
    }

    fn apply(&self, current: ShapeEffects) -> ShapeEffects {
        ShapeEffects {
            shadow: self.shadow.unwrap_or(current.shadow),
            glow: self.glow.unwrap_or(current.glow),
            soft_edge: self.soft_edge.unwrap_or(current.soft_edge),
        }
        .sanitized()
    }
}

pub(super) fn shape_effects(editor: &mut Session, args: &Value) -> CmdResult {
    let update = Effects::read(args)?;
    let selected = target_objects(editor, |item| matches!(item, InlineObject::Shape { .. }));
    if selected.is_empty() {
        return Err(CmdError::Disabled("Choose a shape first.".into()));
    }
    let count = selected.len();
    let mut last = ShapeEffects::default();
    for (marker, _) in selected {
        edit_obj(editor, &marker, |item| {
            if let InlineObject::Shape { effects, float, .. } = item {
                *effects = update.apply(*effects);
                float.effect = effects.extent();
            }
        })
        .map(|item| {
            if let InlineObject::Shape { effects, .. } = item {
                last = effects;
            }
        })?;
    }
    Ok(json!({ "shapes": count, "effects": last }))
}

fn parse_arrow_end(value: &Value, key: &str) -> Result<Option<document::connector::ArrowStyle>, CmdError> {
    use document::connector::ArrowStyle;

    match value {
        Value::Null => Ok(None),
        Value::String(kind) if kind == "none" => Ok(None),
        Value::String(kind) => {
            ArrowStyle::from_drawingml(kind, None, None).map(Some).ok_or_else(|| CmdError::Params(format!("unknown `{key}` kind `{kind}`")))
        }
        Value::Object(_) => {
            let kind = p::str(value, "kind")
                .or_else(|| p::str(value, "type"))
                .ok_or_else(|| CmdError::Params(format!("Give `{key}.kind` as none, triangle, stealth, diamond, oval or arrow.")))?;
            if kind == "none" {
                return Ok(None);
            }
            let size = |field: &str| match value.get(field) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(text)) => Ok(Some(text.as_str())),
                Some(_) => Err(CmdError::Params(format!("Choose sm, med or lg for `{key}.{field}`."))),
            };
            let width = size("width")?;
            let length = size("length")?;
            ArrowStyle::from_drawingml(kind, width, length).map(Some).ok_or_else(|| CmdError::Params(format!("unknown `{key}` settings")))
        }
        _ => Err(CmdError::Params(format!("Choose none, triangle, stealth, diamond, oval, arrow, an object or null for `{key}`."))),
    }
}

pub(super) fn shape_outline(editor: &mut Session, args: &Value) -> CmdResult {
    use document::{
        connector::{ArrowStyle, LineCap, LineCompound, supports_arrows},
        line_dash::LineDash,
    };

    let color = args
        .get("color")
        .map(|value| {
            if value.is_null() {
                Ok(None)
            } else {
                value.as_str().and_then(Rgb::parse).map(Some).ok_or_else(|| CmdError::Params("Give `color` as an RRGGBB string or null.".into()))
            }
        })
        .transpose()?;
    let width = p::f32(args, "width").map(|width| width.clamp(0., 72.));
    let compound = args
        .get("compound")
        .map(|value| {
            let label = value
                .as_str()
                .ok_or_else(|| CmdError::Params("Choose sng, dbl, thickThin, thinThick or tri for `compound`.".into()))?;
            LineCompound::from_ooxml(label).ok_or_else(|| CmdError::Params(format!("unknown `compound` style `{label}`")))
        })
        .transpose()?;
    let dash = args
        .get("dash")
        .map(|value| {
            let label = value.as_str().ok_or_else(|| {
                CmdError::Params(
                    "Choose solid, dot, dash, lgDash, dashDot, lgDashDot, lgDashDotDot, sysDash, sysDot, sysDashDot or sysDashDotDot for `dash`."
                        .into(),
                )
            })?;
            let pattern = LineDash::from_ooxml(label);
            if pattern.is_solid() && label != "solid" {
                return Err(CmdError::Params(format!("unknown `dash` preset `{label}`")));
            }
            Ok(pattern)
        })
        .transpose()?;
    let cap = args
        .get("cap")
        .map(|value| {
            let label = value.as_str().ok_or_else(|| CmdError::Params("Choose flat, rnd or sq for `cap`.".into()))?;
            let cap = LineCap::from_ooxml(label);
            if cap.is_flat() && label != "flat" {
                return Err(CmdError::Params(format!("unknown `cap` style `{label}`")));
            }
            Ok(cap)
        })
        .transpose()?;
    let arrow = args
        .get("arrow")
        .map(|value| match value.as_str() {
            Some("none") => Ok((false, false)),
            Some("start") => Ok((true, false)),
            Some("end") => Ok((false, true)),
            Some("both") => Ok((true, true)),
            _ => Err(CmdError::Params("Choose none, start, end or both for `arrow`.".into())),
        })
        .transpose()?;
    let start_arrow = args.get("startArrow").map(|value| parse_arrow_end(value, "startArrow")).transpose()?;
    let end_arrow = args.get("endArrow").map(|value| parse_arrow_end(value, "endArrow")).transpose()?;

    let targets = target_objects(editor, super::availability::is_shape_or_canvas);
    let count = targets.len();
    if count == 0 {
        return Err(CmdError::Disabled("Choose a shape first.".into()));
    }
    let mut last = None;
    for (position, _) in targets {
        last = Some(edit_obj(editor, &position, |object| {
            let can_arrow = supports_arrows(object);
            if let InlineObject::Shape { stroke, stroke_width, extra, .. } = object {
                if let Some(color) = color {
                    *stroke = color;
                    extra.outline_fill = None;
                }
                if let Some(width) = width {
                    *stroke_width = width;
                }
                if let Some(compound) = compound {
                    extra.compound = compound;
                }
                if let Some(dash) = &dash {
                    extra.dash.clone_from(dash);
                }
                if let Some(cap) = cap {
                    extra.cap = cap;
                }
                if can_arrow {
                    if let Some((start, end)) = arrow {
                        extra.arrow_start = start;
                        extra.arrow_end = end;
                        if !start {
                            extra.start_style = ArrowStyle::default();
                        }
                        if !end {
                            extra.end_style = ArrowStyle::default();
                        }
                    }
                    if let Some(start) = start_arrow {
                        extra.arrow_start = start.is_some();
                        extra.start_style = start.unwrap_or_default();
                    }
                    if let Some(end) = end_arrow {
                        extra.arrow_end = end.is_some();
                        extra.end_style = end.unwrap_or_default();
                    }
                }
            } else if let Some(style) = crate::cmd::canvas::style_mut(object) {
                if let Some(color) = color {
                    style.stroke = color;
                }
                if let Some(width) = width {
                    style.stroke_width = width;
                }
            }
        })?);
    }
    let serialized = last.and_then(|object| serde_json::to_value(object).ok()).unwrap_or(Value::Null);
    Ok(json!({"object": serialized, "count": count}))
}
