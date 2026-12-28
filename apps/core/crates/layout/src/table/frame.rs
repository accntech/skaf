use super::*;

const MAX_COORDINATE: f32 = 1_000_000_000.;
const MAX_WIDTH_FACTOR: f32 = 10.;

pub(super) fn width_coordinate(value: f32) -> f32 {
    if value.is_finite() { value.clamp(-MAX_COORDINATE, MAX_COORDINATE) } else { 0. }
}

pub(super) struct TableFrame {
    pub(super) ncols: usize,
    pub(super) colx: Vec<f32>,
    pub(super) acc: f32,
    pub(super) total: f32,
    pub(super) margins_def: [f32; 4],
    pub(super) tborders: Borders,
    pub(super) rtl: bool,
    pub(super) x: f32,
}

struct Anchors {
    indent: f32,
    leading_margin: f32,
    trailing_margin: f32,
    leading_border: f32,
    trailing_border: f32,
}

impl Anchors {
    fn resolve(table: &Table, default_edges: Borders, default_insets: [f32; 4]) -> Self {
        let first_row = table.rows.first();
        let first = first_row.and_then(|row| row.cells.first());
        let last = first_row.and_then(|row| row.cells.last());
        let row_edges = first_row.and_then(|row| row.props.exceptions.as_ref()).and_then(|e| e.borders).unwrap_or_default();
        let edge = |cell: Option<&document::Cell>, exterior: bool| {
            let select = |value: Borders| if exterior { value.outer[3] } else { value.seams[1] };
            cell.and_then(|cell| cell.props.borders?.outer[3])
                .or_else(|| select(row_edges))
                .or_else(|| select(default_edges))
                .filter(Border::is_visible)
                .map_or(0., |edge| edge.metrics.width.clamp(0., 12.))
        };
        let outer_inset = |cell: Option<&document::Cell>, side| cell.map_or(default_insets, |cell| cell.props.resolved_margins(default_insets))[side];
        let single = first_row.is_none_or(|row| row.cells.len() <= 1);
        Self {
            indent: width_coordinate(table.props.indent.unwrap_or(0.)),
            leading_margin: outer_inset(first, 1),
            trailing_margin: outer_inset(last, 3),
            leading_border: edge(first, true),
            trailing_border: edge(last, single),
        }
    }

    fn start(&self, table: &Table, old_mode: bool, nested: bool, has_style: bool) -> f32 {
        if !old_mode || nested && table.props.float.is_none() {
            let inherited = if table.props.bidi_visual { self.trailing_border / 2. } else { 0. };
            self.indent + self.leading_border / 2. + inherited
        } else if table.props.indent.is_some() || has_style {
            self.indent - self.leading_margin
        } else {
            self.indent
        }
    }
}

pub(crate) fn float_offset_shift(ctx: &Ctx, table: &Table) -> f32 {
    let old_mode = ctx.doc.settings.effective_compat_mode() < 15;
    if old_mode && table.props.bidi_visual {
        return 0.;
    }
    let theme = table_style(ctx, table);
    let anchors = Anchors::resolve(table, table_borders(table, theme.as_ref()), default_margins(table, theme.as_ref()));
    if old_mode {
        anchors.leading_margin - anchors.indent
    } else if table.props.bidi_visual {
        let fallback = if anchors.leading_border > 0. { 0. } else { 0.72 };
        anchors.trailing_border / 2. - fallback
    } else {
        -anchors.leading_border / 2.
    }
}

pub(super) fn table_frame(ctx: &mut Ctx, table: &Table, available: f32, depth: usize, nested: bool, theme: Option<&TableStyleProps>) -> TableFrame {
    let available = width_coordinate(available).max(0.);
    let read = ctx.opts.view == ViewMode::Read;
    let old_mode = ctx.doc.settings.effective_compat_mode() < 15;
    let margins_def = default_margins(table, theme);
    let borders = table_borders(table, theme);
    let anchor = Anchors::resolve(table, borders, margins_def);
    let start = anchor.start(table, old_mode, nested, theme.is_some());
    let auto_align = !matches!(table.props.align, Some(Align::Center | Align::Right));
    let ncols = grid_cols(table);
    let mut grid = grid_with_columns(table, available, ncols);
    let grid_total = grid.iter().copied().sum::<f32>();
    let mut percent_base = if depth <= 1 { ctx.pct_base.map(width_coordinate).unwrap_or(available) } else { available };
    if old_mode && !nested {
        percent_base += (anchor.leading_margin + anchor.trailing_margin).max(0.);
    }
    let own_width = if let Some(pct) = table.props.width_pct.filter(|n| n.is_finite() && *n > 0.) {
        Some(percent_base * (pct / 100.).min(MAX_WIDTH_FACTOR))
    } else {
        table.props.width.filter(|n| n.is_finite() && *n > 0.).map(width_coordinate)
    };

    let mut total = own_width.unwrap_or(grid_total);
    if own_width.is_some() {
        resize_grid(&mut grid, grid_total, total, true);
    } else if total > available * 1.5 && !table.props.fixed {
        resize_grid(&mut grid, total, available, false);
        total = available;
    }
    if read && available > 0. && total > available {
        resize_grid(&mut grid, total, available, true);
        total = available;
    }
    if !table.props.fixed {
        let equations = ctx.eq_count;
        let measured = column_content(ctx, table, theme, depth, &grid);
        ctx.eq_count = equations;
        if let Some(requested) = measured {
            let automatic = super::width::automatic(table);
            let fit_width = if automatic && auto_align { (available - start.max(0.)).max(1.) } else { available };
            autofit(&mut grid, &requested, table, fit_width);
            let fitted = grid.iter().sum::<f32>();
            let capacity = if automatic { fit_width } else { available.max(total) };
            if fitted > capacity {
                resize_grid(&mut grid, fitted, capacity, true);
            }
            total = grid.iter().sum();
        }
    }

    let mut colx = Vec::with_capacity(ncols + 1);
    colx.push(0.);
    colx.extend(grid.into_iter().scan(0., |x, width| {
        *x += width;
        Some(*x)
    }));
    let mut acc = colx.last().copied().unwrap_or(0.);
    let room = (available - start.max(0.)).max(acc.min(available) * 0.5).max(1.);
    if read && auto_align && acc > room {
        let shrink = room / acc;
        for x in &mut colx {
            *x *= shrink;
        }
        acc = room;
        total = room;
    }

    let rtl = table.props.bidi_visual;
    let slack = available - total;
    let mut x = match table.props.align {
        Some(Align::Center) => slack / 2.,
        Some(Align::Right) => {
            if rtl {
                0.
            } else {
                slack
            }
        }
        _ if rtl => slack - start,
        _ => start,
    };
    if read {
        x = if slack < 0. && rtl { slack } else { x.max(0.).min(slack.max(0.)) };
    }
    TableFrame { ncols, colx, acc, total, margins_def, tborders: borders, rtl, x }
}

fn resize_grid(grid: &mut [f32], before: f32, after: f32, proportion: bool) {
    if proportion && before > 0. && before < 1. {
        for value in grid {
            *value = (*value / before) * after;
        }
    } else {
        let rate = after / if proportion && before > 0. { before } else { before.max(1.) };
        for value in grid {
            *value *= rate;
        }
    }
}

pub(super) fn row_alignment_shift(table: &Table, row: &Row, grid: &[f32], available: f32, table_x: f32, rtl: bool) -> f32 {
    let Some(align) = row.props.align else { return 0. };
    if row.cells.iter().any(|cell| cell.props.vmerge != VMerge::None) {
        return 0.;
    }
    let last = grid.len().saturating_sub(row.grid_after().saturating_add(1));
    let (Some(&start), Some(&end), Some(&total)) = (grid.get(row.first_grid()), grid.get(last), grid.last()) else { return 0. };
    let floating = table.props.float.is_some();
    let free = (if floating { total } else { available }) - (end - start);
    let position = match (align, rtl) {
        (Align::Center, _) => free * 0.5,
        (Align::Left, true) | (Align::Right, false) => free,
        (Align::Left, false) | (Align::Right, true) => 0.,
        _ => return 0.,
    };
    let local_start = if rtl { total - end } else { start };
    position - local_start - if floating { 0. } else { table_x }
}
