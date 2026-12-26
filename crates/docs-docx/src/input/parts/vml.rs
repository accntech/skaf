//! Read editable shapes in the VML representation of a Word drawing.
mod path;

use super::{El, InlineObject, drawing::Context};
use skaf_docs_model::{
    MAX_TEXT_BOX_INSET, Rgb, TEXT_BOX_INSET, TextBody,
    fill::{Fill, Gradient, GradientFlip, GradientKind},
    para::{Anchor, Float, GroupChild, MAX_GROUP_CHILDREN, ShapeKind, Wrap},
    props::{TextVert, VAlign},
    wordart::GradStop,
};
use std::{collections::HashMap, sync::Arc};

const DEPTH: usize = 16;

pub(super) fn decode(node: &El, cx: &mut Context<'_, '_>) -> Option<Vec<InlineObject>> {
    if !node.attrs.is_empty() {
        return None;
    }
    let mut templates = HashMap::new();
    for child in node.elements().filter(|e| e.name == "v:shapetype") {
        if templates.len() == 1024 || templates.insert(child.attr("id")?, child).is_some() {
            return None;
        }
    }
    let mut objects = Vec::new();
    for child in node.elements() {
        if child.name == "v:shapetype" {
            continue;
        }
        if let Some((_, object)) = object(child, &templates, cx, 0, None)? {
            objects.push(object);
        }
    }
    Some(objects)
}

fn style<'a>(rule: &'a str, key: &str) -> Option<&'a str> {
    rule.split(';').filter_map(|pair| pair.split_once(':')).rfind(|(name, _)| name.trim().eq_ignore_ascii_case(key)).map(|(_, value)| value.trim())
}

fn number(value: &str, bare: f32) -> Option<f32> {
    let value = value.trim();
    if value.len() > 96 {
        return None;
    }
    let (numeric, scale) = [("pt", 1.), ("px", 0.75), ("in", 72.), ("cm", 72. / 2.54), ("mm", 72. / 25.4), ("pc", 12.)]
        .into_iter()
        .find_map(|(unit, scale)| value.strip_suffix(unit).map(|n| (n, scale)))
        .unwrap_or((value, f64::from(bare)));
    let result = numeric.trim().parse::<f64>().ok()? * scale;
    result.is_finite().then(|| result.clamp(-157480., 157480.) as f32)
}

fn pair(value: &str) -> Option<(f32, f32)> {
    let (x, y) = value.split_once(',')?;
    Some((number(x, 1.)?, number(y, 1.)?))
}

fn extent(rule: &str, name: &str, units: Option<(f32, f32)>, default: f32) -> Option<f32> {
    let Some(value) = style(rule, name) else { return Some(default) };
    let length = number(value, 1.).unwrap_or(default);
    if let Some((points, coords)) = units
        && value.as_bytes().last().is_some_and(u8::is_ascii_alphabetic)
    {
        return Some(if points > 0. { (length * coords / points).clamp(-157480., 157480.) } else { default });
    }
    Some(length)
}

fn flag(raw: Option<&str>, default: bool) -> Option<bool> {
    Some(match raw {
        None => default,
        Some("f" | "false" | "0" | "F" | "False") => false,
        Some("t" | "true" | "1" | "T" | "True") => true,
        _ => return None,
    })
}

fn opacity(value: &str) -> Option<f32> {
    let factor = if let Some(v) = value.strip_suffix('f') {
        v.parse::<f32>().ok()? / 65536.
    } else if let Some(v) = value.strip_suffix('%') {
        v.parse::<f32>().ok()? / 100.
    } else {
        value.parse::<f32>().ok()?
    };
    factor.is_finite().then_some(100. * (1. - factor.clamp(0., 1.)))
}

fn color(value: &str) -> Option<Rgb> {
    let value = value.split_ascii_whitespace().next()?;
    if let Some(rgb) = value.strip_prefix('#').filter(|s| s.len() == 3 && s.bytes().all(|c| c.is_ascii_hexdigit())) {
        let mut values = rgb.chars().filter_map(|c| c.to_digit(16)).map(|n| n as u8 * 17);
        return Some(Rgb(values.next()?, values.next()?, values.next()?));
    }
    Rgb::parse(value).or_else(|| skaf_docs_drawing::color::preset(value).map(skaf_docs_drawing::color::Rgba::ink))
}

fn paint(node: &El, template: Option<&El>) -> Option<Option<Fill>> {
    let prop = |key| node.attr(key).or_else(|| template.and_then(|def| def.attr(key)));
    if !flag(prop("filled"), true)? {
        return Some(None);
    }
    let fill = node.child("v:fill").or_else(|| template.and_then(|def| def.child("v:fill")));
    let base = prop("fillcolor").and_then(color).unwrap_or(Rgb::WHITE);
    let Some(fill) = fill else { return Some(Some(Fill::solid(base))) };
    let read_color = |name, default| fill.attr(name).map_or(Some(default), color);
    let top = read_color("color", base)?;
    let alpha = fill.attr("opacity").map_or(Some(0.), opacity)?;
    match fill.attr("type").unwrap_or("solid") {
        "solid" if alpha >= 100. => Some(None),
        "solid" => Some(Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: top, transparency: alpha }))),
        "gradient" => {
            let angle = fill.attr("angle").unwrap_or("0").parse::<f32>().ok()?;
            if !angle.is_finite() {
                return None;
            }
            let bottom = read_color("color2", Rgb::WHITE)?;
            let tail = fill.attr("opacity2").map_or(Some(0.), opacity)?;
            let stops = if let Some(list) = fill.attr("colors") {
                let mut stops = Vec::new();
                for entry in list.trim_end_matches(';').split(';') {
                    if stops.len() == skaf_docs_model::wordart::MAX_STOPS {
                        return None;
                    }
                    let (at, rgb) = entry.trim().split_once(char::is_whitespace)?;
                    let pos = 100. - opacity(at)?;
                    if stops.last().is_some_and(|last: &GradStop| last.pos > pos) {
                        return None;
                    }
                    stops.push(GradStop { pos, ink: From::from((color(rgb)?, alpha + (tail - alpha) * pos / 100.)) });
                }
                if stops.len() < 2 {
                    return None;
                }
                stops
            } else {
                vec![GradStop::new(0., top, alpha), GradStop::new(100., bottom, tail)]
            };
            Some(Some(Fill::Gradient(Arc::new(Gradient {
                stops,
                kind: GradientKind::Linear { angle: (angle + 90.).rem_euclid(360.), scaled: false },
                tile: None,
                rot_with_shape: true,
                flip: GradientFlip::None,
            }))))
        }
        _ => None,
    }
}

fn textbox(textbox: &El, shape_style: &str) -> Option<TextBody> {
    if textbox.attrs.iter().any(|(k, _)| !matches!(k.as_str(), "style" | "inset" | "o:insetmode" | "id")) {
        return None;
    }
    let rule = textbox.attr("style").unwrap_or_default();
    let mut body = TextBody {
        vert: match (style(rule, "mso-layout-flow-alt"), style(rule, "layout-flow")) {
            (Some("bottom-to-top"), _) => TextVert::Vert270,
            (_, Some("vertical" | "vertical-ideographic")) => TextVert::Vert,
            _ => TextVert::Horz,
        },
        anchor: match style(rule, "v-text-anchor")
            .or_else(|| style(shape_style, "v-text-anchor"))
            .unwrap_or_default()
            .to_ascii_lowercase()
            .split('-')
            .next()
        {
            Some("middle") => VAlign::Center,
            Some("bottom") => VAlign::Bottom,
            _ => VAlign::Top,
        },
        auto_fit: flag(style(rule, "mso-fit-shape-to-text"), false)?,
        ..Default::default()
    };
    if let Some(inset) = textbox.attr("inset").filter(|_| textbox.attr("o:insetmode") != Some("auto")) {
        let mut emu = TEXT_BOX_INSET;
        for (slot, value) in emu.iter_mut().zip(inset.split(',')) {
            if let Some(len) = number(value, 1. / 12700.) {
                *slot = (len * 12700.).round().clamp(0., MAX_TEXT_BOX_INSET as f32) as u32;
            }
        }
        body.inset = Some(emu);
    }
    Some(body)
}

type Size = (f32, f32);
type Space = (Size, Size);

fn object(
    node: &El,
    templates: &HashMap<&str, &El>,
    cx: &mut Context<'_, '_>,
    depth: usize,
    parent: Option<Space>,
) -> Option<Option<(Size, InlineObject)>> {
    if depth >= DEPTH {
        return Some(None);
    }
    cx.tick()?;
    let rule = node.attr("style").unwrap_or_default();
    if rule.len() > 16 << 10 {
        return None;
    }
    let (x_units, y_units) = parent.map_or((None, None), |((w, h), (cw, ch))| (Some((w, cw)), Some((h, ch))));
    let mut x = extent(rule, "left", x_units, 0.)?;
    let mut y = extent(rule, "top", y_units, 0.)?;
    let source_width = extent(rule, "width", x_units, 24.)?;
    let source_height = extent(rule, "height", y_units, 24.)?;
    let mut w = source_width.max(0.);
    let mut h = source_height.max(0.);
    let absolute = parent.is_none() && style(rule, "position").is_some_and(|p| p.eq_ignore_ascii_case("absolute"));
    let flips = style(rule, "flip").unwrap_or_default();
    let mut placement = Float {
        hidden: style(rule, "visibility") == Some("hidden"),
        rot: style(rule, "rotation").and_then(|r| r.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.) % 360.,
        flip_h: flips.bytes().any(|b| b.eq_ignore_ascii_case(&b'x')),
        flip_v: flips.bytes().any(|b| b.eq_ignore_ascii_case(&b'y')),
        ..Default::default()
    };
    if node.name == "v:line" {
        let (from_x, from_y) = node.attr("from").and_then(pair).unwrap_or((x, y));
        let (to_x, to_y) = node.attr("to").and_then(pair).unwrap_or((from_x + w, from_y + h));
        x = from_x.min(to_x);
        y = from_y.min(to_y);
        w = (from_x - to_x).abs().min(157480.);
        h = (from_y - to_y).abs().min(157480.);
        placement.flip_h ^= to_x < from_x;
        placement.flip_v ^= to_y < from_y;
    }
    if absolute {
        placement.h_rel = match style(rule, "mso-position-horizontal-relative").unwrap_or_default().to_ascii_lowercase().as_str() {
            "page" => Anchor::Page,
            "margin" => Anchor::Margin,
            "char" => Anchor::Character,
            "left-margin-area" => Anchor::LeftMargin,
            "right-margin-area" => Anchor::RightMargin,
            "inner-margin-area" => Anchor::InsideMargin,
            "outer-margin-area" => Anchor::OutsideMargin,
            _ => Anchor::Column,
        };
        placement.v_rel = match style(rule, "mso-position-vertical-relative").unwrap_or_default().to_ascii_lowercase().as_str() {
            "page" => Anchor::Page,
            "margin" => Anchor::Margin,
            "line" => Anchor::Line,
            "top-margin-area" => Anchor::TopMargin,
            "bottom-margin-area" => Anchor::BottomMargin,
            "inner-margin-area" => Anchor::InsideMargin,
            "outer-margin-area" => Anchor::OutsideMargin,
            _ => Anchor::Paragraph,
        };
        placement.x = extent(rule, "margin-left", x_units, x)?;
        placement.y = extent(rule, "margin-top", y_units, y)?;
        placement.h_align =
            style(rule, "mso-position-horizontal").and_then(|s| skaf_docs_model::para::FloatAlign::from_ooxml(&s.to_ascii_lowercase()));
        placement.v_align = style(rule, "mso-position-vertical").and_then(|s| skaf_docs_model::para::FloatAlign::from_ooxml(&s.to_ascii_lowercase()));
        let z = style(rule, "z-index").and_then(|z| z.parse::<i32>().ok()).unwrap_or(0);
        placement.z = z.max(0) as u32;
        let pad = |name| style(rule, name).and_then(|s| number(s, 1.)).unwrap_or(0.).clamp(0., 1584.);
        placement.dist = pad("mso-wrap-distance-left").max(pad("mso-wrap-distance-right"));
        placement.dist_top = pad("mso-wrap-distance-top");
        placement.dist_bottom = pad("mso-wrap-distance-bottom");
        let wrap = node.child("w10:wrap");
        placement.wrap = match wrap.and_then(|n| n.attr("type")).unwrap_or("none").to_ascii_lowercase().as_str() {
            "none" => {
                if z < 0 {
                    Wrap::BehindText
                } else {
                    Wrap::InFrontOfText
                }
            }
            "square" => Wrap::Square,
            "topandbottom" => Wrap::TopAndBottom,
            _ => return None,
        };
        if let Some(side) = wrap.and_then(|n| n.attr("side")) {
            placement.wrap_text = skaf_docs_model::para::WrapText::from_ooxml(side)?;
        }
    }
    if let Some(data) = node.child("v:imagedata") {
        if !matches!(node.name.as_str(), "v:shape" | "v:rect")
            || node.elements().any(|e| !matches!(e.name.as_str(), "v:imagedata" | "w10:wrap" | "w10:anchorlock" | "o:lock"))
        {
            return None;
        }
        placement.outside_cell = absolute && cx.cache.in_band;
        if placement.outside_cell && node.attr("id").is_some_and(|id| id.starts_with("WordPictureWatermark")) {
            placement.alt.decorative = true;
            placement.alt.title = match node.attr("alt") {
                Some("Picture watermark (page anchor)") => "Picture watermark (page anchor)",
                _ => "Picture watermark",
            }
            .to_owned();
        }
        return super::vml_picture::import(data, cx, placement, (w, h), node.attr("alt")).map(|image| image.map(|item| ((x, y), item)));
    }
    if node.name == "v:group" {
        let (cw, ch) = if let Some(size) = node.attr("coordsize") { pair(size)? } else { (w, h) };
        if cw <= 0. || ch <= 0. {
            return None;
        }
        let origin = if let Some(pos) = node.attr("coordorigin") { pair(pos)? } else { (0., 0.) };
        let mut children = vec![];
        for member in node.elements().filter(|e| e.name != "v:shapetype") {
            match member.name.as_str() {
                "o:lock"
                    if member.elements().next().is_none()
                        && member.attrs.iter().all(|(key, value)| match key.as_str() {
                            "v:ext" => value == "edit",
                            "aspectratio" => matches!(value.as_str(), "t" | "f" | "true" | "false" | "1" | "0"),
                            _ => false,
                        }) =>
                {
                    continue;
                }
                "w10:wrap" if member.attr("type") == Some("none") && member.attrs.len() == 1 && member.elements().next().is_none() => continue,
                "w10:anchorlock" if member.attrs.is_empty() && member.elements().next().is_none() => continue,
                _ => (),
            }
            let Some(((dx, dy), child)) = object(member, templates, cx, depth + 1, Some(((w, h), (cw, ch))))? else { continue };
            let (dx, dy) = (dx - origin.0, dy - origin.1);
            if let InlineObject::Group { w, h, ch_w, ch_h, children: nested, float, canvas: None } = child {
                if float != Float::default() {
                    return None;
                }
                if children.len() + nested.len() > MAX_GROUP_CHILDREN {
                    return None;
                }
                let (sx, sy) = (w / ch_w, h / ch_h);
                for GroupChild { x, y, mut obj } in nested {
                    scale(&mut obj, sx, sy)?;
                    children.push(GroupChild { x: dx + x * sx, y: dy + y * sy, obj });
                }
            } else {
                if children.len() >= MAX_GROUP_CHILDREN {
                    return None;
                }
                children.push(GroupChild { x: dx, y: dy, obj: child });
            }
        }
        if children.is_empty() {
            return Some(None);
        }
        return Some(Some(((x, y), InlineObject::Group { w, h, float: placement, ch_w: cw, ch_h: ch, children, canvas: None })));
    }
    let type_name = node.attr("type").and_then(|reference| reference.strip_prefix('#'));
    let def = type_name.and_then(|key| templates.get(key).copied());
    let prop = |key| node.attr(key).or_else(|| def.and_then(|def| def.attr(key)));
    let preset = prop("o:spt").or_else(|| type_name.and_then(|key| key.strip_prefix("_x0000_t")));
    if preset.is_some_and(|id| id.parse::<u16>().is_err()) || (preset.is_none() && node.attr("type").is_some() && def.is_none()) {
        return Some(None);
    }
    if let Some(textpath) = node.child("v:textpath") {
        return wordart(node, textpath, preset, def, cx, [x, y, w, h], placement);
    }
    if preset.is_some_and(|raw| raw.parse::<u16>().is_ok_and(|kind| matches!(kind, 75 | 136..=175))) {
        return Some(None);
    }
    let mut kind = match node.name.as_str() {
        "v:line" => ShapeKind::Line,
        "v:rect" => ShapeKind::Rectangle,
        "v:oval" => ShapeKind::Ellipse,
        "v:roundrect" => ShapeKind::RoundedRectangle,
        "v:shape" => match preset {
            None | Some("0" | "1" | "61" | "109") => ShapeKind::Rectangle,
            Some("2") => ShapeKind::RoundedRectangle,
            Some("3" | "120") => ShapeKind::Ellipse,
            Some("5") => ShapeKind::Triangle,
            Some("6") => ShapeKind::RightTriangle,
            Some("12" | "187") => ShapeKind::Star,
            Some("13") => ShapeKind::Arrow,
            Some("66") => ShapeKind::ArrowLeft,
            Some("74") => ShapeKind::Heart,
            Some("20" | "32") => ShapeKind::Line,
            Some("4" | "110") => ShapeKind::Diamond,
            Some("202") => ShapeKind::TextBox,
            _ => return None,
        },
        _ => return None,
    };
    if node.elements().any(|e| !matches!(e.name.as_str(), "v:textbox" | "v:fill" | "w10:wrap" | "v:stroke")) {
        return None;
    }
    let story = if let Some(textbox_node) = node.child("v:textbox") {
        let Some(content) = textbox_node.child("w:txbxContent") else {
            // Geometry-less placeholder boxes have no visible content.
            return if style(rule, "width").is_none() && style(rule, "height").is_none() { Some(None) } else { None };
        };
        if textbox_node.elements().nth(1).is_some() {
            return None;
        }
        if kind == ShapeKind::Rectangle {
            kind = ShapeKind::TextBox;
        }
        Some(cx.story(Some(content), textbox(textbox_node, rule)?)?)
    } else {
        None
    };
    let stroke_node = node.child("v:stroke").or_else(|| def.and_then(|def| def.child("v:stroke")));
    let transparency = stroke_node.and_then(|e| e.attr("opacity")).and_then(opacity).unwrap_or(0.);
    let source_path = node.attr("path").filter(|_| kind != ShapeKind::TextBox);
    let mut freeform = None;
    let (mut path_fill, mut path_stroke) = (true, true);
    if let Some(raw) = source_path {
        if story.is_none() && (source_width < 0. || source_height < 0.) {
            return Some(None);
        }
        let origin = prop("coordorigin").and_then(pair).unwrap_or((0., 0.));
        let space = prop("coordsize").and_then(pair).filter(|(x, y)| *x > 0. && *y > 0.).unwrap_or((21600., 21600.));
        match path::decode(raw, origin, space) {
            Ok(mut geometry) => {
                geometry.path.alpha = 1. - transparency / 100.;
                path_fill = geometry.fill;
                path_stroke = geometry.stroke;
                kind = ShapeKind::Freeform;
                freeform = Some(Arc::new(geometry.path));
            }
            Err(path::Failure::Invalid) => return Some(None),
            Err(path::Failure::Unsupported)
                if (raw.contains('@') || raw.contains('#'))
                    && node.child("v:formulas").is_none()
                    && def.and_then(|shape| shape.child("v:formulas")).is_none() =>
            {
                return Some(None);
            }
            Err(path::Failure::Unsupported) => return None,
        }
    }
    let fill = if kind == ShapeKind::Line || !path_fill { None } else { paint(node, def)? };
    let stroke = if path_stroke && flag(prop("stroked"), true)? {
        Some(stroke_node.and_then(|e| e.attr("color")).or_else(|| prop("strokecolor")).and_then(color).unwrap_or(Rgb::BLACK))
    } else {
        None
    };
    if story.is_none() && fill.is_none() && stroke.is_none() {
        return Some(None);
    }
    let stroke_width =
        stroke_node.and_then(|e| e.attr("weight")).or_else(|| prop("strokeweight")).and_then(|v| number(v, 1.)).unwrap_or(0.75).clamp(0., 100.);
    let mut extra = stroke_extra(stroke_node)?;
    if let Some(color) = stroke.filter(|_| transparency > 0. && freeform.is_none()) {
        extra.outline_fill = Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency }));
    }
    if flag(node.attr("o:hr"), false)? && !absolute && !placement.hidden && kind == ShapeKind::Rectangle {
        use skaf_docs_model::{connector::HorizontalRule, props::Align};
        let pct =
            node.attr("o:hrpct").and_then(|v| v.parse::<i32>().ok()).map_or(if w == 0. { 100. } else { 0. }, |n| (n as f32 / 10.).clamp(0., 100.));
        let align = match node.attr("o:hralign").unwrap_or_default().to_ascii_lowercase().as_str() {
            "center" => Align::Center,
            "right" => Align::Right,
            _ => Align::Left,
        };
        extra.hr = Some(HorizontalRule { pct, align, standard: flag(node.attr("o:hrstd"), false)? });
        extra.hr_no_shade = flag(node.attr("o:hrnoshade"), false)?;
    }
    Some(Some((
        (x, y),
        InlineObject::Shape { kind, w, h, fill, stroke, stroke_width, float: placement, story, freeform, effects: Default::default(), extra },
    )))
}

pub(super) fn scale(object: &mut InlineObject, sx: f32, sy: f32) -> Option<()> {
    let (w, h) = match object {
        InlineObject::Shape { w, h, .. }
        | InlineObject::Image { w, h, .. }
        | InlineObject::Graphic { w, h, .. }
        | InlineObject::Group { w, h, .. } => (w, h),
        _ => return None,
    };
    *w *= sx;
    *h *= sy;
    (w.is_finite() && h.is_finite() && *w <= 1.0e7 && *h <= 1.0e7).then_some(())
}

fn stroke_extra(stroke: Option<&El>) -> Option<skaf_docs_model::connector::ShapeExtra> {
    use skaf_docs_model::connector::{ArrowKind, ArrowSize, LineCap, ShapeExtra};
    let mut extra = ShapeExtra::default();
    if let Some(stroke) = stroke {
        if stroke.attrs.iter().any(|(k, _)| {
            !matches!(
                k.as_str(),
                "startarrow"
                    | "startarrowlength"
                    | "startarrowwidth"
                    | "endarrow"
                    | "endarrowlength"
                    | "endarrowwidth"
                    | "endcap"
                    | "joinstyle"
                    | "opacity"
                    | "color"
                    | "weight"
            )
        }) || stroke.elements().next().is_some()
        {
            return None;
        }
        extra.cap = match stroke.attr("endcap").unwrap_or("flat").to_ascii_lowercase().as_str() {
            "round" => LineCap::Round,
            "square" => LineCap::Square,
            _ => LineCap::Flat,
        };
        let arrow = |value| match value {
            None | Some("none") => Some(None),
            Some(shape) => ArrowKind::try_vml(shape).map(Some),
        };
        let size = |key| stroke.attr(key).map(ArrowSize::from_vml).unwrap_or_default();
        if let Some(kind) = arrow(stroke.attr("startarrow"))? {
            extra.arrow_start = true;
            extra.start_style = skaf_docs_model::connector::ArrowStyle::new(kind, size("startarrowwidth"), size("startarrowlength"));
        }
        if let Some(kind) = arrow(stroke.attr("endarrow"))? {
            extra.arrow_end = true;
            extra.end_style = skaf_docs_model::connector::ArrowStyle::new(kind, size("endarrowwidth"), size("endarrowlength"));
        }
    }
    Some(extra)
}

fn wordart(
    node: &El,
    path: &El,
    preset: Option<&str>,
    def: Option<&El>,
    cx: &mut Context<'_, '_>,
    [x, y, w, h]: [f32; 4],
    float: Float,
) -> Option<Option<(Size, InlineObject)>> {
    use skaf_docs_model::{CharProps, Paragraph, PartKind, TextColor, para_block, wordart::TextWarp};
    if !flag(path.attr("on"), true)? {
        return Some(None);
    }
    let text = path.attr("string").unwrap_or_default();
    if text.trim().is_empty() {
        return Some(None);
    }
    if text.len() > 16_384 || cx.doc.parts.len() >= 4096 {
        return None;
    }
    let preset = match preset.unwrap_or("136") {
        "136" => "textPlain",
        "137" => "textStop",
        "138" => "textTriangle",
        "139" => "textTriangleInverted",
        "140" => "textChevron",
        "141" => "textChevronInverted",
        "142" => "textRingInside",
        "143" => "textRingOutside",
        "144" => "textArchUp",
        "145" => "textArchDown",
        "146" => "textCircle",
        "147" => "textButton",
        "148" => "textArchUpPour",
        "149" => "textArchDownPour",
        "150" => "textCirclePour",
        "151" => "textButtonPour",
        "152" => "textCurveUp",
        "153" => "textCurveDown",
        "154" => "textCascadeUp",
        "155" => "textCascadeDown",
        "156" => "textWave1",
        "157" => "textWave2",
        "158" => "textDoubleWave1",
        "159" => "textWave4",
        "160" => "textInflate",
        "161" => "textDeflate",
        "162" => "textInflateBottom",
        "163" => "textDeflateBottom",
        "164" => "textInflateTop",
        "165" => "textDeflateTop",
        "166" => "textDeflateInflate",
        "167" => "textDeflateInflateDeflate",
        "168" => "textFadeRight",
        "169" => "textFadeLeft",
        "170" => "textFadeUp",
        "171" => "textFadeDown",
        "172" => "textSlantUp",
        "173" => "textSlantDown",
        "174" => "textCanUp",
        "175" => "textCanDown",
        _ => return None,
    };
    let warp = TextWarp::new(preset)?;
    let style_text = path.attr("style").unwrap_or_default();
    let paint = paint(node, def)?;
    let color = paint.as_ref().map(|fill| TextColor::explicit(fill.main_color()));
    let font = style(style_text, "font-family").map(|s| s.trim_matches(['\'', '"']).trim()).filter(|s| !s.is_empty()).map(str::to_owned);
    let size = style(style_text, "font-size").and_then(|v| number(v, 1.)).filter(|size| (1. ..=1584.).contains(size));
    let text_effects = match paint {
        Some(Fill::Gradient(g)) => {
            let GradientKind::Linear { angle, .. } = g.kind else { return None };
            let fill = skaf_docs_model::wordart::TextFill::Gradient { stops: g.stops.clone(), angle };
            Some(Box::new(skaf_docs_model::wordart::TextEffects { fill: Some(fill), ..Default::default() }))
        }
        _ => None,
    };
    let fmt = CharProps { font, color, size, text_effects, ..Default::default() };
    let story = cx.doc.try_add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text(text, fmt))]).ok()?;
    cx.doc.parts.get_mut(&story)?.body = TextBody { inset: Some([0; 4]), ..Default::default() };
    Some(Some((
        (x, y),
        InlineObject::Shape {
            kind: ShapeKind::TextBox,
            w,
            h,
            fill: None,
            stroke: None,
            stroke_width: 0.75,
            float,
            story: Some(story),
            freeform: None,
            effects: Default::default(),
            extra: skaf_docs_model::connector::ShapeExtra { warp: Some(warp), ..Default::default() },
        },
    )))
}
