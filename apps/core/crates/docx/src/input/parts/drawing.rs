use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
mod colors;
mod geometry;
mod ink;
mod linked;

pub(in crate::input) const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
pub(in crate::input) const WPG: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
pub(in crate::input) const WPC: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";

pub(super) struct Context<'c, 'p> {
    pub(super) cache: &'c mut Cache,
    pub(super) pkg: &'c mut LazyPackage<'p>,
    pub(super) rels: &'c Rels,
    pub(super) doc: &'c mut Document,
}

impl Context<'_, '_> {
    pub(super) fn tick(&mut self) -> Option<()> {
        self.cache.drawing_budget = self.cache.drawing_budget.checked_add(1)?;
        (self.cache.drawing_budget <= 16_384).then_some(())
    }

    pub(super) fn story(&mut self, content: Option<&El>, body: document::TextBody) -> Option<u32> {
        use document::{Paragraph, PartKind, para_block};
        if self.cache.box_depth >= 8 || self.doc.parts.len() >= 4096 {
            return None;
        }
        let blocks = if let Some(content) = content {
            if !content.attrs.is_empty() {
                return None;
            }
            self.cache.box_depth += 1;
            let mut remaining = 4096;
            let mut review = super::Review::with_pool(&self.cache.revision_pool);
            let value = crate::input::notes::story_blocks(content, &mut remaining, &mut review, self.rels, |node| {
                if matches!(node.name.as_str(), "w:footnoteReference" | "w:endnoteReference") {
                    crate::input::notes::lookup(node, &self.cache.note_references).map(|note| vec![note])
                } else {
                    self.cache.objects(node, self.pkg, self.rels, self.doc)
                }
            });
            self.cache.box_depth -= 1;
            if !review.anchors.is_empty() {
                return None;
            }
            value?
        } else {
            vec![para_block(Paragraph::new())]
        };
        let id = self.doc.try_add_part(PartKind::TextBox, blocks).ok()?;
        self.doc.parts.get_mut(&id)?.body = body;
        Some(id)
    }
}

use document::{
    MAX_TEXT_BOX_INSET, Rgb, TEXT_BOX_INSET, TextBody,
    connector::{ArrowStyle, ConnEnd, ShapeExtra},
    effects::{Glow, Shadow, ShapeEffects},
    fill::Fill,
    para::{Anchor, CanvasStyle, Float, FloatAlign, GroupChild, MAX_GROUP_CHILDREN, ShapeKind, Wrap, WrapText},
    props::{TextVert, valign_from_anchor},
};

const STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing";
type Pair = (f32, f32);
type Positioned = (Pair, InlineObject);

fn attrs(el: &El, known: &[&str]) -> Option<()> {
    el.attrs.iter().all(|(key, _)| known.contains(&key.as_str())).then_some(())
}
fn emu(value: &str) -> Option<f32> {
    let n = value.parse::<i64>().ok()?;
    (n.unsigned_abs() <= 2_000_000_000).then_some(n as f32 / 12700.)
}
fn measure(node: &El, key: &str) -> Option<f32> {
    emu(node.attr(key).unwrap_or("0"))
}

fn wrap_distance(node: &El, key: &str) -> Option<f32> {
    // Word can serialize -1 EMU as an unsigned wrap distance.
    if node.attr(key) == Some("4294967295") {
        return Some(0.);
    }
    Some(measure(node, key)?.max(0.))
}

fn pair(el: &El, (x, y): (&str, &str)) -> Option<Pair> {
    formatting::leaf(el, &[x, y])?;
    Some((emu(el.attr(x)?)?, emu(el.attr(y)?)?))
}
fn size(el: &El) -> Option<Pair> {
    let (w, h) = pair(el, ("cx", "cy"))?;
    (w >= 0. && h >= 0.).then_some((w, h))
}
fn flag(el: &El, key: &str, default: bool) -> Option<bool> {
    match el.attr(key) {
        None => Some(default),
        Some("1" | "true" | "on") => Some(true),
        Some("0" | "false" | "off") => Some(false),
        _ => None,
    }
}

#[derive(Default)]
struct Transform {
    at: Pair,
    size: Option<Pair>,
    origin: Pair,
    child_size: Option<Pair>,
    angle: f32,
    flip_h: bool,
    flip_v: bool,
}
impl Transform {
    fn read(el: &El) -> Option<Self> {
        attrs(el, &["rot", "flipH", "flipV"])?;
        let mut tr = Self {
            angle: el.attr("rot").unwrap_or("0").parse::<i32>().ok()? as f32 / 60000.,
            flip_h: flag(el, "flipH", false)?,
            flip_v: flag(el, "flipV", false)?,
            ..Self::default()
        };
        for child in el.elements() {
            match child.name.as_str() {
                "a:off" => tr.at = pair(child, ("x", "y"))?,
                "a:ext" => tr.size = Some(size(child)?),
                "a:chOff" => tr.origin = pair(child, ("x", "y"))?,
                "a:chExt" => tr.child_size = Some(size(child)?),
                _ => return None,
            }
        }
        Some(tr)
    }
    fn apply(&self, float: &mut Float) {
        float.rot = self.angle;
        float.flip_h = self.flip_h;
        float.flip_v = self.flip_v;
    }
}

fn description(el: &El, float: &mut Float) -> Option<()> {
    attrs(el, &["id", "name", "descr", "title", "hidden"])?;
    if el.attrs.iter().any(|(_, v)| v.len() > 10000) {
        return None;
    }
    float.hidden = flag(el, "hidden", false)?;
    float.alt.title = el.attr("title").unwrap_or_default().into();
    float.alt.text = el.attr("descr").unwrap_or_default().into();
    let mut extensions = false;
    for e in el.elements() {
        match e.name.as_str() {
            "a:hlinkClick" => {
                formatting::leaf(e, &["r:id", "tooltip", "tgtFrame"])?;
                if e.attr("tgtFrame").is_some_and(|value| !matches!(value.trim_matches('"'), "_blank" | "_self" | "_parent" | "_top")) {
                    return None;
                }
            }
            "a:extLst" if !extensions => {
                attrs(e, &[])?;
                extensions = true;
                let mut decorative = false;
                for ext in e.elements() {
                    if ext.name != "a:ext" {
                        return None;
                    }
                    attrs(ext, &["uri"])?;
                    match ext.attr("uri")? {
                        "{C183D7F6-B498-43B3-948B-1728B52AA6E4}" if !decorative => {
                            let record = only_child(ext, "adec:decorative")?;
                            formatting::leaf(record, &["val"])?;
                            float.alt.decorative = flag(record, "val", false)?;
                            decorative = true;
                        }
                        crate::DRAWING_CREATION_EXT if float.creation_id.is_none() => {
                            let record = only_child(ext, "a16:creationId")?;
                            formatting::leaf(record, &["id"])?;
                            let id = record.attr("id")?;
                            if !document::para::valid_creation_id(id) {
                                return None;
                            }
                            float.creation_id = Some(Arc::new(id.to_owned()));
                        }
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    Some(())
}

fn axis(el: &El) -> Option<(Anchor, f32, Option<FloatAlign>)> {
    attrs(el, &["relativeFrom"])?;
    let anchor = match el.attr("relativeFrom")? {
        "page" => Anchor::Page,
        "margin" => Anchor::Margin,
        "column" => Anchor::Column,
        "paragraph" => Anchor::Paragraph,
        "leftMargin" => Anchor::LeftMargin,
        "rightMargin" => Anchor::RightMargin,
        "topMargin" => Anchor::TopMargin,
        "bottomMargin" => Anchor::BottomMargin,
        "insideMargin" => Anchor::InsideMargin,
        "outsideMargin" => Anchor::OutsideMargin,
        "character" => Anchor::Character,
        "line" => Anchor::Line,
        _ => return None,
    };
    let mut children = el.elements();
    let mode = children.next()?;
    if children.next().is_some() {
        return None;
    }
    formatting::leaf(mode, &[])?;
    let text = mode.text();
    match mode.name.as_str() {
        "wp:posOffset" => Some((anchor, emu(text.trim())?, None)),
        "wp:align" => Some((anchor, 0., Some(FloatAlign::from_ooxml(text.trim())?))),
        _ => None,
    }
}

fn wrap(el: &El, float: &mut Float) -> Option<()> {
    use document::wrap::{MAX_WRAP_POINTS, WrapPolygon};
    attrs(el, &["wrapText", "distL", "distR", "distT", "distB"])?;
    float.wrap = match el.name.as_str() {
        "wp:wrapSquare" if el.elements().next().is_none() => Wrap::Square,
        "wp:wrapTopAndBottom" if el.elements().next().is_none() => Wrap::TopAndBottom,
        "wp:wrapTight" | "wp:wrapThrough" => {
            let contour = only_child(el, "wp:wrapPolygon")?;
            attrs(contour, &["edited"])?;
            let edited = flag(contour, "edited", false)?;
            let mut points = Vec::new();
            for point in contour.elements() {
                if points.len() > MAX_WRAP_POINTS || point.name != if points.is_empty() { "wp:start" } else { "wp:lineTo" } {
                    return None;
                }
                formatting::leaf(point, &["x", "y"])?;
                points.push((point.attr("x")?.parse::<i64>().ok()?, point.attr("y")?.parse::<i64>().ok()?));
            }
            if points.first() == points.last() {
                points.pop();
            }
            if points.len() > MAX_WRAP_POINTS {
                return None;
            }
            if edited || points != [(0, 0), (21600, 0), (21600, 21600), (0, 21600)] {
                float.wrap_polygon = Some(std::sync::Arc::new(WrapPolygon::new(edited, points)?));
            }
            if el.name == "wp:wrapTight" { Wrap::Tight } else { Wrap::Through }
        }
        _ => return None,
    };
    if let Some(side) = el.attr("wrapText") {
        float.wrap_text = WrapText::from_ooxml(side)?;
    }
    if el.attr("distL").is_some() || el.attr("distR").is_some() {
        float.dist = measure(el, "distL")?.max(measure(el, "distR")?).max(0.);
    }
    if el.attr("distT").is_some() {
        float.dist_top = measure(el, "distT")?.max(0.);
    }
    if el.attr("distB").is_some() {
        float.dist_bottom = measure(el, "distB")?.max(0.);
    }
    Some(())
}

impl Context<'_, '_> {
    pub(super) fn frame(&mut self, node: &El) -> Option<Option<InlineObject>> {
        attrs(node, &[])?;
        let mut children = node.elements();
        let frame = children.next()?;
        if children.next().is_some() || !matches!(frame.name.as_str(), "wp:inline" | "wp:anchor") {
            return None;
        }
        attrs(
            frame,
            &[
                "distT",
                "distB",
                "distL",
                "distR",
                "simplePos",
                "relativeHeight",
                "behindDoc",
                "locked",
                "layoutInCell",
                "allowOverlap",
                "wp14:anchorId",
                "wp14:editId",
            ],
        )?;
        if flag(frame, "simplePos", false)? || flag(frame, "locked", false)? {
            return None;
        }
        let mut float = Float {
            dist: wrap_distance(frame, "distL")?.max(wrap_distance(frame, "distR")?),
            dist_top: wrap_distance(frame, "distT")?,
            dist_bottom: wrap_distance(frame, "distB")?,
            outside_cell: !flag(frame, "layoutInCell", true)?,
            avoid_overlap: !flag(frame, "allowOverlap", true)?,
            z: frame.attr_u32("relativeHeight").map(|n| n.saturating_add(1)).unwrap_or_default(),
            ..Float::default()
        };
        let behind = flag(frame, "behindDoc", false)?;
        let mut wh = None;
        let mut data = None;
        for e in frame.elements() {
            match e.name.as_str() {
                "wp:extent" if wh.is_none() => wh = Some(size(e)?),
                "wp:simplePos" => {
                    pair(e, ("x", "y"))?;
                }
                "mc:AlternateContent" => {
                    let mut nodes = e.elements();
                    nodes.next().filter(|n| n.name == "mc:Choice")?;
                    let fallback = nodes.next().filter(|n| n.name == "mc:Fallback")?;
                    if nodes.next().is_some() || fallback.elements().nth(1).is_some() {
                        return None;
                    }
                    let position = fallback.elements().next()?;
                    match position.name.as_str() {
                        "wp:positionH" => (float.h_rel, float.x, float.h_align) = axis(position)?,
                        "wp:positionV" => (float.v_rel, float.y, float.v_align) = axis(position)?,
                        _ => return None,
                    }
                }
                "wp:positionH" => (float.h_rel, float.x, float.h_align) = axis(e)?,
                "wp:positionV" => (float.v_rel, float.y, float.v_align) = axis(e)?,
                "wp:effectExtent" => {
                    formatting::leaf(e, &["l", "t", "r", "b"])?;
                    for (slot, side) in float.effect.iter_mut().zip(["l", "t", "r", "b"]) {
                        *slot = measure(e, side)?.max(0.);
                    }
                }
                // Preserve explicit zero percentages. They select the absolute extent.
                "wp14:sizeRelH" | "wp14:sizeRelV" => {
                    attrs(e, &["relativeFrom"])?;
                    let percent = only_child(e, if e.name == "wp14:sizeRelH" { "wp14:pctWidth" } else { "wp14:pctHeight" })?;
                    use document::para::{RelSize, SizeFrom};
                    let horizontal = e.name == "wp14:sizeRelH";
                    let from = match e.attr("relativeFrom")? {
                        "page" => SizeFrom::Page,
                        "margin" => SizeFrom::Margin,
                        "insideMargin" => SizeFrom::InsideMargin,
                        "outsideMargin" => SizeFrom::OutsideMargin,
                        "leftMargin" if horizontal => SizeFrom::LeftMargin,
                        "rightMargin" if horizontal => SizeFrom::RightMargin,
                        "topMargin" if !horizontal => SizeFrom::TopMargin,
                        "bottomMargin" if !horizontal => SizeFrom::BottomMargin,
                        _ => return None,
                    };
                    let target = if horizontal { &mut float.rel_w } else { &mut float.rel_h };
                    if frame.name != "wp:anchor" || target.is_some() || !percent.attrs.is_empty() || percent.elements().next().is_some() {
                        return None;
                    }
                    *target = Some(RelSize::new(from, percent.text().trim().parse().ok()?));
                }
                "wp:wrapNone" => {
                    formatting::leaf(e, &[])?;
                    float.wrap = if behind { Wrap::BehindText } else { Wrap::InFrontOfText };
                }
                "wp:wrapSquare" | "wp:wrapTopAndBottom" | "wp:wrapTight" | "wp:wrapThrough" => wrap(e, &mut float)?,
                "wp:docPr" => description(e, &mut float)?,
                "wp:cNvGraphicFramePr" => {
                    attrs(e, &[])?;
                    for lock in e.elements() {
                        if lock.name != "a:graphicFrameLocks" {
                            return None;
                        }
                        formatting::leaf(lock, &["noChangeAspect"])?;
                    }
                }
                "a:graphic" if data.is_none() && e.attrs.is_empty() => data = Some(only_child(e, "a:graphicData")?),
                _ => return None,
            }
        }
        if frame.name == "wp:anchor" && float.wrap == Wrap::Inline {
            // Word recovers an anchor whose optional placement records
            // were omitted as a floating drawing with standard wrapping.
            float.wrap = if behind { Wrap::BehindText } else { Wrap::Square };
        }
        let data = data?;
        if matches!(
            data.attr("uri"),
            Some(chart::NS | chart::STRICT_NS | crate::linked_chart::EXT | "http://schemas.openxmlformats.org/drawingml/2006/diagram")
        ) {
            return self.linked(data, wh?, float).map(Some);
        }
        let payload = data.elements().next()?;
        if data.attrs.is_empty() && payload.name == "pic:pic" && data.elements().nth(1).is_none() {
            return self.picture(payload, wh.or(Some((72., 72.))), float).map(|v| v.map(|(_, o)| o));
        }
        if data.attr("uri") == Some(crate::ink::NAMESPACE) && data.attrs.iter().any(|(_, v)| v.len() > 1 << 20) {
            return Some(None);
        }
        if data.attrs.len() != 1
            || data.elements().nth(1).is_some()
            || !matches!(
                (data.attr("uri")?, payload.name.as_str()),
                (crate::ink::NAMESPACE, "w14:contentPart")
                    | (WPS, "wps:wsp" | "wp:wsp")
                    | (WPG, "wpg:wgp" | "wp:wgp")
                    | (WPC, "wpc:wpc" | "wp:wpc")
                    | (STRICT, "wp:wsp" | "wp:wgp" | "wp:wpc")
                    | (PIC_NS | "http://purl.oclc.org/ooxml/drawingml/picture", "pic:pic")
            )
        {
            return None;
        }
        let (w, h) = wh?;
        Some(self.payload(payload, Some((w, h)), float, 0)?.map(|(_, mut obj)| {
            if let Some(f) = obj.float_mut().filter(|f| f.rot != 0.) {
                f.bare_turn = f.wrap == Wrap::Inline && f.effect == [0.; 4];
                if !f.bare_turn {
                    let (x, y) = f.effect_spin_pad(w, h);
                    for (edge, pad) in f.effect.iter_mut().zip([x, y, x, y]) {
                        *edge = (*edge - pad).max(0.);
                    }
                }
            }
            obj
        }))
    }

    fn payload(&mut self, el: &El, wh: Option<Pair>, float: Float, depth: usize) -> Option<Option<Positioned>> {
        if depth >= 16 {
            return None;
        }
        self.tick()?;
        match el.name.as_str() {
            "w14:contentPart" => self.ink_payload(el, wh, float, depth, None),
            "mc:AlternateContent" if depth > 0 => self.ink_group(el, depth),
            "wps:wsp" | "wp:wsp" => self.shape(el, wh, float),
            "wpg:wgp" | "wp:wgp" | "wpg:grpSp" | "wp:grpSp" | "wpc:wpc" | "wp:wpc" => self.group(el, wh, float, depth).map(Some),
            "pic:pic" => self.picture(el, wh, float),
            _ => None,
        }
    }

    fn shape(&mut self, el: &El, frame: Option<Pair>, mut float: Float) -> Option<Option<Positioned>> {
        attrs(el, &[])?;
        let mut box_kind = false;
        let mut body = TextBody::default();
        let mut extra = ShapeExtra::default();
        let mut properties = None;
        let mut theme_style = None;
        let mut content = None;
        let mut sequence = None;
        for e in el.elements() {
            match e.name.as_str() {
                "wps:cNvPr" | "wp:cNvPr" => {
                    if frame.is_none() {
                        description(e, &mut float)?;
                    }
                    extra.id = e.attr_u32("id").unwrap_or_default();
                    self.cache.prune_shape_ids |= extra.id != 0;
                }
                "wps:cNvSpPr" | "wp:cNvSpPr" => {
                    attrs(e, &["txBox"])?;
                    let mut properties = e.elements();
                    if let Some(locks) = properties.next() {
                        if locks.name != "a:spLocks" || properties.next().is_some() {
                            return None;
                        }
                        formatting::leaf(locks, &["noChangeArrowheads"])?;
                        extra.lock_arrowheads = flag(locks, "noChangeArrowheads", false)?;
                    }
                    box_kind = flag(e, "txBox", false)?;
                }
                "wps:cNvCnPr" | "wp:cNvCnPr" => {
                    attrs(e, &[])?;
                    for child in e.elements() {
                        if child.name == "a:cxnSpLocks" {
                            formatting::leaf(child, &[])?;
                            continue;
                        }
                        formatting::leaf(child, &["id", "idx"])?;
                        let end = ConnEnd::new(
                            child.attr_u32("id")?,
                            child.attr("idx")?.parse::<u64>().ok()?.min(u64::from(document::connector::MAX_SITE)) as u32,
                        );
                        match child.name.as_str() {
                            "a:stCxn" => extra.start = Some(end),
                            "a:endCxn" => extra.end = Some(end),
                            _ => return None,
                        }
                    }
                }
                "wps:spPr" | "wp:spPr" if properties.is_none() => properties = Some(e),
                "wps:style" | "wp:style" if theme_style.is_none() => theme_style = Some(e),
                "wps:bodyPr" | "wp:bodyPr" => body = body_props(e, &mut extra)?,
                "wps:txbx" | "wp:txbx" if content.is_none() && sequence.is_none() => {
                    attrs(e, &["id"])?;
                    let value = e.elements().next()?;
                    if !matches!(value.name.as_str(), "w:txbxContent" | "wne:txbxContent" | "wp:txbxContent") || e.elements().nth(1).is_some() {
                        return None;
                    }
                    content = Some(value);
                    sequence = e.attr_u32("id").map(|id| (id, 0));
                }
                "wps:linkedTxbx" | "wp:linkedTxbx" if content.is_none() && sequence.is_none() => {
                    formatting::leaf(e, &["id", "seq"])?;
                    let Some(seq) = e.attr_u32("seq").filter(|n| (1..=255).contains(n)) else { return Some(None) };
                    sequence = Some((e.attr_u32("id")?, seq));
                }
                _ => return None,
            }
        }
        let properties = properties?;
        let palette = &self.doc.settings.theme_colors;
        let mut style = Shape::read(properties, &mut extra, palette, self.cache.inherited_shape_fill.as_ref())?;
        if let Some(refs) = theme_style {
            colors::apply(refs, palette, self.cache.drawing_theme.as_ref(), properties, &mut style, &mut body, &mut extra)?;
        }
        let wh = frame.or(style.tr.size)?;
        style.tr.apply(&mut float);
        if let Some(image) = style.image {
            if content.is_some() || sequence.is_some() || style.kind != ShapeKind::Rectangle || style.fill.is_some() || style.stroke.is_some() {
                return None;
            }
            return Some(self.picture_object(image, wh, float)?.map(|object| (style.tr.at, object)));
        }
        if style.kind == ShapeKind::Rectangle && (box_kind || content.is_some() || sequence.is_some()) {
            style.kind = ShapeKind::TextBox;
        }
        let story = if content.is_some() || sequence.is_some() { Some(self.story(content, body)?) } else { None };
        if story.is_none() && !body.is_default() {
            extra.empty_text = Some(Box::new(body));
        }
        if let (Some(key), Some(id)) = (sequence, story) {
            self.cache.drawing_chains.entry(key).or_insert(id);
        }
        let (w, h) = wh;
        let freeform = if let Some(path) = style.path {
            let mut form = geometry::read(path, wh)?;
            if let Some(extensions) = properties.child("a:extLst") {
                let entry = only_child(extensions, "a:ext")?;
                if entry.attr("uri") != Some("urn:skaf:docs:freeform") {
                    return None;
                }
                let metadata = only_child(entry, "sdf:positionedStroke")?;
                formatting::leaf(metadata, &["tool", "order", "opacity", "generatedPaint", "generatedCap"])?;
                form.alpha = fixed(metadata.attr("opacity").unwrap_or("100000"), 100000)? / 100000.;
                form.order = metadata.attr_u32("order");
                form.ink = metadata.attr("tool").and_then(document::freeform::InkTool::parse);
                if flag(metadata, "generatedPaint", false)? {
                    extra.outline_fill = None;
                }
                if flag(metadata, "generatedCap", false)? {
                    extra.cap = Default::default();
                }
            }
            Some(Arc::new(form))
        } else {
            None
        };
        Some(Some((
            style.tr.at,
            InlineObject::Shape {
                kind: style.kind,
                w,
                h,
                fill: style.fill,
                stroke: style.stroke,
                stroke_width: style.stroke_width,
                float,
                story,
                freeform,
                effects: style.effects,
                extra,
            },
        )))
    }

    fn picture(&mut self, el: &El, frame: Option<Pair>, mut float: Float) -> Option<Option<Positioned>> {
        attrs(el, &[])?;
        let mut tr = Transform::default();
        let mut image = None;
        let mut soft_edge = None;
        for e in el.elements() {
            match e.name.as_str() {
                "pic:nvPicPr" => {
                    attrs(e, &[])?;
                    for item in e.elements() {
                        match item.name.as_str() {
                            "pic:cNvPr" => {
                                if frame.is_none() {
                                    description(item, &mut float)?;
                                }
                            }
                            "pic:cNvPicPr" => {
                                attrs(item, &["preferRelativeResize"])?;
                                // Word's resize preference does not affect the saved frame.
                                flag(item, "preferRelativeResize", true)?;
                                for lock in item.elements() {
                                    if lock.name != "a:picLocks" {
                                        return None;
                                    }
                                    formatting::leaf(lock, &["noChangeAspect", "noChangeArrowheads"])?;
                                }
                            }
                            _ => return None,
                        }
                    }
                }
                "pic:spPr" => {
                    attrs(e, &["bwMode"])?;
                    if e.attr("bwMode").is_some_and(|mode| mode != "auto") {
                        return None;
                    }
                    for prop in e.elements() {
                        match prop.name.as_str() {
                            "a:xfrm" => tr = Transform::read(prop)?,
                            "a:prstGeom"
                                if ShapeKind::from_drawingml_preset(prop.attr("prst")?) == Some(ShapeKind::Rectangle) && prop.attrs.len() == 1 =>
                            {
                                if let Some(value) = prop.elements().next() {
                                    if value.name != "a:avLst" || prop.elements().nth(1).is_some() {
                                        return None;
                                    }
                                    formatting::leaf(value, &[])?;
                                }
                            }
                            "a:effectLst" if soft_edge.is_none() => {
                                attrs(prop, &[])?;
                                let edge = only_child(prop, "a:softEdge")?;
                                formatting::leaf(edge, &["rad"])?;
                                soft_edge = Some(edge.attr("rad")?.parse::<i64>().ok().filter(|radius| *radius >= 0)?);
                            }
                            "a:noFill" => formatting::leaf(prop, &[])?,
                            "a:ln" if prop.attrs.is_empty() && prop.children.is_empty() => {}
                            "a:ln" if prop.child("a:noFill").is_some() => {
                                attrs(prop, &["w"])?;
                                for child in prop.elements() {
                                    match child.name.as_str() {
                                        "a:noFill" | "a:headEnd" | "a:tailEnd" => formatting::leaf(child, &[])?,
                                        "a:miter" => formatting::leaf(child, &["lim"])?,
                                        _ => return None,
                                    }
                                }
                            }
                            _ => return None,
                        }
                    }
                }
                "mc:AlternateContent" if image.is_none() => {
                    let fallback = e.child("mc:Fallback")?;
                    let fill = fallback.child("pic:blipFill")?;
                    if fallback.elements().count() != 1 || e.children("mc:Fallback").count() != 1 {
                        return None;
                    }
                    image = Some(ImageSource::read(fill)?);
                }
                "pic:blipFill" if image.is_none() => image = Some(ImageSource::read(e)?),
                _ => return None,
            }
        }
        tr.apply(&mut float);
        let mut source = image?;
        if let Some(radius) = soft_edge {
            source.fx = source.fx.with_soft_edge_emu(radius);
        }
        Some(self.picture_object(source, frame.or(tr.size)?, float)?.map(|image| (tr.at, image)))
    }

    fn picture_object(&mut self, source: ImageSource<'_>, (w, h): Pair, mut float: Float) -> Option<Option<InlineObject>> {
        let Some(path) = self.cache.image_target(self.pkg, self.rels, self.doc, source.id, source.linked) else {
            return Some(None);
        };
        let media = self.cache.load_image(self.pkg, path, self.doc)?;
        float.qr_text = source.qr_text.map(Arc::new);
        let alt = std::mem::take(&mut float.alt.text);
        Some(Some(InlineObject::Image { media, w, h, alt, float, crop: source.crop, fx: source.fx, ole: None }))
    }

    fn group(&mut self, el: &El, frame: Option<Pair>, mut float: Float, depth: usize) -> Option<Positioned> {
        attrs(el, &[])?;
        let has_canvas = matches!(el.name.as_str(), "wpc:wpc" | "wp:wpc");
        let mut canvas = CanvasStyle::default();
        let mut children: Vec<GroupChild> = vec![];
        let mut tr = Transform::default();
        let mut group_fill = self.cache.inherited_shape_fill.clone();
        for e in el.elements() {
            match e.name.as_str() {
                "wpg:cNvPr" | "wp:cNvPr" => description(e, &mut float)?,
                "wpg:cNvGrpSpPr" | "wp:cNvGrpSpPr" => formatting::leaf(e, &[])?,
                "wpg:grpSpPr" | "wp:grpSpPr" | "wpc:grpSpPr" if e.attrs.is_empty() => {
                    for prop in e.elements() {
                        match prop.name.as_str() {
                            "a:xfrm" => tr = Transform::read(prop)?,
                            "a:solidFill" | "a:gradFill" | "a:noFill" => {
                                group_fill = colors::paint(prop, &self.doc.settings.theme_colors, None)?;
                            }
                            _ => return None,
                        }
                    }
                }
                "wpc:extLst" if has_canvas => {
                    attrs(e, &[])?;
                    let ext = only_child(e, "a:ext")?;
                    attrs(ext, &["uri"])?;
                    if ext.attr("uri") != Some(document::interop::CANVAS_TRANSFORM) {
                        return None;
                    }
                    let spin = Transform::read(only_child(ext, "a:xfrm")?)?;
                    if spin.at != (0., 0.) || spin.size.is_some() || spin.child_size.is_some() || spin.origin != (0., 0.) {
                        return None;
                    }
                    tr.angle = spin.angle;
                    tr.flip_h = spin.flip_h;
                    tr.flip_v = spin.flip_v;
                }
                "wpc:bg" | "wp:bg" | "wpc:whole" | "wp:whole" if has_canvas && e.attrs.is_empty() && e.elements().next().is_none() => {}
                "wpc:bg" | "wp:bg" if has_canvas && e.attrs.is_empty() => {
                    canvas.fill = colors::paint(e.elements().next()?, &self.doc.settings.theme_colors, None)?
                }
                "wpc:whole" | "wp:whole" if has_canvas && e.attrs.is_empty() => {
                    let mut extra = ShapeExtra::default();
                    (canvas.stroke, canvas.stroke_width) = outline(only_child(e, "a:ln")?, &mut extra, &self.doc.settings.theme_colors)?;
                    if extra != ShapeExtra::default() {
                        return None;
                    }
                }
                _ => {
                    let inherited = std::mem::replace(&mut self.cache.inherited_shape_fill, group_fill.clone());
                    let decoded = self.payload(e, None, Float::default(), depth + 1);
                    self.cache.inherited_shape_fill = inherited;
                    let Some(((x, y), obj)) = decoded? else {
                        continue;
                    };
                    let linked = e.elements().any(|p| p.child("a:hlinkClick").is_some()) && !obj.text_boxes().is_empty();
                    match obj {
                        InlineObject::Group { w, h, ch_w, ch_h, float, children: members, canvas: None } if float == Float::default() && !linked => {
                            if ch_w <= 0. || ch_h <= 0. || children.len() + members.len() > MAX_GROUP_CHILDREN {
                                return None;
                            }
                            let (sx, sy) = (w / ch_w, h / ch_h);
                            for GroupChild { x: px, y: py, mut obj, link } in members {
                                super::vml::scale(&mut obj, sx, sy)?;
                                children.push(GroupChild { x: x + sx * px, y: y + sy * py, obj, link });
                            }
                        }
                        obj => {
                            if children.len() >= MAX_GROUP_CHILDREN {
                                return None;
                            }
                            children.push(GroupChild { x, y, obj, link: None });
                        }
                    }
                }
            }
        }
        let (w, h) = frame.or(tr.size)?;
        let (ch_w, ch_h) = tr.child_size.unwrap_or((w, h));
        if ch_w <= 0. || ch_h <= 0. {
            return None;
        }
        for child in &mut children {
            child.x -= tr.origin.0;
            child.y -= tr.origin.1;
        }
        tr.apply(&mut float);
        Some((tr.at, InlineObject::Group { w, h, ch_w, ch_h, float, children, canvas: has_canvas.then_some(canvas) }))
    }
}

fn picture_adjustment(value: Option<&str>, min: i32, max: i32, default: i32) -> i32 {
    let Some(value) = value.map(str::trim) else { return default };
    if let Ok(number) = value.parse::<i64>() {
        return number.clamp(min.into(), max.into()) as i32;
    }
    let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return default;
    }
    if value.starts_with('-') { min } else { max }
}

struct ImageSource<'a> {
    fx: document::picfx::PicFx,
    id: &'a str,
    crop: [f32; 4],
    linked: bool,
    qr_text: Option<String>,
}

fn qr_text(ext: &El) -> Option<String> {
    let source = only_child(ext, "sqr:text")?;
    formatting::leaf(source, &[])?;
    let max_bytes = document::para::MAX_QR_TEXT_BYTES;
    let encoded = source.text();
    let encoded = encoded.trim();
    if encoded.len() > max_bytes.div_ceil(3) * 4 {
        return None;
    }
    let text = String::from_utf8(STANDARD.decode(encoded).ok()?).ok()?;
    (text.len() <= max_bytes && !text.trim().is_empty()).then_some(text)
}

impl<'a> ImageSource<'a> {
    fn read(el: &'a El) -> Option<Self> {
        attrs(el, &[])?;
        let mut fx = document::picfx::PicFx::default();
        let mut blip = None;
        let mut crop = [0.; 4];
        let mut qr_text_value = None;
        for e in el.elements() {
            match e.name.as_str() {
                "a:blip" if blip.is_none() => {
                    attrs(e, &["r:embed", "r:link", "cstate"])?;
                    let mut tone = false;
                    let mut alpha = false;
                    let mut extensions = false;
                    for effect in e.elements() {
                        match effect.name.as_str() {
                            // Width and height are explicit in the frame. The
                            // image DPI preference only controls initial sizing.
                            "a:extLst" if effect.attrs.is_empty() && !extensions => {
                                extensions = true;
                                for ext in effect.elements() {
                                    if ext.name != "a:ext" {
                                        return None;
                                    }
                                    attrs(ext, &["uri"])?;
                                    match ext.attr("uri")? {
                                        crate::QR_PICTURE_EXT => qr_text_value = qr_text(ext),
                                        "{28A0092B-C50C-407E-A947-70E740481C1C}" => {
                                            let dpi = only_child(ext, "a14:useLocalDpi")?;
                                            formatting::leaf(dpi, &["val"])?;
                                            crate::input::toggle(Some(dpi.attr("val")?))?;
                                        }
                                        _ => return None,
                                    }
                                }
                            }
                            "a:lum" if !tone => {
                                formatting::leaf(effect, &["bright", "contrast"])?;
                                tone = true;
                                let amount = |key| picture_adjustment(effect.attr(key), -100000, 100000, 0);
                                fx.bright = amount("bright");
                                fx.contrast = amount("contrast");
                            }
                            "a:alphaModFix" if !alpha => {
                                formatting::leaf(effect, &["amt"])?;
                                alpha = true;
                                // An opacity greater than 100% behaves as fully opaque.
                                fx.transparency = 100000 - picture_adjustment(effect.attr("amt"), 0, 100000, 100000);
                            }
                            _ => return None,
                        }
                    }
                    blip = if let Some(id) = e.attr("r:embed") { Some((id, false)) } else { e.attr("r:link").map(|id| (id, true)) };
                }
                "a:srcRect" => {
                    formatting::leaf(e, &["l", "t", "r", "b"])?;
                    for (slot, key) in crop.iter_mut().zip(["l", "t", "r", "b"]) {
                        *slot = fixed(e.attr(key).unwrap_or("0"), 100000)? / 100000.;
                    }
                }
                "a:stretch" if e.attrs.is_empty() => formatting::leaf(only_child(e, "a:fillRect")?, &[])?,
                _ => return None,
            }
        }
        let (id, linked) = blip?;
        Some(Self { id, crop, linked, fx, qr_text: qr_text_value.filter(|_| !linked) })
    }
}

struct Shape<'a> {
    kind: ShapeKind,
    path: Option<&'a El>,
    tr: Transform,
    fill: Option<Fill>,
    stroke: Option<Rgb>,
    stroke_width: f32,
    image: Option<ImageSource<'a>>,
    effects: ShapeEffects,
}
impl<'a> Shape<'a> {
    fn read(el: &'a El, extra: &mut ShapeExtra, palette: &[Rgb], inherited: Option<&Fill>) -> Option<Self> {
        attrs(el, &["bwMode"])?;
        if el.attr("bwMode").is_some_and(|m| m != "auto") {
            return None;
        }
        let mut style = Self {
            kind: ShapeKind::Rectangle,
            path: None,
            tr: Transform::default(),
            fill: None,
            stroke: None,
            stroke_width: 0.75,
            image: None,
            effects: ShapeEffects::default(),
        };
        for e in el.elements() {
            match e.name.as_str() {
                "a:xfrm" => style.tr = Transform::read(e)?,
                "a:prstGeom" => {
                    attrs(e, &["prst"])?;
                    style.kind = ShapeKind::from_drawingml_preset(e.attr("prst")?)?;
                    if let Some(list) = e.elements().next() {
                        if list.name != "a:avLst" || e.elements().nth(1).is_some() {
                            return None;
                        }
                        attrs(list, &[])?;
                        for (index, gd) in list.elements().enumerate() {
                            if index >= 64 || gd.name != "a:gd" {
                                return None;
                            }
                            formatting::leaf(gd, &["name", "fmla"])?;
                            if matches!((e.attr("prst"), gd.attr("name")), (Some("roundRect"), Some("adj")) | (Some("frame"), Some("adj1")))
                                && let Some(value) = gd.attr("fmla").and_then(|s| s.strip_prefix("val ")).and_then(|v| v.parse::<i64>().ok())
                            {
                                extra.corner = Some(value.clamp(0, 50000) as u32);
                            }
                        }
                    }
                }
                "a:extLst" if el.child("a:custGeom").is_some() => {}
                "a:custGeom" => {
                    style.kind = ShapeKind::Freeform;
                    style.path = Some(e);
                }
                "a:grpFill" => {
                    formatting::leaf(e, &[])?;
                    style.fill = inherited.cloned();
                }
                "a:noFill" | "a:solidFill" | "a:gradFill" => style.fill = colors::paint(e, palette, None)?,
                "a:ln" => (style.stroke, style.stroke_width) = outline(e, extra, palette)?,
                "a:effectLst" => style.effects = effects(e, palette, None)?,
                "a:blipFill" => style.image = Some(ImageSource::read(e)?),
                _ => return None,
            }
        }
        Some(style)
    }
}

fn body_props(el: &El, extra: &mut ShapeExtra) -> Option<TextBody> {
    attrs(
        el,
        &[
            "vert",
            "anchor",
            "lIns",
            "tIns",
            "rIns",
            "bIns",
            "rot",
            "wrap",
            "rtlCol",
            "vertOverflow",
            "horzOverflow",
            "spcFirstLastPara",
            "numCol",
            "spcCol",
            "fromWordArt",
            "anchorCtr",
            "forceAA",
            "compatLnSpc",
            "upright",
        ],
    )?;

    if el.attr("numCol").is_some_and(|v| v != "1") || el.attr("spcCol").is_some_and(|v| v != "0") {
        return None;
    }
    for name in ["spcFirstLastPara", "fromWordArt", "anchorCtr", "forceAA"] {
        if flag(el, name, false)? {
            return None;
        }
    }
    flag(el, "compatLnSpc", false)?;

    if el.attr("rot").is_some_and(|rot| rot != "0") || el.attr("wrap").is_some_and(|wrap| wrap != "square") || flag(el, "rtlCol", false)? {
        return None;
    }
    let clip = |key| match el.attr(key) {
        None | Some("overflow") => Some(false),
        Some("clip") => Some(true),
        _ => None,
    };
    let mut out = TextBody {
        vert: TextVert::from_ooxml(el.attr("vert").unwrap_or_default()),
        anchor: valign_from_anchor(el.attr("anchor").unwrap_or_default()),
        upright: flag(el, "upright", false)?,
        clip_horizontal: clip("horzOverflow")?,
        clip_vertical: clip("vertOverflow")?,
        ..Default::default()
    };
    for e in el.elements() {
        if e.name == "a:scene3d" || e.name == "a:sp3d" {
            if out.relief.is_none() {
                out.relief = Some(crate::relief::read(el)?);
            }
            continue;
        }
        if e.name == "a:prstTxWarp" && extra.warp.is_none() {
            attrs(e, &["prst"])?;
            let Some(mut warp) = document::wordart::TextWarp::new(e.attr("prst")?) else {
                continue;
            };
            if let Some(list) = e.elements().next() {
                if list.name != "a:avLst" || e.elements().nth(1).is_some() {
                    return None;
                }
                attrs(list, &[])?;
                for gd in list.elements() {
                    if gd.name != "a:gd" || warp.guides.len() >= 32 {
                        return None;
                    }
                    formatting::leaf(gd, &["name", "fmla"])?;
                    warp.set_adj(gd.attr("name")?, gd.attr("fmla")?.strip_prefix("val ")?.parse().ok()?);
                }
            }
            extra.warp = Some(warp);
            continue;
        }
        formatting::leaf(e, &[])?;
        match e.name.as_str() {
            "a:spAutoFit" => out.auto_fit = true,
            "a:noAutofit" => out.auto_fit = false,
            _ => return None,
        }
    }
    for (i, key) in ["lIns", "tIns", "rIns", "bIns"].into_iter().enumerate() {
        if let Some(raw) = el.attr(key) {
            out.inset.get_or_insert(TEXT_BOX_INSET)[i] = raw.parse::<i64>().ok()?.clamp(0, i64::from(MAX_TEXT_BOX_INSET)) as u32;
        }
    }
    Some(out)
}

fn fixed(raw: &str, max: u32) -> Option<f32> {
    if let Some(percent) = raw.strip_suffix('%') {
        let value = percent.parse::<f32>().ok()? * 1000.;
        return (0.0..=max as f32).contains(&value).then_some(value);
    }
    let value = raw.parse::<u32>().ok()?;
    (value <= max).then_some(value as f32)
}
fn outline(el: &El, extra: &mut ShapeExtra, palette: &[Rgb]) -> Option<(Option<Rgb>, f32)> {
    attrs(el, &["w", "cap", "cmpd", "algn"])?;
    if el.attr("algn").is_some_and(|align| align != "ctr") {
        return None;
    }
    extra.compound = document::connector::LineCompound::from_ooxml(el.attr("cmpd").unwrap_or("sng"))?;
    let width = el.attr("w").map_or(Some(0.75), emu)?;
    if let Some(cap) = el.attr("cap") {
        extra.cap = document::connector::LineCap::from_ooxml(cap);
    }
    let mut stroke = None;
    for e in el.elements() {
        match e.name.as_str() {
            "a:noFill" | "a:solidFill" | "a:gradFill" => {
                let fill = colors::paint(e, palette, None)?;
                stroke = fill.as_ref().map(Fill::main_color);
                if fill.as_ref().is_some_and(|f| !matches!(f,Fill::Flat(document::wordart::ColorOpacity {transparency,..}) if *transparency==0.)) {
                    extra.outline_fill = fill;
                }
            }
            "a:custDash" => {
                attrs(e, &[])?;
                let mut entries = Vec::new();
                for node in e.elements() {
                    if node.name != "a:ds" || entries.len() == document::line_dash::MAX_DASH_STOPS {
                        return None;
                    }
                    formatting::leaf(node, &["d", "sp"])?;
                    if let (Some(ink), Some(space)) =
                        (node.attr("d").and_then(|v| fixed(v, 10_000_000)), node.attr("sp").and_then(|v| fixed(v, 10_000_000)))
                        && ink > 0.
                        && space > 0.
                    {
                        entries.push((ink as u32, space as u32));
                    }
                }
                if !entries.is_empty() {
                    extra.dash = document::line_dash::LineDash::Custom(entries);
                }
            }
            "a:prstDash" => {
                formatting::leaf(e, &["val"])?;
                extra.dash = document::line_dash::LineDash::from_ooxml(e.attr("val")?);
            }
            "a:miter" => {
                formatting::leaf(e, &["lim"])?;
                extra.miter_limit = Some(e.attr("lim").unwrap_or("800000").parse::<u32>().ok()?);
            }
            "a:headEnd" | "a:tailEnd" => {
                formatting::leaf(e, &["type", "w", "len"])?;
                let shape = e.attr("type").unwrap_or("none");
                if shape == "none" {
                    continue;
                }
                let arrow = ArrowStyle::from_drawingml(shape, e.attr("w"), e.attr("len"))?;
                if e.name == "a:headEnd" {
                    extra.arrow_start = true;
                    extra.start_style = arrow;
                } else {
                    extra.arrow_end = true;
                    extra.end_style = arrow;
                }
            }
            _ => return None,
        }
    }
    Some((stroke, width))
}

fn effects(el: &El, palette: &[Rgb], placeholder: Option<Rgb>) -> Option<ShapeEffects> {
    attrs(el, &[])?;
    let mut out = ShapeEffects::default();
    for e in el.elements() {
        match e.name.as_str() {
            "a:outerShdw" if out.shadow.is_none() => {
                attrs(e, &["blurRad", "dist", "dir", "algn", "rotWithShape"])?;
                let (color, transparency) = colors::first_color(e, palette, placeholder)?;
                let transparency = (transparency * 1000.).round() / 1000.;
                let angle = e.attr("dir").unwrap_or("0").parse::<i32>().ok()? as f32 / 60000.;
                out.shadow = Some(
                    Shadow {
                        color,
                        transparency,
                        angle,
                        blur: measure(e, "blurRad")?,
                        distance: measure(e, "dist")?,
                        rot_with_shape: flag(e, "rotWithShape", false)?,
                    }
                    .sanitized(),
                );
            }
            "a:glow" if out.glow.is_none() => {
                attrs(e, &["rad"])?;
                let (color, transparency) = colors::first_color(e, palette, placeholder)?;
                let transparency = (transparency * 1000.).round() / 1000.;
                out.glow = Some(Glow::new(color, measure(e, "rad")?, transparency).sanitized());
            }
            "a:softEdge" if out.soft_edge.is_none() => {
                formatting::leaf(e, &["rad"])?;
                out.soft_edge = Some(measure(e, "rad")?);
            }
            _ => return None,
        }
    }
    Some(out.sanitized())
}
