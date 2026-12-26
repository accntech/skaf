//! Appearance of styled glyphs and preset transformations of text within shapes.
use crate::{
    THEME_COLORS,
    effects::{Glow, MAX_BLUR, Shadow},
    props::Rgb,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_STOPS: usize = 10;
pub const MAX_OUTLINE: f32 = 20.0;
pub const MAX_REFLECTION_GAP: f32 = 100.0;
pub const MAX_ADJ: usize = 8;
pub const MAX_ADJ_VALUE: i64 = 100_000_000;

crate::native_record::native_record! {
    /// Each absent effect leaves the corresponding appearance inherited.
    #[derive(Clone, Debug, Default, PartialEq)]
    #[serde(default)]
    TextEffects {
        /// Override the run color with an explicit paint or a hollow fill.
        "fill" => fill: Option<TextFill> => Option::is_none,
        "outline" => outline: Option<TextOutline> => Option::is_none,
        "shadow" => shadow: Option<Shadow> => Option::is_none,
        "glow" => glow: Option<Glow> => Option::is_none,
        /// A faded copy below the baseline, independent of the outline.
        "reflection" => reflection: Option<Reflection> => Option::is_none,
        "relief" => relief: Option<Arc<GlyphRelief>> => Option::is_none,
    }
}

/// Text surface options retained in the source EMU units. Layout draws a
/// front-facing preview and leaves material and bevel geometry to DOCX viewers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GlyphRelief {
    pub extrusion: Option<u32>,
    pub contour: Option<u32>,
    pub material: Option<String>,
    pub top_bevel: Option<GlyphBevel>,
    pub bottom_bevel: Option<GlyphBevel>,
    pub extrusion_color: Option<(Rgb, f32)>,
    pub contour_color: Option<(Rgb, f32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GlyphBevel {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub preset: Option<String>,
}

crate::native_record::native_union! {
    #[derive(Clone, Debug, PartialEq)]
    #[serde(tag = "type")]
    TextFill {
        /// Explicitly hollow glyphs.
        None = "none",
        Flat(ColorOpacity<Rgb>) = "solid",
        Gradient {
            stops: Vec<GradStop>,
            /// Direction in degrees. Zero starts at the left edge.
            #[serde(default)]
            angle: f32,
        } = "gradient",
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradStop {
    pub pos: f32,
    pub ink: ColorOpacity<Rgb>,
}

/// A color and its accompanying transparency percentage.
#[derive(Clone, Debug, PartialEq, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct ColorOpacity<C> {
    pub color: C,
    #[serde(default)]
    pub transparency: f32,
}

impl<C> From<(C, f32)> for ColorOpacity<C> {
    fn from((color, transparency): (C, f32)) -> Self {
        Self { color, transparency }
    }
}

impl GradStop {
    pub fn new(position: f32, color: Rgb, transparency: f32) -> Self {
        Self { pos: position, ink: ColorOpacity { color, transparency } }
    }
}

mod gradstop_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "GradStop")]
    struct Input {
        #[serde(rename = "pos")]
        pos: f32,
        #[serde(rename = "color")]
        color: Rgb,
        #[serde(rename = "transparency", default)]
        transparency: f32,
    }

    impl<'de> serde::Deserialize<'de> for GradStop {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(GradStop { pos: record.pos, ink: From::from((record.color, record.transparency)) })
        }
    }

    impl serde::Serialize for GradStop {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let pos_value = &self.pos;
            let color_value = &self.ink.color;
            let transparency_value = &self.ink.transparency;
            let mut fields = output.serialize_struct("GradStop", 3)?;
            fields.serialize_field("pos", pos_value)?;
            fields.serialize_field("color", color_value)?;
            fields.serialize_field("transparency", transparency_value)?;
            fields.end()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextOutline {
    pub width: f32,
    pub ink: ColorOpacity<Option<Rgb>>,
}

impl TextOutline {
    pub fn new(color: Option<Rgb>, width: f32, transparency: f32) -> Self {
        Self { width, ink: ColorOpacity { color, transparency } }
    }
}

mod textoutline_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "TextOutline", default)]
    struct Input {
        #[serde(rename = "color")]
        color: Option<Rgb>,
        #[serde(rename = "width")]
        width: f32,
        #[serde(rename = "transparency")]
        transparency: f32,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = TextOutline::default();
            Self { color: value.ink.color, width: value.width, transparency: value.ink.transparency }
        }
    }

    impl<'de> serde::Deserialize<'de> for TextOutline {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(TextOutline { width: record.width, ink: From::from((record.color, record.transparency)) })
        }
    }

    impl serde::Serialize for TextOutline {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let color_value = &self.ink.color;
            let width_value = &self.width;
            let transparency_value = &self.ink.transparency;
            let mut fields = output.serialize_struct("TextOutline", 3)?;
            fields.serialize_field("color", color_value)?;
            fields.serialize_field("width", width_value)?;
            fields.serialize_field("transparency", transparency_value)?;
            fields.end()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reflection {
    pub fade: ReflectionFade,
    pub projection: ReflectionProjection,
}

/// Gap and blur of the projected reflection.
#[derive(Clone, Debug, PartialEq, Copy, Default)]
pub struct ReflectionProjection {
    pub distance: f32,
    pub blur: f32,
}

impl From<(f32, f32)> for ReflectionProjection {
    fn from((distance, blur): (f32, f32)) -> Self {
        Self { distance, blur }
    }
}

/// Opacity of the reflected edge and the distance to its fade-out.
#[derive(Clone, Debug, PartialEq, Copy, Default)]
pub struct ReflectionFade {
    pub transparency: f32,
    pub size: f32,
}

impl From<(f32, f32)> for ReflectionFade {
    fn from((transparency, size): (f32, f32)) -> Self {
        Self { transparency, size }
    }
}

mod reflection_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Reflection", default)]
    struct Input {
        #[serde(rename = "transparency")]
        transparency: f32,
        #[serde(rename = "size")]
        size: f32,
        #[serde(rename = "distance")]
        distance: f32,
        #[serde(rename = "blur")]
        blur: f32,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = Reflection::default();
            Self { transparency: value.fade.transparency, size: value.fade.size, distance: value.projection.distance, blur: value.projection.blur }
        }
    }

    impl<'de> serde::Deserialize<'de> for Reflection {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Reflection { fade: From::from((record.transparency, record.size)), projection: From::from((record.distance, record.blur)) })
        }
    }

    impl serde::Serialize for Reflection {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let transparency_value = &self.fade.transparency;
            let size_value = &self.fade.size;
            let distance_value = &self.projection.distance;
            let blur_value = &self.projection.blur;
            let mut fields = output.serialize_struct("Reflection", 4)?;
            fields.serialize_field("transparency", transparency_value)?;
            fields.serialize_field("size", size_value)?;
            fields.serialize_field("distance", distance_value)?;
            fields.serialize_field("blur", blur_value)?;
            fields.end()
        }
    }
}

impl Default for Reflection {
    fn default() -> Self {
        Self { fade: From::from((50., 50.)), projection: From::from((0., 0.5)) }
    }
}

impl Default for TextOutline {
    fn default() -> Self {
        Self { width: 0.75, ink: From::from((Some(Rgb::BLACK), 0.)) }
    }
}

pub(crate) fn clamp(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    match value.is_finite() {
        true => value.clamp(min, max),
        false => fallback,
    }
}

fn percentage(value: f32, fallback: f32) -> f32 {
    clamp(value, 0., 100., fallback)
}

/// Respect the original capacity limit and preserve the order of stops at
/// the same position, which can describe an abrupt transition.
pub(crate) fn sanitized_stops(stops: &[GradStop]) -> std::borrow::Cow<'_, [GradStop]> {
    let active = &stops[..stops.len().min(MAX_STOPS)];
    let mut needs_order = false;
    let mut needs_bounds = false;
    let mut previous = None::<f32>;
    for stop in active {
        let position = percentage(stop.pos, 0.);
        needs_order |= previous.is_some_and(|last| last.total_cmp(&position).is_gt());
        needs_bounds |= position.to_bits() != stop.pos.to_bits() || !(0.0..=100.0).contains(&stop.ink.transparency);
        previous = Some(position);
    }
    if !needs_order && !needs_bounds {
        return std::borrow::Cow::Borrowed(active);
    }
    let mut result = active.to_vec();
    if needs_bounds {
        for stop in &mut result {
            stop.pos = percentage(stop.pos, 0.);
            stop.ink.transparency = percentage(stop.ink.transparency, 0.);
        }
    }
    if needs_order {
        result.sort_by(|left, right| left.pos.total_cmp(&right.pos));
    }
    std::borrow::Cow::Owned(result)
}

impl TextFill {
    pub fn sanitized(&self) -> Option<Self> {
        match self {
            Self::Gradient { stops, angle } if !stops.is_empty() => Some(Self::Gradient {
                stops: sanitized_stops(stops).into_owned(),
                angle: clamp(*angle, -1_000_000., 1_000_000., 0.).rem_euclid(360.),
            }),
            Self::Flat(crate::wordart::ColorOpacity { color, transparency }) => {
                Some(Self::Flat(crate::wordart::ColorOpacity { color: *color, transparency: percentage(*transparency, 0.) }))
            }
            Self::None => Some(Self::None),
            Self::Gradient { .. } => None,
        }
    }

    pub fn main_color(&self) -> Option<Rgb> {
        match self {
            Self::Gradient { stops, .. } => stops.get(stops.len() / 2).map(|stop| stop.ink.color),
            Self::Flat(crate::wordart::ColorOpacity { color, .. }) => Some(*color),
            Self::None => None,
        }
    }
}

impl TextOutline {
    fn for_paint(mut self) -> Self {
        self.width = clamp(self.width, 0., MAX_OUTLINE, 0.75);
        self.ink.transparency = percentage(self.ink.transparency, 0.);
        self
    }
}

impl Reflection {
    fn for_paint(mut self) -> Self {
        self.fade.transparency = percentage(self.fade.transparency, 50.);
        self.fade.size = percentage(self.fade.size, 50.);
        self.projection.distance = clamp(self.projection.distance, 0., MAX_REFLECTION_GAP, 0.);
        self.projection.blur = clamp(self.projection.blur, 0., MAX_BLUR, 0.);
        self
    }
}

impl TextEffects {
    pub fn is_empty(&self) -> bool {
        self.fill.is_none()
            && self.outline.is_none()
            && self.shadow.is_none()
            && self.glow.is_none()
            && self.reflection.is_none()
            && self.relief.is_none()
    }

    /// Produce renderer-safe properties without allocating a copy of unbounded stops.
    pub fn sanitized(&self) -> Self {
        let glow = self.glow.map(Glow::sanitized).filter(|glow| glow.falloff.radius > 0.);
        Self {
            fill: self.fill.as_ref().and_then(TextFill::sanitized),
            glow,
            reflection: self.reflection.map(Reflection::for_paint),
            shadow: self.shadow.map(Shadow::sanitized),
            outline: self.outline.map(TextOutline::for_paint),
            relief: self.relief.clone(),
        }
    }

    /// An explicitly hollow fill and a zero-width outline are applied like any other value.
    pub fn overlay(&mut self, patch: &Self) {
        if let Some(value) = patch.fill.as_ref() {
            match (&mut self.fill, value) {
                (Some(TextFill::Gradient { stops, angle }), TextFill::Gradient { stops: next, angle: turn }) => {
                    stops.clone_from(next);
                    *angle = *turn;
                }
                (old, value) => *old = Some(value.clone()),
            }
        }
        self.outline = patch.outline.or(self.outline);
        self.shadow = patch.shadow.or(self.shadow);
        self.glow = patch.glow.or(self.glow);
        self.reflection = patch.reflection.or(self.reflection);
        if patch.relief.is_some() {
            self.relief.clone_from(&patch.relief);
        }
    }
}

macro_rules! appearances {
    ($($name:ident ($key:literal, $label:literal)),+ $(,)?) => {
        /// Stable menu identifiers and labels for the built-in text effects.
        pub const ART_STYLES: [(&str, &str); 8] = [$(($key, $label)),+];
        enum Appearance { $($name),+ }
        impl Appearance {
            fn identify(key: &str) -> Option<Self> {
                match key {
                    $($key => Some(Self::$name),)+
                    _ => None,
                }
            }
        }
    };
}

appearances! {
    Accent("solid", "Solid Accent"),
    LightEdge("outlined", "Light with Outline"),
    Open("hollow", "Hollow"),
    Blended("gradient", "Accent Gradient"),
    Shade("shadowed", "Dark with Shadow"),
    Aura("glowing", "Soft Glow"),
    Mirrored("reflected", "Accent with Reflection"),
    Warm("sunset", "Warm Gradient with Outline"),
}

struct Colors<'a>(&'a [Rgb]);
impl Colors<'_> {
    fn get(&self, index: usize) -> Rgb {
        self.0.get(index).or_else(|| THEME_COLORS.get(index)).copied().unwrap_or(Rgb::BLACK)
    }
}

fn solid(color: Rgb) -> Option<TextFill> {
    Some(TextFill::Flat(crate::wordart::ColorOpacity { color, transparency: 0. }))
}
fn stroke(color: Rgb, width: f32) -> Option<TextOutline> {
    Some(TextOutline { width, ink: From::from((Some(color), 0.)) })
}
fn tint(from: Rgb, to: Rgb) -> Option<TextFill> {
    let stops = [(0., from), (100., to)].map(|(pos, color)| GradStop { pos, ink: From::from((color, 0.)) });
    Some(TextFill::Gradient { stops: Vec::from(stops), angle: 90. })
}

/// Resolve the menu choice against the supplied theme, falling back by color slot.
pub fn art_style(id: &str, theme: &[Rgb]) -> Option<TextEffects> {
    let choice = Appearance::identify(id)?;
    let palette = Colors(theme);
    let mut effects = TextEffects::default();
    match choice {
        Appearance::Accent | Appearance::Mirrored => {
            effects.fill = solid(palette.get(4));
            if matches!(choice, Appearance::Mirrored) {
                effects.reflection = Some(Reflection::default());
            }
        }
        Appearance::LightEdge | Appearance::Aura => {
            let accent = palette.get(4);
            effects.fill = solid(palette.get(1));
            let luminous = matches!(choice, Appearance::Aura);
            effects.outline = stroke(accent, if luminous { 0.5 } else { 1. });
            if luminous {
                effects.glow = Some(Glow::new(accent, 6., 55.));
            }
        }
        Appearance::Open => {
            effects.fill = Some(TextFill::None);
            effects.outline = stroke(palette.get(2), 1.);
        }
        Appearance::Blended => effects.fill = tint(palette.get(4), palette.get(7)),
        Appearance::Shade => {
            effects.fill = solid(palette.get(2));
            effects.shadow = Some(Shadow { color: Rgb::BLACK, transparency: 55., blur: 3., distance: 3., angle: 45., rot_with_shape: false });
        }
        Appearance::Warm => {
            effects.fill = tint(palette.get(5), palette.get(8));
            effects.outline = stroke(palette.get(2), 0.5);
        }
    }
    Some(effects)
}

macro_rules! text_shapes {
    ($($preset:ident),+ $(,)?) => {
        enum Preset { $($preset),+ }

        impl Preset {
            const fn id(self) -> &'static str {
                match self { $(Self::$preset => concat!("text", stringify!($preset)),)+ }
            }
        }

        /// DrawingML preset text shape names in specification order.
        pub const WARP_PRESETS: [&str; 41] = [$(Preset::$preset.id()),+];

        fn known_shape(name: &str) -> bool {
            matches!(name, $(concat!("text", stringify!($preset)))|+)
        }
    };
}

text_shapes! {
    NoShape,
    Plain,
    Stop,
    Triangle,
    TriangleInverted,
    Chevron,
    ChevronInverted,
    RingInside,
    RingOutside,
    ArchUp,
    ArchDown,
    Circle,
    Button,
    ArchUpPour,
    ArchDownPour,
    CirclePour,
    ButtonPour,
    CurveUp,
    CurveDown,
    CanUp,
    CanDown,
    Wave1,
    Wave2,
    DoubleWave1,
    Wave4,
    Inflate,
    Deflate,
    InflateBottom,
    DeflateBottom,
    InflateTop,
    DeflateTop,
    DeflateInflate,
    DeflateInflateDeflate,
    FadeRight,
    FadeLeft,
    FadeUp,
    FadeDown,
    SlantUp,
    SlantDown,
    CascadeUp,
    CascadeDown,
}

/// Preset transformations drawn on the page, in menu order.
pub const DRAWN_WARPS: [(&str, &str); 12] = [
    (Preset::ArchUp.id(), "Arch Up"),
    (Preset::ArchDown.id(), "Arch Down"),
    (Preset::Circle.id(), "Circle"),
    (Preset::Wave1.id(), "Wave"),
    (Preset::SlantUp.id(), "Slant Up"),
    (Preset::SlantDown.id(), "Slant Down"),
    (Preset::Inflate.id(), "Inflate"),
    (Preset::Deflate.id(), "Deflate"),
    (Preset::Chevron.id(), "Chevron Up"),
    (Preset::ChevronInverted.id(), "Chevron Down"),
    (Preset::Triangle.id(), "Triangle Up"),
    (Preset::TriangleInverted.id(), "Triangle Down"),
];

/// Geometry preset and its named DrawingML guide values.
#[derive(Clone, Debug, PartialEq)]
pub struct TextWarp {
    pub preset: String,
    pub guides: WarpGuides,
}

/// Source guide values in order. An editor update replaces the first matching guide.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WarpGuides {
    values: Vec<(String, i64)>,
}

impl From<Vec<(String, i64)>> for WarpGuides {
    fn from(values: Vec<(String, i64)>) -> Self {
        Self { values }
    }
}

impl WarpGuides {
    pub fn iter(&self) -> std::slice::Iter<'_, (String, i64)> {
        self.values.iter()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn into_values(self) -> Vec<(String, i64)> {
        self.values
    }

    fn find(&self, name: &str) -> Option<i64> {
        self.values.iter().find_map(|(key, value)| (key == name).then_some(*value))
    }

    fn assign(&mut self, name: &str, value: i64) {
        if let Some(bounded) = Self::legal_value(name, value) {
            if let Some((_, current)) = self.values.iter_mut().find(|(key, _)| key == name) {
                *current = bounded;
            } else if self.len() < MAX_ADJ {
                self.values.push((name.to_owned(), bounded));
            }
        }
    }

    fn legal_value(name: &str, value: i64) -> Option<i64> {
        ((1..=16).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric())).then(|| value.clamp(-MAX_ADJ_VALUE, MAX_ADJ_VALUE))
    }

    fn validated(&self) -> Self {
        // Valid guides are common during layout. Check their invariants
        // before copying just once, without reinserting each name.
        let entries = &self.values;
        if entries.len() <= MAX_ADJ
            && entries.iter().enumerate().all(|(index, (name, value))| {
                Self::legal_value(name, *value) == Some(*value) && !entries[..index].iter().any(|(previous, _)| previous == name)
            })
        {
            return self.clone();
        }
        let mut filtered = Self { values: Vec::with_capacity(MAX_ADJ.min(entries.len())) };
        for (name, value) in entries {
            filtered.assign(name, *value);
        }
        filtered
    }
}

mod textwarp_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "TextWarp")]
    struct Input {
        #[serde(rename = "preset")]
        preset: String,
        #[serde(rename = "adj", default)]
        adj: Vec<(String, i64)>,
    }

    impl<'de> serde::Deserialize<'de> for TextWarp {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(TextWarp { preset: record.preset, guides: record.adj.into() })
        }
    }

    impl serde::Serialize for TextWarp {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let preset_value = &self.preset;
            let adj_value = &self.guides.values;
            let mut fields = output.serialize_struct("TextWarp", 1 + usize::from(!Vec::is_empty(adj_value)))?;
            fields.serialize_field("preset", preset_value)?;
            if !Vec::is_empty(adj_value) {
                fields.serialize_field("adj", adj_value)?;
            } else {
                fields.skip_field("adj")?;
            }
            fields.end()
        }
    }
}

impl TextWarp {
    pub fn new(preset: &str) -> Option<Self> {
        known_shape(preset).then(|| Self { preset: preset.to_owned(), guides: Vec::new().into() })
    }

    /// Update an existing guide even when the shape already contains the maximum number.
    pub fn set_adj(&mut self, name: &str, value: i64) {
        self.guides.assign(name, value);
    }

    pub fn adj_value(&self, name: &str) -> Option<i64> {
        self.guides.find(name)
    }

    pub fn sanitized(&self) -> Option<Self> {
        if !known_shape(&self.preset) {
            return None;
        }
        Some(Self { preset: self.preset.clone(), guides: self.guides.validated() })
    }

    pub fn is_plain(&self) -> bool {
        const UNWARPED: [&str; 2] = ["textNoShape", "textPlain"];
        UNWARPED.contains(&self.preset.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients_keep_coincident_stop_order_and_bound_extreme_properties() {
        let start = GradStop { pos: 80., ink: From::from((Rgb(1, 2, 3), f32::INFINITY)) };
        let next = {
            let (value_color, value_transparency, mut stop) = (Rgb(4, 5, 6), 157., start);
            stop.ink.color = value_color;
            stop.ink.transparency = value_transparency;
            stop
        };
        let early = GradStop { pos: f32::NAN, ink: From::from((Rgb(7, 8, 9), -8.)) };
        let discarded = GradStop { pos: 1., ink: From::from((Rgb(10, 11, 12), 24.)) };
        let mut stops = vec![start, next, early];
        stops.resize(MAX_STOPS, start);
        stops.push(discarded);
        let clamped = TextFill::Gradient { stops, angle: -90. }.sanitized();
        let Some(TextFill::Gradient { stops, angle }) = clamped else {
            panic!("gradient vanished");
        };
        assert_eq!(stops.len(), MAX_STOPS);
        let colors = stops.iter().take(3).map(|s| s.ink.color).collect::<Vec<_>>();
        assert_eq!(colors, [early.ink.color, start.ink.color, next.ink.color]);
        assert_eq!([stops[0].pos, stops[1].ink.transparency, stops[2].ink.transparency, angle], [0., 0., 100., 270.]);
        assert!(TextFill::Gradient { stops: vec![], angle: 9. }.sanitized().is_none());
    }

    #[test]
    fn modifying_a_gradient_keeps_its_allocation_and_other_effects() {
        let stop = GradStop { pos: 5., ink: From::from((Rgb::WHITE, 11.)) };
        let mut cache = Vec::with_capacity(64);
        cache.push(stop);
        let location = cache.as_ptr();
        let mut fill =
            TextEffects { fill: Some(TextFill::Gradient { stops: cache, angle: 0. }), outline: Some(TextOutline::default()), ..Default::default() };
        fill.overlay(&TextEffects { fill: Some(TextFill::Gradient { stops: vec![stop, stop], angle: 13. }), ..Default::default() });
        let Some(TextFill::Gradient { stops, angle }) = fill.fill else {
            panic!("gradient expected");
        };
        assert_eq!(stops.as_ptr(), location);
        assert_eq!(angle, 13.);
        assert_eq!(stops, [stop; 2]);
        assert_eq!(fill.outline, Some(TextOutline::default()));
    }

    #[test]
    fn catalog_names_and_untrusted_adjustment_lists_use_identical_rules() {
        assert!(WARP_PRESETS.iter().all(|name| TextWarp::new(name).is_some()));
        assert!(DRAWN_WARPS.iter().all(|(name, _)| TextWarp::new(name).is_some()));
        for (id, _) in ART_STYLES {
            assert!(!art_style(id, &[]).unwrap().is_empty());
        }
        assert!(TextWarp::new("unknown").is_none());
        assert!(art_style("unknown", &[]).is_none());
        let mut adj = (0..30).map(|i| (format!("bend{i}"), i64::MAX)).collect::<Vec<_>>();
        adj.extend([("bad+name".into(), 13), ("bend2".into(), i64::MIN)]);
        let warp = TextWarp { preset: "textWave1".into(), guides: adj.into() }.sanitized().unwrap();
        assert_eq!(warp.guides.values.len(), MAX_ADJ);
        assert_eq!(warp.adj_value("bend0"), Some(MAX_ADJ_VALUE));
        assert_eq!(warp.adj_value("bend2"), Some(-MAX_ADJ_VALUE));
        assert_eq!(warp.adj_value("bad+name"), None);
    }

    #[test]
    fn default_wire_values_and_explicit_absence_keep_their_meaning() {
        let value = serde_json::json!({"fill":{"type":"none"},"outline":{"color":null},"reflection":{"size":300}});
        let effects: TextEffects = serde_json::from_value(value).unwrap();
        let clean = effects.sanitized();
        assert_eq!(clean.fill, Some(TextFill::None));
        assert_eq!(clean.outline, Some(TextOutline { ink: ColorOpacity { color: None, ..TextOutline::default().ink }, ..TextOutline::default() }));
        assert_eq!(clean.reflection, Some(Reflection { fade: ReflectionFade { size: 100., ..Reflection::default().fade }, ..Reflection::default() }));
        assert_eq!(serde_json::to_value(TextWarp::new("textPlain").unwrap()).unwrap(), serde_json::json!({"preset":"textPlain"}));
        let accent = Rgb(9, 18, 48);
        let theme = [Rgb::BLACK, Rgb::WHITE, Rgb(1, 1, 1), Rgb::WHITE, accent];
        assert_eq!(art_style("solid", &theme).unwrap().fill.and_then(|fill| fill.main_color()), Some(accent));
    }
}
