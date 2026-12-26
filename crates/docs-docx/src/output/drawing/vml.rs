//! Inline rules retain their Word-specific width and alignment settings.
use super::*;
use skaf_docs_model::props::Align;

pub(super) fn rule(body: &mut Body<'_>, xml: &mut Xml, format: &CharProps, object: &InlineObject) -> Option<()> {
    let InlineObject::Shape { kind: ShapeKind::Rectangle, w, h, fill, stroke, stroke_width, float, story: None, freeform: None, effects, extra } =
        object
    else {
        return None;
    };
    let layout = extra.hr?;
    if float.wrap != Wrap::Inline
        || float.hidden
        || !float.rot.is_finite()
        || !finite_span((*w, *h))
        || !matches!(fill, None | Some(Fill::Flat(_)))
        || !effects.is_empty()
        || !(0. ..=100.).contains(&layout.pct)
        || !(0. ..=100.).contains(stroke_width)
        || *extra != (ShapeExtra { hr: Some(layout), hr_no_shade: extra.hr_no_shade, ..Default::default() })
    {
        return None;
    }
    let align = match layout.align {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
        _ => return None,
    };
    let link = body.open_link(xml, format)?;
    xml.open("w:r", &[]);
    if !formatting::character(xml, format, true) {
        return None;
    }
    xml.open("w:pict", &[("xmlns:v", VML), ("xmlns:o", "urn:schemas-microsoft-com:office:office")]);
    let flips = match (float.flip_h, float.flip_v) {
        (true, true) => "x y",
        (true, false) => "x",
        (false, true) => "y",
        (false, false) => "",
    };
    let color = fill.as_ref().map(|value| format!("#{}", value.main_color().hex()));
    let edge = stroke.map(|value| format!("#{}", value.hex()));
    xml.tag("v:rect")
        .attr("style", format_args!("width:{w}pt;height:{h}pt;rotation:{};flip:{flips}", float.rot))
        .attr("o:hr", "t")
        .attr("o:hrstd", if layout.standard { "t" } else { "f" })
        .attr_opt("o:hrnoshade", extra.hr_no_shade.then_some("t"))
        .attr("o:hrpct", (layout.pct * 10.).round() as u16)
        .attr("o:hralign", align)
        .attr("filled", if color.is_some() { "t" } else { "f" })
        .attr_opt("fillcolor", color)
        .attr("stroked", if edge.is_some() { "t" } else { "f" })
        .attr_opt("strokecolor", edge)
        .attr("strokeweight", format_args!("{stroke_width}pt"))
        .open();
    if let Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { transparency, .. })) = fill {
        let opacity = 1. - (transparency / 100.).clamp(0., 1.);
        xml.tag("v:fill").attr("opacity", opacity).empty();
    }
    xml.close();
    xml.close();
    xml.close();
    if link {
        xml.close();
    }
    Some(())
}
