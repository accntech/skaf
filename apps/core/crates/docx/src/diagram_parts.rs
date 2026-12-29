//! DrawingML diagrams use four document relationships and a fifth link
//! from the data model to a cached vector drawing.
use document::{
    Rgb,
    graphic::{Graphic, GraphicItem, GraphicKind, PathSeg},
    para::ShapeKind,
    smart_art::{MAX_ITEMS, MAX_LEVEL, MAX_TEXT, SmartArtColors, SmartArtItem, SmartArtLayout, SmartArtSpec},
};
use opc::{PackageOut, RelsOut};
use std::sync::Arc;
use xml_tree::{Doctype, Options, Writer};

pub const NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
pub const DRAWING: &str = "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing";
pub const ROLES: [(&str, &str, &str); 4] = [
    ("r:dm", "diagramData", "data"),
    ("r:lo", "diagramLayout", "layout"),
    ("r:qs", "diagramQuickStyle", "quickStyle"),
    ("r:cs", "diagramColors", "colors"),
];
const TYPES: [&str; 5] = [
    "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml",
    "application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml",
    "application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml",
    "application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml",
    "application/vnd.ms-office.drawingml.diagramDrawing+xml",
];
const BASE: &str = "urn:skaf:docs:diagram:";
type Packet = [Vec<u8>; 5];
#[derive(Default)]
pub struct Diagrams {
    sets: Vec<Packet>,
    bytes: usize,
}
impl Diagrams {
    pub fn append(&mut self, xml: &mut Writer, links: &mut RelsOut, g: &Graphic, theme: &[Rgb], w: f32, h: f32) -> Option<()> {
        let spec = g.smart_art.as_ref()?;
        if self.sets.len() >= 64
            || g.source.is_some()
            || spec.items.len() > MAX_ITEMS
            || spec.items.iter().any(|i| i.text.len() > MAX_TEXT * 4)
            || spec.as_ref().clone().sanitized() != **spec
        {
            return None;
        }
        let index = self.sets.len() + 1;
        let packet = build(spec, theme, w, h);
        self.bytes = self.bytes.checked_add(packet.iter().map(Vec::len).sum::<usize>()).filter(|n| *n <= 16 << 20)?;
        let mut ids = xml.tag("dgm:relIds").attr("xmlns:dgm", NS);
        for (attr, ty, stem) in ROLES {
            ids = ids.attr(attr, links.add(ty, &format!("diagrams/{stem}{index}.xml"), false));
        }
        ids.empty();
        self.sets.push(packet);
        Some(())
    }
    pub fn emit(self, pkg: &mut PackageOut) {
        for (index, packet) in (1..).zip(self.sets) {
            for (i, bytes) in packet.into_iter().enumerate() {
                let stem = ROLES.get(i).map_or("drawing", |r| r.2);
                let path = format!("word/diagrams/{stem}{index}.xml");
                pkg.xml_part(&path, TYPES[i], bytes);
                if i == 0 {
                    let mut links = RelsOut::default();
                    links.add(DRAWING, &format!("drawing{index}.xml"), false);
                    pkg.rels(&path, &links);
                }
            }
        }
    }
}
fn start(tag: &str) -> Writer {
    let mut x = Writer::document();
    x.open(tag, &[("xmlns:dgm", NS), ("xmlns:a", A), ("xmlns:dsp", DSP)]);
    x
}
fn solid(x: &mut Writer, rgb: Option<Rgb>, opacity: Option<u32>) {
    if let Some(color) = rgb {
        x.open("a:solidFill", &[]);
        x.tag("a:srgbClr").attr("val", color.hex()).open();
        if let Some(opacity) = opacity {
            x.tag("a:alpha").attr("val", opacity.min(100000)).empty();
        }
        x.close();
        x.close();
    } else {
        x.empty("a:noFill", &[])
    }
}
fn data(spec: &SmartArtSpec) -> Vec<u8> {
    let mut x = start("dgm:dataModel");
    x.open("dgm:ptLst", &[]);
    x.open("dgm:pt", &[("modelId", "0"), ("type", "doc")]);
    x.tag("dgm:prSet")
        .attr("loTypeId", format_args!("{BASE}{}", spec.design.layout.id()))
        .attr("csTypeId", format_args!("{BASE}{}", spec.design.colors.id()))
        .attr("qsTypeId", format_args!("{BASE}plain"))
        .empty();
    x.close();
    for (i, node) in spec.items.iter().enumerate() {
        x.tag("dgm:pt").attr("modelId", i + 1).attr("type", "node").open();
        if node.color.is_some() {
            x.open("dgm:spPr", &[]);
            solid(&mut x, node.color, node.opacity.map(|percent| u32::from(percent) * 1000));
            x.close();
        }
        x.open("dgm:t", &[]);
        x.empty("a:bodyPr", &[]);
        x.empty("a:lstStyle", &[]);
        x.open("a:p", &[]);
        x.open("a:r", &[]);
        x.leaf("a:t", &[], &node.text);
        for _ in 0..4 {
            x.close();
        }
    }
    x.close();
    x.open("dgm:cxnLst", &[]);
    let mut positions = vec![0; spec.items.len() + 1];
    for (i, parent) in spec.parents().into_iter().enumerate() {
        let p = parent.map_or(0, |n| n + 1);
        x.tag("dgm:cxn")
            .attr("modelId", spec.items.len() + 1 + i)
            .attr("type", "parOf")
            .attr("srcId", p)
            .attr("destId", i + 1)
            .attr("srcOrd", positions[p])
            .attr("destOrd", 0)
            .empty();
        positions[p] += 1;
    }
    x.close();
    x.empty("dgm:bg", &[]);
    x.empty("dgm:whole", &[]);
    x.open("dgm:extLst", &[]);
    x.open("a:ext", &[("uri", "http://schemas.microsoft.com/office/drawing/2008/diagram")]);
    x.empty("dsp:dataModelExt", &[("relId", "rId1")]);
    x.close();
    x.close();
    x.close();
    x.into_bytes()
}
fn definition(root: &str, id: &str, title: &str) -> Vec<u8> {
    let mut x = Writer::document();
    x.tag(root).attr("xmlns:dgm", NS).attr("xmlns:a", A).attr("uniqueId", format_args!("{BASE}{id}")).open();
    x.empty("dgm:title", &[("lang", "en-US"), ("val", title)]);
    x.empty("dgm:desc", &[("lang", "en-US"), ("val", title)]);
    if root == "dgm:layoutDef" {
        x.open("dgm:layoutNode", &[("name", "root")]);
        x.empty("dgm:alg", &[("type", "composite")]);
        x.open("dgm:forEach", &[("axis", "ch"), ("ptType", "node")]);
        x.open("dgm:layoutNode", &[("name", "node")]);
        x.empty("dgm:alg", &[("type", "tx")]);
        x.empty("dgm:shape", &[("type", "rect")]);
        x.close();
        x.close();
        x.close();
    }
    x.close();
    x.into_bytes()
}
fn emu(n: f32) -> i64 {
    (n * 12700.).round() as i64
}
fn draw(spec: &SmartArtSpec, theme: &[Rgb], w: f32, h: f32) -> Vec<u8> {
    let mut x = start("dsp:drawing");
    x.open("dsp:spTree", &[]);
    x.empty("dsp:nvGrpSpPr", &[]);
    x.empty("dsp:grpSpPr", &[]);
    for (i, item) in crate::smart_art_items(spec, theme, w, h).into_iter().enumerate() {
        let (rect, preset, fill, stroke, width, alpha) = match &item {
            GraphicItem::Shape { rect, kind, fill, stroke, stroke_width, alpha } => (
                *rect,
                match kind {
                    ShapeKind::Triangle => "triangle",
                    ShapeKind::Ellipse => "ellipse",
                    ShapeKind::Arrow => "rightArrow",
                    ShapeKind::RoundedRectangle => "roundRect",
                    _ => "rect",
                },
                *fill,
                *stroke,
                *stroke_width,
                *alpha,
            ),
            GraphicItem::Text { rect, .. } => (*rect, "rect", None, None, 0., 1.),
            GraphicItem::Path { fill, stroke, stroke_width, .. } => ([0., 0., w, h], "", *fill, *stroke, *stroke_width, 1.),
            GraphicItem::Image { .. } => continue,
        };
        x.open("dsp:sp", &[]);
        x.open("dsp:nvSpPr", &[]);
        x.tag("dsp:cNvPr").attr("id", i + 1).attr("name", format_args!("Element {}", i + 1)).empty();
        x.empty("dsp:cNvSpPr", &[]);
        x.close();
        x.open("dsp:spPr", &[]);
        x.open("a:xfrm", &[]);
        x.tag("a:off").attr("x", emu(rect[0])).attr("y", emu(rect[1])).empty();
        x.tag("a:ext").attr("cx", emu(rect[2])).attr("cy", emu(rect[3])).empty();
        x.close();
        if let GraphicItem::Path { segs, .. } = &item {
            x.open("a:custGeom", &[]);
            x.empty("a:avLst", &[]);
            x.open("a:pathLst", &[]);
            x.tag("a:path").attr("w", emu(w)).attr("h", emu(h)).open();
            for seg in segs {
                let (cmd, pts): (&str, &[(f32, f32)]) = match *seg {
                    PathSeg::Move(a, b) => ("a:moveTo", &[(a, b)]),
                    PathSeg::Line(a, b) => ("a:lnTo", &[(a, b)]),
                    PathSeg::Cubic(a, b, c, d, e, f) => ("a:cubicBezTo", &[(a, b), (c, d), (e, f)]),
                    PathSeg::Close => {
                        x.empty("a:close", &[]);
                        continue;
                    }
                };
                x.open(cmd, &[]);
                for &(a, b) in pts {
                    x.tag("a:pt").attr("x", emu(a)).attr("y", emu(b)).empty();
                }
                x.close();
            }
            x.close();
            x.close();
            x.close();
        } else {
            x.open("a:prstGeom", &[("prst", preset)]);
            x.empty("a:avLst", &[]);
            x.close();
        }
        solid(&mut x, fill, (alpha < 1.).then(|| (alpha.clamp(0., 1.) * 100000.).round() as u32));
        x.tag("a:ln").attr("w", emu(width)).open();
        solid(&mut x, stroke, None);
        x.close();
        x.close();
        if let GraphicItem::Text { text, size, bold, color, .. } = item {
            x.open("dsp:txBody", &[]);
            x.empty("a:bodyPr", &[("anchor", "ctr"), ("lIns", "0"), ("rIns", "0"), ("tIns", "0"), ("bIns", "0")]);
            x.empty("a:lstStyle", &[]);
            x.open("a:p", &[]);
            x.empty("a:pPr", &[("algn", "ctr")]);
            x.open("a:r", &[]);
            x.tag("a:rPr").attr("sz", (size * 100.).round() as i32).attr("b", u8::from(bold)).open();
            solid(&mut x, Some(color), None);
            x.close();
            x.leaf("a:t", &[], &text);
            x.close();
            x.close();
            x.close();
        }
        x.close();
    }
    x.close();
    x.close();
    x.into_bytes()
}
fn build(spec: &SmartArtSpec, theme: &[Rgb], w: f32, h: f32) -> Packet {
    [
        data(spec),
        definition("dgm:layoutDef", spec.design.layout.id(), spec.design.layout.label()),
        definition("dgm:styleDef", "plain", "Plain"),
        definition("dgm:colorsDef", spec.design.colors.id(), spec.design.colors.label()),
        draw(spec, theme, w, h),
    ]
}

pub fn read(parts: &[Vec<u8>], theme: &[Rgb], w: f32, h: f32) -> Option<Graphic> {
    let xml = parts.first()?;
    let root = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(xml).ok()?;
    if root.name != "dgm:dataModel" || root.attr("xmlns:dgm") != Some(NS) {
        return None;
    }
    let mut pts = root.child("dgm:ptLst")?.children("dgm:pt");
    let attrs = pts.next()?.child("dgm:prSet")?;
    let layout = SmartArtLayout::from_id(attrs.attr("loTypeId")?.strip_prefix(BASE)?)?;
    let colors = SmartArtColors::from_id(attrs.attr("csTypeId")?.strip_prefix(BASE)?)?;
    let mut items = vec![];
    let mut edges = root.child("dgm:cxnLst")?.children("dgm:cxn");
    for node in pts {
        if items.len() >= MAX_ITEMS {
            return None;
        }
        let edge = edges.next()?;
        let parent: usize = edge.attr("srcId")?.parse().ok()?;
        let level = if parent == 0 {
            0
        } else {
            let previous: &SmartArtItem = items.get(parent - 1)?;
            previous.level.checked_add(1).filter(|n| *n <= MAX_LEVEL)?
        };
        let text = node.child("dgm:t")?.child("a:p")?.child("a:r")?.child("a:t")?.text();
        if text.len() > 4 * MAX_TEXT {
            return None;
        }
        let mut item = SmartArtItem::new(text.into_owned(), level);
        if let Some(p) = node.child("dgm:spPr") {
            let color = p.child("a:solidFill")?.child("a:srgbClr")?;
            item.color = Some(Rgb::parse(color.attr("val")?)?);
            if let Some(alpha) = color.child("a:alpha") {
                let alpha = alpha.attr("val")?.parse::<u32>().ok()?;
                if alpha > 100000 || !alpha.is_multiple_of(1000) {
                    return None;
                }
                item.opacity = Some((alpha / 1000) as u8);
            }
        }
        items.push(item);
    }
    drop(edges);
    let spec = SmartArtSpec { design: From::from((layout, colors)), items };
    if spec.items.is_empty() || spec.clone().sanitized() != spec {
        return None;
    }
    let original = build(&spec, theme, w, h);
    // Never turn a foreign layout, color scheme, or drawing into an editable
    // approximation. A modified background can still be shown read-only.
    if original[1..] != parts[1..] {
        return None;
    }
    let exact = original[0] == *xml;
    if !exact {
        let mut model = root;
        let bg = model.child_mut("dgm:bg")?;
        if bg.elements().count() != 1 || bg.child("a:noFill").is_none() {
            return None;
        }
        bg.children.clear();
        let expected = Options::default().strict().parse(&original[0]).ok()?;
        if model.to_xml() != expected.to_xml() {
            return None;
        }
    }
    Some(Graphic {
        kind: GraphicKind::Diagram,
        items: crate::smart_art_items(&spec, theme, w, h),
        w,
        h,
        smart_art: exact.then(|| Arc::new(spec)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_diagram_preserves_its_outline_and_rejects_replaced_parts() {
        for layout in SmartArtLayout::ALL {
            let mut spec = SmartArtSpec::sample(layout);
            spec.items[0].text = "A < B & B > C".into();
            spec.items[0].color = Some(Rgb(13, 41, 157));
            spec.items[0].opacity = Some(73);
            let mut packet = build(&spec, &[], 320., 210.);
            for part in &packet {
                Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(part).unwrap();
            }
            let loaded = read(&packet, &[], 320., 210.).unwrap();
            assert_eq!(loaded.smart_art.as_deref(), Some(&spec));
            assert!(!loaded.items.is_empty());
            packet.swap(1, 3);
            assert!(read(&packet, &[], 320., 210.).is_none());
        }
    }
}
