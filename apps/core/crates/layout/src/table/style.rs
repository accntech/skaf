//! Resolve format properties in logical grid order before measuring cells.
use super::*;
use document::Document;

const DEFAULT_INSET: [f32; 4] = [0., 5.4, 0., 5.4];

fn theme(doc: &Document, table: &Table) -> Option<TableStyleProps> {
    doc.styles.table_style(table.props.style.as_deref()?)
}

pub(crate) fn table_style(ctx: &Ctx, table: &Table) -> Option<TableStyleProps> {
    theme(ctx.doc, table)
}

pub(super) fn default_margins(table: &Table, style: Option<&TableStyleProps>) -> [f32; 4] {
    table.props.cell_margins.unwrap_or_else(|| style.and_then(|s| s.parts.cell_margins).unwrap_or(DEFAULT_INSET))
}

pub fn cell_margins(doc: &Document, table: &Table, row: usize, cell: usize) -> [f32; 4] {
    let defaults = table.props.cell_margins.unwrap_or_else(|| default_margins(table, theme(doc, table).as_ref()));
    match table.rows.get(row).and_then(|row| row.cells.get(cell)) {
        Some(cell) => cell.props.resolved_margins(defaults),
        None => defaults,
    }
}

/// Horizontal space between adjacent cells in a laid-out row.
pub fn cell_spacing(doc: &Document, table: &Table, row: usize) -> f32 {
    let style = theme(doc, table);
    table.rows.get(row).map_or(0., |source| row_cell_spacing(table, style.as_ref(), source, effective_style_row(table, style.as_ref(), row)))
}

#[derive(Default)]
pub(super) struct RegionLook {
    pub(super) fill: Option<Rgb>,
    pub(super) v_align: Option<VAlign>,
    pub(super) borders: Vec<(TablePart, Borders)>,
    pub(super) diagonals: CellDiagonalBorders,
}

pub(super) fn region_look(style: &TableStyleProps, mask: Region) -> RegionLook {
    mask.iter().fold(RegionLook::default(), |mut paint, region| {
        let slot = style.part(region);
        if let Some(align) = slot.v_align {
            paint.v_align = Some(align);
        }
        if slot.shading_record.is_some() || slot.fill.is_some() {
            paint.fill = slot.fill;
        }
        if let Some(edges) = slot.diagonal_borders {
            paint.diagonals.overlay(*edges);
        }
        if region != TablePart::WholeTable {
            paint.borders.extend(slot.borders.map(|border| (region, border)));
        }
        paint
    })
}

pub(super) fn table_borders(table: &Table, style: Option<&TableStyleProps>) -> Borders {
    let mut cascade = style.and_then(|s| s.parts.borders).unwrap_or_default();
    if let Some(direct) = &table.props.borders {
        cascade.overlay(direct);
    }
    cascade
}

pub fn cell_borders(doc: &Document, table: &Table, row: usize, cell: usize) -> Borders {
    CellBorders::new(doc, table).of(row, cell)
}

/// Shared style data for repeated queries against a single table.
pub struct CellBorders<'a> {
    table: &'a Table,
    theme: Option<TableStyleProps>,
    defaults: Borders,
    column_count: usize,
}

impl<'a> CellBorders<'a> {
    pub fn new(doc: &Document, table: &'a Table) -> Self {
        let theme = theme(doc, table);
        let defaults = table_borders(table, theme.as_ref());
        Self { table, theme, defaults, column_count: grid_cols(table) }
    }

    pub fn of(&self, row: usize, index: usize) -> Borders {
        let Some(source) = self.table.rows.get(row).and_then(|r| r.cells.get(index)) else { return Borders::default() };
        let at = (self.table.grid_col(row, index), source.span(), self.column_count);
        let appearance = self.theme.as_ref().map(|style| {
            let mask = region_of(self.table, Some(style), row, at, source.props.table_regions);
            region_look(style, mask)
        });
        resolved_cell_borders(self.table, row, index, at, appearance.as_ref().map(|a| a.borders.as_slice()), self.defaults)
    }
}

pub(super) fn resolved_cell_borders(
    table: &Table,
    row: usize,
    cell: usize,
    (start, span, columns): (usize, usize, usize),
    conditional: Option<&[(TablePart, Borders)]>,
    defaults: Borders,
) -> Borders {
    let Some(source) = table.rows.get(row) else { return Borders::default() };
    let leading = start == source.first_grid();
    let trailing = start.saturating_add(span) >= columns.saturating_sub(source.grid_after());
    let first = row == 0;
    let last = row + 1 == table.rows.len();
    let shape = |edges: Borders| {
        [
            if first { edges.outer[0] } else { edges.seams[0] },
            if last { edges.outer[2] } else { edges.seams[0] },
            if leading { edges.outer[3] } else { edges.seams[1] },
            if trailing { edges.outer[1] } else { edges.seams[1] },
        ]
    };
    let own = source.cells.get(cell).and_then(|c| c.props.borders).unwrap_or_default();
    let row_edges = shape(source.props.exceptions.as_ref().and_then(|props| props.borders).unwrap_or_default());
    let masked = conditional.map(|parts| document::styles::part_borders(parts, (row, table.rows.len()), (leading, trailing))).unwrap_or_default();
    let inherited = [
        masked.outer[0],
        masked.outer[2],
        if leading { masked.outer[3] } else { masked.seams[1] },
        if trailing { masked.outer[1] } else { masked.seams[1] },
    ];
    let mut sides = [own.outer[0], own.outer[2], own.outer[3], own.outer[1]];
    let outer = shape(defaults);
    for index in 0..sides.len() {
        sides[index] = sides[index].or(row_edges[index]).or(inherited[index]).or(outer[index]);
    }
    {
        let mut edges = Borders::default();
        edges.outer[0] = sides[0];
        edges.outer[2] = sides[1];
        edges.outer[3] = sides[2];
        edges.outer[1] = sides[3];
        edges
    }
}

pub(crate) fn effective_style_row(table: &Table, style: Option<&TableStyleProps>, index: usize) -> StyleRow {
    let Some(source) = table.rows.get(index) else { return StyleRow::default() };
    let inherited = style.map_or_else(StyleRow::default, |style| {
        let mask = region_of(table, Some(style), index, (0, 1, 1), None);
        mask.iter().fold(style.parts.row.unwrap_or_default(), |mut rules, region| {
            if (region.is_row() || region == TablePart::WholeTable)
                && let Some(overlay) = style.parts.regions.get(&region).and_then(|values| values.row)
            {
                rules.overlay(overlay);
            }
            rules
        })
    });
    let props = &source.props;
    StyleRow {
        cant_split: (props.cant_split || props.allow_split_override).then_some(props.cant_split).or(inherited.cant_split),
        header: props.header.then_some(true).or(inherited.header),
        ..inherited
    }
}

pub(super) fn row_cell_spacing(table: &Table, theme: Option<&TableStyleProps>, row: &Row, flags: StyleRow) -> f32 {
    let exception = row.props.exceptions.as_ref().and_then(|e| e.cell_spacing);
    [row.props.cell_spacing, exception, table.props.cell_spacing, flags.cell_spacing, theme.and_then(|style| style.parts.cell_spacing)]
        .into_iter()
        .flatten()
        .next()
        .filter(|points| points.is_finite())
        .map_or(0., |points| points.clamp(0., 1584.))
}

pub(super) type Region = PartSet;

pub(super) fn region_of(table: &Table, style: Option<&TableStyleProps>, row: usize, grid: (usize, usize, usize), cell_slot: Option<u16>) -> Region {
    let bands = style.map_or((0, 0), |s| (s.parts.band_size.unwrap_or_default(), s.parts.col_band_size.unwrap_or_default()));
    let inferred = PartSet::of_cell(&table.props.look, bands, (row, table.rows.len()), grid);
    let row_slot = table.rows.get(row).and_then(|row| row.props.table_regions);
    inferred.with_declared(row_slot, cell_slot)
}

pub(super) fn region_text(style: &TableStyleProps, mask: Region) -> CellText {
    region_properties(style, mask).0
}

pub(super) fn region_properties(style: &TableStyleProps, mask: Region) -> (CellText, bool) {
    let mut text = CellText::from_table(&style.text.paragraph);
    let mut atomic = false;
    for region in mask.iter() {
        let record = style.part(region);
        text.overlay(style.parts.region_paragraphs.get(&region), record.align, &record.chr);
        if let Some(value) = record.no_wrap {
            atomic = value;
        }
    }
    (text, atomic)
}
