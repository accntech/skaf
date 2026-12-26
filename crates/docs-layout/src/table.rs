//! Fixed and autofit table geometry for pagination, painting and hit testing.

use std::collections::HashMap;

use skaf_docs_geom::Rect;
use skaf_docs_model::numbering::Counters;
use skaf_docs_model::props::{Align, Border, BorderStyle, Borders, CellDiagonalBorders, HeightRule, Rgb, TextDirection, VAlign, VMerge};
use skaf_docs_model::styles::{PartSet, StyleRow, TablePart, TableStyleProps};
use skaf_docs_model::{Row, StoryRef, Table};

use crate::para::{CellText, ClKind, ParaLayout};
use crate::{BoxInput, BoxLayout, Ctx, Placed, ViewMode, layout_box};

mod frame;
mod measure;
mod style;
pub(crate) use frame::float_offset_shift;
use frame::{TableFrame, row_alignment_shift, table_frame};
pub use style::{CellBorders, cell_borders, cell_margins};
use style::{
    Region, RegionLook, default_margins, region_look, region_of, region_properties, region_text, resolved_cell_borders, row_cell_spacing,
    table_borders,
};
pub(crate) use style::{effective_style_row, table_style};
mod merge;
mod paint;
mod split;
use measure::{Geometry, MeasuredRow};
pub(crate) use merge::merge_rows_after;
pub(crate) use paint::{border_axis_outset, border_x_at};
mod width;
pub use split::{split_row, split_row_keeping_cells};
pub(crate) use width::MEASURE_WIDE;
use width::{autofit, column_content, grid_with_columns};
pub use width::{autofit_widths, measure_table_columns};

/// One measured row. Coordinates are local to the table horizontally and the row vertically.
pub struct RowLayout {
    pub height: f32,
    pub(crate) cant_split: bool,
    pub(crate) header: bool,
    pub items: Vec<Placed>,
    /// Below the row content, including the retained margin and border.
    pub bottom: f32,
    /// Border clearance needed before the next row.
    pub edge: f32,
    pub cells: Vec<CellPart>,
    pub merge: MergeEdges,
}

/// Decorations exposed at a page break through one or more vertical merges.
/// Owned geometry for a row that crosses a vertical merge.
pub type MergeEdges = RowEdges<Vec<Placed>, Vec<(f32, f32)>>;

#[derive(Clone, Default)]
pub struct RowEdges<Drawings, Intervals> {
    pub decoration: [Drawings; 2],
    pub coverage: [Intervals; 2],
}

impl MergeEdges {
    /// The leading background belongs only on a new column or sheet.
    pub(super) fn fragment(&self, starts: bool) -> RowEdges<&[Placed], &[(f32, f32)]> {
        let [leading, trailing] = &self.decoration;
        let [through, closing] = &self.coverage;
        RowEdges { decoration: [if starts { leading } else { &[] }, trailing], coverage: [through, closing] }
    }

    /// When splitting a row, every merge that reached the break has to be
    /// treated as open in the first piece, including merges ending in this row.
    fn spans_at_split(&self) -> Vec<(f32, f32)> {
        self.fragment(false).active_merges().collect()
    }
}

impl RowEdges<&[Placed], &[(f32, f32)]> {
    fn active_merges(&self) -> impl Iterator<Item = (f32, f32)> + '_ {
        self.coverage.iter().flat_map(|ranges| ranges.iter().copied())
    }
}

/// Drawing ranges and content fit information for one cell in a row.
#[derive(Clone)]
pub struct CellPart {
    pub items: std::ops::Range<usize>,
    pub(crate) content: std::ops::Range<usize>,
    pub(crate) top: f32,
    /// Content cutoff including the final paragraph's spacing. Rotated and covered cells omit it.
    pub end: Option<f32>,
    pub(crate) align: Option<CellAlign>,
}

#[derive(Clone)]
pub(crate) struct CellAlign {
    pub height: f32,
    pub valign: VAlign,
    pub dy: f32,
}

/// Geometry and rows for a laid-out table, with page-dependent merge adjustments.
pub struct TableLayout {
    pub rows: Vec<RowLayout>,
    pub x: f32,
    pub width: f32,
    pub(crate) border_bounds: (f32, f32),
    /// Row indexes, in ascending order, that need reflow if a merge crosses a page boundary.
    merges: Vec<(usize, Vec<MergeRestart>)>,
    cell_text: HashMap<Region, CellText>,
}

struct MergeRestart {
    span_h: f32,
    ci: usize,
    turned: Option<MergedTurned>,
}

struct MergedTurned {
    frame: TurnedFrame,
    len: f32,
    insets: f32,
    content: std::ops::Range<usize>,
    region: Region,
    snap: (Counters, u32),
}

#[derive(Clone, Copy)]
struct TurnedFrame {
    x: f32,
    top: f32,
    cw: f32,
    left_margin: f32,
    turn: TextDirection,
    valign: VAlign,
}

fn valign_offset(align: VAlign, room: f32, content: f32) -> f32 {
    let unused = (room - content).max(0.);
    match align {
        VAlign::Bottom => unused,
        VAlign::Center => unused * 0.5,
        VAlign::Top => 0.,
    }
}

fn turned_across(cell: &skaf_docs_model::Cell, laid_out: &BoxLayout) -> f32 {
    let hidden_end = if cell.props.hide_mark {
        if cell.blocks.last().and_then(|block| block.as_para()).is_some_and(|p| p.text.is_empty()) {
            Some(laid_out.last_top)
        } else {
            laid_out.mark_top
        }
    } else {
        None
    };
    hidden_end.unwrap_or(laid_out.height).max(laid_out.floats_bottom)
}

fn place_turned(items: &mut [Placed], frame: TurnedFrame, len: f32, across: f32) {
    let padding = valign_offset(frame.valign, frame.cw, across);
    let origin = frame.x + frame.left_margin;
    let top = frame.top;
    let (left, top) = if frame.turn == TextDirection::Up { (origin + padding, top + len) } else { (origin + frame.cw - padding, top) };
    items.iter_mut().for_each(|item| item.turn(frame.turn, left, top));
}

// Size probes use a Letter body. Explicit sizes can use the full supported page height.
const TURNED_MAX: f32 = 648.;
const TURNED_LIMIT: f32 = 1584.;

struct Turned {
    turn: TextDirection,
    len: f32,
    across: f32,
    snap: (Counters, u32),
    region: Region,
    top: f32,
}

fn grid_cols(table: &Table) -> usize {
    crate::work::steps(table.rows.len());
    // Allow a full grid and omitted columns at either edge without allocating from an untrusted count.
    table.cols().clamp(1, skaf_docs_model::table::MAX_COLS * 3)
}

fn natural_length(items: &[Placed]) -> f32 {
    let measured = items.iter().filter_map(|item| {
        let Placed::Lines { para, l0, l1, x, .. } = item else { return None };
        let fmt = &para.rp;
        let pad = x.max(0.) + fmt.indent_left.max(0.) + fmt.indent_right.max(0.) + fmt.indent_first.max(0.);
        let lines = para.lines.get(*l0..*l1).unwrap_or_default();
        let widest = lines.iter().fold(0_f32, |previous, line| {
            let ink = if line.vis.is_empty() {
                line.xs.first().copied().zip(line.xs.last().copied())
            } else {
                Some(line.vis.iter().fold((f32::MAX, f32::MIN), |(start, end), glyph| (start.min(glyph.x), end.max(glyph.x + glyph.w))))
            };
            if let Some((start, end)) = ink
                && end >= start
            {
                previous.max(pad + end - start + line.hyphen.map_or(0., |mark| mark.2))
            } else {
                previous
            }
        });
        Some(widest)
    });
    measured.fold(0., f32::max) + 0.5
}

struct MeasuredCell {
    track: CellTrack,
    content: CellFlow,
    region: Region,
    merge: VMerge,
    alignment: VAlign,
    shading: Option<Rgb>,
    edges: Borders,
    margins: [f32; 4],
    row_padding: f32,
}

/// The cell's column span stays in grid order, even when its extent is mirrored.
struct CellTrack {
    columns: std::ops::Range<usize>,
    left: f32,
    width: f32,
}

struct CellFlow {
    /// The measured height including margins and borders.
    height: f32,
    /// Bottom of the content before applying vertical alignment.
    end: f32,
    /// Turned items remain in their local frame until the final row heights are known.
    rotation: Option<Turned>,
    placements: Vec<Placed>,
}

pub fn layout_table(ctx: &mut Ctx, story: StoryRef, t: &Table, path: &[u32], avail: f32, depth: usize, in_cell: bool) -> TableLayout {
    measure::build(ctx, story, t, path, avail, depth, RowMeasure { rows: &t.rows, nested: in_cell })
}

/// Measure the rows needed to decide whether the table can start in the remaining page space.
/// Keep the source table intact so the leading rows still use its column widths and border
/// rules. The merge index can inspect the first omitted row for continuations.
pub(crate) fn layout_table_prefix(ctx: &mut Ctx, story: StoryRef, t: &Table, path: &[u32], avail: f32, depth: usize, count: usize) -> TableLayout {
    measure::build(ctx, story, t, path, avail, depth, RowMeasure { rows: &t.rows[..count.min(t.rows.len())], nested: false })
}

struct RowMeasure<'a> {
    rows: &'a [Row],
    nested: bool,
}

#[cfg(test)]
mod tests;
