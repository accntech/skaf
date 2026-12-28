//! Document style definitions and the default Skaf styles.
//!
//! Paragraph, character, table and linked styles can inherit from a base
//! style. The style sheet finds ancestors and resolves formatting for
//! document text and table regions.

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::props::{
    Align, Border, Borders, CellDiagonalBorders, CharProps, LineSpacing, ParaProps, PropChange, Rgb, Shading, TabAlign, TabLeader, TabStop,
    TableLook, TextColor, Underline, VAlign,
};

crate::file_choices::native_choices! {
    #[derive(Hash)]
    StyleKind default Paragraph using Slots4 {
        Paragraph = N0: "paragraph",
        /// A named run's text formatting.
        Character = N1: "character",
        /// A set of table and conditional cell properties.
        Table = N2: "table",
        /// A list style associated with numbering definitions.
        Numbering = N3: "numbering",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Style {
    // Identity and ancestry.
    pub id: String,
    pub kind: StyleKind,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliases: Option<String>,
    pub builtin: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    pub based_on: Option<String>,
    pub next: Option<String>,
    pub linked: Option<String>,

    // Formatting.
    pub para: ParaProps,
    pub chr: CharProps,
    pub table: Option<TableStyleParts>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub numbering_from_base: bool,

    // Format revisions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub para_change: Option<Box<PropChange<ParaProps>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chr_change: Option<Box<PropChange<CharProps>>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old_numbering_from_base: bool,

    // Gallery and restrictions.
    pub priority: Option<u32>,
    pub quick: bool,
    pub hidden: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

/// Default table formatting and overrides for bands, outer rows and columns, and named cell regions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TableStyleParts {
    // Table and row defaults.
    pub borders: Option<Borders>,
    pub fill: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indent: Option<f32>,
    pub cell_margins: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell_spacing: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<StyleRow>,

    // Top and bottom rows.
    pub header_fill: Option<Rgb>,
    pub header_borders: Option<Borders>,
    pub header_chr: CharProps,
    pub total_fill: Option<Rgb>,
    pub total_border_top: Option<Border>,
    pub total_borders: Option<Borders>,
    pub total_chr: CharProps,

    // Outer columns.
    pub first_col_fill: Option<Rgb>,
    pub first_col_borders: Option<Borders>,
    pub first_col_chr: CharProps,
    pub last_col_fill: Option<Rgb>,
    pub last_col_borders: Option<Borders>,
    pub last_col_chr: CharProps,

    // Alternating regions.
    pub band_size: Option<u32>,
    pub col_band_size: Option<u32>,
    pub band_fill: Option<Rgb>,
    pub band_borders: Option<Borders>,
    pub band_chr: CharProps,
    pub col_band_fill: Option<Rgb>,
    pub col_band_borders: Option<Borders>,
    pub col_band_chr: CharProps,

    // Additional formatting by conditional region.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub regions: BTreeMap<TablePart, PartFormat>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub region_paragraphs: BTreeMap<TablePart, ParaProps>,
}

// The variant order stays stable for ordered style maps. Rendering uses
// ALL, the precedence order from lowest (whole table) to highest (corners).
macro_rules! table_part_names {
    ($($variant:ident => $xml:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum TablePart {
            $(#[serde(rename = $xml)] $variant),+
        }

        impl TablePart {
            pub fn ooxml(self) -> &'static str {
                match self {
                    $(Self::$variant => $xml),+
                }
            }

            pub fn from_ooxml(name: &str) -> Option<Self> {
                match name {
                    $($xml => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    }
}

table_part_names! {
    WholeTable => "wholeTable",
    FirstRow => "firstRow",
    LastRow => "lastRow",
    FirstCol => "firstCol",
    LastCol => "lastCol",
    Band1Vert => "band1Vert",
    Band2Vert => "band2Vert",
    Band1Horz => "band1Horz",
    Band2Horz => "band2Horz",
    NeCell => "neCell",
    NwCell => "nwCell",
    SeCell => "seCell",
    SwCell => "swCell",
}

impl TablePart {
    pub const ALL: [Self; 13] = {
        use TablePart::*;
        [WholeTable, Band1Vert, Band2Vert, Band1Horz, Band2Horz, FirstCol, LastCol, FirstRow, LastRow, NeCell, NwCell, SeCell, SwCell]
    };

    const ROWS: u16 = Self::FirstRow.bit() | Self::LastRow.bit() | Self::Band1Horz.bit() | Self::Band2Horz.bit();
    const COLUMNS: u16 = Self::FirstCol.bit() | Self::LastCol.bit() | Self::Band1Vert.bit() | Self::Band2Vert.bit();

    pub fn is_row(self) -> bool {
        self.bit() & Self::ROWS != 0
    }

    pub fn is_column(self) -> bool {
        self.bit() & Self::COLUMNS != 0
    }

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// The regions that apply to a cell. The whole-table region participates even when none of the conditional regions match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PartSet(u16);

impl PartSet {
    const WORD_REGIONS: [TablePart; 12] = [
        TablePart::FirstRow,
        TablePart::LastRow,
        TablePart::FirstCol,
        TablePart::LastCol,
        TablePart::Band1Vert,
        TablePart::Band2Vert,
        TablePart::Band1Horz,
        TablePart::Band2Horz,
        TablePart::NwCell,
        TablePart::NeCell,
        TablePart::SwCell,
        TablePart::SeCell,
    ];

    pub fn with_declared(self, row: Option<u16>, cell: Option<u16>) -> Self {
        let from_mask = |mask: u16| {
            Self::WORD_REGIONS.iter().enumerate().fold(0u16, |bits, (i, part)| bits | if mask & (1u16 << (11 - i)) != 0 { part.bit() } else { 0 })
        };
        if let Some(mask) = cell {
            return Self(TablePart::WholeTable.bit() | from_mask(mask));
        }
        let row_bits = TablePart::ROWS;
        row.map_or(self, |mask| Self((self.0 & !row_bits) | (from_mask(mask) & row_bits)))
    }

    /// Evaluate table look options against the cell's row and full grid span.
    pub fn of_cell(
        look: &TableLook,
        (row_size, col_size): (u32, u32),
        (row, row_count): (usize, usize),
        (col, span, col_count): (usize, usize, usize),
    ) -> Self {
        use crate::props::TableLookOption as LookOption;
        use TablePart::*;
        let top = look.includes(LookOption::HeaderRow) && row == 0;
        let bottom = look.includes(LookOption::TotalRow) && row_count > 1 && row.checked_add(1) == Some(row_count);
        let left = look.includes(LookOption::FirstColumn) && col == 0;
        let right = look.includes(LookOption::LastColumn) && col_count > 1 && col.saturating_add(span) >= col_count;
        let mut bits = WholeTable.bit();

        for (include, part) in [
            (top, FirstRow),
            (bottom, LastRow),
            (left, FirstCol),
            (right, LastCol),
            (top && right, NeCell),
            (top && left, NwCell),
            (bottom && right, SeCell),
            (bottom && left, SwCell),
        ] {
            if include {
                bits |= part.bit();
            }
        }
        let row_bands = if look.includes(LookOption::BandedRows) && !top { row_size } else { 0 };
        let col_bands = if look.includes(LookOption::BandedColumns) && !left { col_size } else { 0 };
        for (index, skip, width, parts) in [
            (row, look.includes(LookOption::HeaderRow), row_bands, [Band1Horz, Band2Horz]),
            (col, look.includes(LookOption::FirstColumn), col_bands, [Band1Vert, Band2Vert]),
        ] {
            if let Some(band) = index.saturating_sub(usize::from(skip)).checked_div(width.min(1000) as usize) {
                bits |= parts[band & 1].bit();
            }
        }
        Self(bits)
    }

    pub fn contains(self, part: TablePart) -> bool {
        part.bit() & self.0 != 0
    }

    /// Apply broader regions first so the most specific cell rules win.
    pub fn iter(self) -> impl Iterator<Item = TablePart> {
        TablePart::ALL.iter().filter_map(move |&part| if self.contains(part) { Some(part) } else { None })
    }
}

/// Resolve each perimeter edge in conditional formatting precedence order.
pub fn part_borders(parts: &[(TablePart, Borders)], (row, count): (usize, usize), (at_left, at_right): (bool, bool)) -> Borders {
    let mut result = Borders::default();
    let at_top = row == 0;
    let at_bottom = row.saturating_add(1) >= count;
    for (part, edges) in parts {
        let horizontal = part.is_row();
        let vertical = part.is_column();
        let left = if horizontal && !at_left { edges.seams[1] } else { edges.outer[3] };
        let right = if horizontal && !at_right { edges.seams[1] } else { edges.outer[1] };
        let top = if vertical && !at_top { edges.seams[0] } else { edges.outer[0] };
        let bottom = if vertical && !at_bottom { edges.seams[0] } else { edges.outer[2] };
        result.overlay(&Borders { outer: [top, right, bottom, left], seams: [None, None] });
    }
    result
}

/// Styled defaults for pagination and spacing of a table row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StyleRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cant_split: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell_spacing: Option<f32>,
}

impl StyleRow {
    pub fn overlay(&mut self, value: Self) {
        self.cant_split = value.cant_split.or(self.cant_split);
        self.header = value.header.or(self.header);
        self.cell_spacing = value.cell_spacing.or(self.cell_spacing);
    }
}

crate::native_record::native_record! {
    /// Conditional overrides shared by the cells in one named region.
    #[derive(Clone, Debug, PartialEq, Default)]
    #[serde(default)]
    PartFormat {
        "chr" => chr: CharProps,
        /// Cell shading.
        "fill" => fill: Option<Rgb>,
        /// Borders applied to cells in this region. The whole-table format supplies table edges and seams.
        "borders" => borders: Option<Borders>,
        "diagonalBorders" => diagonal_borders: Option<Box<CellDiagonalBorders>> => Option::is_none,
        "row" => row: Option<StyleRow> => Option::is_none,
        "shadingRecord" => shading_record: Option<Shading> => Option::is_none,
        /// Default horizontal alignment for text paragraphs in the region.
        "align" => align: Option<Align>,
        /// Position of the cell contents between the upper and lower edges.
        "vAlign" => v_align: Option<VAlign>,
        /// Keep the contents of a styled table cell on one line where possible.
        "noWrap" => no_wrap: Option<bool> => Option::is_none,
    }
}

fn merge_edges(target: &mut Option<Borders>, source: Option<Borders>) {
    if let Some(edges) = source {
        target.get_or_insert_with(Borders::default).overlay(&edges);
    }
}

impl PartFormat {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn overlay(&mut self, newer: &Self) {
        merge_edges(&mut self.borders, newer.borders);
        self.chr.overlay(&newer.chr);
        self.align = newer.align.or(self.align);
        self.v_align = newer.v_align.or(self.v_align);
        self.no_wrap = newer.no_wrap.or(self.no_wrap);
        if let Some(edges) = &newer.diagonal_borders {
            self.diagonal_borders.get_or_insert_with(Default::default).overlay(**edges);
        }
        if let Some(pagination) = newer.row {
            self.row.get_or_insert_with(StyleRow::default).overlay(pagination);
        }
        if (newer.fill, newer.shading_record) != (None, None) {
            (self.fill, self.shading_record) = (newer.fill, newer.shading_record);
        }
    }
}

// Older records keep some region properties at named keys. This dispatch
// describes those keys once for reading, writing and cascading.
macro_rules! named_parts {
    ($table:ident, $part:expr, $($borrow:tt)*) => {
        match $part {
            TablePart::FirstRow => Some((&$($borrow)* $table.header_chr, &$($borrow)* $table.header_fill, &$($borrow)* $table.header_borders)),
            TablePart::LastRow => Some((&$($borrow)* $table.total_chr, &$($borrow)* $table.total_fill, &$($borrow)* $table.total_borders)),
            TablePart::FirstCol => Some((&$($borrow)* $table.first_col_chr, &$($borrow)* $table.first_col_fill, &$($borrow)* $table.first_col_borders)),
            TablePart::LastCol => Some((&$($borrow)* $table.last_col_chr, &$($borrow)* $table.last_col_fill, &$($borrow)* $table.last_col_borders)),
            TablePart::Band1Vert => Some((&$($borrow)* $table.col_band_chr, &$($borrow)* $table.col_band_fill, &$($borrow)* $table.col_band_borders)),
            TablePart::Band1Horz => Some((&$($borrow)* $table.band_chr, &$($borrow)* $table.band_fill, &$($borrow)* $table.band_borders)),
            _ => None,
        }
    };
}

impl TableStyleParts {
    pub fn overlay(&mut self, newer: &Self) {
        merge_edges(&mut self.borders, newer.borders);
        self.fill = newer.fill.or(self.fill);
        self.indent = newer.indent.or(self.indent);
        self.band_size = newer.band_size.or(self.band_size);
        self.col_band_size = newer.col_band_size.or(self.col_band_size);
        self.cell_margins = newer.cell_margins.or(self.cell_margins);
        self.cell_spacing = newer.cell_spacing.or(self.cell_spacing);
        self.total_border_top = newer.total_border_top.or(self.total_border_top);
        if let Some(header) = newer.row {
            self.row.get_or_insert_with(StyleRow::default).overlay(header);
        }
        for part in [TablePart::FirstRow, TablePart::LastRow, TablePart::FirstCol, TablePart::LastCol, TablePart::Band1Vert, TablePart::Band1Horz] {
            if let (Some((text, shade, edges)), Some((next_text, next_shade, next_edges))) =
                (named_parts!(self, part, mut), named_parts!(newer, part,))
            {
                text.overlay(next_text);
                *shade = next_shade.or(*shade);
                merge_edges(edges, *next_edges);
            }
        }
        for (region, style) in &newer.regions {
            self.regions.entry(*region).or_default().overlay(style);
        }
        for (region, properties) in &newer.region_paragraphs {
            self.region_paragraphs.entry(*region).or_default().overlay(properties);
        }
    }

    pub fn part(&self, part: TablePart) -> PartFormat {
        let mut result = self.regions.get(&part).cloned().unwrap_or_default();
        if part == TablePart::WholeTable {
            result.chr = CharProps::default();
            result.align = None;
            result.fill = self.fill;
            result.borders = self.borders;
        } else if let Some((text, shade, borders)) = named_parts!(self, part,) {
            result.chr.clone_from(text);
            result.fill = *shade;
            result.borders = *borders;
            if part == TablePart::LastRow
                && let Some(edge) = self.total_border_top
            {
                result.borders.get_or_insert_with(Borders::default).outer[0].get_or_insert(edge);
            }
        }
        result
    }

    pub fn set_part(&mut self, part: TablePart, mut format: PartFormat) {
        if part == TablePart::WholeTable {
            self.borders = format.borders.take();
            self.fill = format.fill.take();
            format.chr = CharProps::default();
            format.align = None;
        } else {
            if part == TablePart::LastRow {
                self.total_border_top = format.borders.as_mut().and_then(|edges| edges.outer[0].take());
                format.borders = format.borders.filter(|edges| *edges != Borders::default());
            }
            if let Some((text, shade, edges)) = named_parts!(self, part, mut) {
                *text = std::mem::take(&mut format.chr);
                *shade = format.fill.take();
                *edges = format.borders.take();
            }
        }
        if format.is_empty() {
            self.regions.remove(&part);
        } else {
            self.regions.insert(part, format);
        }
    }
}

pub fn is_normal_table_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Normal Table") || name.eq_ignore_ascii_case("Table Normal")
}

impl Style {
    pub fn is_normal_table(&self) -> bool {
        matches!(self.kind, StyleKind::Table) && is_normal_table_name(&self.name)
    }

    pub fn table_part(&self, part: TablePart) -> PartFormat {
        table_part_with_text(self.table.as_ref(), part, &self.chr, self.para.align)
    }

    pub fn set_table_part(&mut self, part: TablePart, mut format: PartFormat) {
        if part == TablePart::WholeTable {
            self.chr = std::mem::take(&mut format.chr);
            self.para.align = format.align.take();
        }
        let parts = self.table.get_or_insert_with(TableStyleParts::default);
        parts.set_part(part, format);
        if *parts == TableStyleParts::default() {
            self.table = None;
        }
    }
}

fn table_part_with_text(parts: Option<&TableStyleParts>, part: TablePart, text: &CharProps, align: Option<Align>) -> PartFormat {
    let mut result = parts.map(|table| table.part(part)).unwrap_or_default();
    if part == TablePart::WholeTable {
        result.chr.clone_from(text);
        result.align = align;
    }
    result
}

/// The paragraph and inline defaults resolved together for a table style.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableTextStyle {
    pub paragraph: ParaProps,
    pub run: CharProps,
}

/// Defaults for table text and the conditional formatting for its regions.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TableStyleProps {
    pub text: TableTextStyle,
    pub parts: TableStyleParts,
}

impl From<(ParaProps, CharProps)> for TableTextStyle {
    fn from((para, chr): (ParaProps, CharProps)) -> Self {
        Self { paragraph: para, run: chr }
    }
}

impl TableStyleProps {
    fn merge_style(&mut self, style: &Style) {
        self.text.paragraph.overlay(&style.para);
        self.text.run.apply_style(&style.chr);
        if let Some(conditional) = &style.table {
            self.parts.overlay(conditional);
        }
    }
}

impl TableStyleProps {
    pub fn part(&self, part: TablePart) -> PartFormat {
        table_part_with_text(Some(&self.parts), part, &self.text.run, self.text.paragraph.align)
    }

    fn cascade<'a>(path: impl IntoIterator<Item = &'a Style>) -> Self {
        let mut resolved = Self::default();
        for style in path {
            resolved.merge_style(style);
        }
        // Callers need the applied properties, without style or change pointers.
        resolved.text.paragraph.style = None;
        resolved.text.run.style = None;
        resolved
    }
}

/// Office gallery and edit metadata by stable style identifier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StyleMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_redefine: Option<bool>,
    /// Explicit `w:hidden` record retained from the source stylesheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// The original `w:semiHidden` value when both visibility records can be present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semi_hidden: Option<bool>,
    /// Restore a semi-hidden style in the gallery after it is applied.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unhide_when_used: bool,
    /// Session in which Word last changed this style.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_id: Option<u32>,
}

impl StyleMetadata {
    /// Recover the separate Office visibility records from the model's gallery flag.
    pub fn visibility_records(self, gallery_hidden: bool) -> (Option<bool>, Option<bool>) {
        match self.hidden {
            None => (None, gallery_hidden.then_some(true)),
            Some(value) if gallery_hidden == (value || self.semi_hidden.unwrap_or(false)) => (Some(value), self.semi_hidden),
            Some(_) => (Some(false), Some(gallery_hidden)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StyleSheet {
    // Document defaults.
    pub default_para_present: bool,
    pub default_para: ParaProps,
    pub default_chr: CharProps,

    // Local styles and gallery metadata.
    pub styles: Vec<Style>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, StyleMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latent_styles: Option<String>,
}

/// Preference for the theme's base faces in a new document.
pub const BODY_FONT: &str = "Inter";
pub const HEADING_FONT: &str = BODY_FONT;
pub const HEADING_BLUE: Rgb = Rgb(15, 71, 97);
/// Older files can omit the typeface entirely.
pub const UNNAMED_FONT: &str = "Times New Roman";

impl Default for StyleSheet {
    fn default() -> Self {
        Self::builtin()
    }
}

impl StyleSheet {
    /// Build an unpopulated stylesheet for an importer.
    pub fn empty() -> Self {
        Self::with_defaults(Vec::new(), ParaProps::default(), CharProps::default())
    }

    fn with_defaults(styles: Vec<Style>, default_para: ParaProps, default_chr: CharProps) -> Self {
        Self { styles, default_para, default_chr, default_para_present: true, metadata: BTreeMap::new(), latent_styles: None }
    }

    /// Styles and document defaults used for a new document.
    pub fn builtin() -> Self {
        let mut styles = Vec::with_capacity(54);
        builtin_paragraphs_and_runs(&mut styles);
        builtin_tables(&mut styles);
        let character =
            CharProps { font: Some(BODY_FONT.into()), size: Some(12.0), kern: Some(1.0), lang: Some("en-US".into()), ..CharProps::default() };
        let paragraph = ParaProps {
            space_after: Some(8.0),
            space_before: Some(0.0),
            line_spacing: Some(LineSpacing::Multiple(1.15)),
            widow_control: Some(true),
            ..ParaProps::default()
        };
        Self::with_defaults(styles, paragraph, character)
    }

    pub fn get(&self, id: &str) -> Option<&Style> {
        let index = self.lookup_index(id, None)?;
        self.styles.get(index)
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Style> {
        let index = self.lookup_index(id, None)?;
        self.styles.get_mut(index)
    }
    /// Prefer an exact identifier match, then the first matching display name.
    pub fn find(&self, name_or_id: &str) -> Option<&Style> {
        self.lookup(name_or_id, name_or_id)
    }

    fn lookup(&self, id: &str, label: &str) -> Option<&Style> {
        self.lookup_index(id, Some(label)).map(|index| &self.styles[index])
    }

    fn lookup_index(&self, id: &str, label: Option<&str>) -> Option<usize> {
        let Some(label) = label else {
            return self.styles.iter().position(|style| style.id == id);
        };
        let mut by_name = None;
        for (index, candidate) in self.styles.iter().enumerate() {
            if candidate.id == id {
                return Some(index);
            }
            if by_name.is_none() && candidate.name.eq_ignore_ascii_case(label) {
                by_name = Some(index);
            }
        }
        by_name
    }

    /// Keep existing names available to their owner, and reject conflicts for new names.
    pub fn name_taken(&self, id: &str, name: &str) -> bool {
        let mut found_owner = false;
        let mut conflict = false;
        for style in &self.styles {
            if style.id == id {
                if !found_owner && style.name.eq_ignore_ascii_case(name) {
                    return false;
                }
                found_owner = true;
            } else if !conflict {
                conflict = style.id == name || style.name.eq_ignore_ascii_case(name);
            }
            if conflict && found_owner {
                return true;
            }
        }
        conflict
    }

    /// Visible Quick Styles in display order.
    pub fn gallery(&self) -> Vec<&Style> {
        let mut visible = Vec::new();
        for style in &self.styles {
            if style.quick && !style.hidden && style.kind != StyleKind::Table {
                visible.push(style);
            }
        }
        visible.sort_by(|left, right| {
            let priority = left.priority.unwrap_or(99).cmp(&right.priority.unwrap_or(99));
            priority.then_with(|| left.name.cmp(&right.name))
        });
        visible
    }

    /// Return the base-first ancestry up to the supported inheritance depth.
    pub fn chain(&self, id: &str) -> Vec<&Style> {
        let Some(first) = self.get(id) else { return Vec::new() };
        self.ancestors(first).iter().rev().collect()
    }

    /// Layout traverses short style chains frequently. Keep bounded traversal state on the stack.
    pub(crate) fn ancestors<'a>(&'a self, first: &'a Style) -> Ancestry<'a> {
        let mut path = Ancestry { entries: [first; MAX_STYLE_DEPTH], count: 1 };
        while path.count < MAX_STYLE_DEPTH {
            let child = path.entries[path.count - 1];
            let Some(parent) = child.based_on.as_deref().and_then(|id| self.get(id)) else { break };
            if path.entries[..path.count].iter().any(|&ancestor| std::ptr::eq(ancestor, parent)) {
                break;
            }
            path.entries[path.count] = parent;
            path.count += 1;
        }
        path
    }

    /// Find direct indent overrides between the leaf and the nearest numbering definition.
    pub fn indents_over_list(&self, id: &str) -> (bool, bool) {
        let Some(first) = self.get(id) else { return (false, false) };
        let mut indents = (false, false);
        for style in self.ancestors(first).iter() {
            let paragraph = &style.para;
            indents.0 |= paragraph.indent_left.is_some() || paragraph.indent_left_chars.unwrap_or(0.0) != 0.0;
            indents.1 |= paragraph.indent_first.is_some() || paragraph.indent_first_chars.unwrap_or(0.0) != 0.0;
            if paragraph.numbering.is_some() {
                return indents;
            }
        }
        (false, false)
    }

    fn table_ancestry(&self, id: &str) -> Option<(Ancestry<'_>, usize)> {
        let style = self.get(id).filter(|style| style.kind == StyleKind::Table)?;
        let path = self.ancestors(style);
        let count = path.iter().position(Style::is_normal_table).unwrap_or(path.count);
        Some((path, count))
    }

    /// Cascade table formatting from its successive styles. Normal Table resets inheritance.
    pub fn table_style(&self, id: &str) -> Option<TableStyleProps> {
        let (path, count) = self.table_ancestry(id)?;
        Some(TableStyleProps::cascade(path.entries[..count].iter().copied().rev().filter(|record| record.kind == StyleKind::Table)))
    }

    /// Importing text into a cell needs paragraph defaults alone.
    pub(crate) fn table_paragraph(&self, id: &str) -> Option<ParaProps> {
        let (path, count) = self.table_ancestry(id)?;
        let mut paragraph = ParaProps::default();
        for style in path.entries[..count].iter().rev() {
            if style.kind == StyleKind::Table {
                paragraph.overlay(&style.para);
            }
        }
        paragraph.style = None;
        Some(paragraph)
    }

    /// Check the style and its supported ancestors for the built-in Normal Table.
    pub fn table_style_has_normal_table(&self, id: &str) -> bool {
        self.get(id).is_some_and(|first| self.ancestors(first).iter().any(Style::is_normal_table))
    }

    /// Keep the position of an existing style when updating its definition.
    pub fn upsert(&mut self, style: Style) {
        if let Some(entry) = self.get_mut(&style.id) {
            *entry = style;
        } else {
            self.styles.push(style);
        }
    }
    /// Fill a stylesheet's Quick Styles gallery when its producer omitted gallery settings.
    pub fn add_default_gallery(&mut self) {
        let defaults = Self::builtin();
        for quick in defaults.styles.iter().filter(|style| style.quick && style.kind != StyleKind::Table) {
            if let Some(index) = self.lookup_index(&quick.id, Some(&quick.name)) {
                let style = &mut self.styles[index];
                if style.builtin && style.kind == quick.kind {
                    style.quick = true;
                    style.priority = style.priority.or(quick.priority);
                }
                continue;
            }

            self.styles.push(quick.clone());
            if let Some(linked) = quick.linked.as_deref().and_then(|id| defaults.get(id))
                && self.get(&linked.id).is_none()
                && self.find(&linked.name).is_none()
            {
                self.styles.push(linked.clone());
            }
        }
    }

    /// Rebase dependent styles and detach links to the removed record.
    pub fn remove(&mut self, id: &str) -> Option<Style> {
        let slot = self.styles.iter().position(|style| style.id == id)?;
        let removed = self.styles.remove(slot);
        self.metadata.remove(id);
        for dependent in &mut self.styles {
            if dependent.based_on.as_deref() == Some(id) {
                dependent.based_on = removed.based_on.as_deref().filter(|&parent| parent != dependent.id).map(str::to_owned);
            }
            for link in [&mut dependent.next, &mut dependent.linked] {
                if link.as_deref() == Some(id) {
                    *link = None;
                }
            }
        }
        Some(removed)
    }
    /// Derive an unused style identifier from its display name.
    pub fn new_id(&self, name: &str) -> String {
        let mut stem: String = name.chars().filter(|ch| ch.is_alphanumeric()).collect();
        if stem.is_empty() {
            stem.push_str("Style");
        }
        if self.get(&stem).is_none() {
            return stem;
        }

        let limit = self.styles.len();
        let mut occupied = std::collections::HashSet::new();
        for style in &self.styles {
            if let Some(suffix) = style.id.strip_prefix(&stem)
                && suffix.starts_with(|ch: char| ch.is_ascii_digit() && ch != '0')
                && let Ok(n) = suffix.parse::<usize>()
                && n <= limit
            {
                occupied.insert(n);
            }
        }
        // With the stem taken, at most `limit - 1` numbered identifiers can be occupied.
        let index = (1..=limit).find(|i| !occupied.contains(i)).unwrap_or(limit);
        format!("{stem}{index}")
    }
}

const MAX_STYLE_DEPTH: usize = 32;

pub(crate) struct Ancestry<'a> {
    entries: [&'a Style; MAX_STYLE_DEPTH],
    count: usize,
}

impl<'a> Ancestry<'a> {
    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = &'a Style> + '_ {
        self.entries[..self.count].iter().copied()
    }
}

fn builtin_paragraphs_and_runs(styles: &mut Vec<Style>) {
    let paragraph = |id: &str, name: &str, order| Style {
        id: id.to_owned(),
        name: name.to_owned(),
        based_on: Some("Normal".into()),
        priority: Some(order),
        builtin: true,
        ..Style::default()
    };
    let followed_by_body = |id: &str, name: &str, order| Style { next: Some("Normal".into()), ..paragraph(id, name, order) };
    let character = |id: &str, name: &str, order, chr| Style {
        kind: StyleKind::Character,
        chr,
        based_on: Some("DefaultParagraphFont".into()),
        quick: order < 99,
        ..paragraph(id, name, order)
    };
    let italic =
        |color: Option<Rgb>| CharProps { italic: Some(true), italic_cs: Some(true), color: color.map(TextColor::explicit), ..CharProps::default() };
    let plain_spacing = || ParaProps { space_after: Some(0.0), line_spacing: Some(LineSpacing::Multiple(1.0)), ..ParaProps::default() };
    let gray = Rgb(0x59, 0x59, 0x59);
    let darkest = Rgb(0x27, 0x27, 0x27);
    let graphite = Rgb(0x40, 0x40, 0x40);

    styles.extend([
        Style { based_on: None, quick: true, ..paragraph("Normal", "Normal", 0) },
        Style { kind: StyleKind::Character, hidden: true, based_on: None, ..paragraph("DefaultParagraphFont", "Default Paragraph Font", 1) },
        Style { para: plain_spacing(), quick: true, ..paragraph("NoSpacing", "No Spacing", 1) },
    ]);

    let hierarchy = [
        (20.0, 18.0, 4.0, false, HEADING_BLUE),
        (16.0, 8.0, 4.0, false, HEADING_BLUE),
        (14.0, 8.0, 4.0, false, HEADING_BLUE),
        (12.0, 4.0, 2.0, true, HEADING_BLUE),
        (12.0, 4.0, 2.0, false, HEADING_BLUE),
        (12.0, 2.0, 0.0, true, gray),
        (12.0, 2.0, 0.0, false, gray),
        (12.0, 0.0, 0.0, true, darkest),
        (12.0, 0.0, 0.0, false, darkest),
    ];
    styles.extend(hierarchy.into_iter().zip(1..=9).map(|((size, before, after, is_italic, rgb), level)| {
        let emphasis = is_italic.then_some(true);
        let family = if level <= 2 { HEADING_FONT } else { BODY_FONT };
        let id = format!("Heading{level}");
        Style {
            para: ParaProps {
                outline_level: Some((level - 1) as u8),
                space_before: Some(before),
                space_after: Some(after),
                keep_lines: Some(true),
                keep_next: Some(true),
                ..ParaProps::default()
            },
            chr: CharProps {
                font: Some(family.into()),
                size: Some(size),
                color: Some(TextColor::explicit(rgb)),
                italic: emphasis,
                italic_cs: emphasis,
                ..CharProps::default()
            },
            linked: Some(format!("{id}Char")),
            quick: level <= 3,
            ..followed_by_body(&id, &format!("Heading {level}"), 9 + level)
        }
    }));

    styles.extend([
        Style {
            para: ParaProps {
                space_after: Some(4.0),
                contextual_spacing: Some(true),
                line_spacing: Some(LineSpacing::Multiple(1.0)),
                ..ParaProps::default()
            },
            chr: CharProps { font: Some(HEADING_FONT.into()), size: Some(28.0), spacing: Some(-0.5), kern: Some(14.0), ..CharProps::default() },
            quick: true,
            ..followed_by_body("Title", "Title", 10)
        },
        Style {
            chr: CharProps { size: Some(14.0), spacing: Some(0.75), color: Some(TextColor::explicit(gray)), ..CharProps::default() },
            quick: true,
            ..followed_by_body("Subtitle", "Subtitle", 11)
        },
        character("SubtleEmphasis", "Subtle Emphasis", 19, italic(Some(graphite))),
        character("Emphasis", "Emphasis", 20, italic(None)),
        character("IntenseEmphasis", "Intense Emphasis", 21, italic(Some(HEADING_BLUE))),
        character("Strong", "Strong", 22, CharProps { bold: Some(true), bold_cs: Some(true), ..CharProps::default() }),
        Style {
            para: ParaProps { align: Some(Align::Center), space_before: Some(8.0), ..ParaProps::default() },
            chr: italic(Some(graphite)),
            quick: true,
            ..followed_by_body("Quote", "Quote", 29)
        },
    ]);

    let quote_edge = Some({
        let (value_color, value_space, mut stroke) = (Some(HEADING_BLUE), 10.0, Border::single(0.5));
        stroke.color = value_color;
        stroke.metrics.space = value_space;
        stroke
    });
    styles.extend([
        Style {
            para: ParaProps {
                align: Some(Align::Center),
                space_before: Some(18.0),
                space_after: Some(18.0),
                indent_left: Some(43.2),
                indent_right: Some(43.2),
                borders: Some(Borders { outer: [quote_edge, None, quote_edge, None], ..Default::default() }),
                ..ParaProps::default()
            },
            chr: italic(Some(HEADING_BLUE)),
            quick: true,
            ..followed_by_body("IntenseQuote", "Intense Quote", 30)
        },
        character(
            "SubtleReference",
            "Subtle Reference",
            31,
            CharProps { small_caps: Some(true), color: Some(TextColor::explicit(Rgb(0x5A, 0x5A, 0x5A))), ..CharProps::default() },
        ),
        character(
            "IntenseReference",
            "Intense Reference",
            32,
            CharProps {
                bold: Some(true),
                bold_cs: Some(true),
                small_caps: Some(true),
                spacing: Some(0.25),
                color: Some(TextColor::explicit(HEADING_BLUE)),
                ..CharProps::default()
            },
        ),
        character("BookTitle", "Book Title", 33, CharProps { bold: Some(true), bold_cs: Some(true), spacing: Some(0.25), ..italic(None) }),
        Style {
            para: ParaProps { indent_left: Some(36.0), contextual_spacing: Some(true), ..ParaProps::default() },
            quick: true,
            ..paragraph("ListParagraph", "List Paragraph", 34)
        },
        character(
            "Hyperlink",
            "Hyperlink",
            99,
            CharProps { underline: Some(Underline::Single), color: Some(TextColor::explicit(Rgb(0x46, 0x78, 0x86))), ..CharProps::default() },
        ),
        Style {
            para: ParaProps { space_after: Some(10.0), ..plain_spacing() },
            chr: CharProps { size: Some(9.0), ..italic(Some(Rgb(0x0E, 0x28, 0x41))) },
            ..followed_by_body("Caption", "Caption", 35)
        },
    ]);

    for section in ["Header", "Footer"] {
        let mut para = plain_spacing();
        para.tabs = Some(
            [(234.0, TabAlign::Center), (468.0, TabAlign::Right)]
                .into_iter()
                .map(|(pos, align)| TabStop { pos, appearance: From::from((align, TabLeader::None)) })
                .collect(),
        );
        styles.push(Style { para, ..paragraph(section, section, 99) });
    }

    for ((body_id, body_name), (reference_id, reference_name)) in [
        (("FootnoteText", "Footnote Text"), ("FootnoteReference", "Footnote Reference")),
        (("EndnoteText", "Endnote Text"), ("EndnoteReference", "Endnote Reference")),
    ] {
        styles.push(Style {
            para: plain_spacing(),
            chr: CharProps { size: Some(10.0), ..CharProps::default() },
            ..paragraph(body_id, body_name, 99)
        });
        styles.push(character(
            reference_id,
            reference_name,
            99,
            CharProps { vert_align: Some(crate::props::VertAlign::Superscript), ..CharProps::default() },
        ));
    }

    styles.push(Style {
        based_on: Some("Heading1".into()),
        para: ParaProps { outline_level: Some(9), space_before: Some(12.0), ..ParaProps::default() },
        ..followed_by_body("TOCHeading", "TOC Heading", 39)
    });
    styles.extend((0..9).map(|indent| {
        let level = indent + 1;
        Style {
            para: ParaProps { space_after: Some(5.0), indent_left: Some(12.0 * indent as f32), ..ParaProps::default() },
            ..followed_by_body(&format!("TOC{level}"), &format!("TOC {level}"), 39)
        }
    }));
}

fn builtin_tables(styles: &mut Vec<Style>) {
    let style = |id: &str, name: &str, priority, table| Style {
        id: id.to_owned(),
        name: name.to_owned(),
        kind: StyleKind::Table,
        based_on: Some("TableNormal".into()),
        para: ParaProps { space_after: Some(0.0), line_spacing: Some(LineSpacing::Multiple(1.0)), ..ParaProps::default() },
        priority: Some(priority),
        builtin: true,
        table: Some(table),
        ..Style::default()
    };
    let thin = |color| Border { color: Some(color), ..Border::single(0.5) };
    let banded = |id: &str, name: &str, parts| style(id, name, 60, TableStyleParts { band_size: Some(1), col_band_size: Some(1), ..parts });
    let bold = || CharProps { bold: Some(true), bold_cs: Some(true), ..CharProps::default() };

    styles.extend([
        style("TableGrid", "Table Grid", 59, TableStyleParts { borders: Some(Borders::all(Border::single(0.5))), ..TableStyleParts::default() }),
        Style { id: "TableNormal".into(), name: "Normal Table".into(), kind: StyleKind::Table, hidden: true, builtin: true, ..Style::default() },
        banded(
            "PlainTable1",
            "Plain Table 1",
            TableStyleParts {
                borders: Some(Borders::all(thin(Rgb(0xBF, 0xBF, 0xBF)))),
                header_chr: bold(),
                first_col_chr: bold(),
                band_fill: Some(Rgb(0xF2, 0xF2, 0xF2)),
                ..TableStyleParts::default()
            },
        ),
        banded(
            "GridTable1Light",
            "Grid Table 1 Light",
            TableStyleParts {
                borders: Some(Borders::all(thin(Rgb(0x99, 0x99, 0x99)))),
                header_chr: bold(),
                first_col_chr: bold(),
                ..TableStyleParts::default()
            },
        ),
    ]);

    for (accent, dark, light) in [
        ("Blue", Rgb(0x15, 0x60, 0x82), Rgb(0xC1, 0xE4, 0xF5)),
        ("Orange", Rgb(0xE9, 0x71, 0x32), Rgb(0xFB, 0xE2, 0xD5)),
        ("Green", Rgb(0x19, 0x6B, 0x24), Rgb(0xC1, 0xF0, 0xC8)),
        ("Purple", Rgb(0x71, 0x2E, 0x8D), Rgb(0xE5, 0xD2, 0xEE)),
    ] {
        let header = || CharProps { color: Some(TextColor::explicit(Rgb::WHITE)), ..bold() };
        for (id, name, parts) in [
            (
                format!("GridTable4Accent{accent}"),
                format!("Grid Table 4 – {accent}"),
                TableStyleParts {
                    borders: Some(Borders::all(thin(light))),
                    header_fill: Some(dark),
                    header_chr: header(),
                    first_col_chr: bold(),
                    band_fill: Some(light),
                    ..TableStyleParts::default()
                },
            ),
            (
                format!("ListTable3Accent{accent}"),
                format!("List Table 3 – {accent}"),
                TableStyleParts {
                    borders: Some(Borders::box_(thin(dark))),
                    header_fill: Some(dark),
                    header_chr: header(),
                    total_border_top: Some(thin(dark)),
                    ..TableStyleParts::default()
                },
            ),
        ] {
            styles.push(banded(&id, &name, parts));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(id: &str, display: &str, base: Option<&str>) -> Style {
        Style { id: id.to_owned(), name: display.to_owned(), based_on: base.map(str::to_owned), ..Style::default() }
    }

    fn table(id: &str, display: &str, base: Option<&str>) -> Style {
        Style { kind: StyleKind::Table, ..style(id, display, base) }
    }

    fn labels(sheet: &StyleSheet, start: &str) -> Vec<String> {
        sheet.chain(start).into_iter().map(|level| level.id.clone()).collect()
    }

    #[test]
    fn nearest_style_ancestors_are_applied_once_in_base_first_order() {
        let mut sheet = StyleSheet::empty();
        for index in 0..35u8 {
            let base = index.checked_sub(1).map(|n| format!("S{n}"));
            sheet.upsert(style(&format!("S{index}"), "Repeated", base.as_deref()));
        }
        assert_eq!(labels(&sheet, "S34"), (3..35).map(|n| format!("S{n}")).collect::<Vec<_>>());
        sheet.get_mut("S0").unwrap().based_on = Some("S1".into());
        assert_eq!(labels(&sheet, "S1"), ["S0", "S1"]);
        let mut default = StyleSheet::builtin();
        default.get_mut("Normal").unwrap().based_on = Some("Heading1".into());
        assert_eq!(labels(&default, "Heading1"), ["Normal", "Heading1"]);
    }

    #[test]
    fn native_style_records_keep_visibility_defaults_and_list_inheritance() {
        use serde_json::{from_value, to_value};

        let mut sheet = StyleSheet::empty();
        assert!(sheet.default_para_present);
        let old = to_value(&sheet).unwrap();
        let mut legacy = old;
        legacy.as_object_mut().unwrap().remove("defaultParaPresent");
        assert!(from_value::<StyleSheet>(legacy).unwrap().default_para_present);

        sheet.default_para_present = false;
        let track = Style { numbering_from_base: true, ..style("Audit", "", None) };
        assert_eq!(to_value(&track).unwrap()["numberingFromBase"], true);
        sheet.upsert(track);
        sheet.metadata.insert("Audit".into(), StyleMetadata { hidden: Some(true), semi_hidden: Some(false), ..StyleMetadata::default() });
        let restored: StyleSheet = from_value(to_value(&sheet).unwrap()).unwrap();
        assert_eq!(restored, sheet);
        assert!(restored.get("Audit").unwrap().numbering_from_base);
        let visibility = restored.metadata["Audit"];
        assert_eq!(visibility.visibility_records(true), (Some(true), Some(false)));
        assert_eq!(visibility.visibility_records(false), (Some(false), Some(false)));
    }

    #[test]
    fn older_paragraph_records_enable_adjusted_right_indent_and_false_overrides_it() {
        use crate::resolve::ResolvedPara;

        let mut sheet = StyleSheet::empty();
        let normal = sheet.resolve_para(&ParaProps::default());
        assert!(normal.adjust_right_indent);
        let mut prior = serde_json::to_value(normal).unwrap();
        prior.as_object_mut().unwrap().remove("adjustRightIndent");
        assert!(serde_json::from_value::<ResolvedPara>(prior).unwrap().adjust_right_indent);
        sheet.upsert(Style { para: ParaProps { adjust_right_indent: Some(true), ..Default::default() }, ..style("Normal", "Normal", None) });
        assert!(sheet.resolve_para(&ParaProps::default()).adjust_right_indent);
        let direct = ParaProps { adjust_right_indent: Some(false), ..Default::default() };
        let native = serde_json::to_value(direct).unwrap();
        assert_eq!(native["adjustRightIndent"], false);
        let loaded: ParaProps = serde_json::from_value(native).unwrap();
        assert_eq!(loaded.adjust_right_indent, Some(false));
        assert!(!sheet.resolve_para(&loaded).adjust_right_indent);
    }

    #[test]
    fn quick_styles_fill_a_blank_gallery_and_preserve_existing_choices() {
        let presets = StyleSheet::builtin();
        for required in ["Normal", "Heading1", "Heading9", "Title", "Strong", "TableGrid", "TOC3", "Hyperlink", "ListParagraph"] {
            assert!(presets.get(required).is_some(), "{required}");
        }
        assert_eq!(presets.find("heading 2").map(|record| record.id.as_str()), Some("Heading2"));
        assert_eq!(presets.gallery().first().map(|record| record.id.as_str()), Some("Normal"));
        assert!(presets.gallery().iter().any(|record| record.id == "Heading1"));

        let mut sheet = StyleSheet::empty();
        for (id, display, builtin, priority) in [
            ("Normal", "Normal", true, None),
            ("Heading1", "heading 1", true, None),
            ("Heading2", "Heading 2", true, Some(7)),
            ("Heading3", "Heading 3", false, None),
            ("AltSubtitle", "Subtitle", true, None),
        ] {
            sheet.upsert(Style { builtin, priority, ..style(id, display, None) });
        }
        sheet.get_mut("AltSubtitle").unwrap().para.space_after = Some(99.);
        sheet.add_default_gallery();
        for id in ["Normal", "NoSpacing", "Heading1", "Heading2", "Title", "AltSubtitle"] {
            assert!(sheet.gallery().iter().any(|record| record.id == id), "{id}");
        }
        assert_eq!(sheet.get("Heading2").unwrap().priority, Some(7));
        assert_eq!(sheet.get("Heading1").unwrap().priority, presets.get("Heading1").unwrap().priority);
        assert!(!sheet.get("Heading3").unwrap().quick);
        assert!(sheet.get("Subtitle").is_none());
        assert_eq!(sheet.get("AltSubtitle").unwrap().para.space_after, Some(99.));
        let mut blank = StyleSheet::empty();
        blank.add_default_gallery();
        assert!(blank.get("Title").is_some());
        assert!(blank.get("Heading1").unwrap().quick);
    }

    #[test]
    fn zero_band_dimensions_disable_the_corresponding_regions() {
        let mut look = TableLook::default();
        look.set(crate::props::TableLookOption::BandedColumns, true);
        for (index, bands) in [(1, [TablePart::Band1Horz, TablePart::Band1Vert]), (2, [TablePart::Band2Horz, TablePart::Band2Vert])] {
            let desired = PartSet::of_cell(&look, (1, 1), (index, 5), (index, 1, 4));
            assert!(bands.into_iter().all(|part| desired.contains(part)));
            let disabled = PartSet::of_cell(&look, (0, 0), (index, 5), (index, 1, 4));
            assert!(
                TablePart::ALL
                    .into_iter()
                    .filter(|p| matches!(p, TablePart::Band1Horz | TablePart::Band2Horz | TablePart::Band1Vert | TablePart::Band2Vert))
                    .all(|p| !disabled.contains(p))
            );
        }
        let defaults = StyleSheet::builtin().table_style("GridTable4AccentBlue").unwrap();
        assert_eq!((defaults.parts.band_size, defaults.parts.col_band_size), (Some(1), Some(1)));
    }

    #[test]
    fn normal_table_discards_its_properties_and_terminates_the_chain() {
        let mut sheet = StyleSheet::builtin();
        let red = Rgb(255, 0, 0);
        let requested = TableStyleParts {
            borders: Some(Borders::all(Border::single(2.))),
            fill: Some(red),
            header_fill: Some(red),
            cell_margins: Some([0., 10., 0., 10.]),
            ..Default::default()
        };
        let base = Style {
            para: ParaProps { space_after: Some(7.), ..Default::default() },
            chr: CharProps { bold: Some(true), ..Default::default() },
            table: Some(TableStyleParts { band_fill: Some(Rgb(0, 0, 255)), first_col_fill: Some(Rgb(0, 255, 0)), ..Default::default() }),
            ..table("Base", "Base", None)
        };
        sheet.upsert(base);
        let base = sheet.table_style("Base").unwrap();
        assert_eq!((base.text.paragraph.space_after, base.text.run.bold, base.parts.band_fill), (Some(7.), Some(true), Some(Rgb(0, 0, 255))));
        for (id, display, parent, own) in [
            ("TableNormal", "Normal Table", Some("Base"), true),
            ("Child", "Child", Some("TableNormal"), false),
            ("Own", "Own", Some("TableNormal"), true),
            ("Grandchild", "Grandchild", Some("Own"), false),
            ("Alone", "Alone", None, false),
        ] {
            let mut record = table(id, display, parent);
            if own {
                record.table = Some(requested.clone());
                record.chr.size = Some(24.);
                record.para.align = Some(Align::Center);
            }
            sheet.upsert(record);
        }
        for id in ["TableNormal", "Child"] {
            assert_eq!(sheet.table_style(id).unwrap(), TableStyleProps::default());
        }
        for id in ["Own", "Grandchild"] {
            let format = sheet.table_style(id).unwrap();
            assert_eq!(format.parts, requested);
            assert_eq!(
                (format.text.paragraph.align, format.text.run.size, format.text.paragraph.space_after, format.text.run.bold),
                (Some(Align::Center), Some(24.), None, None)
            );
        }
        for start in ["TableNormal", "Child", "Own", "Grandchild", "TableGrid"] {
            assert!(sheet.table_style_has_normal_table(start), "{start}");
        }
        for start in ["Alone", "Gone"] {
            assert!(!sheet.table_style_has_normal_table(start));
        }
        for (name, treated_as_normal) in
            [("Normal Table", true), ("normal table", true), ("Table Normal", true), ("TableNormal", false), ("Foo", false)]
        {
            assert_eq!(table("id", name, None).is_normal_table(), treated_as_normal);
            assert!(!style("id", name, None).is_normal_table());
        }
    }

    #[test]
    fn inherited_table_borders_merge_edge_by_edge() {
        let mut sheet = StyleSheet::builtin();
        let fill = Rgb(193, 0, 0);
        let top = Border::single(2.);
        sheet.upsert(Style {
            chr: CharProps { bold: Some(true), color: Some(TextColor::explicit(fill)), ..Default::default() },
            table: Some(TableStyleParts {
                borders: Some(Borders { outer: [Some(top), None, None, None], ..Default::default() }),
                header_fill: Some(fill),
                ..Default::default()
            }),
            ..table("Derived", "Derived", Some("TableGrid"))
        });
        let derived = sheet.table_style("Derived").unwrap();
        assert_eq!((derived.text.paragraph.space_after, derived.text.paragraph.line_spacing), (Some(0.), Some(LineSpacing::Multiple(1.))));
        assert_eq!((derived.text.run.bold, derived.text.run.color), (Some(true), Some(TextColor::explicit(fill))));
        let borders = derived.parts.borders.unwrap();
        assert_eq!((borders.outer[0], borders.outer[3], derived.parts.header_fill), (Some(top), Some(Border::single(0.5)), Some(fill)));
        assert!(sheet.table_style("Normal").is_none() && sheet.table_style("Missing").is_none());
        sheet.get_mut("TableGrid").unwrap().based_on = Some("Derived".into());
        assert!(sheet.table_style("Derived").is_some());
    }

    #[test]
    fn named_styles_and_their_regions_apply_the_same_bold_and_italic_for_complex_text() {
        let sheet = StyleSheet::builtin();
        for (given, expected) in [("My Style", "MyStyle"), ("Normal", "Normal1"), ("!!!", "Style")] {
            assert_eq!(sheet.new_id(given), expected);
        }
        for entry in &sheet.styles {
            for region in TablePart::ALL {
                let style = entry.table_part(region).chr;
                assert_eq!((style.bold, style.italic), (style.bold_cs, style.italic_cs), "{} {region:?}", entry.id);
            }
            assert_eq!((entry.chr.bold, entry.chr.italic), (entry.chr.bold_cs, entry.chr.italic_cs), "{}", entry.id);
        }
        let blue = sheet.get("GridTable4AccentBlue").unwrap();
        for region in [TablePart::FirstRow, TablePart::FirstCol] {
            let format = blue.table_part(region).chr;
            assert_eq!((format.bold, format.bold_cs), (Some(true), Some(true)));
        }
    }

    #[test]
    fn explicit_wrap_can_override_no_wrap_in_each_region() {
        for region in TablePart::ALL {
            let mut base = table("Base", "Base", None);
            base.set_table_part(region, PartFormat { no_wrap: Some(true), ..Default::default() });
            assert_eq!(base.table_part(region).no_wrap, Some(true));
            let mut derived = table("Derived", "Derived", Some("Base"));
            derived.set_table_part(region, PartFormat { no_wrap: Some(false), ..Default::default() });
            let serialized = serde_json::to_value(&derived).unwrap();
            assert!(serialized.to_string().contains("\"noWrap\":false"));
            let decoded: Style = serde_json::from_value(serialized).unwrap();
            assert_eq!(decoded.table_part(region).no_wrap, Some(false));

            let mut sheet = StyleSheet::empty();
            sheet.upsert(base);
            sheet.upsert(decoded);
            assert_eq!(sheet.table_style("Derived").unwrap().part(region).no_wrap, Some(false));
            derived.set_table_part(region, PartFormat::default());
            assert!(derived.table.is_none());
            sheet.upsert(derived);
            assert_eq!(sheet.table_style("Derived").unwrap().part(region).no_wrap, Some(true));
        }
    }
}
