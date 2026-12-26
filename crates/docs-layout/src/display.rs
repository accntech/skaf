//! Drawing commands in page points for raster, thumbnail, and PDF output.

use skaf_docs_fonts::{BezPath, FaceRef};
use skaf_docs_geom::{Rect, Spin};
use skaf_docs_model::graphic::{Graphic, GraphicItem, GraphicKind, PathSeg, TextAlign};
use skaf_docs_model::para::{InlineObject, ShapeKind};
use skaf_docs_model::props::{Border, BorderStyle, Rgb, TextColor, TextDirection, Underline};
use skaf_docs_model::{Document, StoryRef};

// External painters only depend on commands and public options.
mod options;
mod paint;
pub use options::{BalloonMode, ChangeBar, CommentDisplay, DeleteMark, DisplayOptions, FormattingMarks, InsertMark, MarkupOptions};
pub use paint::{PageDash, Paint, Stroke, paint_for};

// Construct the page display list from placed content.
mod glyphs;
mod lines;
mod objects;
mod page;
pub use glyphs::{CHECK_BOX_INSET, check_box, text_color, upright_in_vertical};
pub use lines::{mark_text_width, section_break_label};
pub use objects::{graphic_draws, seg_path};
pub use page::{CHANGE_BAR, ItemDisplay, MOVE_COLOR, object_display, page_display, page_layers, revision_color};

pub(crate) use self::{glyphs::author_order, objects::inline_rect, page::rule_width};
#[cfg(test)]
pub(crate) use lines::{leader_pitch, leader_xs};

/// A drawing instruction. Children appear in paint order, with the last child painted on top.
#[derive(Clone, Debug)]
pub enum Draw {
    /// A positioned text run with UTF-8 coverage for extraction and accessibility.
    Glyphs {
        glyphs: Vec<(u32, f32, f32)>,
        ranges: Vec<std::ops::Range<usize>>,
        text: String,
        link: Option<String>,
        face: FaceRef,
        size: f32,
        x_scale: f32,
        synth_bold: bool,
        synth_italic: bool,
        color: Rgb,
        alpha: f32,
        text_bg: Option<Rgb>,
    },
    /// Paint a solid area. Text backgrounds follow the dark-mode highlight rules.
    Fill { color: Rgb, alpha: f32, rect: Rect, text_bg: bool },
    /// A text background painted with a repeating WordprocessingML mask.
    TextShade { rect: Rect, shading: skaf_docs_model::props::Shading, alpha: f32 },
    /// Stroke a segment between two points in the current coordinate frame.
    Line {
        /// Start point in page points before any enclosing draw transform.
        x0: f32,
        y0: f32,
        /// End point in the same frame.
        x1: f32,
        y1: f32,
        /// Weight in points. Pattern spacing is derived from this value.
        width: f32,
        color: Rgb,
        stroke: Stroke,
        alpha: f32,
        /// Run shading or highlight behind a text decoration. It informs dark-mode color selection.
        text_bg: Option<Rgb>,
    },
    /// Draw a region of an embedded image or metafile.
    Image {
        /// Destination bounds in the current frame.
        rect: Rect,
        /// Document media key.
        media: String,
        /// Link annotation for an individual inline image.
        link: Option<String>,
        /// Fractions trimmed from the source at the left, top, right and bottom.
        crop: [f32; 4],
        /// The placement opacity multiplied by the picture's own opacity.
        alpha: f32,
        /// Description for accessible export. Grouped illustrations can carry it on their figure wrapper.
        alt: String,
        /// Pixel color adjustments. Effective opacity is carried separately.
        fx: skaf_docs_model::picfx::PicFx,
        /// Exclude the image from the tagged PDF reading order.
        decorative: bool,
    },
    /// Paint a named shape using optional surface and outline treatments.
    Shape {
        rect: Rect,
        kind: ShapeKind,
        /// Surface paint in the shape's local frame.
        fill: Option<Paint>,
        stroke: Option<Rgb>,
        /// Outline width in page points.
        stroke_width: f32,
        /// Alternating painted and skipped lengths in points. An empty pattern draws a solid outline.
        dash: Vec<f32>,
        cap: skaf_docs_model::connector::LineCap,
        /// Visual effects resolved against the shape bounds.
        effects: skaf_docs_model::effects::ShapeEffects,
        /// Optional DrawingML corner adjustment for a rounded rectangle.
        corner: Option<u32>,
    },
    /// An ink polyline with rounded joins and ends. Points and width are in page units.
    Ink { pts: Vec<(f32, f32)>, color: Rgb, width: f32, alpha: f32 },
    /// A filled or stroked path in the current frame.
    Path { fill: Option<Paint>, stroke: Option<Rgb>, stroke_width: f32, cap: skaf_docs_model::connector::LineCap, dash: Vec<f32>, segs: Vec<PathSeg> },
    /// An editing mark painted at an existing text baseline.
    Mark { ch: char, x: f32, baseline: f32, size: f32, font: Option<MarkFont>, color: Option<Rgb> },
    /// A screen-only label such as the name of a section break.
    MarkText { x: f32, baseline: f32, size: f32, text: String },
    /// WordArt with the source run's foreground and background as fallbacks.
    Art { fx: Box<skaf_docs_model::wordart::TextEffects>, path: BezPath, text_bg: Option<Rgb>, color: Rgb, alpha: f32 },
    /// Semantic group for an illustrated object in accessible exports.
    Figure { draws: Vec<Draw>, kind: Option<GraphicKind>, alt: String },
    /// Child coordinates are unchanged. Their visible area is intersected with the rectangle.
    Clip { items: Vec<Draw>, rect: Rect },
    /// Child coordinates follow the local writing direction.
    Turned { items: Vec<Draw>, turn: TextDirection, x: f32, y: f32 },
    /// Child coordinates are rotated and reflected about the given center.
    Rotated { items: Vec<Draw>, spin: Spin, cx: f32, cy: f32 },
}

/// The coordinate and clipping rules for the children of a drawing instruction.
pub struct DrawChildren<'a> {
    pub items: &'a [Draw],
    pub to_parent: kurbo::Affine,
    pub clip: Option<Rect>,
}

/// Typeface and the paint effects needed for marks missing a styled face.
#[derive(Clone, Debug)]
pub struct MarkFont<F = FaceRef> {
    pub face: F,
    simulation: u8,
}

impl<F> MarkFont<F> {
    pub fn simulated_bold(&self) -> bool {
        self.simulation & 1 != 0
    }
    pub fn simulated_italic(&self) -> bool {
        self.simulation & 2 != 0
    }
}

impl MarkFont {
    fn available(style: &crate::para::StyleRun, mark: char) -> Option<Self> {
        if style.face.glyph_for(mark) == 0 {
            return None;
        }
        let simulation = u8::from(style.synth_bold) | u8::from(style.synth_italic) << 1;
        Some(Self { face: style.face.clone(), simulation })
    }
}

impl Draw {
    /// Borrow the child instructions and their transform in paint order.
    /// The clip, if present, is in parent coordinates.
    pub fn children(&self) -> Option<DrawChildren<'_>> {
        use kurbo::Affine;
        let (items, to_parent, clip) = match self {
            Self::Figure { draws, .. } => (draws, Affine::IDENTITY, None),
            Self::Clip { items, rect } => (items, Affine::IDENTITY, Some(*rect)),
            Self::Turned { items, turn, x, y } => (items, Affine::new(Self::turn_matrix(*turn, *x, *y).map(f64::from)), None),
            Self::Rotated { items, spin, cx, cy } => (items, Affine::new(spin.matrix(*cx, *cy).map(f64::from)), None),
            _ => return None,
        };
        Some(DrawChildren { items, to_parent, clip })
    }

    /// Convert frame coordinates to page coordinates. The first four values form the
    /// two column vectors of the transform, followed by the page origin of the frame.
    pub fn turn_matrix(turn: TextDirection, x: f32, y: f32) -> [f32; 6] {
        let (a, b) = crate::turn_point(turn, 0.0, 0.0, 1.0, 0.0);
        let (c, d) = crate::turn_point(turn, 0.0, 0.0, 0.0, 1.0);
        [a, b, c, d, x, y]
    }

    fn plain_shape(rect: Rect, kind: ShapeKind, fill: Option<Paint>, outline: Option<Rgb>, width: f32) -> Self {
        Self::painted_shape(rect, kind, fill, outline, width, Default::default(), None)
    }

    fn painted_shape(
        rect: Rect,
        kind: ShapeKind,
        fill: Option<Paint>,
        stroke: Option<Rgb>,
        width: f32,
        effects: skaf_docs_model::effects::ShapeEffects,
        pen: Option<&skaf_docs_model::connector::ShapeExtra>,
    ) -> Self {
        // Normalize once so the requested dash lengths and the stroke use the
        // same finite pen width across raster and vector backends.
        let stroke_width = if width.is_finite() { width.clamp(0., 200.) } else { 0.75 };
        ShapeOutline::new(stroke, stroke_width, pen).into_shape(rect, kind, fill, effects, pen.and_then(|line| line.corner))
    }

    fn rotated(rect: Rect, spin: Spin, items: Vec<Self>) -> Self {
        Self::Rotated { cx: rect.x + rect.w / 2.0, cy: rect.y + rect.h / 2.0, spin, items }
    }

    /// Render into the current output buffer when the frame adds no transform.
    /// A transformed frame needs its own buffer and preserves the original child order.
    fn in_frame(rect: Rect, spin: Spin, out: &mut Vec<Self>, render: impl FnOnce(&mut Vec<Self>)) {
        if spin.is_identity() {
            render(out);
            return;
        }
        let mut children = Vec::new();
        render(&mut children);
        out.push(Self::rotated(rect, spin, children));
    }
}

struct ShapeOutline {
    color: Option<Rgb>,
    width: f32,
    cap: skaf_docs_model::connector::LineCap,
    dash: Vec<f32>,
}

impl ShapeOutline {
    fn new(color: Option<Rgb>, width: f32, style: Option<&skaf_docs_model::connector::ShapeExtra>) -> Self {
        let (cap, dash) = style.map(|line| (line.cap, line.dash.pattern_with_cap(width, line.cap))).unwrap_or_default();
        Self { color, width, cap, dash }
    }

    fn into_shape(
        self,
        rect: Rect,
        kind: ShapeKind,
        fill: Option<Paint>,
        effects: skaf_docs_model::effects::ShapeEffects,
        corner: Option<u32>,
    ) -> Draw {
        let Self { color: stroke, width: stroke_width, cap, dash } = self;
        Draw::Shape { rect, kind, fill, stroke, stroke_width, cap, dash, effects, corner }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_transform_matches_layout_for_each_direction() {
        let (x, y) = (17.5, -8.0);
        let (u, v) = (-3.0, 7.5);
        for direction in [TextDirection::Horizontal, TextDirection::Down, TextDirection::Up] {
            let [a, b, c, d, e, f] = Draw::turn_matrix(direction, x, y);
            assert_eq!((a * u + c * v + e, b * u + d * v + f), crate::turn_point(direction, x, y, u, v));
        }
    }

    #[test]
    fn only_transformed_frames_wrap_their_draws() {
        let rect = Rect::new(10.0, 20.0, 40.0, 20.0);
        let mut out = Vec::new();
        let draw = |items: &mut Vec<Draw>| items.push(Draw::Fill { rect, color: Rgb::BLACK, alpha: 1.0, text_bg: false });
        Draw::in_frame(rect, Spin::default(), &mut out, draw);
        Draw::in_frame(rect, Spin::new(90.0, false, false), &mut out, draw);
        let [Draw::Fill { .. }, Draw::Rotated { cx, cy, items, .. }] = out.as_slice() else { panic!("unexpected commands {out:?}") };
        assert_eq!((*cx, *cy), (30.0, 30.0));
        assert!(matches!(items.as_slice(), [Draw::Fill { .. }]));
    }
}
