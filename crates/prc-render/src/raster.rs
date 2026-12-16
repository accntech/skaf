//! Convert view coordinates to pixels and composite depth-tested triangles.

use crate::render::{Camera, Projection, RenderError};
use crate::vec3::{length, sub};

pub(crate) type ViewCorner = [f64; 6];

#[derive(Debug, Clone, Copy)]
pub(crate) struct Corner {
    pub(crate) at: [f64; 3],
    pub(crate) shade: [f64; 3],
}

const NEAR_DISTANCE_SCALE: f64 = 0.0001;

pub(crate) enum View {
    Perspective { focal: f64, aspect: f64, near: f64 },
    Orthographic { half_height: f64, aspect: f64 },
}

impl View {
    pub(crate) fn new(camera: &Camera, aspect: f64) -> Result<Self, RenderError> {
        match camera.projection {
            Projection::Perspective { fov_y } if fov_y > 0.0 && fov_y < 180.0 => {
                let focal = (fov_y.to_radians() * 0.5).tan().recip();
                let near = length(sub(camera.target, camera.eye)) * NEAR_DISTANCE_SCALE;
                if !focal.is_finite() || !near.is_finite() {
                    return Err(RenderError::Camera("the perspective scale is out of range"));
                }
                Ok(Self::Perspective { focal, aspect, near: near.max(f64::MIN_POSITIVE) })
            }
            Projection::Orthographic { height } if height.is_finite() && height > 0.0 => Ok(Self::Orthographic { half_height: height * 0.5, aspect }),
            _ => Err(RenderError::Camera("the projection is outside its valid range")),
        }
    }

    pub(crate) fn clip<'a>(&self, tri: [ViewCorner; 3], out: &'a mut [ViewCorner; 4]) -> &'a [ViewCorner] {
        let Self::Perspective { near, .. } = *self else {
            out[..3].copy_from_slice(&tri);
            return &out[..3];
        };
        let mut written = 0;
        for i in 0..3 {
            let a = tri[i];
            let b = tri[(i + 1) % 3];
            let a_visible = a[2] >= near;
            if a_visible {
                out[written] = a;
                written += 1;
            }
            if a_visible != (b[2] >= near) {
                // Interpolate from the lower depth in both winding directions.
                // Adjacent faces therefore get the exact same cut position.
                let (low, high) = if a_visible { (b, a) } else { (a, b) };
                let mut t = (near - low[2]) / (high[2] - low[2]);
                if !t.is_finite() || (high[2] - low[2]).is_infinite() {
                    t = (near * 0.5 - low[2] * 0.5) / (high[2] * 0.5 - low[2] * 0.5);
                }
                let mut vertex = std::array::from_fn(|j| (1.0 - t) * low[j] + t * high[j]);
                vertex[2] = near;
                out[written] = vertex;
                written += 1;
            }
        }
        &out[..written]
    }

    pub(crate) fn project(&self, [x, y, z, r, g, b]: ViewCorner, width: u32, height: u32) -> Corner {
        let (u, v, depth) = match *self {
            Self::Perspective { focal, aspect, .. } => (x / z / aspect * focal, y / z * focal, z.recip()),
            Self::Orthographic { half_height, aspect } => (x / half_height / aspect, y / half_height, -z),
        };
        let at = [f64::from(width) * (0.5 + u * 0.5), f64::from(height) * (0.5 - v * 0.5), depth];
        Corner { at, shade: [r, g, b] }
    }
}

/// Precompute the direction and canonical anchor of each edge. Sampling
/// via this form avoids recomputing three determinants and three divisions
/// per pixel. Both sides of a shared edge evaluate the same expression.
#[derive(Clone, Copy)]
struct Line {
    anchor: [f64; 2],
    dx: f64,
    dy: f64,
    direction: f64,
    owns_boundary: bool,
}

impl Line {
    fn from(a: [f64; 3], b: [f64; 3], winding: f64) -> Self {
        let ((x, y), (u, v)) = ((a[0], a[1]), (b[0], b[1]));
        let forward = (x, y) <= (u, v);
        let (anchor, end, direction) = if forward { ([x, y], [u, v], winding) } else { ([u, v], [x, y], -winding) };
        let [dx, dy] = [end[0] - anchor[0], end[1] - anchor[1]];
        let gradient_x = -dy * direction;
        let owns_boundary = gradient_x > 0.0 || (gradient_x == 0.0 && dx * direction > 0.0);
        Self { anchor, dx, dy, direction, owns_boundary }
    }

    fn row(&self, y: f64) -> f64 {
        self.dx * (y - self.anchor[1])
    }

    fn value(&self, x: f64, row: f64) -> f64 {
        (row - self.dy * (x - self.anchor[0])) * self.direction
    }
}

pub(crate) fn edge(a: [f64; 3], b: [f64; 3], p: [f64; 3]) -> f64 {
    let line = Line::from(a, b, 1.0);
    line.value(p[0], line.row(p[1]))
}

pub(crate) struct Target<'b> {
    pub(crate) perspective: bool,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: &'b mut [u8],
    pub(crate) depth: &'b mut [f64],
    pub(crate) work: u64,
}

impl Target<'_> {
    pub(crate) fn fill(&mut self, corners: [Corner; 3], colour: [u8; 4]) -> Result<(), RenderError> {
        let [a, b, c] = corners.map(|p| p.at);
        let area = edge(a, b, c);
        if !area.is_finite() || area.abs() < 1e-12 || ![a, b, c].iter().flatten().all(|d| d.is_finite()) {
            return Ok(());
        }
        let Some((x0, x1)) = limits([a[0], b[0], c[0]], self.width) else { return Ok(()) };
        let Some((y0, y1)) = limits([a[1], b[1], c[1]], self.height) else { return Ok(()) };
        let samples = (u64::from(x1 - x0) + 1) * (u64::from(y1 - y0) + 1);
        self.work = self.work.checked_sub(samples).ok_or(RenderError::TooMuchWork)?;
        let winding = area.signum();
        let lines = [Line::from(b, c, winding), Line::from(c, a, winding), Line::from(a, b, winding)];
        let scale = area.abs().recip();
        let flat = corners[0].shade == corners[1].shade && corners[1].shade == corners[2].shade;
        let depths = [a[2], b[2], c[2]];
        let shades = corners.map(|v| v.shade);
        let colours = self.rgba.as_chunks_mut::<4>().0;
        for row in y0..=y1 {
            let y = f64::from(row) + 0.5;
            let biases = lines.map(|line| line.row(y));
            let Some(start) = pixel_index(self.width, x0, row) else { continue };
            let count = (x1 - x0) as usize + 1;
            let Some(end) = start.checked_add(count) else { continue };
            let (Some(depth), Some(rgba)) = (self.depth.get_mut(start..end), colours.get_mut(start..end)) else { continue };
            for (i, (dst_depth, dst)) in depth.iter_mut().zip(rgba.iter_mut()).enumerate() {
                let x = f64::from(x0) + i as f64 + 0.5;
                let values: [f64; 3] = std::array::from_fn(|j| lines[j].value(x, biases[j]));
                if values.iter().zip(&lines).any(|(&v, line)| !(v > 0.0 || (v == 0.0 && line.owns_boundary))) {
                    continue;
                }
                let mut weights = values.map(|value| value * scale);
                let key = mix(weights, depths);
                if !key.is_finite() || key <= *dst_depth {
                    continue;
                }
                let light = if flat {
                    shades[0]
                } else {
                    if self.perspective && key > 0.0 {
                        for (w, depth) in weights.iter_mut().zip(depths) {
                            *w *= depth / key;
                        }
                    }
                    std::array::from_fn(|c| mix(weights, shades.map(|v| v[c])))
                };
                let mut source = colour;
                for i in 0..3 {
                    source[i] = channel(f64::from(colour[i]) * light[i]);
                }
                if source[3] == 255 {
                    *dst_depth = key;
                    *dst = source;
                } else {
                    over(dst, source);
                }
            }
        }
        Ok(())
    }
}

fn mix(weights: [f64; 3], values: [f64; 3]) -> f64 {
    weights[0] * values[0] + weights[1] * values[1] + weights[2] * values[2]
}

fn limits(points: [f64; 3], extent: u32) -> Option<(u32, u32)> {
    let low = points.into_iter().reduce(f64::min)?.floor().max(0.0);
    let high = points.into_iter().reduce(f64::max)?.ceil().min(f64::from(extent) - 1.0);
    (high >= low).then_some((low as u32, high as u32))
}

fn over(dst: &mut [u8; 4], src: [u8; 4]) {
    let foreground = f64::from(src[3]);
    let background = f64::from(dst[3]) * (255.0 - foreground) / 255.0;
    let alpha = foreground + background;
    if alpha > 0.0 {
        for i in 0..3 {
            dst[i] = channel((foreground * f64::from(src[i]) + background * f64::from(dst[i])) / alpha);
        }
        dst[3] = channel(alpha);
    }
}

pub(crate) fn pixel_index(width: u32, x: u32, y: u32) -> Option<usize> {
    usize::try_from(u64::from(width) * u64::from(y) + u64::from(x)).ok()
}

pub(crate) fn channel(v: f64) -> u8 {
    // Rust saturates rounded float-to-integer casts and gives zero for NaN.
    v.round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_seen_from_either_triangle_is_exactly_negated() {
        // So no pixel centre on a shared edge is rejected by both.
        let vals = [0.1, 0.7, 1.3, 2.9, 3.3, 5.5];
        for (a, b, p) in [([0.1, 0.1], [0.7, 0.7], [0.1, 2.9]), ([5.5, 0.7], [1.3, 3.3], [2.9, 0.1])]
            .into_iter()
            .chain(vals.iter().map(|&v| ([v, 0.1], [0.7, v], [v, v])))
        {
            let [a, b, p] = [a, b, p].map(|[x, y]| [x, y, 0.0]);
            assert_eq!(edge(a, b, p), -edge(b, a, p), "{a:?} {b:?} {p:?}");
        }
    }

    #[test]
    fn pixel_indices_and_channels_never_overflow() {
        assert_eq!(pixel_index(10, 3, 2), Some(23));
        assert_eq!(channel(f64::NAN), 0);
        assert_eq!(channel(1e300), 255);
        assert_eq!(channel(-4.0), 0);
        assert_eq!(channel(127.5), 128);
    }

    #[test]
    fn a_shared_edge_is_cut_at_the_same_point_from_either_triangle() {
        // Cutting this edge from P towards Q and from Q towards P rounds differently.
        let view = View::Perspective { focal: 1.0, aspect: 1.0, near: 0.5 };
        let (p, q) = ([0.1, 0.1, 0.2, 1.0, 1.0, 1.0], [0.7, 0.2, 1.6, 1.0, 1.0, 1.0]);
        let (mut one_corners, mut other_corners) = ([[0.0; 6]; 4], [[0.0; 6]; 4]);
        let one = view.clip([p, q, [0.0, 3.0, 2.0, 1.0, 1.0, 1.0]], &mut one_corners);
        let other = view.clip([q, p, [3.0, 0.0, 2.0, 1.0, 1.0, 1.0]], &mut other_corners);
        let shared = one.iter().filter(|a| other.iter().any(|b| a[..3] == b[..3])).count();
        assert_eq!(shared, 2, "Q and the cut on PQ: {one:?} {other:?}");
    }

    fn corner(x: f64, y: f64, key: f64, shade: f64) -> Corner {
        Corner { at: [x, y, key], shade: [shade; 3] }
    }

    #[test]
    fn a_pixel_on_an_edge_two_triangles_share_is_blended_once() {
        let (mut rgba, mut depth) = (vec![0; 64], vec![f64::NEG_INFINITY; 16]);
        let mut t = Target { perspective: false, width: 4, height: 4, rgba: &mut rgba, depth: &mut depth, work: u64::MAX };
        let [a, b, c, d] = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)].map(|(x, y)| corner(x, y, 1.0, 1.0));
        t.fill([a, b, c], [255, 0, 0, 128]).unwrap();
        t.fill([a, c, d], [255, 0, 0, 128]).unwrap();
        // The diagonal runs through four pixel centres; each must look like the rest.
        for px in rgba.chunks(4) {
            assert_eq!(px, [255, 0, 0, 128]);
        }
    }

    #[test]
    fn a_perspective_shade_is_interpolated_on_the_surface_not_the_screen() {
        let (mut rgba, mut depth) = (vec![0; 64], vec![f64::NEG_INFINITY; 16]);
        let mut t = Target { perspective: true, width: 4, height: 4, rgba: &mut rgba, depth: &mut depth, work: u64::MAX };
        // The x = 4 corner is three times as far away as the others, and the only lit one.
        t.fill([corner(0.0, 0.0, 1.0, 0.0), corner(4.0, 0.0, 1.0 / 3.0, 1.0), corner(0.0, 4.0, 1.0, 0.0)], [240, 240, 240, 255]).unwrap();
        // At screen (1.5, 0.5) the weights are 0.5, 0.375, 0.125: on the surface the far corner
        // counts 0.125 / 0.75 = 1/6, where on the screen it would count 0.375.
        assert_eq!(rgba.get(4..8), Some(&[40, 40, 40, 255][..]));
    }

    #[test]
    fn fills_stop_when_the_work_allowance_is_spent() {
        let (mut rgba, mut depth) = (vec![0; 64], vec![f64::NEG_INFINITY; 16]);
        // Each fill's box is the whole 4x4 image: 16 pixel centres.
        let mut t = Target { perspective: false, width: 4, height: 4, rgba: &mut rgba, depth: &mut depth, work: 40 };
        let tri = [corner(0.0, 0.0, 1.0, 1.0), corner(4.0, 0.0, 1.0, 1.0), corner(0.0, 4.0, 1.0, 1.0)];
        assert_eq!(t.fill(tri, [255, 0, 0, 255]), Ok(()));
        assert_eq!(t.fill(tri, [255, 0, 0, 255]), Ok(()));
        assert_eq!(t.fill(tri, [255, 0, 0, 255]), Err(RenderError::TooMuchWork));
        assert_eq!(t.work, 8);
    }
}
