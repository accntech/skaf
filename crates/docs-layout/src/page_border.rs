//! Page border geometry shared by the inspector, page renderer and PDF export.
use skaf_docs_model::{
    graphic::PathSeg,
    props::{Border, BorderStyle, Rgb},
};

use crate::{
    Placed, Rect,
    display::{PageDash, Stroke},
};

#[derive(Clone, Copy)]
struct Rail {
    // Signed distance from the side's centerline, positive toward the page interior.
    inset: f32,
    pen: Border,
}

fn rails(border: Border, far_side: bool) -> Vec<Rail> {
    use BorderStyle::*;
    let width = border.metrics.width.max(0.25);
    let color = border.color.unwrap_or(Rgb::BLACK);
    let solid = |inset: f32, weight: f32, ink| Rail { inset: width * inset, pen: Border { color: Some(ink), ..Border::single(width * weight) } };
    let pair = |outside: f32, inside: f32, gap: f32| vec![solid(-(inside + gap) / 2., outside, color), solid((outside + gap) / 2., inside, color)];
    let triple = |thin: f32, thick: f32, gap: f32| {
        let d = (thin + thick) / 2. + gap;
        vec![solid(-d, thin, color), solid(0., thick, color), solid(d, thin, color)]
    };
    match border.style {
        None => Vec::new(),
        Double => pair(0.6, 0.6, 1.2),
        Triple => triple(0.6, 0.6, 1.2),
        // Word names the inner line first. Geometry here runs from outside to inside.
        ThinThickSmallGap => pair(1., 0.4, 0.45),
        ThinThickMediumGap => pair(1., 0.4, 0.95),
        ThinThickLargeGap => pair(1., 0.4, 1.6),
        ThickThinSmallGap => pair(0.4, 1., 0.45),
        ThickThinMediumGap => pair(0.4, 1., 0.95),
        ThickThinLargeGap => pair(0.4, 1., 1.6),
        ThinThickThinSmallGap => triple(0.4, 1., 0.45),
        ThinThickThinMediumGap => triple(0.4, 1., 0.95),
        ThinThickThinLargeGap => triple(0.4, 1., 1.6),
        ThreeDEmboss | ThreeDEngrave | Inset | Outset => {
            let light = color.modified("tint", 0.35);
            let dark = color.modified("shade", 0.55);
            let (outer, inner) = if matches!(border.style, ThreeDEmboss | Outset) != far_side { (light, dark) } else { (dark, light) };
            if matches!(border.style, Inset | Outset) {
                vec![solid(-1., 0.5, outer), solid(1., 0.5, inner)]
            } else {
                vec![solid(-0.75, 0.75, outer), solid(0., 0.75, color), solid(0.75, 0.75, inner)]
            }
        }
        DoubleWave => [-1.15, 1.15]
            .map(|offset| Rail {
                inset: offset * width,
                pen: {
                    let (value_style, value_width, mut stroke) = (Wave, width * 0.65, border);
                    stroke.style = value_style;
                    stroke.metrics.width = value_width;
                    stroke
                },
            })
            .to_vec(),
        Thick => vec![solid(0., 2., color)],
        _ => vec![Rail { inset: 0., pen: border.with_width(width) }],
    }
}

/// Emit each stroke with its own corner extents. Bounds are left, top, right, bottom.
/// Sides run clockwise from the top. Disabled sides leave the adjacent ends flush.
pub fn lines([left, top, right, bottom]: [f32; 4], sides: [Option<Border>; 4], mut emit: impl FnMut(usize, (f32, f32), (f32, f32), Border)) {
    let edges: [_; 4] = std::array::from_fn(|i| sides[i].filter(Border::is_visible).map_or_else(Vec::new, |pen| rails(pen, i == 1 || i == 2)));
    for (i, edge) in edges.iter().enumerate() {
        for (index, rail) in edge.iter().enumerate() {
            // Follow the matching rail around a corner. If the rail counts differ,
            // terminate against the outermost stroke of the adjoining side.
            let cap = |neighbor: &[Rail]| {
                let rank = if neighbor.len() == edge.len() { index } else { 0 };
                neighbor.get(rank).map_or(0., |other| {
                    // Waves have round ends. Join their centerlines without an overhang.
                    if rail.pen.style == BorderStyle::Wave && other.pen.style == BorderStyle::Wave {
                        -other.inset
                    } else {
                        other.pen.metrics.width / 2. - other.inset
                    }
                })
            };
            let d = rail.inset;
            let horizontal = i == 0 || i == 2;
            let (from, to) = if horizontal {
                let y = if i == 0 { top + d } else { bottom - d };
                ((left - cap(&edges[3]), y), (right + cap(&edges[1]), y))
            } else {
                let x = if i == 3 { left + d } else { right - d };
                ((x, top - cap(&edges[0])), (x, bottom + cap(&edges[2])))
            };
            if to.0 < from.0 || to.1 < from.1 {
                continue;
            }
            // Run waves clockwise so their first and last bends face outward at every corner.
            if rail.pen.style == BorderStyle::Wave && i >= 2 {
                emit(i, to, from, rail.pen);
            } else {
                emit(i, from, to, rail.pen);
            }
        }
    }
}

pub(crate) fn place(items: &mut Vec<Placed>, bounds: [f32; 4], sides: [Option<Border>; 4]) {
    lines(bounds, sides, |side, (x0, y0), (x1, y1), border| {
        // Preserve fractional strip widths and exact corner positions at any zoom.
        if border.style == BorderStyle::Single && sides[side].is_some_and(|b| b.style != BorderStyle::Single) {
            let w = border.metrics.width;
            let rect = if y0 == y1 { Rect::new(x0, y0 - w / 2., x1 - x0, w) } else { Rect::new(x0 - w / 2., y0, w, y1 - y0) };
            items.push(Placed::Fill { rect, color: border.color.unwrap_or(Rgb::BLACK) });
        } else if matches!(stroke(border.style), Stroke::FittedPageDash(_)) {
            items.push(Placed::PageRule { x0, y0, x1, y1, border });
        } else {
            items.push(Placed::Rule { x0, y0, x1, y1, border });
        }
    });
}

/// Basic line pattern after the page border has been split into individual strokes.
pub fn stroke(style: BorderStyle) -> Stroke {
    let pattern = match style {
        BorderStyle::DotDash => PageDash::DashDot,
        BorderStyle::Dashed => PageDash::LongGaps,
        BorderStyle::DashSmallGap => PageDash::ShortGaps,
        BorderStyle::DotDotDash => PageDash::DashDotDot,
        BorderStyle::Dotted => PageDash::Dots,
        _ => return rule_stroke(style),
    };
    Stroke::FittedPageDash(pattern)
}

/// Paragraph, table and character borders retain the same pattern at any length.
pub(crate) fn rule_stroke(style: BorderStyle) -> Stroke {
    match style {
        BorderStyle::Double => Stroke::Double,
        BorderStyle::Triple => Stroke::Triple,
        BorderStyle::Wave | BorderStyle::DoubleWave => Stroke::Wave,
        BorderStyle::DotDash => Stroke::BorderDotDash,
        BorderStyle::Dashed | BorderStyle::DashSmallGap => Stroke::BorderDashed,
        BorderStyle::DotDotDash => Stroke::BorderDotDotDash,
        BorderStyle::Dotted => Stroke::BorderDotted,
        _ => Stroke::Solid,
    }
}

/// An odd number of equal half-waves gives both ends the same outward bend.
pub fn wave_path((x, y): (f32, f32), (x1, y1): (f32, f32), width: f32) -> Vec<PathSeg> {
    let length = (x1 - x).hypot(y1 - y);
    if !length.is_finite() || length <= 0. || !width.is_finite() || width <= 0. {
        return Vec::new();
    }
    let amplitude = (1.2 * width).max(0.8);
    let count = 2 * (length / (4. * amplitude)).floor().min(8191.) as usize + 1;
    let (dx, dy) = ((x1 - x) / count as f32, (y1 - y) / count as f32);
    let mut path = Vec::with_capacity(count + 1);
    path.push(PathSeg::Move(x, y));
    for i in 0..count {
        let h = if i % 2 == 0 { 1. } else { -1. } * (2. / 3.) * amplitude / length;
        let (nx, ny) = ((y1 - y) * h, (x - x1) * h);
        let (a, b) = (x + dx * i as f32, y + dy * i as f32);
        path.push(PathSeg::Cubic(a + dx / 3. + nx, b + dy / 3. + ny, a + 2. * dx / 3. + nx, b + 2. * dy / 3. + ny, a + dx, b + dy));
    }
    path
}

/// Word's dash-dot-stroked pattern alternates groups of five diagonal strokes and one.
pub fn striped_path((x, y): (f32, f32), (x1, y1): (f32, f32), width: f32) -> Vec<PathSeg> {
    let length = (x1 - x).hypot(y1 - y);
    if !length.is_finite() || length <= 0. || !width.is_finite() || width <= 0. {
        return Vec::new();
    }
    let (dx, dy) = ((x1 - x) / length, (y1 - y) / length);
    let at = |d: f32, n: f32| (x + dx * d - dy * n, y + dy * d + dx * n);
    // Start and finish with the same five-stroke group. Spread the intervening
    // single marks evenly instead of clipping a group at the far corner.
    let repeats = ((length / (width * 1.3) - 5.) / 8.).round().clamp(0., 2047.) as usize;
    let count = 8 * repeats + 5;
    let step = length / count as f32;
    let mut path = Vec::new();
    for i in 0..count {
        if matches!(i % 8, 5 | 7) {
            continue;
        }
        let (a, b) = at(i as f32 * step, 0.8 * width);
        let (c, d) = at((i + 1) as f32 * step, -0.8 * width);
        path.extend([PathSeg::Move(a, b), PathSeg::Line(c, d)]);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitted_dashes_are_exclusive_to_page_decorations() {
        let pen = Border { style: BorderStyle::Dashed, ..Border::single(3.) };
        let mut rules = Vec::new();
        place(&mut rules, [10., 10., 111., 49.], [Some(pen), None, None, None]);
        assert!(matches!(rules.as_slice(), [Placed::PageRule { .. }]));
        assert_eq!(rule_stroke(pen.style).dash_lengths(3., 101.).as_deref(), Some(&[9., 3.][..]));
        assert_ne!(stroke(pen.style).dash_lengths(3., 101.).as_deref(), Some(&[9., 3.][..]));
    }

    #[test]
    fn page_border_gaps_repeat_evenly_and_finish_with_a_full_mark() {
        use BorderStyle::*;
        for style in [Dotted, Dashed, DashSmallGap, DotDash, DotDotDash] {
            for width in [0.25, 0.5, 0.75, 1., 1.5, 2.25, 3., 6.] {
                for span in [56., 82., 466.25, 623.5] {
                    let length = span + width;
                    let pattern = stroke(style).dash_lengths(width, length).unwrap_or_default();
                    assert!(!pattern.is_empty());
                    assert!(pattern.iter().all(|v| *v > 0.));
                    assert!(pattern.iter().skip(1).step_by(2).all(|gap| *gap == pattern[1]));
                    let period = pattern.iter().sum::<f32>();
                    let repeats = ((length - pattern[0]) / period).round();
                    assert!((period * repeats + pattern[0] - length).abs() < 0.001, "{style:?}, {width} pt, {span}");
                }
            }
        }
    }

    #[test]
    fn page_border_triple_spacing_is_symmetric_on_every_side_at_all_widths() {
        for width in [0.25, 0.5, 0.75, 1., 1.5, 2.25, 3., 6.] {
            let pen = Border { style: BorderStyle::Triple, ..Border::single(width) };
            let mut offsets = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
            lines([24., 24., 524., 724.], [Some(pen); 4], |i, (x, y), _, rail| {
                assert_eq!(rail.metrics.width, 0.6 * width);
                offsets[i].push([y - 24., 524. - x, 724. - y, x - 24.][i]);
            });
            for side in offsets {
                assert_eq!(side.len(), 3);
                for (d, expected) in side.into_iter().zip([-1.8 * width, 0., 1.8 * width]) {
                    assert!((d - expected).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn page_border_parallel_lines_meet_at_all_four_corners_without_crossing() {
        use BorderStyle::*;
        for (style, count) in [(Double, 2), (Triple, 3), (ThinThickMediumGap, 2), (ThinThickThinLargeGap, 3)] {
            let pen = Border { style, color: Some(Rgb(237, 125, 49)), ..Border::single(3.) };
            let mut items = Vec::new();
            place(&mut items, [10., 10., 68., 94.], [Some(pen); 4]);
            assert_eq!(items.len(), 4 * count);
            let strips: Vec<_> = items
                .iter()
                .filter_map(|item| match item {
                    Placed::Fill { rect, color } if Some(*color) == pen.color => Some(*rect),
                    _ => Option::None,
                })
                .collect();
            assert_eq!(strips.len(), 4 * count);
            let close = |a: f32, b: f32| assert!((a - b).abs() < 0.001, "{style:?}: {a} vs {b}");
            for i in 0..count {
                let [top, right, bottom, left] = [0, 1, 2, 3].map(|n| strips[n * count + i]);
                for h in [top, bottom] {
                    close(h.x, left.x);
                    close(h.right(), right.right());
                }
                for v in [left, right] {
                    close(v.y, top.y);
                    close(v.bottom(), bottom.bottom());
                }
                if i > 0 {
                    assert!(strips[i - 1].bottom() < top.y);
                }
            }
        }
    }

    #[test]
    fn page_border_open_ends_stay_flush_and_unequal_weights_join() {
        let top = Border { style: BorderStyle::Triple, ..Border::single(3.) };
        let left = {
            let (value_width, mut stroke) = (1., top);
            stroke.metrics.width = value_width;
            stroke
        };
        let mut items = Vec::new();
        place(&mut items, [10., 10., 68., 94.], [Some(top), None, None, Some(left)]);
        assert_eq!(items.len(), 6);
        for (across, down) in items[..3].iter().zip(&items[3..]) {
            assert!(matches!((across, down), (Placed::Fill { rect: h, .. }, Placed::Fill { rect: v, .. })
                if (h.x - v.x).abs() < 0.001 && (h.y - v.y).abs() < 0.001 &&
                (h.right() - 68.).abs() < 0.001 && (v.bottom() - 94.).abs() < 0.001));
        }
    }
}
