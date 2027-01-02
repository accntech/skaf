//! Add live subtotal formulas at changes in a selected worksheet column.
use std::{cell::Cell, rc::Rc};

use anyhow::{Result, ensure};
use gpui::{App, Context, Div, Entity, SharedString, Window, prelude::*, px};
use gpui_component::{
    IndexPath, WindowExt as _,
    select::{SearchableVec, Select, SelectItem, SelectState},
};
use skaf_sheets_engine::{CellMerge, WorkbookSession};

use super::{CellRange, OfficeView, cell_batch_edits, workbook_value};
use crate::document::{DraftValue, GRID_COLUMNS, GRID_ROWS, column_label};

// The structural API rewrites the workbook package for each insertion.
const MAX_SUBTOTALS: usize = 32;
const FUNCTIONS: [(&str, u32); 3] = [("Sum", 9), ("Count", 3), ("Count Numbers", 2)];

type Choice = Entity<SelectState<SearchableVec<SubtotalOption>>>;

#[derive(Clone)]
struct SubtotalOption {
    label: SharedString,
    value: u32,
}

impl SelectItem for SubtotalOption {
    type Value = u32;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &u32 {
        &self.value
    }
}

struct Group {
    first: u32,
    last: u32,
    label: String,
}

impl OfficeView {
    pub(in crate::render) fn open_sheet_subtotal(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let sheet = self.index;
        let revision = self.history.revision();
        let labels = (|| -> Result<Vec<_>> {
            ensure!(
                self.grouped_worksheet_targets().len() == 1,
                "Ungroup the worksheets before adding subtotals."
            );
            ensure!(
                !book.sheet_protected(sheet),
                "Unprotect the worksheet before adding subtotals."
            );
            range.bounded()?;
            let (rows, columns) = range.dimensions();
            ensure!(
                rows >= 2 && columns >= 2,
                "Select the header and data rows in at least two columns."
            );
            Ok((range.first.1..=range.last.1)
                .map(|column| {
                    let address = column_label(column);
                    let header = book
                        .cell(sheet, range.first.0, column)
                        .ok()
                        .and_then(|cell| cell.value)
                        .map(|cell| cell.text.trim().chars().take(48).collect::<String>())
                        .filter(|text| !text.is_empty());
                    let label = match header {
                        Some(header) => SharedString::from(format!("{address} · {header}")),
                        None => SharedString::from(address),
                    };
                    SubtotalOption {
                        label,
                        value: column,
                    }
                })
                .collect())
        })();
        let labels = match labels {
            Ok(labels) => labels,
            Err(error) => {
                self.set_sheet_error(error, cx);
                return;
            }
        };

        let group_by = choice(labels.clone(), 0, w, cx);
        let summarize = choice(labels, 1, w, cx);
        let function = choice(
            FUNCTIONS
                .into_iter()
                .map(|(label, value)| SubtotalOption {
                    label: label.into(),
                    value,
                })
                .collect(),
            0,
            w,
            cx,
        );
        let invalid = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        let colors = ui::palette(cx);
        w.open_dialog(cx, move |dialog, _, _| {
            let body = ui::col()
                .gap_3()
                .child("Use the first row as headers. Insert a worksheet row after each group of matching values.")
                .child(picker("At each change in", &group_by))
                .child(picker("Add subtotal to", &summarize))
                .child(picker("Function", &function))
                .when(invalid.get(), |body| {
                    body.child(gpui::div().text_color(colors.danger).child("Choose two different columns."))
                });
            let apply = {
                let (group_by, summarize, function) = (group_by.clone(), summarize.clone(), function.clone());
                let editor = editor.clone();
                let invalid = invalid.clone();
                move |w: &mut Window, cx: &mut App| {
                    let (Some(group_column), Some(subtotal_column), Some(function)) = (
                        selected(&group_by, cx),
                        selected(&summarize, cx),
                        selected(&function, cx),
                    ) else { return false; };
                    if group_column == subtotal_column {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    }
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet
                            || view.history.revision() != revision
                            || view.grouped_worksheet_targets().len() != 1
                        {
                            view.set_sheet_error(anyhow::anyhow!("The workbook changed. Open Subtotal again."), cx);
                        } else if view.allow_navigation(cx) && !view.sheets.grid.inline_active() {
                            let Some(book) = view.workbook_session().cloned() else { return; };
                            view.run(w, cx, move || {
                                add_subtotals(book, sheet, range, group_column, subtotal_column, function)
                            }, move |view, (book, count), w, cx| {
                                let result = CellRange::new(range.first, (range.last.0 + count, range.last.1));
                                view.install_clipboard_result(book, sheet, result, w, cx);
                                view.status = Some((false, if count == 1 {
                                    "Added one subtotal.".into()
                                } else {
                                    format!("Added {count} subtotals.")
                                }));
                            });
                        }
                    });
                    true
                }
            };
            let primary = ui::action_button("sheets-subtotal-apply", "Add Subtotals", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Add Subtotals");
            ui::dialog::form(dialog, "sheets-subtotal", "Subtotal", body, primary, colors)
                .width(px(420.))
                .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

fn choice(labels: Vec<SubtotalOption>, selected: usize, w: &mut Window, cx: &mut App) -> Choice {
    let searchable = labels.len() > 10;
    cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(labels),
            Some(IndexPath::new(selected)),
            w,
            cx,
        )
        .searchable(searchable)
    })
}

fn selected(choice: &Choice, cx: &App) -> Option<u32> {
    choice.read(cx).selected_value().copied()
}

fn picker(label: &'static str, choice: &Choice) -> Div {
    ui::col()
        .gap_1()
        .child(label)
        .child(Select::new(choice).accessibility_label(label).w_full())
}

fn add_subtotals(
    mut book: WorkbookSession,
    sheet: usize,
    range: CellRange,
    group_column: u32,
    subtotal_column: u32,
    function: u32,
) -> Result<(WorkbookSession, u32)> {
    let first = range.first.0 + 1;
    let last = range.last.0;
    let mut groups: Vec<Group> = Vec::new();
    let mut key = None;
    for row in first..=last {
        let (next, label) = match workbook_value(&book, sheet, (row, group_column))? {
            DraftValue::Text(text) => (DraftValue::Text(text.to_lowercase()), text),
            DraftValue::Number(value) => (DraftValue::Number(value), value.to_string()),
            DraftValue::Boolean(value) => {
                (DraftValue::Boolean(value), value.to_string().to_uppercase())
            }
            DraftValue::Blank => (DraftValue::Blank, "(Blank)".into()),
            _ => anyhow::bail!("The grouping column must contain values or blank cells."),
        };
        if let Some(group) = groups.last_mut().filter(|_| key.as_ref() == Some(&next)) {
            group.last = row;
        } else {
            ensure!(
                groups.len() < MAX_SUBTOTALS,
                "Select a block with at most {MAX_SUBTOTALS} groups of matching values."
            );
            groups.push(Group {
                first: row,
                last: row,
                label,
            });
            key = Some(next);
        }
    }
    let count = groups.len() as u32;
    ensure!(
        count > 0 && last + count < GRID_ROWS,
        "There is no room to insert the subtotal rows."
    );
    let crosses_insert = |area: &CellMerge| {
        groups
            .iter()
            .any(|group| area.first_row <= group.last && group.last < area.last_row)
    };
    ensure!(
        !book.sheet_layout(sheet).is_some_and(|layout| {
            range.intersects_merge(Some(layout)) || layout.merges.iter().any(crosses_insert)
        }),
        "The subtotal rows would cross merged cells."
    );
    ensure!(
        !book.sheet_tables(sheet).any(|(_, table)| {
            range.overlaps_merge(&table.range) || crosses_insert(&table.range)
        }),
        "The subtotal rows would cross a worksheet table."
    );
    ensure!(
        !book.sheet_layout(sheet).is_some_and(|layout| {
            layout
                .hidden_rows
                .iter()
                .any(|row| (range.first.0..=last).contains(row))
        }),
        "Unhide the selected rows before adding subtotals."
    );

    for group in groups.iter().rev() {
        let row = group.last + 1;
        let stripe = CellRange::new((row, 0), (row, GRID_COLUMNS - 1));
        book.shift_cells_with_metadata(sheet, stripe.merge(), true, true)?;
    }

    let address = column_label(subtotal_column);
    let mut edits = Vec::with_capacity(groups.len() * 2);
    for (offset, group) in (0..count).zip(groups) {
        let first = group.first + offset + 1;
        let last = group.last + offset + 1;
        edits.push((
            last,
            group_column,
            DraftValue::Text(format!("{} Total", group.label)),
        ));
        edits.push((
            last,
            subtotal_column,
            DraftValue::Formula(format!(
                "SUBTOTAL({function},{address}{first}:{address}{last})"
            )),
        ));
    }
    book.apply(&cell_batch_edits(sheet, &edits).collect::<Result<Vec<_>>>()?)?;
    Ok((book, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_sheets_engine::{CellValue, MergeMode, new_workbook};

    #[test]
    fn subtotal_inserts_rows_and_keeps_formulas_and_data_outside_the_selection() -> Result<()> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_cell(0, 0, 0, CellValue::Text("Region"))?;
        book.edit_cell(0, 0, 1, CellValue::Text("Amount"))?;
        for (row, label, value) in [(1, "North", 1.), (2, "north", 2.), (3, "South", 4.)] {
            book.edit_cell(0, row, 0, CellValue::Text(label))?;
            book.edit_cell(0, row, 1, CellValue::Number(value))?;
        }
        book.edit_cell(0, 3, 2, CellValue::Text("Keep this data"))?;
        book.edit_cell(0, 4, 2, CellValue::Formula("B4*2"))?;
        let selection = CellRange::new((0, 0), (3, 1));
        let (book, count) = add_subtotals(book, 0, selection, 0, 1, 9)?;

        assert_eq!(count, 2);
        let bytes = book.save_bytes()?;
        let book = WorkbookSession::open(bytes.into())?;
        let cell = |row, col| book.cell(0, row, col).unwrap();
        assert_eq!(cell(3, 0).value.unwrap().text, "North Total");
        assert_eq!(cell(3, 1).formula.as_deref(), Some("SUBTOTAL(9,B2:B3)"));
        assert_eq!(cell(3, 1).value.unwrap().text, "3");
        assert_eq!(cell(4, 2).value.unwrap().text, "Keep this data");
        assert_eq!(cell(5, 1).formula.as_deref(), Some("SUBTOTAL(9,B5:B5)"));
        assert_eq!(cell(5, 1).value.unwrap().text, "4");
        assert_eq!(cell(6, 2).formula.as_deref(), Some("B5*2"));
        Ok(())
    }

    #[test]
    fn subtotal_refuses_insertion_through_an_adjacent_merge() -> Result<()> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_cell(0, 1, 0, CellValue::Text("North"))?;
        book.edit_cell(0, 2, 0, CellValue::Text("South"))?;
        let adjacent = CellRange::new((1, 2), (2, 2)).merge();
        book.merge_cells(0, adjacent, MergeMode::Cells)?;
        let selection = CellRange::new((0, 0), (2, 1));

        let Err(error) = add_subtotals(book, 0, selection, 0, 1, 3) else {
            anyhow::bail!("The subtotal operation accepted a row between merged cells.");
        };
        assert_eq!(
            error.to_string(),
            "The subtotal rows would cross merged cells."
        );
        Ok(())
    }
}
