//! Draw chart depth as vector faces in the same coordinate space as the plot.
//! Chart typography, data scaling, gap handling and legends come from the shared chart renderer.

use skaf_docs_model::chart::{ChartSpec, ChartType};
use skaf_docs_model::graphic::{GraphicItem, PathSeg};
use skaf_docs_model::props::Rgb;

type Point = [f32; 2];

pub(super) fn items(spec: &ChartSpec, theme: &[Rgb], w: f32, h: f32) -> Vec<GraphicItem> {
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    if spec.kind == ChartType::Pie {
        return pie(skaf_docs_docx::chart_items(spec, theme, w, h), h);
    }
    let d = (w.min(h) * 0.05).min(16.0);
    let depth = [d, -d * 0.66];
    // Leave room for the projected top and right faces.
    let tagged_lines = (spec.kind == ChartType::Line).then(|| {
        let mut tagged = spec.clone();
        for (series, index) in tagged.series.iter_mut().zip(0..) {
            series.line_w = Some(line_tag(index));
        }
        tagged
    });
    let mut flat = skaf_docs_docx::chart_items(tagged_lines.as_ref().unwrap_or(spec), theme, w - depth[0], h + depth[1]);
    if let Some(GraphicItem::Shape { rect, .. }) = flat.first_mut() {
        *rect = [0.0, 0.0, w, h];
    }
    for item in flat.iter_mut().skip(1) {
        translate(item, [0.0, -depth[1]]);
    }
    let mut out = Vec::with_capacity(flat.len());
    for mut item in flat {
        if let GraphicItem::Path { segs, fill, stroke, stroke_width } = &mut item {
            match (spec.kind, fill, stroke) {
                (ChartType::Column | ChartType::ColumnStacked | ChartType::Bar | ChartType::BarStacked, fill, _) => {
                    bar(&mut out, segs, *fill, depth, spec.kind);
                }
                (ChartType::Line, None, Some(color)) => {
                    if let Some(width) = original_line_width(*stroke_width, spec) {
                        *stroke_width = width;
                        if width > 0.0
                            && let Some(segs) = extruded_path(segs, depth)
                        {
                            face(&mut out, segs, shade(*color, 0.72));
                        }
                    }
                }
                (ChartType::Area, Some(color), _) => {
                    // The first half of an area polygon tracks the upper series contour.
                    if let Some(contour) = segs.get(..spec.points())
                        && let Some(segs) = extruded_path(contour, depth)
                    {
                        face(&mut out, segs, shade(*color, 1.20));
                    }
                    if let Some([PathSeg::Line(x0, y0), PathSeg::Line(x1, y1)]) = segs.get(spec.points().saturating_sub(1)..spec.points() + 1) {
                        edge(&mut out, [*x0, *y0], [*x1, *y1], depth, shade(*color, 0.68));
                    }
                }
                _ => {}
            }
        }
        out.push(item);
    }
    out
}

fn translate(item: &mut GraphicItem, by: Point) {
    match item {
        GraphicItem::Shape { rect, .. } | GraphicItem::Text { rect, .. } | GraphicItem::Image { rect, .. } => {
            rect[0] += by[0];
            rect[1] += by[1];
        }
        GraphicItem::Path { segs, .. } => segs.iter_mut().for_each(|seg| transform(seg, |p| add(p, by))),
    }
}

fn transform(seg: &mut PathSeg, mut f: impl FnMut(Point) -> Point) {
    match *seg {
        PathSeg::Move(x, y) => {
            let [x, y] = f([x, y]);
            *seg = PathSeg::Move(x, y);
        }
        PathSeg::Line(x, y) => {
            let [x, y] = f([x, y]);
            *seg = PathSeg::Line(x, y);
        }
        PathSeg::Cubic(x1, y1, x2, y2, x, y) => {
            let [x1, y1] = f([x1, y1]);
            let [x2, y2] = f([x2, y2]);
            let [x, y] = f([x, y]);
            *seg = PathSeg::Cubic(x1, y1, x2, y2, x, y);
        }
        PathSeg::Close => {}
    }
}

fn add([x, y]: Point, [dx, dy]: Point) -> Point {
    [x + dx, y + dy]
}

fn face(out: &mut Vec<GraphicItem>, segs: Vec<PathSeg>, color: Rgb) {
    out.push(GraphicItem::Path { segs, fill: Some(color), stroke: None, stroke_width: 0.0 });
}

fn shade(Rgb(r, g, b): Rgb, exposure: f32) -> Rgb {
    let scale = |c: u8| (c as f32 * exposure).round().min(255.0) as u8;
    Rgb(scale(r), scale(g), scale(b))
}

fn edge(out: &mut Vec<GraphicItem>, [ax, ay]: Point, [bx, by]: Point, depth: Point, color: Rgb) {
    let [dx, dy] = depth;
    face(
        out,
        vec![PathSeg::Move(ax, ay), PathSeg::Line(bx, by), PathSeg::Line(bx + dx, by + dy), PathSeg::Line(ax + dx, ay + dy), PathSeg::Close],
        color,
    );
}

// Tag the temporary 2-D series strokes with widths outside the axis and marker range.
// The shared renderer quantizes widths to whole EMUs. Restore the real width before drawing.
fn line_tag(index: usize) -> f32 {
    8.0 + index as f32 / 32.0
}

fn original_line_width(tag: f32, spec: &ChartSpec) -> Option<f32> {
    if tag < 8.0 {
        return None;
    }
    let index = ((tag - 8.0) * 32.0).round() as usize;
    spec.series.get(index).map(|series| series.line_w.unwrap_or(2.25))
}

fn bar(out: &mut Vec<GraphicItem>, segs: &mut [PathSeg], fill: Option<Rgb>, [dx, dy]: Point, kind: ChartType) {
    let [PathSeg::Move(x0, y0), PathSeg::Line(x1, _), PathSeg::Line(_, y1), PathSeg::Line(..), PathSeg::Close] = *segs else {
        return;
    };
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let mut left = x0;
    let mut right = x1;
    let mut top = y0;
    let mut bottom = y1;
    let cap = match kind {
        ChartType::Bar => {
            let gap = (bottom - top) * 0.25;
            top += gap / 2.0;
            bottom -= gap / 2.0;
            gap / dy.abs()
        }
        ChartType::Column => {
            let gap = (right - left) * 0.25;
            left += gap / 2.0;
            right -= gap / 2.0;
            gap / dx
        }
        ChartType::BarStacked => (bottom - top) / dy.abs(),
        ChartType::ColumnStacked => (right - left) / dx,
        _ => return,
    };
    segs.copy_from_slice(&[
        PathSeg::Move(left, top),
        PathSeg::Line(right, top),
        PathSeg::Line(right, bottom),
        PathSeg::Line(left, bottom),
        PathSeg::Close,
    ]);
    if let Some(color) = fill {
        let offset = [dx * cap.min(1.0), dy * cap.min(1.0)];
        edge(out, [left, top], [right, top], offset, shade(color, 1.23));
        edge(out, [right, top], [right, bottom], offset, shade(color, 0.69));
    }
}

/// Extrude each contiguous line (including its cubic segments), leaving missing points as gaps.
fn extruded_path(segs: &[PathSeg], depth: Point) -> Option<Vec<PathSeg>> {
    let mut out = Vec::new();
    let mut run_start = 0;
    let [dx, dy] = depth;
    for end in (1..segs.len()).filter(|&i| matches!(segs[i], PathSeg::Move(..))).chain([segs.len()]) {
        let run = &segs[run_start..end];
        run_start = end;
        let [PathSeg::Move(x, y), PathSeg::Line(..) | PathSeg::Cubic(..), ..] = run else {
            continue;
        };
        let mut point = [*x, *y];
        let mut back = Vec::with_capacity(run.len() - 1);
        out.extend_from_slice(run);
        for segment in &run[1..] {
            let [px, py] = add(point, depth);
            match *segment {
                PathSeg::Line(x, y) => {
                    back.push(PathSeg::Line(px, py));
                    point = [x, y];
                }
                PathSeg::Cubic(x1, y1, x2, y2, x, y) => {
                    back.push(PathSeg::Cubic(x2 + dx, y2 + dy, x1 + dx, y1 + dy, px, py));
                    point = [x, y];
                }
                PathSeg::Move(..) | PathSeg::Close => {}
            }
        }
        let [x, y] = add(point, depth);
        out.push(PathSeg::Line(x, y));
        out.extend(back.into_iter().rev());
        out.push(PathSeg::Close);
    }
    (!out.is_empty()).then_some(out)
}

fn pie(mut flat: Vec<GraphicItem>, h: f32) -> Vec<GraphicItem> {
    let slice = |item: &GraphicItem| {
        matches!(item, GraphicItem::Path { segs, fill: Some(_), .. }
        if matches!(segs.as_slice(), [PathSeg::Move(..), PathSeg::Line(..), PathSeg::Cubic(..), ..]))
    };
    let Some(first) = flat.iter().position(slice) else { return flat };
    let GraphicItem::Path { segs, .. } = &flat[first] else { return flat };
    let Some(PathSeg::Move(_, center_y)) = segs.first().copied() else {
        return flat;
    };
    let depth = (h * 0.08).min(18.0);
    let project_y = |y| center_y + (y - center_y) * 0.62 - depth / 2.0;
    let mut walls = Vec::new();
    for item in &mut flat[first..] {
        match item {
            GraphicItem::Path { segs, fill: Some(color), .. } => {
                segs.iter_mut().for_each(|s| transform(s, |[x, y]| [x, project_y(y)]));
                pie_wall(&mut walls, segs, project_y(center_y), depth, shade(*color, 0.66));
            }
            GraphicItem::Text { rect: [_, y, _, label_h], .. } => {
                *y = project_y(*y + *label_h / 2.0) - *label_h / 2.0;
            }
            _ => {}
        }
    }
    flat.splice(first..first, walls);
    flat
}

/// Only the near half of the pie's curved wall is visible. Clip at the projected equator.
fn pie_wall(out: &mut Vec<GraphicItem>, segs: &[PathSeg], equator: f32, depth: f32, color: Rgb) {
    let [PathSeg::Move(..), PathSeg::Line(x, y), arc @ .., PathSeg::Close] = segs else {
        return;
    };
    let mut from = [*x, *y];
    let mut front = Vec::new();
    let mut wall = Vec::new();
    let mut finish = |visible: &mut Vec<Point>| {
        if let Some((&[x, y], rest)) = visible.split_first()
            && !rest.is_empty()
        {
            wall.push(PathSeg::Move(x, y));
            wall.extend(rest.iter().map(|&[x, y]| PathSeg::Line(x, y)));
            wall.extend(visible.iter().rev().map(|&[x, y]| PathSeg::Line(x, y + depth)));
            wall.push(PathSeg::Close);
        }
        visible.clear();
    };
    for segment in arc {
        let PathSeg::Cubic(x1, y1, x2, y2, x, y) = *segment else { continue };
        let mut last = from;
        for step in 1..=12 {
            let t = step as f32 / 12.0;
            let u = 1.0 - t;
            let at = |a, b, c, d| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
            let next = [at(from[0], x1, x2, x), at(from[1], y1, y2, y)];
            let (last_visible, next_visible) = (last[1] >= equator, next[1] >= equator);
            if last_visible && front.is_empty() {
                front.push(last);
            }
            if last_visible != next_visible {
                let t = (equator - last[1]) / (next[1] - last[1]);
                front.push([last[0] + (next[0] - last[0]) * t, equator]);
            }
            if next_visible {
                front.push(next);
            } else if last_visible {
                finish(&mut front);
            }
            last = next;
        }
        from = [x, y];
    }
    finish(&mut front);
    if !wall.is_empty() {
        face(out, wall, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_3d_preset_draws_filled_faces_beyond_its_flat_version() {
        for kind in ChartType::THREE_D {
            let spec = ChartSpec::sample(kind);
            let faces = |items: Vec<GraphicItem>| items.into_iter().filter(|item| matches!(item, GraphicItem::Path { fill: Some(_), .. })).count();
            let flat = faces(skaf_docs_docx::chart_items(&spec, &[], 400.0, 250.0));
            let dimensional = faces(items(&spec, &[], 400.0, 250.0));
            assert!(dimensional > flat, "{kind:?} draws {dimensional} filled faces versus {flat} flat faces");
        }
    }

    #[test]
    fn clustered_column_faces_keep_adjacent_fronts_clear() {
        let first = [PathSeg::Move(0.0, 0.0), PathSeg::Line(12.0, 0.0), PathSeg::Line(12.0, 20.0), PathSeg::Line(0.0, 20.0), PathSeg::Close];
        let mut next = first;
        next.iter_mut().for_each(|seg| transform(seg, |p| add(p, [12.0, 0.0])));
        let mut faces = Vec::new();
        let mut front = first;
        bar(&mut faces, &mut front, Some(Rgb(150, 100, 50)), [20.0, -10.0], ChartType::Column);
        bar(&mut faces, &mut next, Some(Rgb(50, 100, 150)), [20.0, -10.0], ChartType::Column);
        let GraphicItem::Path { segs, .. } = &faces[1] else { panic!("missing side face") };
        let PathSeg::Line(edge, _) = segs[2] else { panic!("missing projected edge") };
        let PathSeg::Move(next, _) = next[0] else { panic!("missing next front") };
        assert!(edge <= next);
        assert_ne!(front, first);
    }

    #[test]
    fn a_line_in_the_grid_style_still_gets_depth_and_its_own_width() {
        let mut spec = ChartSpec::sample(ChartType::Line);
        spec.series.truncate(1);
        spec.series[0].line_w = Some(0.75);
        spec.series[0].fill = Some(Rgb(0xd9, 0xd9, 0xd9));
        let dimensional = items(&spec, &[], 400.0, 250.0);
        let strokes = dimensional.iter().filter_map(|item| match item {
            GraphicItem::Path { stroke: Some(_), stroke_width, .. } => Some(*stroke_width),
            _ => None,
        });
        assert!(strokes.into_iter().all(|width| width == 0.75));
        assert_eq!(dimensional.iter().filter(|item| matches!(item, GraphicItem::Path { fill: Some(_), .. })).count(), 1);
    }

    #[test]
    fn extruded_curves_preserve_missing_points() {
        let segs = [PathSeg::Move(0.0, 0.0), PathSeg::Cubic(1.0, 0.0, 2.0, 0.0, 3.0, 1.0), PathSeg::Move(6.0, 3.0), PathSeg::Line(9.0, 4.0)];
        let depth = extruded_path(&segs, [3.0, -1.0]).unwrap();
        assert_eq!(depth.iter().filter(|s| matches!(s, PathSeg::Close)).count(), 2);
        assert!(depth.contains(&PathSeg::Cubic(5.0, -1.0, 4.0, -1.0, 3.0, -1.0)));
    }
}
