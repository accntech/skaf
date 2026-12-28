//! Placement and accessibility properties for drawings and other inline objects.

use std::sync::Arc;

use units::{Spin, finite, normalize_degrees};

use super::{Deserialize, Serialize};
use crate::wrap::WrapPolygon;

/// Limit for dimensions resolved from percentage shares, in points.
pub const MAX_SHARE_LEN: f32 = 15_840.0;
/// Maximum number of Unicode scalar values in alternative text.
pub const MAX_ALT_TEXT: usize = 10_000;
/// Maximum UTF-8 byte count of a QR payload. Numeric mode has the largest capacity.
pub const MAX_QR_TEXT_BYTES: usize = 5596;

const MAX_OWN_EXTENT: f32 = 4_000.0;
const MAX_EFFECT_EXTENT: f32 = 1_584.0;

crate::file_choices::native_choices! {
    #[derive(Hash)]
    Wrap default Inline using Slots7 {
        Inline = N0: "inline",
        Square = N1: "square",
        Tight = N2: "tight",
        Through = N3: "through",
        TopAndBottom = N4: "topAndBottom",
        BehindText = N5: "behindText",
        InFrontOfText = N6: "inFrontOfText",
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    WrapText default BothSides using Slots4 {
        BothSides = N0: "bothSides",
        Left = N1: "left",
        Right = N2: "right",
        Largest = N3: "largest",
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    Anchor default Column using Slots12 {
        Column = N0: "column",
        Margin = N1: "margin",
        Page = N2: "page",
        Paragraph = N3: "paragraph",
        LeftMargin = N4: "leftMargin",
        RightMargin = N5: "rightMargin",
        TopMargin = N6: "topMargin",
        BottomMargin = N7: "bottomMargin",
        InsideMargin = N8: "insideMargin",
        OutsideMargin = N9: "outsideMargin",
        Character = N10: "character",
        Line = N11: "line",
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    FloatAlign using Slots5 {
        Start = N0: "start",
        Center = N1: "center",
        End = N2: "end",
        Inside = N3: "inside",
        Outside = N4: "outside",
    }
}

crate::file_choices::native_choices! {
    SizeFrom using Slots8 {
        Margin = N0: "margin",
        Page = N1: "page",
        LeftMargin = N2: "leftMargin",
        RightMargin = N3: "rightMargin",
        TopMargin = N4: "topMargin",
        BottomMargin = N5: "bottomMargin",
        InsideMargin = N6: "insideMargin",
        OutsideMargin = N7: "outsideMargin",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelSize {
    pub from: SizeFrom,
    share: Option<std::num::NonZeroU32>,
}

impl RelSize {
    pub const fn new(from: SizeFrom, pct: u32) -> Self {
        Self { from, share: std::num::NonZeroU32::new(pct) }
    }
    pub fn pct(self) -> u32 {
        self.share.map_or(0, std::num::NonZeroU32::get)
    }
}

crate::native_record::native_adapter! {
    RelSize, SavedRelativeSize, "RelSize",
    wire { "from" => basis: SizeFrom, "pct" => percent: u32 },
    from record => Self::new(record.basis, record.percent),
    project size { "from" => size.from, "pct" => size.pct() }
}

crate::native_record::native_record! {
    /// Placement and transforms of a drawing in its unrotated frame.
    #[derive(Clone, Debug, PartialEq, Default)]
    #[serde(default)]
    Float {
        "wrap" => wrap: Wrap,
        "wrapText" => wrap_text: WrapText => WrapText::is_both,
        "hRel" => h_rel: Anchor,
        "vRel" => v_rel: Anchor,
        "x" => x: f32,
        "y" => y: f32,
        "hAlign" => h_align: Option<FloatAlign> => Option::is_none,
        "vAlign" => v_align: Option<FloatAlign> => Option::is_none,
        "dist" => dist: f32,
        "distTop" => dist_top: f32,
        "distBottom" => dist_bottom: f32,
        "effect" => effect: [f32; 4],
        "rot" => rot: f32 => zero_angle,
        "flipH" => flip_h: bool => disabled,
        "flipV" => flip_v: bool => disabled,
        "wrapPolygon" => wrap_polygon: Option<Arc<WrapPolygon>> => Option::is_none,
        "alt" => alt: AltText => AltText::is_empty,
        /// Office drawing identity, separate from the numeric anchor ID.
        "creationId" => creation_id: Option<Arc<String>> => Option::is_none,
        /// Editable QR payload attached to a picture drawing.
        "qrText" => qr_text: Option<Arc<String>> => Option::is_none,
        "hidden" => hidden: bool => disabled,
        "outsideCell" => outside_cell: bool => disabled,
        "avoidOverlap" => avoid_overlap: bool => disabled,
        "z" => z: u32 => zero,
        "page" => page: u32 => zero,
        "relW" => rel_w: Option<RelSize> => Option::is_none,
        "relH" => rel_h: Option<RelSize> => Option::is_none,
        "bareTurn" => bare_turn: bool => disabled,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AltText {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "disabled")]
    pub decorative: bool,
}

/// Office stores drawing identities as braced GUID strings.
pub fn valid_creation_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 38
        && bytes.iter().enumerate().all(|(position, byte)| match position {
            0 => *byte == b'{',
            37 => *byte == b'}',
            9 | 14 | 19 | 24 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

impl WrapText {
    const MODES: [Self; 4] = [Self::BothSides, Self::Left, Self::Right, Self::Largest];

    pub fn from_ooxml(v: &str) -> Option<Self> {
        let v = v.trim();
        if v.eq_ignore_ascii_case("both") {
            return Some(Self::BothSides);
        }
        Self::from_native_name(v).or_else(|| Self::MODES.into_iter().find(|mode| mode.native_name().eq_ignore_ascii_case(v)))
    }

    pub fn ooxml(self) -> &'static str {
        self.native_name()
    }

    pub fn is_both(&self) -> bool {
        *self == Self::BothSides
    }
}

impl FloatAlign {
    const BY_AXIS: [(Self, [&str; 2]); 5] = [
        (Self::Start, ["top", "left"]),
        (Self::Center, ["center"; 2]),
        (Self::End, ["bottom", "right"]),
        (Self::Inside, ["inside"; 2]),
        (Self::Outside, ["outside"; 2]),
    ];

    pub fn from_ooxml(v: &str) -> Option<Self> {
        Self::BY_AXIS.iter().find_map(|&(align, names)| names.contains(&v).then_some(align))
    }

    pub fn ooxml(self, horizontal: bool) -> &'static str {
        Self::BY_AXIS[self.ordinal()].1[usize::from(horizontal)]
    }
}

impl RelSize {
    /// Resolve the stored share of an available length. Zero leaves the absolute size in use.
    pub fn of(self, base: f32) -> Option<f32> {
        self.share.map(|share| (base.max(0.0) * share.get() as f32) / 100_000.0)
    }
}

fn zero_angle(value: &f32) -> bool {
    *value == 0.0
}

fn zero(value: &u32) -> bool {
    *value == 0
}

fn disabled(enabled: &bool) -> bool {
    !enabled
}

fn bounded_extent(side: f32) -> f32 {
    finite(side).clamp(0.0, MAX_OWN_EXTENT)
}

impl Float {
    pub fn spin(&self) -> Spin {
        let Self { rot, flip_h, flip_v, .. } = self;
        Spin::new(*rot, *flip_h, *flip_v)
    }

    /// Store a transform and switch the drawing to layout that reserves its rotated bounds.
    pub fn set_spin(&mut self, s: Spin) {
        self.rot = normalize_degrees(s.deg);
        (self.flip_h, self.flip_v, self.bare_turn) = (s.flip_h(), s.flip_v(), false);
    }

    /// Additional half-width and half-height of the rotated bounding box.
    pub fn spin_pad(&self, w: f32, h: f32) -> (f32, f32) {
        let transform = self.spin();
        if transform.deg == 0.0 {
            return (0.0, 0.0);
        }
        let width = bounded_extent(w);
        let height = bounded_extent(h);
        let rotated = transform.extent(width, height);
        (0.5 * (rotated.0 - width), 0.5 * (rotated.1 - height))
    }

    /// Whether the inline drawing uses the older frame-only sizing rule.
    pub fn is_bare_turn(&self) -> bool {
        self.bare_turn && matches!(self.wrap, Wrap::Inline) && !self.effect_extent().into_iter().any(|extent| extent > 0.0)
    }

    /// Inline line-box adjustment. In newer layout, frame-only sizing exchanges the
    /// width and height when the rotation is within 45° of a vertical quarter turn.
    pub fn line_pad(&self, w: f32, h: f32, modern: bool) -> (f32, f32) {
        if !self.is_bare_turn() {
            return self.spin_pad(w, h);
        }
        let angle = normalize_degrees(self.rot);
        if modern && (if angle < 180.0 { (45.0..135.0).contains(&angle) } else { (225.0..315.0).contains(&angle) }) {
            let width = bounded_extent(w);
            let height = bounded_extent(h);
            (0.5 * (height - width), 0.5 * (width - height))
        } else {
            (0.0, 0.0)
        }
    }

    /// Bounded effect margins in left, top, right, bottom order.
    pub fn effect_extent(&self) -> [f32; 4] {
        self.effect.map(|length| finite(length).clamp(0.0, MAX_EFFECT_EXTENT))
    }
}

impl AltText {
    pub fn is_empty(&self) -> bool {
        !self.decorative && self.text.is_empty() && self.title.is_empty()
    }
}

pub fn cap_alt(s: &str) -> String {
    if s.len() <= MAX_ALT_TEXT {
        return s.to_owned();
    }
    let end = s.char_indices().nth(MAX_ALT_TEXT).map_or(s.len(), |(offset, _)| offset);
    s[..end].to_owned()
}

impl Float {
    /// Difference between the rotated outline and the frame stored by the writer.
    pub fn effect_spin_pad(&self, w: f32, h: f32) -> (f32, f32) {
        let (width, height) = (bounded_extent(w), bounded_extent(h));
        let (x, y) = self.spin_pad(width, height);
        let units = (f64::from(normalize_degrees(self.rot)) * 60000.).round() as u32;
        if (2_700_000..8_100_000).contains(&(units % 10_800_000)) {
            let offset = 0.5 * (width - height);
            (x + offset, y - offset)
        } else {
            (x, y)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_text_cap_preserves_utf8_boundaries() {
        let source = "🧭".repeat(MAX_ALT_TEXT + 1);
        assert_eq!(cap_alt(&source), "🧭".repeat(MAX_ALT_TEXT));
        assert_eq!(cap_alt("短い文"), "短い文");
    }

    #[test]
    fn inline_without_effects_uses_quarter_turn_boundaries() {
        for (rotation, exchange) in [(44.9, false), (45.0, true), (135.0, false), (-135.0, true), (315.0, false)] {
            let shape = Float { rot: rotation, bare_turn: true, ..Float::default() };
            assert_eq!(shape.line_pad(140.0, 40.0, false), (0.0, 0.0));
            assert_eq!(shape.line_pad(140.0, 40.0, true), if exchange { (-50.0, 50.0) } else { (0.0, 0.0) });
        }
    }

    #[test]
    fn wrap_aliases_read_without_changing_the_saved_value() {
        assert_eq!(WrapText::from_ooxml(" BOTH ").unwrap().ooxml(), "bothSides");
        assert_eq!(FloatAlign::from_ooxml("bottom").unwrap().ooxml(true), "right");
        let mut shape: Float = serde_json::from_str(r#"{"bareTurn":true,"wrap":"inline"}"#).unwrap();
        assert!(shape.is_bare_turn());
        shape.set_spin(Spin::new(-30.0, true, false));
        assert_eq!(shape.rot, 330.0);
        assert!(!shape.is_bare_turn());
    }
}
