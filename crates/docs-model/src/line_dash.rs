//! Stroke patterns store alternating ink and gap lengths in units of pen width.
use crate::connector::LineCap;

pub const MAX_DASH_STOPS: usize = 64;
pub const DASH_PERCENT: u32 = 100_000;

// Keep the serialized order stable. Generate both directions from one mapping,
// so converting an outline needs no preset search or allocation.
macro_rules! outlines {
    ($($variant:ident = $token:literal [$($length:literal),+]),+ $(,)?) => {
        #[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum LineDash {
            #[default]
            Solid,
            $($variant,)+
            Custom(Vec<(u32, u32)>),
        }

        impl LineDash {
            pub fn from_ooxml(name: &str) -> Self {
                match name {
                    $($token => Self::$variant,)+
                    _ => Self::Solid,
                }
            }
            pub fn ooxml(&self) -> Option<&'static str> {
                match self {
                    Self::Solid => Some("solid"),
                    $(Self::$variant => Some($token),)+
                    Self::Custom(_) => None,
                }
            }
            fn units(&self) -> &'static [u8] {
                match self {
                    $(Self::$variant => &[$($length),+],)+
                    Self::Solid | Self::Custom(_) => &[],
                }
            }
        }
    };
}

outlines! {
    Dot = "dot" [1,3],
    Dash = "dash" [4,3],
    LongDash = "lgDash" [8,3],
    DashDot = "dashDot" [4,3,1,3],
    LongDashDot = "lgDashDot" [8,3,1,3],
    LongDashDotDot = "lgDashDotDot" [8,3,1,3,1,3],
    SystemDash = "sysDash" [3,1],
    SystemDot = "sysDot" [1,1],
    SystemDashDot = "sysDashDot" [3,1,1,1],
    SystemDashDotDot = "sysDashDotDot" [3,1,1,1,1,1],
}

impl LineDash {
    pub fn is_solid(&self) -> bool {
        self == &Self::Solid
    }

    pub fn pattern(&self, width: f32) -> Vec<f32> {
        self.pattern_with_cap(width, LineCap::Flat)
    }

    pub fn pattern_with_cap(&self, width: f32, cap: LineCap) -> Vec<f32> {
        const FLOOR: f32 = 0.01;
        const CEILING: f32 = 20_000.;
        let pen = skaf_docs_geom::stroke_width(width);
        // Round and square ends together extend the ink by one pen width.
        let extra = if cap == LineCap::Flat { 0. } else { pen };
        let pair = |ink: f32, space: f32| {
            let points = |units: f32| (units * pen).clamp(FLOOR, CEILING);
            [(points(ink) - extra).max(FLOOR), (points(space) + extra).min(CEILING)]
        };
        match self {
            Self::Custom(stops) => {
                let ratio = |n: u32| n as f32 / DASH_PERCENT as f32;
                stops.iter().take(MAX_DASH_STOPS).flat_map(|&(a, b)| pair(ratio(a), ratio(b))).collect()
            }
            _ => self.units().as_chunks::<2>().0.iter().flat_map(|&[a, b]| pair(a.into(), b.into())).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_shapes_and_unrecognized_names_use_an_unmarked_solid_stroke() {
        let shape: crate::connector::ShapeExtra = serde_json::from_str("{}").unwrap();
        assert!(shape.dash.is_solid());
        assert_eq!(shape.dash, LineDash::from_ooxml("?"));
        assert!(serde_json::to_value(shape).unwrap().get("dash").is_none());
        assert!(LineDash::Solid.pattern(2.).is_empty());
        assert!(LineDash::Solid.pattern_with_cap(2., LineCap::Round).is_empty());
    }

    #[test]
    fn document_and_xml_names_round_trip() {
        for label in ["solid", "dot", "dash", "lgDash", "dashDot", "lgDashDot", "lgDashDotDot", "sysDash", "sysDot", "sysDashDot", "sysDashDotDot"] {
            let stroke = LineDash::from_ooxml(label);
            assert_eq!(stroke.ooxml(), Some(label));
            assert_eq!(stroke.units().len() % 2, 0);
            let text = serde_json::to_string(&stroke).unwrap();
            assert_eq!(serde_json::from_str::<LineDash>(&text).unwrap(), stroke);
        }
        assert_eq!(LineDash::Custom(vec![]).ooxml(), None);
    }

    #[test]
    fn width_and_percentage_units_agree() {
        let twice = LineDash::Custom(vec![(2 * DASH_PERCENT, 150_000)]);
        assert_eq!(twice.pattern(2.), LineDash::Dash.pattern(1.));
        assert_eq!(twice.pattern(2.), [4., 3.]);
        assert_eq!(LineDash::Dash.pattern(2.), [8., 6.]);
    }

    #[test]
    fn cap_adjustment_moves_ink_to_gaps() {
        let dots = LineDash::SystemDot;
        assert_eq!(dots.pattern_with_cap(2., LineCap::Flat), [2., 2.]);
        for end in [LineCap::Square, LineCap::Round] {
            assert_eq!(dots.pattern_with_cap(0., end), [0.01, 0.5]);
            assert_eq!(dots.pattern_with_cap(2., end), [0.01, 4.]);
            assert_eq!(LineDash::DashDot.pattern_with_cap(1., end), [3., 4., 0.01, 4.]);
            assert_eq!(LineDash::Dash.pattern_with_cap(2., end), [6., 8.]);
        }
    }

    #[test]
    fn extreme_inputs_have_finite_lengths_and_bounded_output() {
        let stroke = LineDash::Custom(vec![(0, u32::MAX); 4 * MAX_DASH_STOPS]);
        for width in [f32::NAN, f32::INFINITY, -100., 1e30] {
            for cap in [LineCap::Round, LineCap::Flat] {
                let lengths = stroke.pattern_with_cap(width, cap);
                assert_eq!(lengths.len(), 2 * MAX_DASH_STOPS);
                let actual = if width < 0. {
                    0.25
                } else if width.is_finite() {
                    200.
                } else {
                    0.75
                };
                let overhang = if cap == LineCap::Flat { 0. } else { actual };
                let space = ((u32::MAX as f32 / 100_000.) * actual + overhang).min(20_000.);
                assert!(lengths.as_chunks::<2>().0.iter().all(|&pair| pair == [0.01, space]));
            }
        }
    }
}
