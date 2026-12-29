use super::options::DisplayOptions;
use super::paint::{Paint, paint_for};
use super::{BezPath, Document, Draw, FaceRef, Graphic, GraphicItem, GraphicKind, InlineObject, PathSeg, Rect, Rgb, ShapeKind, Spin, TextAlign};
use document::connector::{ArrowKind, ArrowStyle, LineCap};
use font_store::{FontDb, FontFace, word::Resolved};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

/// Display a chart or diagram in the frame assigned by layout.
pub fn graphic_draws(doc: &Document, graphic: &Graphic, rect: Rect, alpha: f32) -> Vec<Draw> {
    let space = GraphicSpace::new(graphic, rect);
    let (fonts, fallback) = diagram_fonts(doc, graphic);
    let mut fonts = fonts.into_iter();
    let mut draws = Vec::with_capacity(graphic.items.len());
    for item in &graphic.items {
        match item {
            GraphicItem::Text { rect, angle, .. } => {
                let Some(font) = fonts.next() else { continue };
                let bounds = space.rect(rect);
                let turned = angle.is_finite() && angle.rem_euclid(360.0) != 0.0;
                let sideways = turned && ((angle / 90.0).round() as i64).rem_euclid(2) == 1;
                let text_box = if sideways {
                    let cx = bounds.x + bounds.w / 2.0;
                    let cy = bounds.y + bounds.h / 2.0;
                    Rect::new(cx - bounds.h / 2.0, cy - bounds.w / 2.0, bounds.h, bounds.w)
                } else {
                    bounds
                };
                if turned {
                    let mut children = Vec::new();
                    text_glyphs(text_box, item, alpha, space.weight, font, fallback.as_ref(), &mut children);
                    if !children.is_empty() {
                        draws.push(Draw::rotated(bounds, Spin::new(*angle, false, false), children));
                    }
                } else {
                    text_glyphs(text_box, item, alpha, space.weight, font, fallback.as_ref(), &mut draws);
                }
            }
            GraphicItem::Path { segs, fill, stroke, stroke_width } => draws.push(Draw::Path {
                segs: page_segs(segs, |x, y| space.point(x, y)),
                fill: fill.map(Paint::solid),
                stroke: *stroke,
                stroke_width: stroke_width * space.weight,
                dash: Vec::new(),
                cap: LineCap::default(),
            }),
            GraphicItem::Shape { rect, kind, fill, stroke, stroke_width, alpha: opacity } => {
                let opacity = if opacity.is_finite() { opacity.clamp(0., 1.) } else { 1. };
                let fill = fill.map(|color| Paint::Solid(color, opacity * alpha));
                draws.push(Draw::plain_shape(space.rect(rect), *kind, fill, *stroke, stroke_width * space.weight));
            }
            GraphicItem::Image { rect, media } => draws.push(space.image(rect, media, alpha)),
        }
    }
    draws
}

struct GraphicSpace {
    frame: Rect,
    sx: f32,
    sy: f32,
    weight: f32,
}

impl GraphicSpace {
    fn new(graphic: &Graphic, frame: Rect) -> Self {
        let scale = |viewport: f32, design: f32| {
            if design.is_finite() && design > 0.0 && viewport.is_finite() { (viewport / design).max(0.0) } else { 1.0 }
        };
        let sx = scale(frame.w, graphic.w);
        let sy = scale(frame.h, graphic.h);
        Self { frame, sx, sy, weight: (sx + sy) / 2.0 }
    }

    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.frame.x + x * self.sx, self.frame.y + y * self.sy)
    }

    fn rect(&self, &[x, y, w, h]: &[f32; 4]) -> Rect {
        let (x, y) = self.point(x, y);
        Rect::new(x, y, w * self.sx, h * self.sy)
    }

    fn image(&self, rect: &[f32; 4], media: &str, alpha: f32) -> Draw {
        Draw::Image {
            rect: self.rect(rect),
            media: media.to_owned(),
            crop: [0.0; 4],
            link: None,
            alpha,
            alt: String::new(),
            fx: Default::default(),
            decorative: false,
        }
    }
}

fn diagram_fonts(doc: &Document, graphic: &Graphic) -> (Vec<Resolved>, Option<Arc<FontFace>>) {
    #[derive(Default)]
    struct Coverage {
        first: Option<FaceRef>,
        missing: std::collections::HashSet<char>,
    }

    impl Coverage {
        fn add(&mut self, primary: &FaceRef, character: char) {
            self.first.get_or_insert_with(|| primary.clone());
            self.missing.insert(character);
        }

        fn resolve(self, db: &FontDb) -> Option<Arc<FontFace>> {
            let first = self.first?;
            // FontDb orders this set during lookup, so insertion order has no effect on ranking.
            let characters: Vec<_> = self.missing.into_iter().collect();
            db.fallback_for_diagram(&characters, first.id(), first.get().is_serif())
        }
    }

    let mut fonts = Vec::new();
    let mut all = Coverage::default();
    let mut eastern = Coverage::default();
    for item in &graphic.items {
        let GraphicItem::Text { text, font, bold, .. } = item else { continue };
        let family = font.as_deref().filter(|name| !name.is_empty()).unwrap_or(&doc.settings.minor_font);
        let resolved = font_store::word::resolve(family, *bold, false);
        for character in text.chars() {
            if character.is_whitespace() || document::math_linear::is_combining(character) || resolved.face.covers(character) {
                continue;
            }
            all.add(&resolved.face, character);
            if crate::para::is_east_asian(character) {
                eastern.add(&resolved.face, character);
            }
        }
        fonts.push(resolved);
    }
    let db = FontDb::global();
    let fallback = all.resolve(db).or_else(|| eastern.resolve(db));
    (fonts, fallback)
}

/// Convert path coordinates and discard invalid operations before they reach a writer.
fn page_segs(segs: &[PathSeg], map: impl Fn(f32, f32) -> (f32, f32)) -> Vec<PathSeg> {
    let point = |x, y| {
        let (x, y) = map(x, y);
        (x.is_finite() && y.is_finite()).then_some((x, y))
    };
    let mut started = false;
    let place = |op| match op {
        PathSeg::Move(x, y) => {
            let at = point(x, y);
            started = at.is_some();
            at.map(|(x, y)| PathSeg::Move(x, y))
        }
        PathSeg::Line(x, y) if started => point(x, y).map(|(x, y)| PathSeg::Line(x, y)),
        PathSeg::Cubic(ax, ay, bx, by, cx, cy) if started => {
            let (ax, ay) = point(ax, ay)?;
            let (bx, by) = point(bx, by)?;
            let (cx, cy) = point(cx, cy)?;
            Some(PathSeg::Cubic(ax, ay, bx, by, cx, cy))
        }
        PathSeg::Close if std::mem::take(&mut started) => Some(PathSeg::Close),
        _ => None,
    };
    segs.iter().copied().filter_map(place).collect()
}

/// How a shape looks: its preset `kind`, fill, outline, effects, freeform paths and connector extras.
#[derive(Clone, Copy)]
pub(super) struct ShapeLook<'a> {
    pub kind: ShapeKind,
    pub fill: Option<&'a document::fill::Fill>,
    pub stroke: Option<Rgb>,
    pub stroke_width: f32,
    pub effects: document::effects::ShapeEffects,
    pub freeform: Option<&'a document::freeform::Freeform>,
    pub extra: &'a document::connector::ShapeExtra,
}

/// Emit preset geometry or the paths of an editable drawing.
pub(super) fn shape_draws(rect: Rect, look: &ShapeLook, opts: &DisplayOptions, out: &mut Vec<Draw>) {
    let ShapeLook { kind, fill, stroke, stroke_width, effects, freeform, extra } = *look;
    if kind.is_open() {
        line_draws(rect, kind, stroke, stroke_width, effects, extra, out);
        return;
    }
    let freeform = freeform.filter(|_| kind == ShapeKind::Freeform);
    if opts.hide_ink && freeform.is_some_and(|path| path.is_ink()) {
        return;
    }

    let fill = fill.and_then(|f| paint_for(f, rect));
    let Some(freeform) = freeform else {
        out.push(Draw::painted_shape(rect, kind, fill, stroke, stroke_width, effects, Some(extra)));
        return;
    };

    let ink = freeform.is_ink();
    let width = if stroke_width.is_finite() { stroke_width.clamp(0.0, 200.0) } else { 0.75 };
    let outline_width = units::connector_width(width);
    if let Some(segs) = freeform.placed_curve([rect.x, rect.y], [rect.w, rect.h]) {
        let open = !segs.iter().any(|seg| matches!(seg, PathSeg::Close));
        let arrows = if open && let Some(color) = stroke { curve_arrowheads(&segs, color, outline_width, extra) } else { Vec::new() };
        out.push(Draw::Path {
            segs,
            fill,
            stroke,
            stroke_width: outline_width,
            dash: extra.dash.pattern_with_cap(outline_width, extra.cap),
            cap: extra.cap,
        });
        out.extend(arrows);
        return;
    }
    for (points, closed) in freeform.placed(rect.x, rect.y, rect.w, rect.h) {
        let line = ink || (!(closed || fill.is_some()) && extra.dash.is_solid() && extra.cap.is_flat());
        let arrow_width = if line { width } else { outline_width };
        let start_arrow = if extra.arrow_start && !closed {
            stroke.and_then(|color| path_start_arrowhead(&points, color, arrow_width, extra.start_style))
        } else {
            None
        };
        let end_arrow =
            if extra.arrow_end && !closed { stroke.and_then(|color| path_arrowhead(&points, color, arrow_width, extra.end_style)) } else { None };

        if line {
            if let Some(color) = stroke {
                out.extend(start_arrow);
                out.extend(end_arrow);
                let mut pts = Vec::with_capacity(points.len() + usize::from(closed));
                pts.extend(points.into_iter().map(|[x, y]| (x, y)));
                if closed && let Some(first) = pts.first().copied() {
                    pts.push(first);
                }
                out.push(Draw::Ink { pts, color, width: width.max(0.25), alpha: freeform.alpha });
            }
        } else {
            let mut segs = Vec::with_capacity(points.len() + usize::from(closed));
            let mut points = points.into_iter();
            if let Some([x, y]) = points.next() {
                segs.push(PathSeg::Move(x, y));
            }
            segs.extend(points.map(|[x, y]| PathSeg::Line(x, y)));
            if closed {
                segs.push(PathSeg::Close);
            }
            out.push(Draw::Path {
                segs,
                fill: if closed { fill.clone() } else { None },
                stroke,
                stroke_width: outline_width,
                dash: extra.dash.pattern_with_cap(outline_width, extra.cap),
                cap: extra.cap,
            });
            out.extend(start_arrow);
            out.extend(end_arrow);
        }
    }
}

/// Use the first nonzero edge to orient a start arrow on a freeform path.
fn path_start_arrowhead(points: &[[f32; 2]], color: Rgb, width: f32, style: ArrowStyle) -> Option<Draw> {
    let (&[x, y], later) = points.split_first()?;
    let &[nx, ny] = later.iter().find(|&&point| point != [x, y])?;
    let (dx, dy) = (x - nx, y - ny);
    let length = dx.hypot(dy);
    (length.is_finite() && length > f32::EPSILON).then(|| arrowhead((x, y), (dx / length, dy / length), style, width, color))
}

/// Use the last nonzero edge to orient an arrow on a freeform path.
fn path_arrowhead(points: &[[f32; 2]], color: Rgb, width: f32, style: ArrowStyle) -> Option<Draw> {
    let (&[x, y], earlier) = points.split_last()?;
    let &[px, py] = earlier.iter().rfind(|&&point| point != [x, y])?;
    let (dx, dy) = (x - px, y - py);
    let length = dx.hypot(dy);
    (length.is_finite() && length > f32::EPSILON).then(|| arrowhead((x, y), (dx / length, dy / length), style, width, color))
}

fn curve_arrowheads(segs: &[PathSeg], color: Rgb, width: f32, extra: &document::connector::ShapeExtra) -> Vec<Draw> {
    let mut arrows = Vec::new();
    let oriented = |tip: (f32, f32), ref_pt: (f32, f32), style: ArrowStyle| {
        let (dx, dy) = (tip.0 - ref_pt.0, tip.1 - ref_pt.1);
        let length = dx.hypot(dy);
        (length.is_finite() && length > f32::EPSILON).then(|| arrowhead(tip, (dx / length, dy / length), style, width, color))
    };
    if extra.arrow_start
        && let Some(&PathSeg::Move(sx, sy)) = segs.first()
    {
        for seg in &segs[1..] {
            let candidate = match *seg {
                PathSeg::Line(x, y) => Some((x, y)),
                PathSeg::Cubic(ax, ay, bx, by, x, y) => [(ax, ay), (bx, by), (x, y)].into_iter().find(|&p| p != (sx, sy)),
                PathSeg::Move(..) | PathSeg::Close => break,
            };
            if let Some(next) = candidate
                && let Some(draw) = oriented((sx, sy), next, extra.start_style)
            {
                arrows.push(draw);
                break;
            }
        }
    }
    if extra.arrow_end {
        let mut cursor = None;
        let mut last = None;
        for seg in segs {
            match *seg {
                PathSeg::Move(x, y) => cursor = Some((x, y)),
                PathSeg::Line(x, y) => {
                    if let Some(prev) = cursor
                        && prev != (x, y)
                    {
                        last = Some(((x, y), prev));
                    }
                    cursor = Some((x, y));
                }
                PathSeg::Cubic(ax, ay, bx, by, x, y) => {
                    let prev = [(bx, by), (ax, ay)].into_iter().chain(cursor).find(|&p| p != (x, y));
                    if let Some(prev) = prev {
                        last = Some(((x, y), prev));
                    }
                    cursor = Some((x, y));
                }
                PathSeg::Close => {}
            }
        }
        if let Some((tip, prev)) = last
            && let Some(draw) = oriented(tip, prev, extra.end_style)
        {
            arrows.push(draw);
        }
    }
    arrows
}

fn arrowhead((x, y): (f32, f32), (dx, dy): (f32, f32), style: ArrowStyle, stroke_width: f32, color: Rgb) -> Draw {
    let (depth, breadth) = style.dims(stroke_width);
    let base = (x - depth * dx, y - depth * dy);
    let half = (-dy * breadth / 2.0, dx * breadth / 2.0);
    match style.kind() {
        ArrowKind::Triangle => Draw::Path {
            segs: vec![
                PathSeg::Move(x, y),
                PathSeg::Line(base.0 + half.0, base.1 + half.1),
                PathSeg::Line(base.0 - half.0, base.1 - half.1),
                PathSeg::Close,
            ],
            fill: Some(Paint::solid(color)),
            stroke: None,
            stroke_width: 0.0,
            dash: Vec::new(),
            cap: LineCap::default(),
        },
        ArrowKind::Stealth => {
            let notch = (x - depth * 0.65 * dx, y - depth * 0.65 * dy);
            Draw::Path {
                segs: vec![
                    PathSeg::Move(x, y),
                    PathSeg::Line(base.0 + half.0, base.1 + half.1),
                    PathSeg::Line(notch.0, notch.1),
                    PathSeg::Line(base.0 - half.0, base.1 - half.1),
                    PathSeg::Close,
                ],
                fill: Some(Paint::solid(color)),
                stroke: None,
                stroke_width: 0.0,
                dash: Vec::new(),
                cap: LineCap::default(),
            }
        }
        ArrowKind::Diamond => {
            let mid = (x - depth * 0.5 * dx, y - depth * 0.5 * dy);
            Draw::Path {
                segs: vec![
                    PathSeg::Move(x, y),
                    PathSeg::Line(mid.0 + half.0, mid.1 + half.1),
                    PathSeg::Line(base.0, base.1),
                    PathSeg::Line(mid.0 - half.0, mid.1 - half.1),
                    PathSeg::Close,
                ],
                fill: Some(Paint::solid(color)),
                stroke: None,
                stroke_width: 0.0,
                dash: Vec::new(),
                cap: LineCap::default(),
            }
        }
        ArrowKind::Oval => {
            const K: f32 = 0.552_284_8;
            let mid = (x - depth * 0.5 * dx, y - depth * 0.5 * dy);
            let rx = (depth * 0.5 * dx, depth * 0.5 * dy);
            let ry = half;
            let p0 = (mid.0 + rx.0, mid.1 + rx.1);
            let p1 = (mid.0 + ry.0, mid.1 + ry.1);
            let p2 = (mid.0 - rx.0, mid.1 - rx.1);
            let p3 = (mid.0 - ry.0, mid.1 - ry.1);
            Draw::Path {
                segs: vec![
                    PathSeg::Move(p0.0, p0.1),
                    PathSeg::Cubic(p0.0 + K * ry.0, p0.1 + K * ry.1, p1.0 + K * rx.0, p1.1 + K * rx.1, p1.0, p1.1),
                    PathSeg::Cubic(p1.0 - K * rx.0, p1.1 - K * rx.1, p2.0 + K * ry.0, p2.1 + K * ry.1, p2.0, p2.1),
                    PathSeg::Cubic(p2.0 - K * ry.0, p2.1 - K * ry.1, p3.0 - K * rx.0, p3.1 - K * rx.1, p3.0, p3.1),
                    PathSeg::Cubic(p3.0 + K * rx.0, p3.1 + K * rx.1, p0.0 - K * ry.0, p0.1 - K * ry.1, p0.0, p0.1),
                    PathSeg::Close,
                ],
                fill: Some(Paint::solid(color)),
                stroke: None,
                stroke_width: 0.0,
                dash: Vec::new(),
                cap: LineCap::default(),
            }
        }
        ArrowKind::Arrow => Draw::Path {
            segs: vec![PathSeg::Move(base.0 + half.0, base.1 + half.1), PathSeg::Line(x, y), PathSeg::Line(base.0 - half.0, base.1 - half.1)],
            fill: None,
            stroke: Some(color),
            stroke_width: units::connector_width(stroke_width),
            dash: Vec::new(),
            cap: LineCap::Round,
        },
    }
}

fn arrow_trim(style: ArrowStyle, stroke_width: f32, draw_width: f32, cap: LineCap) -> f32 {
    let (depth, breadth) = style.dims(stroke_width);
    let cap = match cap {
        LineCap::Flat => 0.0,
        _ => draw_width * 0.5,
    };
    match style.kind() {
        ArrowKind::Triangle => {
            let inside = depth * draw_width / breadth.max(f32::EPSILON);
            (inside + cap).clamp(0.0, depth)
        }
        ArrowKind::Stealth => {
            let inside = depth * draw_width / breadth.max(f32::EPSILON);
            (inside + cap).clamp(0.0, depth * 0.65)
        }
        ArrowKind::Diamond | ArrowKind::Oval => (depth * 0.5).clamp(0.0, depth),
        ArrowKind::Arrow => (draw_width * 0.5 + cap).clamp(0.0, depth),
    }
}

fn line_draws(
    rect: Rect,
    kind: ShapeKind,
    stroke: Option<Rgb>,
    stroke_width: f32,
    effects: document::effects::ShapeEffects,
    extra: &document::connector::ShapeExtra,
    out: &mut Vec<Draw>,
) {
    use document::connector::{connector_segs, end_direction};

    let starts = (rect.x, rect.y);
    let ends = (rect.right(), rect.bottom());
    let tips = [(starts, extra.arrow_start.then_some(extra.start_style)), (ends, extra.arrow_end.then_some(extra.end_style))];
    let draw_width = units::connector_width(stroke_width);
    let trim = tips.map(|(_, style)| {
        let Some(style) = stroke.and(style) else { return 0.0 };
        arrow_trim(style, stroke_width, draw_width, extra.cap)
    });
    let ends = [(end_direction(kind, rect.w, rect.h, false), trim[0]), (end_direction(kind, rect.w, rect.h, true), trim[1])];

    if let Some(mut segs) = connector_segs(kind, rect.w, rect.h) {
        let translate = |x: &mut f32, y: &mut f32| {
            *x += rect.x;
            *y += rect.y;
        };
        for seg in &mut segs {
            match seg {
                PathSeg::Move(x, y) | PathSeg::Line(x, y) => translate(x, y),
                PathSeg::Cubic(ax, ay, bx, by, cx, cy) => {
                    translate(ax, ay);
                    translate(bx, by);
                    translate(cx, cy);
                }
                PathSeg::Close => {}
            }
        }
        shorten_ends(&mut segs, ends);
        let straight = match segs.as_slice() {
            [a @ PathSeg::Move(..), b @ PathSeg::Line(..)] => Some([*a, *b]),
            _ => None,
        };
        if extra.compound.is_single()
            || stroke.is_none()
            || !effects.is_empty()
            || !straight.is_some_and(|line| compound_line(line, stroke, draw_width, extra, out))
        {
            out.push(Draw::Path {
                segs,
                fill: None,
                stroke,
                stroke_width: draw_width,
                dash: extra.dash.pattern_with_cap(draw_width, extra.cap),
                cap: extra.cap,
            });
        }
    } else {
        let (a, b) = (tips[0].0, tips[1].0);
        let mut line = [PathSeg::Move(a.0, a.1), PathSeg::Line(b.0, b.1)];
        shorten_ends(&mut line, ends);
        let bounds =
            if let [PathSeg::Move(x, y), PathSeg::Line(u, v)] = line { Rect::new(x.min(u), y.min(v), (u - x).abs(), (v - y).abs()) } else { rect };
        if extra.compound.is_single() || stroke.is_none() || !effects.is_empty() || !compound_line(line, stroke, draw_width, extra, out) {
            let outline = super::ShapeOutline::new(stroke, stroke_width, Some(extra));
            out.push(outline.into_shape(bounds, kind, None, effects, None));
        }
    }

    if let Some(color) = stroke {
        for ((point, style), (direction, _)) in tips.into_iter().zip(ends) {
            if let Some(style) = style {
                out.push(arrowhead(point, direction, style, stroke_width, color));
            }
        }
    }
}

fn compound_line(line: [PathSeg; 2], stroke: Option<Rgb>, width: f32, extra: &document::connector::ShapeExtra, out: &mut Vec<Draw>) -> bool {
    let [PathSeg::Move(x, y), PathSeg::Line(u, v)] = line else { return false };
    let (dx, dy) = (u - x, v - y);
    let length = dx.hypot(dy);
    if !length.is_finite() || length <= f32::EPSILON {
        return false;
    }
    let (nx, ny) = if dx.abs() >= dy.abs() { (-dy / length, dx / length) } else { (dy / length, -dx / length) };
    let dash = extra.dash.pattern_with_cap(width, extra.cap);
    for &(offset, ratio) in extra.compound.bands() {
        let offset = offset * width;
        let (ox, oy) = (nx * offset, ny * offset);
        out.push(Draw::Path {
            segs: vec![PathSeg::Move(x + ox, y + oy), PathSeg::Line(u + ox, v + oy)],
            fill: None,
            stroke,
            stroke_width: width * ratio,
            dash: dash.clone(),
            cap: extra.cap,
        });
    }
    true
}

/// Adjust only the start and end, leaving the controls of every curve in place.
fn shorten_ends(segs: &mut [PathSeg], [(start_dir, start), (end_dir, end)]: [((f32, f32), f32); 2]) {
    let Some((last, head)) = segs.split_last_mut() else { return };
    let start_room = match head.get(1).or_else(|| (head.len() == 1).then_some(&*last)) {
        Some(PathSeg::Line(x, y) | PathSeg::Cubic(x, y, ..)) => Some((*x, *y)),
        _ => None,
    };
    let end_room = match last {
        PathSeg::Cubic(_, _, x, y, ..) => Some((*x, *y)),
        PathSeg::Line(..) => match head.last() {
            Some(PathSeg::Move(x, y) | PathSeg::Line(x, y) | PathSeg::Cubic(.., x, y)) => Some((*x, *y)),
            _ => None,
        },
        _ => None,
    };
    let normalize = |value: f32| if value.is_finite() { value.max(0.0) } else { 0.0 };
    let (start, end) = (normalize(start), normalize(end));
    let room_share = if matches!((&*head, &*last), ([PathSeg::Move(..)], PathSeg::Line(..))) {
        let total = (start + end).max(f32::EPSILON);
        (start / total, end / total)
    } else {
        (0.5, 0.5)
    };
    let move_tip = |x: &mut f32, y: &mut f32, near: Option<(f32, f32)>, share: f32, distance: f32, (dx, dy): (f32, f32)| {
        let boundary = near.map_or(0.0, |(u, v)| (u - *x).hypot(v - *y) * share);
        let distance = if boundary.is_finite() { boundary.min(distance) } else { 0.0 };
        *x -= distance * dx;
        *y -= distance * dy;
    };
    if let Some(PathSeg::Move(x, y)) = head.first_mut() {
        move_tip(x, y, start_room, room_share.0, start, start_dir);
    }
    if let PathSeg::Line(x, y) | PathSeg::Cubic(.., x, y) = last {
        move_tip(x, y, end_room, room_share.1, end, end_dir);
    }
}

/// Build a renderer path without growing its buffer for each segment.
pub fn seg_path(segs: &[PathSeg]) -> BezPath {
    let mut path = BezPath::with_capacity(segs.len());
    let point = |x, y| (f64::from(x), f64::from(y));
    for &operation in segs {
        match operation {
            PathSeg::Move(x, y) => path.move_to(point(x, y)),
            PathSeg::Line(x, y) => path.line_to(point(x, y)),
            PathSeg::Cubic(ax, ay, bx, by, x, y) => path.curve_to(point(ax, ay), point(bx, by), point(x, y)),
            PathSeg::Close => path.close_path(),
        }
    }
    path
}

/// Emit a label as consecutive font runs sharing a baseline.
fn text_glyphs(frame: Rect, item: &GraphicItem, alpha: f32, k: f32, resolved: Resolved, fallback: Option<&Arc<FontFace>>, out: &mut Vec<Draw>) {
    let GraphicItem::Text { rect, text, size, color, bold, align, .. } = item else { return };
    let scaled = size * k;
    if text.is_empty() || !scaled.is_finite() || rect.iter().any(|n| !n.is_finite()) {
        return;
    }

    let size = scaled.clamp(1.0, 400.0);
    let primary = &resolved.face;
    let units_to_points = |face: &FaceRef| size / face.upem.max(1.0) as f32;
    let (ascent, descent) = font_store::word::line_metrics(primary.get());
    let baseline = frame.y + frame.h / 2.0 + (ascent - descent) as f32 * units_to_points(primary) / 2.0;
    if !baseline.is_finite() {
        return;
    }
    let font_choices = LabelFonts { primary, preferred: fallback, bold: *bold };
    let mut pen = if *align == TextAlign::Left { frame.x } else { 0.0 };
    let mut advance = 0.0;
    let first_draw = out.len();

    // Centered and right-aligned text has a label-local origin until the
    // width is known. Keep only one shaping buffer alive during painting.
    font_choices.for_each_run(text, |face, text| {
        let source = font_store::shape(face.get(), text, &[], std::convert::identity);
        if source.is_empty() {
            return;
        }
        let point = units_to_points(&face);
        if *align != TextAlign::Left {
            advance += point * source.iter().map(|glyph| glyph.x_advance as f32).sum::<f32>();
        }
        let ranges = crate::missing::cluster_ranges(text, &source);
        let positioned = source
            .into_iter()
            .map(|glyph| {
                let x = pen + glyph.offset[0] as f32 * point;
                let y = baseline - glyph.offset[1] as f32 * point;
                pen += glyph.x_advance as f32 * point;
                (glyph.gid, x, y)
            })
            .collect();
        let simulate_bold = if primary.id() == face.id() { resolved.synth_bold } else { *bold && face.weight < 600.0 };
        let style = super::glyphs::StandaloneText { face, size, color: *color, simulation: (simulate_bold, false) };
        out.push(style.draw(positioned, text.to_owned(), ranges, alpha));
    });

    let origin = match *align {
        TextAlign::Left => return,
        TextAlign::Center => frame.x + (frame.w - advance) / 2.0,
        TextAlign::Right => frame.right() - advance,
    };
    if !origin.is_finite() {
        out.truncate(first_draw);
        return;
    }
    for draw in &mut out[first_draw..] {
        if let Draw::Glyphs { glyphs, .. } = draw {
            for (_, x, _) in glyphs {
                *x += origin;
            }
        }
    }
}

struct LabelFonts<'a> {
    primary: &'a FaceRef,
    preferred: Option<&'a Arc<FontFace>>,
    bold: bool,
}

impl LabelFonts<'_> {
    fn joins_previous(character: char) -> bool {
        character.is_whitespace() || document::math_linear::is_combining(character)
    }

    fn styled(&self, face: &Arc<FontFace>, characters: &[char]) -> FaceRef {
        if self.bold {
            let candidate = FontDb::global().face(&face.family, "Bold");
            if candidate.can_style_fallback(face, characters) {
                return FaceRef::of(&candidate);
            }
        }
        FaceRef::of(face)
    }

    /// Visit the parts of a label in logical order. Characters attached to
    /// their predecessor inherit its font choice before shaping.
    fn for_each_run<'text>(&self, text: &'text str, mut emit: impl FnMut(FaceRef, &'text str)) {
        let mut chars = text.char_indices();
        let Some((_, first)) = chars.next() else { return };
        let mut from = 0;
        let mut primary = self.primary.covers(first);
        let mut marks = document::math_linear::is_combining(first);
        let mut paint = |slice: &'text str, covered, has_marks| {
            let mut render = |face, text| {
                if has_marks {
                    self.repair_clusters(face, text, &mut emit);
                } else {
                    emit(face, text);
                }
            };
            if covered {
                render(self.primary.clone(), slice);
            } else {
                self.split_fallback(slice, render);
            }
        };

        for (offset, character) in chars {
            if Self::joins_previous(character) {
                marks |= document::math_linear::is_combining(character);
                continue;
            }
            let covered = self.primary.covers(character);
            if covered != primary {
                paint(&text[from..offset], primary, marks);
                (from, primary, marks) = (offset, covered, false);
            }
        }
        paint(&text[from..], primary, marks);
    }

    /// Prefer the shared diagram font. For a mix of characters without a common font,
    /// only consult the per-character fallback where the diagram font has no glyph.
    fn split_fallback<'text>(&self, text: &'text str, mut emit: impl FnMut(FaceRef, &'text str)) {
        let db = FontDb::global();
        let needed: Vec<_> = text.chars().filter(|&ch| !Self::joins_previous(ch)).collect();
        let mut any_in_preferred = false;
        if let Some(preferred) = self.preferred {
            let covered = needed.iter().filter(|&&character| preferred.covers(character)).count();
            if covered == needed.len() {
                emit(self.styled(preferred, &needed), text);
                return;
            }
            any_in_preferred = covered > 0;
        }
        if !any_in_preferred && let Some(face) = db.fallback_for_run(&needed, self.primary.id(), self.bold, false) {
            emit(FaceRef::of(&face), text);
            return;
        }

        let mut current: Option<(usize, FaceRef)> = None;
        for (at, character) in text.char_indices() {
            if Self::joins_previous(character) {
                current.get_or_insert_with(|| (at, self.primary.clone()));
                continue;
            }
            let face = if let Some(preferred) = self.preferred.filter(|face| face.covers(character)) {
                self.styled(preferred, &[character])
            } else {
                db.fallback_styled(character, self.primary.id(), self.bold, false).map_or_else(|| self.primary.clone(), |face| FaceRef::of(&face))
            };
            if current.as_ref().is_some_and(|(_, active)| active.id() == face.id()) {
                continue;
            }
            if let Some((start, active)) = current.replace((at, face)) {
                emit(active, &text[start..at]);
            }
        }
        if let Some((start, active)) = current {
            emit(active, &text[start..]);
        }
    }

    /// A base and its combining marks stay together when a fallback can shape them.
    fn repair_clusters<'text>(&self, original: FaceRef, text: &'text str, emit: &mut impl FnMut(FaceRef, &'text str)) {
        let mut active = original.clone();
        let mut start = 0;
        for (at, cluster) in text.grapheme_indices(true) {
            let mut characters = cluster.chars();
            let has_base = characters.next().is_some_and(|c| !Self::joins_previous(c));
            let needs_repair = has_base
                && characters.any(|c| document::math_linear::is_combining(c) && !original.covers(c))
                && !crate::para::draws_all(&original, cluster);
            let better = if needs_repair {
                let preferred = self.preferred.map(|face| self.styled(face, &cluster.chars().collect::<Vec<_>>()));
                crate::para::cluster_face(cluster, original.clone(), preferred, self.primary.clone(), self.bold, false)
            } else {
                None
            };
            let next = better.as_ref().unwrap_or(&original);
            if active.id() != next.id() {
                if start < at {
                    emit(active, &text[start..at]);
                }
                (start, active) = (at, next.clone());
            }
        }
        emit(active, &text[start..]);
    }
}

/// Append already-built drawing commands within a frame.
pub(super) fn spun(spin: Spin, rect: Rect, items: Vec<Draw>, out: &mut Vec<Draw>) {
    if spin.is_identity() {
        out.extend(items);
    } else {
        out.push(Draw::rotated(rect, spin, items));
    }
}

/// Add the drawing payload supported by an inline frame or group member.
pub(super) fn object_draws(
    object: &InlineObject,
    rect: Rect,
    outer: Spin,
    alpha: f32,
    opts: &DisplayOptions,
    link: Option<&str>,
    out: &mut Vec<Draw>,
) {
    if let Some((_, _, anchor)) = object.frame() {
        ObjectPainter { alpha, opts }.paint(object, rect, anchor.spin(), outer, link, out);
    }
}

struct ObjectPainter<'a> {
    alpha: f32,
    opts: &'a DisplayOptions,
}

impl ObjectPainter<'_> {
    fn paint(&self, object: &InlineObject, rect: Rect, own: Spin, parent: Spin, link: Option<&str>, out: &mut Vec<Draw>) {
        if matches!(object, InlineObject::Graphic { graphic, .. } if graphic.kind != GraphicKind::Ink) {
            return;
        }
        // Accessibility applies to the figure as a whole, including any
        // transform on its local drawing.
        let figure = crate::shape_figure_alt(object);
        let mut content = Vec::new();
        let destination = if figure.is_some() { &mut content } else { &mut *out };
        Draw::in_frame(rect, own, destination, |canvas| self.contents(object, rect, own.within(parent), link, canvas));
        if let Some(alt) = figure {
            out.push(Draw::Figure { alt: alt.to_owned(), kind: None, draws: content });
        }
    }

    fn contents(&self, object: &InlineObject, rect: Rect, applied: Spin, link: Option<&str>, out: &mut Vec<Draw>) {
        match object {
            InlineObject::Shape { kind, fill, stroke, stroke_width, effects, freeform, extra, .. } => shape_draws(
                rect,
                &ShapeLook {
                    kind: *kind,
                    fill: fill.as_ref(),
                    stroke: *stroke,
                    stroke_width: *stroke_width,
                    effects: effects_in(*effects, applied),
                    freeform: freeform.as_deref(),
                    extra,
                },
                self.opts,
                out,
            ),
            InlineObject::Image { media, crop, alt, fx, float, .. } => out.push(Draw::Image {
                rect,
                media: media.clone(),
                crop: *crop,
                link: link.map(str::to_owned),
                alpha: self.alpha * fx.opacity(),
                alt: alt.clone(),
                fx: *fx,
                decorative: float.alt.decorative,
            }),
            InlineObject::Graphic { graphic, .. } => {
                let space = GraphicSpace::new(graphic, rect);
                for item in &graphic.items {
                    if let GraphicItem::Image { rect, media } = item {
                        out.push(space.image(rect, media, self.alpha));
                    }
                }
            }
            InlineObject::Group { canvas, .. } => self.group(object, rect, canvas.as_ref(), applied, out),
            _ => {}
        }
    }

    fn group(&self, group: &InlineObject, rect: Rect, canvas: Option<&document::para::CanvasStyle>, applied: Spin, out: &mut Vec<Draw>) {
        let mut clipped = Vec::new();
        let destination = if canvas.is_some() { &mut clipped } else { &mut *out };
        for (_, [x, y, w, h], member) in group.members([rect.x, rect.y, rect.w, rect.h]) {
            if let Some((_, _, anchor)) = member.frame()
                && !anchor.hidden
            {
                self.paint(member, Rect::new(x, y, w, h), anchor.spin(), applied, None, destination);
            }
        }
        if let Some(canvas) = canvas {
            out.push(canvas_background(rect, canvas));
            out.push(Draw::Clip { rect, items: clipped });
        }
    }
}

/// Translate a page-fixed shadow back into the shape's local axes.
pub(crate) fn effects_in(effects: document::effects::ShapeEffects, spin: Spin) -> document::effects::ShapeEffects {
    let Some(mut shadow) = effects.shadow else { return effects };
    if shadow.rot_with_shape || spin.is_identity() {
        return effects;
    }
    let direction = shadow.angle.to_radians();
    let (x, y) = spin.unapply(0.0, 0.0, direction.cos(), direction.sin());
    shadow.angle = units::normalize_degrees(y.atan2(x).to_degrees());
    document::effects::ShapeEffects { shadow: Some(shadow), ..effects }
}

/// Map each line axis to its printable interval. When effects consume more
/// than the reservation, keep the origin at the leading effect edge.
#[derive(Clone, Copy)]
struct InkSpan {
    at: f32,
    len: f32,
}

impl InkSpan {
    fn inside(origin: f32, available: f32, before: f32, after: f32) -> Self {
        Self { at: origin + before, len: (available - before - after).max(0.) }
    }

    fn fit_center(self, size: f32) -> Self {
        Self { at: self.at + (self.len - size) * 0.5, len: size }
    }
}

/// Line metrics describe the footprint after rotation. Painting needs the
/// axes before rotation, with the same center as the footprint.
pub(crate) fn inline_rect(obj: Option<&InlineObject>, cx: f32, base: f32, adv: f32, (rise, drop): (f32, f32), line: f32, modern: bool) -> Rect {
    let origin = base - rise.max(0.);
    let Some((width, height, anchor)) = obj.and_then(InlineObject::frame) else {
        return Rect::new(cx, origin, adv, rise + drop);
    };
    let [west, north, east, south] = anchor.effect_extent();
    let horizontal = InkSpan::inside(cx, adv, west, east);
    let vertical = InkSpan::inside(origin, rise + drop, north, south);
    let rule = match obj {
        Some(InlineObject::Shape { extra, .. }) => extra.hr,
        _ => None,
    };
    let (x, y) = match rule {
        Some(style) => {
            let len = style.width(horizontal.len, width);
            (InkSpan { at: style.left(horizontal.at, line, len), len }, vertical)
        }
        None if anchor.rot != 0. => {
            let [w, h] = [width, height].map(|d| units::finite(d).clamp(1., 4000.));
            let footprint = crate::para::drawing_extent(anchor, [w, h], [0.; 4], modern)[0];
            let scale = if footprint > 0. { horizontal.len / footprint } else { 1. };
            (horizontal.fit_center(w * scale), vertical.fit_center(h * scale))
        }
        None => (horizontal, vertical),
    };
    Rect::new(x.at, y.at, x.len, y.len)
}

fn canvas_background(rect: Rect, canvas: &document::para::CanvasStyle) -> Draw {
    let paint = canvas.fill.as_ref().and_then(|fill| paint_for(fill, rect));
    Draw::plain_shape(rect, ShapeKind::Rectangle, paint, canvas.stroke, canvas.stroke_width)
}

#[cfg(test)]
mod fill_alpha_tests;
