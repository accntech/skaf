//! Vertical merges are reindexed once per table, including the row after a measured prefix.
use super::*;

pub(super) struct MergeGrid {
    continued: Vec<Vec<(usize, usize)>>,
}

impl MergeGrid {
    pub(super) fn new(table: &Table, laid_out: usize) -> Self {
        let count = laid_out.saturating_add(1).min(table.rows.len());
        let mut continued = Vec::<Vec<(usize, usize)>>::with_capacity(count);
        for (row_index, row) in table.rows[..count].iter().enumerate().rev() {
            let following = continued.last().map(Vec::as_slice).unwrap_or_default();
            let mut first = row.first_grid();
            let mut this = Vec::new();
            let mut i = 0;
            for cell in &row.cells {
                if cell.props.vmerge == VMerge::Continue {
                    while following.get(i).is_some_and(|next| next.0 < first) {
                        i += 1;
                    }
                    let last = following.get(i).filter(|next| next.0 == first).map_or(row_index, |next| next.1);
                    this.push((first, last));
                }
                first = first.saturating_add(cell.span());
            }
            continued.push(this);
        }
        continued.reverse();
        Self { continued }
    }

    pub(super) fn last(&self, row: usize, column: usize) -> usize {
        self.continued
            .get(row + 1)
            .and_then(|indices| indices.binary_search_by_key(&column, |entry| entry.0).ok().map(|i| indices[i].1))
            .unwrap_or(row)
    }

    pub(super) fn contains(&self, row: usize, column: usize) -> bool {
        self.continued.get(row).is_some_and(|list| list.binary_search_by_key(&column, |entry| entry.0).is_ok())
    }

    pub(super) fn expand_rows(&self, rows: &[MeasuredRow], heights: &mut [f32]) {
        if !rows.iter().any(|row| row.cells.iter().any(|cell| cell.merge == VMerge::Restart)) {
            return;
        }
        let mut tree = HeightTotals::from_heights(heights);
        for (row_index, row) in rows.iter().enumerate() {
            for cell in row.cells.iter().filter(|c| c.merge == VMerge::Restart) {
                let last = self.last(row_index, cell.track.columns.start);
                let Some(slot) = heights.get_mut(last) else { continue };
                let have = if row_index == last { *slot } else { tree.span(row_index, last) };
                if cell.content.height > have {
                    let old = *slot;
                    *slot += cell.content.height - have;
                    tree.add(last, f64::from(*slot) - f64::from(old));
                }
            }
        }
    }
}

/// Cumulative row heights with logarithmic queries and updates. Merge expansions may overlap
/// and must use any prior increase in their span.
struct HeightTotals(Vec<f64>);

impl HeightTotals {
    fn from_heights(heights: &[f32]) -> Self {
        let mut data = Vec::with_capacity(heights.len() + 1);
        data.push(0.);
        data.extend(heights.iter().map(|&h| f64::from(h)));
        for index in 1..data.len() {
            let parent = index + (index.isolate_lowest_one());
            if parent < data.len() {
                data[parent] += data[index];
            }
        }
        Self(data)
    }

    fn add(&mut self, at: usize, delta: f64) {
        let mut index = at + 1;
        while let Some(value) = self.0.get_mut(index) {
            *value += delta;
            index += index.isolate_lowest_one();
        }
    }

    fn prefix(&self, len: usize) -> f64 {
        let mut sum = 0.;
        let mut index = len;
        while index > 0 {
            sum += self.0[index];
            index &= index - 1;
        }
        sum
    }

    fn span(&self, begin: usize, end: usize) -> f32 {
        (self.prefix(end + 1) - self.prefix(begin)) as f32
    }
}

/// Maximum number of following rows consumed by any merge anchored at this row.
pub(crate) fn merge_rows_after(table: &Table, start: usize) -> usize {
    let Some(anchor) = table.rows.get(start) else { return 0 };
    let mut active = Vec::new();
    let mut grid = anchor.first_grid();
    for cell in &anchor.cells {
        if cell.props.vmerge == VMerge::Restart {
            active.push(grid);
        }
        grid = grid.saturating_add(cell.span());
    }
    let mut distance = 0;
    let mut scratch = Vec::with_capacity(active.len());
    for row in &table.rows[start + 1..] {
        if active.is_empty() {
            break;
        }
        let mut grid = row.first_grid();
        let mut index = 0;
        for cell in &row.cells {
            while active.get(index).is_some_and(|&column| column < grid) {
                index += 1;
            }
            if index == active.len() {
                break;
            }
            if active[index] == grid && cell.props.vmerge == VMerge::Continue {
                scratch.push(grid);
            }
            grid = grid.saturating_add(cell.span());
        }
        if scratch.is_empty() {
            break;
        }
        distance += 1;
        std::mem::swap(&mut active, &mut scratch);
        scratch.clear();
    }
    distance
}

pub(super) fn minimum_height(table: &Table, first: usize, column: usize) -> Option<f32> {
    let anchor = table.rows.get(first)?;
    let width = |row: &Row| row.props.height.filter(|h| h.is_finite() && *h > 0. && row.props.height_rule == HeightRule::AtLeast);
    let source = table.cell_at_grid(first, column).and_then(|cell| anchor.cells.get(cell))?;
    if source.props.vmerge != VMerge::Restart {
        return None;
    }
    let mut total = width(anchor)?;
    let mut merged = false;
    for row in &table.rows[first + 1..] {
        let mut grid = row.first_grid();
        let continues = row
            .cells
            .iter()
            .find_map(|cell| {
                let current = grid;
                grid = grid.saturating_add(cell.span());
                (current >= column).then_some(current == column && cell.props.vmerge == VMerge::Continue)
            })
            .unwrap_or(false);
        if !continues {
            break;
        }
        merged = true;
        total += width(row)?;
    }
    merged.then_some(total)
}

enum Adjustment<'a> {
    Keep,
    Shift(f32),
    Reflow(&'a MergedTurned, f32),
}

impl TableLayout {
    pub(crate) fn has_adjustable_merge(&self, row: usize) -> bool {
        self.merges.binary_search_by_key(&row, |(index, _)| *index).is_ok()
    }

    /// Fit merge content to its visible height without changing the row's boundaries.
    pub(crate) fn align_row_in(&self, ctx: &mut Ctx, table: &Table, path: &[u32], ri: usize, room: f32) -> Option<RowLayout> {
        let where_merge = self.merges.binary_search_by_key(&ri, |(index, _)| *index).ok()?;
        let restarts = &self.merges[where_merge].1;
        let row = self.rows.get(ri)?;
        let room = room.max(0.);
        let mut next = restarts.iter().peekable();
        let actions: Vec<_> = row
            .cells
            .iter()
            .enumerate()
            .map(|(ci, cell)| {
                let restart = next.next_if(|start| start.ci == ci).filter(|start| start.span_h > room + 0.01);
                match (restart, &cell.align) {
                    (Some(start), _) if let Some(turned) = &start.turned => {
                        let line = (room - turned.insets).clamp(4., TURNED_LIMIT);
                        if (line - turned.len).abs() > 0.01 { Adjustment::Reflow(turned, line) } else { Adjustment::Keep }
                    }
                    (Some(_), Some(align)) => {
                        let dy = valign_offset(align.valign, room, align.height);
                        if dy == align.dy { Adjustment::Keep } else { Adjustment::Shift(dy) }
                    }
                    _ => Adjustment::Keep,
                }
            })
            .collect();
        if actions.iter().all(|action| matches!(action, Adjustment::Keep)) {
            return None;
        }
        let mut result = RowLayout {
            height: row.height,
            cant_split: row.cant_split,
            header: row.header,
            items: Vec::with_capacity(row.items.len()),
            bottom: row.bottom,
            edge: row.edge,
            cells: Vec::with_capacity(row.cells.len()),
            merge: row.merge.clone(),
        };
        let mut locator = path.to_vec();
        locator.extend([ri as u32, 0]);
        for (ci, (cell, action)) in row.cells.iter().zip(actions).enumerate() {
            let start = result.items.len();
            let mut placed = cell.clone();
            match action {
                Adjustment::Reflow(turned, line) => {
                    append_clone(&mut result.items, &row.items, cell.items.start..turned.content.start);
                    let content_start = result.items.len();
                    if let Some(cell) = table.rows.get(ri).and_then(|row| row.cells.get(ci)) {
                        if let Some(slot) = locator.last_mut() {
                            *slot = ci as u32;
                        }
                        let text = self.cell_text.get(&turned.region);
                        let numbers = std::mem::replace(&mut ctx.counters, turned.snap.0.clone());
                        let equations = std::mem::replace(&mut ctx.eq_count, turned.snap.1);
                        let mut shaped = layout_box(ctx, BoxInput::cell(StoryRef::Body, &cell.blocks, &locator, line, text, 1));
                        (ctx.counters, ctx.eq_count) = (numbers, equations);
                        let ink = turned_across(cell, &shaped);
                        place_turned(&mut shaped.items, turned.frame, line, ink);
                        result.items.extend(shaped.items);
                    }
                    placed.content = content_start..result.items.len();
                    append_clone(&mut result.items, &row.items, turned.content.end..cell.items.end);
                    placed.align = None;
                    placed.end = None;
                }
                other => {
                    append_clone(&mut result.items, &row.items, cell.items.clone());
                    let at = |i: usize| start + i.saturating_sub(cell.items.start);
                    placed.content = at(cell.content.start)..at(cell.content.end);
                    if let Adjustment::Shift(dy) = other
                        && let Some(align) = &cell.align
                    {
                        let shift = dy - align.dy;
                        if let Some(items) = result.items.get_mut(placed.content.clone()) {
                            for item in items {
                                item.translate(0., shift);
                            }
                        }
                        placed.end = cell.end.map(|at| at + shift);
                        placed.align = (dy > 0.).then_some(CellAlign { valign: align.valign, dy, height: align.height });
                    }
                }
            }
            placed.items = start..result.items.len();
            result.cells.push(placed);
        }
        Some(result)
    }
}

fn append_clone(target: &mut Vec<Placed>, source: &[Placed], range: std::ops::Range<usize>) {
    if let Some(items) = source.get(range) {
        target.extend_from_slice(items);
    }
}
