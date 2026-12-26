//! Grid operations on document tables. Cell indices and grid coordinates differ
//! whenever a cell spans several columns or the row begins with omitted cells.
use crate::{
    Blocks, Paragraph,
    control::ControlWrap,
    para_block,
    props::{CellProps, RowProps, TableProps, VMerge},
};
use std::ops::Range;

pub const MAX_TABLE_DEPTH: usize = 18;
pub const MAX_COLS: usize = 63;
pub const MAX_ROWS: usize = 32767;

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Cell {
    pub props: CellProps,
    pub blocks: Blocks,
    pub boundary: TableBoundary,
}

/// Own the content-control markers only when a node has a tracked boundary.
/// The common unmarked cell, row or table stores one null pointer.
#[derive(Clone, Default, Debug)]
pub struct TableBoundary(Option<Box<ControlWrap>>);

impl TableBoundary {
    pub fn markers(&self) -> &ControlWrap {
        static EMPTY: std::sync::LazyLock<ControlWrap> = std::sync::LazyLock::new(ControlWrap::default);
        self.0.as_deref().unwrap_or(&EMPTY)
    }

    pub fn edit(&mut self) -> &mut ControlWrap {
        self.0.get_or_insert_with(Box::default)
    }

    pub fn existing_markers_mut(&mut self) -> Option<&mut ControlWrap> {
        self.0.as_deref_mut()
    }

    /// Mutate the existing markers without creating storage for an unmarked node.
    pub fn open_markers_mut(&mut self) -> &mut [crate::control::ContentControl] {
        self.0.as_deref_mut().map_or(&mut [], |markers| markers.open.as_mut_slice())
    }

    fn move_closures_to(&mut self, target: &mut Self) {
        let Some(markers) = self.0.as_deref_mut() else { return };
        let closings = std::mem::take(&mut markers.end_markers);
        if closings.raw() != 0 {
            target.edit().end_markers = closings;
        }
        if markers.is_empty() {
            self.0 = None;
        }
    }

    fn add_closures(&mut self, count: u32) {
        if count != 0 {
            self.edit().end_markers.accumulate(count);
        }
    }

    fn reopen(&mut self, controls: Vec<crate::control::ContentControl>) {
        if !controls.is_empty() {
            self.edit().open.splice(..0, controls);
        }
    }

    pub fn into_markers(self) -> ControlWrap {
        self.0.map_or_else(ControlWrap::default, |markers| *markers)
    }
}

impl From<ControlWrap> for TableBoundary {
    fn from(markers: ControlWrap) -> Self {
        Self((!markers.is_empty()).then(|| Box::new(markers)))
    }
}

impl PartialEq for TableBoundary {
    fn eq(&self, other: &Self) -> bool {
        self.markers() == other.markers()
    }
}

mod cell_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Cell")]
    struct Input {
        #[serde(rename = "props", default)]
        props: CellProps,
        #[serde(rename = "blocks")]
        blocks: Blocks,
        #[serde(rename = "controls", default)]
        controls: ControlWrap,
    }

    impl<'de> serde::Deserialize<'de> for Cell {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Cell { props: record.props, blocks: record.blocks, boundary: (record.controls).into() })
        }
    }

    impl serde::Serialize for Cell {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let props_value = &self.props;
            let blocks_value = &self.blocks;
            let controls_value = &self.boundary.markers();
            let mut fields = output.serialize_struct("Cell", 2 + usize::from(!ControlWrap::is_empty(controls_value)))?;
            fields.serialize_field("props", props_value)?;
            fields.serialize_field("blocks", blocks_value)?;
            if !ControlWrap::is_empty(controls_value) {
                fields.serialize_field("controls", controls_value)?;
            } else {
                fields.skip_field("controls")?;
            }
            fields.end()
        }
    }
}
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Row {
    pub props: RowProps,
    pub cells: Vec<Cell>,
    pub boundary: TableBoundary,
}

mod row_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Row")]
    struct Input {
        #[serde(rename = "props", default)]
        props: RowProps,
        #[serde(rename = "cells")]
        cells: Vec<Cell>,
        #[serde(rename = "controls", default)]
        controls: ControlWrap,
    }

    impl<'de> serde::Deserialize<'de> for Row {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Row { props: record.props, cells: record.cells, boundary: (record.controls).into() })
        }
    }

    impl serde::Serialize for Row {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let props_value = &self.props;
            let cells_value = &self.cells;
            let controls_value = &self.boundary.markers();
            let mut fields = output.serialize_struct("Row", 2 + usize::from(!ControlWrap::is_empty(controls_value)))?;
            fields.serialize_field("props", props_value)?;
            fields.serialize_field("cells", cells_value)?;
            if !ControlWrap::is_empty(controls_value) {
                fields.serialize_field("controls", controls_value)?;
            } else {
                fields.skip_field("controls")?;
            }
            fields.end()
        }
    }
}
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Table {
    pub props: TableProps,
    pub grid: Vec<f32>,
    pub rows: Vec<Row>,
    pub boundary: TableBoundary,
}

mod table_wire {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename = "Table")]
    struct Input {
        #[serde(rename = "props", default)]
        props: TableProps,
        #[serde(rename = "grid")]
        grid: Vec<f32>,
        #[serde(rename = "rows")]
        rows: Vec<Row>,
        #[serde(rename = "controls", default)]
        controls: ControlWrap,
    }

    impl<'de> serde::Deserialize<'de> for Table {
        fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
            let record = Input::deserialize(input)?;
            Ok(Table { props: record.props, grid: record.grid, rows: record.rows, boundary: (record.controls).into() })
        }
    }

    impl serde::Serialize for Table {
        fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeStruct;
            let props_value = &self.props;
            let grid_value = &self.grid;
            let rows_value = &self.rows;
            let controls_value = &self.boundary.markers();
            let mut fields = output.serialize_struct("Table", 3 + usize::from(!ControlWrap::is_empty(controls_value)))?;
            fields.serialize_field("props", props_value)?;
            fields.serialize_field("grid", grid_value)?;
            fields.serialize_field("rows", rows_value)?;
            if !ControlWrap::is_empty(controls_value) {
                fields.serialize_field("controls", controls_value)?;
            } else {
                fields.skip_field("controls")?;
            }
            fields.end()
        }
    }
}

impl Cell {
    fn blank(props: CellProps, para: Paragraph) -> Self {
        Self { props, blocks: vec![para_block(para)], ..Self::default() }
    }
    fn sized(width: Option<f32>) -> Self {
        Self::blank(CellProps { span: 1, width, ..Default::default() }, Paragraph::new())
    }
    pub fn empty() -> Self {
        Self::sized(None)
    }
    pub fn with_text(text: &str) -> Self {
        Self::blank(CellProps { span: 1, ..Default::default() }, Paragraph::with_text(text, Default::default()))
    }
    pub fn span(&self) -> usize {
        (self.props.span as usize).clamp(1, MAX_COLS)
    }
    fn absorb(&mut self, blocks: Blocks) {
        self.blocks.extend(blocks.into_iter().filter(|item| !item.as_para().is_some_and(Paragraph::is_empty)));
    }
    fn continue_from(&mut self, has_next: bool) {
        if self.props.vmerge == VMerge::Continue {
            self.props.vmerge = if has_next { VMerge::Restart } else { VMerge::None };
        }
    }
}

impl Row {
    pub fn first_grid(&self) -> usize {
        MAX_COLS.min(self.props.grid_before as usize)
    }
    pub fn grid_after(&self) -> usize {
        MAX_COLS.min(self.props.grid_after as usize)
    }
    fn segments(&self, start: usize) -> impl Iterator<Item = Range<usize>> + '_ {
        self.cells.iter().scan(start, |next, cell| {
            let left = *next;
            *next = left.saturating_add(cell.span());
            Some(left..*next)
        })
    }
    fn position(&self, g: usize) -> Option<(usize, usize)> {
        self.segments(self.first_grid()).enumerate().find(|(_, span)| span.contains(&g)).map(|(i, range)| (i, range.start))
    }
    fn at_start(&self, g: usize) -> Option<usize> {
        let (i, left) = self.position(g)?;
        (left == g).then_some(i)
    }
    fn continuation(&self, g: usize) -> bool {
        self.position(g).is_some_and(|(i, _)| self.cells[i].props.vmerge == VMerge::Continue)
    }
    fn cut(&mut self, left: usize, right: usize) {
        if right <= left || right >= self.cells.len() {
            return;
        }
        let mut merged = self.cells.drain(left..=right);
        let Some(mut kept) = merged.next() else { return };
        for extra in merged {
            kept.props.span = MAX_COLS.min(kept.span() + extra.span()) as u32;
            kept.absorb(extra.blocks);
        }
        if kept.blocks.len() > 1 && kept.blocks.first().and_then(|b| b.as_para()).is_some_and(Paragraph::is_empty) {
            kept.blocks.remove(0);
        }
        self.cells.insert(left, kept);
    }
    fn install(&mut self, index: usize, start: usize, grid: &[f32], spans: &[usize], keep_merge: bool) {
        let Some((&first, others)) = spans.split_first() else { return };
        let cell = &mut self.cells[index];
        let merge = if keep_merge { cell.props.vmerge } else { VMerge::None };
        let mut x = start;
        let mut width = |size: usize| {
            let begin = x;
            x = x.saturating_add(size);
            grid.get(begin..x).map(|s| s.iter().sum())
        };
        cell.props.span = first as u32;
        cell.props.width = width(first);
        let new = others.iter().map(|&size| {
            let mut blank = Cell::sized(width(size));
            blank.props.span = size as u32;
            blank.props.vmerge = merge;
            blank
        });
        self.cells.splice(index + 1..index + 1, new);
    }
}

impl Table {
    pub fn new(rows: usize, cols: usize, width: f32) -> Self {
        let count = cols.clamp(1, MAX_COLS);
        let pitch = (width / count as f32).max(6.);
        let mut result = Self { grid: vec![pitch; count], rows: Vec::with_capacity(rows.clamp(1, MAX_ROWS)), ..Self::default() };
        result.props.style = Some("TableGrid".into());
        result.rows.resize_with(rows.clamp(1, MAX_ROWS), || {
            let mut row = Row::default();
            row.cells.resize_with(count, || Cell::sized(Some(pitch)));
            row
        });
        result
    }

    pub fn cols(&self) -> usize {
        self.rows.iter().fold(self.grid.len(), |max, row| {
            let end = row.segments(row.first_grid()).last().map_or(row.first_grid(), |s| s.end);
            max.max(end.saturating_add(row.grid_after()))
        })
    }
    pub fn total_width(&self) -> f32 {
        let mut total = -0.0;
        for column in &self.grid {
            total += column;
        }
        total
    }
    pub fn grid_col(&self, r: usize, c: usize) -> usize {
        self.rows.get(r).map_or(0, |row| row.segments(row.first_grid()).take(c).last().map_or(row.first_grid(), |s| s.end))
    }
    pub fn cell_at_grid(&self, r: usize, g: usize) -> Option<usize> {
        self.rows.get(r)?.position(g).map(|pair| pair.0)
    }

    fn selected(&self, (begin, end): (usize, usize)) -> &[Row] {
        self.rows.get(begin..self.rows.len().min(end.saturating_add(1))).unwrap_or_default()
    }

    /// Mark boundaries which cut through at least one cell. Following marked
    /// boundaries yields the closure of all overlapping merges in one row scan.
    pub fn slice_bounds(&self, rows: (usize, usize), cols: (usize, usize)) -> (usize, usize, bool) {
        let (mut lo, mut hi) = (cols.0, cols.1.saturating_add(1));
        let mut crossed = vec![false; MAX_COLS + 1];
        let mut any = false;
        for row in self.selected(rows) {
            for range in row.segments(0) {
                any |= range.start < hi && range.end > lo;
                if range.len() > 1 {
                    if crossed.len() < range.end {
                        crossed.resize(range.end, false);
                    }
                    crossed[range.start + 1..range.end].fill(true);
                }
            }
        }
        if any {
            while crossed.get(lo) == Some(&true) {
                lo -= 1;
            }
            while crossed.get(hi) == Some(&true) {
                hi += 1;
            }
        }
        (lo, hi, any)
    }

    pub fn slice(&self, rows: (usize, usize), cols: (usize, usize)) -> Self {
        let bounds = self.slice_bounds(rows, cols);
        self.slice_with_bounds(rows, bounds)
    }

    pub(crate) fn copy_nonempty(&self, rows: (usize, usize), cols: (usize, usize)) -> Option<Self> {
        let bounds = self.slice_bounds(rows, cols);
        if !bounds.2 {
            return None;
        }
        let selected = self.slice_with_bounds(rows, bounds);
        (!selected.rows.is_empty()).then_some(selected)
    }

    fn slice_with_bounds(&self, rows: (usize, usize), (lo, hi, found): (usize, usize, bool)) -> Self {
        let mut result =
            Self { props: self.props.clone(), grid: self.grid.get(lo..hi.min(self.grid.len())).unwrap_or_default().to_vec(), ..Self::default() };
        if lo != 0 || hi < self.grid.len() {
            let props = &mut result.props;
            if props.width.is_some() || props.width_pct.is_some() {
                props.width = Some(result.grid.iter().sum());
            }
            props.width_pct = None;
        }
        if found {
            for row in self.selected(rows) {
                let mut cells: Vec<_> =
                    row.segments(0).zip(&row.cells).filter(|(span, _)| span.start < hi && span.end > lo).map(|(_, cell)| cell.clone()).collect();
                if cells.is_empty() {
                    continue;
                }
                if result.rows.is_empty() {
                    for cell in &mut cells {
                        cell.continue_from(true);
                    }
                }
                result.rows.push(Row { props: row.props.clone(), cells, ..Row::default() });
            }
        }
        result
    }

    pub fn insert_row(&mut self, at: usize, like: usize) {
        if self.rows.len() >= MAX_ROWS {
            return;
        }
        let Some(source) = self.rows.get(like).or_else(|| self.rows.last()) else { return };
        let mut copy = Row { props: source.props.clone(), ..Row::default() };
        copy.props.header = false;
        copy.cells = source
            .cells
            .iter()
            .map(|cell| {
                let mut props = cell.props.clone();
                props.merge_change = None;
                if props.vmerge == VMerge::Restart {
                    props.vmerge = VMerge::None;
                }
                let mut para = Paragraph::new();
                if let Some(first) = cell.blocks.iter().find_map(|b| b.as_para()) {
                    para.mark = first.props_at(0).formatting().without_symbol();
                }
                Cell::blank(props, para)
            })
            .collect();
        self.rows.insert(at.min(self.rows.len()), copy);
    }

    pub fn delete_row(&mut self, r: usize) {
        if r >= self.rows.len() {
            return;
        }
        let removed = self.rows.remove(r);
        let Some((next, rest)) = self.rows[r..].split_first_mut() else { return };
        for (range, cell) in removed.segments(removed.first_grid()).zip(&removed.cells) {
            if cell.props.vmerge == VMerge::Restart
                && let Some((id, _)) = next.position(range.start)
            {
                next.cells[id].continue_from(rest.first().is_some_and(|row| row.continuation(range.start)));
            }
        }
    }

    pub fn split_off(&mut self, at: usize) -> Self {
        let mut result =
            Self { grid: self.grid.clone(), props: self.props.clone(), rows: self.rows.split_off(at.min(self.rows.len())), ..Self::default() };
        self.boundary.move_closures_to(&mut result.boundary);
        let mut outstanding = Vec::new();
        for row in &self.rows {
            outstanding.extend(row.boundary.markers().open.iter());
            outstanding.truncate(outstanding.len().saturating_sub(row.boundary.markers().end_markers.raw() as usize));
        }
        let mut reopen: Vec<_> = outstanding.into_iter().cloned().collect();
        if let Some(last) = self.rows.last_mut() {
            last.boundary.add_closures(u32::try_from(reopen.len()).unwrap_or(u32::MAX));
            for c in &mut last.cells {
                if c.props.vmerge == VMerge::Restart {
                    c.props.vmerge = VMerge::None;
                }
            }
        }
        if let Some((row, below)) = result.rows.split_first_mut() {
            for control in &mut reopen {
                control.id = None;
            }
            row.boundary.reopen(reopen);
            let mut column = row.first_grid();
            for c in &mut row.cells {
                c.continue_from(below.first().is_some_and(|next| next.continuation(column)));
                column += c.span();
            }
        }
        result
    }

    pub fn insert_col(&mut self, column: usize) {
        if self.grid.len() >= MAX_COLS {
            return;
        }
        let at = column.min(self.grid.len());
        let width = self.grid.get(at).or_else(|| self.grid.last()).copied().unwrap_or(72.);
        self.grid.insert(at, width);
        for row in &mut self.rows {
            let hit = row.segments(0).enumerate().find(|(_, span)| span.contains(&at));
            match hit {
                Some((index, range)) if range.start != at => row.cells[index].props.span = (range.len() + 1).min(MAX_COLS) as u32,
                other => row.cells.insert(other.map_or(row.cells.len(), |pair| pair.0), Cell::sized(Some(width))),
            }
        }
    }

    pub fn delete_col(&mut self, column: usize) {
        if self.grid.len() < 2 || column >= self.grid.len() {
            return;
        }
        let removed_width = self.grid.remove(column);
        self.rows.retain_mut(|row| {
            let first = row.first_grid();
            if column < first {
                narrow_row_gap(&mut row.props.grid_before, &mut row.props.w_before, &mut row.props.w_before_pct, removed_width);
            } else if let Some((index, _)) = row.position(column) {
                let cell_span = row.cells[index].span();
                if cell_span == 1 {
                    row.cells.remove(index);
                } else {
                    row.cells[index].props.span = (cell_span - 1) as u32;
                }
            } else {
                let end = row.segments(first).last().map_or(first, |span| span.end);
                if column < end.saturating_add(row.grid_after()) {
                    narrow_row_gap(&mut row.props.grid_after, &mut row.props.w_after, &mut row.props.w_after_pct, removed_width);
                }
            }
            !row.cells.is_empty()
        });
    }

    pub fn merge_right(&mut self, row: usize, start: usize, end: usize) {
        if let Some(row) = self.rows.get_mut(row) {
            row.cut(start, end);
        }
    }

    pub fn merge(&mut self, r0: usize, r1: usize, g0: usize, g1: usize) {
        let end = r1.saturating_add(1).min(self.rows.len());
        let Some(range) = self.rows.get_mut(r0..end) else { return };
        let Some((first, remaining)) = range.split_first_mut() else { return };
        let join = |row: &mut Row, kind: VMerge| {
            if let (Some((start, _)), Some((end, _))) = (row.position(g0), row.position(g1)) {
                row.cut(start, end);
                row.cells[start].props.vmerge = kind;
            }
        };
        join(first, if r0 == r1 { VMerge::None } else { VMerge::Restart });
        let mut top = first.position(g0).map(|(i, _)| &mut first.cells[i]);
        for row in remaining {
            join(row, VMerge::Continue);
            if let (Some(dest), Some((index, _))) = (top.as_deref_mut(), row.position(g0)) {
                let source = &mut row.cells[index];
                dest.absorb(std::mem::replace(&mut source.blocks, vec![para_block(Paragraph::new())]));
            }
        }
    }
    /// Return the index of a grid line at the requested distance. Inserting a
    /// new line widens each covering cell so other rows keep the same geometry.
    fn boundary(&mut self, first: usize, end: &mut usize, x: f32) -> Option<usize> {
        const TOLERANCE: f32 = 0.01;
        let mut pos = 0.;
        for column in first..*end {
            if column != first && (x - pos).abs() <= TOLERANCE {
                return Some(column);
            }
            let next = pos + self.grid[column];
            if x < next - TOLERANCE {
                if x <= pos + TOLERANCE || self.grid.len() >= MAX_COLS {
                    return None;
                }
                let left = x - pos;
                let right = self.grid[column] - left;
                self.grid[column] = left;
                self.grid.insert(column + 1, right);
                *end += 1;
                for row in &mut self.rows {
                    if let Some((i, _)) = row.position(column) {
                        let props = &mut row.cells[i].props;
                        props.span = props.span.max(1).saturating_add(1);
                    }
                }
                return Some(column + 1);
            }
            pos = next;
        }
        None
    }

    pub fn split_cell(&mut self, r: usize, c: usize, n: usize) -> Vec<usize> {
        let Some(target) = self.rows.get(r).and_then(|row| row.cells.get(c)) else { return vec![] };
        let span = target.span();
        let count = n.min(MAX_COLS);
        if count < 2 {
            return vec![span];
        }
        let start = self.grid_col(r, c);
        let mut end = start + span;
        if end > self.grid.len() {
            self.grid.resize(end.min(MAX_COLS).max(self.grid.len()), 72.);
        }
        let Some(widths) = self.grid.get_mut(start..end) else { return vec![span] };
        for w in widths.iter_mut() {
            if !w.is_finite() || *w <= 0. {
                *w = 72.;
            }
        }
        let full: f32 = widths.iter().sum();
        let mut last = start;
        let mut spans = Vec::with_capacity(count);
        for i in 1..count {
            let x = full * i as f32 / count as f32;
            if let Some(index) = self.boundary(start, &mut end, x)
                && index > last
            {
                spans.push(index - last);
                last = index;
            }
        }
        spans.push(end - last);
        self.rows[r].install(c, start, &self.grid, &spans, false);
        spans
    }

    pub fn vertical_extent(&self, r: usize, c: usize) -> Option<(usize, usize)> {
        let selected = self.rows.get(r)?.cells.get(c)?;
        let column = self.grid_col(r, c);
        let state = |row: &Row| row.at_start(column).map(|i| row.cells[i].props.vmerge);
        let mut from = r;
        if selected.props.vmerge == VMerge::Continue {
            for row in self.rows[..r].iter().rev() {
                match state(row) {
                    Some(VMerge::Continue) => from -= 1,
                    Some(VMerge::Restart) => {
                        from -= 1;
                        break;
                    }
                    _ => break,
                }
            }
        }
        let more = if state(&self.rows[from]) == Some(VMerge::None) {
            0
        } else {
            self.rows[from + 1..].iter().take_while(|row| state(row) == Some(VMerge::Continue)).count()
        };
        Some((from, more + 1))
    }

    fn expand_row(&mut self, top: usize, focus: usize, count: usize) {
        let row = &mut self.rows[top];
        let mut extra = Row { props: row.props.clone(), ..Default::default() };
        extra.props.header = false;
        for (i, cell) in row.cells.iter_mut().enumerate() {
            let mut props = cell.props.clone();
            props.merge_change = None;
            if i == focus {
                cell.props.vmerge = VMerge::None;
                props.vmerge = VMerge::None;
            } else {
                if cell.props.vmerge == VMerge::None {
                    cell.props.vmerge = VMerge::Restart;
                }
                props.vmerge = VMerge::Continue;
            }
            extra.cells.push(Cell::blank(props, Paragraph::new()));
        }
        self.rows.splice(top + 1..top + 1, std::iter::repeat_n(extra, count - 1));
    }

    pub fn split_cell_grid(&mut self, r: usize, c: usize, cols: usize, rows: usize) -> bool {
        let Some((top, height)) = self.vertical_extent(r, c) else { return false };
        let column = self.grid_col(r, c);
        let Some(index) = self.cell_at_grid(top, column) else { return false };
        let groups = rows.clamp(1, MAX_ROWS);
        if height == 1 {
            if self.rows.len().saturating_add(groups - 1) > MAX_ROWS {
                return false;
            }
            if groups > 1 {
                self.expand_row(top, index, groups);
            }
        } else {
            if !height.is_multiple_of(groups) {
                return false;
            }
            if groups > 1 {
                let size = height / groups;
                for (offset, row) in self.rows[top..top + height].iter_mut().enumerate() {
                    if let Some((at, _)) = row.position(column) {
                        row.cells[at].props.vmerge = match size {
                            1 => VMerge::None,
                            _ if offset % size == 0 => VMerge::Restart,
                            _ => VMerge::Continue,
                        };
                    }
                }
            }
        }
        if cols < 2 {
            return true;
        }
        let spans = self.split_cell(top, index, cols);
        let total: usize = spans.iter().sum();
        let first = &mut self.rows[top].cells[index..][..spans.len()];
        if let Some((original, new)) = first.split_first_mut() {
            for cell in new {
                cell.props.vmerge = original.props.vmerge;
            }
        }
        for row in &mut self.rows[top + 1..top + height.max(groups)] {
            if let Some(i) = row.at_start(column)
                && row.cells[i].span() == total
            {
                row.install(i, column, &self.grid, &spans, true);
            }
        }
        true
    }
}

fn narrow_row_gap(columns: &mut u32, width: &mut Option<f32>, percent: &mut Option<f32>, removed_width: f32) {
    let previous = *columns;
    *columns = previous.saturating_sub(1);
    if *columns == 0 {
        *width = None;
        *percent = None;
    } else {
        *width = width.map(|points| (points - removed_width).max(0.));
        *percent = percent.map(|fraction| fraction * *columns as f32 / previous as f32);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CharProps,
        control::ContentControl,
        props::{CellMergeChange, MergeMark},
    };

    fn combined_grid() -> Table {
        let mut source = Table::new(3, 3, 270.);
        source.merge(1, 2, 2, 2);
        source.merge(0, 0, 0, 1);
        assert_eq!(source.rows[0].cells.iter().map(Cell::span).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(source.rows[1].cells[2].props.vmerge, VMerge::Restart);
        assert_eq!(source.rows[2].cells[2].props.vmerge, VMerge::Continue);
        source
    }

    #[test]
    fn copied_columns_widen_only_for_merges_in_the_selected_rows() {
        let original = combined_grid();
        for (rows, expected, layout) in [((0, 1), 3, vec![vec![2, 1], vec![1, 1, 1]]), ((1, 2), 2, vec![vec![1, 1], vec![1, 1]])] {
            let selection = original.slice(rows, (1, 2));
            assert_eq!(selection.grid, vec![90.; expected]);
            let spans: Vec<Vec<_>> = selection.rows.iter().map(|row| row.cells.iter().map(Cell::span).collect()).collect();
            assert_eq!(spans, layout);
        }
    }

    #[test]
    fn copying_the_middle_of_a_vertical_merge_creates_a_new_head() {
        let original = combined_grid();
        for (rows, states) in [((1, 2), vec![VMerge::Restart, VMerge::Continue]), ((2, 2), vec![VMerge::Restart])] {
            let selected = original.slice(rows, (2, 2));
            let found: Vec<_> = selected.rows.iter().map(|r| r.cells[0].props.vmerge).collect();
            assert_eq!(found, states);
        }
    }

    #[test]
    fn widths_and_content_wrappers_reflect_the_scope_of_a_copy() {
        let mut original = Table::new(4, 3, 402.);
        original.props.width = Some(402.);
        original.props.width_pct = Some(80.);
        let metadata = ControlWrap::new(vec![ContentControl::default()], 1);
        *original.rows[1].boundary.edit() = metadata.clone();
        *original.boundary.edit() = metadata;
        let clipped = original.slice((0, 3), (0, 1));
        assert_eq!(clipped.grid, [134.; 2]);
        assert_eq!((clipped.props.width, clipped.props.width_pct), (Some(268.), None));
        let complete = original.slice((0, 3), (0, 2));
        assert_eq!((complete.props.width, complete.props.width_pct), (Some(402.), Some(80.)));
        let one = original.slice((1, 1), (0, 2));
        assert!(one.boundary.markers().is_empty() && one.rows[0].boundary.markers().is_empty());
        original.props.width = None;
        let relative_part = original.slice((0, 3), (1, 1));
        assert_eq!((relative_part.props.width, relative_part.props.width_pct), (Some(134.), None));
        for (r, c) in [((10, 12), (0, 1)), ((0, 1), (10, 12))] {
            assert!(original.slice(r, c).rows.is_empty());
        }
    }

    #[test]
    fn row_origin_accounts_for_missing_grid_slots() {
        let mut source = Table::new(2, 5, 125.);
        let row = &mut source.rows[1];
        row.cells.drain(..2);
        row.props.grid_before = 2;
        assert_eq!(source.cols(), 5);
        assert_eq!(source.grid_col(1, 0), 2);
        assert_eq!(source.grid_col(1, 2), 4);
        assert_eq!(source.cell_at_grid(1, 0), None);
        assert_eq!(source.cell_at_grid(1, 4), Some(2));
    }

    #[test]
    fn table_dimensions_and_column_widths_are_bounded_at_creation() {
        let table = Table::new(2, 5, 750.);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.grid, [150.; 5]);
        assert_eq!(table.total_width(), 750.);
        assert_eq!(Table::new(usize::MAX, 1, 200.).rows.len(), MAX_ROWS);
        assert_eq!(Table::new(1, usize::MAX, 200.).cols(), MAX_COLS);
    }

    #[test]
    fn inserting_and_deleting_rows_and_columns_keeps_all_grid_cells_addressable() {
        let mut grid = Table::new(2, 2, 100.);
        grid.insert_row(1, 0);
        grid.insert_col(1);
        for row in 0..3 {
            assert_eq!(grid.rows[row].cells.len(), 3);
            assert_eq!(grid.cell_at_grid(row, 1), Some(1));
        }
        grid.delete_col(0);
        grid.delete_row(0);
        assert_eq!((grid.rows.len(), grid.cols()), (2, 2));
        let exact = grid.clone();
        grid.delete_col(64);
        grid.delete_row(64);
        assert_eq!(grid, exact);
    }

    #[test]
    fn added_row_uses_the_source_first_character_or_empty_paragraph_mark() {
        let first = CharProps { size: Some(19.), font: Some("Libertinus Serif".into()), bold: Some(true), ..Default::default() };
        let source = CharProps { link: Some("https://example.org".into()), ins: Some(2), ..first.clone() };
        let mut p = Paragraph::with_text("A", source);
        p.insert_text(1, "B", &CharProps { size: Some(11.), ..Default::default() }).unwrap();
        p.mark.size = Some(9.);
        let fallback = CharProps { size: Some(23.), italic: Some(true), ..Default::default() };
        let mut blank = Paragraph::new();
        blank.mark = fallback.clone();
        let mut original = Table::new(2, 2, 250.);
        original.rows[0].cells[0].blocks = vec![para_block(p)];
        original.rows[0].cells[1].blocks = vec![para_block(blank)];
        original.insert_row(1, 0);
        original.insert_row(0, 0);
        for row in [0, 2] {
            for (cell, expected) in original.rows[row].cells.iter().zip([&first, &fallback]) {
                let empty = cell.blocks[0].as_para().unwrap();
                assert!(empty.is_empty());
                assert_eq!(&empty.mark, expected);
            }
        }
    }

    #[test]
    fn changing_columns_cannot_overflow_a_raw_span() {
        for (oversized, operation, expected) in [(0, 0, MAX_COLS), (0, 1, MAX_COLS), (1, 1, MAX_COLS), (0, 2, MAX_COLS - 1)] {
            let mut row = Table::new(1, 2, 160.);
            row.rows[0].cells[oversized].props.span = u32::MAX;
            match operation {
                0 => row.insert_col(1),
                1 => row.merge_right(0, 0, 1),
                _ => row.delete_col(0),
            }
            assert_eq!(row.rows[0].cells[0].span(), expected);
            if operation == 1 {
                assert_eq!(row.rows[0].cells.len(), 1);
            }
        }
    }

    #[test]
    fn horizontal_edits_and_vertical_merges_keep_geometry_consistent() {
        let mut grid = Table::new(2, 3, 240.);
        grid.merge_right(0, 0, 1);
        assert_eq!(grid.rows[0].cells.len(), 2);
        assert_eq!(grid.rows[0].cells[0].span(), 2);
        assert_eq!(grid.cell_at_grid(0, 1), Some(0));
        assert_eq!(grid.grid_col(0, 1), 2);
        grid.insert_col(1);
        assert_eq!(grid.rows[0].cells[0].span(), 3);
        grid.split_cell(0, 0, 3);
        assert_eq!(grid.rows[0].cells.len(), 4);
        let mut column = Table::new(3, 2, 100.);
        column.merge(0, 2, 0, 0);
        assert_eq!(column.rows[0].cells[0].props.vmerge, VMerge::Restart);
        assert!(column.rows[1..].iter().all(|row| row.cells[0].props.vmerge == VMerge::Continue));
    }

    #[test]
    fn revisions_remain_attached_to_original_cells_after_insertion_and_split() {
        let mut original = Table::new(2, 2, 120.);
        let revision = CellMergeChange::new(2, None, Some(MergeMark::Continue));
        for cell in original.rows.iter_mut().flat_map(|row| &mut row.cells) {
            cell.props.merge_change = Some(revision);
        }
        original.insert_row(1, 0);
        let count = |t: &Table| t.rows.iter().map(|r| r.cells.iter().filter(|c| c.props.merge_change == Some(revision)).count()).collect::<Vec<_>>();
        assert_eq!(count(&original), [2, 0, 2]);
        assert!(original.split_cell_grid(0, 0, 1, 2));
        assert_eq!(count(&original), [2, 0, 0, 2]);
    }
}
