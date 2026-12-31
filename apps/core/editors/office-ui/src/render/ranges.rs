//! Range selection, plain-text spreadsheet clipboard exchange, and atomic edits.
use anyhow::{Result, ensure};
use gpui::{ClipboardItem, Context, Window};
use skaf_sheets_engine::{CellMerge, CellState, CellValue, MergeMode, WorkbookSession, translate_formula};

use crate::{
    OfficeView,
    document::{CellKind, DraftValue, Edits, GRID_COLUMNS, GRID_ROWS, Target, column_label},
};

const MAX_CELLS: usize = 16_384;
const MAX_CLIPBOARD_BYTES: usize = 8 << 20;

pub(super) type Position = (u32, u32);

#[derive(Clone, Copy)]
pub(super) enum FillDirection {
    Up,
    Down,
    Left,
    Right,
}

impl FillDirection {
    pub(super) fn fits(self, range: CellRange) -> bool {
        match self {
            Self::Up | Self::Down => range.first.0 < range.last.0,
            Self::Left | Self::Right => range.first.1 < range.last.1,
        }
    }

    fn source_band(self, range: CellRange) -> CellRange {
        match self {
            Self::Up => CellRange::new((range.last.0, range.first.1), range.last),
            Self::Down => CellRange::new(range.first, (range.first.0, range.last.1)),
            Self::Left => CellRange::new((range.first.0, range.last.1), range.last),
            Self::Right => CellRange::new(range.first, (range.last.0, range.first.1)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellRange {
    pub(crate) first: Position,
    pub(crate) last: Position,
}

impl CellRange {
    pub(super) fn new(anchor: Position, end: Position) -> Self {
        Self {
            first: (anchor.0.min(end.0), anchor.1.min(end.1)),
            last: (anchor.0.max(end.0), anchor.1.max(end.1)),
        }
    }

    pub(super) fn dimensions(self) -> (u32, u32) {
        (
            self.last.0 - self.first.0 + 1,
            self.last.1 - self.first.1 + 1,
        )
    }

    fn bounded(self) -> Result<()> {
        let (rows, columns) = self.dimensions();
        ensure!(
            u64::from(rows) * u64::from(columns) <= MAX_CELLS as u64,
            "Choose a range with at most {MAX_CELLS} cells.",
        );
        Ok(())
    }

    pub(super) fn contains(self, (row, column): Position) -> bool {
        (self.first.0..=self.last.0).contains(&row)
            && (self.first.1..=self.last.1).contains(&column)
    }

    pub(super) fn merge(self) -> CellMerge {
        CellMerge {
            first_row: self.first.0,
            first_col: self.first.1,
            last_row: self.last.0,
            last_col: self.last.1,
        }
    }
}

impl OfficeView {
    pub(crate) fn selected_range(&self) -> Option<CellRange> {
        let Target::Cell(_, row, column) = self.selection? else {
            return None;
        };
        let anchor = (row, column);
        Some(CellRange::new(
            anchor,
            self.sheets.grid.selection_end().unwrap_or(anchor),
        ))
    }

    pub(super) fn selected_merge(&self) -> Option<CellMerge> {
        let range = self.selected_range()?;
        let layout = self.workbook_session()?.sheet_layout(self.index)?;
        let merge = layout.merge_at(range.first.0, range.first.1)?;
        (range.first == (merge.first_row, merge.first_col)
            && (range.first == range.last || range.last == (merge.last_row, merge.last_col)))
            .then_some(merge)
    }

    pub(super) fn edit_cell_merges(&mut self, mode: Option<MergeMode>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        let (Some(range), Some(mut book)) = (self.selected_range(), self.workbook_session().cloned()) else {
            return;
        };
        let sheet = self.index;
        self.sheets.grid.focus(w, cx);
        self.run(w, cx, move || {
            match mode {
                Some(mode) => book.merge_cells(sheet, range.merge(), mode)?,
                None => book.unmerge_selection(sheet, range.merge())?,
            }
            Ok(book)
        }, move |view, book, w, cx| {
            if let Some(opened) = &mut view.opened {
                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                let weight = previous.snapshot_weight();
                view.history.apply(previous, weight);
                view.select(Target::Cell(sheet, range.first.0, range.first.1), w, cx);
                if mode == Some(MergeMode::Across) || mode.is_none() && range.first != range.last {
                    view.sheets.grid.set_selection_end(Some(range.last));
                }
                view.refresh_sheet_results(w, cx);
            }
        });
    }

    pub(super) fn auto_sum(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let range = self.trim_full_axis_range(range);
        match auto_sum_edits(book, self.index, range) {
            Ok((edits, selection)) => self.apply_cell_batch(edits, selection, w, cx),
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(super) fn validate_auto_sum(&self, range: CellRange) -> Result<()> {
        let book = self.workbook_session().ok_or_else(|| anyhow::anyhow!("Open a worksheet first."))?;
        auto_sum_edits(book, self.index, self.trim_full_axis_range(range)).map(|_| ())
    }

    pub(crate) fn copy_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let range = self.trim_full_axis_range(range);
        let result = (|| {
            range.bounded()?;
            let Some(book) = self.workbook_session() else {
                return Ok::<_, anyhow::Error>(String::new());
            };
            let mut text = String::new();
            for row in range.first.0..=range.last.0 {
                if row > range.first.0 {
                    text.push('\n');
                }
                for column in range.first.1..=range.last.1 {
                    if column > range.first.1 {
                        text.push('\t');
                    }
                    if let Some(cell) = book.grid_cell(self.index, row, column)? {
                        write_field(&mut text, &cell.text, range.first == range.last);
                    }
                    ensure!(
                        text.len() <= MAX_CLIPBOARD_BYTES,
                        "The copied cells contain too much text."
                    );
                }
            }
            Ok(text)
        })();
        match result {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(crate) fn paste_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) || !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let result = parse_tsv(&text).and_then(|rows| paste_edits(range.first, rows));
        match result {
            Ok((edits, last)) => {
                self.apply_cell_batch(edits, CellRange::new(range.first, last), w, cx)
            }
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(crate) fn clear_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) || !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let range = self.trim_full_axis_range(range);
        if let Err(error) = range.bounded() {
            self.set_sheet_error(error, cx);
            return;
        }
        let edits = (range.first.0..=range.last.0)
            .flat_map(|row| {
                (range.first.1..=range.last.1).map(move |column| (row, column, DraftValue::Blank))
            })
            .collect();
        self.apply_cell_batch(edits, range, w, cx);
    }

    pub(super) fn fill_cells(
        &mut self,
        direction: FillDirection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.selected_range() else {
            return;
        };
        if !direction.fits(range) {
            return;
        }
        self.fill_from_selection(direction.source_band(range), range, direction, w, cx);
    }

    pub(super) fn fill_from_selection(
        &mut self,
        source: CellRange,
        expanded: CellRange,
        direction: FillDirection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(book) = self.workbook_session() else {
            return;
        };
        match fill_edits(book, self.index, source, expanded, direction) {
            Ok(edits) if !edits.is_empty() => self.apply_cell_batch(edits, expanded, w, cx),
            Ok(_) => {}
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    fn trim_full_axis_range(&self, range: CellRange) -> CellRange {
        let full_row = range.first.1 == 0 && range.last.1 == GRID_COLUMNS - 1;
        let full_col = range.first.0 == 0 && range.last.0 == GRID_ROWS - 1;
        if !full_row && !full_col {
            return range;
        }
        let Some(book) = self.workbook_session() else {
            return range;
        };
        let Ok(extents) = book.row_extents(self.index) else {
            return range;
        };
        let max_row = extents.keys().next_back().copied().unwrap_or(0);
        let max_col = extents.values().copied().max().unwrap_or(0);
        let last_row = if full_col {
            max_row.max(range.first.0)
        } else {
            range.last.0
        };
        let last_col = if full_row {
            max_col.max(range.first.1)
        } else {
            range.last.1
        };
        CellRange::new(range.first, (last_row, last_col))
    }

    fn set_sheet_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status = Some((true, error.to_string()));
        cx.notify();
    }

    fn apply_cell_batch(
        &mut self,
        changes: Vec<(u32, u32, DraftValue)>,
        selection: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        let sheet = self.index;
        self.run(
            w,
            cx,
            move || {
                let mut book = book;
                let edits = changes
                    .iter()
                    .map(|(row, column, value)| {
                        Ok(skaf_sheets_engine::CellEdit {
                            sheet,
                            row: *row,
                            column: *column,
                            value: value.cell_value()?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                book.edit_cells(&edits)?;
                Ok(book)
            },
            move |view, book, w, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    // Keep the active cell when it is a corner of the result.
                    // Refresh the previous cell first so change tracking never treats
                    // the batch's result as a pending toolbar or formula-bar edit.
                    view.refresh_input(w, cx);
                    if !view.selection.is_some_and(|target| {
                        matches!(target, Target::Cell(_, row, column)
                    if (row == selection.first.0 || row == selection.last.0)
                    && (column == selection.first.1 || column == selection.last.1))
                    }) {
                        view.select(
                            Target::Cell(sheet, selection.first.0, selection.first.1),
                            w,
                            cx,
                        );
                    }
                    if let Some(Target::Cell(_, row, column)) = view.selection {
                        let opposite = (
                            if row == selection.first.0 {
                                selection.last.0
                            } else {
                                selection.first.0
                            },
                            if column == selection.first.1 {
                                selection.last.1
                            } else {
                                selection.first.1
                            },
                        );
                        view.sheets.grid.set_selection_end(Some(opposite));
                    }
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}

type RangeEdits = Vec<(u32, u32, DraftValue)>;

fn auto_sum_edits(book: &WorkbookSession, sheet: usize, range: CellRange) -> Result<(RangeEdits, CellRange)> {
    range.bounded()?;
    let blank = |(row, column)| Ok::<_, anyhow::Error>(book.cell(sheet, row, column)?.state == CellState::Blank);
    let numeric = |(row, column)| Ok::<_, anyhow::Error>(book.cell(sheet, row, column)?.value
        .is_some_and(|value| value.kind == CellKind::Number));
    let mut edits = Vec::new();
    let address = |(row, column): Position| format!("{}{}", column_label(column), row + 1);
    let mut append = |destination: Position, first, last| -> Result<()> {
        ensure!(destination.0 < GRID_ROWS && destination.1 < GRID_COLUMNS, "There is no room for a total in this direction.");
        ensure!(book.can_edit_cell(sheet, destination.0, destination.1) && blank(destination)?,
            "AutoSum needs {} to be empty and editable.", address(destination));
        let formula = format!("SUM({}:{})", address(first), address(last));
        edits.push((destination.0, destination.1, DraftValue::Formula(formula)));
        Ok(())
    };
    let ((r1, c1), (r2, c2)) = (range.first, range.last);
    if range.first == range.last {
        ensure!(blank(range.first)?, "{} already has a value. Select an empty cell for the total or select a range to sum.", address(range.first));
        for vertical in [true, false] {
            let end = if vertical { r1 } else { c1 };
            let position = |index| if vertical { (index, c1) } else { (r1, index) };
            let mut start = end;
            while start > 0 && numeric(position(start - 1))? {
                start -= 1;
                ensure!(end - start <= MAX_CELLS as u32, "Select a smaller range to sum.");
            }
            if start < end {
                append(range.first, position(start), position(end - 1))?;
                break;
            }
        }
    } else if r1 == r2 {
        let destination = if blank((r1, c2))? { c2 } else { c2 + 1 };
        for column in c1..destination {
            if numeric((r1, column))? {
                append((r1, destination), range.first, (r1, destination - 1))?;
                break;
            }
        }
    } else {
        let mut destination = r2;
        for column in c1..=c2 {
            if !blank((r2, column))? {
                destination += 1;
                break;
            }
        }
        for column in c1..=c2 {
            for row in r1..destination {
                if numeric((row, column))? {
                    append((destination, column), (r1, column), (destination - 1, column))?;
                    break;
                }
            }
        }
    }
    let (Some(&(first_row, first_column, _)), Some(&(last_row, last_column, _))) = (edits.first(), edits.last()) else {
        anyhow::bail!("Select numeric cells or an empty cell directly below or to their right.");
    };
    Ok((edits, CellRange::new((first_row, first_column), (last_row, last_column))))
}

#[test]
fn autosum_uses_adjacent_numbers_or_a_selected_range_without_overwriting() -> Result<()> {
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, column, value) in [(0, 0, 4.), (1, 0, 9.), (0, 1, 12.), (1, 1, 6.)] {
        book.edit_cell(0, row, column, CellValue::Number(value))?;
    }
    let planned = |first, last| auto_sum_edits(&book, 0, CellRange::new(first, last));
    assert!(matches!(&planned((2, 0), (2, 0))?.0[..], [(2, 0, DraftValue::Formula(s))] if s == "SUM(A1:A2)"));
    assert!(matches!(&planned((0, 2), (0, 2))?.0[..], [(0, 2, DraftValue::Formula(s))] if s == "SUM(A1:B1)"));
    assert!(matches!(&planned((0, 0), (0, 1))?.0[..], [(0, 2, DraftValue::Formula(s))] if s == "SUM(A1:B1)"));
    assert!(matches!(&planned((0, 0), (2, 1))?.0[..],
        [(2, 0, DraftValue::Formula(a)), (2, 1, DraftValue::Formula(b))]
            if a == "SUM(A1:A2)" && b == "SUM(B1:B2)"));
    book.edit_cell(0, 2, 1, CellValue::Text("Occupied"))?;
    assert!(auto_sum_edits(&book, 0, CellRange::new((0, 0), (1, 1))).is_err());
    assert_eq!(book.cell(0, 2, 1)?.value.unwrap().text, "Occupied");
    Ok(())
}

fn fill_edits(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    expanded: CellRange,
    direction: FillDirection,
) -> Result<Vec<(u32, u32, DraftValue)>> {
    expanded.bounded()?;
    let read_source = |(row, col)| {
        let info = book.cell(sheet, row, col)?;
        if let Some(formula) = info.formula {
            return Ok(DraftValue::Formula(formula));
        }
        ensure!(
            info.state != CellState::Error,
            "A cell containing a saved error cannot be filled."
        );
        info.value.map_or(Ok(DraftValue::Blank), |cell| {
            if cell.kind == CellKind::Text {
                Ok(DraftValue::Text(cell.text))
            } else {
                DraftValue::parse(cell.text, cell.kind)
            }
        })
    };
    let vertical = matches!(direction, FillDirection::Up | FillDirection::Down);
    let (source_first, source_last, lines) = if vertical {
        (
            source.first.0,
            source.last.0,
            source.first.1..=source.last.1,
        )
    } else {
        (
            source.first.1,
            source.last.1,
            source.first.0..=source.last.0,
        )
    };
    let destinations = match direction {
        FillDirection::Up => expanded.first.0..source_first,
        FillDirection::Down => source_last + 1..expanded.last.0 + 1,
        FillDirection::Left => expanded.first.1..source_first,
        FillDirection::Right => source_last + 1..expanded.last.1 + 1,
    };
    let position = |line, offset| {
        if vertical {
            (offset, line)
        } else {
            (line, offset)
        }
    };
    let period = i64::from(source_last - source_first + 1);
    let mut edits = Vec::new();
    let mut remaining = MAX_CLIPBOARD_BYTES;
    for line in lines {
        for destination in destinations.clone() {
            let offset = (i64::from(destination) - i64::from(source_first)).rem_euclid(period);
            let from = position(line, source_first + offset as u32);
            let to = position(line, destination);
            let value = match read_source(from)? {
                DraftValue::Formula(formula) => {
                    DraftValue::Formula(translate_formula(&formula, from, to)?)
                }
                value => value,
            };
            remaining = remaining
                .checked_sub(value.weight())
                .ok_or_else(|| anyhow::anyhow!("Select a smaller range to fill."))?;
            edits.push((to.0, to.1, value));
        }
    }
    Ok(edits)
}

fn write_field(text: &mut String, value: &str, single: bool) {
    if value.contains(['\t', '\r', '\n', '"']) || (single && value.is_empty()) {
        text.push('"');
        for ch in value.chars() {
            text.push(ch);
            if ch == '"' {
                text.push(ch);
            }
        }
        text.push('"');
    } else {
        text.push_str(value);
    }
}

/// Parse the tab-separated records used by spreadsheet clipboards. Quotes at
/// the start of a field enclose tabs, newlines and doubled quotes.
fn parse_tsv(text: &str) -> Result<Vec<Vec<String>>> {
    ensure!(
        text.len() <= MAX_CLIPBOARD_BYTES,
        "The clipboard contains too much text."
    );
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut chars = text.chars().peekable();
    let mut count = 0;
    loop {
        let mut value = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next() {
                    Some('"') if chars.next_if_eq(&'"').is_none() => break,
                    Some(ch) => value.push(ch),
                    None => anyhow::bail!("A quoted clipboard cell is incomplete."),
                }
            }
            ensure!(
                chars
                    .peek()
                    .is_none_or(|ch| matches!(ch, '\t' | '\r' | '\n')),
                "Unexpected text after a quoted clipboard cell."
            );
        } else {
            while let Some(ch) = chars.next_if(|ch| !matches!(ch, '\t' | '\r' | '\n')) {
                value.push(ch);
            }
        }
        count += 1;
        ensure!(
            count <= MAX_CELLS,
            "Paste at most {MAX_CELLS} cells at a time."
        );
        row.push(value);
        match chars.next() {
            Some('\t') => continue,
            Some(separator @ ('\r' | '\n')) => {
                if separator == '\r' {
                    chars.next_if_eq(&'\n');
                }
                rows.push(std::mem::take(&mut row));
                if chars.peek().is_none() {
                    break;
                }
            }
            None => {
                rows.push(row);
                break;
            }
            _ => anyhow::bail!("Invalid worksheet clipboard data."),
        }
    }
    Ok(rows)
}

type CellBatch = Vec<(u32, u32, DraftValue)>;

fn paste_edits(start: Position, rows: Vec<Vec<String>>) -> Result<(CellBatch, Position)> {
    let height = rows.len() as u32;
    let width = rows.iter().map(Vec::len).max().unwrap_or_default() as u32;
    ensure!(
        height > 0 && width > 0 && start.0 + height <= GRID_ROWS && start.1 + width <= GRID_COLUMNS,
        "The pasted cells do not fit on this worksheet."
    );
    let mut edits = Vec::new();
    for (r, row) in rows.into_iter().enumerate() {
        for (c, value) in row.into_iter().enumerate() {
            edits.push((
                start.0 + r as u32,
                start.1 + c as u32,
                DraftValue::from_cell(clipboard_value(&value)),
            ));
        }
    }
    Ok((edits, (start.0 + height - 1, start.1 + width - 1)))
}

fn clipboard_value(text: &str) -> CellValue<'_> {
    match text {
        "" => CellValue::Blank,
        "TRUE" => CellValue::Boolean(true),
        "FALSE" => CellValue::Boolean(false),
        _ => {
            // Do not turn identifiers such as 001234 or long account numbers
            // into lossy floating-point values on paste.
            let digits = text.trim_start_matches(['+', '-']);
            let leading_zeros =
                digits.starts_with('0') && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
            let digit_count = digits
                .bytes()
                .take_while(|ch| !matches!(ch, b'e' | b'E'))
                .filter(u8::is_ascii_digit)
                .count();
            if !leading_zeros
                && digit_count <= 15
                && let Ok(number) = text.parse::<f64>()
                && number.is_finite()
            {
                CellValue::Number(number)
            } else {
                CellValue::Text(text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill_from_first_band(
        book: &WorkbookSession,
        range: CellRange,
        direction: FillDirection,
    ) -> Vec<(u32, u32, DraftValue)> {
        fill_edits(book, 0, direction.source_band(range), range, direction).unwrap()
    }

    #[test]
    fn clipboard_preserves_quoted_cells_empty_columns_and_crlf() {
        let rows = parse_tsv("a\t\"b\nline\"\t\r\n\"a\"\"b\"\t001\t100\r\n").unwrap();
        assert_eq!(rows, [["a", "b\nline", ""], ["a\"b", "001", "100"]]);
        let (edits, end) = paste_edits((3, 2), rows).unwrap();
        assert_eq!(end, (4, 4));
        assert!(matches!(&edits[4].2, DraftValue::Text(value) if value == "001"));
        assert!(matches!(edits[5].2, DraftValue::Number(100.)));
        assert!(
            paste_edits(
                (GRID_ROWS - 1, GRID_COLUMNS - 1),
                vec![vec!["x".into(), "y".into()]]
            )
            .is_err()
        );
    }

    #[test]
    fn fill_uses_typed_values_from_the_first_row_or_column() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        book.set_cell(0, 0, 0, CellValue::Number(12.)).unwrap();
        book.set_cell(0, 0, 1, CellValue::Text("001")).unwrap();
        book.set_cell(0, 1, 0, CellValue::Boolean(true)).unwrap();
        let range = CellRange::new((0, 0), (1, 1));
        let down = fill_from_first_band(&book, range, FillDirection::Down);
        assert!(
            matches!(down.as_slice(), [(1, 0, DraftValue::Number(12.)), (1, 1, DraftValue::Text(value))] if value == "001")
        );
        let right = fill_from_first_band(&book, range, FillDirection::Right);
        assert!(matches!(
            right.as_slice(),
            [
                (0, 1, DraftValue::Number(12.)),
                (1, 1, DraftValue::Boolean(true))
            ]
        ));
    }

    #[test]
    fn fill_down_and_right_translate_formulas_and_recalculate_the_destination() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        let other = book.add_sheet().unwrap();
        let other_name = book.sheet_names()[other].clone();
        for (sheet, row, column, value) in [
            (0, 0, 0, 10.),
            (0, 1, 0, 2.),
            (0, 2, 0, 3.),
            (0, 0, 1, 20.),
            (other, 1, 0, 4.),
            (other, 2, 0, 5.),
            (other, 1, 1, 6.),
        ] {
            book.set_cell(sheet, row, column, CellValue::Number(value))
                .unwrap();
        }
        let source = format!("A2+$A2+A$1+$A$1+'{other_name}'!A2+SUM(A1:A2)");
        book.edit_cell(0, 1, 1, CellValue::Formula(&source))
            .unwrap();

        let down = fill_from_first_band(&book, CellRange::new((1, 1), (2, 1)), FillDirection::Down);
        let right =
            fill_from_first_band(&book, CellRange::new((1, 1), (1, 2)), FillDirection::Right);
        for (row, column, draft) in down.into_iter().chain(right) {
            book.edit_cell(0, row, column, draft.cell_value().unwrap())
                .unwrap();
        }
        let book = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
        for (row, column, expected, result) in [
            (
                2,
                1,
                format!("A3+$A3+A$1+$A$1+'{other_name}'!A3+SUM(A2:A3)"),
                "36",
            ),
            (
                1,
                2,
                format!("B2+$A2+B$1+$A$1+'{other_name}'!B2+SUM(B1:B2)"),
                "138",
            ),
        ] {
            let cell = book.cell(0, row, column).unwrap();
            assert_eq!(cell.formula.as_deref(), Some(expected.as_str()));
            assert_eq!(cell.value.unwrap().text, result);
        }
    }

    #[test]
    fn fill_writes_reference_errors_when_the_copy_crosses_the_grid_edge() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        let other = book.add_sheet().unwrap();
        let other_name = book.sheet_names()[other].clone();
        for (row, source, expected, result) in [
            (0, "XFD1".to_owned(), "#REF!".to_owned(), "#REF!"),
            (
                1,
                format!("SUM('{other_name}'!XFC1:XFD1)"),
                format!("SUM('{other_name}'!XFD1:#REF!)"),
                "#REF!",
            ),
            (
                2,
                "SUM(XFD1:XFC1)".to_owned(),
                "SUM(#REF!:XFD1)".to_owned(),
                "#REF!",
            ),
        ] {
            book.edit_cell(0, row, 0, CellValue::Formula(&source))
                .unwrap();
            let edits = fill_from_first_band(
                &book,
                CellRange::new((row, 0), (row, 1)),
                FillDirection::Right,
            );
            let [(r, col, draft)] = edits.as_slice() else {
                panic!("Expected one filled cell");
            };
            book.edit_cell(0, *r, *col, draft.cell_value().unwrap())
                .unwrap();
            let cell = book.cell(0, row, 1).unwrap();
            assert_eq!(cell.formula.as_deref(), Some(expected.as_str()));
            assert_eq!(
                cell.value.map(|cell| cell.text).as_deref(),
                Some(result),
                "{expected}"
            );
        }
    }

    #[test]
    fn fill_handle_repeats_the_source_band_without_overwriting_it() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        book.edit_cell(0, 2, 2, CellValue::Formula("B3+1")).unwrap();
        book.edit_cell(0, 3, 2, CellValue::Formula("B4+2")).unwrap();
        let vertical = CellRange::new((2, 2), (3, 2));
        let down = fill_edits(
            &book,
            0,
            vertical,
            CellRange::new((2, 2), (5, 2)),
            FillDirection::Down,
        )
        .unwrap();
        assert!(matches!(
            &down[..],
            [(4, 2, DraftValue::Formula(first)), (5, 2, DraftValue::Formula(second))]
                if first == "B5+1" && second == "B6+2"
        ));
        let up = fill_edits(
            &book,
            0,
            vertical,
            CellRange::new((1, 2), (3, 2)),
            FillDirection::Up,
        )
        .unwrap();
        assert!(matches!(
            &up[..],
            [(1, 2, DraftValue::Formula(formula))] if formula == "B2+2"
        ));

        book.edit_cell(0, 2, 3, CellValue::Formula("D2+3")).unwrap();
        let left = fill_edits(
            &book,
            0,
            CellRange::new((2, 2), (2, 3)),
            CellRange::new((2, 1), (2, 3)),
            FillDirection::Left,
        )
        .unwrap();
        assert!(matches!(
            &left[..],
            [(2, 1, DraftValue::Formula(formula))] if formula == "B2+3"
        ));
    }

    #[gpui::test]
    fn worksheet_pastes_copies_and_undoes_a_rectangle(cx: &mut gpui::TestAppContext) {
        use crate::Root;
        use gpui::{AppContext as _, Modifiers, MouseButton, VisualTestContext, px, size};

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(None, w, cx);
                view.show_inspector = true;
                view
            });
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(
                "1\tTRUE\r\nhello\t001".to_owned(),
            ));
            editor.update(cx, |book, cx| {
                book.select(Target::Cell(0, 1, 1), w, cx);
            });
            w.draw(cx).clear(cx);
        });
        let paste = view.debug_bounds("sheets-tools-edit-clipboard").unwrap();
        view.simulate_click(paste.center(), Modifiers::default());
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                assert_eq!(book.selected_range().unwrap().dimensions(), (2, 2));
                assert_eq!(
                    book.value(Target::Cell(0, 1, 1)).unwrap().kind,
                    crate::CellKind::Number
                );
                assert_eq!(book.value(Target::Cell(0, 2, 2)).unwrap().text, "001");
                book.sheets.grid.set_selection_end(None);
                cx.notify();
            });
            w.draw(cx).clear(cx);
        });
        let first = view.debug_bounds("sheet-cell-B2").unwrap().center();
        let last = view.debug_bounds("sheet-cell-C3").unwrap().center();
        view.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        view.simulate_event(gpui::MouseMoveEvent {
            position: last,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        view.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        let copy = view.debug_bounds("sheets-tools-edit-copy").unwrap();
        view.simulate_click(copy.center(), Modifiers::default());
        view.update(|w, cx| {
            assert_eq!(
                editor.read(cx).selected_range().unwrap().dimensions(),
                (2, 2)
            );
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("1\tTRUE\nhello\t001")
            );
            editor.update(cx, |book, cx| book.step_history(false, w, cx));
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let book = editor.read(cx);
            for (row, column) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
                assert!(book.value(Target::Cell(0, row, column)).is_none());
            }
        });
    }
}
