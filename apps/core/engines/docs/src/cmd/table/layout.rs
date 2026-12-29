//! Table sizing, positioning, and cell formatting commands.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use document::{
    Block, PARA_WALK_DEPTH, Path, Pos, StoryRef, Table,
    para::{Anchor, FloatAlign},
    props::{Align, Border, BorderStyle, Borders, HeightRule, Rgb, TableFloat, TextDirection, VAlign, VMerge},
};
use serde_json::{Value, json};

use super::cells::{cell, selected_cells, with_cells, with_table};
use crate::{CellRange, CmdError, CmdResult, Selection, Session, cmd::sel_result, p};

fn no_table() -> CmdError {
    CmdError::Disabled("Place the cursor in a table.".into())
}

pub(super) fn autofit(session: &mut Session, request: &Value) -> CmdResult {
    let (address, _, _) = cell(session)?;
    let story = session.sel.drag.end.story;
    let available = crate::cmd::page::sect(session).text_width();
    match p::str(request, "mode") {
        Some("contents") => {
            let table = session.doc.table(story, &address).ok_or_else(no_table)?;
            let indent = table.props.indent.filter(|value| value.is_finite()).unwrap_or(0.).max(0.);
            let columns = layout::measure_table_columns(&session.doc, table);
            let widths = layout::autofit_widths(&columns, (available - indent).max(72.));
            with_table(session, |table| {
                (table.props.fixed, table.props.width, table.props.width_pct) = (false, None, None);
                table.grid = widths.into_iter().map(|width| width.max(6.)).collect();
                for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                    (cell.props.width, cell.props.width_pct) = (None, None);
                }
            })
        }
        mode => {
            let fixed = mode == Some("fixed");
            let table = session.doc.table(story, &address).ok_or_else(no_table)?;
            if fixed
                && table.props.fixed
                && table.props.width_pct.is_none()
                && table.rows.iter().flat_map(|row| &row.cells).all(|cell| cell.props.width_pct.is_none())
            {
                return sel_result(session);
            }
            let widths = crate::cmd::table_resize::rendered_widths(session, story, &address);
            with_table(session, |table| {
                if let Some(widths) = widths {
                    table.grid = widths;
                } else if let Some(width) = table.props.width_pct.map(|pct| available * pct / 100.).or(table.props.width) {
                    scale_grid(table, width);
                }
                if !fixed {
                    scale_grid(table, available);
                }
                (table.props.fixed, table.props.width, table.props.width_pct) = (fixed, None, (!fixed).then_some(100.));
                for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                    cell.props.width_pct = None;
                }
                sync_cell_widths(table);
            })
        }
    }
}

fn scale_grid(table: &mut Table, width: f32) {
    let total = table.total_width();
    if total.is_finite() && total > 0. && width.is_finite() && width > 0. {
        let factor = width / total;
        table.grid.iter_mut().for_each(|column| *column *= factor);
    }
}

pub(crate) fn sync_cell_widths(table: &mut Table) {
    let grid = &table.grid;
    for row in &mut table.rows {
        let mut widths = grid.get(row.first_grid()..).unwrap_or_default();
        for cell in &mut row.cells {
            if widths.is_empty() {
                break;
            }
            let (used, rest) = widths.split_at(cell.span().min(widths.len()));
            widths = rest;
            let width = used.iter().sum::<f32>();
            if width > 0. {
                cell.props.width = Some(width)
            }
        }
    }
}

pub(super) fn set_column_widths(table: &mut Table, selection: &[(usize, usize)], points: f32) {
    // Repeated writes to a shared column are idempotent. No sorted set is needed.
    let mut edited = false;
    for &(row, cell) in selection {
        let index = table.grid_col(row, cell);
        if let Some(old) = table.grid.get_mut(index) {
            *old = points;
            edited = true;
        }
    }
    if !edited {
        return;
    }
    table.props.width = None;
    table.props.width_pct = None;
    sync_cell_widths(table);
}

fn requested_value<T: Copy>(request: &Value, name: &str, values: &[(&str, T)], description: &str) -> Result<Option<T>, CmdError> {
    p::str(request, name)
        .map(|raw| {
            values.iter().find(|entry| entry.0 == raw).map(|entry| entry.1).ok_or_else(|| CmdError::Params(format!("unknown {description} `{raw}`")))
        })
        .transpose()
}

fn clearable_size(request: &Value, key: &str, min: f32, max: f32) -> Option<Option<f32>> {
    request.get(key).and_then(|raw| {
        if raw.is_null() {
            Some(None)
        } else {
            let points = raw.as_f64()? as f32;
            points.is_finite().then_some(Some(points.clamp(min, max)))
        }
    })
}

fn wrapping(request: &Value) -> Result<Option<bool>, CmdError> {
    let parse = |value: &Value| match value {
        Value::Null => Ok(false),
        Value::String(text) if text == "none" => Ok(false),
        Value::String(text) if text == "around" => Ok(true),
        Value::String(other) => Err(CmdError::Params(format!("unknown table text wrapping `{other}`"))),
        _ => Err(CmdError::Params("Set table text wrapping to the string none or around.".into())),
    };
    let primary = request.get("wrapping").map(parse).transpose()?;
    let alias = request.get("wrap").map(parse).transpose()?;
    if matches!((primary, alias), (Some(a), Some(b)) if a != b) {
        return Err(CmdError::Params("Use matching values for `wrapping` and `wrap`.".into()));
    }
    Ok(primary.or(alias))
}

fn settings_json(table: &Table, row: usize, column: usize) -> Value {
    let mut values = serde_json::to_value(&table.props).unwrap_or_default();
    if let Some(map) = values.as_object_mut() {
        let selected = table.rows.get(row);
        let cell = selected.and_then(|row| row.cells.get(column));
        let grid_width = table.grid.get(table.grid_col(row, column));
        map.extend([
            ("row".into(), json!(selected.map(|row| &row.props))),
            ("cell".into(), json!(cell.map(|cell| &cell.props))),
            ("columnWidth".into(), json!(grid_width)),
            ("wrapping".into(), json!(if table.props.float.is_some() { "around" } else { "none" })),
        ]);
    }
    values
}

pub(super) fn properties(session: &mut Session, request: &Value) -> CmdResult {
    let (address, current_row, current_cell) = cell(session)?;
    let table_settings = ["align", "width", "widthPct", "indent", "wrapping", "wrap", "rtl"];
    let row_settings = ["allowBreak", "headerRow", "rowHeight", "rowHeightRule"];
    let cell_settings = ["columnWidth", "valign", "cellWidth"];
    if table_settings.into_iter().chain(row_settings).chain(cell_settings).all(|name| request.get(name).is_none()) {
        let unavailable = Table::default();
        let table = session.doc.table(session.sel.drag.end.story, &address).unwrap_or(&unavailable);
        return Ok(settings_json(table, current_row, current_cell));
    }

    let align = requested_value(request, "align", &[("left", Align::Left), ("center", Align::Center), ("right", Align::Right)], "table alignment")?;
    let height_rule = requested_value(request, "rowHeightRule", &[("atLeast", HeightRule::AtLeast), ("exact", HeightRule::Exact)], "height rule")?;
    let vertical =
        requested_value(request, "valign", &[("top", VAlign::Top), ("center", VAlign::Center), ("bottom", VAlign::Bottom)], "vertical alignment")?;
    let floating = wrapping(request)?;
    if floating == Some(true) && (session.sel.drag.end.story != StoryRef::Body || address.0.len() != 1) {
        return Err(CmdError::Disabled("Text wrapping applies to a top-level table in the main text.".into()));
    }
    let mut cells = selected_cells(session);
    if cells.is_empty() {
        cells.push((current_row, current_cell));
    }
    let rows: BTreeSet<_> = cells.iter().map(|&(row, _)| row).collect();
    let width = clearable_size(request, "width", 6., 1584.);
    let percent = p::f32(request, "widthPct").map(|value| value.clamp(1., 100.));
    let indent = p::f32(request, "indent").map(|value| value.clamp(-1584., 1584.));
    let height = clearable_size(request, "rowHeight", 1., 1584.);
    let allow_break = p::bool(request, "allowBreak");
    let header = p::bool(request, "headerRow");
    let col_width = p::f32(request, "columnWidth").map(|value| value.clamp(6., 1584.));
    let cell_width = clearable_size(request, "cellWidth", 6., 1584.);
    let rtl = p::bool(request, "rtl");
    with_table(session, |table| {
        let props = &mut table.props;
        props.align = align.or(props.align);
        props.bidi_visual = rtl.unwrap_or(props.bidi_visual);
        props.indent = indent.or(props.indent);
        if let Some(around) = floating {
            if around {
                props.float.get_or_insert_with(|| {
                    let align = anchor_align(props.align, props.bidi_visual);
                    TableFloat {
                        h_rel: Anchor::Column,
                        v_rel: Anchor::Paragraph,
                        h_align: align,
                        x: if align.is_none() { props.indent.unwrap_or(0.) } else { 0. },
                        dist: [9., 0., 9., 0.],
                        overlap: true,
                        ..Default::default()
                    }
                });
            } else {
                props.float = None;
            }
        }
        if let Some(float) = props.float.as_mut() {
            if align.is_some() || rtl.is_some() {
                float.h_align = anchor_align(props.align, props.bidi_visual);
                if float.h_align.is_none() {
                    float.x = props.indent.unwrap_or(0.);
                }
            } else if float.h_align.is_none()
                && let Some(points) = indent
            {
                float.x = points;
            }
        }
        if let Some(points) = col_width {
            set_column_widths(table, &cells, points);
        }
        if let Some(width) = width {
            (table.props.width, table.props.width_pct) = (width, None);
        }
        table.props.width_pct = percent.or(table.props.width_pct);
        for &index in &rows {
            let Some(row) = table.rows.get_mut(index) else { continue };
            let props = &mut row.props;
            if let Some(points) = height {
                (props.height, props.height_rule) =
                    (points, if points.is_some() { height_rule.unwrap_or(HeightRule::AtLeast) } else { HeightRule::Auto });
            } else if props.height.is_some()
                && let Some(rule) = height_rule
            {
                props.height_rule = rule;
            }
            if let Some(allow) = allow_break {
                props.cant_split = !allow;
                props.allow_split_override = allow;
            }
            if let Some(active) = header {
                props.header = active;
            }
        }
        for &(r, c) in &cells {
            let Some(target) = table.rows.get_mut(r).and_then(|row| row.cells.get_mut(c)) else { continue };
            if let Some(width) = cell_width {
                target.props.width = width;
            }
            target.props.valign = vertical.or(target.props.valign);
        }
    })
}

fn anchor_align(align: Option<Align>, rtl: bool) -> Option<FloatAlign> {
    if align == Some(Align::Center) {
        Some(FloatAlign::Center)
    } else if (align == Some(Align::Right)) != rtl {
        Some(FloatAlign::End)
    } else {
        None
    }
}

pub(crate) fn text_direction(session: &mut Session, request: &Value) -> CmdResult {
    let (address, row, col) = cell(session)?;
    let requested = p::str(request, "value").map(parse_direction).transpose()?;
    let next = if let Some(value) = requested {
        value
    } else {
        let grid = session.doc.table(session.sel.drag.end.story, &address).ok_or_else(no_table)?;
        let current = grid.rows.get(row).and_then(|line| line.cells.get(col));
        current.map(|cell| cell.props.text_direction).unwrap_or_default().next()
    };
    with_cells(session, |cell| cell.props.text_direction = next)
}

fn parse_direction(name: &str) -> Result<TextDirection, CmdError> {
    use TextDirection::*;
    match name {
        "horizontal" | "lrTb" => Ok(Horizontal),
        "down" | "tbRl" => Ok(Down),
        "downLeftToRight" | "tbLrV" | "lrV" => Ok(DownLeftToRight),
        "up" | "btLr" => Ok(Up),
        other => Err(CmdError::Params(format!("The text direction `{other}` is not supported."))),
    }
}

pub(crate) fn touch_cells(session: &mut Session, address: &Path) -> Result<(), CmdError> {
    let story = session.sel.drag.end.story;
    if session.doc.table(story, address).is_none() {
        return Ok(());
    }
    let root = session.doc.table_mut(story, address)?;
    let first_depth = address.0.len().div_ceil(3);
    touch_table(root, first_depth);
    Ok(())
}

pub(super) fn touch_table(table: &mut Table, depth: usize) {
    if depth > PARA_WALK_DEPTH {
        return;
    }
    for block in table.rows.iter_mut().flat_map(|row| &mut row.cells).flat_map(|cell| &mut cell.blocks) {
        match Arc::make_mut(block) {
            Block::Text(para) => para.touch(),
            Block::Grid(table) => touch_table(table, depth + 1),
        }
    }
}

pub(super) fn fix_caret(session: &mut Session, address: &Path, row: usize, column: usize) -> CmdResult {
    let story = session.sel.drag.end.story;
    let mut path = address.clone();
    let mut target = Pos::new(story, address.clone(), 0);
    if let Some(table) = session.doc.table(story, address) {
        let r = row.min(table.rows.len().saturating_sub(1));
        let c = column.min(table.rows.get(r).map_or(0, |row| row.cells.len().saturating_sub(1)));
        path.0.extend([r as u32, c as u32, 0]);
        target.path = path;
    } else {
        target = session.doc.clamp(&target);
    }
    session.sel = Selection::caret(target);
    sel_result(session)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Top,
    Left,
    Bottom,
    Right,
}

impl Side {
    const ALL: [Self; 4] = [Self::Top, Self::Left, Self::Bottom, Self::Right];

    fn named(name: &str) -> Option<Self> {
        match name {
            "top" => Some(Self::Top),
            "left" => Some(Self::Left),
            "bottom" => Some(Self::Bottom),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    fn edge(self, borders: &mut Borders) -> &mut Option<Border> {
        match self {
            Self::Top => &mut borders.outer[0],
            Self::Left => &mut borders.outer[3],
            Self::Bottom => &mut borders.outer[2],
            Self::Right => &mut borders.outer[1],
        }
    }

    fn visible(self, mut borders: Borders) -> bool {
        self.edge(&mut borders).is_some_and(|border| border.is_visible())
    }

    fn across_row(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

pub(super) fn borders(session: &mut Session, request: &Value) -> CmdResult {
    let kind = p::str(request, "kind").unwrap_or("all");
    let border = Border {
        style: BorderStyle::Single,
        color: p::str(request, "color").and_then(Rgb::parse),
        metrics: From::from((p::f32(request, "width").unwrap_or(0.5).clamp(0.25, 6.), 0.)),
    };
    let clear = Border::default();
    with_table(session, |table| {
        let edges = table.props.borders.get_or_insert_with(Borders::default);
        match kind {
            "all" => *edges = Borders::all(border),
            "none" => *edges = Borders::all(clear),
            "outside" | "inside" => {
                let (outer, inner) = if kind == "outside" { (border, clear) } else { (clear, border) };
                for side in Side::ALL {
                    *side.edge(edges) = Some(outer);
                }
                (edges.seams[0], edges.seams[1]) = (Some(inner), Some(inner));
            }
            single => {
                if let Some(side) = Side::named(single) {
                    *side.edge(edges) = Some(border);
                }
            }
        }
        for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
            cell.props.borders = None;
        }
    })
}

type Coordinate = (usize, usize);
type Span = (usize, usize);

struct BorderGrid<'a> {
    table: &'a Table,
    rows: HashMap<usize, Vec<Span>>,
    interval: Span,
}

impl BorderGrid<'_> {
    fn row(&mut self, index: usize) -> &[Span] {
        self.rows.entry(index).or_insert_with(|| {
            let Some(row) = self.table.rows.get(index) else { return Vec::new() };
            let mut first = row.first_grid();
            row.cells
                .iter()
                .map(|cell| {
                    let old = first;
                    first = old.saturating_add(cell.span());
                    (old, first - 1)
                })
                .collect()
        })
    }

    fn span(&mut self, (row, index): Coordinate) -> Option<Span> {
        self.row(row).get(index).copied()
    }

    fn adjacent(&mut self, at @ (row, index): Coordinate, side: Side) -> Vec<Coordinate> {
        let len = self.table.rows[row].cells.len();
        let adjacent_row = match side {
            Side::Left => return index.checked_sub(1).map(|c| (row, c)).into_iter().collect(),
            Side::Right => return (index + 1 < len).then_some((row, index + 1)).into_iter().collect(),
            Side::Top => match row.checked_sub(1) {
                Some(index) => index,
                None => return Vec::new(),
            },
            Side::Bottom => row + 1,
        };
        let Some((start, end)) = self.span(at) else { return Vec::new() };
        let (min, max) = self.interval;
        self.row(adjacent_row)
            .iter()
            .enumerate()
            .filter_map(|(index, &(a, z))| (a >= min && z <= max && a <= end && z >= start).then_some((adjacent_row, index)))
            .collect()
    }

    fn include_continuations(&mut self, selected: &mut Vec<Coordinate>) {
        let mut seen: HashSet<_> = selected.iter().copied().collect();
        let mut scan = 0;
        while scan < selected.len() {
            let at @ (row, index) = selected[scan];
            scan += 1;
            let Some((column, _)) = self.span(at) else { continue };
            let continues = self.table.rows[row].cells[index].props.vmerge == VMerge::Continue;
            for (next, must_continue) in [(Some(row + 1), true), (row.checked_sub(1).filter(|_| continues), false)] {
                let Some(next) = next else { continue };
                let Some(index) = self.row(next).iter().position(|&(start, _)| start == column) else { continue };
                if !must_continue || self.table.rows[next].cells[index].props.vmerge == VMerge::Continue {
                    let entry = (next, index);
                    if seen.insert(entry) {
                        selected.push(entry);
                    }
                }
            }
        }
    }

    fn edges(&mut self, selected: &[Coordinate]) -> Vec<(Coordinate, [bool; 4])> {
        let mut covered = HashMap::<usize, Vec<Span>>::new();
        for &at @ (row, _) in selected {
            if let Some(span) = self.span(at) {
                covered.entry(row).or_default().push(span);
            }
        }
        let (left, right) = self.interval;
        selected
            .iter()
            .filter_map(|&at @ (row, cell)| {
                let (start, end) = self.span(at)?;
                let meets = |target: usize| covered.get(&target).is_some_and(|spans| spans.iter().any(|&(a, z)| a <= end && z >= start));
                let edges = [
                    !row.checked_sub(1).is_some_and(meets),
                    start <= left || cell == 0,
                    !meets(row + 1),
                    end >= right || cell + 1 >= self.table.rows[row].cells.len(),
                ];
                Some((at, edges))
            })
            .collect()
    }
}

pub(crate) fn cell_block_borders(session: &mut Session, range: &CellRange, kind: &str, mut line: Border) -> CmdResult {
    let single_side = Side::named(kind);
    if single_side.is_none() && !matches!(kind, "all" | "none" | "inside" | "outside") {
        return sel_result(session);
    }
    line.metrics.space = 0.;
    let clear = Border::default();
    let table = session.doc.table(range.story, &range.table).ok_or_else(|| CmdError::Disabled("Place the selection inside a table.".into()))?;
    let mut selected = range.cells(table);
    let mut grid = BorderGrid { table, rows: HashMap::new(), interval: range.cols };
    grid.include_continuations(&mut selected);
    let edges = grid.edges(&selected);
    let rendered = layout::CellBorders::new(&session.doc, table);
    let toggle_off = single_side
        .is_some_and(|side| edges.iter().filter(|(_, outside)| outside[side as usize]).all(|&(at, _)| line_shows(&mut grid, &rendered, at, side)));

    let mut updates = Vec::new();
    for (at, perimeter) in edges {
        for (side, outside) in Side::ALL.into_iter().zip(perimeter) {
            let chosen = match kind {
                "all" => line,
                "none" => clear,
                "inside" if !outside => line,
                "outside" if outside => line,
                _ if outside && single_side == Some(side) => {
                    if toggle_off {
                        clear
                    } else {
                        line
                    }
                }
                _ => continue,
            };
            updates.push((at, side, chosen));
            if outside {
                updates.extend(grid.adjacent(at, side).into_iter().map(|other| (other, side.opposite(), chosen)));
            }
        }
    }

    let table = session.doc.table_mut(range.story, &range.table)?;
    for ((row, column), side, border) in updates {
        if let Some(cell) = table.rows.get_mut(row).and_then(|row| row.cells.get_mut(column)) {
            *side.edge(cell.props.borders.get_or_insert_with(Borders::default)) = Some(border);
        }
    }
    touch_cells(session, &range.table)?;
    sel_result(session)
}

fn line_shows(grid: &mut BorderGrid<'_>, rendered: &layout::CellBorders<'_>, at: Coordinate, side: Side) -> bool {
    if side.visible(rendered.of(at.0, at.1)) {
        return true;
    }
    let neighbors = grid.adjacent(at, side);
    let across_shows = |(row, column)| side.opposite().visible(rendered.of(row, column));
    if !side.across_row() {
        return !neighbors.is_empty() && neighbors.into_iter().all(across_shows);
    }
    let Some((first, last)) = grid.span(at) else { return false };
    let mut cursor = first.max(grid.interval.0);
    let limit = last.min(grid.interval.1);
    for neighbor in neighbors.into_iter().filter(|&cell| across_shows(cell)) {
        let Some((a, z)) = grid.span(neighbor) else { continue };
        if a > cursor {
            break;
        }
        cursor = cursor.max(z.saturating_add(1));
    }
    cursor > limit
}
