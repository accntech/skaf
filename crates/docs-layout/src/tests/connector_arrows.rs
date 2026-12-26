use super::*;
use skaf_docs_model::Rgb;
use skaf_docs_model::connector::{ArrowKind, ArrowSize, ArrowStyle, LineCap, ShapeExtra};
use skaf_docs_model::freeform::{FreePath, Freeform};
use skaf_docs_model::graphic::PathSeg;
use skaf_docs_model::para::{Float, ShapeKind};

type Coord = [f32; 2];

fn shape(kind: ShapeKind, (width, height): (f32, f32), stroke_width: f32, settings: ShapeExtra) -> InlineObject {
    InlineObject::Shape {
        kind,
        w: width,
        h: height,
        fill: None,
        stroke: Some(Rgb::BLACK),
        stroke_width,
        float: Float::default(),
        story: None,
        freeform: None,
        effects: Default::default(),
        extra: settings,
    }
}

fn draw(object: InlineObject) -> Vec<display::Draw> {
    let mut doc = Document::from_text("Document");
    doc.insert_object(&Pos::body(0, 0), object, &Default::default()).unwrap();
    let view = lay(&doc);
    flat(display::page_display(&doc, &view.pages[0], &Default::default()))
}

fn triangles(draws: &[display::Draw]) -> Vec<[Coord; 3]> {
    draws
        .iter()
        .filter_map(|piece| {
            let display::Draw::Path { fill: Some(display::Paint::Solid(Rgb::BLACK, _)), segs, .. } = piece else { return None };
            let [PathSeg::Move(x, y), PathSeg::Line(sx, sy), PathSeg::Line(ex, ey), PathSeg::Close] = segs.as_slice() else { return None };
            Some([[*x, *y], [*sx, *sy], [*ex, *ey]])
        })
        .collect()
}

fn end_points(draws: &[display::Draw]) -> Vec<Coord> {
    fn end_of_segment(segment: &PathSeg) -> Option<Coord> {
        match *segment {
            PathSeg::Move(x, y) | PathSeg::Line(x, y) | PathSeg::Cubic(.., x, y) => Some([x, y]),
            PathSeg::Close => None,
        }
    }
    let mut endpoints = Vec::new();
    for draw in draws {
        match draw {
            display::Draw::Shape { kind: ShapeKind::Line, rect, .. } => endpoints.extend([[rect.x, rect.y], [rect.right(), rect.bottom()]]),
            display::Draw::Path { fill: None, stroke: Some(_), segs, .. } => {
                endpoints.extend(segs.first().and_then(end_of_segment));
                endpoints.extend(segs.last().and_then(end_of_segment));
            }
            _ => {}
        }
    }
    endpoints
}

fn midpoint(a: Coord, b: Coord) -> Coord {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

fn distance(a: Coord, b: Coord) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn capped_stroke_is_inside(end: Coord, [tip, first, last]: [Coord; 3], cap: LineCap, width: f32) {
    let base = midpoint(first, last);
    let axis = distance(tip, base);
    assert!(axis > 0.0, "arrow has no shaft direction");
    let [u, v] = [(tip[0] - base[0]) / axis, (tip[1] - base[1]) / axis];
    let radius = 0.5 * width;

    // A triangle is the intersection of three half planes. Check how far
    // each cap reaches along each boundary's outward unit normal.
    for (a, b, opposite) in [(tip, first, last), (first, last, tip), (last, tip, first)] {
        let span = distance(a, b);
        assert!(span > 0.0, "arrow has a zero-length edge");
        let candidate = [(a[1] - b[1]) / span, (b[0] - a[0]) / span];
        let signed = |point: Coord| candidate[0] * (point[0] - a[0]) + candidate[1] * (point[1] - a[1]);
        let orientation = signed(opposite).signum();
        let along = -(candidate[0] * u + candidate[1] * v) * orientation;
        let across = (candidate[1] * u - candidate[0] * v).abs();
        let reach = radius
            * match cap {
                LineCap::Flat => across,
                LineCap::Square => across + along.max(0.0),
                LineCap::Round => {
                    if along > 0.0 {
                        1.0
                    } else {
                        across
                    }
                }
            };
        assert!(orientation * signed(end) + 0.01 >= reach, "{cap:?} cap at {end:?} crosses edge {a:?} to {b:?}");
    }
}

#[test]
fn arrow_tips_follow_the_line_diagonal_and_the_stroke_stops_inside_the_tips() {
    let plan = draw(shape(ShapeKind::Line, (60.0, 40.0), 1.0, ShapeExtra { arrow_start: true, arrow_end: true, ..Default::default() }));
    let heads = triangles(&plan);
    assert_eq!(heads.len(), 2);
    let [near, far] = [heads[0][0], heads[1][0]];
    let projected_tip = [near[0] + 60.0, near[1] + 40.0];
    assert!(distance(far, projected_tip) < 0.01);
    let endpoints = end_points(&plan);
    let [a, b] = endpoints[..] else {
        panic!("{endpoints:?}");
    };
    for (start, end) in [(near, a), (b, far)] {
        let dx = end[0] - start[0];
        let dy = end[1] - start[1];
        assert!(dx > 0.0 && dy > 0.0 && (dx / 60.0 - dy / 40.0).abs() < 0.001);
    }
}

#[test]
fn each_filled_arrowhead_covers_the_stroke_end_and_cap() {
    for kind in [ShapeKind::Line, ShapeKind::StraightConnector, ShapeKind::ElbowConnector, ShapeKind::CurvedConnector] {
        for cap in [LineCap::Flat, LineCap::Square, LineCap::Round] {
            let plan = draw(shape(kind, (120.0, 60.0), 6.0, ShapeExtra { arrow_start: true, arrow_end: true, cap, ..Default::default() }));
            let heads = triangles(&plan);
            let endpoints = end_points(&plan);
            assert_eq!((endpoints.len(), heads.len()), (2, 2), "{kind:?}/{cap:?}");
            for (end, head) in endpoints.into_iter().zip(heads) {
                capped_stroke_is_inside(end, head, cap, 6.0);
            }
        }
    }
}

#[test]
fn a_short_line_with_one_arrow_can_use_room_past_its_midpoint() {
    for (cap, width, height) in [(LineCap::Flat, 6.4, 4.8), (LineCap::Square, 8.0, 6.0), (LineCap::Round, 8.0, 6.0)] {
        for kind in [ShapeKind::Line, ShapeKind::StraightConnector] {
            for arrow in 0..2 {
                let plan =
                    draw(shape(kind, (width, height), 6.0, ShapeExtra { arrow_start: arrow == 0, arrow_end: arrow == 1, cap, ..Default::default() }));
                let heads = triangles(&plan);
                let endpoints = end_points(&plan);
                assert_eq!((endpoints.len(), heads.len()), (2, 1));
                let origin = heads[0][0];
                let sign = if arrow == 0 { 1.0 } else { -1.0 };
                let opposite = [origin[0] + sign * width, origin[1] + sign * height];
                assert!(distance(endpoints[1 - arrow], opposite) < 0.01);
                capped_stroke_is_inside(endpoints[arrow], heads[0], cap, 6.0);
            }
        }
    }
}

#[test]
fn a_freeform_arrow_is_at_the_last_point_of_the_ink_path() {
    crate::test_fonts();
    let mut object = shape(ShapeKind::Freeform, (60.0, 40.0), 1.0, ShapeExtra { arrow_end: true, ..Default::default() });
    let InlineObject::Shape { freeform, .. } = &mut object else { unreachable!() };
    *freeform = Some(Arc::new(Freeform {
        w: 60.0,
        h: 40.0,
        paths: vec![FreePath { pts: vec![[0.0, 40.0], [60.0, 0.0]], closed: false }],
        ..Default::default()
    }));
    let plan = draw(object);
    let endpoint = plan
        .iter()
        .find_map(|piece| match piece {
            display::Draw::Ink { pts, color: Rgb::BLACK, .. } => pts.last().copied(),
            _ => None,
        })
        .unwrap();
    assert_eq!(triangles(&plan)[0][0], [endpoint.0, endpoint.1]);
}

#[test]
fn arrow_dimensions_scale_with_line_width_and_each_independent_size_setting() {
    use ArrowSize::{Large, Medium, Small};
    let style = |width, length| ArrowStyle::new(ArrowKind::Triangle, width, length);
    for (stroke, start_style, end_style, expected) in [
        (0.75, style(Small, Large), style(Large, Small), [(10.0, 4.0), (4.0, 10.0)]),
        (0.75, ArrowStyle::default(), ArrowStyle::default(), [(6.0, 6.0), (6.0, 6.0)]),
        (3.0, style(Medium, Large), style(Small, Medium), [(15.0, 9.0), (9.0, 6.0)]),
        (6.0, style(Large, Large), style(Small, Small), [(30.0, 30.0), (12.0, 12.0)]),
    ] {
        let plan = draw(shape(
            ShapeKind::Line,
            (100.0, 0.0),
            stroke,
            ShapeExtra { arrow_start: true, arrow_end: true, start_style, end_style, ..Default::default() },
        ));
        let heads = triangles(&plan);
        assert_eq!(heads.len(), 2);
        for ([tip, a, b], (len, span)) in heads.into_iter().zip(expected) {
            assert!((distance(tip, midpoint(a, b)) - len).abs() < 0.01);
            assert!((distance(a, b) - span).abs() < 0.01);
        }
    }
}
