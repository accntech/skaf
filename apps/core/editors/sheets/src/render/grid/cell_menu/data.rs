use gpui::{Context, WeakEntity, Window};
use gpui_component::menu::PopupMenu;
use skaf_sheets_engine::{AutoFilterRule, CellMerge, WorkbookSession};

use super::menu_item;
use crate::{
    OfficeView,
    document::CellKind,
    render::ranges::{
        CellRange, Position,
        data_tools::{WorksheetSort, validate_reorder_range},
    },
};

#[derive(Clone, Copy)]
struct CellDataRange {
    cell: Position,
    filter: Option<CellMerge>,
    range: Option<CellRange>,
}

pub(super) fn with_data_menus(
    menu: PopupMenu,
    editor: &WeakEntity<OfficeView>,
    cell: Position,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(editor_view) = editor.upgrade() else {
        return menu;
    };
    let view = editor_view.read(cx);
    let Some(book) = view.workbook_session() else {
        return menu;
    };
    let (row, col) = cell;
    let filter = book.auto_filter_range(view.index, row, col);
    let range = if view.grouped_worksheet_targets().len() == 1
        && book.can_format_cell(view.index, row, col)
    {
        data_range(view, cell, filter)
    } else {
        None
    };
    let context = CellDataRange {
        cell,
        filter,
        range,
    };
    let filter_editor = editor.clone();
    let sort_editor = editor.clone();
    menu.submenu("Filter", w, cx, move |menu, _, cx| {
        filter_menu(menu, &filter_editor, context, cx)
    })
    .submenu("Sort", w, cx, move |menu, _, cx| {
        sort_menu(menu, &sort_editor, context, cx)
    })
}

fn filter_menu(
    menu: PopupMenu,
    editor: &WeakEntity<OfficeView>,
    context: CellDataRange,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(editor_view) = editor.upgrade() else {
        return menu;
    };
    let view = editor_view.read(cx);
    let Some(book) = view.workbook_session() else {
        return menu;
    };
    let sheet = view.index;
    let revision = view.history.revision();
    let is_current =
        move |view: &OfficeView| (view.index, view.history.revision()) == (sheet, revision);
    let CellDataRange {
        cell,
        filter: existing_filter,
        range,
    } = context;
    let (row, column) = cell;
    let editable =
        view.grouped_worksheet_targets().len() == 1 && book.can_format_cell(sheet, row, column);
    let header = existing_filter
        .map(|filter| (filter.first_row, column))
        .filter(|&(row, col)| editable && book.can_format_cell(sheet, row, col));
    let clear_column =
        header.filter(|&(row, col)| book.auto_filter_rule_active(sheet, row, col) == Some(true));
    let reapply = header.filter(|&(row, col)| book.auto_filter_has_rules(sheet, row, col));
    let advanced = editable && view.has_sheet_advanced_filter();
    let advanced_range = range.filter(|range| range.first.0 < range.last.0 && range.can_drag());
    let target = header
        .filter(|&(first, _)| first < row)
        .map(|(row, column)| ((row, column), None))
        .or_else(|| {
            let range = range?;
            (editable
                && existing_filter.is_none()
                && row > range.first.0
                && !book.has_worksheet_auto_filter(sheet)
                && !book
                    .sheet_tables(sheet)
                    .any(|(_, table)| range.overlaps_merge(&table.range))
                && book.can_format_cell(sheet, range.first.0, column))
            .then_some(((range.first.0, column), Some(range.merge())))
        });
    let value = target.map(|_| {
        let value = book.auto_filter_value(sheet, row, column);
        AutoFilterRule::Values {
            blanks: value.is_none(),
            values: value.into_iter().collect(),
            dates: Vec::new(),
        }
    });
    let color = |fill| {
        target
            .and_then(|_| cell_color(book, sheet, cell, fill))
            .map(|rgb| AutoFilterRule::Color { fill, rgb })
    };
    let icon = target
        .and_then(|_| cell_icon(book, sheet, cell))
        .map(|(set, index)| AutoFilterRule::Icon {
            set,
            index: Some(index),
        });
    let item = |label, rule: Option<AutoFilterRule>| {
        let enabled = target.is_some() && rule.is_some();
        menu_item(editor, label, move |view, w, cx| {
            let (Some(((header, column), create)), Some(rule)) = (target, rule.clone()) else {
                return;
            };
            if !is_current(view) || view.grouped_worksheet_targets().len() != 1 {
                return;
            }
            view.update_filter_rule(
                move |book| {
                    if let Some(range) = create {
                        if book.has_worksheet_auto_filter(sheet) {
                            return Ok(false);
                        }
                        book.toggle_sheet_auto_filter(sheet, range)?;
                    }
                    book.set_auto_filter_rule(sheet, header, column, Some(rule))
                },
                w,
                cx,
            );
        })
        .disabled(!enabled)
    };
    menu.item(
        menu_item(editor, "Clear Filter", move |view, w, cx| {
            if !is_current(view) {
                return;
            }
            if let Some(header) = clear_column {
                view.clear_sheet_column_filter(header, w, cx);
            } else if advanced {
                view.clear_sheet_advanced_filter(w, cx);
            }
        })
        .disabled(clear_column.is_none() && !advanced),
    )
    .item(
        menu_item(editor, "Reapply", move |view, w, cx| {
            if !is_current(view) {
                return;
            }
            if let Some(header) = reapply {
                view.reapply_sheet_column_filter(header, w, cx);
            } else if advanced {
                view.reapply_sheet_advanced_filter(w, cx);
            }
        })
        .disabled(reapply.is_none() && !advanced),
    )
    .item(
        menu_item(editor, "Advanced Filter…", move |view, w, cx| {
            if let Some(range) = advanced_range
                && is_current(view)
            {
                view.open_advanced_filter_for_range(range, w, cx);
            }
        })
        .disabled(advanced_range.is_none()),
    )
    .separator()
    .item(item("Filter by Selected Cell’s Value", value))
    .item(item("Filter by Selected Cell’s Color", color(true)))
    .item(item("Filter by Selected Cell’s Font Color", color(false)))
    .item(item("Filter by Selected Cell’s Icon", icon))
}

fn sort_menu(
    menu: PopupMenu,
    editor: &WeakEntity<OfficeView>,
    context: CellDataRange,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(editor_view) = editor.upgrade() else {
        return menu;
    };
    let view = editor_view.read(cx);
    let Some(book) = view.workbook_session() else {
        return menu;
    };
    let sheet = view.index;
    let revision = view.history.revision();
    let is_current =
        move |view: &OfficeView| (view.index, view.history.revision()) == (sheet, revision);
    let CellDataRange {
        cell,
        filter,
        range,
    } = context;
    let (row, column) = cell;
    let sort_range = range
        .filter(|_| book.can_edit_cell(sheet, row, column))
        .and_then(|range| {
            let headers = filter.is_some_and(|filter| range.first.0 == filter.first_row)
                || (filter.is_none()
                    && view
                        .selected_range()
                        .is_some_and(|selected| selected.first == selected.last)
                    && inferred_header(book, sheet, range, column));
            let first_row = range.first.0 + u32::from(headers);
            (first_row < range.last.0).then(|| {
                let body = CellRange::new((first_row, range.first.1), range.last);
                (range, body, headers)
            })
        })
        .filter(|(_, body, _)| validate_reorder_range(book, sheet, *body).is_ok());
    let color = |fill| {
        sort_range
            .and_then(|_| cell_color(book, sheet, cell, fill))
            .map(|rgb| WorksheetSort::Color { fill, rgb })
    };
    let icon = sort_range
        .and_then(|_| cell_icon(book, sheet, cell))
        .map(|(set, index)| WorksheetSort::Icon { set, index });
    let item = |label, order: Option<WorksheetSort>| {
        let enabled = sort_range.is_some() && order.is_some();
        menu_item(editor, label, move |view, w, cx| {
            if let (Some((_, body, _)), Some(order)) = (sort_range, order.clone())
                && is_current(view)
            {
                view.sort_worksheet_rows(body, column, order, w, cx);
            }
        })
        .disabled(!enabled)
    };
    menu.item(item(
        "Sort A to Z",
        Some(WorksheetSort::Values { ascending: true }),
    ))
    .item(item(
        "Sort Z to A",
        Some(WorksheetSort::Values { ascending: false }),
    ))
    .separator()
    .item(item("Put Selected Cell Color On Top", color(true)))
    .item(item("Put Selected Font Color On Top", color(false)))
    .item(item("Put Selected Formatting Icon On Top", icon))
    .separator()
    .item(
        menu_item(editor, "Custom Sort…", move |view, w, cx| {
            if let Some((range, _, headers)) = sort_range
                && is_current(view)
            {
                view.open_sort_for_range(range, column, headers, w, cx);
            }
        })
        .disabled(sort_range.is_none()),
    )
}

fn data_range(
    view: &OfficeView,
    cell: Position,
    existing_filter: Option<CellMerge>,
) -> Option<CellRange> {
    if let Some(range) = view
        .selected_range()
        .filter(|range| range.first != range.last && range.contains(cell))
    {
        return Some(range);
    }
    existing_filter
        .map(|range| {
            CellRange::new(
                (range.first_row, range.first_col),
                (range.last_row, range.last_col),
            )
        })
        .or_else(|| view.local_sheet_region(cell))
}

fn cell_color(
    book: &WorkbookSession,
    sheet: usize,
    (row, col): Position,
    fill: bool,
) -> Option<u32> {
    let style = book.resolved_cell_style(sheet, row, col)?;
    if fill { style.fill } else { style.font.color }
}

fn cell_icon(book: &WorkbookSession, sheet: usize, (row, col): Position) -> Option<(String, u8)> {
    book.conditional_icons(sheet, col, row..=row)
        .next()
        .map(|(_, set, index)| (set.to_owned(), index))
}

fn inferred_header(book: &WorkbookSession, sheet: usize, range: CellRange, column: u32) -> bool {
    let row = range.first.0;
    if row == range.last.0
        || !book
            .grid_cell(sheet, row, column)
            .is_ok_and(|cell| cell.is_some_and(|cell| cell.kind == CellKind::Text))
    {
        return false;
    }
    let first_data_row = row + 1;
    let next_is_typed = book
        .grid_cell(sheet, first_data_row, column)
        .is_ok_and(|cell| cell.is_some_and(|cell| cell.kind != CellKind::Text));
    let bold = |row| {
        book.resolved_cell_style(sheet, row, column)
            .is_some_and(|style| style.font.bold)
    };
    next_is_typed || (bold(row) && !bold(first_data_row))
}
