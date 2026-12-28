//! Table formatting as stored in a document. Measurement fields stay in points.
//! Layout applies its width and height limits after resolving percentages and styles.

use super::PropChange;
use super::{Align, Border, Borders, Shading};
use super::{Deserialize, Rgb, Serialize};
use crate::para::{Anchor, FloatAlign};

crate::file_choices::native_choices! {
    /// Vertical position of the cell contents within its available height.
    #[derive(Hash)]
    VAlign default Top using Slots3 {
        Top = N0: "top",
        Center = N1: "center",
        Bottom = N2: "bottom",
    }
}

const ANCHOR_TABLE: [(VAlign, &str); 3] = [(VAlign::Top, "t"), (VAlign::Center, "ctr"), (VAlign::Bottom, "b")];

/// Position of body text on the vertical axis of a DrawingML shape.
pub fn valign_from_anchor(value: &str) -> VAlign {
    let name = if value == "dist" { "ctr" } else { value };
    ANCHOR_TABLE.iter().find_map(|&(alignment, token)| (token == name).then_some(alignment)).unwrap_or_default()
}

pub fn anchor_ooxml(value: VAlign) -> &'static str {
    let index = match value {
        VAlign::Top => 0,
        VAlign::Center => 1,
        VAlign::Bottom => 2,
    };
    ANCHOR_TABLE[index].1
}

#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextDirection {
    #[default]
    Horizontal,
    #[cfg_attr(not(feature = "reader-schema"), serde(alias = "downLeftToRight"))]
    Down,
    #[cfg(feature = "reader-schema")]
    DownLeftToRight,
    Up,
}

impl TextDirection {
    // Readers preserve the column order of rotated Mongolian text. Editor documents
    // from either schema can display the same downward orientation.
    #[cfg(feature = "reader-schema")]
    const VERTICAL_LTR: Self = Self::DownLeftToRight;
    #[cfg(not(feature = "reader-schema"))]
    const VERTICAL_LTR: Self = Self::Down;

    pub fn from_ooxml(value: &str) -> Self {
        match value {
            "tbLrV" | "lrV" => Self::VERTICAL_LTR,
            "btLr" | "lr" => Self::Up,
            "tbRl" | "tbRlV" | "rl" | "rlV" => Self::Down,
            _ => Self::Horizontal,
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            Self::Up => "btLr",
            Self::Down => "tbRl",
            Self::Horizontal => "lrTb",
            #[cfg(feature = "reader-schema")]
            Self::DownLeftToRight => "tbLrV",
        }
    }

    pub fn next(self) -> Self {
        const ROTATION_CYCLE: [TextDirection; 3] = [TextDirection::Horizontal, TextDirection::Down, TextDirection::Up];
        let slot = ROTATION_CYCLE.iter().position(|&entry| entry == self);
        ROTATION_CYCLE[slot.map_or(2, |current| (current + 1) % ROTATION_CYCLE.len())]
    }

    pub fn is_turned(self) -> bool {
        self != Self::Horizontal
    }
}

#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextVert {
    #[default]
    Horz,
    #[cfg_attr(not(feature = "reader-schema"), serde(alias = "vertLeftToRight"))]
    Vert,
    Vert270,
    Stacked,
    #[cfg(feature = "reader-schema")]
    VertLeftToRight,
}

impl TextVert {
    #[cfg(feature = "reader-schema")]
    const MONGOLIAN: Self = Self::VertLeftToRight;
    #[cfg(not(feature = "reader-schema"))]
    const MONGOLIAN: Self = Self::Vert;

    pub fn from_ooxml(value: &str) -> Self {
        match value {
            "wordArtVert" | "wordArtVertRtl" => Self::Stacked,
            "vert270" => Self::Vert270,
            "mongolianVert" => Self::MONGOLIAN,
            "eaVert" | "vert" => Self::Vert,
            _ => Self::Horz,
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            Self::Stacked => "wordArtVert",
            Self::Vert270 => "vert270",
            Self::Vert => "vert",
            Self::Horz => "horz",
            #[cfg(feature = "reader-schema")]
            Self::VertLeftToRight => "mongolianVert",
        }
    }

    /// A stacked column has upright glyphs. Only the rotated modes turn the text.
    pub fn turn(self) -> TextDirection {
        match self {
            Self::Stacked | Self::Horz => TextDirection::Horizontal,
            Self::Vert270 => TextDirection::Up,
            Self::Vert => TextDirection::Down,
            #[cfg(feature = "reader-schema")]
            Self::VertLeftToRight => TextDirection::DownLeftToRight,
        }
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    HeightRule default Auto using Slots3 {
        /// Use the content height.
        Auto = N0: "auto",
        AtLeast = N1: "atLeast",
        Exact = N2: "exact",
    }
}

crate::file_choices::native_choices! {
    #[derive(Hash)]
    VMerge default None using Slots3 {
        /// Unmerged cell.
        None = N0: "none",
        /// First row in the merged region.
        Restart = N1: "restart",
        Continue = N2: "continue",
    }
}

/// One of the six independently selectable table style conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableLookOption {
    HeaderRow,
    TotalRow,
    FirstColumn,
    LastColumn,
    BandedRows,
    BandedColumns,
}

impl TableLookOption {
    /// Word XML attributes in format order. The last two disable their condition.
    pub const WORD_ATTRIBUTES: [(Self, &'static str, bool); 6] = [
        (Self::HeaderRow, "w:firstRow", false),
        (Self::TotalRow, "w:lastRow", false),
        (Self::FirstColumn, "w:firstColumn", false),
        (Self::LastColumn, "w:lastColumn", false),
        (Self::BandedRows, "w:noHBand", true),
        (Self::BandedColumns, "w:noVBand", true),
    ];

    pub const SETTINGS: [(&'static str, Self); 6] = [
        ("headerRow", Self::HeaderRow),
        ("totalRow", Self::TotalRow),
        ("bandedRows", Self::BandedRows),
        ("firstColumn", Self::FirstColumn),
        ("lastColumn", Self::LastColumn),
        ("bandedColumns", Self::BandedColumns),
    ];

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// Active conditions stored as positive bits, including row and column bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedLook", into = "SavedLook")]
pub struct TableLook {
    enabled: u8,
}

impl Default for TableLook {
    fn default() -> Self {
        use TableLookOption::*;
        Self::with_enabled([HeaderRow, FirstColumn, BandedRows])
    }
}

impl TableLook {
    pub fn with_enabled(values: impl IntoIterator<Item = TableLookOption>) -> Self {
        Self { enabled: values.into_iter().fold(0, |mask, option| mask | option.bit()) }
    }

    pub const fn from_word_mask(mask: u16) -> Self {
        // Word's highest two meaningful bits disable their banding options.
        let [low, high] = mask.to_le_bytes();
        let options = (low >> 5) | (high << 3);
        Self { enabled: (options ^ 0x30) & 0x3f }
    }

    pub const fn includes(self, option: TableLookOption) -> bool {
        self.enabled & option.bit() != 0
    }

    pub fn set(&mut self, option: TableLookOption, enabled: bool) {
        let bit = option.bit();
        self.enabled = if enabled { self.enabled | bit } else { self.enabled & !bit };
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default, rename = "TableLook", rename_all = "camelCase")]
struct SavedLook {
    header_row: bool,
    total_row: bool,
    banded_rows: bool,
    first_column: bool,
    last_column: bool,
    banded_columns: bool,
}

impl Default for SavedLook {
    fn default() -> Self {
        TableLook::default().into()
    }
}

impl From<SavedLook> for TableLook {
    fn from(saved: SavedLook) -> Self {
        use TableLookOption::*;
        Self::with_enabled(
            [
                (HeaderRow, saved.header_row),
                (TotalRow, saved.total_row),
                (FirstColumn, saved.first_column),
                (LastColumn, saved.last_column),
                (BandedRows, saved.banded_rows),
                (BandedColumns, saved.banded_columns),
            ]
            .into_iter()
            .filter_map(|(option, enabled)| enabled.then_some(option)),
        )
    }
}

impl From<TableLook> for SavedLook {
    fn from(value: TableLook) -> Self {
        use TableLookOption::*;
        Self {
            header_row: value.includes(HeaderRow),
            total_row: value.includes(TotalRow),
            banded_rows: value.includes(BandedRows),
            first_column: value.includes(FirstColumn),
            last_column: value.includes(LastColumn),
            banded_columns: value.includes(BandedColumns),
        }
    }
}

/// An optional table placement record. Distances use left, top, right, bottom order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TableFloat {
    pub h_rel: Anchor,
    pub v_rel: Anchor,
    pub x: f32,
    pub y: f32,
    pub h_align: Option<FloatAlign>,
    pub v_align: Option<FloatAlign>,
    pub dist: [f32; 4],
    pub overlap: bool,
}
impl TableFloat {
    /// Limit the text exclusion distance on each side to 22 inches.
    pub fn dist_from_text(&self) -> [f32; 4] {
        const MAX_GAP_PT: f32 = 22.0 * 72.0;
        self.dist.map(|gap| match gap {
            n if n.is_finite() => n.clamp(0.0, MAX_GAP_PT),
            _ => 0.0,
        })
    }
}

/// The storage schema distinguishes nullable fields from fields that disappear
/// when unset. Keeping that choice on each field preserves older saved documents.
macro_rules! properties {
    ($(#[$doc:meta])* $name:ident { $($(#[$field:meta])* $key:ident : $ty:ty),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct $name {
            $( $(#[$field])* pub $key: $ty, )*
        }
    };
}

/// Indent forms whose wire value differs from an ordinary point measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableIndentKind {
    Unspecified,
    Zero,
    Percent,
    Auto,
}

impl TableIndentKind {
    pub fn ooxml(self) -> Option<&'static str> {
        match self {
            Self::Unspecified => None,
            Self::Zero => Some("nil"),
            Self::Percent => Some("pct"),
            Self::Auto => Some("auto"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableIndent {
    pub kind: TableIndentKind,
    pub value: Option<i16>,
}

impl TableIndent {
    pub fn points(self) -> Option<f32> {
        match self.kind {
            TableIndentKind::Zero => Some(0.0),
            TableIndentKind::Auto | TableIndentKind::Percent => None,
            // Documents without a unit retain the record. Treat its numeric
            // measurement as twips, the ordinary unit for table indents.
            TableIndentKind::Unspecified => self.value.map(|twips| f32::from(twips) / 20.0),
        }
    }
}

properties! {
    /// Shared formatting for the entire table.
    TableProps {
        style: Option<String>,
        /// Absolute preferred width in points. A percentage, when present, wins.
        width: Option<f32>,
        width_pct: Option<f32>,
        align: Option<Align>,
        indent: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        indent_detail: Option<TableIndent>,
        borders: Option<Borders>,
        /// Top, left, bottom and right cell insets.
        cell_margins: Option<[f32; 4]>,
        /// Distance between cell boundaries, in points.
        #[serde(skip_serializing_if = "Option::is_none")]
        cell_spacing: Option<f32>,
        fixed: bool,
        /// A row can request automatic layout even in a fixed-width table.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        explicit_autofit: bool,
        look: TableLook,
        shading: Option<Rgb>,
        caption: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        float: Option<TableFloat>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fmt_change: Option<Box<PropChange<TableProps>>>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        bidi_visual: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        space_before: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        space_after: Option<f32>,
    }
}

properties! {
    /// Overrides and revision information carried by an individual table row.
    RowProps {
        /// Original row editing session and paragraph identifiers, in OOXML order.
        #[serde(skip_serializing_if="Option::is_none")]
        office_ids:Option<Box<[Option<u32>;6]>>,
        height: Option<f32>,
        height_rule: HeightRule,
        header: bool,
        cant_split: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        allow_split_override: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        table_regions: Option<u16>,
        #[serde(skip_serializing_if = "Option::is_none")]
        exceptions: Option<Box<TableProps>>,
        /// Overrides both table spacing and the row's table property exceptions.
        #[serde(skip_serializing_if = "Option::is_none")]
        cell_spacing: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        align: Option<Align>,
        /// Leading and trailing grid gaps may have their own preferred widths.
        #[serde(skip_serializing_if = "empty_grid")]
        grid_before: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        w_before: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        w_before_pct: Option<f32>,
        #[serde(skip_serializing_if = "empty_grid")]
        grid_after: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        w_after: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        w_after_pct: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fmt_change: Option<Box<PropChange<RowProps>>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ins: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        del: Option<u32>,
    }
}

fn empty_grid(columns: &u32) -> bool {
    *columns == 0
}

crate::file_choices::file_choices! {
    /// Saved merge states use full names. The Word revision uses abbreviated tokens.
    MergeMark, ooxml, parse_merge {
        Continue => "cont",
        Restart => "rest",
    }
}

impl MergeMark {
    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::parse_merge(value)
    }
}

/// Vertical merge state on either side of a tracked change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedMerge", into = "SavedMerge")]
pub struct CellMergeChange {
    pub rev: u32,
    markers: MergeMarkers,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MergeMarkers {
    previous: Option<MergeMark>,
    current: Option<MergeMark>,
}

impl CellMergeChange {
    pub const fn new(rev: u32, current: Option<MergeMark>, previous: Option<MergeMark>) -> Self {
        Self { rev, markers: MergeMarkers { previous, current } }
    }

    pub const fn previous(self) -> Option<MergeMark> {
        self.markers.previous
    }

    pub const fn current(self) -> Option<MergeMark> {
        self.markers.current
    }

    pub const fn with_revision(mut self, rev: u32) -> Self {
        self.rev = rev;
        self
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default, rename = "CellMergeChange", rename_all = "camelCase")]
struct SavedMerge {
    rev: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    v_merge: Option<MergeMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    v_merge_orig: Option<MergeMark>,
}

impl From<SavedMerge> for CellMergeChange {
    fn from(saved: SavedMerge) -> Self {
        Self::new(saved.rev, saved.v_merge, saved.v_merge_orig)
    }
}

impl From<CellMergeChange> for SavedMerge {
    fn from(value: CellMergeChange) -> Self {
        Self { rev: value.rev, v_merge: value.current(), v_merge_orig: value.previous() }
    }
}

/// Source theme reference for a cell. A direct color edit supersedes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellThemeFill {
    pub slot: u8,
    pub tint: Option<u8>,
    pub shade: Option<u8>,
    pub resolved: Rgb,
}

impl CellThemeFill {
    /// Positions stored in the source theme's color mapping.
    pub const SLOTS: [&'static str; 12] = {
        use super::ShadingTheme as Theme;
        [
            Theme::Text1.ooxml(),
            Theme::Background1.ooxml(),
            Theme::Text2.ooxml(),
            Theme::Background2.ooxml(),
            Theme::Accent1.ooxml(),
            Theme::Accent2.ooxml(),
            Theme::Accent3.ooxml(),
            Theme::Accent4.ooxml(),
            Theme::Accent5.ooxml(),
            Theme::Accent6.ooxml(),
            Theme::Hyperlink.ooxml(),
            Theme::FollowedHyperlink.ooxml(),
        ]
    };
}

/// Strokes connecting the physical corners of a table cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CellDiagonalBorders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_left_to_bottom_right: Option<Border>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_right_to_bottom_left: Option<Border>,
}

impl CellDiagonalBorders {
    pub fn overlay(&mut self, newer: Self) {
        self.top_left_to_bottom_right = newer.top_left_to_bottom_right.or(self.top_left_to_bottom_right);
        self.top_right_to_bottom_left = newer.top_right_to_bottom_left.or(self.top_right_to_bottom_left);
    }
}

properties! {
    /// Formatting of one logical cell. The grid span can cover multiple columns.
    CellProps {
        width: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        width_pct: Option<f32>,
        span: u32,
        vmerge: VMerge,
        #[serde(skip_serializing_if = "Option::is_none")]
        table_regions: Option<u16>,
        shading: Option<Rgb>,
        /// Source shading mask beside its RGB preview. Overrides an inherited fill.
        #[serde(skip_serializing_if = "Option::is_none")]
        shading_record: Option<Shading>,
        #[serde(skip_serializing_if = "Option::is_none")]
        theme_fill: Option<CellThemeFill>,
        borders: Option<Borders>,
        #[serde(skip_serializing_if = "Option::is_none")]
        diagonal_borders: Option<Box<CellDiagonalBorders>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        valign: Option<VAlign>,
        margins: Option<[f32; 4]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        partial_margins: Option<[Option<f32>; 4]>,
        text_direction: TextDirection,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        text_direction_set: bool,
        no_wrap: bool,
        /// An explicit wrapping override survives a style that disables wrapping.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        no_wrap_set: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        hide_mark: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        fmt_change: Option<Box<PropChange<CellProps>>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        merge_change: Option<CellMergeChange>,
        #[serde(skip_serializing_if = "Option::is_none")]
        picture: Option<Box<CellPicture>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ins: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        del: Option<u32>,
    }
}

impl CellProps {
    /// Points for each side in top, left, bottom, right order.
    pub fn resolved_margins(&self, defaults: [f32; 4]) -> [f32; 4] {
        match (self.margins, self.partial_margins) {
            (Some(all), _) => all,
            (None, None) => defaults,
            (None, Some(sides)) => {
                let mut resolved = defaults;
                for (side, new) in resolved.iter_mut().zip(sides) {
                    if let Some(value) = new {
                        *side = value;
                    }
                }
                resolved
            }
        }
    }
}

crate::file_choices::native_choices! {
    PictureRepeat default None using Slots3 {
        None = N0: "none",
        Tile = N1: "tile",
        Stretch = N2: "stretch",
    }
}

properties! {
    /// Background image geometry and alignment fractions within a cell.
    CellPicture {
        media: String,
        size: [f32; 2],
        repeat: PictureRepeat,
        align: [f32; 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directional_aliases_match_the_active_schema() {
        for token in ["tbLrV", "lrV"] {
            let direction = TextDirection::from_ooxml(token);
            assert!(direction.is_turned());
            assert_eq!(direction.next(), TextDirection::Up);
            assert_eq!(direction.ooxml(), if cfg!(feature = "reader-schema") { "tbLrV" } else { "tbRl" });
        }
        let saved: TextVert = serde_json::from_str(r#""vertLeftToRight""#).unwrap();
        assert_eq!(saved, TextVert::from_ooxml("mongolianVert"));
        assert_eq!(TextVert::from_ooxml("eaVert").turn(), TextDirection::Down);
        assert_eq!(valign_from_anchor("dist"), VAlign::Center);
    }

    #[test]
    fn cell_margins_resolve_one_side_at_a_time_and_ignore_revisions() {
        let cell: CellProps =
            serde_json::from_str(r#"{"partialMargins":[null,8.5,null,2],"ins":73,"mergeChange":{"rev":0,"vMergeOrig":"restart"}}"#).unwrap();
        assert_eq!(cell.resolved_margins([1., 2., 3., 4.]), [1., 8.5, 3., 2.]);
        let full = CellProps { margins: Some([2.; 4]), ..cell };
        assert_eq!(full.resolved_margins([0.; 4]), [2.; 4]);
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(json["ins"], 73);
        assert_eq!(json["mergeChange"]["vMergeOrig"], "restart");
        assert!(json.get("del").is_none());
    }

    #[test]
    fn floating_gaps_are_finite_and_bounded() {
        let placement = TableFloat { dist: [f32::INFINITY, f32::NAN, 1585., -40.], ..Default::default() };
        assert_eq!(placement.dist_from_text(), [0., 0., 1584., 0.]);
    }
}
