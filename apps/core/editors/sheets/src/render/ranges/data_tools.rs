//! Authoring commands for cleaning a selected worksheet range.
use std::{cell::Cell, cmp::Ordering, collections::HashSet, rc::Rc};

use anyhow::{Result, ensure};
use gpui::{App, Context, ParentElement, Styled, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::WorkbookSession;

use super::{
    CellBatch, CellRange, CellStyles, MAX_CELLS, OfficeView, cell_batch_edits, range_positions,
    workbook_value,
};
use crate::document::{DraftValue, GRID_COLUMNS, Target, address, column_label};

const DELIMITERS: [(char, &str); 5] = [
    (',', "Comma"),
    ('\t', "Tab"),
    (';', "Semicolon"),
    (' ', "Space"),
    ('|', "Pipe"),
];

#[derive(Clone)]
pub(in crate::render) enum WorksheetSort {
    Values { ascending: bool },
    Color { fill: bool, rgb: u32 },
    Icon { set: String, index: u8 },
}

impl OfficeView {
    pub(in crate::render) fn sort_sheet_selection(
        &mut self,
        ascending: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.data_command_range(cx) else {
            return;
        };
        if range.dimensions().0 < 2 {
            self.set_sheet_error(
                anyhow::anyhow!("Select at least two data rows to sort."),
                cx,
            );
            return;
        }
        let Some(Target::Cell(_, _, key_column)) = self.selection else {
            return;
        };
        self.sort_worksheet_rows(
            range,
            key_column,
            WorksheetSort::Values { ascending },
            w,
            cx,
        );
    }

    pub(in crate::render) fn open_sheet_sort(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.data_command_range(cx) else {
            return;
        };
        if range.dimensions().0 < 2 {
            self.set_sheet_error(anyhow::anyhow!("Select at least two rows to sort."), cx);
            return;
        }
        self.open_sort_for_range(range, range.first.1, false, w, cx);
    }

    pub(in crate::render) fn open_sort_for_range(
        &mut self,
        range: CellRange,
        key_column: u32,
        has_header: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data_command_range(cx).is_none() {
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let key = cx.new(|cx| InputState::new(w, cx).default_value(column_label(key_column)));
        let headers = Rc::new(Cell::new(has_header));
        let ascending = Rc::new(Cell::new(true));
        let invalid = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let body = ui::col().gap_2()
                .child(format!("Sort rows in {}.", range_label(range)))
                .child("Sort by column")
                .child(ui::field(&key, false, |field| field.aria_label("Sort by column")))
                .child(ui::row().gap_2().children([(true, "Ascending"), (false, "Descending")].map(|(value, text)| {
                    let ascending = ascending.clone();
                    ui::action_button(text, text, {
                        let ascending = ascending.clone();
                        move |_, w, _| { ascending.set(value); w.refresh(); }
                    }).outline().selected(ascending.get() == value).labeled("", text)
                })))
                .child(ui::Checkbox::new("sheets-sort-headers", "First row contains headers", headers.get(), {
                    let headers = headers.clone();
                    move |checked, w, _| { headers.set(*checked); w.refresh(); }
                }))
                .when(invalid.get(), |body| body.child(gpui::div().text_color(colors.danger)
                    .child("Enter a column letter inside the selection and leave at least two data rows.")));
            let apply = {
                let (editor, headers, ascending, invalid, key) = (editor.clone(), headers.clone(), ascending.clone(), invalid.clone(), key.clone());
                move |w: &mut Window, cx: &mut App| {
                    let raw = key.read(cx).value().trim().to_owned();
                    let key_column = raw.bytes().all(|byte| byte.is_ascii_alphabetic())
                        .then(|| address(&format!("{raw}1"))).flatten().map(|(_, col)| col)
                        .filter(|col| (range.first.1..=range.last.1).contains(col));
                    let first_row = range.first.0 + u32::from(headers.get());
                    let Some(key_column) = key_column.filter(|_| first_row < range.last.0) else {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    };
                    let _ = editor.update(cx, |view, cx| {
                        if view.validate_data_command(sheet, revision, cx) {
                            view.sort_worksheet_rows(CellRange::new((first_row, range.first.1), range.last), key_column, WorksheetSort::Values { ascending: ascending.get() }, w, cx);
                        }
                    });
                    true
                }
            };
            let primary = ui::action_button("sheets-sort-apply", "Sort", {
                let apply = apply.clone();
                move |_, w, cx| { if apply(w, cx) { w.close_dialog(cx); } }
            }).primary().labeled("", "Sort");
            ui::dialog::form(dialog, "sheets-sort", "Sort", body, primary, colors)
                .width(px(360.)).on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    pub(in crate::render) fn sort_worksheet_rows(
        &mut self,
        range: CellRange,
        key_column: u32,
        order: WorksheetSort,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data_command_range(cx).is_none() {
            return;
        }
        let sheet = self.index;
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.sheets.grid.focus(w, cx);
        self.run(
            w,
            cx,
            move || {
                let (edits, styles) = sort_edits(&book, sheet, range, key_column, order)?;
                if edits.is_empty() {
                    return Ok(None);
                }
                book.apply(&cell_batch_edits(sheet, &edits).collect::<Result<Vec<_>>>()?)?;
                book.set_cell_styles(sheet, styles)?;
                Ok(Some(book))
            },
            move |view, outcome, w, cx| {
                let status = if let Some(book) = outcome {
                    view.install_clipboard_result(book, sheet, range, w, cx);
                    format!("Sorted by column {}.", column_label(key_column))
                } else {
                    "The selected rows are already in order.".into()
                };
                view.status = Some((false, status));
            },
        );
    }

    pub(in crate::render) fn open_remove_duplicates(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.data_command_range(cx) else {
            return;
        };
        if range.dimensions().0 < 2 {
            self.set_sheet_error(anyhow::anyhow!("Select at least two rows."), cx);
            return;
        }
        let has_headers = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        let sheet = self.index;
        let revision = self.history.revision();
        let colors = ui::palette(cx);
        w.open_dialog(cx, move |dialog, _, _| {
            let apply = {
                let has_headers = has_headers.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let _ = editor.update(cx, |view, cx| {
                        if view.validate_data_command(sheet, revision, cx) {
                            view.remove_duplicate_rows(range, has_headers.get(), w, cx);
                        }
                    });
                    true
                }
            };
            let body = ui::col()
                .gap_2()
                .child(format!("Compare all columns in {}.", range_label(range)))
                .child("Keep the first occurrence and move unique rows up within the selection.")
                .child(ui::Checkbox::new(
                    "sheets-duplicates-headers",
                    "My data has headers",
                    has_headers.get(),
                    {
                        let has_headers = has_headers.clone();
                        move |checked, w, _| {
                            has_headers.set(*checked);
                            w.refresh();
                        }
                    },
                ));
            let button =
                ui::action_button("sheets-remove-duplicates-apply", "Remove Duplicates", {
                    let apply = apply.clone();
                    move |_, w, cx| {
                        w.close_dialog(cx);
                        apply(w, cx);
                    }
                })
                .primary()
                .labeled("", "Remove Duplicates");
            ui::dialog::form(
                dialog,
                "sheets-remove-duplicates",
                "Remove Duplicates",
                body,
                button,
                colors,
            )
            .width(px(390.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    pub(in crate::render) fn open_text_to_columns(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.data_command_range(cx) else {
            return;
        };
        if range.dimensions().1 != 1 {
            self.set_sheet_error(
                anyhow::anyhow!("Select text in a single column to split."),
                cx,
            );
            return;
        }
        let delimiter = Rc::new(Cell::new(','));
        let editor = cx.weak_entity();
        let sheet = self.index;
        let revision = self.history.revision();
        let colors = ui::palette(cx);
        w.open_dialog(cx, move |dialog, _, _| {
            let options =
                ui::row()
                    .gap_1()
                    .children(DELIMITERS.into_iter().map(|(character, label)| {
                        let selected = delimiter.get() == character;
                        let delimiter = delimiter.clone();
                        ui::action_button(label, label, move |_, w, _| {
                            delimiter.set(character);
                            w.refresh();
                        })
                        .labeled("", label)
                        .outline()
                        .selected(selected)
                    }));
            let body = ui::col()
                .gap_2()
                .child(format!(
                    "Split text in {} at each delimiter.",
                    range_label(range)
                ))
                .child(options)
                .child("Results stay as text. The cells to the right must be empty.");
            let apply = {
                let editor = editor.clone();
                let delimiter = delimiter.clone();
                move |w: &mut Window, cx: &mut App| {
                    let _ = editor.update(cx, |view, cx| {
                        if view.validate_data_command(sheet, revision, cx) {
                            view.split_text_into_columns(range, delimiter.get(), w, cx);
                        }
                    });
                    true
                }
            };
            let button = ui::action_button("sheets-text-to-columns-apply", "Split", {
                let apply = apply.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    apply(w, cx);
                }
            })
            .primary()
            .labeled("", "Split");
            ui::dialog::form(
                dialog,
                "sheets-text-to-columns",
                "Text to Columns",
                body,
                button,
                colors,
            )
            .width(px(390.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    fn data_command_range(&mut self, cx: &mut Context<Self>) -> Option<CellRange> {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return None;
        }
        if self.grouped_worksheet_targets().len() != 1 {
            self.set_sheet_error(
                anyhow::anyhow!("Ungroup the worksheets before editing the range."),
                cx,
            );
            return None;
        }
        let range = self.trim_full_axis_range(self.selected_range()?, false);
        if let Err(error) = range.bounded() {
            self.set_sheet_error(error, cx);
            return None;
        }
        Some(range)
    }

    fn validate_data_command(
        &mut self,
        sheet: usize,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.data_command_range(cx).is_none() {
            return false;
        }
        if self.index != sheet || self.history.revision() != revision {
            self.set_sheet_error(
                anyhow::anyhow!("The workbook changed. Open the command again."),
                cx,
            );
            return false;
        }
        true
    }

    fn remove_duplicate_rows(
        &mut self,
        range: CellRange,
        has_headers: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let sheet = self.index;
        self.run(
            w,
            cx,
            move || {
                let (changes, styles, removed) = duplicate_edits(&book, sheet, range, has_headers)?;
                if removed > 0 {
                    book.apply(&cell_batch_edits(sheet, &changes).collect::<Result<Vec<_>>>()?)?;
                    book.set_cell_styles(sheet, styles)?;
                }
                Ok((book, removed))
            },
            move |view, (book, removed), w, cx| {
                if removed > 0 {
                    let end = (range.last.0 - removed as u32, range.last.1);
                    view.install_clipboard_result(
                        book,
                        sheet,
                        CellRange::new(range.first, end),
                        w,
                        cx,
                    );
                }
                view.status = Some((
                    false,
                    match removed {
                        0 => "No duplicate rows were found.".into(),
                        1 => "Removed one duplicate row.".into(),
                        count => format!("Removed {count} duplicate rows."),
                    },
                ));
            },
        );
    }

    fn split_text_into_columns(
        &mut self,
        range: CellRange,
        delimiter: char,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let sheet = self.index;
        self.run(
            w,
            cx,
            move || {
                let (changes, output) = split_edits(&book, sheet, range, delimiter)?;
                book.apply(&cell_batch_edits(sheet, &changes).collect::<Result<Vec<_>>>()?)?;
                Ok((book, output))
            },
            move |view, (book, output), w, cx| {
                view.install_clipboard_result(book, sheet, output, w, cx);
            },
        );
    }
}

fn range_label(range: CellRange) -> String {
    let address = |(row, column)| format!("{}{}", column_label(column), row + 1);
    if range.first == range.last {
        address(range.first)
    } else {
        format!("{}:{}", address(range.first), address(range.last))
    }
}

#[derive(Eq, Hash, PartialEq)]
enum ValueKey {
    Text(String),
    Number(u64),
    Boolean(bool),
    Blank,
}

impl ValueKey {
    fn read(value: &DraftValue) -> Result<Self> {
        Ok(match value {
            DraftValue::Text(text) => Self::Text(text.to_lowercase()),
            DraftValue::Number(number) => {
                Self::Number(if *number == 0. { 0 } else { number.to_bits() })
            }
            DraftValue::Boolean(value) => Self::Boolean(*value),
            DraftValue::Blank => Self::Blank,
            _ => anyhow::bail!("This command requires a range of values without formulas."),
        })
    }

    fn compare(&self, other: &Self, ascending: bool) -> Ordering {
        use ValueKey::{Blank, Boolean, Number, Text};
        let order = match (self, other) {
            (Blank, Blank) => return Ordering::Equal,
            (Blank, _) => return Ordering::Greater,
            (_, Blank) => return Ordering::Less,
            (Number(left), Number(right)) => {
                f64::from_bits(*left).total_cmp(&f64::from_bits(*right))
            }
            (Text(left), Text(right)) => left.cmp(right),
            (Boolean(left), Boolean(right)) => left.cmp(right),
            (Number(_), _) | (Text(_), Boolean(_)) => Ordering::Less,
            (_, Number(_)) | (Boolean(_), Text(_)) => Ordering::Greater,
        };
        if ascending { order } else { order.reverse() }
    }
}

pub(in crate::render) fn validate_reorder_range(
    book: &WorkbookSession,
    sheet: usize,
    range: CellRange,
) -> Result<()> {
    range.bounded()?;
    let layout = book.sheet_layout(sheet);
    ensure!(
        !range.intersects_merge(layout)
            && !layout
                .is_some_and(|layout| layout.comments.keys().any(|&cell| range.contains(cell)))
            && !book.has_cell_hyperlinks_in(sheet, range.merge()),
        "Select a range without merged cells, comments, or links."
    );
    ensure!(
        !layout.is_some_and(|layout| {
            (range.first.0..=range.last.0).any(|row| layout.hidden_rows.contains(&row))
                || (range.first.1..=range.last.1).any(|column| layout.hidden_cols.contains(&column))
        }),
        "Unhide the selected rows and columns or clear the filter before reordering cells."
    );
    ensure!(
        !book
            .sheet_tables(sheet)
            .any(|(_, table)| range.overlaps_merge(&table.range)),
        "Select a range outside the worksheet table."
    );
    Ok(())
}

fn reorder_value(
    book: &WorkbookSession,
    sheet: usize,
    row: u32,
    column: u32,
) -> Result<DraftValue> {
    ensure!(
        book.cell_comment_thread(sheet, row, column).is_none(),
        "Select a range without notes or comments."
    );
    ensure!(
        book.validation_rule(sheet, row, column).is_none(),
        "Select a range without data validation."
    );
    workbook_value(book, sheet, (row, column))
}

fn sort_edits(
    book: &WorkbookSession,
    sheet: usize,
    range: CellRange,
    key_column: u32,
    order: WorksheetSort,
) -> Result<(CellBatch, CellStyles)> {
    validate_reorder_range(book, sheet, range)?;
    ensure!(
        (range.first.1..=range.last.1).contains(&key_column),
        "Choose a sort column inside the selection."
    );
    let columns = range.first.1..=range.last.1;
    let key_index = (key_column - range.first.1) as usize;
    let ascending = !matches!(order, WorksheetSort::Values { ascending: false });
    let matching_icons: HashSet<_> = match &order {
        WorksheetSort::Icon { set, index } => book
            .conditional_icons(sheet, key_column, range.first.0..=range.last.0)
            .filter_map(|(row, name, slot)| (name == set && slot == *index).then_some(row))
            .collect(),
        _ => HashSet::new(),
    };
    let mut rows = Vec::new();
    for row in range.first.0..=range.last.0 {
        let values: Vec<_> = columns
            .clone()
            .map(|column| reorder_value(book, sheet, row, column))
            .collect::<Result<_>>()?;
        ensure!(
            values
                .iter()
                .all(|value| !matches!(value, DraftValue::Formula(_))),
            "Sort requires a range of values without formulas."
        );
        let key = match order {
            WorksheetSort::Values { .. } => ValueKey::read(&values[key_index])?,
            WorksheetSort::Color { fill, rgb } => {
                let color = book
                    .resolved_cell_style(sheet, row, key_column)
                    .and_then(|style| if fill { style.fill } else { style.font.color });
                ValueKey::Boolean(color != Some(rgb))
            }
            WorksheetSort::Icon { .. } => ValueKey::Boolean(!matching_icons.contains(&row)),
        };
        rows.push((key, row, values));
    }
    rows.sort_by(|left, right| left.0.compare(&right.0, ascending));
    let mut changes = Vec::new();
    let mut styles = Vec::new();
    for (target, (_, source, values)) in (range.first.0..=range.last.0).zip(rows) {
        if target != source {
            for (column, value) in columns.clone().zip(values) {
                let style = book
                    .resolved_cell_style(sheet, source, column)
                    .cloned()
                    .unwrap_or_default();
                changes.push((target, column, value));
                styles.push((target, column, style));
            }
        }
    }
    Ok((changes, styles))
}

fn duplicate_edits(
    book: &WorkbookSession,
    sheet: usize,
    range: CellRange,
    has_headers: bool,
) -> Result<(CellBatch, CellStyles, usize)> {
    range.bounded()?;
    let first_row = range.first.0 + u32::from(has_headers);
    if first_row > range.last.0 {
        return Ok((Vec::new(), Vec::new(), 0));
    }
    let data = CellRange::new((first_row, range.first.1), range.last);
    validate_reorder_range(book, sheet, data)?;
    let columns = data.first.1..=data.last.1;
    let mut keys = HashSet::new();
    let mut changes = Vec::new();
    let mut styles = Vec::new();
    let mut target = first_row;
    for row in first_row..=data.last.0 {
        let mut values = Vec::new();
        let mut key = Vec::new();
        for column in columns.clone() {
            let value = reorder_value(book, sheet, row, column)?;
            key.push(ValueKey::read(&value)?);
            values.push(value);
        }
        if !keys.insert(key) {
            continue;
        }
        if row != target {
            for (column, value) in columns.clone().zip(values) {
                let style = book
                    .resolved_cell_style(sheet, row, column)
                    .cloned()
                    .unwrap_or_default();
                changes.push((target, column, value));
                styles.push((target, column, style));
            }
        }
        target += 1;
    }
    for row in target..=data.last.0 {
        for column in columns.clone() {
            let style = book
                .inherited_cell_style(sheet, column)
                .cloned()
                .unwrap_or_default();
            changes.push((row, column, DraftValue::Blank));
            styles.push((row, column, style));
        }
    }
    Ok((changes, styles, (data.last.0 + 1 - target) as usize))
}

fn split_edits(
    book: &WorkbookSession,
    sheet: usize,
    range: CellRange,
    delimiter: char,
) -> Result<(CellBatch, CellRange)> {
    range.bounded()?;
    ensure!(
        range.first.1 == range.last.1,
        "Select text in a single column."
    );
    let layout = book.sheet_layout(sheet);
    let column = range.first.1;
    let mut changes = Vec::new();
    let mut output = range;
    for (row, _) in range_positions(range) {
        let text = match workbook_value(book, sheet, (row, column))? {
            DraftValue::Text(text) => text,
            DraftValue::Blank => continue,
            _ => anyhow::bail!("Text to Columns requires text or blank cells."),
        };
        let fields = split_fields(&text, delimiter)?;
        if fields.len() < 2 {
            continue;
        }
        ensure!(
            fields.len() <= (GRID_COLUMNS - column) as usize
                && changes.len() + fields.len() <= MAX_CELLS,
            "The split result is too large for the worksheet or the command limit."
        );
        let last = column + fields.len() as u32 - 1;
        let output_row = CellRange::new((row, column), (row, last));
        ensure!(
            !output_row.intersects_merge(layout),
            "The split result would overlap merged cells."
        );
        ensure!(
            !book
                .sheet_tables(sheet)
                .any(|(_, table)| output_row.overlaps_merge(&table.range)),
            "Text to Columns requires a range outside worksheet tables."
        );
        for (destination, value) in (column..=last).zip(fields) {
            if destination != column {
                ensure!(
                    matches!(
                        workbook_value(book, sheet, (row, destination))?,
                        DraftValue::Blank
                    ),
                    "The split result would overwrite {}{}.",
                    column_label(destination),
                    row + 1
                );
            }
            let value = if value.is_empty() {
                DraftValue::Blank
            } else {
                DraftValue::Text(value)
            };
            changes.push((row, destination, value));
        }
        output.last.1 = output.last.1.max(last);
    }
    ensure!(
        !changes.is_empty(),
        "No delimiters were found in the selection."
    );
    output.bounded()?;
    Ok((changes, output))
}

fn split_fields(text: &str, delimiter: char) -> Result<Vec<String>> {
    let mut fields = Vec::new();
    let mut input = text.chars().peekable();
    loop {
        let mut field = String::new();
        if input.peek() == Some(&'"') {
            input.next();
            loop {
                match input.next() {
                    Some('"') if input.peek() == Some(&'"') => {
                        input.next();
                        field.push('"');
                    }
                    Some('"') => break,
                    Some(character) => field.push(character),
                    None => anyhow::bail!("A quoted field is missing its closing quote."),
                }
            }
            while input
                .peek()
                .is_some_and(|&character| character != delimiter && character.is_whitespace())
            {
                input.next();
            }
            ensure!(
                input.peek().is_none_or(|&character| character == delimiter),
                "A quoted field must end at a delimiter."
            );
        } else {
            while let Some(&character) = input.peek() {
                if character == delimiter {
                    break;
                }
                field.push(character);
                input.next();
            }
        }
        fields.push(field);
        if input.next().is_none() {
            return Ok(fields);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_to_columns_keeps_empty_fields_and_escaped_quotes() -> Result<()> {
        assert_eq!(
            split_fields("a,\"b,c\",\"d\"\"e\",,", ',')?,
            ["a", "b,c", "d\"e", "", ""],
        );
        assert!(split_fields("\"missing,end", ',').is_err());
        assert!(split_fields("\"ended\"extra,tail", ',').is_err());
        Ok(())
    }

    #[test]
    fn sort_uses_the_active_column_and_keeps_ties_and_blank_keys_stable() -> Result<()> {
        use skaf_sheets_engine::CellValue;

        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        for (row, label, key) in [
            (0, "First", Some("Pear")),
            (1, "Second", Some("apple")),
            (2, "Third", Some("Apple")),
            (3, "Fourth", None),
        ] {
            book.edit_cell(0, row, 0, CellValue::Text(label))?;
            if let Some(key) = key {
                book.edit_cell(0, row, 1, CellValue::Text(key))?;
            }
        }
        let mut style = book
            .resolved_cell_style(0, 1, 0)
            .cloned()
            .unwrap_or_default();
        style.font.bold = true;
        book.set_cell_styles(0, vec![(1, 0, style)])?;
        let range = CellRange::new((0, 0), (3, 1));
        let sort = |book: &mut WorkbookSession, ascending| -> Result<()> {
            let (edits, styles) =
                sort_edits(book, 0, range, 1, WorksheetSort::Values { ascending })?;
            book.apply(&cell_batch_edits(0, &edits).collect::<Result<Vec<_>>>()?)?;
            book.set_cell_styles(0, styles)?;
            Ok(())
        };
        let rows = |book: &WorkbookSession| -> Result<Vec<String>> {
            (0..=3)
                .map(|row| {
                    Ok(book
                        .cell(0, row, 0)?
                        .value
                        .ok_or_else(|| anyhow::anyhow!("Missing row"))?
                        .text)
                })
                .collect()
        };
        sort(&mut book, true)?;
        assert_eq!(rows(&book)?, ["Second", "Third", "First", "Fourth"]);
        assert!(book.resolved_cell_style(0, 0, 0).unwrap().font.bold);
        sort(&mut book, false)?;
        assert_eq!(rows(&book)?, ["First", "Second", "Third", "Fourth"]);
        assert!(book.resolved_cell_style(0, 1, 0).unwrap().font.bold);
        book.edit_cell(0, 1, 1, CellValue::Formula("1+1"))?;
        assert!(
            sort_edits(
                &book,
                0,
                range,
                1,
                WorksheetSort::Values { ascending: true }
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn sort_by_cell_or_font_color_keeps_matching_rows_in_order() -> Result<()> {
        use skaf_sheets_engine::CellValue;

        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        let color = 0x2356a1;
        for row in 0..=3 {
            book.edit_cell(0, row, 0, CellValue::Number(f64::from(row)))?;
            book.format_cells(0, (row, 1), (row, 1), |style| {
                if row % 2 == 1 {
                    style.fill = Some(color);
                }
                if row >= 2 {
                    style.font.color = Some(color);
                }
            })?;
        }
        let range = CellRange::new((0, 0), (3, 1));
        for (fill, expected) in [(true, ["1", "3", "0", "2"]), (false, ["2", "3", "0", "1"])] {
            let mut sorted = book.clone();
            let (edits, styles) = sort_edits(
                &book,
                0,
                range,
                1,
                WorksheetSort::Color { fill, rgb: color },
            )?;
            sorted.apply(&cell_batch_edits(0, &edits).collect::<Result<Vec<_>>>()?)?;
            sorted.set_cell_styles(0, styles)?;
            let mut actual = Vec::new();
            for row in 0..=3 {
                actual.push(sorted.grid_cell(0, row, 0)?.unwrap().text);
            }
            assert_eq!(actual, expected);
        }
        Ok(())
    }

    #[test]
    fn data_operations_plan_values_and_reject_overwrites() -> Result<()> {
        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        for (row, name) in [(0, "Name"), (1, "First"), (2, "FIRST"), (3, "Last")] {
            book.edit_cell(0, row, 0, skaf_sheets_engine::CellValue::Text(name))?;
        }
        let range = CellRange::new((0, 0), (3, 0));
        let (edits, _, removed) = duplicate_edits(&book, 0, range, true)?;
        assert_eq!(removed, 1);
        assert!(matches!(edits[0], (2, 0, DraftValue::Text(ref text)) if text == "Last"));
        assert!(matches!(edits[1], (3, 0, DraftValue::Blank)));

        book.edit_cell(0, 0, 0, skaf_sheets_engine::CellValue::Text("\"a,b\",c"))?;
        let source = CellRange::new((0, 0), (0, 0));
        let (edits, output) = split_edits(&book, 0, source, ',')?;
        assert_eq!(output.last, (0, 1));
        assert!(matches!(edits[0], (0, 0, DraftValue::Text(ref text)) if text == "a,b"));
        book.edit_cell(0, 0, 1, skaf_sheets_engine::CellValue::Text("Keep"))?;
        assert!(split_edits(&book, 0, source, ',').is_err());
        Ok(())
    }
}
