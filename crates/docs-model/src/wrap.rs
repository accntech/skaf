//! Outlines for tight and through text wrapping around Office drawings.

use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    sync::LazyLock,
};

use serde::{Deserialize, Deserializer, Serialize};

use crate::para::ShapeKind;

pub const WRAP_SPACE: i32 = 21_600;
pub const MAX_WRAP_POINTS: usize = 1_024;
pub const MAX_DERIVED_POINTS: usize = 64;
pub const ALPHA_GRID: usize = 48;

const MAX_COORD: i64 = 4 * WRAP_SPACE as i64;

type Point = (f32, f32);

/// An explicit outline in DrawingML wrap coordinates.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct WrapPolygon {
    pub edited: bool,
    #[serde(deserialize_with = "read_points")]
    pub points: Vec<[i32; 2]>,
}

fn coordinate(value: i64) -> i32 {
    value.clamp(-MAX_COORD, MAX_COORD) as i32
}

/// Native document input shares the import budget. Continue validating the
/// sequence after reaching capacity without retaining the discarded points.
fn read_points<'de, D: Deserializer<'de>>(decoder: D) -> Result<Vec<[i32; 2]>, D::Error> {
    crate::geometry_list::read_prefix(decoder, MAX_WRAP_POINTS, "wrap coordinate pairs", |point: [i32; 2]| {
        Some(point.map(|amount| coordinate(i64::from(amount))))
    })
}

impl WrapPolygon {
    pub fn new(edited: bool, points: impl IntoIterator<Item = (i64, i64)>) -> Option<Self> {
        let kept = points.into_iter().take(MAX_WRAP_POINTS).map(|(x, y)| [coordinate(x), coordinate(y)]).collect::<Vec<_>>();
        if kept.len() < 3 {
            return None;
        }
        Some(Self { edited, points: kept })
    }

    pub fn from_unit(edited: bool, pts: &[Point]) -> Option<Self> {
        let scaled = |value: f32| (value * WRAP_SPACE as f32).round() as i64;
        let usable = pts.iter().filter_map(|&(x, y)| {
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            Some((scaled(x), scaled(y)))
        });
        Self::new(edited, usable)
    }

    pub fn unit(&self) -> Vec<Point> {
        self.points[..self.points.len().min(MAX_WRAP_POINTS)]
            .iter()
            .map(|&[x, y]| (x as f32 / WRAP_SPACE as f32, y as f32 / WRAP_SPACE as f32))
            .collect()
    }
}

fn circle_at(angle: f32, radius: f32) -> Point {
    (0.5 + radius * angle.cos(), 0.5 + radius * angle.sin())
}

static ELLIPSE: LazyLock<[Point; 48]> = LazyLock::new(|| std::array::from_fn(|index| circle_at(index as f32 * TAU / 48.0, 0.5)));

static STAR: LazyLock<[Point; 10]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        let radius = if index % 2 == 0 { 0.5 } else { 0.2 };
        circle_at(PI * index as f32 / 5.0 - FRAC_PI_2, radius)
    })
});

static HEART: LazyLock<[Point; 40]> = LazyLock::new(|| {
    // The four cubic arcs follow the glyph clockwise from the top cleft.
    let control = [
        (0.5, 0.3),
        (0.5, 0.0),
        (0.0, 0.0),
        (0.0, 0.3),
        (0.0, 0.6),
        (0.4, 0.75),
        (0.5, 1.0),
        (0.6, 0.75),
        (1.0, 0.6),
        (1.0, 0.3),
        (1.0, 0.0),
        (0.5, 0.0),
        (0.5, 0.3),
    ];
    std::array::from_fn(|sample| {
        let start = 3 * (sample / 10);
        let t = (sample % 10) as f32 / 10.0;
        let u = 1.0 - t;
        let terms = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        let [a, b, c, d] = [control[start], control[start + 1], control[start + 2], control[start + 3]];
        (terms[0] * a.0 + terms[1] * b.0 + terms[2] * c.0 + terms[3] * d.0, terms[0] * a.1 + terms[1] * b.1 + terms[2] * c.1 + terms[3] * d.1)
    })
});

static QUARTERS: LazyLock<[Point; 28]> = LazyLock::new(|| {
    let starts = [0.0, FRAC_PI_2, PI, PI + FRAC_PI_2];
    std::array::from_fn(|sample| {
        let angle = starts[sample / 7] + FRAC_PI_2 * (sample % 7) as f32 / 6.0;
        (angle.cos(), angle.sin())
    })
});

fn rounded(w: f32, h: f32, corner: Option<u32>) -> Vec<Point> {
    let radius = crate::connector::corner_radius(corner, w, h);
    let (rx, ry) = if w > 0.0 && h > 0.0 { (radius / w, radius / h) } else { (0.0, 0.0) };
    let centers = [(1.0 - rx, 1.0 - ry), (rx, 1.0 - ry), (rx, ry), (1.0 - rx, ry)];
    QUARTERS
        .iter()
        .enumerate()
        .map(|(index, &(x, y))| {
            let (cx, cy) = centers[index / 7];
            (cx + rx * x, cy + ry * y)
        })
        .collect()
}

fn outline_dimension(value: f32) -> f32 {
    skaf_docs_geom::finite(value).clamp(0.0, 1_000_000.0)
}

/// Return the preset outline in fractions of the unrotated frame.
pub fn shape_outline(kind: ShapeKind, w: f32, h: f32, corner: Option<u32>) -> Option<Vec<Point>> {
    use ShapeKind::*;
    match kind {
        Rectangle | TextBox | Line | Freeform | Frame | StraightConnector | ElbowConnector | CurvedConnector => None,
        Ellipse | FlowchartOr => Some(ELLIPSE.to_vec()),
        RoundedRectangle => Some(rounded(outline_dimension(w), outline_dimension(h), corner)),
        Triangle => Some(vec![(0.5, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        RightTriangle => Some(vec![(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)]),
        Diamond => Some(vec![(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)]),
        Arrow | ArrowLeft | ArrowUp | ArrowDown => Some(arrow_outline(kind, outline_dimension(w), outline_dimension(h))),
        Star => Some(STAR.to_vec()),
        Heart => Some(HEART.to_vec()),
    }
}

/// Return a block arrow outline with the tip facing in the requested direction.
pub fn arrow_outline(kind: ShapeKind, w: f32, h: f32) -> Vec<Point> {
    let transpose = matches!(kind, ShapeKind::ArrowUp | ShapeKind::ArrowDown);
    let mirrored = matches!(kind, ShapeKind::ArrowLeft | ShapeKind::ArrowUp);
    let (length, breadth) = if transpose { (h, w) } else { (w, h) };
    let neck = if length > 0.0 { 1.0 - (breadth * 0.5 / length).min(1.0) } else { 0.5 };
    let longitudinal = [0.0, neck, neck, 1.0, neck, neck, 0.0];
    let crosswise = [0.3, 0.3, 0.0, 0.5, 1.0, 0.7, 0.7];
    longitudinal
        .into_iter()
        .zip(crosswise)
        .map(|(along, across)| {
            let along = if mirrored { 1.0 - along } else { along };
            if transpose { (across, along) } else { (along, across) }
        })
        .collect()
}

type GridPoint = (i32, i32);
const GRID_MAX: usize = 1_024;
const UNSEEN: [u16; 2] = [u16::MAX, 0];

/// Return the convex hull of opaque cells. A grid covering its bounding rectangle,
/// or a fully transparent grid, lets the caller use the original rectangular frame.
pub fn alpha_outline(gw: usize, gh: usize, opaque: impl Fn(usize, usize) -> bool) -> Option<Vec<Point>> {
    let width = gw.clamp(1, GRID_MAX);
    let height = gh.clamp(1, GRID_MAX);
    // A hull needs only the lowest and highest occupied points at any x coordinate.
    // Indexing the integer columns removes the sort and dedup pass on cell corners.
    let mut small = [UNSEEN; ALPHA_GRID + 1];
    let mut large;
    let columns = if width <= ALPHA_GRID {
        &mut small[..=width]
    } else {
        large = vec![UNSEEN; width + 1];
        &mut large
    };
    let mut has_pixels = false;
    let mut frame = true;
    for y in 0..height {
        let Some(first) = (0..width).find(|&x| opaque(x, y)) else {
            frame = false;
            continue;
        };
        let last = (first..width).rfind(|&x| opaque(x, y)).unwrap_or(first) + 1;
        for x in [first, last] {
            let [top, bottom] = &mut columns[x];
            *top = (*top).min(y as u16);
            *bottom = (y + 1) as u16;
        }
        has_pixels = true;
        frame &= first == 0 && last == width;
    }
    if frame || !has_pixels {
        return None;
    }
    let corners = columns
        .iter()
        .enumerate()
        .filter(|&(_, &column)| column != UNSEEN)
        .flat_map(|(x, &[top, bottom])| [(x as i32, i32::from(top)), (x as i32, i32::from(bottom))]);
    let mut hull = Vec::with_capacity(MAX_DERIVED_POINTS);
    add_hull_side(&mut hull, corners.clone());
    add_hull_side(&mut hull, corners.rev());
    if hull.len() < 3 {
        return None;
    }
    while hull.len() > MAX_DERIVED_POINTS {
        let count = hull.len();
        let around = |i| area(hull[(i + count - 1) % count], hull[i], hull[(i + 1) % count]).abs();
        let index = (0..count).min_by_key(|&i| around(i)).unwrap_or_default();
        hull.remove(index);
    }
    Some(hull.into_iter().map(|(x, y)| (x as f32 / width as f32, y as f32 / height as f32)).collect())
}

fn area((ax, ay): GridPoint, (bx, by): GridPoint, (cx, cy): GridPoint) -> i32 {
    // Grid coordinates are at most 1024, so the products fit i32.
    (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
}

fn add_hull_side(hull: &mut Vec<GridPoint>, corners: impl Iterator<Item = GridPoint>) {
    let min = hull.len() + 2;
    for candidate in corners {
        while hull.len() >= min {
            let end = hull.len();
            if area(hull[end - 2], hull[end - 1], candidate) > 0 {
                break;
            }
            hull.truncate(end - 1);
        }
        hull.push(candidate);
    }
    // The start of the next side accounts for the shared endpoint.
    hull.pop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_polygon_caps_coordinates_and_uses_only_valid_unit_points() {
        assert!(WrapPolygon::new(false, [(0, 0), (2, 2)]).is_none());
        let outline = WrapPolygon::new(true, (0..2_000).map(|x| (x, i64::MIN))).unwrap();
        assert_eq!(outline.points.len(), MAX_WRAP_POINTS);
        assert!(outline.points.iter().all(|point| i64::from(point[1]) == -MAX_COORD));
        let triangle = WrapPolygon::from_unit(false, &[(0.0, 0.0), (f32::INFINITY, 0.0), (1.0, 0.0), (0.5, 1.0)]).unwrap();
        assert_eq!(triangle.unit(), [(0.0, 0.0), (1.0, 0.0), (0.5, 1.0)]);
    }

    #[test]
    fn saved_wrap_record_has_the_same_point_limit_as_import() {
        let points = vec![[i32::MIN, i32::MAX]; MAX_WRAP_POINTS + 1];
        let input = serde_json::json!({"edited":true,"points":points});
        let decoded: WrapPolygon = serde_json::from_value(input).unwrap();
        assert_eq!(decoded, WrapPolygon::new(true, points.into_iter().map(|[x, y]| (i64::from(x), i64::from(y)))).unwrap());
        assert_eq!(decoded.unit()[0], (-4.0, 4.0));
        assert_eq!(serde_json::from_str::<WrapPolygon>("{}").unwrap(), WrapPolygon::default());
        assert!(serde_json::from_str::<WrapPolygon>(r#"{"points":[[1,2,3]]}"#).is_err());
    }

    #[test]
    fn preset_wrap_polygons_stay_inside_the_shape_and_follow_arrow_tips() {
        use ShapeKind::*;
        for kind in [Ellipse, RoundedRectangle, Triangle, RightTriangle, Diamond, Arrow, ArrowLeft, ArrowUp, ArrowDown, Star, Heart] {
            for (w, h) in [(100.0, 50.0), (0.0, 0.0), (f32::NAN, 10.0)] {
                for corner in [None, Some(0), Some(3_565), Some(u32::MAX)] {
                    let polygon = shape_outline(kind, w, h, corner).unwrap();
                    assert!((3..=MAX_DERIVED_POINTS).contains(&polygon.len()), "{kind:?}");
                    assert!(polygon.into_iter().all(|(x, y)| (-0.001..=1.001).contains(&x) && (-0.001..=1.001).contains(&y)), "{kind:?}");
                }
            }
        }
        assert!(shape_outline(Rectangle, 100.0, 50.0, None).is_none());
        for (kind, tip) in [(Arrow, (1.0, 0.5)), (ArrowLeft, (0.0, 0.5)), (ArrowUp, (0.5, 0.0)), (ArrowDown, (0.5, 1.0))] {
            assert_eq!(arrow_outline(kind, 100.0, 50.0)[3], tip);
        }
        let square = shape_outline(RoundedRectangle, 100.0, 50.0, Some(0)).unwrap()[6];
        assert_eq!(square, (1.0, 1.0));
        let standard = shape_outline(RoundedRectangle, 100.0, 50.0, None).unwrap()[6];
        assert!((standard.0 - 0.916_665).abs() < 0.0001);
    }

    #[test]
    fn alpha_hull_is_bounded_and_uses_the_rectangle_fallback() {
        assert!(alpha_outline(48, 48, |_, _| true).is_none());
        assert!(alpha_outline(48, 48, |_, _| false).is_none());
        assert_eq!(
            alpha_outline(3, 3, |x, y| x == 1 && y == 1).unwrap(),
            [(1.0 / 3.0, 1.0 / 3.0), (2.0 / 3.0, 1.0 / 3.0), (2.0 / 3.0, 2.0 / 3.0), (1.0 / 3.0, 2.0 / 3.0)]
        );
        let circle = |x: usize, y: usize| (x as f32 + 0.5 - 10.0).powi(2) + (y as f32 + 0.5 - 10.0).powi(2) < 64.0;
        let points = alpha_outline(20, 20, circle).unwrap();
        assert!((8..=MAX_DERIVED_POINTS).contains(&points.len()));
        assert!(points.iter().all(|(x, y)| (0.05..=0.95).contains(x) && (0.05..=0.95).contains(y)));
        let disk = |x: usize, y: usize| (x as i32 - 512).pow(2) + (y as i32 - 512).pow(2) < 250_000;
        assert!(alpha_outline(1_024, 1_024, disk).unwrap().len() <= MAX_DERIVED_POINTS);
    }
}
