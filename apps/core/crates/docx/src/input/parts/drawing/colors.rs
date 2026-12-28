//! Resolve DrawingML paint before exposing it in the editor model.
use super::*;
use document::{
    THEME_COLORS,
    fill::{Gradient, GradientFlip, GradientKind, PathShape},
    wordart::GradStop,
};

fn lookup(key: &str, palette: &[Rgb]) -> Option<Rgb> {
    let slot = match key {
        "tx1" => "dk1",
        "tx2" => "dk2",
        "bg1" => "lt1",
        "bg2" => "lt2",
        name => name,
    };
    let index = crate::SCHEME.iter().position(|candidate| *candidate == slot)?;
    Some(palette.get(index).copied().unwrap_or(THEME_COLORS[index]))
}

fn preset_color(key: &str) -> Option<Rgb> {
    Some(match key {
        "black" => Rgb::BLACK,
        "white" => Rgb::WHITE,
        "red" => Rgb(255, 0, 0),
        "green" => Rgb(0, 128, 0),
        "blue" => Rgb(0, 0, 255),
        "yellow" => Rgb(255, 255, 0),
        "gray" | "grey" => Rgb(128, 128, 128),
        _ => return None,
    })
}

fn shift(rgb: Rgb, amount: f32, tint: bool) -> Rgb {
    let channel = |n: u8| {
        let srgb = f32::from(n) / 255.;
        let linear = if srgb <= 0.04045 { srgb / 12.92 } else { ((srgb + 0.055) / 1.055).powf(2.4) };
        let next = if tint { linear * amount + (1. - amount) } else { linear * amount };
        let packed = if next <= 0.0031308 { next * 12.92 } else { 1.055 * next.powf(1. / 2.4) - 0.055 };
        (packed * 255.).round() as u8
    };
    Rgb(channel(rgb.0), channel(rgb.1), channel(rgb.2))
}

fn color(el: &El, palette: &[Rgb], placeholder: Option<Rgb>) -> Option<(Rgb, f32)> {
    attrs(el, &["val", "lastClr"])?;
    let wire = el.attr("val")?;
    let mut rgb = match el.name.as_str() {
        "a:srgbClr" => Rgb::parse(wire)?,
        "a:prstClr" => preset_color(wire)?,
        "a:sysClr" => Rgb::parse(el.attr("lastClr")?)?,
        "a:schemeClr" if wire == "phClr" => placeholder?,
        "a:schemeClr" => lookup(wire, palette)?,
        _ => return None,
    };
    let mut transparency = 0.;
    for (index, modulator) in el.elements().enumerate() {
        if index >= 8 {
            return None;
        }
        formatting::leaf(modulator, &["val"])?;
        let max = if modulator.is("a:satMod") { i32::MAX as u32 } else { 100_000 };
        let value = fixed(modulator.attr("val")?, max)?;
        match modulator.name.as_str() {
            "a:shade" | "a:tint" => rgb = shift(rgb, value / 100000., modulator.is("a:tint")),
            "a:satMod" => rgb = rgb.modified("satMod", f64::from(value) / 100_000.),
            "a:alpha" => transparency = 100. - value / 1000.,
            _ => return None,
        }
    }
    Some((rgb, transparency))
}

pub(super) fn first_color(el: &El, palette: &[Rgb], placeholder: Option<Rgb>) -> Option<(Rgb, f32)> {
    let mut children = el.elements();
    let picked = color(children.next()?, palette, placeholder)?;
    children.next().is_none().then_some(picked)
}

fn rectangle(el: &El, max: i32) -> Option<[f32; 4]> {
    formatting::leaf(el, &["l", "t", "r", "b"])?;
    let mut result = [0.; 4];
    for (key, value) in ["l", "t", "r", "b"].into_iter().zip(&mut result) {
        let raw = el.attr(key).unwrap_or("0");
        *value = if let Some(percent) = raw.strip_suffix('%') { percent.parse::<f32>().ok()? } else { raw.parse::<i32>().ok()? as f32 / 1000. };
        if !(-(max as f32)..=max as f32).contains(value) {
            return None;
        }
    }
    Some(result)
}

pub(super) fn paint(el: &El, palette: &[Rgb], placeholder: Option<Rgb>) -> Option<Option<Fill>> {
    match el.name.as_str() {
        "a:noFill" => {
            formatting::leaf(el, &[])?;
            Some(None)
        }
        "a:solidFill" if el.attrs.is_empty() => {
            let (color, transparency) = first_color(el, palette, placeholder)?;
            Some(Some(Fill::Flat(document::wordart::ColorOpacity { color, transparency })))
        }
        "a:gradFill" => {
            attrs(el, &["rotWithShape", "flip"])?;
            let mut stops = Vec::new();
            let mut kind = None;
            let mut tile = None;
            for child in el.elements() {
                match child.name.as_str() {
                    "a:gsLst" if child.attrs.is_empty() && stops.is_empty() => {
                        for item in child.elements() {
                            if !item.is("a:gs") || stops.len() >= 64 {
                                return None;
                            }
                            attrs(item, &["pos"])?;
                            let (color, transparency) = first_color(item, palette, placeholder)?;
                            stops.push(GradStop { pos: fixed(item.attr("pos")?, 100000)? / 1000., ink: From::from((color, transparency)) });
                        }
                    }
                    "a:lin" if kind.is_none() => {
                        formatting::leaf(child, &["ang", "scaled"])?;
                        kind = Some(GradientKind::Linear { angle: child.attr_i32("ang")? as f32 / 60000., scaled: flag(child, "scaled", false)? });
                    }
                    "a:path" if kind.is_none() => {
                        attrs(child, &["path"])?;
                        let shape = match child.attr("path").unwrap_or("shape") {
                            "shape" => PathShape::Shape,
                            "rect" => PathShape::Rect,
                            "circle" => PathShape::Circle,
                            _ => return None,
                        };
                        let focus = match child.elements().next() {
                            Some(node) if node.is("a:fillToRect") && child.elements().nth(1).is_none() => rectangle(node, 100)?,
                            Some(_) => return None,
                            None => [0.; 4],
                        };
                        kind = Some(GradientKind::Path { shape, focus });
                    }
                    "a:tileRect" if tile.is_none() => tile = Some(rectangle(child, 1000)?),
                    _ => return None,
                }
            }
            if stops.len() < 2 {
                return None;
            }
            let flip = match el.attr("flip").unwrap_or("none") {
                "none" => GradientFlip::None,
                "x" => GradientFlip::X,
                "y" => GradientFlip::Y,
                "xy" => GradientFlip::Xy,
                _ => return None,
            };
            Some(Some(Fill::Gradient(Arc::new(Gradient { stops, kind: kind?, tile, rot_with_shape: flag(el, "rotWithShape", false)?, flip }))))
        }
        _ => None,
    }
}

fn has_paint(node: &El) -> bool {
    node.elements().any(|child| matches!(child.name.as_str(), "a:solidFill" | "a:gradFill" | "a:noFill" | "a:grpFill" | "a:blipFill"))
}

pub(super) fn apply(
    refs: &El,
    palette: &[Rgb],
    formats: Option<&El>,
    props: &El,
    shape: &mut Shape<'_>,
    text: &mut TextBody,
    extra: &mut ShapeExtra,
) -> Option<()> {
    attrs(refs, &[])?;
    let line = props.child("a:ln");
    for (ordinal, reference) in refs.elements().enumerate() {
        if ordinal >= 4 {
            return None;
        }
        attrs(reference, &["idx"])?;
        if reference.is("a:fontRef") {
            if reference.elements().next().is_some() {
                text.auto_color = Some(first_color(reference, palette, None)?.0);
            }
            continue;
        }
        let index = reference.attr_u32("idx")?;
        if index == 0 {
            continue;
        }
        match reference.name.as_str() {
            "a:fillRef" if !has_paint(props) && !shape.kind.is_connector() => {
                let (base, transparency) = first_color(reference, palette, None)?;
                let (list, offset) = if index > 1000 { ("a:bgFillStyleLst", index - 1001) } else { ("a:fillStyleLst", index - 1) };
                shape.fill = if let Some(format) = formats.and_then(|m| m.child(list)).and_then(|m| m.elements().take(64).nth(offset as usize)) {
                    paint(format, palette, Some(base))?
                } else {
                    Some(Fill::Flat(document::wordart::ColorOpacity { color: base, transparency }))
                };
            }
            "a:lnRef" => {
                let template = formats.and_then(|m| m.child("a:lnStyleLst")).and_then(|m| m.elements().take(64).nth((index - 1) as usize));
                if line.is_none_or(|node| node.attr("w").is_none()) {
                    shape.stroke_width =
                        template.and_then(|m| m.attr("w")).and_then(emu).unwrap_or([0.5, 1., 1.5][(index.saturating_sub(1).min(2)) as usize]);
                }
                if line.is_none_or(|node| !has_paint(node)) {
                    let (base, alpha) = first_color(reference, palette, None)?;
                    let value =
                        match template.and_then(|m| m.elements().find(|n| matches!(n.name.as_str(), "a:solidFill" | "a:gradFill" | "a:noFill"))) {
                            Some(p) => paint(p, palette, Some(base))?,
                            None => Some(Fill::Flat(document::wordart::ColorOpacity { color: base, transparency: alpha })),
                        };
                    shape.stroke = value.as_ref().map(Fill::main_color);
                    if value
                        .as_ref()
                        .is_some_and(|f| !matches!(f,Fill::Flat(document::wordart::ColorOpacity {transparency,..}) if *transparency == 0.))
                    {
                        extra.outline_fill = value;
                    }
                }
            }
            "a:fillRef" => {}
            "a:effectRef" if props.child("a:effectLst").is_none() => {
                let template = formats?.child("a:effectStyleLst")?.children("a:effectStyle").take(64).nth((index - 1) as usize)?;
                let list = only_child(template, "a:effectLst")?;
                if !template.attrs.is_empty() {
                    return None;
                }
                let (base, _) = first_color(reference, palette, None)?;
                shape.effects = effects(list, palette, Some(base))?;
            }
            "a:effectRef" => {}
            _ => return None,
        }
    }
    Some(())
}
