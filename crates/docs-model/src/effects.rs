//! Shape shadow, glow, and soft-edge geometry in page points.

mod bands;
pub use bands::bands;

use crate::props::Rgb;
use serde::{Deserialize, Serialize};

pub const MAX_BLUR: f32 = 100.0;
pub const MAX_DISTANCE: f32 = 200.0;
pub const MAX_GLOW: f32 = 150.0;
pub const MAX_SOFT_EDGE: f32 = 100.0;
const DEFAULT_TRANSPARENCY: f32 = 60.0;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ShapeEffects {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Shadow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Glow>,
    #[serde(rename = "softEdge", default, skip_serializing_if = "Option::is_none")]
    pub soft_edge: Option<f32>,
}

/// The projection angle increases clockwise. When the rotation flag is set,
/// its direction follows the shape's local axes.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Shadow {
    pub color: Rgb,
    pub transparency: f32,
    pub blur: f32,
    pub distance: f32,
    pub angle: f32,
    #[serde(rename = "rotWithShape")]
    pub rot_with_shape: bool,
}

impl Default for Shadow {
    fn default() -> Self {
        ShadowGeometry::default().colored(Rgb::BLACK, DEFAULT_TRANSPARENCY, false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    pub color: Rgb,
    pub falloff: GlowFalloff,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowFalloff {
    pub radius: f32,
    pub transparency: f32,
}

impl Glow {
    pub const fn new(color: Rgb, radius: f32, transparency: f32) -> Self {
        Self { color, falloff: GlowFalloff { radius, transparency } }
    }

    pub fn with_radius(mut self, radius: f32) -> Self {
        self.falloff.radius = radius;
        self
    }
}

crate::native_record::native_adapter! {
    Glow, SavedGlow, "Glow",
    wire {
        #[serde(default = "default_glow_color")] "color" => ink: Rgb,
        #[serde(default = "default_glow_radius")] "size" => radius: f32,
        #[serde(default = "default_glow_transparency")] "transparency" => alpha: f32,
    },
    from record => Self::new(record.ink, record.radius, record.alpha),
    project glow {
        "color" => glow.color,
        "size" => glow.falloff.radius,
        "transparency" => glow.falloff.transparency,
    }
}

fn default_glow_color() -> Rgb {
    Glow::default().color
}
fn default_glow_radius() -> f32 {
    Glow::default().falloff.radius
}
fn default_glow_transparency() -> f32 {
    Glow::default().falloff.transparency
}

impl Default for Glow {
    fn default() -> Self {
        Self::new(Rgb(21, 96, 130), 5.0, DEFAULT_TRANSPARENCY)
    }
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn bounded(value: f32, max: f32) -> f32 {
    finite(value, 0.0).clamp(0.0, max)
}

fn transparency(value: f32) -> f32 {
    finite(value, DEFAULT_TRANSPARENCY).clamp(0.0, 100.0)
}

fn direction(value: f32) -> f32 {
    let normalized = finite(value, 45.0).clamp(-1e6, 1e6).rem_euclid(360.0);
    if normalized < 360.0 { normalized } else { 0.0 }
}

struct Preset {
    id: &'static str,
    label: &'static str,
    degrees: f32,
    centered: bool,
}

impl Preset {
    const fn offset(id: &'static str, label: &'static str, degrees: f32) -> Self {
        Self { id, label, degrees, centered: false }
    }
}

const PRESETS: [Preset; 9] = [
    Preset::offset("offsetBottomRight", "Offset: Bottom Right", 45.0),
    Preset::offset("offsetBottom", "Offset: Bottom", 90.0),
    Preset::offset("offsetBottomLeft", "Offset: Bottom Left", 135.0),
    Preset::offset("offsetRight", "Offset: Right", 0.0),
    Preset { id: "offsetCenter", label: "Offset: Center", degrees: 45.0, centered: true },
    Preset::offset("offsetLeft", "Offset: Left", 180.0),
    Preset::offset("offsetTopRight", "Offset: Top Right", 315.0),
    Preset::offset("offsetTop", "Offset: Top", 270.0),
    Preset::offset("offsetTopLeft", "Offset: Top Left", 225.0),
];

pub const SHADOW_PRESETS: [(&str, &str); PRESETS.len()] = {
    let mut index = 0;
    let mut labels = [("", ""); PRESETS.len()];
    while index < labels.len() {
        labels[index] = (PRESETS[index].id, PRESETS[index].label);
        index += 1;
    }
    labels
};

struct ShadowGeometry {
    blur: f32,
    reach: f32,
    degrees: f32,
}

impl From<&Shadow> for ShadowGeometry {
    fn from(shadow: &Shadow) -> Self {
        Self { blur: bounded(shadow.blur, MAX_BLUR), reach: bounded(shadow.distance, MAX_DISTANCE), degrees: direction(shadow.angle) }
    }
}

impl Default for ShadowGeometry {
    fn default() -> Self {
        Self { blur: 4.0, reach: 3.0, degrees: 45.0 }
    }
}

impl ShadowGeometry {
    fn colored(self, color: Rgb, transparency: f32, rot_with_shape: bool) -> Shadow {
        let Self { blur, reach: distance, degrees: angle } = self;
        Shadow { color, transparency, blur, distance, angle, rot_with_shape }
    }

    fn displacement(&self) -> (f32, f32) {
        let radians = self.degrees.to_radians();
        (self.reach * radians.cos(), self.reach * radians.sin())
    }

    fn outside(&self) -> [f32; 4] {
        let (dx, dy) = self.displacement();
        let radius = self.blur / 2.0;
        [radius - dx, radius - dy, radius + dx, radius + dy]
    }
}

fn opacity_at(transparency_percent: f32) -> f32 {
    1.0 - transparency(transparency_percent) / 100.0
}

impl Shadow {
    pub fn preset(id: &str) -> Option<Self> {
        let preset = PRESETS.iter().find(|entry| entry.id == id)?;
        let mut geometry = ShadowGeometry { degrees: preset.degrees, ..Default::default() };
        if preset.centered {
            geometry.blur = 5.0;
            geometry.reach = 0.0;
        }
        Some(geometry.colored(Rgb::BLACK, DEFAULT_TRANSPARENCY, false))
    }

    pub fn sanitized(self) -> Self {
        ShadowGeometry::from(&self).colored(self.color, transparency(self.transparency), self.rot_with_shape)
    }

    pub fn offset(&self) -> (f32, f32) {
        ShadowGeometry::from(self).displacement()
    }

    pub fn opacity(&self) -> f32 {
        opacity_at(self.transparency)
    }
}

impl Glow {
    pub fn sanitized(self) -> Self {
        let GlowFalloff { radius, transparency: alpha } = self.falloff;
        Self::new(self.color, bounded(radius, MAX_GLOW), transparency(alpha))
    }

    pub fn opacity(&self) -> f32 {
        opacity_at(self.falloff.transparency)
    }
}

impl ShapeEffects {
    pub fn is_empty(&self) -> bool {
        matches!((self.shadow, self.glow, self.soft_edge), (None, None, None))
    }

    pub fn sanitized(self) -> Self {
        let shadow = self.shadow.map(Shadow::sanitized);
        let glow = self.glow.map(Glow::sanitized).filter(|glow| glow.falloff.radius > 0.0);
        let soft_edge = self.soft_edge.map(|radius| bounded(radius, MAX_SOFT_EDGE)).filter(|radius| *radius > 0.0);
        Self { shadow, glow, soft_edge }
    }

    /// Outside distances in the order left, top, right, bottom.
    pub fn extent(&self) -> [f32; 4] {
        let feather = self.glow.map_or(0.0, |glow| bounded(glow.falloff.radius, MAX_GLOW));
        let edges = self.shadow.as_ref().map_or([0.0; 4], |shadow| ShadowGeometry::from(shadow).outside());
        edges.map(|distance| (feather.max(distance.max(0.0)) * 100.0).round() / 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositing_reaches_the_requested_coverage() {
        for (first, last, opacity) in [(-5., 0., 1.0), (0., 8., 0.6), (-2., 2., 0.4)] {
            let layers = bands(first, last, opacity);
            let mut unpainted = 1.0;
            for (radius, alpha) in layers {
                assert!((first..last).contains(&radius));
                assert!((0.0..=1.0).contains(&alpha));
                unpainted *= 1.0 - alpha;
            }
            assert!((unpainted - (1.0 - opacity)).abs() < 0.0001);
        }
        assert_eq!(bands(0.0, 0.0, 0.5), vec![(0.0, 0.5)]);
        assert!(bands(f32::NAN, f32::INFINITY, f32::NAN).is_empty());
    }

    #[test]
    fn presets_keep_their_saved_names_and_directions() {
        let expected = [45.0, 90.0, 135.0, 0.0, 45.0, 180.0, 315.0, 270.0, 225.0];
        for ((id, _), angle) in SHADOW_PRESETS.into_iter().zip(expected) {
            assert_eq!(Shadow::preset(id).unwrap().angle, angle);
        }
        let center = Shadow::preset("offsetCenter").unwrap();
        assert_eq!((center.blur, center.distance), (5.0, 0.0));
        let standard = Shadow::preset("offsetBottomRight").unwrap();
        let (x, y) = standard.offset();
        assert!(x > 2.0 && y > 2.0);
        let stored = r#"{"shadow":{"color":[0,0,0],"transparency":60.0,"blur":4.0,"distance":3.0,"angle":45.0,"rotWithShape":false},"softEdge":2.0}"#;
        let effects: ShapeEffects = serde_json::from_str(stored).unwrap();
        assert_eq!(effects.shadow, Some(standard));
        assert_eq!(serde_json::to_string(&effects).unwrap(), stored);
    }

    #[test]
    fn nonfinite_radii_and_extreme_settings_are_sanitized() {
        let shadow = Shadow { transparency: f32::NAN, blur: 1e9, distance: -4.0, angle: -90.0, ..Shadow::default() }.sanitized();
        assert_eq!((shadow.transparency, shadow.blur, shadow.distance, shadow.angle), (60.0, MAX_BLUR, 0.0, 270.0));
        let glow = |size| Some(Glow::default().with_radius(size));
        let effects = ShapeEffects { shadow: None, glow: glow(1e9), soft_edge: Some(-1.0) }.sanitized();
        assert_eq!(effects.extent(), [MAX_GLOW; 4]);
        assert_eq!(effects.soft_edge, None);
        assert!(ShapeEffects { glow: glow(f32::INFINITY), ..ShapeEffects::default() }.sanitized().is_empty());
    }
}
