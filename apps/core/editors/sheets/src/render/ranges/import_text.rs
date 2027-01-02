//! Import local delimited records as values on a new worksheet.

use std::path::Path;

use gpui::{Context, PathPromptOptions, Window};
use skaf_sheets_engine::{CellEdit, CellValue, WorkbookSession};

use super::{MAX_CLIPBOARD_BYTES, OfficeView, clipboard_value, parse_delimited_records};
use crate::document::{Edits, GRID_COLUMNS, read_local};

impl OfficeView {
    pub(in crate::render) fn choose_sheet_text_import(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let revision = self.history.revision();
        let answer = desktop_shell::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Import text to a new worksheet".into()),
            },
            Some(("Delimited text", vec!["csv", "tsv", "tab"])),
        );
        cx.spawn_in(w, async move |editor, cx| {
            let result = answer.await;
            let _ = cx.update(|w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    let path = match result {
                        Ok(path) => path.and_then(|paths| paths.into_iter().next()),
                        Err(error) => {
                            view.set_sheet_error(error, cx);
                            return;
                        }
                    };
                    let Some(path) = path else {
                        return;
                    };
                    if view.history.revision() != revision
                        || view.busy()
                        || !view.allow_navigation(cx)
                    {
                        view.set_sheet_error(
                            anyhow::anyhow!("The workbook changed. Import the text file again."),
                            cx,
                        );
                        return;
                    }
                    let Some(mut book) = view.workbook_session().cloned() else {
                        return;
                    };
                    view.run(
                        w,
                        cx,
                        move || {
                            let (sheet, rows) = import_text(&mut book, &path)?;
                            Ok((book, sheet, rows))
                        },
                        |view, (book, sheet, rows), w, cx| {
                            if let Some(opened) = &mut view.opened {
                                let previous =
                                    std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                let weight = previous.snapshot_weight();
                                view.history.apply(previous, weight);
                                view.status = Some((false, format!("Imported {rows} rows.")));
                                view.go_to_range((sheet, 0, 0), (sheet, 0, 0), w, cx);
                                view.refresh_sheet_results(w, cx);
                            }
                        },
                    );
                });
            });
        })
        .detach();
    }
}

fn import_text(book: &mut WorkbookSession, path: &Path) -> anyhow::Result<(usize, usize)> {
    let delimiter = match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => ',',
        Some("tsv" | "tab") => '\t',
        _ => anyhow::bail!("Choose a CSV or tab-separated text file."),
    };
    let bytes = read_local(path, MAX_CLIPBOARD_BYTES as u64)?;
    let text = std::str::from_utf8(&bytes)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    anyhow::ensure!(!text.is_empty(), "The text file is empty.");
    let records = parse_delimited_records(text, delimiter)?;
    anyhow::ensure!(
        records.iter().all(|row| row.len() <= GRID_COLUMNS as usize),
        "The text file has more columns than fit in a worksheet."
    );
    let mut imported = book.clone();
    let sheet = imported.add_sheet()?;
    let cells: Vec<_> = records
        .iter()
        .enumerate()
        .flat_map(|(row, columns)| {
            columns
                .iter()
                .enumerate()
                .filter_map(move |(column, text)| {
                    let value = clipboard_value(text);
                    (value != CellValue::Blank).then_some(CellEdit {
                        sheet,
                        row: row as u32,
                        column: column as u32,
                        value,
                    })
                })
        })
        .collect();
    imported.edit_cells(&cells)?;
    *book = imported;
    Ok((sheet, records.len()))
}

#[test]
fn imports_csv_as_typed_values_and_keeps_formula_like_text_literal() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("data.csv");
    std::fs::write(
        &path,
        "\u{feff}Title,Units,Code\r\n\"Red, large\",12,001\r\n=1+2,TRUE,\"Has \"\"quotes\"\"\"\r\n",
    )?;
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    assert_eq!(import_text(&mut book, &path)?, (1, 3));
    let book = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(book.cell(1, 1, 0)?.value.unwrap().text, "Red, large");
    assert_eq!(
        book.cell(1, 1, 1)?.value.unwrap().kind,
        skaf_sheets_engine::CellKind::Number
    );
    assert_eq!(book.cell(1, 1, 2)?.value.unwrap().text, "001");
    let literal = book.cell(1, 2, 0)?;
    assert!(literal.formula.is_none());
    assert_eq!(literal.value.unwrap().text, "=1+2");
    assert_eq!(book.cell(1, 2, 2)?.value.unwrap().text, "Has \"quotes\"");
    Ok(())
}
