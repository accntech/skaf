//! Local coordinates for point-based shapes and ink strokes.

use crate::{graphic::PathSeg, props::Rgb};
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;

pub const MAX_POINTS: usize = 5_000;
pub const MAX_PATHS: usize = 256;
pub const MAX_CURVE_SEGMENTS: usize = 65_536;
pub const MAX_INK_PER_PAGE: usize = 2_000;
const MAX_COORD: f32 = 1_000_000.0;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum InkTool {
    #[default]
    #[serde(rename = "pen")]
    Pen,
    #[serde(rename = "pencil")]
    Pencil,
    #[serde(rename = "highlighter")]
    Highlighter,
}

impl InkTool {
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Pen, Self::Pencil, Self::Highlighter].into_iter().find(|tool| name.eq_ignore_ascii_case(tool.name()))
    }

    pub fn name(self) -> &'static str {
        self.settings().0
    }
    pub fn default_color(self) -> Rgb {
        self.settings().1
    }
    pub fn default_width(self) -> f32 {
        self.settings().2
    }
    pub fn alpha(self) -> f32 {
        self.settings().3
    }

    fn settings(self) -> (&'static str, Rgb, f32, f32) {
        match self {
            Self::Pen => ("pen", Rgb::BLACK, 1.5, 1.0),
            Self::Pencil => ("pencil", Rgb(89, 89, 89), 1.0, 0.85),
            Self::Highlighter => ("highlighter", Rgb(255, 255, 0), 12.0, 0.5),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct FreePath {
    #[serde(deserialize_with = "read_free_points")]
    pub pts: Vec<[f32; 2]>,
    pub closed: bool,
}

/// The frame scales the path coordinates from the stored width and height.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Freeform {
    pub w: f32,
    pub h: f32,
    #[serde(deserialize_with = "read_free_paths")]
    pub paths: Vec<FreePath>,
    /// A single filled path can contain many subpaths and cubic outlines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curves: Option<Arc<Vec<PathSeg>>>,
    pub alpha: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ink: Option<InkTool>,
    /// Stroke sequence for replay. An absent value uses document order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
}

impl Default for Freeform {
    fn default() -> Self {
        Self::empty([0.0; 2])
    }
}

impl Freeform {
    fn empty([w, h]: [f32; 2]) -> Self {
        Self { w, h, paths: Vec::new(), curves: None, alpha: 1.0, ink: None, order: None }
    }
}

fn usable_point([x, y]: [f32; 2]) -> Option<[f32; 2]> {
    (x.is_finite() && y.is_finite()).then(|| [x.clamp(-MAX_COORD, MAX_COORD), y.clamp(-MAX_COORD, MAX_COORD)])
}

fn read_free_points<'de, D: Deserializer<'de>>(decoder: D) -> Result<Vec<[f32; 2]>, D::Error> {
    crate::geometry_list::read_prefix(decoder, MAX_POINTS, "freehand vertices", usable_point)
}

fn read_free_paths<'de, D: Deserializer<'de>>(decoder: D) -> Result<Vec<FreePath>, D::Error> {
    crate::geometry_list::read_prefix(decoder, MAX_PATHS, "freehand contours", Some)
}

impl FreePath {
    /// Compact into the original allocation, stopping when the output is full.
    fn limit(&mut self) {
        let mut kept = 0;
        for index in 0..self.pts.len() {
            if let Some(point) = usable_point(self.pts[index]) {
                self.pts[kept] = point;
                kept += 1;
                if kept == MAX_POINTS {
                    break;
                }
            }
        }
        self.pts.truncate(kept);
        if self.pts.capacity() > MAX_POINTS * 2 {
            self.pts.shrink_to_fit();
        }
    }
}

struct Placement {
    origin: [f32; 2],
    factor: [f32; 2],
}

impl Placement {
    fn new(origin: [f32; 2], frame: [f32; 2], space: [f32; 2]) -> Self {
        let factor = std::array::from_fn(|axis| {
            if space[axis] > 0.0 {
                let scale = frame[axis] / space[axis];
                if scale.is_finite() {
                    return scale;
                }
            }
            1.0
        });
        Self { origin, factor }
    }

    fn point(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [left, top] = self.origin;
        let [sx, sy] = self.factor;
        [left + x * sx, top + y * sy]
    }
}

fn valid_size(value: f32) -> f32 {
    if value.is_finite() { value.clamp(-MAX_COORD, MAX_COORD).max(0.0) } else { 0.0 }
}

impl Freeform {
    pub fn curve(w: f32, h: f32, segments: Vec<PathSeg>) -> Option<Self> {
        if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) || !valid_curve(&segments) {
            return None;
        }
        Some(Self { curves: Some(Arc::new(segments)), ..Self::empty([w, h]) })
    }

    pub fn placed_curve(&self, origin: [f32; 2], frame: [f32; 2]) -> Option<Vec<PathSeg>> {
        let segments = self.curves.as_deref()?;
        if segments.len() > MAX_CURVE_SEGMENTS {
            return None;
        }
        let transform = Placement::new(origin, frame, [self.w, self.h]);
        Some(
            segments
                .iter()
                .map(|&segment| match segment {
                    PathSeg::Move(x, y) => {
                        let [x, y] = transform.point([x, y]);
                        PathSeg::Move(x, y)
                    }
                    PathSeg::Line(x, y) => {
                        let [x, y] = transform.point([x, y]);
                        PathSeg::Line(x, y)
                    }
                    PathSeg::Cubic(x, y, u, v, a, b) => {
                        let [x, y] = transform.point([x, y]);
                        let [u, v] = transform.point([u, v]);
                        let [a, b] = transform.point([a, b]);
                        PathSeg::Cubic(x, y, u, v, a, b)
                    }
                    PathSeg::Close => PathSeg::Close,
                })
                .collect(),
        )
    }

    pub fn ink(tool: InkTool, w: f32, h: f32, pts: Vec<[f32; 2]>) -> Self {
        let mut stroke = FreePath { pts, closed: false };
        stroke.limit();
        let paths = if stroke.pts.is_empty() { Vec::new() } else { vec![stroke] };
        Self { w: valid_size(w), h: valid_size(h), paths, alpha: tool.alpha(), ink: Some(tool), curves: None, order: None }
    }

    pub fn sanitized(mut self) -> Self {
        self.w = valid_size(self.w);
        self.h = valid_size(self.h);
        self.alpha = if self.alpha.is_finite() { self.alpha.clamp(0.0, 1.0) } else { 1.0 };
        if self.curves.as_deref().is_some_and(|curve| self.ink.is_some() || !valid_curve(curve)) {
            self.curves = None;
        }
        self.paths.truncate(MAX_PATHS);
        self.paths.retain_mut(|path| {
            path.limit();
            !path.pts.is_empty()
        });
        if self.paths.capacity() > MAX_PATHS * 2 {
            self.paths.shrink_to_fit();
        }
        self
    }

    pub fn is_ink(&self) -> bool {
        self.ink.is_some()
    }

    /// Materialize the path geometry in page coordinates for a renderer.
    pub fn placed(&self, x: f32, y: f32, fw: f32, fh: f32) -> Vec<(Vec<[f32; 2]>, bool)> {
        let placement = Placement::new([x, y], [fw, fh], [self.w, self.h]);
        self.paths
            .iter()
            .take(MAX_PATHS)
            .map(|path| {
                let points = path.pts.iter().take(MAX_POINTS).map(|&point| placement.point(point)).collect();
                (points, path.closed)
            })
            .collect()
    }

    /// Distance to the nearest piece of stroke, including an isolated point.
    pub fn distance(&self, x: f32, y: f32, fw: f32, fh: f32, px: f32, py: f32) -> Option<f32> {
        let placement = Placement::new([x, y], [fw, fh], [self.w, self.h]);
        let target = [px, py];
        let mut nearest = f32::INFINITY;
        for path in self.paths.iter().take(MAX_PATHS) {
            let length = path.pts.len().min(MAX_POINTS);
            let points = &path.pts[..length];
            let Some((&start, rest)) = points.split_first() else { continue };
            let first = placement.point(start);
            let mut last = first;
            if rest.is_empty() {
                nearest = nearest.min(segment_distance_squared(first, first, target));
                continue;
            }
            for &point in rest {
                let current = placement.point(point);
                nearest = nearest.min(segment_distance_squared(last, current, target));
                last = current;
                if nearest == 0.0 {
                    return Some(0.0);
                }
            }
            if path.closed && length > 2 {
                nearest = nearest.min(segment_distance_squared(last, first, target));
            }
        }
        nearest.is_finite().then(|| nearest.sqrt())
    }
}

fn valid_curve(segments: &[PathSeg]) -> bool {
    if !(2..=MAX_CURVE_SEGMENTS).contains(&segments.len()) {
        return false;
    }
    let coordinate = |v: f32| (-MAX_COORD..=MAX_COORD).contains(&v);
    let mut active = false;
    let mut drawn = false;
    for segment in segments {
        match *segment {
            PathSeg::Move(x, y) if coordinate(x) && coordinate(y) => active = true,
            PathSeg::Line(x, y) if active && coordinate(x) && coordinate(y) => drawn = true,
            PathSeg::Cubic(x, y, u, v, a, b) if active && [x, y, u, v, a, b].into_iter().all(coordinate) => drawn = true,
            PathSeg::Close if active => active = false,
            _ => return false,
        }
    }
    drawn
}

fn segment_distance_squared([ax, ay]: [f32; 2], [bx, by]: [f32; 2], [x, y]: [f32; 2]) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let length = dx * dx + dy * dy;
    let projection = if length > 0.0 { (((x - ax) * dx + (y - ay) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    let off_x = x - (ax + projection * dx);
    let off_y = y - (ay + projection * dy);
    off_x.powi(2) + off_y.powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_point_sequences_follow_the_freehand_limits() {
        let mut points = vec![[2.0 * MAX_COORD, -2.0 * MAX_COORD]; MAX_POINTS + 1];
        points[0] = [1.25, 2.5];
        let shape: Freeform = serde_json::from_value(serde_json::json!({
            "paths": [{"pts": points, "closed": true}]
        }))
        .unwrap();
        assert_eq!(shape.paths[0].pts.len(), MAX_POINTS);
        assert_eq!(&shape.paths[0].pts[..2], &[[1.25, 2.5], [MAX_COORD, -MAX_COORD]]);
        assert!(shape.paths[0].closed);
        let paths = vec![serde_json::json!({"pts": [[1,2]]}); MAX_PATHS + 1];
        let shape: Freeform = serde_json::from_value(serde_json::json!({"paths": paths})).unwrap();
        assert_eq!(shape.paths.len(), MAX_PATHS);
        assert_eq!(shape.paths.last().unwrap().pts, [[1.0, 2.0]]);
        assert_eq!(serde_json::from_str::<Freeform>("{}").unwrap(), Freeform::default());
    }

    #[test]
    fn discards_invalid_points_before_taking_the_coordinate_budget() {
        let mut pts = vec![[f32::NAN, 1.0], [f32::INFINITY, 0.0], [1.0, 2.0], [1e30, -1e30]];
        pts.extend(std::iter::repeat_n([3.0, 3.0], MAX_POINTS * 3));
        let shape = Freeform { w: f32::NAN, h: -4.0, alpha: 7.0, paths: vec![FreePath { pts, closed: false }], ..Freeform::default() }.sanitized();
        assert_eq!((shape.w, shape.h, shape.alpha), (0.0, 0.0, 1.0));
        assert_eq!(&shape.paths[0].pts[..2], &[[1.0, 2.0], [MAX_COORD, -MAX_COORD]]);
        assert_eq!(shape.paths[0].pts.len(), MAX_POINTS);
        assert!(shape.paths[0].pts.capacity() <= MAX_POINTS * 2);
    }

    #[test]
    fn distance_uses_the_placed_segments_and_closing_edge() {
        let stroke = Freeform::ink(InkTool::Pen, 10.0, 10.0, vec![[0.0, 0.0], [10.0, 0.0]]);
        assert_eq!(stroke.distance(100.0, 100.0, 20.0, 20.0, 110.0, 103.0), Some(3.0));
        assert_eq!(stroke.placed(100.0, 100.0, 20.0, 20.0), vec![(vec![[100.0, 100.0], [120.0, 100.0]], false)]);
        let mut outline =
            Freeform { paths: vec![FreePath { pts: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], closed: true }], ..Freeform::default() };
        assert_eq!(outline.distance(0.0, 0.0, 100.0, 100.0, 5.0, 5.0), Some(0.0));
        outline.paths[0].closed = false;
        assert_eq!(outline.distance(0.0, 0.0, 100.0, 100.0, 5.0, 5.0), Some(5.0));
        assert_eq!(Freeform::default().distance(0.0, 0.0, 1.0, 1.0, 0.0, 0.0), None);
    }

    #[test]
    fn earlier_ink_geometry_preserves_order_and_wire_values() {
        let stored = r#"{"w":50.0,"h":70.0,"paths":[{"pts":[[1.0,2.0]],"closed":false}],"alpha":0.5,"ink":"highlighter","order":3}"#;
        let parsed: Freeform = serde_json::from_str(stored).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), stored);
        assert!(parsed.is_ink());
        assert_eq!(InkTool::parse("HiGhLiGhTeR"), parsed.ink);
        assert_eq!(InkTool::parse("pen"), Some(InkTool::Pen));
        assert_eq!(InkTool::parse("PENCIL"), Some(InkTool::Pencil));
        assert_eq!(InkTool::parse(" pen"), None);
    }
}
