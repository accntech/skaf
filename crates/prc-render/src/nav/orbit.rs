//! Orbit, zoom and pan around an object or a selected point.

use std::f64::consts::{FRAC_PI_2, TAU};

use super::Upright;
use crate::WorldMesh;
use crate::render::{Bounds, Camera, Projection, RenderError, vertices};
use crate::vec3::{Vec3, add, cross, dot, length, normalize, scale, sub};

pub const PITCH_LIMIT: f64 = FRAC_PI_2 - 0.01;
pub const ZOOM_RANGE: (f64, f64) = (0.05, 50.0);

const PAN_LIMIT: f64 = 1000.0;
const FOV: f64 = 30.0;
const MARGIN: f64 = 1.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedView {
    Isometric,
    Front,
    Right,
    Top,
    Back,
}

const VIEWS: [(&str, [f64; 2]); 5] =
    [("iso", [45.0, 35.264]), ("front", [0.0, 0.0]), ("right", [90.0, 0.0]), ("top", [0.0, 89.0]), ("back", [180.0, 0.0])];

impl NamedView {
    pub const ALL: [Self; 5] = [Self::Isometric, Self::Front, Self::Right, Self::Top, Self::Back];

    pub fn token(self) -> &'static str {
        VIEWS[self as usize].0
    }

    pub fn from_token(token: &str) -> Option<Self> {
        VIEWS.iter().position(|v| v.0 == token).map(|i| Self::ALL[i])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Axes {
    front: Vec3,
    up: Vec3,
    yaw_axis: Vec3,
}

impl Axes {
    fn new(front: Vec3, up: Vec3) -> Self {
        let yaw_axis = cross(up, front);
        Self { front, up, yaw_axis }
    }

    fn picture(&self, direction: Vec3) -> Option<(Vec3, Vec3)> {
        let r = normalize(cross(direction, self.up))?;
        Some((r, cross(r, direction)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    world: Vec3,
    screen: [f64; 2],
    depth: f64,
}

/// Camera pose relative to the fitted scene or a selected point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    angles: [f64; 2],
    magnification: f64,
    translation: [f64; 2],
    perspective: bool,
    axes: Axes,
    pinned: Option<Anchor>,
}

impl Orbit {
    fn new(axes: Axes, angles: [f64; 2], perspective: bool) -> Self {
        Self { angles, perspective, axes, magnification: 1.0, translation: [0.0; 2], pinned: None }
    }

    pub fn named(view: NamedView, perspective: bool, upright: Upright) -> Self {
        let axes = Axes::new(upright.front().vector(), upright.up().vector());
        Self::new(axes, VIEWS[view as usize].1.map(f64::to_radians), perspective)
    }

    pub fn looking(direction: Vec3, up: Vec3, perspective: bool) -> Option<Self> {
        let look = normalize(direction)?;
        let sideways = cross(look, normalize(up)?);
        if length(sideways) <= 1e-9 {
            return None;
        }
        let vertical = cross(normalize(sideways)?, look);
        Some(Self::new(Axes::new(look, vertical), [0.0; 2], perspective))
    }

    pub fn yaw(&self) -> f64 {
        self.angles[0]
    }
    pub fn pitch(&self) -> f64 {
        self.angles[1]
    }
    pub fn zoom(&self) -> f64 {
        self.magnification
    }
    pub fn pan(&self) -> [f64; 2] {
        self.translation
    }
    pub fn perspective(&self) -> bool {
        self.perspective
    }
    pub fn anchor(&self) -> Option<Vec3> {
        self.pinned.map(|point| point.world)
    }

    pub fn set_perspective(&mut self, perspective: bool) {
        self.perspective = perspective;
    }

    pub fn direction(&self) -> Vec3 {
        let [yaw, pitch] = self.angles;
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let (sin_pitch, cos_pitch) = pitch.sin_cos();
        let [x, y, z] = [cos_yaw * cos_pitch, sin_yaw * cos_pitch, -sin_pitch];
        std::array::from_fn(|i| self.axes.front[i] * x + self.axes.yaw_axis[i] * y + self.axes.up[i] * z)
    }

    pub fn turn(&mut self, yaw: f64, pitch: f64) {
        if yaw.is_finite() && pitch.is_finite() {
            self.angles = [(self.yaw() + yaw.rem_euclid(TAU)).rem_euclid(TAU), (self.pitch() + pitch).clamp(-PITCH_LIMIT, PITCH_LIMIT)];
        }
    }

    pub fn pan_by(&mut self, delta: [f64; 2]) {
        self.set_pan(std::array::from_fn(|i| self.translation[i] + delta[i]));
    }

    pub fn look_along(&mut self, direction: Vec3) {
        if let Some(d) = normalize(direction) {
            let heading = dot(d, self.axes.yaw_axis).atan2(dot(d, self.axes.front));
            let elevation = (-dot(d, self.axes.up)).clamp(-1.0, 1.0).asin().clamp(-PITCH_LIMIT, PITCH_LIMIT);
            self.angles = [heading, elevation];
            self.refit();
        }
    }

    pub fn refit(&mut self) {
        self.magnification = 1.0;
        self.translation = [0.0; 2];
        self.pinned = None;
    }

    pub fn anchor_at(&mut self, camera: &Camera, point: Vec3) -> bool {
        let direction = self.direction();
        let Some((right, up)) = self.axes.picture(direction) else { return false };
        let from_eye = sub(point, camera.eye);
        let screen = [dot(from_eye, right), dot(from_eye, up)];
        let depth = match camera.projection {
            Projection::Perspective { .. } => dot(from_eye, direction),
            Projection::Orthographic { height } => height / (2.0 * vertical_slope()),
        };
        if depth.is_finite() && depth > 0.0 && screen.iter().all(|v| v.is_finite()) {
            self.refit();
            self.pinned = Some(Anchor { world: point, screen, depth });
            true
        } else {
            false
        }
    }

    pub fn centre_on(&mut self, bounds: &Bounds, point: Vec3) {
        let Some((right, up)) = self.axes.picture(self.direction()) else { return };
        let plane = sub(point, self.pivot(bounds, right, up));
        self.set_pan([dot(plane, right) / radius(bounds), dot(plane, up) / radius(bounds)]);
    }

    pub fn zoom_at(&mut self, bounds: &Bounds, reach: f64, aspect: f64, factor: f64, offset: [f64; 2]) {
        if !factor.is_finite() || factor <= 0.0 || offset.iter().any(|x| !x.is_finite()) {
            return;
        }
        let next = (self.zoom() * factor).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        let height = self.aperture(bounds, reach, aspect).map_or(2.0, |(_, h)| h);
        let shift = height / radius(bounds) * (self.zoom().recip() - next.recip());
        self.pan_by(offset.map(|coordinate| coordinate * shift));
        self.magnification = next;
    }

    pub fn camera(&self, bounds: &Bounds, reach: f64, aspect: f64) -> Result<Camera, RenderError> {
        let aim = self.direction();
        let (right, up) = self.axes.picture(aim).ok_or(RenderError::Camera("the view looks along its up axis"))?;
        let (depth, visible) = self.aperture(bounds, reach, aspect)?;
        let [x, y] = self.translation.map(|p| p * radius(bounds));
        let target = add(self.pivot(bounds, right, up), add(scale(right, x), scale(up, y)));
        let eye = sub(target, scale(aim, depth / self.zoom()));
        let projection = if self.perspective {
            Projection::Perspective { fov_y: FOV }
        } else {
            let height = visible / self.zoom();
            if !height.is_finite() || height <= 0.0 {
                return Err(RenderError::Camera("the visible height is out of range"));
            }
            Projection::Orthographic { height }
        };
        let camera = Camera { eye, target, projection, up: self.axes.up };
        camera.basis()?;
        Ok(camera)
    }

    fn pivot(&self, bounds: &Bounds, right: Vec3, up: Vec3) -> Vec3 {
        self.pinned.map_or_else(|| bounds.centre(), |p| sub(p.world, add(scale(right, p.screen[0]), scale(up, p.screen[1]))))
    }

    fn aperture(&self, bounds: &Bounds, reach: f64, aspect: f64) -> Result<(f64, f64), RenderError> {
        let slope = vertical_slope();
        if let Some(pin) = self.pinned {
            return Ok((pin.depth, 2.0 * pin.depth * slope));
        }
        if !reach.is_finite() {
            return Err(RenderError::Camera("the model's reach is out of range"));
        }
        let sphere = MARGIN * if reach > 0.0 { reach } else { radius(bounds) };
        let short_axis = if aspect.is_finite() && aspect > 0.0 { aspect.min(1.0) } else { 1.0 };
        if self.perspective {
            let limiting = slope * short_axis;
            let distance = sphere * (1.0 + limiting * limiting).sqrt() / limiting;
            Ok((distance, 2.0 * distance * slope))
        } else {
            Ok((2.0 * sphere, 2.0 * sphere / short_axis))
        }
    }

    fn set_pan(&mut self, p: [f64; 2]) {
        if p.iter().all(|n| n.is_finite()) {
            self.translation = p.map(|axis| axis.clamp(-PAN_LIMIT, PAN_LIMIT));
        }
    }
}

pub fn reach(meshes: &[WorldMesh], bounds: &Bounds) -> f64 {
    let center = bounds.centre();
    let measured = vertices(meshes).map(|point| length(sub(point, center))).reduce(f64::max).unwrap_or(0.0);
    if measured > 0.0 { measured } else { radius(bounds) }
}

fn vertical_slope() -> f64 {
    (0.5 * FOV.to_radians()).tan()
}

fn radius(bounds: &Bounds) -> f64 {
    let value = bounds.radius();
    if value.is_finite() && value > 0.0 { value } else { 1.0 }
}

#[cfg(test)]
fn visible_height(camera: &Camera) -> f64 {
    match camera.projection {
        Projection::Perspective { fov_y } => 2.0 * length(sub(camera.eye, camera.target)) * (0.5 * fov_y.to_radians()).tan(),
        Projection::Orthographic { height } => height,
    }
}

#[cfg(test)]
#[path = "orbit_tests.rs"]
mod tests;
