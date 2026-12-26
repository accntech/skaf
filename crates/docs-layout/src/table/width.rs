use super::*;
use skaf_docs_model::Block;

type Bounds = (f32, f32);
const MAX_MEASURE: f32 = 1584.;
const NESTED_WRAP_LIMIT: f32 = 100_000.;
const MAX_SAMPLE_PARAGRAPHS: usize = 4000;
const EMPTY_CELL_WIDTH: f32 = 12.;
pub(crate) const MEASURE_WIDE: f32 = 15_840.;

#[derive(Clone, Copy)]
struct Demand {
    first: usize,
    span: usize,
    width: Bounds,
}

struct WidthRequirements {
    singles: Vec<Bounds>,
    spans: Vec<Demand>,
}

impl WidthRequirements {
    fn new(columns: usize) -> Self {
        Self { singles: vec![(0., 0.); columns], spans: Vec::new() }
    }

    fn demand(&mut self, first: usize, span: usize, width: Bounds) {
        if first >= self.singles.len() {
            return;
        }
        if span == 1 {
            let col = &mut self.singles[first];
            col.0 = col.0.max(width.0);
            col.1 = col.1.max(width.1);
        } else {
            self.spans.push(Demand { first, span, width });
        }
    }

    fn resolve(mut self, weights: Option<&[f32]>, floor: Option<f32>) -> Vec<Bounds> {
        let columns = self.singles.len();
        for Demand { first, span, width } in self.spans {
            let end = first.saturating_add(span).min(columns);
            if first >= end {
                continue;
            }
            let section = &mut self.singles[first..end];
            let weights = weights.map(|grid| &grid[first..end]);
            let (low, high) = sum_bounds(section, false);
            let expand = ((width.0 - low).max(0.), (width.1 - high).max(0.));
            let equal = expand.0 / section.len() as f32;
            let extra = expand.1 / section.len() as f32;
            let weight = |w| clean(w, NESTED_WRAP_LIMIT);
            let mass: f32 = weights.into_iter().flatten().copied().map(weight).sum();
            for (index, slot) in section.iter_mut().enumerate() {
                let add = weights.filter(|_| mass > 0.).map_or(equal, |grid| expand.0 * weight(grid[index]) / mass);
                slot.0 += add;
                slot.1 += extra;
                if floor.is_some() {
                    slot.1 = slot.1.max(slot.0);
                }
            }
        }
        if let Some(floor) = floor {
            for (low, high) in &mut self.singles {
                *low = low.max(floor);
                *high = high.max(*low);
            }
        }
        self.singles
    }
}

fn clean(value: f32, upper: f32) -> f32 {
    if value.is_finite() { value.clamp(0., upper) } else { 0. }
}

fn sum_bounds(sizes: &[Bounds], cover_min: bool) -> Bounds {
    let mut result = (0., 0.);
    for &(low, high) in sizes {
        result.0 += low;
        result.1 += if cover_min { high.max(low) } else { high };
    }
    result
}

fn indents(layout: &ParaLayout) -> f32 {
    let p = &layout.rp;
    p.indent_left.max(0.) + p.indent_right.max(0.) + p.indent_first.max(0.)
}

fn intrinsic_text(layout: &ParaLayout, shape_positions: bool) -> Bounds {
    let mut token_width = 0f32;
    let mut measured_line = 0f32;
    let mut trailing = 0f32;
    let mut token_max = 0f32;
    let mut line_max = 0f32;
    for cluster in &layout.clusters {
        use ClKind::*;
        let advance = if shape_positions { cluster.adv.max(0.) } else { clean(cluster.adv, NESTED_WRAP_LIMIT) };
        let can_continue = if shape_positions {
            if matches!(cluster.kind, Text | Object(_)) {
                token_width += advance;
            }
            matches!(cluster.kind, Text | Object(_) | Marker)
        } else {
            match cluster.kind {
                Space => trailing += advance,
                ManualBreak(_) => {
                    line_max = line_max.max(measured_line);
                    measured_line = 0.;
                    trailing = 0.;
                }
                _ => {
                    measured_line += trailing + advance;
                    token_width += advance;
                    trailing = 0.;
                }
            }
            !matches!(cluster.kind, Space | ManualBreak(_))
        };
        if !can_continue || cluster.break_after && (!shape_positions || matches!(cluster.kind, Text | Object(_) | Marker)) {
            token_max = token_max.max(token_width);
            token_width = 0.;
        }
    }
    let add = indents(layout);
    token_max = token_max.max(token_width);
    if shape_positions {
        let widest = layout
            .lines
            .iter()
            .map(|row| {
                let mut first = f32::INFINITY;
                let mut last = f32::NEG_INFINITY;
                for k in row.c0..row.c1 {
                    if let (Some(c), Some(left), Some(right)) = (layout.clusters.get(k), row.cl_left(k), row.cl_right(k)) {
                        first = first.min(left.min(right));
                        if !matches!(c.kind, ClKind::Space | ClKind::Marker | ClKind::LineBreak | ClKind::PageBreak | ClKind::ColumnBreak) {
                            last = last.max(left.max(right));
                        }
                    }
                }
                if last > first { last - first + row.hyphen.map_or(0., |hyphen| hyphen.2) } else { 0. }
            })
            .fold(0., f32::max);
        let least = if token_max.is_finite() { token_max } else { 0. };
        (least + add, if widest.is_finite() { widest.max(least) } else { least } + add)
    } else {
        (token_max + add, line_max.max(measured_line) + add)
    }
}

pub fn measure_table_columns(doc: &skaf_docs_model::Document, table: &Table) -> Vec<(f32, f32)> {
    let style = table.props.style.as_deref().and_then(|id| doc.styles.table_style(id));
    let defaults = default_margins(table, style.as_ref());
    let count = grid_cols(table).clamp(1, skaf_docs_model::table::MAX_COLS);
    let page = doc.last_section.text_width();
    let fields = crate::FieldCtx::default();
    let mut requirements = WidthRequirements::new(count);
    let mut remaining = MAX_SAMPLE_PARAGRAPHS;
    let mut formatting = HashMap::new();
    'sample: for (index, row) in table.rows.iter().enumerate() {
        let mut first = row.first_grid();
        for cell in &row.cells {
            let span = cell.span();
            let mut bounds = (EMPTY_CELL_WIDTH, EMPTY_CELL_WIDTH);
            let region = region_of(table, style.as_ref(), index, (first, span, count), cell.props.table_regions);
            let (text, line_is_atomic) = match style.as_ref() {
                Some(style) => {
                    let entry = formatting.entry(region).or_insert_with(|| region_properties(style, region));
                    (Some(&entry.0), entry.1)
                }
                None => (None, false),
            };
            if cell.props.vmerge != VMerge::Continue && !cell.props.text_direction.is_turned() {
                for block in &cell.blocks {
                    let size = match &**block {
                        Block::Text(p) => {
                            if remaining == 0 {
                                break 'sample;
                            }
                            remaining -= 1;
                            let options = crate::para::ParaEnv {
                                doc,
                                width: MEASURE_WIDE,
                                fields: &fields,
                                table: text,
                                label: None,
                                show_hidden: false,
                                field_codes: false,
                                hide_deleted: Default::default(),
                                proofing: None,
                                typing_word: None,
                                numeral: Default::default(),
                                exclusions: &[],
                                space_before: 0.,
                                eq_number: 0,
                                read_line_spacing: None,
                                grid: Default::default(),
                                fit_objects: false,
                                fitted: &[],
                                joined: false,
                            };
                            intrinsic_text(&crate::para::layout_para(p, &options), true)
                        }
                        Block::Grid(table) => {
                            let width = table.grid.iter().copied().map(|w| clean(w, MAX_MEASURE)).sum();
                            (width, width)
                        }
                    };
                    bounds.0 = bounds.0.max(size.0);
                    bounds.1 = bounds.1.max(size.1);
                }
            }
            let [_, left, _, right] = cell.props.resolved_margins(defaults);
            let (low, high) = wrap_preference(&cell.props, line_is_atomic, bounds, left.max(0.) + right.max(0.));
            requirements.demand(first, span, (low.min(MAX_MEASURE), high.min(MAX_MEASURE)));
            first = first.saturating_add(span);
        }
        omitted_columns(row, first, page, &mut requirements);
    }
    requirements.resolve(None, Some(defaults[1].max(0.) + defaults[3].max(0.) + EMPTY_CELL_WIDTH))
}

pub fn autofit_widths(bounds: &[(f32, f32)], available: f32) -> Vec<f32> {
    let slots = || {
        bounds.iter().map(|&(low, high)| {
            let low = clean(low, MAX_MEASURE);
            (low, clean(high, MAX_MEASURE).max(low))
        })
    };
    let (mut min, mut max) = (0., 0.);
    for (low, high) in slots() {
        min += low;
        max += high;
    }
    let available = clean(available, MAX_MEASURE);
    let interpolation = proportion(available, min, max, 0.);
    slots().map(|(low, high)| if interpolation == 1. { high } else { low + interpolation * (high - low) }).collect()
}

fn proportion(available: f32, minimum: f32, desired: f32, epsilon: f32) -> f32 {
    if desired <= available {
        1.
    } else if available <= minimum || desired - minimum <= epsilon {
        0.
    } else {
        (available - minimum) / (desired - minimum)
    }
}

pub(super) fn wrap_preference(cell: &skaf_docs_model::props::CellProps, inherited: bool, need: Bounds, pad: f32) -> Bounds {
    let low = need.0 + pad;
    let high = (need.1 + pad).max(low);
    if cell.no_wrap || inherited && !cell.no_wrap_set {
        if let (None, Some(width)) = (cell.width_pct, cell.width.filter(|w| w.is_finite() && *w > 0.)) {
            return (low.max(width.min(MAX_MEASURE)), high.max(width.min(MAX_MEASURE)));
        }
        return (high, high);
    }
    (low, high)
}

fn omitted_columns(row: &Row, end: usize, line: f32, widths: &mut WidthRequirements) {
    let p = &row.props;
    for (first, span, absolute, pct) in [(0, row.first_grid(), p.w_before, p.w_before_pct), (end, row.grid_after(), p.w_after, p.w_after_pct)] {
        if span == 0 {
            continue;
        }
        let width = pct.map(|part| line * (part / 100.)).or(absolute).map_or(0., |w| clean(w, MAX_MEASURE));
        if width > 0. {
            // Width declarations for omitted slots follow the span constraints,
            // including a declaration for just one slot.
            widths.spans.push(Demand { first, span, width: (width, width) });
        }
    }
}

pub(super) fn column_content(ctx: &mut Ctx, table: &Table, style: Option<&TableStyleProps>, depth: usize, grid: &[f32]) -> Option<Vec<Bounds>> {
    let defaults = default_margins(table, style);
    let mut requirements = WidthRequirements::new(grid.len());
    let mut contains_text = false;
    let page_width = ctx.pct_base.unwrap_or_else(|| {
        let index = ctx.fields.section.saturating_sub(1) as usize;
        ctx.hf.sections.get(index).map_or(&ctx.doc.last_section, |(_, props)| *props).text_width()
    });
    let mut properties = HashMap::new();
    for (ri, row) in table.rows.iter().enumerate() {
        let gap = row_cell_spacing(table, style, row, effective_style_row(table, style, ri));
        let mut first = row.first_grid();
        for cell in &row.cells {
            let span = cell.span();
            if cell.props.vmerge != VMerge::Continue {
                let (text, atomic) = match style {
                    Some(style) => {
                        let key = region_of(table, Some(style), ri, (first, span, grid.len()), cell.props.table_regions);
                        let entry = properties.entry(key).or_insert_with(|| region_properties(style, key));
                        (Some(&entry.0), entry.1)
                    }
                    None => (None, false),
                };
                let need = cell.blocks.iter().fold((0f32, 0f32), |(low, high), block| {
                    let child = child_width(ctx, block, text, depth);
                    (low.max(child.0), high.max(child.1))
                });
                contains_text |= need.1 > 0.;
                let [_, left, _, right] = cell.props.resolved_margins(defaults);
                requirements.demand(first, span, wrap_preference(&cell.props, atomic, need, left + right + gap));
            }
            first = first.saturating_add(span);
        }
        omitted_columns(row, first, page_width, &mut requirements);
    }
    contains_text.then(|| requirements.resolve((!automatic(table)).then_some(grid), None))
}

fn child_width(ctx: &mut Ctx, block: &Block, text: Option<&CellText>, depth: usize) -> Bounds {
    match block {
        Block::Text(p) => {
            let preference = p.props.numbering.or_else(|| ctx.doc.styles.resolve_para(&p.props).numbering);
            let list = preference.filter(|n| n.num() != 0).and_then(|n| ctx.numbering.level(n.num(), n.level())).cloned();
            ctx.para_measured(p, NESTED_WRAP_LIMIT, text, list.map(|level| (String::new(), level)), |layout| intrinsic_text(layout, false))
        }
        Block::Grid(table) if depth < 8 => {
            let preferred = if automatic(table) { 0. } else { table.grid.iter().filter(|w| w.is_finite()).map(|w| w.max(0.)).sum() };
            let minimum = table.props.width.filter(|width| width.is_finite()).unwrap_or(preferred).clamp(0., NESTED_WRAP_LIMIT);
            if table.props.fixed && minimum > 0. {
                return (minimum, minimum);
            }
            let style = table_style(ctx, table);
            let columns = grid_with_columns(table, minimum, grid_cols(table).max(1));
            let sizes = column_content(ctx, table, style.as_ref(), depth + 1, &columns);
            let (low, high) = sum_bounds(sizes.as_deref().unwrap_or_default(), false);
            (low.max(minimum), high.max(minimum))
        }
        Block::Grid(_) => (0., 0.),
    }
}

fn automatic(table: &Table) -> bool {
    table.props.width.is_none()
        && table.props.width_pct.is_none()
        && !table.rows.iter().flat_map(|row| &row.cells).any(|c| c.props.width.is_some() || c.props.width_pct.is_some())
}

pub(super) fn grid_with_columns(table: &Table, available: f32, columns: usize) -> Vec<f32> {
    let mut columns = if table.grid.len() == columns {
        table
            .grid
            .iter()
            .map(|&width| {
                if !width.is_finite() {
                    72.
                } else if width <= 0. {
                    4.
                } else {
                    frame::width_coordinate(width)
                }
            })
            .collect()
    } else {
        vec![available / columns as f32; columns]
    };
    apply_cell_widths(table, &mut columns);
    apply_pct_widths(table, &mut columns, available);
    columns.iter_mut().for_each(|width| *width = frame::width_coordinate(*width).max(0.));
    columns
}

enum BoundarySource {
    GridTotal(f32),
    StatedTableWidth(f32),
}

impl BoundarySource {
    fn total(&self) -> f32 {
        match self {
            Self::GridTotal(total) | Self::StatedTableWidth(total) => *total,
        }
    }
}

pub(super) fn apply_cell_widths(table: &Table, grid: &mut [f32]) {
    let total: f32 = grid.iter().sum();
    if grid.is_empty() {
        return;
    }
    let count = grid.len();
    let shifted_total = table.props.width.filter(|width| {
        !table.props.fixed && table.props.width_pct.is_none() && !table.rows.is_empty() && width.is_finite() && (*width - total).abs() > 0.5
    });
    let mut boundaries = vec![None; count + 1];
    let read = |origin, boundaries: &mut [Option<f32>]| collect_boundaries(table, origin, boundaries);
    let complete = |edges: &[Option<f32>]| edges.windows(2).all(|pair| matches!(pair, [Some(a), Some(b)] if a < b));
    let shifted = shifted_total.is_some_and(|width| read(BoundarySource::StatedTableWidth(width), &mut boundaries) && complete(&boundaries));
    let valid = shifted || total.is_finite() && read(BoundarySource::GridTotal(total), &mut boundaries) && complete(&boundaries);
    if valid {
        for (slot, pair) in grid.iter_mut().zip(boundaries.windows(2)) {
            *slot = pair[1].unwrap_or_default() - pair[0].unwrap_or_default();
        }
    }
}

fn collect_boundaries(table: &Table, origin: BoundarySource, edges: &mut [Option<f32>]) -> bool {
    const EDGE_TOLERANCE: f32 = 0.01;
    let count = edges.len() - 1;
    let absolute_only = matches!(origin, BoundarySource::StatedTableWidth(_));
    let total = origin.total();
    edges.fill(None);
    edges[0] = Some(0.);
    if !absolute_only {
        edges[count] = Some(total);
    }
    for row in &table.rows {
        if absolute_only && (row.first_grid() != 0 || row.grid_after() != 0) {
            return false;
        }
        let divisor = if absolute_only { Some(100.) } else { percent_divisor(row, count) };
        let Some(divisor) = divisor else { return false };
        let mut boundary = 0usize;
        let mut position = 0.;
        for cell in &row.cells {
            let points = match cell.props.width_pct {
                None => cell.props.width,
                Some(_) if absolute_only => None,
                Some(p) => {
                    let size = total * p / divisor;
                    if cell.props.width.is_some_and(|w| !w.is_finite() || (w - size).abs() > EDGE_TOLERANCE) {
                        return false;
                    }
                    Some(size)
                }
            };
            let Some(points) = points.filter(|w| w.is_finite() && *w > 0.) else { return false };
            boundary = boundary.saturating_add(cell.span());
            position += points;
            let Some(current) = edges.get_mut(boundary) else { return false };
            if !position.is_finite() || current.is_some_and(|x| (x - position).abs() > EDGE_TOLERANCE) {
                return false;
            }
            current.get_or_insert(position);
        }
        if boundary != count {
            return false;
        }
    }
    !absolute_only || edges[count].is_some_and(|end| (end - total).abs() <= 0.5)
}

pub(super) fn percent_divisor(row: &Row, count: usize) -> Option<f32> {
    let mut sum = 0f64;
    let mut uncertainty = 0f64;
    let mut width = 0usize;
    for cell in &row.cells {
        let Some(p) = cell.props.width_pct.filter(|&p| p > 0. && p.is_finite()) else { return Some(100.) };
        let q = f64::from(p);
        let next = f64::from(p.next_up());
        uncertainty += if next.is_finite() { next - q } else { q - f64::from(p.next_down()) };
        sum += q;
        width = width.saturating_add(cell.span());
    }
    let lost = 100. - sum;
    let tolerance = uncertainty / 2.;
    if width != count || lost.abs() <= tolerance {
        Some(100.)
    } else if lost > 0. && lost <= 0.02 + tolerance {
        Some(sum as f32)
    } else {
        None
    }
}

pub(super) fn apply_pct_widths(table: &Table, grid: &mut [f32], available: f32) {
    let mut percentages = vec![None::<f32>; grid.len()];
    let mut encompassing = Vec::new();
    for row in &table.rows {
        let mut start = row.first_grid();
        for cell in &row.cells {
            if cell.props.width.is_some() {
                return;
            }
            let end = start.saturating_add(cell.span());
            if let Some(p) = cell.props.width_pct {
                if !p.is_finite() || p <= 0. || end > grid.len() {
                    return;
                }
                if end - start == 1 {
                    let old = percentages[start].unwrap_or(0.);
                    percentages[start] = Some(old.max(p));
                } else {
                    encompassing.push((start..end, p));
                }
            }
            start = end;
        }
    }
    for (range, requested) in encompassing {
        let weights = &grid[range.clone()];
        let numbers = &mut percentages[range];
        let (mut claimed, mut free) = (0., 0.);
        for (number, &weight) in numbers.iter().zip(weights) {
            match number {
                Some(number) => claimed += number,
                None => free += weight,
            }
        }
        let rest = (requested - claimed).max(0.);
        if free > 0. {
            for (number, &weight) in numbers.iter_mut().zip(weights) {
                number.get_or_insert_with(|| rest * weight / free);
            }
        } else if rest > 0. && claimed > 0. {
            let scale = requested / claimed;
            for number in numbers.iter_mut().flatten() {
                *number *= scale;
            }
        }
    }
    let Some(pcts): Option<Vec<_>> = percentages.into_iter().map(|p| p.filter(|&value| value > 0.)).collect() else { return };
    let sum: f32 = pcts.iter().sum();
    let keep_total = table.props.fixed || table.props.width_pct.is_some_and(|p| p > 0.) || table.props.width.is_some_and(|w| w > 0.);
    let total = if keep_total { grid.iter().sum() } else { available };
    if sum <= 0. || !sum.is_finite() || total <= 0. || !total.is_finite() {
        return;
    }
    if sum > 100. {
        let floor = if table.props.fixed { (total / pcts.len() as f32).min(2.) } else { 0. };
        spend_percentages(&pcts, total, floor, grid);
    } else {
        let widths = || pcts.iter().map(|&p| total * (p / sum));
        let roundoff = 0.05 + total * 0.0002;
        if grid.iter().zip(widths()).any(|(original, width)| (original - width).abs() > roundoff) {
            for (dst, width) in grid.iter_mut().zip(widths()) {
                *dst = width;
            }
        }
    }
}

fn spend_percentages(percentages: &[f32], total: f32, floor: f32, widths: &mut [f32]) {
    let mut reserved = 0;
    loop {
        let available = (total - floor * reserved as f32).max(0.);
        let mut spent = 0.;
        let mut next_reserve = 0;
        for (&p, width) in percentages.iter().zip(&mut *widths) {
            let allocation = (available * p / 100.).min(available - spent);
            if allocation < floor || allocation <= 0. {
                next_reserve += 1;
                *width = floor;
            } else {
                *width = allocation;
                spent += allocation;
            }
        }
        if next_reserve <= reserved {
            return;
        }
        reserved = next_reserve;
    }
}

pub(super) fn autofit(grid: &mut [f32], content: &[Bounds], table: &Table, available: f32) {
    if content.len() != grid.len() || !available.is_finite() {
        return;
    }
    if automatic(table) {
        let (low, high) = sum_bounds(content, true);
        let share = proportion(available, low, high, 0.01);
        for (width, &(min, max)) in grid.iter_mut().zip(content) {
            *width = (min + share * (max - min).max(0.)).max(4.);
        }
        return;
    }
    let delta = || grid.iter().zip(content).map(|(w, &(min, _))| w - min);
    let mut deficit: f32 = delta().map(|x| (-x).max(0.)).sum();
    if deficit < 0.01 {
        return;
    }
    let mut excess: Vec<_> = delta().filter(|x| *x > 0.).collect();
    excess.sort_unstable_by(f32::total_cmp);
    let mut remaining = excess.len();
    let mut deduction = 0.;
    for room in excess {
        deduction = deficit / remaining as f32;
        if deduction <= room {
            break;
        }
        deficit -= room;
        remaining -= 1;
    }
    for (width, &(minimum, _)) in grid.iter_mut().zip(content) {
        *width = if *width < minimum { minimum } else { *width - (*width - minimum).min(deduction) };
    }
}
