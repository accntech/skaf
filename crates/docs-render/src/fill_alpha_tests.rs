use super::*;
use skaf_docs_geom::{Point, Rect};
use skaf_docs_model::effects::{Glow, Shadow, ShapeEffects};
use skaf_docs_model::graphic::PathSeg;

const PAPER: Rgb = Rgb(40, 80, 220);
const PAINT: Rgb = Rgb(230, 40, 20);
const STROKE: Rgb = Rgb(15, 196, 80);
const SCALE: f32 = 4.0;

fn draw(item: Draw) -> Rendered {
    let region = Rect::new(0.0, 0.0, 36.0, 36.0);
    let background = Draw::Fill { rect: region, color: PAPER, alpha: 1.0, text_bg: false };
    render_items(&Document::new(), &[background, item], region, SCALE, &RenderOptions::default())
}

fn near(actual: [u8; 4], alpha: f32) {
    let Rgb(r, g, b) = PAPER;
    let Rgb(rr, gg, bb) = PAINT;
    let expected = [r, g, b].into_iter().zip([rr, gg, bb]).map(|(bg, fg)| (f32::from(bg) * (1.0 - alpha) + f32::from(fg) * alpha).round() as u8);
    for (observed, expected) in actual.into_iter().zip(expected.chain([255])) {
        assert!(observed.abs_diff(expected) <= 3, "{actual:?} at coverage {alpha}, want channel {expected}");
    }
}

fn soft(kind: ShapeKind, alpha: f32, radius: f32, effects: ShapeEffects, stroke: bool) -> Draw {
    Draw::Shape {
        rect: Rect::new(3.0, 3.0, 26.0, 26.0),
        kind,
        fill: (!stroke).then_some(skaf_docs_layout::display::Paint::Solid(PAINT, alpha)),
        stroke: stroke.then_some(STROKE),
        stroke_width: if stroke { 2.0 } else { 0.0 },
        dash: Vec::new(),
        cap: Default::default(),
        corner: None,
        effects: ShapeEffects { soft_edge: Some(radius), ..effects },
    }
}

#[test]
fn translucent_fill_leaves_an_opaque_outline() {
    let outline = [PathSeg::Move(4.0, 7.0), PathSeg::Line(29.0, 7.0), PathSeg::Line(29.0, 27.0), PathSeg::Line(4.0, 27.0), PathSeg::Close];
    let Rgb(r, g, b) = STROKE;
    for alpha in [0.0, 0.5, 1.0] {
        let path = Draw::Path {
            segs: outline.to_vec(),
            fill: Some(skaf_docs_layout::display::Paint::Solid(PAINT, alpha)),
            stroke: Some(STROKE),
            stroke_width: 2.0,
            dash: Vec::new(),
            cap: Default::default(),
        };
        let result = draw(path);
        near(result.pixel(52, 55), alpha);
        assert_eq!(result.pixel(16, 55), [r, g, b, 255]);
    }
    let ink = Draw::Ink { pts: vec![(4.0, 14.0), (28.0, 14.0)], color: PAINT, width: 5.0, alpha: 0.5 };
    near(draw(ink).pixel(52, 56), 0.5);
}

#[test]
fn soft_edges_blend_to_the_expected_alpha_in_each_band() {
    for kind in [ShapeKind::Ellipse, ShapeKind::Rectangle] {
        let sample = |alpha, width| draw(soft(kind, alpha, width, ShapeEffects::default(), false));
        for (width, edge_fraction) in [(3.0, 1.0 / 3.0), (6.0, 1.0 / 4.0)] {
            for alpha in [0.0, 0.5, 1.0] {
                let raster = sample(alpha, width);
                near(raster.pixel(64, 64), alpha);
                near(raster.pixel(15, 64), alpha * edge_fraction);
                near(raster.pixel(2, 64), 0.0);
            }
        }
        let opaque = sample(1.0, 6.0);
        let clear = sample(0.0, 6.0);
        for invalid in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY, 2.0, -2.0] {
            let expected = if invalid.is_finite() && invalid < 0.0 { &clear } else { &opaque };
            assert!(sample(invalid, 6.0).pixels == expected.pixels, "invalid fill alpha {invalid}");
        }
    }
}

#[test]
fn soft_edge_opacity_does_not_dilute_other_effects() {
    let effects = ShapeEffects { shadow: Some(Shadow::default()), glow: Some(Glow::default()), ..Default::default() };
    let filled = |alpha| draw(soft(ShapeKind::Rectangle, alpha, 6.0, effects, false));
    let (opaque, clear) = (filled(1.0), filled(0.0));
    let Rgb(r, g, b) = PAPER;
    let mut outside_effects = 0;
    for row in 0..opaque.height() {
        for col in 0..opaque.width() {
            if (12..116).contains(&col) && (12..116).contains(&row) {
                continue;
            }
            let sample = opaque.pixel(col, row);
            assert_eq!(sample, clear.pixel(col, row));
            outside_effects += usize::from(sample != [r, g, b, 255]);
        }
    }
    assert!(outside_effects > 0);
    let outline = |alpha| draw(soft(ShapeKind::Rectangle, alpha, 6.0, ShapeEffects::default(), true));
    assert!(outline(0.0).pixels == outline(1.0).pixels);
}

#[test]
fn caret_background_sample_matches_soft_edge_raster() {
    for kind in [ShapeKind::Ellipse, ShapeKind::Rectangle] {
        let Rgb(r, g, b) = PAPER;
        for alpha in [0.0, 0.5, 1.0] {
            let shape = soft(kind, alpha, 6.0, ShapeEffects::default(), false);
            let raster = draw(shape.clone());
            for (x, y) in [(14, 64), (20, 64), (25, 64), (64, 64)] {
                let point = Point::new((x as f32 + 0.5) / SCALE, (y as f32 + 0.5) / SCALE);
                let mut background = [r, g, b].map(f32::from);
                blend_backgrounds(std::slice::from_ref(&shape), point, &RenderOptions::default(), &mut background, 0);
                let pixel = raster.pixel(x, y);
                assert!(background.into_iter().zip(pixel).all(|(sample, px)| (sample - f32::from(px)).abs() <= 3.0));
            }
        }
    }
}
