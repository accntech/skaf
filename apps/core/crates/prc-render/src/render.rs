//! World-space camera framing and mesh submission.

use crate::WorldMesh;
use crate::raster::{Target, View, ViewCorner};
use crate::vec3::{Vec3, add, cross, dot, length, normalize, scale, span, sub, unit_cross};
use craft_prc::TriangleMesh;

pub const MAX_RENDER_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_RENDER_WORK: u64 = 1 << 31;
const FIT_MARGIN: f64 = 1.1;
const FIT_FOV: f64 = 30.0;

/// How the camera projects the scene onto the image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Projection {
    /// A pinhole camera with this vertical field of view, in degrees (exclusive range 0–180).
    Perspective {
        /// Vertical field of view, degrees.
        fov_y: f64,
    },
    /// A parallel projection showing this much of the scene vertically, in model units.
    Orthographic {
        /// Visible height, model units.
        height: f64,
    },
}

/// Where the camera is and where it looks, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// The camera position.
    pub eye: [f64; 3],
    /// The point at the image centre.
    pub target: [f64; 3],
    /// The direction that appears upward; must not be parallel to the view direction.
    pub up: [f64; 3],
    /// The projection.
    pub projection: Projection,
}

/// An axis-aligned box around every point a set of meshes draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// The smallest x, y and z.
    pub min: [f64; 3],
    /// The largest x, y and z.
    pub max: [f64; 3],
}

impl Bounds {
    pub fn of(meshes: &[WorldMesh]) -> Option<Self> {
        let mut points = vertices(meshes);
        let first = points.next()?;
        Some(points.fold(Self { min: first, max: first }, |bounds, point| Self {
            min: std::array::from_fn(|i| bounds.min[i].min(point[i])),
            max: std::array::from_fn(|i| bounds.max[i].max(point[i])),
        }))
    }

    pub fn centre(&self) -> Vec3 {
        std::array::from_fn(|i| self.min[i].midpoint(self.max[i]))
    }

    pub fn radius(&self) -> f64 {
        length(sub(scale(self.max, 0.5), scale(self.min, 0.5)))
    }
}

pub(crate) fn vertices(meshes: &[WorldMesh]) -> impl Iterator<Item = Vec3> + '_ {
    meshes.iter().flat_map(|placed| {
        placed
            .mesh
            .triangles
            .iter()
            .enumerate()
            .filter_map(move |(t, &triangle)| {
                if placed.colour_of(t).is_some_and(|rgba| rgba[3] == 0) {
                    return None;
                }
                points_of(&placed.mesh, triangle)
            })
            .flatten()
    })
}

impl Camera {
    pub fn fit(bounds: &Bounds, direction: Vec3, up: Vec3, perspective: bool, aspect: f64) -> Result<Self, RenderError> {
        let corners = (0..8).map(|k| std::array::from_fn(|axis| [bounds.min[axis], bounds.max[axis]][(k >> axis) & 1]));
        frame(bounds, corners, direction, up, perspective, aspect)
    }

    pub fn fit_meshes(meshes: &[WorldMesh], direction: Vec3, up: Vec3, perspective: bool, aspect: f64) -> Result<Self, RenderError> {
        let bounds = Bounds::of(meshes).ok_or(RenderError::Camera("the model has no vertex"))?;
        frame(&bounds, vertices(meshes), direction, up, perspective, aspect)
    }

    pub(crate) fn basis(&self) -> Result<[Vec3; 3], RenderError> {
        let forward = normalize(span(self.eye, self.target)).ok_or(RenderError::Camera("the eye and the target coincide"))?;
        basis(forward, self.up)
    }
}

fn basis(forward: Vec3, up: Vec3) -> Result<[Vec3; 3], RenderError> {
    let right = unit_cross(forward, up).ok_or(RenderError::Camera("the up direction is zero or parallel to the view direction"))?;
    Ok([right, cross(right, forward), forward])
}

fn frame(
    bounds: &Bounds,
    points: impl Iterator<Item = Vec3>,
    direction: Vec3,
    up: Vec3,
    perspective: bool,
    aspect: f64,
) -> Result<Camera, RenderError> {
    if !aspect.is_finite() || aspect <= 0.0 {
        return Err(RenderError::Camera("the aspect ratio is not positive"));
    }
    let direction = normalize(direction).ok_or(RenderError::Camera("the view direction is zero"))?;
    let [right, vertical, forward] = basis(direction, up)?;
    let origin = bounds.centre();
    let radius = bounds.radius();
    let radius = if radius.is_finite() && radius > 0.0 { radius } else { 1.0 };
    let near_clearance = (radius * 1e-3).max(f64::MIN_POSITIVE);
    let ty = (FIT_FOV.to_radians() * 0.5).tan() / FIT_MARGIN;
    let tx = ty * aspect;
    let mut depth_floor = near_clearance;
    let mut limits = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    let mut support = [f64::NEG_INFINITY; 4];
    // Four support planes constrain a centered perspective frustum.
    // Their extrema can be collected before the final center is known.
    for point in points {
        let local = sub(point, origin);
        let x = dot(local, right);
        let y = dot(local, vertical);
        if !x.is_finite() || !y.is_finite() {
            return Err(RenderError::Camera("the scene is outside the finite range"));
        }
        for (value, [lo, hi]) in [x, y].into_iter().zip(&mut limits) {
            *lo = lo.min(value);
            *hi = hi.max(value);
        }
        if perspective {
            let z = dot(local, forward);
            depth_floor = depth_floor.max(near_clearance - z);
            for (bound, need) in support.iter_mut().zip([x / tx - z, -x / tx - z, y / ty - z, -y / ty - z]) {
                *bound = bound.max(need);
            }
        }
    }
    let [[left, right_edge], [bottom, top]] = limits;
    let (x, y) = (left.midpoint(right_edge), bottom.midpoint(top));
    let target = add(origin, add(scale(right, x), scale(vertical, y)));
    let (projection, distance) = if perspective {
        let shifts = [-x / tx, x / tx, -y / ty, y / ty];
        let distance = support.into_iter().zip(shifts).fold(depth_floor, |far, (extreme, shift)| far.max(extreme + shift));
        (Projection::Perspective { fov_y: FIT_FOV }, distance)
    } else {
        let height = ((top - bottom).max((right_edge - left) / aspect) * FIT_MARGIN).max(near_clearance);
        (Projection::Orthographic { height }, radius * 2.0)
    };
    let camera = Camera { eye: sub(target, scale(forward, distance)), target, up, projection };
    camera.basis()?;
    View::new(&camera, aspect)?;
    Ok(camera)
}

/// How surfaces are lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Lighting {
    /// One light at the camera: a surface's colour times `0.3 + 0.7·|n·v|`, where `v` points from
    /// the surface to the eye (orthographic: against the view direction).
    #[default]
    Headlight,
    /// No shading: every surface in its own colour.
    Unlit,
}

/// What [`render`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
    /// Image width, pixels.
    pub width: u32,
    /// Image height, pixels.
    pub height: u32,
    /// Background colour, straight RGBA.
    pub background: [u8; 4],
    /// The colour of a surface with none of its own.
    pub colour: [u8; 3],
    /// How surfaces are lit.
    pub lighting: Lighting,
}

impl Default for RenderOptions {
    /// 1024 × 768, opaque white background, light grey surface, the headlight.
    fn default() -> Self {
        RenderOptions { width: 1024, height: 768, background: [255, 255, 255, 255], colour: [190, 192, 200], lighting: Lighting::Headlight }
    }
}

/// A rendered image: `rgba` holds `width * height` straight-alpha pixels, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// The pixels.
    pub rgba: Vec<u8>,
}

/// Why [`render`], [`Camera::fit`] or [`crate::assemble`] refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    /// The image is empty or larger than [`MAX_RENDER_PIXELS`].
    #[error("a {width}x{height} image is empty or larger than the render ceiling")]
    Size {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
    },
    /// The camera cannot form a view.
    #[error("invalid camera: {0}")]
    Camera(&'static str),
    /// The model could not be read.
    #[error("unreadable model: {0}")]
    Model(#[from] craft_prc::PrcError),
    /// The placed model has more than [`crate::MAX_ASSEMBLED_TRIANGLES`] triangles.
    #[error("the placed model has more triangles than the assembly ceiling")]
    TooManyTriangles,
    /// The placed model has more than [`crate::MAX_ASSEMBLED_VERTICES`] positions, normals and
    /// texture coordinates, or its meshes and wires hold more than that before they are placed.
    #[error("the placed model has more vertices than the assembly ceiling")]
    TooManyVertices,
    /// Drawing would test more than [`MAX_RENDER_WORK`] pixel centres.
    #[error("the render would test more pixels than the work ceiling")]
    TooMuchWork,
}

pub fn render(meshes: &[WorldMesh], camera: &Camera, options: &RenderOptions) -> Result<Image, RenderError> {
    let (width, height) = (options.width, options.height);
    let dimensions = RenderError::Size { width, height };
    let pixel_count = u64::from(width) * u64::from(height);
    if !(1..=MAX_RENDER_PIXELS).contains(&pixel_count) {
        return Err(dimensions);
    }
    let n = usize::try_from(pixel_count).map_err(|_| dimensions)?;
    let view = View::new(camera, f64::from(width) / f64::from(height))?;
    let perspective = matches!(view, View::Perspective { .. });
    let frame = Frame { camera: *camera, basis: camera.basis()?, view, lighting: options.lighting };
    let mut rgba = options.background.repeat(n);
    let mut depth = vec![f64::NEG_INFINITY; n];
    let mut target = Target { perspective, width, height, rgba: &mut rgba, depth: &mut depth, work: MAX_RENDER_WORK };
    let [r, g, b] = options.colour;
    let default = [r, g, b, 255];
    // Whole meshes with a single opaque material only participate in one pass.
    for opaque_pass in [true, false] {
        for placed in meshes {
            let base = placed.colour.unwrap_or(default);
            if placed.triangle_colours.is_none() && (base[3] == 0 || (base[3] == 255) != opaque_pass) {
                continue;
            }
            for (index, &tri) in placed.mesh.triangles.iter().enumerate() {
                let colour = placed.colour_of(index).unwrap_or(base);
                if colour[3] == 0 || (colour[3] == 255) != opaque_pass {
                    continue;
                }
                let Some(points) = points_of(&placed.mesh, tri) else { continue };
                frame.draw(&mut target, points, normals_of(&placed.mesh, index), colour)?;
            }
        }
    }
    Ok(Image { width, height, rgba })
}

struct Frame {
    camera: Camera,
    basis: [Vec3; 3],
    view: View,
    lighting: Lighting,
}

impl Frame {
    fn intensity(&self, p: Vec3, normal: Vec3) -> f64 {
        let ray = match self.view {
            View::Perspective { .. } => normalize(span(p, self.camera.eye)),
            View::Orthographic { .. } => Some(self.basis[2]),
        };
        let light = ray.map_or(1.0, |ray| dot(ray, normal).abs().min(1.0));
        0.3 + 0.7 * light
    }

    fn draw(&self, target: &mut Target<'_>, points: [Vec3; 3], normals: Option<[Option<Vec3>; 3]>, colour: [u8; 4]) -> Result<(), RenderError> {
        let [a, b, c] = points;
        let Some(face) = unit_cross(span(a, b), span(a, c)) else { return Ok(()) };
        let shade = if self.lighting == Lighting::Unlit {
            [1.0; 3]
        } else if let Some(normals) = normals {
            std::array::from_fn(|i| self.intensity(points[i], normals[i].unwrap_or(face)))
        } else {
            [self.intensity(a, face); 3]
        };
        let triangle: [ViewCorner; 3] = std::array::from_fn(|i| {
            let offset = sub(points[i], self.camera.eye);
            let [x, y, z] = self.basis.map(|axis| dot(offset, axis));
            [x, y, z, shade[i], shade[i], shade[i]]
        });
        if triangle.iter().flatten().any(|v| !v.is_finite()) {
            return Ok(());
        }
        let mut scratch = [[0.0; 6]; 4];
        let count = self.view.clip(triangle, &mut scratch).len();
        let project = |p| self.view.project(p, target.width, target.height);
        let projected = scratch.map(project);
        match count {
            3 => {
                let [a, b, c, _] = projected;
                target.fill([a, b, c], colour)?;
            }
            4 => {
                let [a, b, c, d] = projected;
                target.fill([a, b, c], colour)?;
                target.fill([a, c, d], colour)?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn normals_of(mesh: &TriangleMesh, t: usize) -> Option<[Option<Vec3>; 3]> {
    Some(mesh.triangle_normals.get(t)?.map(|i| {
        let n = *mesh.normals.get(usize::try_from(i).ok()?)?;
        normalize(n)
    }))
}

fn points_of(mesh: &TriangleMesh, [x, y, z]: [u32; 3]) -> Option<[Vec3; 3]> {
    let positions = &mesh.positions;
    let p = [*positions.get(usize::try_from(x).ok()?)?, *positions.get(usize::try_from(y).ok()?)?, *positions.get(usize::try_from(z).ok()?)?];
    p.iter().flatten().all(|x| x.is_finite()).then_some(p)
}

#[cfg(test)]
mod tests;
