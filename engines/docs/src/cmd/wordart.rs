//! Format decorative text at the caret, in a selection, or throughout a text box.
use serde_json::{Value, json};
use skaf_docs_model::{
    Paragraph, PartKind, Pos, StoryRef,
    connector::ShapeExtra,
    effects::{Glow, Shadow},
    para::{Anchor, Float, FloatAlign, InlineObject, OBJ, ShapeKind, Wrap},
    para_block,
    props::{Align, CharProps, Rgb},
    wordart::{GradStop, MAX_STOPS, Reflection, TextEffects, TextFill, TextOutline, TextWarp, art_style},
};

use super::{delete_selection, objects::object_selection, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

const STYLE_PARAMS: &str = r#"{"style": "solid|outlined|hollow|gradient|shadowed|glowing|reflected|sunset"}"#;
const SAMPLE_TEXT: &str = "Your text here";
const NEED_SHAPE: &str = "Select a shape or decorative text to apply this change.";
const DEFAULT_ACCENT: Rgb = Rgb(0x15, 0x60, 0x82);

pub fn specs() -> Vec<CommandSpec> {
    [
        CommandSpec::new("insert.wordArt", "Decorative Text", "Insert › Text", insert)
            .params(r#"{"text"?: string, "style"?: style ID, "transform"?: DrawingML text warp ID} (inserts floating text and selects its contents)"#),
        CommandSpec::new("format.textEffects", "Text Effects", "Home › Font", text_effects)
            .params(r#"{"style"?: "solid|outlined|hollow|gradient|shadowed|glowing|reflected|sunset", "clear"?: bool, "fill"?: "RRGGBB" | "none" | {"color": RRGGBB, "transparency"?: %} | {"gradient": [RRGGBB], "angle"?: degrees} | null, "outline"?: "RRGGBB" | "none" | {"color"?: RRGGBB | null, "width"?: pt, "transparency"?: %} | null, "shadow"?: preset | {"color"?, "transparency"?, "blur"?, "distance"?, "angle"?} | null, "glow"?: pt | {"color"?, "size"?, "transparency"?} | null, "reflection"?: bool | "none" | {"transparency"?, "size"?, "distance"?, "blur"?} | null} (omit an effect to keep it; null clears it)"#),
        CommandSpec::new("wordArt.style", "Decorative Text Styles", "Shape Format › Decorative Text Styles", apply_style)
            .params(STYLE_PARAMS),
        CommandSpec::new("wordArt.textFill", "Choose lettering fill", "Shape Format › Decorative Text Styles", apply_fill)
            .params(r#"{"fill": RRGGBB | "none" | {"gradient": [RRGGBB], "angle"?: degrees} | null}"#),
        CommandSpec::new("wordArt.textOutline", "Set lettering outline", "Shape Format › Decorative Text Styles", apply_outline)
            .params(r#"{"color"?: RRGGBB | null, "width"?: pt} | {"outline": "none" | null}"#),
        CommandSpec::new("wordArt.transform", "Transform", "Shape Format › Decorative Text Styles", transform)
            .params(r#"{"preset": DrawingML text warp ID | "none", "adj"?: number} (textArchUp, textArchDown, textCircle, textWave1, or another saved warp ID)"#),
    ].into()
}

/// Match the formatting scope used by the ribbon. A range inside the text
/// box remains an ordinary character selection.
pub fn box_story(editor: &Session) -> Option<u32> {
    if let Some((_, InlineObject::Shape { story: Some(part), .. })) = object_selection(editor) {
        return Some(*part);
    }
    let StoryRef(Some(part)) = editor.sel.drag.end.story else { return None };
    (editor.sel.is_collapsed() && editor.doc.parts.get(&part).is_some_and(|story| story.kind == PartKind::TextBox)).then_some(part)
}

#[derive(Default)]
enum EffectEdit<T> {
    #[default]
    Keep,
    Set(Option<T>),
}

impl<T: Clone> EffectEdit<T> {
    fn apply(&self, effect: &mut Option<T>) {
        if let Self::Set(value) = self {
            effect.clone_from(value);
        }
    }
}

/// Command inputs distinguish omitted properties from explicit clears.
#[derive(Default)]
struct EffectsEdit {
    style: Option<TextEffects>,
    clear: bool,
    fill: EffectEdit<TextFill>,
    outline: EffectEdit<TextOutline>,
    shadow: EffectEdit<Shadow>,
    glow: EffectEdit<Glow>,
    reflection: EffectEdit<Reflection>,
}

impl EffectsEdit {
    fn format(self, editor: &mut Session) -> CmdResult {
        let update = |props: &mut CharProps| {
            let mut existing = props.text_effects.take();
            let current = existing.as_deref_mut().map(std::mem::take);
            let mut effects = if let Some(style) = &self.style {
                style.clone()
            } else if self.clear {
                TextEffects::default()
            } else {
                current.unwrap_or_default()
            };
            self.fill.apply(&mut effects.fill);
            self.outline.apply(&mut effects.outline);
            self.shadow.apply(&mut effects.shadow);
            self.glow.apply(&mut effects.glow);
            self.reflection.apply(&mut effects.reflection);
            let effects = effects.sanitized();
            if !effects.is_empty() {
                let mut storage = existing.unwrap_or_default();
                *storage = effects;
                props.text_effects = Some(storage);
            }
        };
        match box_story(editor) {
            Some(part) => {
                let story = StoryRef::part(part);
                editor.doc.format_range(&editor.doc.start_of(story), &editor.doc.end_of(story), &update)?;
                sel_result(editor)
            }
            None => super::format::apply(editor, &update),
        }
    }
}

fn edit_value<T>(input: Option<&Value>, parse: impl FnOnce(&Value) -> Result<Option<T>, CmdError>) -> Result<EffectEdit<T>, CmdError> {
    match input {
        None => Ok(EffectEdit::Keep),
        Some(Value::Null) => Ok(EffectEdit::Set(None)),
        Some(value) => parse(value).map(EffectEdit::Set),
    }
}

fn style(editor: &Session, name: &str) -> Result<TextEffects, CmdError> {
    art_style(name, &editor.doc.settings.theme_colors).ok_or_else(|| CmdError::Params(format!("unknown decorative text style `{name}`")))
}

fn fill_value(input: &Value) -> Result<Option<TextFill>, CmdError> {
    let invalid = || CmdError::Params("Use a colour, none, an object or null for `fill`.".into());
    if let Some(id) = input.as_str() {
        return if id == "none" {
            Ok(Some(TextFill::None))
        } else {
            Ok(Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb::parse(id).ok_or_else(invalid)?, transparency: 0. })))
        };
    }
    if !input.is_object() {
        return Err(invalid());
    }
    if let Some(values) = input.get("gradient").and_then(Value::as_array) {
        let colors: Vec<_> = values.iter().filter_map(|value| value.as_str().and_then(Rgb::parse)).take(MAX_STOPS).collect();
        let span = (colors.len().max(2) - 1) as f32;
        let stops =
            colors.into_iter().enumerate().map(|(index, color)| GradStop { pos: index as f32 * 100. / span, ink: From::from((color, 0.)) }).collect();
        return Ok(Some(TextFill::Gradient { stops, angle: p::f32(input, "angle").unwrap_or(90.) }));
    }
    let color = p::str(input, "color").and_then(Rgb::parse).ok_or_else(invalid)?;
    Ok(Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency: p::f32(input, "transparency").unwrap_or(0.) })))
}

fn outline_value(input: &Value) -> Result<Option<TextOutline>, CmdError> {
    let default = TextOutline::default();
    let outline = match input {
        Value::String(color) => {
            let color = if color.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(Rgb::parse(color).ok_or_else(|| CmdError::Params("Set `outline` to a colour.".into()))?)
            };
            {
                let (value_color, mut outline) = (color, default);
                outline.ink.color = value_color;
                outline
            }
        }
        Value::Object(_) => {
            let color = match input.get("color") {
                Some(Value::Null) => None,
                Some(Value::String(color)) if color.eq_ignore_ascii_case("none") => None,
                other => other.and_then(Value::as_str).and_then(Rgb::parse).or(default.ink.color),
            };
            TextOutline {
                width: p::f32(input, "width").unwrap_or(default.width),
                ink: From::from((color, p::f32(input, "transparency").unwrap_or(default.ink.transparency))),
            }
        }
        _ => return Err(CmdError::Params("Use a colour, none, an object or null for `outline`.".into())),
    };
    Ok(Some(outline))
}

fn shadow_value(input: &Value) -> Result<Option<Shadow>, CmdError> {
    let preset = |name: &str| Shadow::preset(name).ok_or_else(|| CmdError::Params(format!("unknown shadow preset `{name}`")));
    let shadow = match input {
        Value::Bool(value) => value.then(Shadow::default),
        Value::String(name) if name.eq_ignore_ascii_case("none") => None,
        Value::String(name) => Some(preset(name)?),
        Value::Object(_) => {
            let base = p::str(input, "preset").map(preset).transpose()?.unwrap_or_default();
            Some(
                Shadow {
                    color: p::str(input, "color").and_then(Rgb::parse).unwrap_or(base.color),
                    transparency: p::f32(input, "transparency").unwrap_or(base.transparency),
                    blur: p::f32(input, "blur").unwrap_or(base.blur),
                    distance: p::f32(input, "distance").unwrap_or(base.distance),
                    angle: p::f32(input, "angle").unwrap_or(base.angle),
                    ..base
                }
                .sanitized(),
            )
        }
        _ => return Err(CmdError::Params("Use a preset name, an object or null for `shadow`.".into())),
    };
    Ok(shadow)
}

fn glow_value(input: &Value, accent: Rgb) -> Result<Option<Glow>, CmdError> {
    let base = Glow { color: accent, ..Default::default() };
    let glow = match input {
        Value::Number(size) => base.with_radius(size.as_f64().unwrap_or_default() as f32),
        Value::String(value) if value.eq_ignore_ascii_case("none") => return Ok(None),
        Value::Object(_) => Glow::new(
            p::str(input, "color").and_then(Rgb::parse).unwrap_or(accent),
            p::f32(input, "size").unwrap_or(base.falloff.radius),
            p::f32(input, "transparency").unwrap_or(base.falloff.transparency),
        ),
        _ => return Err(CmdError::Params("Give `glow` as points, an object or null.".into())),
    }
    .sanitized();
    Ok((glow.falloff.radius > 0.).then_some(glow))
}

fn reflection_value(input: &Value) -> Result<Option<Reflection>, CmdError> {
    let base = Reflection::default();
    match input {
        Value::Bool(value) => Ok(value.then_some(base)),
        Value::String(value) if value.eq_ignore_ascii_case("none") => Ok(None),
        Value::Object(_) => Ok(Some(Reflection {
            fade: From::from((p::f32(input, "transparency").unwrap_or(base.fade.transparency), p::f32(input, "size").unwrap_or(base.fade.size))),
            projection: From::from((
                p::f32(input, "distance").unwrap_or(base.projection.distance),
                p::f32(input, "blur").unwrap_or(base.projection.blur),
            )),
        })),
        _ => Err(CmdError::Params("Set `reflection` to true, none, an object or null.".into())),
    }
}

fn text_effects(editor: &mut Session, args: &Value) -> CmdResult {
    let accent = editor.doc.settings.theme_colors.get(4).copied().unwrap_or(DEFAULT_ACCENT);
    let edits = EffectsEdit {
        style: p::str(args, "style").map(|name| style(editor, name)).transpose()?,
        clear: p::bool(args, "clear").unwrap_or(false),
        fill: edit_value(args.get("fill"), fill_value)?,
        outline: edit_value(args.get("outline"), outline_value)?,
        shadow: edit_value(args.get("shadow"), shadow_value)?,
        glow: edit_value(args.get("glow"), |input| glow_value(input, accent))?,
        reflection: edit_value(args.get("reflection"), reflection_value)?,
    };
    edits.format(editor)
}

fn apply_style(editor: &mut Session, args: &Value) -> CmdResult {
    let preset = style(editor, p::req_str(args, "style")?)?;
    EffectsEdit { style: Some(preset), ..Default::default() }.format(editor)
}

fn apply_fill(editor: &mut Session, args: &Value) -> CmdResult {
    let input = args.get("fill").or_else(|| args.get("color")).unwrap_or(&Value::Null);
    EffectsEdit { fill: edit_value(Some(input), fill_value)?, ..Default::default() }.format(editor)
}

fn apply_outline(editor: &mut Session, args: &Value) -> CmdResult {
    EffectsEdit { outline: edit_value(Some(args.get("outline").unwrap_or(args)), outline_value)?, ..Default::default() }.format(editor)
}

fn anchor(editor: &Session) -> Option<Pos> {
    if let Some((position, InlineObject::Shape { .. })) = object_selection(editor) {
        return Some(position);
    }
    let StoryRef(Some(part)) = editor.sel.drag.end.story else { return None };
    let mut position = editor.text_box_anchor(part)?;
    position.off = position.off.checked_sub(OBJ.len_utf8())?;
    Some(position)
}

fn warp_preset(name: &str) -> Result<Option<TextWarp>, CmdError> {
    if name == "none" { Ok(None) } else { TextWarp::new(name).map(Some).ok_or_else(|| CmdError::Params(format!("unknown text warp `{name}`"))) }
}

fn transform(editor: &mut Session, args: &Value) -> CmdResult {
    let mut warp = warp_preset(p::req_str(args, "preset")?)?;
    if let (Some(warp), Some(offset)) = (warp.as_mut(), args.get("adj").and_then(Value::as_f64).filter(|value| value.is_finite())) {
        warp.set_adj("adj", offset.clamp(-1e12, 1e12) as i64);
    }
    let position = anchor(editor).ok_or_else(|| CmdError::Disabled(NEED_SHAPE.into()))?;
    let paragraph = editor.doc.para_mut(position.story, &position.path)?;
    let Some(InlineObject::Shape { extra, .. }) = paragraph.object_at_mut(position.off) else {
        return Err(CmdError::Disabled(NEED_SHAPE.into()));
    };
    let reply = json!({"transform": warp.as_ref().map(|warp| warp.preset.as_str())});
    extra.warp = warp;
    paragraph.touch();
    Ok(reply)
}

fn frame(editor: &Session, text: &str, font_size: f32, warp: Option<&TextWarp>) -> (f32, f32) {
    let office = &editor.doc.settings;
    let family = editor.doc.styles.default_chr.font.as_deref().unwrap_or(&office.minor_font);
    let font = skaf_docs_fonts::word::resolve(family, true, false).face;
    let points = font_size / font.upem.max(1.) as f32;
    let line_width = skaf_docs_fonts::shape(&font, text, &[], |ch| ch).into_iter().map(|glyph| glyph.x_advance as f32 * points).sum::<f32>();
    let section = editor.doc.body.iter().find_map(|block| block.as_para()?.section.as_deref()).unwrap_or(&editor.doc.last_section);
    let width = (line_width + 24.).clamp(72., section.text_width().max(72.));
    let line_height = font_size * 1.35 + 7.2;
    let height = match warp.map(|warp| warp.preset.as_str()) {
        Some("textCircle") => width,
        Some("textArchUp" | "textArchDown") => width * 0.5,
        Some(_) => line_height * 1.6,
        None => line_height,
    };
    (width, height.clamp(18., 2000.))
}

fn insert(editor: &mut Session, args: &Value) -> CmdResult {
    const SIZE: f32 = 36.;
    let filtered: String = p::str(args, "text").unwrap_or(SAMPLE_TEXT).chars().filter(|ch| !ch.is_control()).take(1000).collect();
    let text = if filtered.trim().is_empty() { SAMPLE_TEXT } else { filtered.as_str() };
    let visual_style = style(editor, p::str(args, "style").unwrap_or("solid"))?;
    let warp = warp_preset(p::str(args, "transform").unwrap_or("none"))?;
    let (w, h) = frame(editor, text, SIZE, warp.as_ref());
    let mut paragraph = Paragraph::with_text(
        text,
        CharProps { size: Some(SIZE), bold: Some(true), text_effects: Some(Box::new(visual_style)), ..Default::default() },
    );
    paragraph.props.align = Some(Align::Center);
    let part = editor.doc.try_add_part(PartKind::TextBox, vec![para_block(paragraph)])?;
    let object = InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w,
        h,
        fill: None,
        stroke: None,
        stroke_width: 0.,
        float: Float {
            wrap: Wrap::InFrontOfText,
            h_rel: Anchor::Margin,
            h_align: Some(FloatAlign::Center),
            v_rel: Anchor::Paragraph,
            ..Default::default()
        },
        story: Some(part),
        freeform: None,
        effects: Default::default(),
        extra: ShapeExtra { warp, ..Default::default() },
    };
    let typing = editor.typing_props();
    let position = delete_selection(editor)?;
    editor.doc.insert_object(&position, object, &typing)?;
    let story = StoryRef::part(part);
    editor.sel = Selection::new(editor.doc.start_of(story), editor.doc.end_of(story));
    Ok(json!({"story": part}))
}
