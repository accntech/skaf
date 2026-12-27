//! Commands for editing table content, structure and formatting.

mod cells;
mod clear;
mod convert;
mod layout;
mod select;
mod structure;

use serde_json::Value;
use document::{
    Block, Document, Paragraph, Path, Pos, RevisionKind, StoryRef, Table,
    props::{HeightRule, Rgb},
};

pub use self::{
    cells::selected_cells,
    convert::{text_table_cells, text_table_lines},
    structure::split_targets,
};
use self::{
    cells::{cell, with_cells, with_table},
    clear::{cell_prefix, guard_delete, text_spans},
    convert::{formula, from_text, quick_table, sort_table, to_text},
    layout::{autofit, borders, fix_caret, properties, set_column_widths},
    select::{select_cells, select_column},
    structure::{del_col, del_row, del_table, merge, split, split_table},
};
pub(crate) use self::{
    cells::{cell_text, row_ends},
    clear::{backspace_cells, clear_cells},
    layout::{cell_block_borders, sync_cell_widths, text_direction, touch_cells},
    select::{extend_selection, grow_select_all, select_cell_first, select_range},
};
pub(super) use self::{
    cells::{grid_cols, in_one_table, set_cell_paint},
    clear::clear_range_cells,
    structure::{col, delete_table_at, row, selected_table},
};
use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

fn table_context(session: &Session) -> Option<&'static str> {
    session.sel.drag.end.path.cell().is_none().then_some("Place the cursor in a table cell.")
}

const ROWS_AND_COLUMNS: &str = "Table Layout › Rows & Columns";
const DELETE: &str = "Table Layout › Rows & Columns › Delete";
const MERGE_AND_SPLIT: &str = "Table Layout › Merge";
const STYLES: &str = "Table Design › Table Styles";
const ALIGNMENT: &str = "Table Layout › Alignment";
const SIZE: &str = "Table Layout › Cell Size";
const DATA: &str = "Table Layout › Data";
const SELECT: &str = "Table Layout › Table › Select";
const TABLE: &str = "Table Layout › Table";
const INSERT: &str = "Insert › Tables";

pub fn specs() -> Vec<CommandSpec> {
    use CommandSpec as Command;
    let inside = [
        Command::new("table.insertRowAbove", "Add row above", ROWS_AND_COLUMNS, |s, _| row(s, false)),
        Command::new("table.insertRowBelow", "Add row below", ROWS_AND_COLUMNS, |s, _| row(s, true)),
        Command::new("table.insertColumnLeft", "Add column to left", ROWS_AND_COLUMNS, |s, _| col(s, false)),
        Command::new("table.insertColumnRight", "Add column to right", ROWS_AND_COLUMNS, |s, _| col(s, true)),
        Command::new("table.deleteRow", "Remove row", DELETE, del_row),
        Command::new("table.deleteColumn", "Remove column", DELETE, del_col),
        Command::new("table.deleteTable", "Remove entire table", DELETE, del_table),
        Command::new("table.deleteCells", "Remove selected cells", DELETE, delete_cell)
            .params(r#"{"selection"?: bool} Remove all selected cells when true, shifting the remaining cells left. Otherwise remove only the active cell."#),
        Command::new("table.merge", "Combine cells", MERGE_AND_SPLIT, merge),
        Command::new("table.split", "Divide cells", MERGE_AND_SPLIT, split)
            .params(r#"{"columns"?: n (2), "rows"?: n (1), "mergeFirst"?: bool (combine multiple selected cells before splitting)}"#),
        Command::new("table.splitTable", "Divide table at row", MERGE_AND_SPLIT, split_table),
        Command::new("table.style", "Apply table style", STYLES, style).params(r#"{"style": string}"#),
        Command::new("table.look", "Set table style options", "Table Design › Table Style Options", look)
            .params(r#"Set any combination of the boolean style flags "headerRow", "totalRow", "firstColumn", "lastColumn", "bandedRows" and "bandedColumns"."#),
        Command::new("table.shading", "Set cell background", STYLES, |session, request| {
            let shading = p::str(request, "color").and_then(Rgb::parse);
            set_cell_paint(session, shading)
        })
            .params(r#"Use a six-digit RGB string (RRGGBB) for "color", or null to remove the background."#),
        Command::new("table.borders", "Configure table borders", "Table Design › Borders", borders)
            .params(r#"For border "kind" choose all, outside, inside, none, top, bottom, left or right. Optionally set "width" in points and "color" in RRGGBB format."#),
        Command::new("table.cellAlign", "Align cell content", ALIGNMENT, cell_alignment).params(r#"Set the cell alignment in "value". Choices are topLeft, topCenter, topRight, centerLeft, center, centerRight, bottomLeft, bottomCenter and bottomRight."#),
        Command::new("table.textDirection", "Orient cell text", ALIGNMENT, text_direction)
            .params(r#"{"value"?: "horizontal|down|up"} (omit to cycle from the direction of the active cell)"#),
        Command::new("table.autofit", "Fit column widths", SIZE, autofit).params(r#"Choose a sizing "mode" of contents, window or fixed."#),
        Command::new("table.distributeColumns", "Equalize column widths", SIZE, distribute_columns),
        Command::new("table.distributeRows", "Equalize row heights", SIZE, distribute_rows),
        Command::new("table.columnWidth", "Table Column Width", SIZE, column_width)
            .params(r#"{"width": pt} (target the active column or all columns in the selection. Clear the preferred table width so this measurement takes effect)"#),
        Command::new("table.rowHeight", "Table Row Height", SIZE, row_height)
            .params(r#"{"height": pt, "rule"?: "atLeast|exact"} (apply to the selected rows or the row containing the insertion point)"#),
        Command::new("table.repeatHeader", "Repeat heading rows", DATA, repeat_header),
        Command::new("table.altText", "Describe table", "Table Layout › Table › Properties", alt_text)
            .params(r#"{"text"?: string, "title"?: string} (send empty text to clear)"#),
        Command::new("table.sort", "Sort table rows", DATA, sort_table)
            .params(r#"{"column"?: non-negative JSON integer (use an existing column index starting at 0. The default is the first column), "descending"?: bool, "header"?: bool} (sorting requires cells without vertical merges)"#),
        Command::new("table.toText", "Turn table into text", DATA, to_text)
            .params(r#"{"separator"?: "tab|comma|paragraph|other", "char"?: string (supply when separator is other)} (use the selected rows if present, otherwise use all rows)"#),
        Command::new("table.formula", "Calculate cell value", DATA, formula).params(r#"Optionally supply a "formula" string such as =SUM(ABOVE) to total the cells above."#),
        Command::new("table.selectTable", "Select entire table", SELECT, |s, _| select_current(s, false, false)).pure(),
        Command::new("table.selectRow", "Select current row", SELECT, |s, _| select_current(s, true, false)).pure(),
        Command::new("table.selectColumn", "Select current column", SELECT, select_column).pure(),
        Command::new("table.selectCell", "Select current cell", SELECT, |s, _| select_current(s, true, true)).pure(),
        Command::new("table.rtl", "Right-to-Left Table", TABLE, toggle_direction)
            .params(r#"{"value"?: bool} (place column one on the right when true. Omit to switch direction)"#),
        Command::new("table.properties", "Configure table", TABLE, properties).params(
            r#"{"align"?: "left|center|right", "rtl"?: bool, "width"?: pt|null, "widthPct"?: percent, "indent"?: pt, "rowHeight"?: pt|null, "rowHeightRule"?: "atLeast|exact", "allowBreak"?: bool, "headerRow"?: bool, "columnWidth"?: pt, "cellWidth"?: pt|null, "valign"?: "top|center|bottom", "wrapping"?: "none|around"} (target selected cells, rows or columns, falling back to the active cell. Omit settings to inspect that cell)"#,
        ),
    ];
    let insert = [
        Command::new("table.fromText", "Make table from text", INSERT, from_text)
            .params(r#"{"separator"?: "tab|comma|paragraph|other", "char"?: string (supply when separator is other), "columns"?: n, "autofit"?: "initial|fixed|contents|window", "width"?: pt (starting width per column up to 1584 points. Use 0 for automatic sizing)}"#),
        Command::new("table.quick", "Insert preset table", INSERT, quick_table).params(r#"Select an optional table "kind" of calendar, tabular or matrix."#),
    ];
    inside.into_iter().map(|command| command.when(table_context)).chain(insert).collect()
}

fn select_current(session: &mut Session, current_row: bool, current_cell: bool) -> CmdResult {
    let (table, row, column) = cell(session)?;
    let scope = current_row.then_some((row, current_cell.then_some(column)));
    select_cells(session, &table, scope)
}

fn delete_cell(session: &mut Session, request: &Value) -> CmdResult {
    let (address, row, column) = cell(session)?;
    let story = session.sel.drag.end.story;
    if p::bool(request, "selection") == Some(true) {
        let mut cells = selected_cells(session);
        cells.sort_unstable();
        cells.dedup();
        let table = session
            .doc
            .table(story, &address)
            .ok_or_else(|| CmdError::Failed("No table at the selection.".into()))?;
        if cells.is_empty() {
            return Err(CmdError::Failed("Select at least one table cell.".into()));
        }
        for group in cells.chunk_by(|left, right| left.0 == right.0) {
            let (r, first) = group[0];
            let Some(row) = table.rows.get(r).filter(|row| group.iter().all(|(_, c)| *c < row.cells.len())) else {
                return Err(CmdError::Failed("The selected table cells are no longer available.".into()));
            };
            if group.len() >= row.cells.len() {
                return Err(CmdError::Failed("Use Delete Rows to remove a whole row.".into()));
            }
            if row.cells.iter().skip(first).any(|cell| cell.props.vmerge != document::props::VMerge::None) {
                return Err(CmdError::Failed("Split vertically merged cells before shifting cells left.".into()));
            }
        }
        let prefixes: Vec<_> = cells.iter().map(|&(r, c)| cell_prefix(&address, r, c)).collect();
        let ranges = text_spans(session, story, &prefixes);
        if let Some(tracked) = guard_delete(session, &ranges)? {
            return Ok(tracked);
        }
        let table = session.doc.table_mut(story, &address)?;
        for (r, c) in cells.into_iter().rev() {
            table.rows[r].cells.remove(c);
        }
        return fix_caret(session, &address, row, 0);
    }
    // A row needs at least one cell after the edit.
    let removes_cell = session
        .doc
        .table(story, &address)
        .and_then(|table| table.rows.get(row))
        .is_some_and(|row| (2..).contains(&row.cells.len()) && column < row.cells.len());
    if removes_cell {
        let ranges = text_spans(session, story, &[cell_prefix(&address, row, column)]);
        if let Some(tracked) = guard_delete(session, &ranges)? {
            return Ok(tracked);
        }
        session.doc.table_mut(story, &address)?.rows[row].cells.remove(column);
    }
    fix_caret(session, &address, row, 0)
}

fn style(session: &mut Session, request: &Value) -> CmdResult {
    let name = p::req_str(request, "style")?;
    let style_id = super::table_style::table_style_id(session, name).ok_or_else(|| CmdError::Params(format!("no table style `{name}`")))?;
    with_table(session, |table| table.props.style = Some(style_id.clone()))
}

fn look(session: &mut Session, request: &Value) -> CmdResult {
    with_table(session, |table| {
        let style = &mut table.props.look;
        for (parameter, flag) in document::props::TableLookOption::SETTINGS {
            if let Some(active) = p::bool(request, parameter) {
                style.set(flag, active);
            }
        }
    })
}

fn cell_alignment(session: &mut Session, request: &Value) -> CmdResult {
    let requested = p::str(request, "value").unwrap_or("topLeft");
    let (_, vertical, horizontal) = super::table_style::CELL_ALIGNS
        .into_iter()
        .find(|(key, _, _)| *key == requested)
        .ok_or_else(|| CmdError::Params(format!("unknown alignment `{requested}`")))?;
    with_cells(session, |target| {
        target.props.valign = Some(vertical);
        for block in &mut target.blocks {
            if block.as_para().is_some()
                && let Block::Text(paragraph) = std::sync::Arc::make_mut(block)
            {
                paragraph.props.align = Some(horizontal);
                paragraph.touch();
            }
        }
    })
}

fn distribute_columns(session: &mut Session, _: &Value) -> CmdResult {
    with_table(session, |table| {
        if !table.grid.is_empty() {
            let equal_width = table.total_width() / table.grid.len() as f32;
            table.grid.fill(equal_width);
        }
        sync_cell_widths(table);
    })
}

fn distribute_rows(session: &mut Session, _: &Value) -> CmdResult {
    with_table(session, |table| {
        let uniform = table.rows.iter().filter_map(|row| row.props.height).fold(18., f32::max);
        for row in &mut table.rows {
            row.props.height = Some(uniform);
        }
    })
}

fn column_width(session: &mut Session, request: &Value) -> CmdResult {
    let points = p::req_f32(request, "width")?.clamp(6., 1584.);
    let cells = selected_cells(session);
    with_table(session, |table| set_column_widths(table, &cells, points))
}

fn row_height(session: &mut Session, request: &Value) -> CmdResult {
    let points = p::req_f32(request, "height")?.clamp(1., 1584.);
    let rule = match p::str(request, "rule").unwrap_or("atLeast") {
        "atLeast" => HeightRule::AtLeast,
        "exact" => HeightRule::Exact,
        unknown => return Err(CmdError::Params(format!("unknown height rule `{unknown}`"))),
    };
    let mut rows: Vec<_> = selected_cells(session).into_iter().map(|(index, _)| index).collect();
    rows.dedup();
    with_table(session, |table| {
        for &index in &rows {
            if let Some(row) = table.rows.get_mut(index) {
                (row.props.height, row.props.height_rule) = (Some(points), rule);
            }
        }
    })
}

fn repeat_header(session: &mut Session, request: &Value) -> CmdResult {
    let (_, index, _) = cell(session)?;
    let requested = p::bool(request, "value");
    with_table(session, |table| {
        if let Some(row) = table.rows.get_mut(index) {
            row.props.header = requested.unwrap_or(!row.props.header);
        }
    })
}

fn alt_text(session: &mut Session, request: &Value) -> CmdResult {
    let title = p::str(request, "title");
    let text = p::str(request, "text");
    if title.is_none() && text.is_none() {
        return Err(CmdError::Params("Supply a string in either `text` or `title`.".into()));
    }
    with_table(session, |table| {
        for (value, destination) in [(title, &mut table.props.caption), (text, &mut table.props.description)] {
            if let Some(value) = value {
                *destination = (!value.trim().is_empty()).then(|| document::para::cap_alt(value));
            }
        }
    })
}

fn toggle_direction(session: &mut Session, request: &Value) -> CmdResult {
    let set = p::bool(request, "value");
    with_table(session, |table| table.props.bidi_visual = set.unwrap_or(!table.props.bidi_visual))
}
