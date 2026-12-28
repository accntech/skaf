//! Projective geometry for straightening photographs of pages.

pub type Point = [f64; 2];
type Matrix = [[f64; 3]; 3];

/// A row-major projective map with its final coefficient scaled to one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography(pub [f64; 9]);

impl Homography {
    /// Constructs the map between four point correspondences.
    pub fn from_points(from: [Point; 4], to: [Point; 4]) -> Option<Self> {
        let src = Frame::fit(from)?;
        let dst = Frame::fit(to)?;
        let source = projective_basis(from.map(|p| src.normalize(p)))?;
        let target = projective_basis(to.map(|p| dst.normalize(p)))?;
        // Matrix inverse up to scale is enough for a projective map.
        let transform = mul(mul(dst.to_world(), mul(target, adjugate(source))), src.to_unit());
        let scale = transform[2][2];
        if scale == 0.0 || !scale.is_finite() {
            return None;
        }
        let h = Self(std::array::from_fn(|i| transform[i / 3][i % 3] / scale));
        if !h.0.iter().all(|n| n.is_finite()) {
            return None;
        }
        from.into_iter()
            .zip(to)
            .all(|(a, b)| {
                h.apply(a).is_some_and(|p| {
                    let tolerance = 1e-6 * (1.0 + b[0].abs().max(b[1].abs()));
                    (p[0] - b[0]).abs() <= tolerance && (p[1] - b[1]).abs() <= tolerance
                })
            })
            .then_some(h)
    }

    pub fn apply(&self, [x, y]: Point) -> Option<Point> {
        let project = |row: usize| self.0[row].mul_add(x, self.0[row + 1].mul_add(y, self.0[row + 2]));
        let denominator = project(6);
        if !denominator.is_finite() || denominator.abs() < 1e-12 {
            return None;
        }
        let point = [project(0) / denominator, project(3) / denominator];
        point.iter().all(|n| n.is_finite()).then_some(point)
    }
}

struct Frame {
    origin: Point,
    dimensions: Point,
}

impl Frame {
    fn fit(points: [Point; 4]) -> Option<Self> {
        if !points.iter().flatten().all(|n| n.is_finite()) {
            return None;
        }
        let mut lo = points[0];
        let mut hi = lo;
        for [x, y] in points {
            lo = [lo[0].min(x), lo[1].min(y)];
            hi = [hi[0].max(x), hi[1].max(y)];
        }
        let dimensions = [hi[0] - lo[0], hi[1] - lo[1]];
        dimensions.iter().all(|n| *n > 0.0 && n.is_finite()).then_some(Self { origin: lo, dimensions })
    }

    fn normalize(&self, [x, y]: Point) -> Point {
        [(x - self.origin[0]) / self.dimensions[0], (y - self.origin[1]) / self.dimensions[1]]
    }

    fn to_unit(&self) -> Matrix {
        let [x, y] = self.origin;
        let [w, h] = self.dimensions;
        [[1.0 / w, 0.0, -x / w], [0.0, 1.0 / h, -y / h], [0.0, 0.0, 1.0]]
    }

    fn to_world(&self) -> Matrix {
        let [x, y] = self.origin;
        let [w, h] = self.dimensions;
        [[w, 0.0, x], [0.0, h, y], [0.0, 0.0, 1.0]]
    }
}

fn cross(o: Point, a: Point, b: Point) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

// Express the fourth projective point as a linear combination of the
// first three using signed triangle areas. The resulting basis maps
// the coordinate axes and [1, 1, 1] to the four given points.
fn projective_basis([a, b, c, d]: [Point; 4]) -> Option<Matrix> {
    let det = cross(a, b, c);
    let scales = [cross(d, b, c), cross(a, d, c), cross(a, b, d)];
    if det == 0.0 || scales.contains(&0.0) {
        return None;
    }
    Some([[a[0] * scales[0], b[0] * scales[1], c[0] * scales[2]], [a[1] * scales[0], b[1] * scales[1], c[1] * scales[2]], scales])
}

fn mul(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

fn adjugate(a: Matrix) -> Matrix {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let (r, s) = ((j + 1) % 3, (j + 2) % 3);
            let (c, d) = ((i + 1) % 3, (i + 2) % 3);
            a[r][c] * a[s][d] - a[r][d] * a[s][c]
        })
    })
}

/// Finds a convex hull of exactly four vertices and orders it clockwise
/// from the top-left corner in downward-positive screen coordinates.
pub fn order_quad(points: [Point; 4]) -> Option<[Point; 4]> {
    let frame = Frame::fit(points)?;
    let unit = points.map(|p| frame.normalize(p));
    let mut sorted = [0, 1, 2, 3];
    sorted.sort_unstable_by(|&a, &b| unit[a][0].total_cmp(&unit[b][0]).then_with(|| unit[a][1].total_cmp(&unit[b][1])));

    // Monotone chain. Two passes from the left and right extremes keep the
    // hull ordered without trigonometry or heap allocation.
    let mut hull = [0; 7];
    let mut n = 0;
    let mut base = 0;
    for order in [sorted, [sorted[3], sorted[2], sorted[1], sorted[0]]] {
        for i in order {
            while n >= base + 2 && cross(unit[hull[n - 2]], unit[hull[n - 1]], unit[i]) <= 0.0 {
                n -= 1;
            }
            hull[n] = i;
            n += 1;
        }
        n -= 1;
        base = n;
    }
    if n != 4 {
        return None;
    }
    let aspect = frame.dimensions[0].min(frame.dimensions[1]) / frame.dimensions[0].max(frame.dimensions[1]);
    let p = [unit[hull[0]], unit[hull[1]], unit[hull[2]], unit[hull[3]]];
    let turns: [f64; 4] = std::array::from_fn(|i| cross(p[i], p[(i + 1) % 4], p[(i + 2) % 4]) * aspect);
    if turns.iter().any(|&v| v <= 1e-9) || turns.iter().sum::<f64>() <= 2e-6 {
        return None;
    }
    // Pick the assignment whose top and left edges lie closest to the
    // corresponding edges of the bounding box.
    let cost = |i: usize| p[i][0] + p[i][1] + p[(i + 3) % 4][0] + p[(i + 1) % 4][1];
    let start = (0..4).min_by(|&a, &b| cost(a).total_cmp(&cost(b)))?;
    Some(std::array::from_fn(|i| points[hull[(start + i) % 4]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn maps_each_corner_onto_its_target() {
        let from = [[12.0, 30.0], [410.0, 5.0], [430.0, 610.0], [-4.0, 590.0]];
        let to = [[0.0, 0.0], [400.0, 0.0], [400.0, 600.0], [0.0, 600.0]];
        let h = Homography::from_points(from, to).unwrap();
        for (p, q) in from.iter().zip(to.iter()) {
            assert!(close(h.apply(*p).unwrap(), *q), "{p:?} -> {q:?}");
        }
    }

    #[test]
    fn a_rectangle_onto_itself_is_the_identity() {
        let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 20.0], [0.0, 20.0]];
        let h = Homography::from_points(r, r).unwrap();
        assert!(close(h.apply([3.0, 7.0]).unwrap(), [3.0, 7.0]));

        let narrow = [[0.0, 0.0], [1e10, 0.0], [1e10, 1.0], [0.0, 1.0]];
        let h_narrow = Homography::from_points(narrow, narrow).unwrap();
        assert!(close(h_narrow.apply([5e9, 0.5]).unwrap(), [5e9, 0.5]));
    }

    #[test]
    fn the_inverse_takes_points_back() {
        let from = [[50.0, 40.0], [300.0, 70.0], [320.0, 400.0], [30.0, 380.0]];
        let to = [[0.0, 0.0], [200.0, 0.0], [200.0, 300.0], [0.0, 300.0]];
        let (h, back) = (Homography::from_points(from, to).unwrap(), Homography::from_points(to, from).unwrap());
        let p = [120.0, 210.0];
        assert!(close(back.apply(h.apply(p).unwrap()).unwrap(), p));
    }

    #[test]
    fn maps_translated_tiny_coordinates_into_page_space() {
        let (x, y, d) = (0.1, 0.3, 1e-7);
        let from = [[x, y], [x + d, y], [x + d, y + 2.0 * d], [x, y + 2.0 * d]];
        let to = [[5.0, 10.0], [205.0, 10.0], [205.0, 310.0], [5.0, 310.0]];
        let map = Homography::from_points(from, to).unwrap();
        assert!(close(map.apply([x + d / 2.0, y + d]).unwrap(), [105.0, 160.0]));
    }

    #[test]
    fn collinear_or_non_finite_points_have_no_transform() {
        let to = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!(Homography::from_points([[0.0, 0.0], [1.0, 1.0], [2.0, 2.0], [3.0, 3.0]], to).is_none());
        assert!(Homography::from_points(to, [[0.0, 0.0], [1.0, 1.0], [2.75, 2.75], [3.0, 3.0]]).is_none());
        assert!(Homography::from_points(to, [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [0.0, 1.0]]).is_none());
        assert!(Homography::from_points([[0.0, 0.0]; 4], to).is_none());
        assert!(Homography::from_points([[f64::NAN, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], to).is_none());
        assert!(Homography::from_points([[f64::INFINITY, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], to).is_none());
    }

    #[test]
    fn corners_come_back_in_reading_order_whatever_the_input_order() {
        let tl = [10.0, 12.0];
        let tr = [200.0, 5.0];
        let br = [210.0, 300.0];
        let bl = [0.0, 290.0];
        for q in [[br, tl, bl, tr], [bl, br, tr, tl], [tl, tr, br, bl], [tl, bl, br, tr], [tr, bl, tl, br]] {
            assert_eq!(order_quad(q), Some([tl, tr, br, bl]), "{q:?}");
        }
    }

    #[test]
    fn concave_degenerate_or_non_finite_quads_are_refused() {
        // A dart: one corner inside the triangle of the other three.
        assert_eq!(order_quad([[0.0, 0.0], [100.0, 0.0], [20.0, 20.0], [0.0, 100.0]]), None);
        assert_eq!(order_quad([[0.0, 0.0], [50.0, 0.0], [100.0, 0.0], [0.0, 100.0]]), None);
        assert_eq!(order_quad([[0.0, 0.0], [100.0, 0.0], [100.0, 0.0], [0.0, 100.0]]), None);
        assert_eq!(order_quad([[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]]), None);
        assert_eq!(order_quad([[5.0, 5.0]; 4]), None);
        assert_eq!(order_quad([[f64::NAN, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]), None);
    }

    #[test]
    fn foreshortened_tilted_and_large_scale_quads_order_correctly() {
        // A landscape page photographed from below has a foreshortened top edge where
        // bl[0] + bl[1] (500) < tl[0] + tl[1] (550), yet tl is still top-left.
        let (tl, tr, br, bl) = ([250.0, 300.0], [550.0, 300.0], [800.0, 500.0], [0.0, 500.0]);
        assert_eq!(order_quad([br, tl, bl, tr]), Some([tl, tr, br, bl]));

        // A narrow portrait strip tilted counter-clockwise has tr[0] + tr[1] (90) < tl[0] + tl[1] (120),
        // yet tl is still top-left.
        let (tl, tr, br, bl) = ([20.0, 100.0], [80.0, 10.0], [140.0, 400.0], [80.0, 490.0]);
        assert_eq!(order_quad([tr, bl, tl, br]), Some([tl, tr, br, bl]));

        // A foreshortened portrait quad where bl sits at x = 0 and y = 60 while tl sits at [40, 0]
        // still orders [40, 0] as top-left.
        let (tl, tr, br, bl) = ([40.0, 0.0], [100.0, 10.0], [100.0, 200.0], [0.0, 60.0]);
        assert_eq!(order_quad([bl, br, tr, tl]), Some([tl, tr, br, bl]));

        // Large finite coordinates where `size * size` would overflow f64 still order cleanly.
        let s = 1e160;
        let (tl, tr, br, bl) = ([0.0, 0.0], [s, 0.0], [s, s], [0.0, s]);
        assert_eq!(order_quad([bl, tr, br, tl]), Some([tl, tr, br, bl]));
    }
}
