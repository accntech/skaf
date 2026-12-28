//! Recognize malformed standalone lines without discarding other drawing content.
use super::{El, drawing, formatting, only_child, shape_choice, vml};

pub(super) fn invalid_line(node: &El) -> bool {
    match node.name.as_str() {
        "w:drawing" => invalid_drawing_line(node) == Some(true),
        "w:pict" => vml_line(node).is_some_and(|line| vml::flag(line.attr("stroked"), true).is_none()),
        "mc:AlternateContent" => {
            shape_choice(node).is_some_and(|(drawing, fallback)| vml_line(fallback).is_some() && invalid_drawing_line(drawing) == Some(true))
        }
        _ => false,
    }
}

fn invalid_drawing_line(node: &El) -> Option<bool> {
    let frame = node.elements().next()?;
    if !node.attrs.is_empty() || node.elements().nth(1).is_some() || !matches!(frame.name.as_str(), "wp:anchor" | "wp:inline") {
        return None;
    }
    let data = only_child(frame.child("a:graphic")?, "a:graphicData")?;
    if data.attr("uri") != Some(drawing::WPS) {
        return None;
    }
    let shape = only_child(data, "wps:wsp")?;
    let props = shape.child("wps:spPr")?;
    if !matches!(props.child_attr("a:prstGeom", "prst"), Some("line" | "straightConnector1"))
        || !shape
            .elements()
            .all(|child| matches!(child.name.as_str(), "wps:cNvPr" | "wps:cNvCnPr" | "wps:cNvSpPr" | "wps:spPr" | "wps:style" | "wps:bodyPr"))
        || !drawing_markup(frame)
    {
        return None;
    }
    Some(frame.child("wp:extent").is_some_and(bad_extent) || props.child("a:xfrm").and_then(|node| node.child("a:ext")).is_some_and(bad_extent))
}

fn bad_extent(node: &El) -> bool {
    formatting::leaf(node, &["cx", "cy"]).is_some()
        && ["cx", "cy"].iter().any(|key| node.attr(key).and_then(|v| v.parse::<i64>().ok()).is_none_or(|v| v < 0))
}

// A text box, alternate drawing, external relationship or opaque extension
// must still be handled by the normal importer.
fn drawing_markup(node: &El) -> bool {
    node.name.split_once(':').is_some_and(|(ns, _)| matches!(ns, "a" | "wp" | "wp14" | "wps"))
        && !matches!(node.name.as_str(), "a:extLst" | "a:blip" | "a:t" | "a:txBody" | "a:custGeom")
        && node.attrs.iter().all(|(key, _)| !key.contains(':') || key.starts_with("wp14:"))
        && node.elements().all(drawing_markup)
}

fn vml_line(node: &El) -> Option<&El> {
    let line = only_child(node, "v:line")?;
    (node.attrs.is_empty()
        && line.attrs.iter().all(|(key, _)| !key.contains(':') || matches!(key.as_str(), "o:spid" | "wp14:anchorId"))
        && line.elements().all(|child| {
            matches!(child.name.as_str(), "v:stroke" | "w10:wrap" | "o:lock")
                && child.elements().next().is_none()
                && child.attrs.iter().all(|(key, _)| !key.contains(':') || key == "v:ext")
        }))
    .then_some(line)
}
