//! SpreadsheetML styles, theme colors, worksheet view metadata, and Excel
//! number/date display formatting.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use gridcraft_engine::{
    core::{DateSystem, Value},
    numfmt::{MAX_FORMAT_CODE_CHARS, NumberFormat, format_value},
};
use opc::LazyPackage;
use serde::{Deserialize, Serialize};
use xml_tree::{Canonical, Doctype, El, Local, Options};

use super::{CellKind, comments::CellComment, session::freeze_panes};

pub(super) const ADVANCED_FILTER_EXTENSION: &str = "urn:skaf:worksheet-advanced-filter";

pub(super) fn advanced_filter_element(sheet: &El) -> Option<&El> {
    sheet.child(Local("extLst"))?
        .children(Local("ext"))
        .find(|ext| ext.attr("uri") == Some(ADVANCED_FILTER_EXTENSION))?
        .child(Local("filter"))
}

pub(super) fn advanced_filter_rows(filter: &El) -> BTreeSet<u32> {
    filter.children(Local("formula"))
        .filter(|item| item.attr("kind") == Some("row"))
        .filter_map(|item| {
            let text = item.deep_text();
            let (first, last) = text.split_once(':')?;
            let first = first.trim_start_matches('$').parse::<u32>().ok()?.checked_sub(1)?;
            let last = last.trim_start_matches('$').parse::<u32>().ok()?.checked_sub(1)?;
            (first == last && first < super::grid::MAX_ROWS).then_some(first)
        })
        .collect()
}

const THEME_NAMES: Canonical<'static> = Canonical::new(&[
    ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
    ("a", "http://purl.oclc.org/ooxml/drawingml/main"),
]);

/// Default Excel column width in logical pixels (8.43 chars in 11pt Calibri ≈ 64px).
pub const DEFAULT_COL_WIDTH_PX: f64 = 64.0;
/// Default Excel row height in logical pixels (15pt × 4/3 = 20px).
pub const DEFAULT_ROW_HEIGHT_PX: f64 = 20.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HorizontalAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    Fill,
    Justify,
    CenterContinuous,
    Distributed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerticalAlign {
    Top,
    Center,
    #[default]
    Bottom,
    Justify,
    Distributed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOrientation {
    /// Positive angles tilt counterclockwise. Negative angles tilt clockwise.
    Degrees(i8),
    /// Stack upright characters from top to bottom.
    Vertical,
}

impl Default for TextOrientation {
    fn default() -> Self {
        Self::Degrees(0)
    }
}

impl TextOrientation {
    fn from_xlsx(rotation: u8) -> Self {
        match rotation {
            0..=90 => Self::Degrees(rotation as i8),
            91..=180 => Self::Degrees((90 - i16::from(rotation)) as i8),
            255 => Self::Vertical,
            _ => Self::default(),
        }
    }

    pub(super) fn xlsx_rotation(self) -> Option<u8> {
        match self {
            Self::Degrees(angle @ 0..=90) => Some(angle as u8),
            Self::Degrees(angle @ -90..=-1) => Some((90 - i16::from(angle)) as u8),
            Self::Degrees(_) => None,
            Self::Vertical => Some(255),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BorderStyle {
    Hair,
    Thin,
    Medium,
    Thick,
    Double,
    Dotted,
    Dashed,
    MediumDashed,
    DashDot,
    MediumDashDot,
    DashDotDot,
    MediumDashDotDot,
    SlantDashDot,
}

impl BorderStyle {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "hair" => Some(Self::Hair),
            "thin" => Some(Self::Thin),
            "medium" => Some(Self::Medium),
            "thick" => Some(Self::Thick),
            "double" => Some(Self::Double),
            "dotted" => Some(Self::Dotted),
            "dashed" => Some(Self::Dashed),
            "mediumDashed" => Some(Self::MediumDashed),
            "dashDot" => Some(Self::DashDot),
            "mediumDashDot" => Some(Self::MediumDashDot),
            "dashDotDot" => Some(Self::DashDotDot),
            "mediumDashDotDot" => Some(Self::MediumDashDotDot),
            "slantDashDot" => Some(Self::SlantDashDot),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BorderEdge {
    pub style: BorderStyle,
    /// Explicit `0xRRGGBB` color, or `None` for Excel's automatic foreground border color.
    pub color: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellBorders {
    pub top: Option<BorderEdge>,
    pub bottom: Option<BorderEdge>,
    pub left: Option<BorderEdge>,
    pub right: Option<BorderEdge>,
}

impl CellBorders {
    pub fn is_empty(&self) -> bool {
        self.top.is_none() && self.bottom.is_none() && self.left.is_none() && self.right.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FontStyle {
    pub family: Option<String>,
    pub size_pt: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Explicit `0xRRGGBB` color, or `None` for automatic text color.
    pub color: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellAlignment {
    pub horizontal: HorizontalAlign,
    pub vertical: VerticalAlign,
    pub wrap_text: bool,
    pub indent: u8,
    pub orientation: TextOrientation,
}

impl CellAlignment {
    /// Indentation in XLSX requires left, right, or distributed alignment.
    pub fn set_indent(&mut self, indent: u8) {
        self.indent = indent;
        if indent != 0
            && !matches!(
                self.horizontal,
                HorizontalAlign::Left | HorizontalAlign::Right | HorizontalAlign::Distributed
            )
        {
            self.horizontal = HorizontalAlign::Left;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CellStyle {
    pub font: FontStyle,
    /// Solid fill `0xRRGGBB`, or `None` for transparent/default cell background.
    pub fill: Option<u32>,
    pub borders: CellBorders,
    pub alignment: CellAlignment,
    pub num_fmt_id: u32,
    pub num_fmt: Option<String>,
}

impl CellStyle {
    /// Set a standard Excel number format by its built-in identifier.
    pub fn set_builtin_number_format(&mut self, id: u32) {
        if let Some(code) = builtin_num_fmt(id) {
            self.num_fmt_id = id;
            self.num_fmt = Some(code.to_owned());
        }
    }

    /// Set an Excel format code. The writer assigns workbook-local IDs to custom codes.
    pub fn set_number_format(&mut self, code: &str) {
        let current = self.num_fmt.as_deref().or_else(|| builtin_num_fmt(self.num_fmt_id));
        if current == Some(code) {
            return;
        }
        if code.eq_ignore_ascii_case("General") {
            self.set_builtin_number_format(0);
        } else if let Some(id) = (1..CUSTOM_NUMBER_FORMAT_START)
            .find(|&id| builtin_num_fmt(id) == Some(code))
        {
            self.set_builtin_number_format(id);
        } else {
            self.num_fmt_id = CUSTOM_NUMBER_FORMAT_START;
            self.num_fmt = Some(code.to_owned());
        }
    }

    /// Resolve the code used for display, including the implicit General format.
    pub fn number_format_code(&self) -> &str {
        self.num_fmt
            .as_deref()
            .or_else(|| builtin_num_fmt(self.num_fmt_id))
            .unwrap_or("General")
    }

    /// Whether this value is displayed as a calendar date.
    pub fn displays_calendar_date(&self, value: f64) -> bool {
        NumberFormat::parse_cached(self.number_format_code())
            .date_shape(value)
            .is_some_and(|(date, _)| date)
    }

    /// Check the length and delimiters of an Excel format before storing it.
    pub fn valid_number_format(code: &str) -> bool {
        if code.trim().is_empty()
            || code.encode_utf16().count() > MAX_FORMAT_CODE_CHARS
            || !code.chars().all(|ch| xml_tree::is_xml_char(ch) && !ch.is_control())
        {
            return false;
        }
        let mut sections = 1;
        let mut mode = FormatMode::Code;
        let mut chars = code.chars();
        while let Some(ch) = chars.next() {
            mode = match (mode, ch) {
                (FormatMode::Code, '"') => FormatMode::Quoted,
                (FormatMode::Quoted, '"') => FormatMode::Code,
                (FormatMode::Code, '[') => FormatMode::Bracketed,
                (FormatMode::Bracketed, ']') => FormatMode::Code,
                (FormatMode::Code, ']') | (FormatMode::Bracketed, '[') => return false,
                (FormatMode::Code, '\\' | '_' | '*') => {
                    if chars.next().is_none() {
                        return false;
                    }
                    FormatMode::Code
                }
                (FormatMode::Code, ';') => {
                    sections += 1;
                    FormatMode::Code
                }
                (mode, _) => mode,
            };
        }
        matches!(mode, FormatMode::Code) && sections <= 4
    }

    /// Whether this style draws visible background or borders even on an empty cell.
    pub fn has_visual_chrome(&self) -> bool {
        self.fill.is_some() || !self.borders.is_empty()
    }
}

enum FormatMode {
    Code,
    Quoted,
    Bracketed,
}

/// A merged cell rectangle (inclusive zero-based coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellMerge {
    pub first_row: u32,
    pub first_col: u32,
    pub last_row: u32,
    pub last_col: u32,
}

impl CellMerge {
    pub(crate) const MAX_INDEXED_CELLS: u64 = 4096;

    pub(crate) fn area(&self) -> u64 {
        u64::from(self.last_row - self.first_row + 1)
            * u64::from(self.last_col - self.first_col + 1)
    }

    pub(crate) fn overlaps(&self, other: Self) -> bool {
        self.first_row <= other.last_row && other.first_row <= self.last_row
            && self.first_col <= other.last_col && other.first_col <= self.last_col
    }

    pub fn contains(&self, row: u32, col: u32) -> bool {
        (self.first_row..=self.last_row).contains(&row)
            && (self.first_col..=self.last_col).contains(&col)
    }
}

/// Per-worksheet visual layout metadata parsed from SpreadsheetML.
#[derive(Clone, Debug)]
pub struct SheetLayout {
    pub default_col_width_px: f64,
    pub default_row_height_px: f64,
    /// Explicit column widths in logical pixels (zero-based column index).
    pub col_widths_px: BTreeMap<u32, f64>,
    pub hidden_cols: HashSet<u32>,
    /// Explicit row heights in logical pixels (zero-based row index).
    pub row_heights_px: BTreeMap<u32, f64>,
    pub hidden_rows: HashSet<u32>,
    pub(super) advanced_filtered_rows: Option<BTreeSet<u32>>,
    pub merges: Vec<CellMerge>,
    /// Fast map from any cell inside a merge to the index into `merges`.
    merge_index: BTreeMap<(u32, u32), usize>,
    pub show_gridlines: bool,
    pub zoom_percent: Option<u16>,
    pub tab_color: Option<u32>,
    pub frozen_rows: u32,
    pub frozen_cols: u32,
    /// Zero-based initial worksheet cell at the top left of the scrolling panes.
    pub frozen_top_left: Option<(u32, u32)>,
    pub comments: BTreeMap<(u32, u32), CellComment>,
}

impl Default for SheetLayout {
    fn default() -> Self {
        Self {
            default_col_width_px: DEFAULT_COL_WIDTH_PX,
            default_row_height_px: DEFAULT_ROW_HEIGHT_PX,
            col_widths_px: BTreeMap::new(),
            hidden_cols: HashSet::new(),
            row_heights_px: BTreeMap::new(),
            hidden_rows: HashSet::new(),
            advanced_filtered_rows: None,
            merges: Vec::new(),
            merge_index: BTreeMap::new(),
            show_gridlines: true,
            zoom_percent: None,
            tab_color: None,
            frozen_rows: 0,
            frozen_cols: 0,
            frozen_top_left: None,
            comments: BTreeMap::new(),
        }
    }
}

impl SheetLayout {
    pub fn merge_at(&self, row: u32, col: u32) -> Option<CellMerge> {
        let &idx = self.merge_index.get(&(row, col))?;
        self.merges.get(idx).copied()
    }

    pub(crate) fn add_merge(&mut self, merge: CellMerge) {
        let index = self.merges.len();
        self.merges.push(merge);
        // Large imported merges stay available to validation without filling the index.
        if merge.area() <= CellMerge::MAX_INDEXED_CELLS {
            for row in merge.first_row..=merge.last_row {
                for column in merge.first_col..=merge.last_col {
                    self.merge_index.insert((row, column), index);
                }
            }
        }
    }

    pub(crate) fn remove_merges(&mut self, remove: impl Fn(CellMerge) -> bool) {
        self.merge_index.clear();
        for existing in std::mem::take(&mut self.merges) {
            if !remove(existing) {
                self.add_merge(existing);
            }
        }
    }

    pub fn col_width_px(&self, col: u32) -> f64 {
        if self.hidden_cols.contains(&col) {
            return 0.0;
        }
        self.col_widths_px
            .get(&col)
            .copied()
            .unwrap_or(self.default_col_width_px)
    }

    pub fn row_height_px(&self, row: u32) -> f64 {
        if self.hidden_rows.contains(&row) {
            return 0.0;
        }
        self.row_heights_px
            .get(&row)
            .copied()
            .unwrap_or(self.default_row_height_px)
    }

    pub fn comment_at(&self, row: u32, col: u32) -> Option<&str> {
        self.comments.get(&(row, col)).map(|comment| comment.root.text.as_str())
    }
}

/// Formatted cell text plus optional color override from a number format section (e.g. `[Red]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormattedCell {
    pub text: String,
    pub kind: CellKind,
    pub format_color: Option<u32>,
    /// Byte position of the expandable space in a numeric format such as Accounting.
    pub blank_fill_at: Option<usize>,
}

/// Parsed workbook style table (`xl/styles.xml` + `xl/theme/theme1.xml`).
#[derive(Clone, Debug, Default)]
pub(crate) struct StyleSheet {
    pub(crate) cell_xfs: Vec<CellStyle>,
    pub(crate) number_formats: BTreeMap<u32, String>,
    pub(crate) theme: [u32; 12],
    indexed: Vec<u32>,
    pub(crate) differential_colors: Vec<(Option<u32>, Option<u32>)>,
}

/// Standard Office theme color order matching SpreadsheetML `theme` attribute 0..=11.
const DEFAULT_THEME: [u32; 12] = [
    0xFFFFFF, // 0: lt1
    0x000000, // 1: dk1
    0xE7E6E6, // 2: lt2
    0x44546A, // 3: dk2
    0x4472C4, // 4: accent1
    0xED7D31, // 5: accent2
    0xA5A5A5, // 6: accent3
    0xFFC000, // 7: accent4
    0x5B9BD5, // 8: accent5
    0x70AD47, // 9: accent6
    0x0563C1, // 10: hlink
    0x954F72, // 11: folHlink
];

/// Standard 64-entry OOXML legacy indexed color palette (ECMA-376 §18.8.27).
const STANDARD_INDEXED: [u32; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000,
    0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000,
    0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC,
    0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF,
    0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF,
    0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600,
    0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
    0x333333,
];

impl StyleSheet {
    pub(crate) fn load(
        package: &mut LazyPackage<'_>,
        styles_part: Option<&str>,
        theme_part: Option<&str>,
        options: &Options<'static>,
    ) -> Self {
        let theme = theme_part
            .and_then(|part| load_theme(package, part))
            .unwrap_or(DEFAULT_THEME);
        let root = styles_part
            .and_then(|part| package.read_xml(part, options).ok()?)
            .filter(|root| root.is("x:styleSheet"));
        root.map_or_else(
            || Self {
                theme,
                indexed: STANDARD_INDEXED.to_vec(),
                ..Self::default()
            },
            |root| Self::parse(&root, theme),
        )
    }

    pub(crate) fn get(&self, id: u32) -> Option<&CellStyle> {
        self.cell_xfs.get(id as usize)
    }

    pub(crate) fn default_style(&self) -> Option<&CellStyle> {
        self.cell_xfs.first()
    }

    pub(crate) fn resolve_color(&self, el: &El) -> Option<u32> {
        if matches!(el.attr("auto"), Some("1" | "true")) {
            return None;
        }
        let base = if let Some(rgb) = el.attr("rgb") {
            parse_hex_rgb(rgb)?
        } else if let Some(theme_idx) = el.attr("theme").and_then(|v| v.parse::<usize>().ok()) {
            *self.theme.get(theme_idx)?
        } else {
            let indexed = el.attr("indexed").and_then(|v| v.parse::<usize>().ok())?;
            // 64 = system foreground, 65 = system background.
            if indexed >= 64 {
                return None;
            }
            *self.indexed.get(indexed)?
        };
        let tint = el
            .attr("tint")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v != 0.0);
        Some(match tint {
            Some(t) => apply_tint(base, t),
            None => base,
        })
    }

    fn parse(root: &El, theme: [u32; 12]) -> Self {
        let mut indexed = STANDARD_INDEXED.to_vec();
        if let Some(custom_indexed) = root
            .child("x:colors")
            .and_then(|colors| colors.child("x:indexedColors"))
        {
            for (i, rgb_el) in custom_indexed.children("x:rgbColor").enumerate() {
                if let Some(color) = rgb_el.attr("rgb").and_then(parse_hex_rgb) {
                    if i < indexed.len() {
                        indexed[i] = color;
                    } else if indexed.len() < 128 {
                        indexed.push(color);
                    }
                }
            }
        }
        let mut sheet = Self {
            cell_xfs: Vec::new(),
            number_formats: BTreeMap::new(),
            theme,
            indexed,
            differential_colors: Vec::new(),
        };
        sheet.differential_colors = root.child("x:dxfs").into_iter().flat_map(|group| group.children("x:dxf")).map(|dxf| {
            let fill = dxf.child("x:fill").and_then(|fill| fill.child("x:patternFill"))
                .and_then(|pattern| pattern.child("x:fgColor").or_else(|| pattern.child("x:bgColor")))
                .and_then(|color| sheet.resolve_color(color));
            let font = dxf.child("x:font").and_then(|font| font.child("x:color")).and_then(|color| sheet.resolve_color(color));
            (fill, font)
        }).collect();

        let mut num_fmts: BTreeMap<u32, String> = BTreeMap::new();
        if let Some(fmts) = root.child("x:numFmts") {
            for fmt in fmts.children("x:numFmt") {
                if let (Some(id), Some(code)) = (
                    fmt.attr("numFmtId").and_then(|v| v.parse::<u32>().ok()),
                    fmt.attr("formatCode"),
                ) {
                    num_fmts.insert(id, code.to_owned());
                }
            }
        }

        let fonts: Vec<FontStyle> = root
            .child("x:fonts")
            .into_iter()
            .flat_map(|el| el.children("x:font"))
            .map(|font| {
                let family = font
                    .child("x:name")
                    .and_then(|n| n.attr("val"))
                    .map(str::to_owned);
                let size_pt = font
                    .child("x:sz")
                    .and_then(|s| s.attr("val"))
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && *v > 0.0);
                let bold = bool_child(font, "x:b");
                let italic = bool_child(font, "x:i");
                let strike = bool_child(font, "x:strike");
                let underline = font
                    .child("x:u")
                    .is_some_and(|u| !matches!(u.attr("val"), Some("none")));
                let color = font.child("x:color").and_then(|c| sheet.resolve_color(c));
                FontStyle {
                    family,
                    size_pt,
                    bold,
                    italic,
                    underline,
                    strike,
                    color,
                }
            })
            .collect();

        let fills: Vec<Option<u32>> = root
            .child("x:fills")
            .into_iter()
            .flat_map(|el| el.children("x:fill"))
            .map(|fill| {
                let pattern = fill.child("x:patternFill")?;
                match pattern.attr("patternType") {
                    Some("solid") => pattern
                        .child("x:fgColor")
                        .and_then(|c| sheet.resolve_color(c)),
                    _ => None,
                }
            })
            .collect();

        let borders: Vec<CellBorders> = root
            .child("x:borders")
            .into_iter()
            .flat_map(|el| el.children("x:border"))
            .map(|border| CellBorders {
                top: parse_border_edge(&sheet, border.child("x:top")),
                bottom: parse_border_edge(&sheet, border.child("x:bottom")),
                left: parse_border_edge(&sheet, border.child("x:left")),
                right: parse_border_edge(&sheet, border.child("x:right")),
            })
            .collect();

        if let Some(xfs) = root.child("x:cellXfs") {
            for xf in xfs.children("x:xf") {
                let font_id = xf
                    .attr("fontId")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let fill_id = xf
                    .attr("fillId")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let border_id = xf
                    .attr("borderId")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let num_fmt_id = xf
                    .attr("numFmtId")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                let apply_fill = !matches!(xf.attr("applyFill"), Some("0" | "false"));
                let apply_border = !matches!(xf.attr("applyBorder"), Some("0" | "false"));
                let apply_alignment = !matches!(xf.attr("applyAlignment"), Some("0" | "false"));

                let font = fonts.get(font_id).cloned().unwrap_or_default();
                let fill = if apply_fill || fill_id > 0 {
                    fills.get(fill_id).copied().flatten()
                } else {
                    None
                };
                let borders = if apply_border || border_id > 0 {
                    borders.get(border_id).copied().unwrap_or_default()
                } else {
                    CellBorders::default()
                };
                let alignment = if apply_alignment {
                    xf.child("x:alignment")
                        .map(parse_alignment)
                        .unwrap_or_default()
                } else {
                    CellAlignment::default()
                };
                let num_fmt = num_fmts
                    .get(&num_fmt_id)
                    .cloned()
                    .or_else(|| builtin_num_fmt(num_fmt_id).map(str::to_owned));

                sheet.cell_xfs.push(CellStyle {
                    font,
                    fill,
                    borders,
                    alignment,
                    num_fmt_id,
                    num_fmt,
                });
            }
        }
        sheet.number_formats = num_fmts;
        sheet
    }
}

fn load_theme(package: &mut LazyPackage<'_>, part: &str) -> Option<[u32; 12]> {
    let options = Options {
        doctype: Doctype::Reject,
        ..Options::canonical(&THEME_NAMES).strict()
    };
    let root = package.read_xml(part, &options).ok()??;
    let scheme = root
        .child("a:themeElements")
        .and_then(|el| el.child("a:clrScheme"))?;
    let mut palette = DEFAULT_THEME;
    let slots = [
        ("a:lt1", 0),
        ("a:dk1", 1),
        ("a:lt2", 2),
        ("a:dk2", 3),
        ("a:accent1", 4),
        ("a:accent2", 5),
        ("a:accent3", 6),
        ("a:accent4", 7),
        ("a:accent5", 8),
        ("a:accent6", 9),
        ("a:hlink", 10),
        ("a:folHlink", 11),
    ];
    for (tag, index) in slots {
        if let Some(entry) = scheme.child(tag) {
            let color = entry
                .child("a:srgbClr")
                .and_then(|c| c.attr("val"))
                .and_then(parse_hex_rgb)
                .or_else(|| {
                    entry
                        .child("a:sysClr")
                        .and_then(|c| c.attr("lastClr"))
                        .and_then(parse_hex_rgb)
                });
            if let Some(rgb) = color {
                palette[index] = rgb;
            }
        }
    }
    Some(palette)
}

fn bool_child(parent: &El, name: &str) -> bool {
    parent
        .child(name)
        .is_some_and(|el| !matches!(el.attr("val"), Some("0" | "false")))
}

fn parse_border_edge(sheet: &StyleSheet, edge: Option<&El>) -> Option<BorderEdge> {
    let edge = edge?;
    let style = edge.attr("style").and_then(BorderStyle::parse)?;
    let color = edge.child("x:color").and_then(|c| sheet.resolve_color(c));
    Some(BorderEdge { style, color })
}

fn parse_alignment(el: &El) -> CellAlignment {
    let horizontal = match el.attr("horizontal") {
        Some("left") => HorizontalAlign::Left,
        Some("center") => HorizontalAlign::Center,
        Some("right") => HorizontalAlign::Right,
        Some("fill") => HorizontalAlign::Fill,
        Some("justify") => HorizontalAlign::Justify,
        Some("centerContinuous") => HorizontalAlign::CenterContinuous,
        Some("distributed") => HorizontalAlign::Distributed,
        _ => HorizontalAlign::General,
    };
    let vertical = match el.attr("vertical") {
        Some("top") => VerticalAlign::Top,
        Some("center") => VerticalAlign::Center,
        Some("justify") => VerticalAlign::Justify,
        Some("distributed") => VerticalAlign::Distributed,
        _ => VerticalAlign::Bottom,
    };
    let wrap_text = matches!(el.attr("wrapText"), Some("1" | "true"));
    let indent = el
        .attr("indent")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(0);
    let orientation = el
        .attr("textRotation")
        .and_then(|v| v.parse::<u8>().ok())
        .map(TextOrientation::from_xlsx)
        .unwrap_or_default();
    CellAlignment {
        horizontal,
        vertical,
        wrap_text,
        indent,
        orientation,
    }
}

fn parse_hex_rgb(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        8 => u32::from_str_radix(&hex[2..], 16).ok(),
        _ => None,
    }
}

/// Apply Excel's HLS luminance tinting formula (ECMA-376 §18.8.19).
fn apply_tint(rgb: u32, tint: f64) -> u32 {
    let r = ((rgb >> 16) & 0xFF) as f64 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f64 / 255.0;
    let b = (rgb & 0xFF) as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let (h, s) = if (max - min).abs() < 1e-12 {
        (0.0, 0.0)
    } else {
        let d = max - min;
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let mut h = if (max - r).abs() < 1e-12 {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if (max - g).abs() < 1e-12 {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h /= 6.0;
        (h, s)
    };
    let l = if tint < 0.0 {
        l * (1.0 + tint)
    } else {
        l * (1.0 - tint) + tint
    }
    .clamp(0.0, 1.0);

    let (nr, ng, nb) = if s.abs() < 1e-12 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        let hue = |mut t: f64| {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        (hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0))
    };
    let to_byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (to_byte(nr) << 16) | (to_byte(ng) << 8) | to_byte(nb)
}

/// Convert Excel column character-width units to logical pixels (96 DPI, Calibri 11pt mdw = 7px).
pub(crate) fn excel_col_width_to_px(width: f64) -> f64 {
    if !width.is_finite() || width <= 0.0 {
        return 0.0;
    }
    // ECMA-376 §18.3.1.13: saved column width already includes the 5px cell padding in mdw units.
    (width * 7.0).round().clamp(4.0, 2000.0)
}

/// Convert Excel row height in points to logical pixels (96 DPI: 1pt = 4/3 px).
pub(crate) fn excel_row_height_to_px(points: f64) -> f64 {
    if !points.is_finite() || points <= 0.0 {
        return 0.0;
    }
    (points * (4.0 / 3.0)).round().clamp(4.0, 1200.0)
}

type MergeSpan = ((u32, u32), (u32, u32));

/// Extract worksheet layout metadata (sizes, merges, gridlines, tab color, frozen panes, comments).
pub(crate) fn parse_sheet_layout(
    tree: &El,
    styles: &StyleSheet,
    merges: &[MergeSpan],
    comments: BTreeMap<(u32, u32), CellComment>,
) -> SheetLayout {
    let mut layout = SheetLayout {
        comments,
        advanced_filtered_rows: advanced_filter_element(tree).map(advanced_filter_rows),
        ..SheetLayout::default()
    };

    if let Some(sheet_pr) = tree.child("x:sheetPr")
        && let Some(tab_color) = sheet_pr.child("x:tabColor")
    {
        layout.tab_color = styles.resolve_color(tab_color);
    }

    if let Some(fmt_pr) = tree.child("x:sheetFormatPr") {
        if let Some(w) = fmt_pr
            .attr("defaultColWidth")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            layout.default_col_width_px = excel_col_width_to_px(w);
        }
        if let Some(h) = fmt_pr
            .attr("defaultRowHeight")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            layout.default_row_height_px = excel_row_height_to_px(h);
        }
    }

    if let Some(view) = freeze_panes::primary_view(tree) {
        if let Some(show) = view.attr("showGridLines") {
            layout.show_gridlines = !matches!(show, "0" | "false");
        }
        layout.zoom_percent = view
            .attr("zoomScale")
            .and_then(|value| value.parse().ok())
            .filter(|value| (10..=400).contains(value));
        (layout.frozen_rows, layout.frozen_cols) = freeze_panes::frozen_counts(view);
        layout.frozen_top_left = freeze_panes::frozen_top_left(view);
    }

    if let Some(cols) = tree.child("x:cols") {
        for col in cols.children("x:col") {
            let Some(min) = col
                .attr("min")
                .and_then(|v| v.parse::<u32>().ok())
                .and_then(|v| v.checked_sub(1))
            else {
                continue;
            };
            let Some(max) = col
                .attr("max")
                .and_then(|v| v.parse::<u32>().ok())
                .and_then(|v| v.checked_sub(1))
            else {
                continue;
            };
            let hidden = matches!(col.attr("hidden"), Some("1" | "true"));
            let width = col
                .attr("width")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            // Guard against Excel's trailing catch-all column definitions (e.g. min=10 max=16384).
            let span = max.saturating_sub(min).saturating_add(1);
            if span > 1024 && !hidden {
                if let Some(w) = width
                    && w > 0.0
                    && min == 0
                {
                    layout.default_col_width_px = excel_col_width_to_px(w);
                }
                continue;
            }
            let end = max.min(16_383);
            for c in min..=end {
                if hidden || width.is_some_and(|w| w <= 0.0) {
                    layout.hidden_cols.insert(c);
                } else if let Some(w) = width {
                    layout.col_widths_px.insert(c, excel_col_width_to_px(w));
                }
            }
        }
    }

    if let Some(data) = tree.child("x:sheetData") {
        let mut next_row = 0u32;
        for row in data.children("x:row") {
            let index = match row.attr("r").and_then(|v| v.parse::<u32>().ok()) {
                Some(r) if r > 0 => r - 1,
                _ => next_row,
            };
            next_row = index.saturating_add(1);
            if matches!(row.attr("hidden"), Some("1" | "true")) {
                layout.hidden_rows.insert(index);
            }
            if let Some(ht) = row
                .attr("ht")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
            {
                layout
                    .row_heights_px
                    .insert(index, excel_row_height_to_px(ht));
            }
        }
    }

    for &((r1, c1), (r2, c2)) in merges {
        let merge = CellMerge {
            first_row: r1.min(r2),
            first_col: c1.min(c2),
            last_row: r1.max(r2),
            last_col: c1.max(c2),
        };
        layout.add_merge(merge);
    }

    layout
}

pub(super) const CUSTOM_NUMBER_FORMAT_START: u32 = 164;

/// Built-in Excel number formats (ECMA-376 §18.8.30).
pub(crate) fn builtin_num_fmt(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "$#,##0;($#,##0)",
        6 => "$#,##0;[Red]($#,##0)",
        7 => "$#,##0.00;($#,##0.00)",
        8 => "$#,##0.00;[Red]($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0 ;(#,##0)",
        38 => "#,##0 ;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        41 => r#"_(* #,##0_);_(* (#,##0);_(* "-"_);_(@_)"#,
        42 => r#"_($* #,##0_);_($* (#,##0);_($* "-"_);_(@_)"#,
        43 => r#"_(* #,##0.00_);_(* (#,##0.00);_(* "-"??_);_(@_)"#,
        44 => r#"_($* #,##0.00_);_($* (#,##0.00);_($* "-"??_);_(@_)"#,
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mmss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// Format a cell value using its Excel number format code (or General when none).
pub(crate) fn format_cell_value(
    raw: &str,
    kind: CellKind,
    style: Option<&CellStyle>,
    date_1904: bool,
) -> FormattedCell {
    let code = style.map_or("General", CellStyle::number_format_code);
    format_code(raw, kind, code, date_1904)
}

pub(super) fn format_code(raw: &str, kind: CellKind, code: &str, date_1904: bool) -> FormattedCell {
    // A malformed workbook can contain huge text cells. Bound expansion of `@` placeholders.
    const MAX_FORMATTED_TEXT_BYTES: usize = 32_767 * 4;
    let mut cell = FormattedCell {
        text: raw.to_owned(),
        kind,
        format_color: None,
        blank_fill_at: None,
    };
    let format = NumberFormat::parse_cached(code);
    let value = match kind {
        CellKind::Number => {
            let Ok(value) = raw.trim().parse::<f64>() else {
                return cell;
            };
            if !value.is_finite() {
                return cell;
            }
            if format.is_general() || format.is_text() {
                cell.text = general_number(value);
                return cell;
            }
            Value::Number(value)
        }
        CellKind::Text => {
            let placeholders = code.matches('@').count();
            if (placeholders == 0 && code.matches(';').take(3).count() < 3)
                || raw.len().saturating_mul(placeholders) > MAX_FORMATTED_TEXT_BYTES
            {
                return cell;
            }
            Value::from(raw)
        }
        CellKind::Boolean => return cell,
    };
    let date_system = if date_1904 {
        DateSystem::D1904
    } else {
        DateSystem::D1900
    };
    let rendered = format_value(&value, &format, date_system);
    cell.text = rendered.text;
    cell.format_color = rendered.color.and_then(|color| {
        use gridcraft_engine::numfmt::FormatColor;
        // Keep the grid's contrast-adjusted palette for these format colors.
        match color {
            FormatColor::Red => Some(0xCC0000),
            FormatColor::Green => Some(0x008000),
            FormatColor::Yellow => Some(0xCCCC00),
            _ => {
                let [r, g, b] = color.rgb()?;
                Some(u32::from_be_bytes([0, r, g, b]))
            }
        }
    });
    if let Some((' ', at)) = rendered.fill {
        cell.blank_fill_at = Some(at);
    }
    cell
}

pub(super) fn general_number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{n:.14e}");
    let Some((mantissa, exp)) = scientific.split_once('e') else {
        return n.to_string();
    };
    let Ok(exp) = exp.parse::<i32>() else {
        return n.to_string();
    };
    if !(-9..11).contains(&exp) {
        return format!(
            "{}E{:+03}",
            mantissa.trim_end_matches('0').trim_end_matches('.'),
            exp
        );
    }
    let decimal = format!("{n:.*}", (14 - exp) as usize);
    if decimal.contains('.') {
        decimal
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    } else {
        decimal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_format_delimiters_follow_their_lexical_mode() {
        for code in [r#"0";[text]";0;0;@"#, r"0\;;0;0;@", r#"[";]0;0;0;@"#, "0_;", "0*;"] {
            assert!(CellStyle::valid_number_format(code), "{code}");
        }
        for code in ["0;0;0;0;0", r#"0"open"#, "0[Red", "[[Red]]0", "0]", "0\\", "0_", "0*"] {
            assert!(!CellStyle::valid_number_format(code), "{code}");
        }
    }

    #[test]
    fn worksheet_zoom_reads_the_first_view_and_ignores_invalid_values() {
        let styles = StyleSheet::default();
        for (value, expected) in [
            ("141", Some(141)),
            ("400", Some(400)),
            ("9", None),
            ("401", None),
        ] {
            let tree = El::new("x:worksheet").with_child(
                El::new("x:sheetViews")
                    .with_child(El::new("x:sheetView").with_attr("zoomScale", value))
                    .with_child(El::new("x:sheetView").with_attr("zoomScale", "70")),
            );
            assert_eq!(
                parse_sheet_layout(&tree, &styles, &[], BTreeMap::new()).zoom_percent,
                expected
            );
        }
        assert_eq!(SheetLayout::default().zoom_percent, None);
    }

    #[test]
    fn category_formats_cover_special_masks_dates_fractions_and_text() {
        for (raw, code, expected) in [
            ("123456789", "00000-0000", "12345-6789"),
            ("123456789", "000-00-0000", "123-45-6789"),
            ("5551234", "[<=9999999]###-####;(###) ###-####", "555-1234"),
            ("2125551234", "[<=9999999]###-####;(###) ###-####", "(212) 555-1234"),
            ("46023", "dddd, mmmm d, yyyy", "Thursday, January 1, 2026"),
            ("1.5", builtin_num_fmt(12).unwrap(), "1 1/2"),
            ("1234.5", "@", "1234.5"),
        ] {
            assert_eq!(format_code(raw, CellKind::Number, code, false).text, expected, "{code}");
        }
        assert_eq!(format_code("0", CellKind::Number, "m/d/yyyy", true).text, "1/1/1904");
        assert_eq!(format_code("007", CellKind::Text, "@", false).text, "007");
        assert_eq!(format_code("007", CellKind::Text, r#""SKU "@"#, false).text, "SKU 007");
    }

    #[test]
    fn accounting_format_preserves_fill_and_zero_digit_spacing() {
        let style = CellStyle {
            num_fmt: Some(r#"_(* #,##0_);_(* \(#,##0\);_(* "-"??_);_(@_)"#.to_owned()),
            alignment: CellAlignment {
                horizontal: HorizontalAlign::Center,
                ..CellAlignment::default()
            },
            ..CellStyle::default()
        };
        for (raw, expected) in [
            ("3337170", "3,337,170 "),
            ("-3337170", "(3,337,170)"),
            ("0", "-   "),
        ] {
            let cell = format_cell_value(raw, CellKind::Number, Some(&style), false);
            let (left, amount) = cell.text.split_at(cell.blank_fill_at.unwrap());
            assert!(left.trim().is_empty());
            assert_eq!(amount, expected);
        }
        let label = format_cell_value("Cash", CellKind::Text, Some(&style), false);
        assert_eq!(label.blank_fill_at, None);
    }

    #[test]
    fn accounting_format_keeps_the_currency_on_the_other_side_of_the_fill() {
        let formatted = format_code("1234.5", CellKind::Number, r#""₱"* #,##0.00"#, false);
        let (currency, amount) = formatted.text.split_at(formatted.blank_fill_at.unwrap());
        assert_eq!(currency, "₱");
        assert_eq!(amount.trim(), "1,234.50");

        // A quoted or escaped asterisk is literal, even when followed by a space.
        for code in [r#""* "0"#, r"\* 0"] {
            assert_eq!(format_code("12", CellKind::Number, code, false).blank_fill_at, None);
        }
    }
}
