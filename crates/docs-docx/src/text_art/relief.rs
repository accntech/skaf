//! Read and write Word's run-level three-dimensional surface properties.
use skaf_docs_model::wordart::{GlyphBevel, GlyphRelief};
use skaf_docs_xml::{El, Writer};

use super::{NS, attr, color, color_out};

const MAX_EMU: u32 = 20_116_800;

fn dimensions(node: &El, name: &str) -> Option<Option<u32>> {
    attr(node, name).map_or(Some(None), |wire| {
        let emu: u32 = wire.parse().ok()?;
        (emu <= MAX_EMU).then_some(Some(emu))
    })
}

fn attr_allowed(node: &El, expected: &[&str]) -> bool {
    node.attrs.iter().all(|(key, value)| {
        if key == "xmlns:w14" {
            return value == NS;
        }
        let name = key.strip_prefix("w14:").unwrap_or(key);
        expected.contains(&name) && attr(node, name) == Some(value.as_str())
    })
}

fn keyword(wire: Option<&str>) -> Option<Option<String>> {
    wire.map_or(Some(None), |value| {
        (!value.is_empty() && value.len() <= 24 && value.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| Some(value.to_owned()))
    })
}

fn bevel(node: &El) -> Option<GlyphBevel> {
    if !attr_allowed(node, &["w", "h", "prst"]) || node.elements().next().is_some() {
        return None;
    }
    Some(GlyphBevel { width: dimensions(node, "w")?, height: dimensions(node, "h")?, preset: keyword(attr(node, "prst"))? })
}

pub(super) fn decode(node: &El) -> Option<GlyphRelief> {
    if !attr_allowed(node, &["extrusionH", "contourW", "prstMaterial"]) {
        return None;
    }
    let mut relief = GlyphRelief {
        extrusion: dimensions(node, "extrusionH")?,
        contour: dimensions(node, "contourW")?,
        material: keyword(attr(node, "prstMaterial"))?,
        ..Default::default()
    };
    for child in node.elements() {
        match child.name.as_str() {
            "w14:bevelT" if relief.top_bevel.is_none() => relief.top_bevel = Some(bevel(child)?),
            "w14:bevelB" if relief.bottom_bevel.is_none() => relief.bottom_bevel = Some(bevel(child)?),
            "w14:extrusionClr" if relief.extrusion_color.is_none() => relief.extrusion_color = Some(color(child)?),
            "w14:contourClr" if relief.contour_color.is_none() => relief.contour_color = Some(color(child)?),
            _ => return None,
        }
    }
    Some(relief)
}

pub(super) fn encode(xml: &mut Writer, relief: &GlyphRelief) {
    let bounded = |x: u32| x.min(MAX_EMU);
    xml.tag("w14:props3d")
        .attr("xmlns:w14", NS)
        .attr_opt("w14:extrusionH", relief.extrusion.map(bounded))
        .attr_opt("w14:contourW", relief.contour.map(bounded))
        .attr_opt("w14:prstMaterial", relief.material.as_deref())
        .open();
    for (name, bevel) in [("w14:bevelT", &relief.top_bevel), ("w14:bevelB", &relief.bottom_bevel)] {
        if let Some(bevel) = bevel {
            xml.tag(name)
                .attr_opt("w14:w", bevel.width.map(bounded))
                .attr_opt("w14:h", bevel.height.map(bounded))
                .attr_opt("w14:prst", bevel.preset.as_deref())
                .empty();
        }
    }
    for (name, color) in [("w14:extrusionClr", relief.extrusion_color), ("w14:contourClr", relief.contour_color)] {
        if let Some((rgb, transparency)) = color {
            xml.open(name, &[]);
            color_out(xml, rgb, transparency.clamp(0., 100.));
            xml.close();
        }
    }
    xml.close();
}
