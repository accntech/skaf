//! The run-level DrawingML subset used for WordArt character formatting.
use skaf_docs_model::{
    Rgb,
    effects::{Glow, Shadow},
    wordart::{GradStop, MAX_STOPS, Reflection, TextEffects, TextFill, TextOutline},
};
use skaf_docs_xml::{El, Writer};
mod relief;

const NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

fn attr<'a>(node: &'a El, name: &str) -> Option<&'a str> {
    node.attrs.iter().find_map(|(key, value)| (key == name || key.strip_prefix("w14:") == Some(name)).then_some(value.as_str()))
}

fn number(node: &El, name: &str, default: f32, units: f32) -> Option<f32> {
    attr(node, name).map_or(Some(default), |wire| {
        let value = wire.parse::<i32>().ok()? as f32 / units;
        Some(value)
    })
}

fn percent(node: &El, name: &str, default: f32) -> Option<f32> {
    Some(number(node, name, default, 1000.)?.clamp(0., 100.))
}

fn color(node: &El) -> Option<(Rgb, f32)> {
    use skaf_docs_drawing::color::{ColorTransform, Rgba, apply};

    let value = node.child("w14:srgbClr")?;
    let wire = attr(value, "val")?;
    if wire.len() != 6 {
        return None;
    }
    let Rgb(r, g, b) = Rgb::parse(wire)?;
    let mut color = Rgba::rgb(r, g, b);
    let mut opacity = 100.0_f32;
    for (index, step) in value.elements().enumerate() {
        if index >= 16 || step.elements().next().is_some() {
            return None;
        }
        let name = step.name.strip_prefix("w14:")?;
        let amount = attr(step, "val").map(str::parse::<i32>).transpose().ok()?;
        opacity = match name {
            "alpha" => amount? as f32 / 1000.0,
            "alphaMod" => opacity * amount? as f32 / 100_000.0,
            "alphaOff" => opacity + amount? as f32 / 1000.0,
            modifier => {
                let change = ColorTransform::from_xml(modifier, amount)?;
                color = apply(color, std::slice::from_ref(&change));
                continue;
            }
        }
        .clamp(0.0, 100.0);
    }
    Some((color.ink(), 100.0 - opacity))
}

fn fill(node: &El) -> Option<TextFill> {
    if node.child("w14:noFill").is_some() {
        Some(TextFill::None)
    } else if let Some(solid) = node.child("w14:solidFill") {
        let (color, transparency) = color(solid)?;
        Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency }))
    } else {
        let gradient = node.child("w14:gradFill")?;
        let mut stops = Vec::new();
        for stop in gradient.child("w14:gsLst")?.children("w14:gs") {
            if stops.len() >= MAX_STOPS {
                return None;
            }
            let (color, transparency) = color(stop)?;
            stops.push(GradStop { pos: percent(stop, "pos", 0.)?, ink: From::from((color, transparency)) });
        }
        let angle = gradient.child("w14:lin").map_or(Some(0.), |n| number(n, "ang", 0., 60000.))?;
        (stops.len() >= 2).then_some(TextFill::Gradient { stops, angle })
    }
}

pub(crate) fn read(node: &El, art: &mut TextEffects) -> Option<()> {
    let distance = |key| Some(number(node, key, 0., 12700.)?.clamp(0., 256.));
    match node.name.as_str() {
        "w14:textFill" if art.fill.is_none() => art.fill = Some(fill(node)?),
        "w14:textOutline" if art.outline.is_none() => {
            let (color, transparency) = if node.child("w14:noFill").is_some() {
                (None, 0.)
            } else {
                let (rgb, alpha) = color(node.child("w14:solidFill")?)?;
                (Some(rgb), alpha)
            };
            art.outline = Some(TextOutline { width: distance("w")?, ink: From::from((color, transparency)) });
        }
        "w14:shadow" if art.shadow.is_none() => {
            let (color, transparency) = color(node)?;
            art.shadow = Some(Shadow {
                color,
                transparency,
                blur: distance("blurRad")?,
                distance: distance("dist")?,
                angle: number(node, "dir", 0., 60000.)?,
                rot_with_shape: matches!(attr(node, "rotWithShape"), Some("true" | "1" | "on")),
            });
        }
        "w14:glow" if art.glow.is_none() => {
            let (color, transparency) = color(node)?;
            art.glow = Some(Glow::new(color, distance("rad")?, transparency));
        }
        "w14:reflection" if art.reflection.is_none() => {
            art.reflection = Some(Reflection {
                fade: From::from((100. - percent(node, "stA", 50.)?, percent(node, "endPos", 50.)?)),
                projection: From::from((distance("dist")?, distance("blurRad")?)),
            });
        }
        "w14:props3d" if art.relief.is_none() => art.relief = Some(std::sync::Arc::new(relief::decode(node)?)),
        _ => return None,
    }
    Some(())
}

fn scaled(value: f32, scale: f32) -> i32 {
    (value * scale).round() as i32
}

fn color_out(xml: &mut Writer, rgb: Rgb, transparency: f32) {
    xml.tag("w14:srgbClr").attr("w14:val", rgb.hex()).open();
    xml.tag("w14:alpha").attr("w14:val", scaled(100. - transparency, 1000.)).empty();
    xml.close();
}

pub(crate) fn write(xml: &mut Writer, art: &TextEffects) {
    let clean = art.sanitized();
    let emu = |value| scaled(value, 12700.);
    if let Some(glow) = clean.glow {
        xml.tag("w14:glow").attr("xmlns:w14", NS).attr("w14:rad", emu(glow.falloff.radius)).open();
        color_out(xml, glow.color, glow.falloff.transparency);
        xml.close();
    }
    if let Some(shadow) = clean.shadow {
        xml.tag("w14:shadow")
            .attr("xmlns:w14", NS)
            .attr("w14:blurRad", emu(shadow.blur))
            .attr("w14:dist", emu(shadow.distance))
            .attr("w14:dir", scaled(shadow.angle, 60000.))
            .attr("w14:rotWithShape", u8::from(shadow.rot_with_shape))
            .open();
        color_out(xml, shadow.color, shadow.transparency);
        xml.close();
    }
    if let Some(reflection) = clean.reflection {
        xml.tag("w14:reflection")
            .attr("xmlns:w14", NS)
            .attr("w14:blurRad", emu(reflection.projection.blur))
            .attr("w14:dist", emu(reflection.projection.distance))
            .attr("w14:stA", scaled(100. - reflection.fade.transparency, 1000.))
            .attr("w14:endPos", scaled(reflection.fade.size, 1000.))
            .empty();
    }
    if let Some(outline) = clean.outline {
        xml.tag("w14:textOutline").attr("xmlns:w14", NS).attr("w14:w", emu(outline.width)).open();
        if let Some(color) = outline.ink.color {
            xml.open("w14:solidFill", &[]);
            color_out(xml, color, outline.ink.transparency);
            xml.close();
        } else {
            xml.empty("w14:noFill", &[]);
        }
        xml.close();
    }
    if let Some(paint) = clean.fill {
        xml.open("w14:textFill", &[("xmlns:w14", NS)]);
        match paint {
            TextFill::None => xml.empty("w14:noFill", &[]),
            TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency }) => {
                xml.open("w14:solidFill", &[]);
                color_out(xml, color, transparency);
                xml.close();
            }
            TextFill::Gradient { stops, angle } => {
                xml.open("w14:gradFill", &[]);
                xml.open("w14:gsLst", &[]);
                for stop in stops {
                    xml.tag("w14:gs").attr("w14:pos", scaled(stop.pos, 1000.)).open();
                    color_out(xml, stop.ink.color, stop.ink.transparency);
                    xml.close();
                }
                xml.close();
                xml.tag("w14:lin").attr("w14:ang", scaled(angle, 60000.)).attr("w14:scaled", 1).empty();
                xml.close();
            }
        }
        xml.close();
    }
    if let Some(relief) = clean.relief.as_deref() {
        relief::encode(xml, relief);
    }
}
