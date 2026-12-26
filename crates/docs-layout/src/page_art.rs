//! Page border art in a 100-unit square. Each corner occupies one reserved cell.
//! Pictures stay upright. Bands meet their reflection along a diagonal miter.
use kurbo::{BezPath, Ellipse, PathEl, Point, Shape};
use skaf_docs_model::{graphic::PathSeg, props::Rgb, section::PageBorderArt};
use std::sync::OnceLock;

mod geometry;
mod pictures;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub art: PageBorderArt,
    pub width: f32,
    pub color: Option<Rgb>,
}

#[derive(Default)]
struct Tile {
    layers: Vec<Layer>,
    standalone: bool,
}

struct Layer {
    rgb: u32,
    face: BezPath,
    corner: BezPath,
}

impl Tile {
    fn get(art: PageBorderArt) -> Option<&'static Self> {
        static CACHE: [OnceLock<Tile>; PageBorderArt::NAMES.len()] = [const { OnceLock::new() }; PageBorderArt::NAMES.len()];
        let name = art.ooxml()?;
        let index = PageBorderArt::NAMES.iter().position(|&n| n == name)?;
        Some(CACHE[index].get_or_init(|| {
            let mut t = Self::default();
            if pictures::draw(&mut t, name) {
                t.standalone = true;
            } else {
                geometry::draw(&mut t, name);
            }
            if !t.standalone {
                for layer in &mut t.layers {
                    if layer.corner.is_empty() {
                        layer.corner = miter(&layer.face);
                    }
                }
            }
            t
        }))
    }

    fn add(&mut self, face: BezPath, rgb: u32) {
        self.layers.push(Layer { rgb, face, corner: BezPath::new() });
    }
    fn path(&mut self, svg: &str, rgb: u32) {
        if let Ok(path) = BezPath::from_svg(svg) {
            self.add(path, rgb);
        } else {
            debug_assert!(false, "Invalid border art path {svg}");
        }
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: u32) {
        self.poly(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)], rgb);
    }
    fn circle(&mut self, x: f32, y: f32, r: f32, rgb: u32) {
        self.ellipse(x, y, r, r, rgb);
    }
    fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, rgb: u32) {
        self.add(Ellipse::new((x as f64, y as f64), (rx as f64, ry as f64), 0.).to_path(0.1), rgb);
    }
    fn poly(&mut self, points: &[(f32, f32)], rgb: u32) {
        let mut path = polyline(points);
        path.close_path();
        self.add(path, rgb);
    }
    fn line(&mut self, points: &[(f32, f32)], width: f32, rgb: u32) {
        let style = kurbo::Stroke::new(width as f64).with_caps(kurbo::Cap::Butt);
        self.add(kurbo::stroke(polyline(points), &style, &Default::default(), 0.15), rgb);
    }
}

fn polyline(points: &[(f32, f32)]) -> BezPath {
    let mut path = BezPath::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        let p = (x as f64, y as f64);
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path
}

// Fold the center of the repeat along the diagonal. A straight diagonal cut
// can slice a zigzag twice and leave detached fragments outside the corner.
// Both triangles share the same diagonal in one fill, even at fractional zoom.
fn miter(face: &BezPath) -> BezPath {
    let mut corner = BezPath::new();
    let mut polygon = Vec::new();
    let mut finish = |points: &mut Vec<Point>| {
        let Some(mut a) = points.last().copied() else { return };
        let mut half = Vec::new();
        for &b in points.iter() {
            let (da, db) = (a.x - 50., b.x - 50.);
            if (da >= 0.) != (db >= 0.) {
                let d = a.lerp(b, da / (da - db)).y;
                half.push(Point::new(d, d));
            }
            if db >= 0. {
                half.push(Point::new(b.y + (100. - b.y) * (db / 50.), b.y));
            }
            a = b;
        }
        points.clear();
        if half.len() >= 3 {
            corner.move_to(half[0]);
            for &p in &half[1..] {
                corner.line_to(p);
            }
            corner.close_path();
            half.reverse();
            corner.move_to((half[0].y, half[0].x));
            for p in &half[1..] {
                corner.line_to((p.y, p.x));
            }
            corner.close_path();
        }
    };
    kurbo::flatten(face.iter(), 0.1, |el| match el {
        PathEl::MoveTo(p) => {
            finish(&mut polygon);
            polygon.push(p);
        }
        PathEl::LineTo(p) => polygon.push(p),
        PathEl::ClosePath => finish(&mut polygon),
        _ => {}
    });
    finish(&mut polygon);
    corner
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    swap: bool,
    corner: bool,
}

impl Cell {
    fn map(self, p: Point) -> (f32, f32) {
        let (u, v) = if self.swap { (p.y, p.x) } else { (p.x, p.y) };
        (self.x + self.w * (u as f32 / 100.), self.y + self.h * (v as f32 / 100.))
    }

    fn append(self, path: &BezPath, out: &mut Vec<PathSeg>) {
        let mut last = Point::ORIGIN;
        for el in path.iter() {
            match el {
                PathEl::MoveTo(p) => {
                    let (x, y) = self.map(p);
                    out.push(PathSeg::Move(x, y));
                    last = p;
                }
                PathEl::LineTo(p) => {
                    let (x, y) = self.map(p);
                    out.push(PathSeg::Line(x, y));
                    last = p;
                }
                PathEl::CurveTo(a, b, p) => {
                    let (x, y) = self.map(p);
                    let (ax, ay) = self.map(a);
                    let (bx, by) = self.map(b);
                    out.push(PathSeg::Cubic(ax, ay, bx, by, x, y));
                    last = p;
                }
                PathEl::QuadTo(q, p) => {
                    let (ax, ay) = self.map(last.lerp(q, 2. / 3.));
                    let (bx, by) = self.map(p.lerp(q, 2. / 3.));
                    let (x, y) = self.map(p);
                    out.push(PathSeg::Cubic(ax, ay, bx, by, x, y));
                    last = p;
                }
                PathEl::ClosePath => out.push(PathSeg::Close),
            }
        }
    }
}

fn draw(tile: &Tile, cells: &[Cell], color: Option<Rgb>, emit: &mut impl FnMut(Vec<PathSeg>, Rgb)) {
    for layer in &tile.layers {
        let rgb = layer.rgb;
        let ink = if rgb == 0 { color.unwrap_or(Rgb::BLACK) } else { Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8) };
        // Paint repeats of the same layer together to avoid antialiasing seams.
        let mut path = Vec::new();
        for &cell in cells {
            cell.append(if cell.corner { &layer.corner } else { &layer.face }, &mut path);
        }
        if !path.is_empty() {
            emit(path, ink);
        }
    }
}

/// A single upright motif for the gallery.
pub fn sample(art: PageBorderArt, [x, y, w, h]: [f32; 4], mut emit: impl FnMut(Vec<PathSeg>, Rgb)) {
    if let Some(tile) = Tile::get(art) {
        draw(tile, &[Cell { x, y, w, h, swap: false, corner: false }], None, &mut emit);
    }
}

/// Sides run clockwise from the top. Layout uses border center lines in page coordinates.
pub fn paint(bounds: [f32; 4], sides: [Option<Edge>; 4], mut emit: impl FnMut(Vec<PathSeg>, Rgb)) {
    let [l, t, r, b] = bounds;
    if !bounds.iter().all(|v| v.is_finite()) || l >= r || t >= b {
        return;
    }
    let widths = sides.map(|side| side.map_or(0., |e| e.width.max(0.1).min((r - l).min(b - t))));
    let mut groups: Vec<(Edge, Vec<Cell>)> = Vec::new();
    for (i, edge) in sides.into_iter().enumerate() {
        let Some(edge) = edge else { continue };
        let Some(tile) = Tile::get(edge.art) else { continue };
        let group = groups.iter().position(|(e, _)| e.art == edge.art && e.color == edge.color).unwrap_or_else(|| {
            groups.push((edge, Vec::new()));
            groups.len() - 1
        });
        let cells = &mut groups[group].1;
        let vertical = i % 2 == 1;
        let w = widths[i];
        let (lo, hi, near, far) = if vertical { (t, b, widths[0], widths[2]) } else { (l, r, widths[3], widths[1]) };
        let start = lo + near / 2.;
        let span = hi - far / 2. - start;
        // Fit an integral number of complete repeats, never a partial last tile.
        // Compute each boundary from the original span to avoid accumulated drift.
        if span > 0. {
            let count = (span / w).round().clamp(1., 2048.) as usize;
            for j in 0..count {
                if tile.standalone {
                    // Put the first and last pictures exactly one pitch from
                    // the corner centers, keeping every picture undistorted.
                    let reserve = |width: f32| if width > 0. { 0.5 } else { 0. };
                    let step = (hi - lo) / (count as f32 + reserve(near) + reserve(far));
                    let center = lo + step * (j as f32 + 0.5 + reserve(near));
                    let (cx, cy) = match i {
                        0 => (center, t),
                        1 => (r, center),
                        2 => (center, b),
                        _ => (l, center),
                    };
                    cells.push(Cell { x: cx - w / 2., y: cy - w / 2., w, h: w, swap: false, corner: false });
                    continue;
                }
                let a = start + span * (j as f32 / count as f32);
                let z = start + span * ((j + 1) as f32 / count as f32);
                let swap = vertical;
                let (x, y, dx, dy) = match i {
                    0 => (a, t - w / 2., z - a, w),
                    1 => (r + w / 2., a, -w, z - a),
                    2 => (a, b + w / 2., z - a, -w),
                    _ => (l - w / 2., a, w, z - a),
                };
                cells.push(Cell { x, y, w: dx, h: dy, swap, corner: false });
            }
        }
        // Each horizontal side owns its two shared corner cells. Their width
        // comes from the vertical edge so unequal edge weights meet exactly.
        if !vertical {
            for (x, dx) in [(l, near), (r, -far)] {
                if dx == 0. {
                    continue;
                }
                let y = if i == 0 { t } else { b };
                let dy = if i == 0 { w } else { -w };
                let (dx, dy) = if tile.standalone { (dx.abs(), dy.abs()) } else { (dx, dy) };
                cells.push(Cell { x: x - dx / 2., y: y - dy / 2., w: dx, h: dy, swap: false, corner: !tile.standalone });
            }
        }
    }
    for (edge, cells) in groups {
        if let Some(tile) = Tile::get(edge.art) {
            draw(tile, &cells, edge.color, &mut emit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edge(name: &str, w: f32) -> Edge {
        Edge { art: PageBorderArt::from_ooxml(name).unwrap(), width: w, color: None }
    }

    #[test]
    fn every_word_art_design_has_a_tile_and_four_matching_corners() {
        assert_eq!(PageBorderArt::NAMES.len(), 164);
        for &name in PageBorderArt::NAMES {
            let border = edge(name, 12.);
            let tile = Tile::get(border.art).unwrap();
            assert!(!tile.layers.is_empty(), "{name}");
            let mut seen = [false; 4];
            paint([12., 12., 103.25, 126.75], [Some(border); 4], |path, _| {
                for p in path {
                    if let PathSeg::Move(x, y) | PathSeg::Line(x, y) | PathSeg::Cubic(_, _, _, _, x, y) = p {
                        assert!(x.is_finite() && y.is_finite(), "{name}");
                        for (i, (cx, cy)) in [(12., 12.), (103.25, 12.), (103.25, 126.75), (12., 126.75)].into_iter().enumerate() {
                            seen[i] |= (x - cx).abs() < 6. && (y - cy).abs() < 6.;
                        }
                    }
                }
            });
            assert!(seen.iter().all(|c| *c), "{name} missing corners {seen:?}");
        }
    }

    #[test]
    fn evenly_spaced_upright_pictures_include_each_corner_once() {
        for width in [1., 3., 6., 9., 12., 18., 24., 31.] {
            let mut centers = Vec::new();
            paint([20., 20., 272.75, 354.5], [Some(edge("basicBlackSquares", width)); 4], |segs, _| {
                for seg in segs {
                    if let PathSeg::Move(x, y) = seg {
                        centers.push((x + width / 4., y + width / 4.));
                    }
                }
            });
            let check = |mut row: Vec<f32>, end: f32| {
                row.sort_by(f32::total_cmp);
                assert!((row[0] - 20.).abs() < 0.001);
                assert!((row[row.len() - 1] - end).abs() < 0.001);
                let pitch = (end - 20.) / (row.len() - 1) as f32;
                assert!(row.windows(2).all(|pair| (pair[1] - pair[0] - pitch).abs() < 0.001));
            };
            for y in [20., 354.5] {
                check(centers.iter().filter(|p| p.1 == y).map(|p| p.0).collect(), 272.75);
            }
            for x in [20., 272.75] {
                check(centers.iter().filter(|p| p.0 == x).map(|p| p.1).collect(), 354.5);
            }
        }
    }

    #[test]
    fn art_open_sides_end_at_the_page_border_bounds() {
        let mut seen = false;
        paint([20., 20., 166.25, 211.], [Some(edge("basicThinLines", 18.)), None, None, None], |path, _| {
            seen = true;
            for seg in path {
                if let PathSeg::Move(x, y) | PathSeg::Line(x, y) = seg {
                    assert!((20. ..=166.25).contains(&x) && (11. ..=29.).contains(&y));
                }
            }
        });
        assert!(seen);
    }
}
