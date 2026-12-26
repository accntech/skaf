//! Convert layout colors, outlines and effect layers to PDF drawing commands.
use kurbo::{Affine, PathEl};
use skaf_docs_model::connector::{self, LineCap as ShapeCap};
use skaf_docs_model::effects::{ShapeEffects, bands};

use super::{Fill, FillRule, LineCap, NormalizedF32, Paint, Path, PathBuilder, Rect, Rgb, ShapeKind, Stroke, Surface, Transform, rgb};

pub(crate) fn append_path(builder: &mut PathBuilder, path: &kurbo::BezPath) {
    append_control_points(builder, path, |p| (p.x as f32, p.y as f32));
}

/// Stream transformed control points so each glyph can reuse its cached outline.
pub(crate) fn append_path_with_transform(builder: &mut PathBuilder, path: &kurbo::BezPath, matrix: Affine) {
    append_control_points(builder, path, |p| {
        let p = matrix * p;
        (p.x as f32, p.y as f32)
    });
}

fn append_control_points(builder: &mut PathBuilder, path: &kurbo::BezPath, xy: impl Fn(kurbo::Point) -> (f32, f32)) {
    for &segment in path.elements() {
        match segment {
            PathEl::ClosePath => builder.close(),
            PathEl::MoveTo(p) => {
                let (x, y) = xy(p);
                builder.move_to(x, y);
            }
            PathEl::LineTo(p) => {
                let (x, y) = xy(p);
                builder.line_to(x, y);
            }
            PathEl::QuadTo(p, q) => {
                let (px, py) = xy(p);
                let (qx, qy) = xy(q);
                builder.quad_to(px, py, qx, qy);
            }
            PathEl::CurveTo(p, q, r) => {
                let (px, py) = xy(p);
                let (qx, qy) = xy(q);
                let (rx, ry) = xy(r);
                builder.cubic_to(px, py, qx, qy, rx, ry);
            }
        }
    }
}

pub(crate) fn clamp_side(side: f32) -> f32 {
    const PDF1_MAX_PAGE: f32 = 200.0 * 72.0;
    if side.is_finite() { side.clamp(3.0, PDF1_MAX_PAGE) } else { 612.0 }
}

pub(crate) fn norm(value: f32) -> NormalizedF32 {
    if !value.is_finite() {
        return NormalizedF32::ONE;
    }
    NormalizedF32::new(value.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE)
}

fn color(Rgb(r, g, b): Rgb) -> krilla::paint::Paint {
    rgb::Color::new(r, g, b).into()
}

pub(crate) fn fill(rgb: Rgb, alpha: f32) -> Fill {
    Fill { paint: color(rgb), rule: FillRule::NonZero, opacity: norm(alpha) }
}

fn gradient_stops(stops: &[(f32, Rgb, f32)]) -> Vec<krilla::paint::Stop> {
    stops
        .iter()
        .map(|&(position, Rgb(red, green, blue), coverage)| krilla::paint::Stop {
            offset: norm(position),
            color: rgb::Color::new(red, green, blue).into(),
            opacity: norm(coverage),
        })
        .collect()
}

pub(crate) fn paint_fill(style: &Paint) -> Fill {
    use krilla::paint::{LinearGradient, RadialGradient, SpreadMethod};
    let matrix = Transform::default();
    let spread_method = SpreadMethod::Pad;
    let shading = match style {
        Paint::Solid(rgb, coverage) => return fill(*rgb, *coverage),
        Paint::Radial { c: (x, y), r, stops } => RadialGradient {
            cx: *x,
            cy: *y,
            cr: *r,
            fx: *x,
            fy: *y,
            fr: 0.0,
            transform: matrix,
            spread_method,
            anti_alias: true,
            stops: gradient_stops(stops),
        }
        .into(),
        Paint::Linear { p0: (x1, y1), p1: (x2, y2), stops } => {
            LinearGradient { x1: *x1, y1: *y1, x2: *x2, y2: *y2, transform: matrix, spread_method, anti_alias: true, stops: gradient_stops(stops) }
                .into()
        }
    };
    Fill { paint: shading, rule: FillRule::NonZero, opacity: NormalizedF32::ONE }
}

pub(crate) fn ok(number: f32) -> bool {
    number.abs() < 1.0e6
}

fn drawable(r: &Rect, line: bool) -> bool {
    let valid = [r.x, r.y, r.w, r.h].into_iter().all(ok);
    let minimum = r.w.min(r.h);
    valid && if line { minimum >= 0.0 && r.w.max(r.h) > 0.0 } else { minimum > 0.0 }
}

pub(crate) fn rect_path(bounds: &Rect) -> Option<Path> {
    if !drawable(bounds, false) {
        return None;
    }
    let rectangle = krilla::geom::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h)?;
    let mut result = PathBuilder::new();
    result.push_rect(rectangle);
    result.finish()
}

pub(crate) fn grown(r: &Rect, margin: f32, dx: f32, dy: f32) -> Rect {
    let diameter = 2.0 * margin;
    Rect { x: (r.x - margin) + dx, y: (r.y - margin) + dy, w: r.w + diameter, h: r.h + diameter }
}

pub(crate) fn shape_effects(
    surface: &mut Surface,
    (kind, corner): (ShapeKind, Option<u32>),
    bounds: &Rect,
    effects: &ShapeEffects,
    (filled, stroked, width): (bool, bool, f32),
) {
    let width = skaf_docs_geom::stroke_width(width);
    let mut layer = |tint, displacement: (f32, f32), start, end, alpha| {
        let (dx, dy) = displacement;
        if filled {
            surface.set_stroke(None);
            let edge = if stroked { width * 0.5 } else { 0.0 };
            for (extra, coverage) in bands(start, end, alpha) {
                let frame = grown(bounds, extra + edge, dx, dy);
                if let Some(outline) = shape_path(kind, &frame, corner) {
                    surface.set_fill(Some(fill(tint, coverage)));
                    surface.draw_path(&outline);
                }
            }
        } else if let Some(outline) = shape_path(kind, &grown(bounds, 0.0, dx, dy), corner) {
            let paint = color(tint);
            surface.set_fill(None);
            for (extra, coverage) in bands(start, end, alpha) {
                let diameter = width + extra * 2.0;
                if diameter > 0.05 {
                    surface.set_stroke(Some(Stroke { paint: paint.clone(), opacity: norm(coverage), width: diameter, ..Stroke::default() }));
                    surface.draw_path(&outline);
                }
            }
        }
    };
    if let Some(shadow) = effects.shadow {
        let radius = shadow.blur * 0.5;
        layer(shadow.color, shadow.offset(), -radius, radius, shadow.opacity());
    }
    if let Some(glow) = effects.glow {
        layer(glow.color, (0.0, 0.0), 0.0, glow.falloff.radius, glow.opacity());
    }
    surface.set_fill(None);
    surface.set_stroke(None);
}

type Coordinate = (f32, f32);

fn polygon(path: &mut PathBuilder, vertices: impl IntoIterator<Item = Coordinate>) {
    let mut vertices = vertices.into_iter();
    if let Some((x, y)) = vertices.next() {
        path.move_to(x, y);
        for (x, y) in vertices {
            path.line_to(x, y);
        }
        path.close();
    }
}

fn segment(path: &mut PathBuilder, from: Coordinate, to: Coordinate) {
    path.move_to(from.0, from.1);
    path.line_to(to.0, to.1);
}

fn bezier(path: &mut PathBuilder, [a, b, end]: [Coordinate; 3]) {
    path.cubic_to(a.0, a.1, b.0, b.1, end.0, end.1);
}

const CORNER_CONTROL: f32 = 0.552_284_8;

fn rounded_frame(path: &mut PathBuilder, r: &Rect, radius: f32) {
    let (x, y, right, bottom) = (r.x, r.y, r.right(), r.bottom());
    let d = radius * (1.0 - CORNER_CONTROL);
    path.move_to(x + radius, y);
    let segments = [
        ((right - radius, y), [(right - d, y), (right, y + d), (right, y + radius)]),
        ((right, bottom - radius), [(right, bottom - d), (right - d, bottom), (right - radius, bottom)]),
        ((x + radius, bottom), [(x + d, bottom), (x, bottom - d), (x, bottom - radius)]),
        ((x, y + radius), [(x, y + d), (x + d, y), (x + radius, y)]),
    ];
    for (start, controls) in segments {
        path.line_to(start.0, start.1);
        bezier(path, controls);
    }
    path.close();
}

fn oval(path: &mut PathBuilder, (cx, cy): Coordinate, (rx, ry): Coordinate) {
    let point = |x, y| (cx + rx * x, cy + ry * y);
    let k = CORNER_CONTROL;
    path.move_to(cx + rx, cy);
    // Unit-circle cubic controls transformed into the ellipse.
    for [(u, v), (s, t), (x, y)] in [
        [(1.0, k), (k, 1.0), (0.0, 1.0)],
        [(-k, 1.0), (-1.0, k), (-1.0, 0.0)],
        [(-1.0, -k), (-k, -1.0), (0.0, -1.0)],
        [(k, -1.0), (1.0, -k), (1.0, 0.0)],
    ] {
        bezier(path, [point(u, v), point(s, t), point(x, y)]);
    }
    path.close();
}

pub(crate) fn shape_path(kind: ShapeKind, r: &Rect, corner: Option<u32>) -> Option<Path> {
    use ShapeKind::*;
    if !drawable(r, kind.is_open()) {
        return None;
    }
    let (x, y, w, h) = (r.x, r.y, r.w, r.h);
    let (right, bottom) = (r.right(), r.bottom());
    let (half_w, half_h) = (w / 2.0, h / 2.0);
    let (cx, cy) = (x + half_w, y + half_h);
    let corners = [(x, y), (right, y), (right, bottom), (x, bottom)];
    let mut path = PathBuilder::new();
    match kind {
        Rectangle | TextBox | Freeform => polygon(&mut path, corners),
        Line | StraightConnector | ElbowConnector | CurvedConnector => segment(&mut path, corners[0], corners[2]),
        RoundedRectangle => rounded_frame(&mut path, r, connector::corner_radius(corner, w, h)),
        Ellipse | FlowchartOr => {
            oval(&mut path, (cx, cy), (half_w, half_h));
            if kind == FlowchartOr {
                segment(&mut path, (x, cy), (right, cy));
                segment(&mut path, (cx, y), (cx, bottom));
            }
        }
        RightTriangle => polygon(&mut path, [corners[0], corners[2], corners[3]]),
        Triangle => polygon(&mut path, [(cx, y), corners[2], corners[3]]),
        Diamond => polygon(&mut path, [(cx, y), (right, cy), (cx, bottom), (x, cy)]),
        Arrow | ArrowLeft | ArrowUp | ArrowDown => {
            let vertices = skaf_docs_model::wrap::arrow_outline(kind, w, h);
            polygon(&mut path, vertices.into_iter().map(|(px, py)| (x + px * w, y + py * h)));
        }
        Star => {
            use std::f32::consts::{FRAC_PI_2, PI};
            let vertices = (0..10).map(|index| {
                let angle = PI * index as f32 / 5.0 - FRAC_PI_2;
                let r = if index % 2 == 0 { 1.0 } else { 0.4 };
                (cx + angle.cos() * half_w * r, cy + angle.sin() * half_h * r)
            });
            polygon(&mut path, vertices);
        }
        Heart => {
            let a = y + h * 0.3;
            let b = y + h * 0.6;
            let c = y + h * 0.75;
            let shoulder = w * 0.1;
            path.move_to(cx, a);
            bezier(&mut path, [(cx, y), (x, y), (x, a)]);
            bezier(&mut path, [(x, b), (cx - shoulder, c), (cx, bottom)]);
            bezier(&mut path, [(cx + shoulder, c), (right, b), (right, a)]);
            bezier(&mut path, [(right, y), (cx, y), (cx, a)]);
            path.close();
        }
        Frame => {
            polygon(&mut path, corners);
            let t = connector::frame_width(corner, w, h);
            let (left, top) = (x + t, y + t);
            let (right, bottom) = (right - t, bottom - t);
            if left < right && top < bottom {
                // Wind the inside contour in the opposite direction so it subtracts from the fill.
                polygon(&mut path, [(left, top), (left, bottom), (right, bottom), (right, top)]);
            }
        }
    }
    path.finish()
}

pub(crate) fn pdf_line_cap(cap: ShapeCap) -> LineCap {
    match cap {
        ShapeCap::Round => LineCap::Round,
        ShapeCap::Flat => LineCap::Butt,
        ShapeCap::Square => LineCap::Square,
    }
}
