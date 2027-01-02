use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::{
    WindowExt as _,
    input::{Textarea, TextareaState},
};
use skaf_sheets_engine::{CellEdit, CellValue, WorkbookSession};

use super::OfficeView;
use crate::document::{Edits, address, column_label};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Summary {
    Sum,
    Average,
    Count,
}

impl Summary {
    fn formula(self) -> &'static str {
        match self {
            Self::Sum => "SUM",
            Self::Average => "AVERAGE",
            Self::Count => "COUNT",
        }
    }
}

type Source = (usize, (u32, u32), (u32, u32));

impl OfficeView {
    pub(super) fn open_sheet_consolidation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let first = qualified_range(&book.sheet_names()[self.index], range.first, range.last);
        let sources = cx.new(|cx| TextareaState::new(w, cx).default_value(first));
        let summary = Rc::new(Cell::new(Summary::Sum));
        let revision = self.history.revision();
        let sheet = self.index;
        let view = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let body = ui::col().gap_3().child("Enter one range per line. Ranges must have the same size. The summary goes on a new sheet and stays linked to these ranges.")
                .child(Textarea::new(&sources).aria_label("Source ranges").h(px(104.)))
                .child(ui::row().gap_2().children([
                    (Summary::Sum, "Sum"), (Summary::Average, "Average"), (Summary::Count, "Count"),
                ].map(|(value, label)| {
                    let choice = summary.clone();
                    let selected = choice.get() == value;
                    ui::action_button(label, label, move |_, w, _| { choice.set(value); w.refresh(); })
                        .outline().selected(selected).labeled("", label)
                })));
            let apply = {
                let (sources, summary, view) = (sources.clone(), summary.clone(), view.clone());
                move |w: &mut Window, cx: &mut App| {
                    let text = sources.read(cx).value().to_string();
                    let summary = summary.get();
                    let _ = view.update(cx, |view, cx| {
                        if view.index != sheet || view.history.revision() != revision || !view.allow_navigation(cx) {
                            view.set_sheet_error(anyhow::anyhow!("The workbook changed. Open Consolidate again."), cx);
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else { return; };
                        view.run(w, cx, move || Ok((consolidate(&mut book, sheet, &text, summary)?, book)),
                            |view, (sheet, book), w, cx| {
                                if let Some(opened) = &mut view.opened {
                                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = previous.snapshot_weight();
                                    view.history.apply(previous, weight);
                                    view.go_to_range((sheet, 0, 0), (sheet, 0, 0), w, cx);
                                    view.refresh_sheet_results(w, cx);
                                }
                            });
                    });
                    true
                }
            };
            let apply_button = ui::action_button("sheets-consolidate-apply", "Consolidate", {
                let apply = apply.clone();
                move |_, w, cx| { if apply(w, cx) { w.close_dialog(cx); } }
            }).primary().labeled("", "Consolidate");
            ui::dialog::form(dialog, "sheets-consolidate", "Consolidate", body, apply_button, ui::palette(app))
                .width(px(475.)).on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

fn qualified_range(
    name: &str,
    (start_row, start_col): (u32, u32),
    (end_row, end_col): (u32, u32),
) -> String {
    format!(
        "'{}'!{}{}:{}{}",
        name.replace('\'', "''"),
        column_label(start_col),
        start_row + 1,
        column_label(end_col),
        end_row + 1
    )
}

fn parse_source(book: &WorkbookSession, current: usize, line: &str) -> Option<Source> {
    let (sheet, range) = if let Some((name, label)) = line.rsplit_once('!') {
        let name = name
            .strip_prefix('\'')
            .and_then(|text| text.strip_suffix('\''))
            .map_or_else(|| name.to_owned(), |name| name.replace("''", "'"));
        (
            book.sheet_names()
                .iter()
                .position(|sheet| sheet.eq_ignore_ascii_case(&name))?,
            label,
        )
    } else {
        (current, line)
    };
    let (first, last) = range.split_once(':').unwrap_or((range, range));
    let (first, last) = (address(first.trim())?, address(last.trim())?);
    if first.0 > last.0 || first.1 > last.1 || !book.has_cell_grid(sheet) {
        return None;
    }
    Some((sheet, first, last))
}

fn consolidate(
    book: &mut WorkbookSession,
    sheet: usize,
    input: &str,
    summary: Summary,
) -> anyhow::Result<usize> {
    let sources = input
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(17)
        .map(|line| {
            parse_source(book, sheet, line)
                .ok_or_else(|| anyhow::anyhow!("Invalid worksheet range: {line}"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(
        (2..=16).contains(&sources.len()),
        "Enter two to sixteen source ranges."
    );
    let (height, width) = (
        sources[0].2.0 - sources[0].1.0 + 1,
        sources[0].2.1 - sources[0].1.1 + 1,
    );
    anyhow::ensure!(
        u64::from(height) * u64::from(width) <= 4096,
        "Use up to 4,096 output cells."
    );
    anyhow::ensure!(sources.iter().all(|(_, first, last)| last.0 - first.0 + 1 == height && last.1 - first.1 + 1 == width),
        "All source ranges must have the same number of rows and columns.");
    let mut qualified = Vec::new();
    for (source, first, _) in sources {
        qualified.push((
            format!("'{}'!", book.sheet_names()[source].replace('\'', "''")),
            first,
        ));
    }
    let mut formulas = Vec::new();
    for r in 0..height {
        for c in 0..width {
            let references = qualified
                .iter()
                .map(|(name, (row, col))| {
                    format!("{name}${}${}", column_label(col + c), row + r + 1)
                })
                .collect::<Vec<_>>()
                .join(",");
            let formula = if summary == Summary::Average {
                format!("IF(COUNT({references})=0,\"\",AVERAGE({references}))")
            } else {
                format!("{}({references})", summary.formula())
            };
            formulas.push((r, c, formula));
        }
    }
    let mut draft = book.clone();
    let output = draft.add_sheet()?;
    let cells = formulas
        .iter()
        .map(|(row, column, formula)| CellEdit {
            sheet: output,
            row: *row,
            column: *column,
            value: CellValue::Formula(formula),
        })
        .collect::<Vec<_>>();
    draft.edit_cells(&cells)?;
    *book = draft;
    Ok(output)
}

#[test]
fn consolidates_two_worksheets_with_live_links_and_keeps_sources() -> anyhow::Result<()> {
    use skaf_sheets_engine::new_workbook;
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    let second = book.add_sheet()?;
    book.rename_sheet(second, "West's Sales")?;
    book.set_cell(0, 0, 0, CellValue::Number(10.))?;
    book.set_cell(second, 0, 0, CellValue::Number(25.))?;
    let summary = consolidate(&mut book, 0, "Sheet1!A1\n'West''s Sales'!A1", Summary::Sum)?;
    let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(book.cell(summary, 0, 0)?.value.unwrap().text, "35");
    book.set_cell(0, 0, 0, CellValue::Number(20.))?;
    assert_eq!(book.cell(summary, 0, 0)?.value.unwrap().text, "45");
    assert_eq!(book.cell(second, 0, 0)?.value.unwrap().text, "25");
    Ok(())
}
