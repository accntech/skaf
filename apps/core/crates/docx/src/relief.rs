//! A bounded front-facing WordArt effect. Keep source units to avoid rounding.
use document::TextRelief;
use xml_tree::{El, Writer};

fn valid(value: TextRelief) -> bool {
    value.rotation.unsigned_abs() <= 21600000
        && value.shade <= 100000
        && (1..=6).contains(&value.accent)
        && [value.extrusion, value.contour, value.bevel[0], value.bevel[1]].into_iter().all(|n| n <= 20116800)
}
fn pair<'a>(root: &'a El, a: &str, b: &str) -> Option<(&'a El, &'a El)> {
    let mut it = root.elements();
    let x = it.next()?;
    let y = it.next()?;
    (x.name == a && y.name == b && it.next().is_none()).then_some((x, y))
}
fn single<'a>(root: &'a El, name: &'static str) -> Option<&'a El> {
    let mut it = root.children(name);
    let x = it.next()?;
    it.next().is_none().then_some(x)
}
pub(crate) fn read(root: &El) -> Option<TextRelief> {
    let scene = single(root, "a:scene3d")?;
    let (camera, rig) = pair(scene, "a:camera", "a:lightRig")?;
    let rotation = single(rig, "a:rot")?;
    let shape = single(root, "a:sp3d")?;
    let (bevel, color) = pair(shape, "a:bevelT", "a:contourClr")?;
    let theme = single(color, "a:schemeClr")?;
    let shade = single(theme, "a:shade")?;
    for (node, attributes, children) in
        [(scene, 0, 2), (camera, 1, 0), (rig, 2, 1), (rotation, 3, 0), (shape, 2, 2), (bevel, 2, 0), (color, 0, 1), (theme, 1, 1), (shade, 1, 0)]
    {
        if node.attrs.len() != attributes || node.elements().count() != children {
            return None;
        }
    }
    if camera.attr("prst")? != "orthographicFront"
        || rig.attr("rig")? != "flat"
        || rig.attr("dir")? != "tl"
        || rotation.attr("lat")? != "0"
        || rotation.attr("lon")? != "0"
    {
        return None;
    }
    let effect = TextRelief {
        rotation: rotation.attr("rev")?.parse().ok()?,
        extrusion: shape.attr_u32("extrusionH")?,
        contour: shape.attr_u32("contourW")?,
        bevel: [bevel.attr_u32("w")?, bevel.attr_u32("h")?],
        accent: theme.attr("val")?.strip_prefix("accent")?.parse().ok()?,
        shade: shade.attr_u32("val")?,
    };
    valid(effect).then_some(effect)
}
pub(crate) fn write(xml: &mut Writer, v: TextRelief) -> bool {
    if !valid(v) {
        return false;
    }
    xml.open("a:scene3d", &[]);
    xml.empty("a:camera", &[("prst", "orthographicFront")]);
    xml.open("a:lightRig", &[("rig", "flat"), ("dir", "tl")]);
    xml.tag("a:rot").attr("lat", 0).attr("lon", 0).attr("rev", v.rotation).empty();
    xml.close();
    xml.close();
    xml.tag("a:sp3d").attr("extrusionH", v.extrusion).attr("contourW", v.contour).open();
    xml.tag("a:bevelT").attr("w", v.bevel[0]).attr("h", v.bevel[1]).empty();
    xml.open("a:contourClr", &[]);
    xml.tag("a:schemeClr").attr("val", format_args!("accent{}", v.accent)).open();
    xml.tag("a:shade").attr("val", v.shade).empty();
    xml.close();
    xml.close();
    xml.close();
    true
}
