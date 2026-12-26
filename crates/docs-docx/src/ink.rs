//! InkML is an opaque package part. Only draw the simple coordinate encoding
//! when a producer did not include a preview.
use skaf_docs_model::{
    Rgb,
    graphic::{GraphicItem, PathSeg},
};
pub(crate) const MIME: &str = "application/inkml+xml";
pub(crate) const NAMESPACE: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingInk";
pub(crate) const PREFIX: &str = "skaf:ink/";
pub(crate) fn key(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
}

pub(crate) fn preview(data: &[u8], w: f32, h: f32) -> Option<GraphicItem> {
    use skaf_docs_xml::{Doctype, Limits, Options};
    let limits = Limits { max_depth: 32, max_elements: 8192, max_input: 1 << 20, ..Limits::default() };
    let root = Options { doctype: Doctype::Reject, ..Options::default().strict().with_limits(limits) }.parse(data).ok()?;
    if root.name != "ink" || root.attr("xmlns") != Some("http://www.w3.org/2003/InkML") {
        return None;
    }
    let mut color = Rgb(0, 0, 0);
    let mut width = 1.;
    for prop in root.find_all("brushProperty") {
        let value = prop.attr("value")?;
        match prop.attr("name")? {
            "color" => color = Rgb::parse(value.trim_start_matches('#'))?,
            "width" => {
                let amount = value.parse::<f32>().ok()?;
                if !amount.is_finite() {
                    return None;
                }
                width = (amount * if prop.attr("units") == Some("cm") { 72. / 2.54 } else { 1. }).clamp(0.25, 100.);
            }
            _ => (),
        }
    }
    let mut points = Vec::new();
    let mut lo = [f32::MAX; 2];
    let mut hi = [f32::MIN; 2];
    for trace in root.find_all("trace") {
        for (idx, record) in trace.text().split(',').enumerate() {
            if points.len() >= 16384 {
                return None;
            }
            let mut coords = record.split_ascii_whitespace();
            let xy = [coords.next()?.parse::<f32>().ok()?, coords.next()?.parse::<f32>().ok()?];
            for i in 0..2 {
                if !xy[i].is_finite() || xy[i].abs() > 1e9 {
                    return None;
                }
                lo[i] = lo[i].min(xy[i]);
                hi[i] = hi[i].max(xy[i]);
            }
            points.push((idx == 0, xy));
        }
    }
    if points.is_empty() {
        return None;
    }
    let map = |i: usize, v: f32, extent: f32| if hi[i] == lo[i] { extent * 0.5 } else { (v - lo[i]) / (hi[i] - lo[i]) * extent };
    let segs = points
        .into_iter()
        .map(|(start, [x, y])| {
            let (x, y) = (map(0, x, w), map(1, y, h));
            if start { PathSeg::Move(x, y) } else { PathSeg::Line(x, y) }
        })
        .collect();
    Some(GraphicItem::Path { segs, fill: None, stroke: Some(color), stroke_width: width })
}
