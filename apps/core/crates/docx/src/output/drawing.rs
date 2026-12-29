//! Encode editable DrawingML records, using the surrounding story's relationships.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
mod geometry;
pub(super) mod ink;
pub(super) mod linked;
mod ole;
mod vml;
use document::{
    PartKind, Rgb, TextBody,
    connector::{ArrowStyle, ShapeExtra},
    fill::{Fill, GradientFlip, GradientKind, PathShape},
    para::{Anchor, Float, FloatAlign, MAX_GROUP_CHILDREN, ShapeKind, Wrap},
    props::{TextVert, VAlign, anchor_ooxml},
};

const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const WPC: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const VML: &str = "urn:schemas-microsoft-com:vml";
const OUTPUT_LIMIT: usize = 64 << 20;

#[derive(Default)]
pub(super) struct State {
    pub diagrams: crate::diagram_parts::Diagrams,
    written: HashSet<u32>,
    chains: Option<BTreeMap<u32, (u32, u32)>>,
    depth: usize,
    copied: usize,
}
type Pair = (f32, f32);
fn units(value: f32) -> i64 {
    (value * 12700.).round() as i64
}
fn extent(xml: &mut Xml, name: &str, (w, h): Pair) {
    xml.tag(name).attr("cx", units(w)).attr("cy", units(h)).empty();
}
fn point(xml: &mut Xml, name: &str, (x, y): Pair) {
    xml.tag(name).attr("x", units(x)).attr("y", units(y)).empty();
}
fn finite_span((x, y): Pair) -> bool {
    [x, y].into_iter().all(|v| v.is_finite() && v.abs() <= 157480.)
}

pub(super) fn write<'a>(body: &mut Body<'a>, xml: &mut Xml, fmt: &CharProps, object: &'a InlineObject) -> bool {
    let Some((w, h, float)) = object.frame() else { return false };
    if body.drawing_state.depth >= 8 || !finite_span((w, h)) || w < 0. || h < 0. || body.drawings >= 16_384 {
        return false;
    }
    if matches!(object, InlineObject::Image { ole: Some(source), .. } if !source.is_odf_object()) {
        return ole::write(body, xml, fmt, object).is_some();
    }
    if matches!(object, InlineObject::Shape { extra, .. } if extra.hr.is_some()) {
        return vml::rule(body, xml, fmt, object).is_some();
    }
    if let InlineObject::Graphic { graphic, .. } = object
        && graphic.kind == document::graphic::GraphicKind::Ink
    {
        return ink::write(body, xml, object, Some(fmt), None).is_some();
    }
    let uri = match object {
        InlineObject::Graphic { graphic, .. } if graphic.kind == document::graphic::GraphicKind::Diagram && graphic.smart_art.is_some() => {
            crate::diagram_parts::NS
        }
        InlineObject::Image { .. } => PICTURE,
        InlineObject::Group { canvas: Some(_), .. } => WPC,
        InlineObject::Group { canvas: None, .. } => WPG,
        InlineObject::Shape { .. } => WPS,
        _ => return false,
    };
    // Word uses the VML alternative only for older consumers that lack
    // DrawingML. Limit the duplicate story serialization to simple boxes.
    let fallback = match object {
        InlineObject::Shape { kind: ShapeKind::TextBox, story: Some(id), fill: None, stroke: None, .. }
            if !body.drawing_state.written.contains(id) =>
        {
            body.document.parts.get(id).filter(|part| {
                (part.body == TextBody::default() || part.body == TextBody { inset: Some([0; 4]), auto_fit: true, ..TextBody::default() })
                    && part.blocks.iter().all(|b| b.as_para().is_some_and(|p| p.objects.is_empty()))
            })
        }
        _ => None,
    };
    let Some(link) = body.open_link(xml, fmt) else { return false };
    let direct = fmt.link.as_deref().filter(|link| !link.starts_with('#')).map(|target| body.links.add("hyperlink", target, true));
    xml.open("w:r", &[]);
    if !formatting::character_with(xml, fmt, true, Some(body)) {
        return false;
    }
    if fallback.is_some() {
        xml.open("mc:AlternateContent", &[("xmlns:mc", MC), ("xmlns:wps", WPS)]);
        xml.open("mc:Choice", &[("Requires", "wps")]);
    }
    xml.open("w:drawing", &[]);
    if !frame(xml, float, (w, h), object, body.drawings + 1, direct.as_deref()) {
        return false;
    }
    body.drawings += 1;
    xml.open("a:graphic", &[]);
    xml.open("a:graphicData", &[("uri", uri), ("xmlns:wps", WPS), ("xmlns:wpg", WPG), ("xmlns:wpc", WPC)]);
    let mut pending = Xml::new();
    if let InlineObject::Graphic { graphic, .. } = object {
        if body.drawing_state.diagrams.append(xml, &mut body.links, graphic, &body.document.settings.theme_colors, w, h).is_none() {
            return false;
        }
    } else if !payload(body, xml, object, (0., 0.), 0, fallback.is_some().then_some(&mut pending)) {
        return false;
    }
    if close_frame(xml, float).is_none() {
        return false;
    }
    if fallback.is_some() {
        xml.close();
        xml.open("mc:Fallback", &[]);
        xml.open("w:pict", &[("xmlns:v", VML)]);
        xml.tag("v:shape").attr("style", format_args!("width:{w}pt;height:{h}pt")).attr("filled", "f").attr("stroked", "f").open();
        if fallback.is_some_and(|p| p.body.inset == Some([0; 4])) {
            xml.open("v:textbox", &[("inset", "0,0,0,0"), ("style", "mso-fit-shape-to-text:t")]);
        } else {
            xml.open("v:textbox", &[]);
        }
        let Some(next) = body.drawing_state.copied.checked_add(pending.as_str().len()).filter(|total| *total <= OUTPUT_LIMIT) else {
            body.split_budget = None;
            return false;
        };
        body.drawing_state.copied = next;
        xml.raw(pending.as_str());
        for _ in 0..5 {
            xml.close();
        }
    }
    xml.close();
    if link {
        xml.close();
    }
    true
}

fn close_frame(xml: &mut Xml, float: &Float) -> Option<()> {
    use document::para::SizeFrom;
    xml.close(); // graphicData
    xml.close(); // graphic
    for (horizontal, tag, child, scale) in
        [(true, "wp14:sizeRelH", "wp14:pctWidth", float.rel_w), (false, "wp14:sizeRelV", "wp14:pctHeight", float.rel_h)]
    {
        let Some(scale) = scale else { continue };
        let base = match scale.from {
            SizeFrom::Page => "page",
            SizeFrom::Margin => "margin",
            SizeFrom::InsideMargin => "insideMargin",
            SizeFrom::OutsideMargin => "outsideMargin",
            SizeFrom::LeftMargin if horizontal => "leftMargin",
            SizeFrom::RightMargin if horizontal => "rightMargin",
            SizeFrom::TopMargin if !horizontal => "topMargin",
            SizeFrom::BottomMargin if !horizontal => "bottomMargin",
            _ => return None,
        };
        xml.tag(tag).attr("xmlns:wp14", "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing").attr("relativeFrom", base).open();
        xml.tag(child).text(&scale.pct().to_string());
        xml.close();
    }
    xml.close(); // anchor or inline
    xml.close(); // drawing
    Some(())
}

fn frame(xml: &mut Xml, float: &Float, wh: Pair, object: &InlineObject, id: u32, direct: Option<&str>) -> bool {
    if float.page != 0
        || (float.wrap == Wrap::Inline && (float.rel_w.is_some() || float.rel_h.is_some()))
        || (float.wrap_polygon.is_some() && !matches!(float.wrap, Wrap::Tight | Wrap::Through))
        || !finite_span((float.x, float.y))
        || ![float.dist, float.dist_top, float.dist_bottom].iter().chain(float.effect.iter()).all(|v| (0.0..=157480.).contains(v))
    {
        return false;
    }
    let anchored = float.wrap != Wrap::Inline;
    let tag = xml.tag(if anchored { "wp:anchor" } else { "wp:inline" });
    if anchored {
        tag.attr("distT", units(float.dist_top))
            .attr("distB", units(float.dist_bottom))
            .attr("distL", units(float.dist))
            .attr("distR", units(float.dist))
            .attr("simplePos", 0)
            .attr("relativeHeight", float.z.checked_sub(1).unwrap_or(id - 1))
            .attr("behindDoc", u8::from(float.wrap == Wrap::BehindText))
            .attr("locked", 0)
            .attr("layoutInCell", u8::from(!float.outside_cell))
            .attr("allowOverlap", u8::from(!float.avoid_overlap))
            .open();
        point(xml, "wp:simplePos", (0., 0.));
        position(xml, true, float.h_rel, float.x, float.h_align);
        position(xml, false, float.v_rel, float.y, float.v_align);
    } else {
        tag.open();
    }
    extent(xml, "wp:extent", wh);
    let effects = if let InlineObject::Shape { effects, .. } = object {
        let intrinsic = effects.extent();
        std::array::from_fn(|i| float.effect[i].max(intrinsic[i]))
    } else {
        float.effect
    };
    if effects != [0.; 4] || float.rot != 0. {
        let (dx, dy) = if float.is_bare_turn() { (0., 0.) } else { float.effect_spin_pad(wh.0, wh.1) };
        let [l, t, r, b] = std::array::from_fn(|i| units((effects[i] + if i % 2 == 0 { dx } else { dy }).max(0.)));
        xml.tag("wp:effectExtent").attr("l", l).attr("t", t).attr("r", r).attr("b", b).empty();
    }
    match float.wrap {
        Wrap::Inline => (),
        Wrap::BehindText | Wrap::InFrontOfText => xml.empty("wp:wrapNone", &[]),
        Wrap::Square => xml.empty("wp:wrapSquare", &[("wrapText", float.wrap_text.ooxml())]),
        Wrap::TopAndBottom => xml.empty("wp:wrapTopAndBottom", &[]),
        Wrap::Tight | Wrap::Through => {
            use document::wrap::{MAX_WRAP_POINTS, WrapPolygon, shape_outline};
            let generated;
            let contour = if let Some(explicit) = &float.wrap_polygon {
                explicit.as_ref()
            } else {
                generated = match object {
                    InlineObject::Shape { kind, extra, .. } => {
                        shape_outline(*kind, wh.0, wh.1, extra.corner).and_then(|points| WrapPolygon::from_unit(false, &points))
                    }
                    _ => None,
                }
                .unwrap_or_else(|| WrapPolygon { edited: false, points: vec![[0, 0], [21600, 0], [21600, 21600], [0, 21600]] });
                &generated
            };
            if !(3..=MAX_WRAP_POINTS).contains(&contour.points.len()) {
                return false;
            }
            xml.open(if float.wrap == Wrap::Tight { "wp:wrapTight" } else { "wp:wrapThrough" }, &[("wrapText", float.wrap_text.ooxml())]);
            xml.tag("wp:wrapPolygon").attr("edited", u8::from(contour.edited)).open();
            for (i, [x, y]) in contour.points.iter().chain(contour.points.first()).enumerate() {
                xml.tag(if i == 0 { "wp:start" } else { "wp:lineTo" }).attr("x", x).attr("y", y).empty();
            }
            xml.close();
            xml.close();
        }
    }
    let alt = match object {
        InlineObject::Image { alt, .. } | InlineObject::Graphic { alt, .. } => alt,
        _ => &float.alt.text,
    };
    let doc = xml
        .tag("wp:docPr")
        .attr("id", id)
        .attr("name", format_args!("{} {id}", if matches!(object, InlineObject::Graphic { .. }) { "Chart" } else { "Drawing" }))
        .attr_opt("descr", (!alt.is_empty()).then_some(alt))
        .attr_opt("title", (!float.alt.title.is_empty()).then_some(&float.alt.title))
        .attr_opt("hidden", float.hidden.then_some(1));
    if direct.is_some() || float.alt.decorative || float.creation_id.is_some() {
        doc.open();
        if let Some(id) = direct {
            xml.empty("a:hlinkClick", &[("r:id", id)]);
        }
        if drawing_extensions(xml, float).is_none() {
            return false;
        }
        xml.close();
    } else {
        doc.empty();
    }
    true
}

fn drawing_extensions(xml: &mut Xml, float: &Float) -> Option<()> {
    if !float.alt.decorative && float.creation_id.is_none() {
        return Some(());
    }
    xml.open("a:extLst", &[]);
    if float.alt.decorative {
        xml.open("a:ext", &[("uri", "{C183D7F6-B498-43B3-948B-1728B52AA6E4}")]);
        xml.empty("adec:decorative", &[("xmlns:adec", "http://schemas.microsoft.com/office/drawing/2017/decorative"), ("val", "1")]);
        xml.close();
    }
    if let Some(id) = &float.creation_id {
        if !document::para::valid_creation_id(id) {
            return None;
        }
        xml.open("a:ext", &[("uri", crate::DRAWING_CREATION_EXT)]);
        xml.empty("a16:creationId", &[("xmlns:a16", crate::DRAWING_CREATION_NS), ("id", id)]);
        xml.close();
    }
    xml.close();
    Some(())
}

fn position(xml: &mut Xml, h: bool, anchor: Anchor, coord: f32, align: Option<FloatAlign>) {
    let relative = match anchor {
        Anchor::Page => "page",
        Anchor::Margin => "margin",
        Anchor::Column => "column",
        Anchor::Paragraph => "paragraph",
        Anchor::LeftMargin => "leftMargin",
        Anchor::RightMargin => "rightMargin",
        Anchor::TopMargin => "topMargin",
        Anchor::BottomMargin => "bottomMargin",
        Anchor::InsideMargin => "insideMargin",
        Anchor::OutsideMargin => "outsideMargin",
        Anchor::Character => "character",
        Anchor::Line => "line",
    };
    xml.open(if h { "wp:positionH" } else { "wp:positionV" }, &[("relativeFrom", relative)]);
    if let Some(align) = align {
        xml.tag("wp:align").text(align.ooxml(h));
    } else {
        xml.tag("wp:posOffset").text(&units(coord).to_string());
    }
    xml.close();
}

fn transform(xml: &mut Xml, float: &Float, at: Pair, wh: Pair, group: Option<Pair>) -> bool {
    if !float.rot.is_finite() || float.rot.abs() > 36000. || !finite_span(at) || !finite_span(wh) || group.is_some_and(|p| !finite_span(p)) {
        return false;
    }
    xml.tag("a:xfrm")
        .attr_opt("rot", (float.rot != 0.).then_some((float.rot * 60000.).round() as i32))
        .attr_opt("flipH", float.flip_h.then_some(1))
        .attr_opt("flipV", float.flip_v.then_some(1))
        .open();
    point(xml, "a:off", at);
    extent(xml, "a:ext", wh);
    if let Some(space) = group {
        point(xml, "a:chOff", (0., 0.));
        extent(xml, "a:chExt", space);
    }
    xml.close();
    true
}

fn payload<'a>(body: &mut Body<'a>, xml: &mut Xml, object: &'a InlineObject, at: Pair, depth: usize, fallback: Option<&mut Xml>) -> bool {
    if depth >= 16 {
        return false;
    }
    let Some((w, h, float)) = object.frame() else { return false };
    if w < 0. || h < 0. || !finite_span((w, h)) {
        return false;
    }
    match object {
        InlineObject::Graphic { graphic, .. } if graphic.kind == document::graphic::GraphicKind::Ink => {
            return ink::write(body, xml, object, None, Some(at)).is_some();
        }
        InlineObject::Shape { kind, fill, stroke, stroke_width, story, extra, freeform, effects, .. } => {
            if (freeform.is_some() != (*kind == ShapeKind::Freeform)) || extra.odf_geometry.is_some() || extra.hr.is_some() {
                return false;
            }
            xml.open("wps:wsp", &[]);
            if extra.id != 0
                || depth > 0
                    && (float.hidden
                        || float.alt.decorative
                        || float.creation_id.is_some()
                        || !float.alt.text.is_empty()
                        || !float.alt.title.is_empty())
            {
                let tag = xml
                    .tag("wps:cNvPr")
                    .attr("id", extra.id)
                    .attr("name", "Shape")
                    .attr_opt("hidden", (depth > 0 && float.hidden).then_some(1))
                    .attr_opt("descr", (depth > 0 && !float.alt.text.is_empty()).then_some(&float.alt.text))
                    .attr_opt("title", (depth > 0 && !float.alt.title.is_empty()).then_some(&float.alt.title));
                if depth > 0 && (float.alt.decorative || float.creation_id.is_some()) {
                    tag.open();
                    if drawing_extensions(xml, float).is_none() {
                        return false;
                    }
                    xml.close();
                } else {
                    tag.empty();
                }
            }
            if kind.is_connector() {
                xml.open("wps:cNvCnPr", &[]);
                for (name, edge) in [("a:stCxn", extra.start), ("a:endCxn", extra.end)] {
                    if let Some(edge) = edge {
                        xml.tag(name).attr("id", edge.shape_id).attr("idx", edge.site()).empty();
                    }
                }
                xml.close();
            } else {
                if extra.start.is_some() || extra.end.is_some() {
                    return false;
                }
                let tag = xml.tag("wps:cNvSpPr").attr_opt("txBox", (*kind == ShapeKind::TextBox).then_some(1));
                if extra.lock_arrowheads {
                    tag.open();
                    xml.empty("a:spLocks", &[("noChangeArrowheads", "1")]);
                    xml.close();
                } else {
                    tag.empty();
                }
            }
            xml.open("wps:spPr", &[]);
            if !transform(xml, float, at, (w, h), None) {
                return false;
            }
            if let Some(form) = freeform.as_deref() {
                if !geometry::write(xml, form) {
                    return false;
                }
            } else {
                let Some(preset) = kind.drawingml_preset() else { return false };
                xml.open("a:prstGeom", &[("prst", preset)]);
                if let Some(adj) = extra.corner.filter(|_| matches!(kind, ShapeKind::Frame | ShapeKind::RoundedRectangle)) {
                    xml.open("a:avLst", &[]);
                    xml.tag("a:gd")
                        .attr("name", if *kind == ShapeKind::Frame { "adj1" } else { "adj" })
                        .attr("fmla", format_args!("val {adj}"))
                        .empty();
                    xml.close();
                } else {
                    xml.empty("a:avLst", &[]);
                }
                if extra.corner.is_some() && !matches!(kind, ShapeKind::Frame | ShapeKind::RoundedRectangle) {
                    return false;
                }
                xml.close();
            }
            let mut shown = None;
            if let Some(form) = freeform {
                if !(0. ..=1.).contains(&form.alpha) {
                    return false;
                }
                if form.alpha != 1. || form.ink.is_some() || form.order.is_some() {
                    let generated_cap = form.ink.is_some() && extra.cap.is_flat();
                    let generated_paint = form.alpha != 1. && stroke.is_some() && extra.outline_fill.is_none();
                    let mut paint = extra.clone();
                    if generated_cap {
                        paint.cap = document::connector::LineCap::Round;
                    }
                    if generated_paint && let Some(stroke) = stroke {
                        paint.outline_fill =
                            Some(Fill::Flat(document::wordart::ColorOpacity { color: *stroke, transparency: 100. - form.alpha * 100. }));
                    }
                    shown = Some((form, paint, generated_paint, generated_cap));
                }
            }
            if !paint(xml, fill.as_ref())
                || !outline(xml, *stroke, *stroke_width, shown.as_ref().map_or(extra, |(_, p, _, _)| p))
                || !write_effects(xml, *effects)
            {
                return false;
            }
            if let Some((form, _, generated_paint, generated_cap)) = shown {
                xml.open("a:extLst", &[]);
                xml.open("a:ext", &[("uri", "urn:skaf:docs:freeform")]);
                xml.tag("sdf:positionedStroke")
                    .attr("xmlns:sdf", "urn:skaf:docs:freeform")
                    .attr("opacity", (form.alpha * 100000.).round() as u32)
                    .attr_opt("tool", form.ink.map(|tool| tool.name()))
                    .attr_opt("order", form.order)
                    .attr_opt("generatedPaint", generated_paint.then_some(1))
                    .attr_opt("generatedCap", generated_cap.then_some(1))
                    .empty();
                xml.close();
                xml.close();
            }
            xml.close();
            let story_style = story.and_then(|id| body.document.parts.get(&id)).map(|part| &part.body).or(extra.empty_text.as_deref());
            if let Some(tint) = story_style.and_then(|props| props.auto_color) {
                xml.open("wps:style", &[]);
                for key in ["a:lnRef", "a:fillRef", "a:effectRef"] {
                    xml.empty(key, &[("idx", "0")]);
                }
                xml.open("a:fontRef", &[("idx", "minor")]);
                if !color(xml, tint, 0.) {
                    return false;
                }
                xml.close();
                xml.close();
            }
            if !story_xml(body, xml, *story, fallback, extra.warp.as_ref(), extra.empty_text.as_deref()) {
                return false;
            }
            xml.close();
        }
        InlineObject::Image { ole, .. } => {
            // The editable OpenDocument object remains available in the model
            // and in ODT exports. Word packages receive its preview only.
            let preview = ole.as_deref().is_some_and(document::graphic::Embedded::is_odf_object);
            if !image(body, xml, object, at, depth > 0, preview) {
                return false;
            }
        }
        InlineObject::Group { ch_w, ch_h, children, canvas, .. } => {
            if children.len() > MAX_GROUP_CHILDREN || *ch_w <= 0. || *ch_h <= 0. {
                return false;
            }
            let canvas_frame = canvas.is_some();
            let name = if canvas_frame {
                "wpc:wpc"
            } else if depth > 0 {
                "wpg:grpSp"
            } else {
                "wpg:wgp"
            };
            xml.open(name, &[]);
            if canvas_frame {
                if (w, h) != (*ch_w, *ch_h) || at != (0., 0.) {
                    return false;
                }
            } else {
                if depth > 0
                    && (float.hidden
                        || float.alt.decorative
                        || float.creation_id.is_some()
                        || !float.alt.text.is_empty()
                        || !float.alt.title.is_empty())
                {
                    let tag = xml
                        .tag("wpg:cNvPr")
                        .attr("id", 0)
                        .attr("name", "Group")
                        .attr_opt("descr", (!float.alt.text.is_empty()).then_some(&float.alt.text))
                        .attr_opt("title", (!float.alt.title.is_empty()).then_some(&float.alt.title))
                        .attr_opt("hidden", float.hidden.then_some(1));
                    if float.alt.decorative || float.creation_id.is_some() {
                        tag.open();
                        if drawing_extensions(xml, float).is_none() {
                            return false;
                        }
                        xml.close();
                    } else {
                        tag.empty();
                    }
                }
                xml.empty("wpg:cNvGrpSpPr", &[]);
                xml.open("wpg:grpSpPr", &[]);
                if !transform(xml, float, at, (w, h), Some((*ch_w, *ch_h))) {
                    return false;
                }
                xml.close();
            }
            if let Some(canvas) = canvas {
                if let Some(fill) = canvas.fill.as_ref() {
                    xml.open("wpc:bg", &[]);
                    if !paint(xml, Some(fill)) {
                        return false;
                    }
                    xml.close();
                }
                if canvas.stroke.is_some() {
                    xml.open("wpc:whole", &[]);
                    if !outline(xml, canvas.stroke, canvas.stroke_width, &ShapeExtra::default()) {
                        return false;
                    }
                    xml.close();
                }
            }
            for child in children {
                if !payload(body, xml, &child.obj, (child.x, child.y), depth + 1, None) {
                    return false;
                }
            }
            if canvas_frame && (float.rot != 0. || float.flip_h || float.flip_v) {
                if !float.rot.is_finite() || float.rot.abs() > 36000. {
                    return false;
                }
                xml.open("wpc:extLst", &[]);
                xml.open("a:ext", &[("uri", document::interop::CANVAS_TRANSFORM)]);
                xml.tag("a:xfrm")
                    .attr_opt("rot", (float.rot != 0.).then_some((float.rot * 60000.).round() as i32))
                    .attr_opt("flipH", float.flip_h.then_some(1))
                    .attr_opt("flipV", float.flip_v.then_some(1))
                    .empty();
                xml.close();
                xml.close();
            }
            xml.close();
        }
        _ => return false,
    }
    true
}

fn story_xml<'a>(
    body: &mut Body<'a>,
    xml: &mut Xml,
    id: Option<u32>,
    fallback: Option<&mut Xml>,
    warp: Option<&document::wordart::TextWarp>,
    empty_text: Option<&TextBody>,
) -> bool {
    let mut props = empty_text.copied().unwrap_or_default();
    if let Some(id) = id {
        let Some(part) = body.document.parts.get(&id).filter(|part| part.kind == PartKind::TextBox) else { return false };
        props = part.body;
        let chains = body.drawing_state.chains.get_or_insert_with(|| {
            body.document
                .text_box_chains()
                .into_iter()
                .enumerate()
                .flat_map(|(i, chain)| chain.into_iter().enumerate().map(move |(seq, id)| (id, ((i + 1) as u32, seq as u32))))
                .collect()
        });
        let info = chains.get(&id).copied();
        if props.next.is_some() && info.is_none() {
            return false;
        }
        if let Some((chain, seq)) = info.filter(|(_, seq)| *seq != 0) {
            if part.blocks.iter().any(|p| p.as_para().is_none_or(|p| !p.text.is_empty())) {
                return false;
            }
            xml.tag("wps:linkedTxbx").attr("id", chain).attr("seq", seq).empty();
        } else {
            xml.tag("wps:txbx").attr_opt("id", info.map(|(chain, _)| chain)).open();
            let first = body.drawing_state.written.insert(id);
            if first {
                let mut holder = Xml::new();
                let target = if fallback.is_some() { &mut holder } else { &mut *xml };
                target.open("w:txbxContent", &[]);
                body.drawing_state.depth += 1;
                let supported = body.blocks(target, &part.blocks, 1);
                body.drawing_state.depth -= 1;
                if !supported {
                    return false;
                }
                if part.blocks.is_empty() {
                    target.empty("w:p", &[]);
                }
                target.close();
                if let Some(copy) = fallback {
                    copy.raw(holder.as_str());
                    xml.raw(holder.as_str());
                }
            } else {
                xml.open("w:txbxContent", &[]);
                xml.empty("w:p", &[]);
                xml.close();
            }
            xml.close();
        }
    }
    let mut tag = xml
        .tag("wps:bodyPr")
        .attr_opt("upright", props.upright.then_some("1"))
        .attr_opt("vert", (props.vert != TextVert::Horz).then_some(props.vert.ooxml()))
        .attr_opt("horzOverflow", props.clip_horizontal.then_some("clip"))
        .attr_opt("vertOverflow", props.clip_vertical.then_some("clip"))
        .attr_opt("anchor", (props.anchor != VAlign::Top).then_some(anchor_ooxml(props.anchor)));
    if let Some(values) = props.inset {
        for (key, v) in ["lIns", "tIns", "rIns", "bIns"].into_iter().zip(values) {
            tag = tag.attr(key, v);
        }
    }
    if props.auto_fit || warp.is_some() || props.relief.is_some() {
        tag.open();
        if let Some(warp) = warp {
            let Some(safe) = warp.sanitized().filter(|safe| safe == warp) else {
                return false;
            };
            xml.open("a:prstTxWarp", &[("prst", &safe.preset)]);
            xml.open("a:avLst", &[]);
            for (name, value) in safe.guides.into_values() {
                xml.tag("a:gd").attr("name", &name).attr("fmla", format_args!("val {value}")).empty();
            }
            xml.close();
            xml.close();
        }
        if props.auto_fit {
            xml.empty("a:spAutoFit", &[]);
        }
        if let Some(style) = props.relief
            && !crate::relief::write(xml, style)
        {
            return false;
        }
        xml.close();
    } else {
        tag.empty();
    }
    true
}

pub(super) fn register_image<'a>(body: &mut Body<'a>, media: &'a str) -> bool {
    if body.document.media.get(media).is_none_or(|bytes| bytes.is_empty())
        || media.rsplit_once('.').is_none_or(|(_, ext)| image_type(ext).is_none())
        || media.len() > 120
        || media.starts_with('.')
        || !media.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    match body.images.entry(media) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            if !body.image_paths.insert(media.to_ascii_lowercase()) {
                return false;
            }
            entry.insert(format!("media/{media}"))
        }
    };
    true
}

fn image<'a>(body: &mut Body<'a>, xml: &mut Xml, object: &'a InlineObject, at: Pair, member: bool, preview: bool) -> bool {
    let InlineObject::Image { media, w, h, float, alt, crop, fx, ole } = object else { return false };
    let wh = (*w, *h);
    if ole.is_some() && !preview {
        return false;
    }
    if crop.iter().any(|v| !(0. ..=1.).contains(v)) || !register_image(body, media) {
        return false;
    }
    let Some(name) = body.images.get(media.as_str()) else {
        return false;
    };
    let relation = body.links.add("image", name, false);
    xml.open("pic:pic", &[]);
    xml.open("pic:nvPicPr", &[]);
    let tag = xml
        .tag("pic:cNvPr")
        .attr("id", 0)
        .attr("name", name)
        .attr_opt("descr", (member && !alt.is_empty()).then_some(alt))
        .attr_opt("title", (member && !float.alt.title.is_empty()).then_some(&float.alt.title))
        .attr_opt("hidden", (member && float.hidden).then_some(1));
    if member && (float.alt.decorative || float.creation_id.is_some()) {
        tag.open();
        if drawing_extensions(xml, float).is_none() {
            return false;
        }
        xml.close();
    } else {
        tag.empty();
    }
    xml.empty("pic:cNvPicPr", &[]);
    xml.close();
    xml.open("pic:blipFill", &[]);
    if *fx != fx.clamped() {
        return false;
    }
    let blip = xml.tag("a:blip").attr("r:embed", relation);
    let qr_text = float.qr_text.as_deref().filter(|text| text.len() <= document::para::MAX_QR_TEXT_BYTES && !text.trim().is_empty());
    if !fx.changes_pixels() && fx.transparency == 0 && qr_text.is_none() {
        blip.empty();
    } else {
        blip.open();
        if fx.transparency != 0 {
            xml.tag("a:alphaModFix").attr("amt", 100000 - fx.transparency).empty();
        }
        if fx.changes_pixels() {
            xml.tag("a:lum").attr("bright", fx.bright).attr("contrast", fx.contrast).empty();
        }
        if let Some(text) = qr_text {
            // Word reads the embedded picture normally. Skaf reads its source from the extension.
            xml.open("a:extLst", &[]);
            xml.open("a:ext", &[("uri", crate::QR_PICTURE_EXT)]);
            xml.tag("sqr:text").attr("xmlns:sqr", crate::QR_PICTURE_NS).text(&STANDARD.encode(text));
            xml.close();
            xml.close();
        }
        xml.close();
    }
    if *crop != [0.; 4] {
        let mut tag = xml.tag("a:srcRect");
        for (side, value) in ["l", "t", "r", "b"].into_iter().zip(crop) {
            tag = tag.attr(side, (value * 100000.).round() as u32);
        }
        tag.empty();
    }
    xml.open("a:stretch", &[]);
    xml.empty("a:fillRect", &[]);
    xml.close();
    xml.close();
    xml.open("pic:spPr", &[]);
    if !transform(xml, float, at, wh, None) {
        return false;
    }
    xml.open("a:prstGeom", &[("prst", "rect")]);
    xml.empty("a:avLst", &[]);
    xml.close();
    if let Some(radius) = fx.soft_edge_emu {
        xml.open("a:effectLst", &[]);
        xml.tag("a:softEdge").attr("rad", radius).empty();
        xml.close();
    }
    xml.close();
    xml.close();
    true
}

fn color(xml: &mut Xml, color: Rgb, transparent: f32) -> bool {
    if !(0. ..=100.).contains(&transparent) {
        return false;
    }
    let tag = xml.tag("a:srgbClr").attr("val", color.hex());
    if transparent == 0. {
        tag.empty();
    } else {
        tag.open();
        xml.tag("a:alpha").attr("val", ((100. - transparent) * 1000.).round() as u32).empty();
        xml.close();
    }
    true
}

fn paint(xml: &mut Xml, fill: Option<&Fill>) -> bool {
    match fill {
        None => xml.empty("a:noFill", &[]),
        Some(Fill::Flat(document::wordart::ColorOpacity { color: rgb, transparency })) => {
            xml.open("a:solidFill", &[]);
            if !color(xml, *rgb, *transparency) {
                return false;
            }
            xml.close();
        }
        Some(Fill::Gradient(gradient)) => {
            if gradient.stops.len() < 2 || gradient.stops.len() > 64 {
                return false;
            }
            let flip = match gradient.flip {
                GradientFlip::None => "none",
                GradientFlip::X => "x",
                GradientFlip::Y => "y",
                GradientFlip::Xy => "xy",
            };
            xml.tag("a:gradFill").attr("rotWithShape", u8::from(gradient.rot_with_shape)).attr("flip", flip).open();
            xml.open("a:gsLst", &[]);
            for stop in &gradient.stops {
                if !(0. ..=100.).contains(&stop.pos) {
                    return false;
                }
                xml.tag("a:gs").attr("pos", (stop.pos * 1000.).round() as u32).open();
                if !color(xml, stop.ink.color, stop.ink.transparency) {
                    return false;
                }
                xml.close();
            }
            xml.close();
            match gradient.kind {
                GradientKind::Linear { angle, scaled } if angle.is_finite() => {
                    xml.tag("a:lin").attr("ang", (angle * 60000.).round() as i32).attr("scaled", u8::from(scaled)).empty();
                }
                GradientKind::Path { shape, focus } => {
                    let key = match shape {
                        PathShape::Circle => "circle",
                        PathShape::Rect => "rect",
                        PathShape::Shape => "shape",
                    };
                    xml.open("a:path", &[("path", key)]);
                    if !gradient_rect(xml, "a:fillToRect", focus, 100.) {
                        return false;
                    }
                    xml.close();
                }
                _ => return false,
            }
            if let Some(tile) = gradient.tile
                && !gradient_rect(xml, "a:tileRect", tile, 1000.)
            {
                return false;
            }
            xml.close();
        }
    }
    true
}

fn gradient_rect(xml: &mut Xml, name: &str, edges: [f32; 4], limit: f32) -> bool {
    let mut tag = xml.tag(name);
    for (key, value) in ["l", "t", "r", "b"].into_iter().zip(edges) {
        if !(-limit..=limit).contains(&value) {
            return false;
        }
        tag = tag.attr(key, (value * 1000.).round() as i32);
    }
    tag.empty();
    true
}

fn outline(xml: &mut Xml, stroke: Option<Rgb>, width: f32, extra: &ShapeExtra) -> bool {
    if !(0. ..=1584.).contains(&width) {
        return false;
    }
    xml.tag("a:ln")
        .attr("w", units(width))
        .attr_opt("cap", (!extra.cap.is_flat()).then_some(extra.cap.ooxml()))
        .attr_opt("cmpd", (!extra.compound.is_single()).then_some(extra.compound.ooxml()))
        .open();
    let solid = stroke.map(Fill::solid);
    if !paint(xml, extra.outline_fill.as_ref().or(solid.as_ref())) {
        return false;
    }
    if let document::line_dash::LineDash::Custom(entries) = &extra.dash {
        if entries.is_empty() || entries.len() > document::line_dash::MAX_DASH_STOPS {
            return false;
        }
        xml.open("a:custDash", &[]);
        for &(ink, space) in entries {
            if ink == 0 || space == 0 || ink > 10_000_000 || space > 10_000_000 {
                return false;
            }
            xml.tag("a:ds").attr("d", ink).attr("sp", space).empty();
        }
        xml.close();
    } else if !extra.dash.is_solid()
        && let Some(dash) = extra.dash.ooxml()
    {
        xml.empty("a:prstDash", &[("val", dash)]);
    }
    if let Some(limit) = extra.miter_limit {
        xml.tag("a:miter").attr("lim", limit).empty();
    }
    for (name, enabled, style) in [("a:headEnd", extra.arrow_start, &extra.start_style), ("a:tailEnd", extra.arrow_end, &extra.end_style)] {
        if enabled {
            arrow(xml, name, style);
        }
    }
    xml.close();
    true
}

fn arrow(xml: &mut Xml, name: &str, style: &ArrowStyle) {
    xml.empty(name, &style.attributes());
}

fn write_effects(xml: &mut Xml, effects: document::effects::ShapeEffects) -> bool {
    if effects.is_empty() {
        return true;
    }
    let effects = effects.sanitized();
    xml.open("a:effectLst", &[]);
    if let Some(shadow) = effects.shadow {
        xml.tag("a:outerShdw")
            .attr("blurRad", units(shadow.blur))
            .attr("dist", units(shadow.distance))
            .attr("dir", (shadow.angle * 60000.).round() as i64)
            .attr("algn", shadow_anchor(shadow.angle))
            .attr("rotWithShape", u8::from(shadow.rot_with_shape))
            .open();
        if !color(xml, shadow.color, shadow.transparency) {
            return false;
        }
        xml.close();
    }
    if let Some(glow) = effects.glow {
        xml.tag("a:glow").attr("rad", units(glow.falloff.radius)).open();
        if !color(xml, glow.color, glow.falloff.transparency) {
            return false;
        }
        xml.close();
    }
    if let Some(radius) = effects.soft_edge {
        xml.tag("a:softEdge").attr("rad", units(radius)).empty();
    }
    xml.close();
    true
}

fn shadow_anchor(angle: f32) -> &'static str {
    const ANCHORS: [&str; 8] = ["l", "tl", "t", "tr", "r", "br", "b", "bl"];
    ANCHORS[((angle / 45.).round() as usize) % 8]
}
