//! Paint used for shape interiors and outlines. Placement remains in the
//! drawing's coordinate space so the original gradient can be saved.

use serde::de::{
    MapAccess, SeqAccess, Visitor,
    value::{MapAccessDeserializer, SeqAccessDeserializer, StrDeserializer},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, sync::Arc};

use crate::props::Rgb;
use crate::wordart::{GradStop, clamp, sanitized_stops};

/// Expose the same paint alternatives in the document and during
/// serialization. The writer's view borrows the stops.
macro_rules! fill_shapes {
    ($($name:ident $(<$life:lifetime>)? carries $brush:ty),+ $(,)?) => {
        $(
            #[derive(Clone, Debug, PartialEq)]
            pub enum $name $(<$life>)? {
                Flat(crate::wordart::ColorOpacity<Rgb>),
                Gradient($brush),
            }
        )+
    };
}

fill_shapes!(Fill carries Arc<Gradient>, FillView<'paint> carries &'paint Gradient);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Gradient {
    pub stops: Vec<GradStop>,
    pub kind: GradientKind,
    /// Relative insets for the gradient tile in left, top, right, bottom order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile: Option<[f32; 4]>,
    #[serde(rename = "rotWithShape", default)]
    pub rot_with_shape: bool,
    #[serde(default, skip_serializing_if = "GradientFlip::is_none")]
    pub flip: GradientFlip,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum GradientKind {
    #[serde(rename = "linear")]
    Linear {
        angle: f32,
        #[serde(default)]
        scaled: bool,
    },
    #[serde(rename = "path")]
    Path {
        shape: PathShape,
        /// Relative insets for the point or area where the colors begin.
        focus: [f32; 4],
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum PathShape {
    #[serde(rename = "circle")]
    Circle,
    #[serde(rename = "rect")]
    Rect,
    #[serde(rename = "shape")]
    Shape,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum GradientFlip {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "x")]
    X,
    #[serde(rename = "y")]
    Y,
    #[serde(rename = "xy")]
    Xy,
}

impl GradientFlip {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

const MAX_INSET: f32 = 1000.0;

fn insets(bounds: [f32; 4]) -> [f32; 4] {
    bounds.map(|amount| clamp(amount, -MAX_INSET, MAX_INSET, 0.0))
}

impl GradientKind {
    fn bounded(self) -> Self {
        match self {
            Self::Linear { angle, scaled } => {
                let heading = clamp(angle, -1e6, 1e6, 0.0).rem_euclid(360.0);
                Self::Linear { angle: heading % 360.0, scaled }
            }
            Self::Path { shape, focus } => Self::Path { shape, focus: insets(focus) },
        }
    }
}

impl Fill {
    pub fn borrowed(&self) -> FillView<'_> {
        match self {
            Self::Flat(crate::wordart::ColorOpacity { color, transparency }) => {
                FillView::Flat(crate::wordart::ColorOpacity { color: *color, transparency: *transparency })
            }
            Self::Gradient(gradient) => FillView::Gradient(gradient.as_ref()),
        }
    }
}

impl Fill {
    pub fn solid(color: Rgb) -> Self {
        Self::Flat(crate::wordart::ColorOpacity { color, transparency: 0.0 })
    }

    /// Representative color in contexts that can display only one.
    pub fn main_color(&self) -> Rgb {
        match self {
            Self::Flat(crate::wordart::ColorOpacity { color, .. }) => *color,
            Self::Gradient(data) => {
                let middle = data.stops.len() / 2;
                data.stops.get(middle).map_or(Rgb::BLACK, |stop| stop.ink.color)
            }
        }
    }

    pub fn sanitized(&self) -> Option<Self> {
        let gradient = match self.borrowed() {
            FillView::Gradient(gradient) => gradient,
            FillView::Flat(crate::wordart::ColorOpacity { color, transparency }) => return Some(Self::bounded_solid(color, transparency)),
        };
        match gradient.stops.as_slice() {
            [] => None,
            [stop] => Some(Self::bounded_solid(stop.ink.color, stop.ink.transparency)),
            stops => {
                let kind = gradient.kind.bounded();
                let tile = gradient.tile.map(insets);
                let places = sanitized_stops(stops);
                if matches!(&places, std::borrow::Cow::Borrowed(slice) if slice.len() == stops.len())
                    && kind == gradient.kind
                    && tile == gradient.tile
                {
                    return Some(self.clone());
                }
                Some(Self::Gradient(Arc::new(Gradient {
                    stops: places.into_owned(),
                    kind,
                    tile,
                    rot_with_shape: gradient.rot_with_shape,
                    flip: gradient.flip,
                })))
            }
        }
    }

    fn bounded_solid(color: Rgb, transparency: f32) -> Self {
        Self::Flat(crate::wordart::ColorOpacity { color, transparency: clamp(transparency, 0.0, 100.0, 0.0) })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum TaggedFill<G> {
    Solid {
        color: Rgb,
        #[serde(default)]
        transparency: f32,
    },
    Gradient(G),
}

impl Serialize for Fill {
    fn serialize<S: Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        match self.borrowed() {
            FillView::Flat(crate::wordart::ColorOpacity { color, transparency: 0.0 }) => color.serialize(output),
            FillView::Flat(crate::wordart::ColorOpacity { color, transparency }) => {
                TaggedFill::<&Gradient>::Solid { color, transparency }.serialize(output)
            }
            FillView::Gradient(gradient) => TaggedFill::Gradient(gradient).serialize(output),
        }
    }
}

struct FillVisitor;

impl<'de> Visitor<'de> for FillVisitor {
    type Value = Fill;

    fn expecting(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("RGB channels or a tagged solid or gradient fill")
    }

    fn visit_str<E: serde::de::Error>(self, raw: &str) -> Result<Fill, E> {
        Rgb::deserialize(StrDeserializer::new(raw)).map(Fill::solid)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, input: A) -> Result<Fill, A::Error> {
        Rgb::deserialize(SeqAccessDeserializer::new(input)).map(Fill::solid)
    }

    fn visit_map<A: MapAccess<'de>>(self, input: A) -> Result<Fill, A::Error> {
        let decoded = TaggedFill::<Arc<Gradient>>::deserialize(MapAccessDeserializer::new(input))?;
        Ok(match decoded {
            TaggedFill::Solid { color, transparency } => Fill::Flat(crate::wordart::ColorOpacity { color, transparency }),
            TaggedFill::Gradient(gradient) => Fill::Gradient(gradient),
        })
    }
}

impl<'de> Deserialize<'de> for Fill {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(FillVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE_GRADIENT: Gradient = Gradient {
        stops: Vec::new(),
        kind: GradientKind::Linear { angle: 10.0, scaled: false },
        tile: None,
        rot_with_shape: true,
        flip: GradientFlip::None,
    };

    fn stop(pos: f32, color: Rgb, transparency: f32) -> GradStop {
        GradStop { pos, ink: From::from((color, transparency)) }
    }

    #[test]
    fn native_fill_variants_keep_their_serialized_order_and_keys() {
        for input in [
            r#"[1,2,3]"#,
            r#"{"type":"solid","color":[255,255,255],"transparency":70.0}"#,
            r#"{"type":"gradient","stops":[{"pos":0.0,"color":[9,9,9],"transparency":0.0},{"pos":100.0,"color":[255,255,255],"transparency":50.0}],"kind":{"type":"linear","angle":90.0,"scaled":true},"rotWithShape":true}"#,
            r#"{"type":"gradient","stops":[{"pos":0.0,"color":[0,0,0],"transparency":0.0},{"pos":100.0,"color":[255,255,255],"transparency":0.0}],"kind":{"type":"path","shape":"rect","focus":[50.0,50.0,50.0,50.0]},"tile":[-10.0,0.0,0.0,0.0],"rotWithShape":false,"flip":"xy"}"#,
        ] {
            let value: Fill = serde_json::from_str(input).unwrap();
            assert_eq!(serde_json::to_string(&value).unwrap(), input);
        }
        let hex: Fill = serde_json::from_value(json!("#010203")).unwrap();
        assert_eq!(hex, Fill::solid(Rgb(1, 2, 3)));
    }

    #[test]
    fn gradient_validation_borrows_sorted_data_and_retains_equal_stop_order() {
        let positions = [stop(0.0, Rgb::BLACK, 0.0), stop(50.0, Rgb::WHITE, 0.0)];
        assert!(matches!(sanitized_stops(&positions), std::borrow::Cow::Borrowed(_)));
        let original = [stop(50.0, Rgb::WHITE, 0.0), stop(-5.0, Rgb::BLACK, 200.0), stop(50.0, Rgb(1, 2, 3), 0.0)];
        let actual = sanitized_stops(&original);
        assert_eq!(actual.as_ref(), [stop(0.0, Rgb::BLACK, 100.0), original[0], original[2]]);
    }

    #[test]
    fn invalid_geometry_is_normalized_and_stops_are_capped() {
        let stops = (0..30).map(|i| stop(100.0 - i as f32, Rgb::BLACK, f32::NAN)).collect();
        let linear = Fill::Gradient(Arc::new(Gradient { stops, kind: GradientKind::Linear { angle: -450.0, scaled: false }, ..BASE_GRADIENT }));
        let Some(Fill::Gradient(bounded)) = linear.sanitized() else { panic!("expected many stops") };
        assert_eq!(bounded.stops.len(), crate::wordart::MAX_STOPS);
        assert!(bounded.stops.is_sorted_by_key(|stop| stop.pos as i32));
        assert!(bounded.stops.iter().all(|stop| stop.ink.transparency == 0.0));
        assert_eq!(bounded.kind, GradientKind::Linear { angle: 270.0, scaled: false });

        let path = GradientKind::Path { shape: PathShape::Circle, focus: [f32::NAN, 1e9, -1e9, 5.0] };
        let raw = Fill::Gradient(Arc::new(Gradient {
            stops: vec![stop(150.0, Rgb::BLACK, 200.0), stop(-5.0, Rgb::WHITE, 0.0)],
            kind: path,
            tile: Some([f32::INFINITY, 1e9, 0.0, -1e9]),
            rot_with_shape: false,
            flip: GradientFlip::Y,
        }));
        let Some(Fill::Gradient(bounded)) = raw.sanitized() else { panic!("expected path gradient") };
        assert_eq!(bounded.stops, [stop(0.0, Rgb::WHITE, 0.0), stop(100.0, Rgb::BLACK, 100.0)]);
        assert_eq!(bounded.kind, GradientKind::Path { shape: PathShape::Circle, focus: [0.0, MAX_INSET, -MAX_INSET, 5.0] });
        assert_eq!(bounded.tile, Some([0.0, MAX_INSET, 0.0, -MAX_INSET]));
        assert!(!bounded.rot_with_shape);
        assert_eq!(bounded.flip, GradientFlip::Y);
        assert_eq!(Fill::Flat(crate::wordart::ColorOpacity { color: Rgb::BLACK, transparency: f32::NAN }).sanitized(), Some(Fill::solid(Rgb::BLACK)));
    }

    #[test]
    fn empty_and_single_stop_gradients_have_no_tile_geometry() {
        let empty = Fill::Gradient(Arc::new(BASE_GRADIENT));
        assert!(empty.sanitized().is_none());
        let one = Fill::Gradient(Arc::new(Gradient { stops: vec![stop(25.0, Rgb::WHITE, 30.0)], ..BASE_GRADIENT }));
        assert_eq!(one.sanitized(), Some(Fill::Flat(crate::wordart::ColorOpacity { color: Rgb::WHITE, transparency: 30.0 })));
        let valid = Fill::Gradient(Arc::new(Gradient {
            stops: vec![stop(0.0, Rgb::BLACK, 0.0), stop(50.0, Rgb(2, 0, 0), 0.0), stop(100.0, Rgb::WHITE, 0.0)],
            ..BASE_GRADIENT
        }));
        assert_eq!(valid.main_color(), Rgb(2, 0, 0));
        assert_eq!(Fill::solid(Rgb::WHITE).main_color(), Rgb::WHITE);
        let Fill::Gradient(a) = &valid else { panic!("expected gradient") };
        let Some(Fill::Gradient(b)) = valid.sanitized() else { panic!("expected shared gradient") };
        assert!(Arc::ptr_eq(a, &b));
    }
}
