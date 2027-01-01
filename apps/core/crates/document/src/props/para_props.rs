//! Paragraph styles and decoration shared by the editor and file readers.
use super::{
    Kashida, Rgb,
    char_props::{NumChange, PropChange},
};
use crate::file_choices::file_choices;
use serde::{Deserialize, Serialize};

crate::file_choices::native_choices! {
    /// Paragraph alignment relative to the writing direction.
    #[derive(Hash)]
    Align default Left using Slots5 {
        Left = N0: "left",
        Center = N1: "center",
        Right = N2: "right",
        Justify = N3: "justify",
        Distribute = N4: "distribute",
    }
}

impl Align {
    /// Resolve the logical start/end edges for the page layout.
    pub fn visual(self, rtl: bool) -> Self {
        if !rtl {
            return self;
        }
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            centered => centered,
        }
    }
}

file_choices! {
    /// Text orientation of the paragraph as recorded in the document.
    #[derive(Hash)]
    ParagraphTextDirection, ooxml, decode_wire {
        LrTb => "lrTb",
        LrTbV => "lrTbV",
        Tb => "tb",
        TbRl => "tbRl",
        TbRlV => "tbRlV",
        TbLr => "tbLr",
        TbLrV => "tbLrV",
        BtLr => "btLr",
        TbV => "tbV",
        Rl => "rl",
        RlV => "rlV",
        Lr => "lr",
        LrV => "lrV",
    }
}

impl ParagraphTextDirection {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::decode_wire(value)
    }
}

file_choices! {
    /// Align text of different sizes within a line.
    #[derive(Hash)]
    TextAlignment, ooxml, decode_wire {
        Auto => "auto",
        Top => "top",
        Center => "center",
        Baseline => "baseline",
        Bottom => "bottom",
    }
}

impl TextAlignment {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::decode_wire(value)
    }
}

/// Relative leading and physical measurements require different conversions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineSpacing<Distance = f32> {
    Multiple(f32),
    Physical { length: Distance, exact: bool },
}

impl<D> LineSpacing<D> {
    pub const fn minimum(length: D) -> Self {
        Self::Physical { length, exact: false }
    }
    pub const fn fixed(length: D) -> Self {
        Self::Physical { length, exact: true }
    }

    pub fn map_distance<T>(self, convert: impl FnOnce(D) -> T) -> LineSpacing<T> {
        match self {
            Self::Physical { length, exact } => LineSpacing::Physical { length: convert(length), exact },
            Self::Multiple(factor) => LineSpacing::Multiple(factor),
        }
    }
    pub const fn native_name(&self) -> &'static str {
        match self {
            Self::Multiple(_) => "multiple",
            Self::Physical { exact: true, .. } => "exactly",
            Self::Physical { exact: false, .. } => "atLeast",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "LineSpacing", tag = "rule", content = "value")]
enum Leading {
    #[serde(rename = "multiple")]
    Factor(f32),
    #[serde(rename = "atLeast")]
    Floor(f32),
    #[serde(rename = "exactly")]
    Absolute(f32),
}
impl Serialize for LineSpacing {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Multiple(f) => Leading::Factor(f),
            Self::Physical { length, exact: true } => Leading::Absolute(length),
            Self::Physical { length, exact: false } => Leading::Floor(length),
        }
        .serialize(out)
    }
}
impl<'de> Deserialize<'de> for LineSpacing {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Ok(match Leading::deserialize(input)? {
            Leading::Factor(f) => Self::Multiple(f),
            Leading::Floor(n) => Self::minimum(n),
            Leading::Absolute(n) => Self::fixed(n),
        })
    }
}

impl Default for LineSpacing {
    fn default() -> Self {
        Self::Multiple(1.0)
    }
}

file_choices! {
    /// Paragraph tab alignment and removal markers.
    #[derive(Default, Hash)]
    TabAlign, ooxml, parse_tab {
        #[default]
        Left => "left" | "start",
        Center => "center",
        Right => "right" | "end",
        Decimal => "decimal",
        Bar => "bar",
        /// Legacy numbering tab aligned to the start of the following text.
        Num => "num" | "list",
        /// Remove the stop at this location from the inherited stops.
        Clear => "clear",
    }
}

impl TabAlign {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::parse_tab(value)
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    TabLeader default None using Slots5 {
        None = N0: "none",
        Dot = N1: "dot",
        Hyphen = N2: "hyphen",
        Underscore = N3: "underscore",
        MiddleDot = N4: "middleDot",
    }
}

impl TabLeader {
    pub fn char(self) -> Option<char> {
        Some(match self {
            Self::None => return None,
            Self::Dot => '.',
            Self::Hyphen => '-',
            Self::Underscore => '_',
            Self::MiddleDot => '·',
        })
    }
}

/// Tolerance, in points, for matching a tab stop's position.
pub const TAB_POS_EPS: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabStop {
    pub pos: f32,
    pub appearance: TabAppearance,
}

/// Alignment after a tab and the lead-in that fills the gap.
#[derive(Clone, Debug, PartialEq, Copy, Eq, Default)]
pub struct TabAppearance {
    pub align: TabAlign,
    pub leader: TabLeader,
}

impl From<(TabAlign, TabLeader)> for TabAppearance {
    fn from((align, leader): (TabAlign, TabLeader)) -> Self {
        Self { align, leader }
    }
}

impl TabStop {
    pub fn new(offset: f32, alignment: TabAlign, leader: TabLeader) -> Self {
        Self { pos: offset, appearance: TabAppearance { align: alignment, leader } }
    }
}

mod tabstop_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "TabStop")]
    struct Input {
        #[serde(rename = "pos")]
        pos: f32,
        #[serde(rename = "align", default)]
        align: TabAlign,
        #[serde(rename = "leader", default)]
        leader: TabLeader,
    }

    impl<'de> serde::Deserialize<'de> for TabStop {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(TabStop { pos: record.pos, appearance: From::from((record.align, record.leader)) })
        }
    }

    impl serde::Serialize for TabStop {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let pos_value = &self.pos;
            let align_value = &self.appearance.align;
            let leader_value = &self.appearance.leader;
            let mut fields = output.serialize_struct("TabStop", 3)?;
            fields.serialize_field("pos", pos_value)?;
            fields.serialize_field("align", align_value)?;
            fields.serialize_field("leader", leader_value)?;
            fields.end()
        }
    }
}

file_choices! {
    /// Available border patterns, including compound lines retained during interchange.
    #[derive(Default)]
    #[derive(Hash)]
    BorderStyle, ooxml, decode_wire {
        #[default]
        None => "nil" | "none",
        Single => "single",
        Double => "double",
        Dotted => "dotted",
        Dashed => "dashed",
        Thick => "thick",
        Triple => "triple",
        DotDash => "dotDash",
        Wave => "wave",
        ThinThickSmallGap => "thinThickSmallGap",
        ThickThinSmallGap => "thickThinSmallGap",
        ThinThickThinSmallGap => "thinThickThinSmallGap",
        ThinThickMediumGap => "thinThickMediumGap",
        ThickThinMediumGap => "thickThinMediumGap",
        ThinThickThinMediumGap => "thinThickThinMediumGap",
        ThinThickLargeGap => "thinThickLargeGap",
        ThickThinLargeGap => "thickThinLargeGap",
        ThinThickThinLargeGap => "thinThickThinLargeGap",
        Inset => "inset",
        Outset => "outset",
        DashSmallGap => "dashSmallGap",
        DotDotDash => "dotDotDash",
        DoubleWave => "doubleWave",
        DashDotStroked => "dashDotStroked",
        #[serde(rename = "threeDEmboss")]
        ThreeDEmboss => "threeDEmboss",
        #[serde(rename = "threeDEngrave")]
        ThreeDEngrave => "threeDEngrave",
    }
}

impl BorderStyle {
    pub fn from_ooxml(value: &str) -> Self {
        Self::decode_wire(value).unwrap_or(Self::Single)
    }

    pub fn try_from_ooxml(value: &str) -> Option<Self> {
        Self::decode_wire(value)
    }
}

file_choices! {
    /// WordprocessingML shading mask.
    #[derive(Hash)]
    ShadingPattern, ooxml, decode_wire {
        None => "nil",
        Clear => "clear",
        Solid => "solid",
        HorizontalStripe => "horzStripe",
        VerticalStripe => "vertStripe",
        ReverseDiagonalStripe => "reverseDiagStripe",
        DiagonalStripe => "diagStripe",
        HorizontalCross => "horzCross",
        DiagonalCross => "diagCross",
        ThinHorizontalStripe => "thinHorzStripe",
        ThinVerticalStripe => "thinVertStripe",
        ThinReverseDiagonalStripe => "thinReverseDiagStripe",
        ThinDiagonalStripe => "thinDiagStripe",
        ThinHorizontalCross => "thinHorzCross",
        ThinDiagonalCross => "thinDiagCross",
        Percent5 => "pct5",
        Percent10 => "pct10",
        Percent12 => "pct12",
        Percent15 => "pct15",
        Percent20 => "pct20",
        Percent25 => "pct25",
        Percent30 => "pct30",
        Percent35 => "pct35",
        Percent37 => "pct37",
        Percent40 => "pct40",
        Percent45 => "pct45",
        Percent50 => "pct50",
        Percent55 => "pct55",
        Percent60 => "pct60",
        Percent62 => "pct62",
        Percent65 => "pct65",
        Percent70 => "pct70",
        Percent75 => "pct75",
        Percent80 => "pct80",
        Percent85 => "pct85",
        Percent87 => "pct87",
        Percent90 => "pct90",
        Percent95 => "pct95",
    }
}

impl ShadingPattern {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::decode_wire(value)
    }

    /// Foreground coverage in units of 0.5 percent. The stripe values
    /// describe the density of the editor's preview for those masks.
    pub fn coverage(self) -> u16 {
        match self {
            Self::None | Self::Clear => 0,
            Self::Percent5 => 10,
            Self::Percent10 => 20,
            Self::Percent12 => 25,
            Self::Percent15 => 30,
            Self::Percent20 => 40,
            Self::Percent25 => 50,
            Self::Percent30 => 60,
            Self::Percent35 => 70,
            Self::Percent37 => 75,
            Self::Percent40 => 80,
            Self::Percent45 => 90,
            Self::Percent50 => 100,
            Self::Percent55 => 110,
            Self::Percent60 => 120,
            Self::Percent62 => 125,
            Self::Percent65 => 130,
            Self::Percent70 => 140,
            Self::Percent75 => 150,
            Self::Percent80 => 160,
            Self::Percent85 => 170,
            Self::Percent87 => 175,
            Self::Percent90 => 180,
            Self::Percent95 => 190,
            Self::Solid => 200,
            Self::HorizontalStripe | Self::VerticalStripe | Self::ReverseDiagonalStripe | Self::DiagonalStripe => 100,
            Self::HorizontalCross | Self::DiagonalCross => 150,
            Self::ThinHorizontalStripe | Self::ThinVerticalStripe | Self::ThinReverseDiagonalStripe | Self::ThinDiagonalStripe => 50,
            Self::ThinHorizontalCross | Self::ThinDiagonalCross => 88,
        }
    }

    /// Sample the foreground of an 8 by 8 repeating display mask.
    pub fn foreground_at(self, x: usize, y: usize) -> bool {
        let x = x % 8;
        let y = y % 8;
        match self {
            Self::None | Self::Clear => false,
            Self::Solid => true,
            Self::HorizontalStripe => y % 4 < 2,
            Self::VerticalStripe => x % 4 < 2,
            Self::DiagonalStripe => (x + 8 - y) % 4 < 2,
            Self::ReverseDiagonalStripe => (x + y) % 4 < 2,
            Self::HorizontalCross => x % 4 < 2 || y % 4 < 2,
            Self::DiagonalCross => (x + y) % 4 < 2 || (x + 8 - y) % 4 < 2,
            Self::ThinHorizontalStripe => y.is_multiple_of(4),
            Self::ThinVerticalStripe => x.is_multiple_of(4),
            Self::ThinDiagonalStripe => (x + 8 - y).is_multiple_of(4),
            Self::ThinReverseDiagonalStripe => (x + y).is_multiple_of(4),
            Self::ThinHorizontalCross => x.is_multiple_of(4) || y.is_multiple_of(4),
            Self::ThinDiagonalCross => (x + y) % 8 < 2 || (x + 8 - y) % 8 < 2,
            percent => {
                // Assign the four subtiles different priorities, then subdivide.
                // Each index occurs once, keeping density uniform at every size.
                let order = [0, 2, 3, 1];
                let mut rank = 0;
                for bit in 0..3 {
                    let quadrant = ((y >> bit) & 1) * 2 + ((x >> bit) & 1);
                    rank = rank * 4 + order[quadrant];
                }
                rank < ((usize::from(percent.coverage()) * 64 + 100) / 200)
            }
        }
    }
}

/// Shading saved alongside its solid-color preview. Absent colors
/// use Word's automatic foreground and background on export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Shading {
    pub pattern: ShadingPattern,
    pub foreground: Option<Rgb>,
    pub background: Option<Rgb>,
}

file_choices! {
    /// A reference to a document theme color in a shading record.
    #[derive(Hash)]
    ShadingTheme, ooxml, decode_wire {
        Light1 => "light1",
        Light2 => "light2",
        Dark1 => "dark1",
        Dark2 => "dark2",
        Accent1 => "accent1",
        Accent2 => "accent2",
        Accent3 => "accent3",
        Accent4 => "accent4",
        Accent5 => "accent5",
        Accent6 => "accent6",
        Hyperlink => "hyperlink",
        FollowedHyperlink => "followedHyperlink",
        Background1 => "background1",
        Background2 => "background2",
        Text1 => "text1",
        Text2 => "text2",
        None => "none",
    }
}

impl ShadingTheme {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::decode_wire(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadingThemeColor {
    pub slot: ShadingTheme,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shade: Option<u8>,
}

impl Shading {
    /// Width of one square in the display mask, in page points.
    pub const SAMPLE_SIZE: f32 = 0.5;
    pub const TILE_SIZE: usize = 8;

    pub fn color_at(self, x: usize, y: usize) -> Option<Rgb> {
        if self.pattern.foreground_at(x, y) { Some(self.foreground.unwrap_or(Rgb::BLACK)) } else { self.background }
    }

    pub fn preview(self) -> Option<Rgb> {
        match self.pattern {
            ShadingPattern::None => None,
            ShadingPattern::Clear => self.background,
            pattern => {
                let Rgb(fr, fg, fb) = self.foreground.unwrap_or(Rgb::BLACK);
                let Rgb(br, bg, bb) = self.background.unwrap_or(Rgb::WHITE);
                let n = u32::from(pattern.coverage());
                let blend = |front: u8, back: u8| ((u32::from(front) * n + u32::from(back) * (200 - n) + 100) / 200) as u8;
                Some(Rgb(blend(fr, br), blend(fg, bg), blend(fb, bb)))
            }
        }
    }
}

/// The paint and spacing of one border edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Border {
    pub style: BorderStyle,
    pub color: Option<Rgb>,
    pub metrics: BorderMetrics,
}

/// Thickness and clearance in points.
#[derive(Clone, Debug, PartialEq, Copy, Default)]
pub struct BorderMetrics {
    pub width: f32,
    pub space: f32,
}

impl From<(f32, f32)> for BorderMetrics {
    fn from((width, space): (f32, f32)) -> Self {
        Self { width, space }
    }
}

mod border_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Border", default)]
    struct Input {
        #[serde(rename = "style")]
        style: BorderStyle,
        #[serde(rename = "width")]
        width: f32,
        #[serde(rename = "color")]
        color: Option<Rgb>,
        #[serde(rename = "space")]
        space: f32,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = Border::default();
            Self { style: value.style, width: value.metrics.width, color: value.color, space: value.metrics.space }
        }
    }

    impl<'de> serde::Deserialize<'de> for Border {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Border { style: record.style, color: record.color, metrics: From::from((record.width, record.space)) })
        }
    }

    impl serde::Serialize for Border {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let style_value = &self.style;
            let width_value = &self.metrics.width;
            let color_value = &self.color;
            let space_value = &self.metrics.space;
            let mut fields = output.serialize_struct("Border", 4)?;
            fields.serialize_field("style", style_value)?;
            fields.serialize_field("width", width_value)?;
            fields.serialize_field("color", color_value)?;
            fields.serialize_field("space", space_value)?;
            fields.end()
        }
    }
}

impl Border {
    pub fn single(width: f32) -> Self {
        Self { style: BorderStyle::Single, metrics: BorderMetrics { width, space: 0. }, color: None }
    }

    pub fn with_spacing(mut self, points: f32) -> Self {
        self.metrics.space = points;
        self
    }

    pub fn with_width(mut self, points: f32) -> Self {
        self.metrics.width = points;
        self
    }

    pub fn is_visible(&self) -> bool {
        self.metrics.width > 0.0 && !matches!(self.style, BorderStyle::None)
    }
}

/// The four perimeter edges and two optional internal edges.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Borders {
    pub outer: [Option<Border>; 4],
    pub seams: [Option<Border>; 2],
}

mod borders_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Borders", default)]
    struct Input {
        #[serde(rename = "top")]
        top: Option<Border>,
        #[serde(rename = "left")]
        left: Option<Border>,
        #[serde(rename = "bottom")]
        bottom: Option<Border>,
        #[serde(rename = "right")]
        right: Option<Border>,
        #[serde(rename = "between")]
        between: Option<Border>,
        #[serde(rename = "inside_v")]
        inside_v: Option<Border>,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = Borders::default();
            Self {
                top: value.outer[0],
                left: value.outer[3],
                bottom: value.outer[2],
                right: value.outer[1],
                between: value.seams[0],
                inside_v: value.seams[1],
            }
        }
    }

    impl<'de> serde::Deserialize<'de> for Borders {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Borders { outer: [record.top, record.right, record.bottom, record.left], seams: [record.between, record.inside_v] })
        }
    }

    impl serde::Serialize for Borders {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let top_value = &self.outer[0];
            let left_value = &self.outer[3];
            let bottom_value = &self.outer[2];
            let right_value = &self.outer[1];
            let between_value = &self.seams[0];
            let inside_v_value = &self.seams[1];
            let mut fields = output.serialize_struct("Borders", 6)?;
            fields.serialize_field("top", top_value)?;
            fields.serialize_field("left", left_value)?;
            fields.serialize_field("bottom", bottom_value)?;
            fields.serialize_field("right", right_value)?;
            fields.serialize_field("between", between_value)?;
            fields.serialize_field("inside_v", inside_v_value)?;
            fields.end()
        }
    }
}

impl Borders {
    pub fn box_(stroke: Border) -> Self {
        Self { outer: [Some(stroke); 4], seams: [None; 2] }
    }

    pub fn all(stroke: Border) -> Self {
        Self { outer: [Some(stroke); 4], seams: [Some(stroke); 2] }
    }

    fn perimeter(&self) -> impl Iterator<Item = &Border> {
        self.outer.iter().flatten()
    }

    fn inner(&self) -> impl Iterator<Item = &Border> {
        self.seams.iter().flatten()
    }

    pub fn any_visible(&self) -> bool {
        self.perimeter().chain(self.inner()).any(Border::is_visible)
    }

    /// Padding on a perimeter edge occupies space even with no stroke.
    pub fn takes_room(&self) -> bool {
        self.perimeter().any(|edge| edge.is_visible() || edge.metrics.space.is_finite() && edge.metrics.space > 0.0)
            || self.inner().any(Border::is_visible)
    }

    /// Keep inherited edges when a patch leaves them unspecified.
    pub fn overlay(&mut self, patch: &Self) {
        let incoming = patch.outer.iter().chain(&patch.seams);
        for (active, prescribed) in self.outer.iter_mut().chain(&mut self.seams).zip(incoming) {
            if let Some(stroke) = prescribed {
                *active = Some(*stroke);
            }
        }
    }
}

/// A list definition and its nesting level. Definition zero suppresses an inherited list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NumRef {
    packed: u64,
}

impl NumRef {
    const INHERITED_DEFINITION: u64 = 1 << 63;

    pub const fn new(definition: u32, depth: u8) -> Self {
        Self { packed: (definition as u64) << 8 | depth as u64 }
    }

    /// An imported level that still needs a list definition from the paragraph style.
    pub const fn inherited_definition(depth: u8) -> Self {
        Self { packed: Self::INHERITED_DEFINITION | depth as u64 }
    }

    pub const fn awaits_inherited_definition(self) -> bool {
        self.packed & Self::INHERITED_DEFINITION != 0
    }

    pub const fn num(self) -> u32 {
        if self.awaits_inherited_definition() {
            // Keep the legacy wire value for references retained in stored imported content.
            u32::MAX
        } else {
            (self.packed >> 8) as u32
        }
    }

    pub const fn level(self) -> u8 {
        self.packed as u8
    }

    pub fn set_definition(&mut self, definition: u32) {
        *self = Self::new(definition, self.level());
    }

    pub fn set_level(&mut self, depth: u8) {
        self.packed = (self.packed & !u64::from(u8::MAX)) | u64::from(depth);
    }
}

mod numref_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "NumRef")]
    struct Input {
        #[serde(rename = "num")]
        num: u32,
        #[serde(rename = "level")]
        level: u8,
    }

    impl<'de> serde::Deserialize<'de> for NumRef {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(NumRef::new(record.num, record.level))
        }
    }

    impl serde::Serialize for NumRef {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let num_value = &self.num();
            let level_value = &self.level();
            let mut fields = output.serialize_struct("NumRef", 2)?;
            fields.serialize_field("num", num_value)?;
            fields.serialize_field("level", level_value)?;
            fields.end()
        }
    }
}

/// A floating text frame. Dimensions, spacing and alignment offsets use points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextFrame {
    pub extent: FrameExtent,
    pub horizontal: FrameAxis,
    pub vertical: FrameAxis,
    pub wrap: String,
    pub anchor_lock: Option<bool>,
}

/// Placement and text clearance on one axis.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FrameAxis {
    pub offset: f32,
    pub alignment: Option<String>,
    pub anchor: String,
    pub padding: f32,
}

impl From<(f32, Option<String>, String, f32)> for FrameAxis {
    fn from((offset, alignment, anchor, padding): (f32, Option<String>, String, f32)) -> Self {
        Self { offset, alignment, anchor, padding }
    }
}

/// Frame dimensions and minimum-versus-exact height.
#[derive(Clone, Debug, PartialEq, Copy, Default)]
pub struct FrameExtent {
    pub w: Option<f32>,
    pub h: Option<f32>,
    pub h_exact: bool,
}

impl From<(Option<f32>, Option<f32>, bool)> for FrameExtent {
    fn from((w, h, h_exact): (Option<f32>, Option<f32>, bool)) -> Self {
        Self { w, h, h_exact }
    }
}

mod textframe_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "TextFrame", default)]
    struct Input {
        #[serde(rename = "w")]
        w: Option<f32>,
        #[serde(rename = "h")]
        h: Option<f32>,
        #[serde(rename = "hExact")]
        h_exact: bool,
        #[serde(rename = "x")]
        x: f32,
        #[serde(rename = "y")]
        y: f32,
        #[serde(rename = "xAlign")]
        x_align: Option<String>,
        #[serde(rename = "yAlign")]
        y_align: Option<String>,
        #[serde(rename = "hAnchor")]
        h_anchor: String,
        #[serde(rename = "vAnchor")]
        v_anchor: String,
        #[serde(rename = "wrap")]
        wrap: String,
        #[serde(rename = "anchorLock")]
        anchor_lock: Option<bool>,
        #[serde(rename = "hSpace")]
        h_space: f32,
        #[serde(rename = "vSpace")]
        v_space: f32,
    }

    impl Default for Input {
        fn default() -> Self {
            let value = TextFrame::default();
            Self {
                w: value.extent.w,
                h: value.extent.h,
                h_exact: value.extent.h_exact,
                x: value.horizontal.offset,
                y: value.vertical.offset,
                x_align: value.horizontal.alignment,
                y_align: value.vertical.alignment,
                h_anchor: value.horizontal.anchor,
                v_anchor: value.vertical.anchor,
                wrap: value.wrap,
                anchor_lock: value.anchor_lock,
                h_space: value.horizontal.padding,
                v_space: value.vertical.padding,
            }
        }
    }

    impl<'de> serde::Deserialize<'de> for TextFrame {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(TextFrame {
                extent: From::from((record.w, record.h, record.h_exact)),
                horizontal: From::from((record.x, record.x_align, record.h_anchor, record.h_space)),
                vertical: From::from((record.y, record.y_align, record.v_anchor, record.v_space)),
                wrap: record.wrap,
                anchor_lock: record.anchor_lock,
            })
        }
    }

    impl serde::Serialize for TextFrame {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let w_value = &self.extent.w;
            let h_value = &self.extent.h;
            let h_exact_value = &self.extent.h_exact;
            let x_value = &self.horizontal.offset;
            let y_value = &self.vertical.offset;
            let x_align_value = &self.horizontal.alignment;
            let y_align_value = &self.vertical.alignment;
            let h_anchor_value = &self.horizontal.anchor;
            let v_anchor_value = &self.vertical.anchor;
            let wrap_value = &self.wrap;
            let anchor_lock_value = &self.anchor_lock;
            let h_space_value = &self.horizontal.padding;
            let v_space_value = &self.vertical.padding;
            let mut fields = output.serialize_struct("TextFrame", 12 + usize::from(!Option::is_none(anchor_lock_value)))?;
            fields.serialize_field("w", w_value)?;
            fields.serialize_field("h", h_value)?;
            fields.serialize_field("hExact", h_exact_value)?;
            fields.serialize_field("x", x_value)?;
            fields.serialize_field("y", y_value)?;
            fields.serialize_field("xAlign", x_align_value)?;
            fields.serialize_field("yAlign", y_align_value)?;
            fields.serialize_field("hAnchor", h_anchor_value)?;
            fields.serialize_field("vAnchor", v_anchor_value)?;
            fields.serialize_field("wrap", wrap_value)?;
            if !Option::is_none(anchor_lock_value) {
                fields.serialize_field("anchorLock", anchor_lock_value)?;
            } else {
                fields.skip_field("anchorLock")?;
            }
            fields.serialize_field("hSpace", h_space_value)?;
            fields.serialize_field("vSpace", v_space_value)?;
            fields.end()
        }
    }
}

fn receive<T: Clone>(current: &mut Option<T>, patch: &Option<T>) {
    if let Some(value) = patch {
        match current {
            Some(current) => current.clone_from(value),
            None => *current = Some(value.clone()),
        }
    }
}

macro_rules! paragraph_property_merge {
    (inherited, $dst:expr, $src:expr) => {
        receive($dst, $src);
    };
    (tabs, $dst:expr, $src:expr) => {};
    (tracking, $dst:expr, $src:expr) => {};
    (local, $dst:expr, $src:expr) => {};
}

macro_rules! paragraph_property_format {
    (tracking, $value:expr) => {
        None
    };
    ($mode:ident, $value:expr) => {
        $value.clone()
    };
}

macro_rules! paragraph_properties {
    ($($(#[$note:meta])* $mode:ident $name:ident: $ty:ty,)*) => {
        /// Direct paragraph formatting. Absent fields inherit their style values.
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct ParaProps {
            $(
                $(#[$note])*
                #[serde(skip_serializing_if = "Option::is_none")]
                pub $name: Option<$ty>,
            )*
        }

        impl ParaProps {
            /// Apply style fields while leaving the existing tab stops for separate resolution.
            pub fn overlay_without_tabs(&mut self, patch: &Self) {
                $(paragraph_property_merge!($mode, &mut self.$name, &patch.$name);)*
                if patch.shading.is_some() || patch.shading_detail.is_some() {
                    self.shading = patch.shading;
                    self.shading_detail = patch.shading_detail;
                }
            }

            #[doc(hidden)]
            pub fn formatting_difference(mut self, before: &Self) -> Self {
                $(if before.$name == self.$name { self.$name = None; })*
                self
            }

            /// Extract formatting without copying potentially nested revision snapshots.
            pub fn formatting(&self) -> Self {
                Self { $($name: paragraph_property_format!($mode, self.$name),)* }
            }
        }
    };
}

paragraph_properties! {
    inherited style: String,
    inherited align: Align,
    inherited indent_left: f32,
    inherited indent_right: f32,
    inherited indent_first: f32,
    /// Leading-edge indentation measured in characters. Nonzero character values override points.
    inherited indent_left_chars: f32,
    inherited indent_right_chars: f32,
    /// A negative character indent hangs the first line.
    inherited indent_first_chars: f32,
    inherited space_before: f32,
    inherited space_after: f32,
    /// Before/after spacing in lines. Zero overrides an inherited value.
    inherited space_before_lines: f32,
    inherited space_after_lines: f32,
    inherited space_before_auto: bool,
    inherited space_after_auto: bool,
    inherited line_spacing: LineSpacing,
    /// Collapse before/after spacing between paragraphs of the same style.
    inherited contextual_spacing: bool,
    /// Use the inside and outside indents of facing pages.
    inherited mirror_indents: bool,
    inherited adjust_right_indent: bool,
    inherited keep_next: bool,
    inherited keep_lines: bool,
    inherited page_break_before: bool,
    inherited widow_control: bool,
    /// Heading depth encoded as 0 to 8. Value 9 indicates body text.
    inherited outline_level: u8,
    /// Identifier of an HTML division in the Word web settings part.
    local html_division: i32,
    local table_regions: u16,
    inherited numbering: NumRef,
    /// Tab-stop changes can be applied separately during style resolution.
    tabs tabs: Vec<TabStop>,
    local shading: Rgb,
    /// Explicit automatic or patterned shading, retained when saving a DOCX.
    local shading_detail: Shading,
    inherited borders: Borders,
    inherited suppress_hyphens: bool,
    inherited suppress_line_numbers: bool,
    inherited bidi: bool,
    inherited text_direction: ParagraphTextDirection,
    /// Number of lines occupied by a drop cap. Zero disables it.
    inherited drop_cap: u8,
    inherited drop_cap_margin: bool,
    inherited drop_cap_distance: f32,
    inherited drop_cap_font: String,
    inherited frame: TextFrame,
    /// East Asian punctuation breaking and hanging controls.
    inherited kinsoku: bool,
    inherited word_wrap: bool,
    inherited overflow_punct: bool,
    inherited top_line_punct: bool,
    #[serde(rename = "autoSpaceDE")]
    inherited auto_space_de: bool,
    #[serde(rename = "autoSpaceDN")]
    inherited auto_space_dn: bool,
    tracking num_change: Box<NumChange>,
    tracking fmt_change: Box<PropChange<ParaProps>>,
    inherited snap_to_grid: bool,
    inherited text_alignment: TextAlignment,
    /// Continuation of the current list item, without a new list label.
    local list_item: u8,
    /// Kashida expansion preference for Arabic justification.
    inherited kashida: Kashida,
}

impl ParaProps {
    pub fn overlay(&mut self, patch: &Self) {
        self.overlay_without_tabs(patch);
        receive(&mut self.tabs, &patch.tabs);
    }

    pub fn overlaid(mut self, patch: &Self) -> Self {
        self.overlay(patch);
        self
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Set explicit zeroes so inherited character measurements cannot override point measurements.
    pub fn cancel_char_indents(&mut self, left: bool, right: bool, first: bool) {
        if left {
            self.indent_left_chars = Some(0.0);
        }
        if right {
            self.indent_right_chars = Some(0.0);
        }
        if first {
            self.indent_first_chars = Some(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_numbering_can_be_resolved_without_changing_the_numref_wire_shape() {
        let mut pending = NumRef::inherited_definition(2);
        assert_eq!(std::mem::size_of::<NumRef>(), 8);
        pending.set_level(3);
        assert!(pending.awaits_inherited_definition());
        assert_eq!(pending.level(), 3);

        let legacy: NumRef = serde_json::from_str(r#"{"num":4294967295,"level":3}"#).unwrap();
        assert!(!legacy.awaits_inherited_definition());
        assert_ne!(legacy, pending);

        pending.set_definition(17);
        assert!(!pending.awaits_inherited_definition());
        let encoded = serde_json::to_value(pending).unwrap();
        assert_eq!(encoded, serde_json::json!({"num": 17, "level": 3}));
        assert_eq!(serde_json::from_value::<NumRef>(encoded).unwrap(), pending);
    }

    #[test]
    fn formatting_preserves_continuation_and_ignores_revision_history() {
        let patch = ParaProps { list_item: Some(3), bidi: Some(false), ..Default::default() };
        let mut base = ParaProps { list_item: Some(1), bidi: Some(true), ..Default::default() };
        base.fmt_change = Some(Box::new(PropChange { edit: From::from((19, patch.clone())) }));
        base.overlay(&patch);
        assert_eq!((base.list_item, base.bidi), (Some(1), Some(false)));
        assert!(base.fmt_change.is_some());
        let selection_style = base.formatting();
        assert_eq!(selection_style.list_item, Some(1));
        assert!(selection_style.fmt_change.is_none());
    }

    #[test]
    fn wire_names_use_canonical_border_style_and_match_positive_padding_behavior() {
        assert_eq!(BorderStyle::from_ooxml("none").ooxml(), "nil");
        let padding = Border { metrics: From::from((0., 8.)), ..Default::default() };
        let mut border = Borders { seams: [None, Some(padding)], ..Default::default() };
        assert!(!border.takes_room());
        border.overlay(&Borders { outer: [Some(padding), None, None, None], ..Default::default() });
        assert!(border.takes_room());
        assert!(!border.any_visible());
    }

    #[test]
    fn serialization_recognizes_both_legacy_spacing_keys() {
        let values = r#"{"autoSpaceDE":false,"autoSpaceDN":true,"tabs":[{"pos":18}],"indentLeftChars":3,"listItem":0}"#;
        let mut formatting: ParaProps = serde_json::from_str(values).unwrap();
        assert_eq!(formatting.auto_space_de, Some(false));
        assert_eq!(formatting.auto_space_dn, Some(true));
        assert_eq!(formatting.tabs.as_ref().unwrap()[0].appearance.leader, TabLeader::None);
        formatting.cancel_char_indents(true, false, false);
        let wire = serde_json::to_value(formatting).unwrap();
        assert_eq!(wire["autoSpaceDE"], false);
        assert_eq!(wire["autoSpaceDN"], true);
        assert_eq!(wire["indentLeftChars"], 0.0);
        assert_eq!(wire["listItem"], 0);
    }
}
