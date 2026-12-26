//! Preset identifiers and positioning values shared by inline drawing and text objects.

use serde::{Deserialize, Serialize};

// Saved Skaf keys and DrawingML preset names represent the same geometry.
// Keep one definition for the model and for Office import and export.
macro_rules! shape_presets {
    (
        default $default:ident: $saved_default:literal => $preset_default:literal;
        closed { $($kind:ident: $saved:literal => $preset:literal;)* }
        text $text:ident: $saved_text:literal;
        path $path:ident: $saved_path:literal;
        $($connector:ident: $saved_connector:literal => $preset_connector:literal;)*
    ) => {
        /// Geometry for an inline or floating drawing.
        #[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
        pub enum ShapeKind {
            #[default]
            #[serde(rename = $saved_default)]
            $default,
            $(#[serde(rename = $saved)] $kind,)*
            #[serde(rename = $saved_text)]
            $text,
            #[serde(rename = $saved_path)]
            $path,
            $(#[serde(rename = $saved_connector)] $connector,)*
        }

        impl ShapeKind {
            /// Name to write in an Office preset geometry element, if this shape uses one.
            pub const fn drawingml_preset(self) -> Option<&'static str> {
                match self {
                    Self::$default | Self::$text => Some($preset_default),
                    $(Self::$kind => Some($preset),)*
                    $(Self::$connector => Some($preset_connector),)*
                    Self::$path => None,
                }
            }

            /// Read a supported preset geometry. The containing element identifies text boxes.
            pub fn from_drawingml_preset(name: &str) -> Option<Self> {
                let shape = match name {
                    $preset_default => Self::$default,
                    $($preset => Self::$kind,)*
                    $($preset_connector => Self::$connector,)*
                    "wedgeRoundRectCallout" => Self::RoundedRectangle,
                    "bentConnector2" | "bentConnector4" | "bentConnector5" => Self::ElbowConnector,
                    "curvedConnector2" | "curvedConnector4" | "curvedConnector5" => Self::CurvedConnector,
                    _ => return None,
                };
                Some(shape)
            }
        }
    };
}

// Preserve the model's saved enum indices as well as its JSON keys. Presets
// use the OOXML ShapeTypeValues vocabulary. Custom paths have their own XML.
shape_presets! {
    default Rectangle: "rectangle" => "rect";
    closed {
        RoundedRectangle: "roundedRectangle" => "roundRect";
        Ellipse: "ellipse" => "ellipse";
        FlowchartOr: "flowchartOr" => "flowChartOr";
        Triangle: "triangle" => "triangle";
        RightTriangle: "rightTriangle" => "rtTriangle";
        Diamond: "diamond" => "diamond";
        Line: "line" => "line";
        Arrow: "arrow" => "rightArrow";
        ArrowLeft: "arrowLeft" => "leftArrow";
        ArrowUp: "arrowUp" => "upArrow";
        ArrowDown: "arrowDown" => "downArrow";
        Star: "star" => "star5";
        Heart: "heart" => "heart";
        Frame: "frame" => "frame";
    }
    text TextBox: "textBox";
    path Freeform: "freeform";
    StraightConnector: "straightConnector" => "straightConnector1";
    ElbowConnector: "elbowConnector" => "bentConnector3";
    CurvedConnector: "curvedConnector" => "curvedConnector3";
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum NoteKind {
    #[default]
    #[serde(rename = "footnote")]
    Footnote,
    #[serde(rename = "endnote")]
    Endnote,
}

// Positional tab and ruby choices already use the Office names in saved
// documents. Keep the serializer, parser, and offered choices in agreement.
macro_rules! document_choice {
    ($kind:ident, $size:literal, $default:ident = $first:literal, $($choice:ident = $word:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
        pub enum $kind {
            #[default]
            #[serde(rename = $first)]
            $default,
            $(
                #[serde(rename = $word)]
                $choice,
            )+
        }

        impl $kind {
            pub const ALL: [Self; $size] = [Self::$default, $(Self::$choice),+];

            pub fn from_ooxml(word: &str) -> Option<Self> {
                match word {
                    $first => Some(Self::$default),
                    $($word => Some(Self::$choice),)+
                    _ => None,
                }
            }

            pub fn ooxml(self) -> &'static str {
                match self {
                    Self::$default => $first,
                    $(Self::$choice => $word,)+
                }
            }
        }
    };
}

document_choice!(PTabAlign, 3, Left = "left", Center = "center", Right = "right");
document_choice!(PTabBase, 2, Margin = "margin", Indent = "indent");
document_choice!(
    RubyAlign,
    6,
    Center = "center",
    DistributeLetter = "distributeLetter",
    DistributeSpace = "distributeSpace",
    Left = "left",
    Right = "right",
    RightVertical = "rightVertical",
);

// The model uses the base ascent and the guide descent. Keep the separate
// steps so each conversion retains the saved floating-point behavior.
const BASE_ASCENT: f32 = 0.8;
const GUIDE_DESCENT: f32 = 0.2;

/// Find the visible gap below the guide from its height above the baseline.
pub fn ruby_offset(raise: f32, base_size: f32, size: f32) -> f32 {
    let from_top = raise - BASE_ASCENT * base_size;
    from_top - GUIDE_DESCENT * size
}

/// Find the guide baseline from the gap above the base text.
pub fn ruby_raise(offset: f32, base_size: f32, size: f32) -> f32 {
    let gap = offset + BASE_ASCENT * base_size;
    gap + GUIDE_DESCENT * size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_options_round_trip_through_saved_documents() {
        macro_rules! verify {
            ($kind:ident, $default:ident, $words:expr) => {
                assert_eq!($kind::default(), $kind::$default);
                assert_eq!($kind::ALL.map($kind::ooxml), $words);
                for (option, word) in $kind::ALL.into_iter().zip($words) {
                    assert_eq!($kind::from_ooxml(word), Some(option));
                    let serialized = serde_json::to_string(&option).unwrap();
                    assert_eq!(serialized, format!("{word:?}"));
                    assert_eq!(serde_json::from_str::<$kind>(&serialized).unwrap(), option);
                }
                assert_eq!($kind::from_ooxml("unrecognized"), None);
            };
        }
        verify!(PTabAlign, Left, ["left", "center", "right"]);
        verify!(PTabBase, Margin, ["margin", "indent"]);
        verify!(RubyAlign, Center, ["center", "distributeLetter", "distributeSpace", "left", "right", "rightVertical"]);
        assert_eq!(serde_json::to_string(&ShapeKind::FlowchartOr).unwrap(), r#""flowchartOr""#);
        assert_eq!(serde_json::to_string(&ShapeKind::TextBox).unwrap(), r#""textBox""#);
        assert_eq!(serde_json::to_string(&NoteKind::Endnote).unwrap(), r#""endnote""#);
    }

    #[test]
    fn guide_position_recovers_the_gap() {
        for (gap, base, guide) in [(3., 20., 5.), (0., 7.25, 4.5), (-2.75, 11.5, 7.)] {
            let restored = ruby_offset(ruby_raise(gap, base, guide), base, guide);
            assert!((restored - gap).abs() < 1e-5);
        }
    }
}
