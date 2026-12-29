//! Preview shapes and preservation data for embedded document graphics.

use std::sync::Arc;

use crate::{chart::ChartSpec, para::ShapeKind, props::Rgb, smart_art::SmartArtSpec};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Graphic {
    pub kind: GraphicKind,
    /// Items use coordinates relative to the drawing's upper left corner.
    #[serde(default)]
    pub items: Vec<GraphicItem>,
    /// Dimensions of the drawing coordinate space. Zero uses the frame size.
    #[serde(default)]
    pub w: f32,
    #[serde(default)]
    pub h: f32,
    /// Markup and references used when saving a drawing from another file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Arc<Embedded>>,
    #[serde(rename = "smartArt", default, skip_serializing_if = "Option::is_none")]
    pub smart_art: Option<Arc<SmartArtSpec>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<Arc<ChartSpec>>,
}

/// Opaque imported markup and dependencies for the package writer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Embedded {
    markup: Box<str>,
    pub refs: Vec<EmbeddedRef>,
}

impl Embedded {
    pub fn new(markup: String, refs: Vec<EmbeddedRef>) -> Self {
        Self { markup: markup.into_boxed_str(), refs }
    }

    pub fn replace_xml(&mut self, markup: &str) {
        self.markup = markup.into();
    }

    pub fn xml(&self) -> &str {
        &self.markup
    }
}

crate::native_record::native_adapter! {
    Embedded, SavedGraphic, "Embedded",
    wire { "xml" => markup: String, "refs" => links: Vec<EmbeddedRef> },
    from record => Self::new(record.markup, record.links),
    project drawing { "xml" => drawing.xml(), "refs" => &drawing.refs }
}

impl Embedded {
    pub const ODF_OBJECT: &'static str = crate::interop::ODF_OBJECT;

    /// Identify the saved OpenDocument object marker.
    pub fn is_odf_object(&self) -> bool {
        self.xml().trim_start().strip_prefix(Self::ODF_OBJECT).is_some()
    }
}

/// A package link retains whether its destination is local or external.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmbeddedRef {
    pub id: String,
    pub kind: String,
    pub destination: EmbeddedTarget,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EmbeddedTarget {
    Part(String),
    External(String),
}

impl Default for EmbeddedTarget {
    fn default() -> Self {
        Self::Part(String::new())
    }
}

impl EmbeddedRef {
    pub fn new(id: String, kind: String, target: String, external: bool) -> Self {
        let destination = if external { EmbeddedTarget::External(target) } else { EmbeddedTarget::Part(target) };
        Self { id, kind, destination }
    }

    pub fn external(&self) -> bool {
        matches!(self.destination, EmbeddedTarget::External(_))
    }

    pub fn target(&self) -> &String {
        match &self.destination {
            EmbeddedTarget::Part(path) | EmbeddedTarget::External(path) => path,
        }
    }

    pub fn target_mut(&mut self) -> &mut String {
        match &mut self.destination {
            EmbeddedTarget::Part(path) | EmbeddedTarget::External(path) => path,
        }
    }
}

crate::native_record::native_adapter! {
    EmbeddedRef, SavedDrawingLink, "EmbeddedRef",
    wire {
        "id" => relationship: String, "kind" => role: String,
        "target" => address: String, "external" => outside_package: bool,
    },
    from record => Self::new(record.relationship, record.role, record.address, record.outside_package),
    project link {
        "id" => &link.id, "kind" => &link.kind, "target" => link.target(), "external" => link.external(),
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum GraphicKind {
    #[default]
    #[serde(rename = "chart")]
    Chart,
    #[serde(rename = "diagram")]
    Diagram,
    #[serde(rename = "ink")]
    Ink,
}

impl GraphicKind {
    /// Fallback label for a graphic without alternative text.
    pub fn noun(self) -> &'static str {
        // The persisted enum order shares this presentation vocabulary.
        const LABELS: [&str; 3] = ["chart", "diagram", "ink"];
        LABELS[self as usize]
    }
}

crate::native_record::native_union! {
    /// Drawing operations for displaying the graphic.
    #[derive(Clone, Debug, PartialEq)]
    #[serde(tag = "type")]
    GraphicItem {
        Shape {
            #[serde(default = "opaque", skip_serializing_if = "is_opaque")]
            alpha: f32,
            rect: [f32; 4],
            kind: ShapeKind,
            fill: Option<Rgb>,
            stroke: Option<Rgb>,
            #[serde(default)]
            stroke_width: f32,
        } = "shape",
        Path {
            segs: Vec<PathSeg>,
            fill: Option<Rgb>,
            stroke: Option<Rgb>,
            #[serde(default)]
            stroke_width: f32,
        } = "path",
        Text {
            /// Left, top, width and height in the graphic's local coordinates.
            ["rect"] rect: [f32; 4],
            /// Plain text for the label, with line breaks carried in the string.
            ["text"] text: String,
            /// Font size in points before the graphic is scaled to its frame.
            ["size"] size: f32,
            ["color"] color: Rgb,
            #[serde(default)]
            ["bold"] bold: bool,
            #[serde(default)]
            ["align"] align: TextAlign,
            /// Family override. The renderer chooses its default when absent.
            #[serde(default)]
            ["font"] font: Option<String>,
            /// Clockwise rotation in degrees around the center of the text box.
            #[serde(default)]
            ["angle"] angle: f32,
        } = "text",
        Image {
            rect: [f32; 4],
            /// Key into the document's media map.
            media: String,
        } = "image",
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum TextAlign {
    #[serde(rename = "left")]
    Left,
    #[default]
    #[serde(rename = "center")]
    Center,
    #[serde(rename = "right")]
    Right,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum PathSeg {
    #[serde(rename = "move")]
    Move(f32, f32),
    #[serde(rename = "line")]
    Line(f32, f32),
    #[serde(rename = "cubic")]
    Cubic(f32, f32, f32, f32, f32, f32),
    #[serde(rename = "close")]
    Close,
}

fn opaque() -> f32 {
    1.0
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "Serde passes the field by reference")]
fn is_opaque(value: &f32) -> bool {
    *value == 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_graphics_keep_wire_names_and_defaults() {
        let original = r#"{"kind":"diagram","items":[{"type":"path","segs":[{"move":[1.0,2.0]},{"line":[3.0,4.0]},{"cubic":[1.0,2.0,3.0,4.0,5.0,6.0]},"close"],"fill":null,"stroke":null,"stroke_width":0.0},{"type":"image","rect":[0.0,0.0,50.0,40.0],"media":"photo.png"}],"w":50.0,"h":40.0}"#;
        let drawing: Graphic = serde_json::from_str(original).unwrap();
        assert_eq!(drawing.kind.noun(), "diagram");
        assert_eq!(serde_json::to_string(&drawing).unwrap(), original);
        let empty: Graphic = serde_json::from_str(r#"{"kind":"ink"}"#).unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.kind.noun(), "ink");
        assert_eq!(Graphic::default().kind.noun(), "chart");
    }

    #[test]
    fn recognizes_odf_source_and_keeps_the_embedded_payload_shared() {
        let graphic = Graphic {
            source: Some(Arc::new(Embedded::new(format!("\n {} xmlns:wordcraft=\"urn:odf\"/>", Embedded::ODF_OBJECT), Vec::new()))),
            ..Graphic::default()
        };
        let copy = graphic.clone();
        let source = graphic.source.as_ref().unwrap();
        assert!(source.is_odf_object());
        assert!(Arc::ptr_eq(source, copy.source.as_ref().unwrap()));
        let other = Embedded::new("<a:graphic/>".to_owned(), Vec::new());
        assert!(!other.is_odf_object());
    }
}
