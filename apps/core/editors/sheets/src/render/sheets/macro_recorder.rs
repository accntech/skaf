//! Native worksheet macros record a bounded sequence of typed edits.

use std::{cell::Cell, rc::Rc};

use anyhow::{Result, anyhow, ensure};
use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use serde::{Deserialize, Serialize};
use skaf_sheets_engine::{CellEdit, CellValue, MergeMode, WorkbookSession};
use ui::{action_button, col};

use super::{OfficeView, SheetTool};
use crate::{
    document::{DraftValue, Edits, GRID_COLUMNS, GRID_ROWS, Target, column_label},
    render::{SheetRepeat, ranges::CellRange},
};

const MAX_MACROS: usize = 12;
const MAX_STEPS: usize = 128;
const MAX_BYTES: usize = 1 << 20;
const MAX_CELLS: u64 = 16_384;

type Position = (u32, u32);

#[derive(Default)]
pub(super) struct MacroRecorder {
    relative: bool,
    active: Option<Recording>,
}

struct Recording {
    origin: Position,
    sheet: String,
    revision: u64,
    expected_revision: u64,
    steps: Vec<MacroStep>,
    bytes: usize,
    cells: u64,
    bad: bool,
}

#[derive(Default, Deserialize, Serialize)]
struct RecordedMacros {
    entries: Vec<RecordedMacro>,
    next_id: u64,
}

impl RecordedMacros {
    fn read(book: &WorkbookSession) -> Result<Self> {
        let Some(payload) = book.recorded_macro_storage()? else {
            return Ok(Self::default());
        };
        let saved: Self = serde_json::from_str(&payload)?;
        ensure!(
            saved.entries.len() <= MAX_MACROS,
            "This workbook has too many recorded macros."
        );
        let mut last_id = 0;
        for item in &saved.entries {
            ensure!(
                last_id < item.id && item.id <= saved.next_id,
                "The workbook macro list has invalid identifiers."
            );
            ensure!(
                !item.steps.is_empty() && item.steps.len() <= MAX_STEPS,
                "A macro has an invalid step count."
            );
            let mut cells = 0;
            for step in &item.steps {
                let (first, last) = (step.range.first, step.range.last);
                ensure!(
                    first.0 <= last.0 && first.1 <= last.1 && inside_grid(last),
                    "A macro has an invalid cell range."
                );
                let (rows, columns) = step.range.dimensions();
                cells += u64::from(rows) * u64::from(columns);
                match &step.target {
                    MacroTarget::Absolute(sheet) => ensure!(
                        !sheet.is_empty() && sheet.encode_utf16().count() <= 31,
                        "A macro has an invalid worksheet name."
                    ),
                    MacroTarget::Relative(origin) => ensure!(
                        inside_grid(*origin),
                        "A macro has an invalid relative origin."
                    ),
                }
                if let MacroAction::Entry(value) = &step.action {
                    ensure!(first == last, "A recorded cell entry must target one cell.");
                    value.cell_value()?;
                }
            }
            ensure!(cells <= MAX_CELLS, "A macro exceeds the cell limit.");
            last_id = item.id;
        }
        Ok(saved)
    }

    fn write(&self, book: &mut WorkbookSession) -> Result<()> {
        book.set_recorded_macro_storage(&serde_json::to_string(self)?)?;
        Ok(())
    }
}

fn inside_grid((row, col): Position) -> bool {
    row < GRID_ROWS && col < GRID_COLUMNS
}

#[derive(Clone, Deserialize, Serialize)]
struct RecordedMacro {
    id: u64,
    steps: Vec<MacroStep>,
}

impl RecordedMacro {
    fn name(&self) -> String {
        format!("Macro {}", self.id)
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct MacroStep {
    target: MacroTarget,
    range: CellRange,
    action: MacroAction,
}

#[derive(Clone, Deserialize, Serialize)]
enum MacroTarget {
    Absolute(String),
    Relative(Position),
}

#[derive(Clone, Deserialize, Serialize)]
enum MacroAction {
    Entry(DraftValue),
    Clear,
    Merge(Option<MergeMode>),
}

impl OfficeView {
    pub(super) fn sheet_macro_recording(&self) -> bool {
        self.sheets.macro_recorder.active.is_some()
    }

    pub(super) fn sheet_macro_relative_references(&self) -> bool {
        self.sheets.macro_recorder.relative
    }

    pub(super) fn toggle_sheet_macro_relative_references(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let state = &mut self.sheets.macro_recorder;
        state.relative = !state.relative;
        let mode = if state.relative {
            "Relative"
        } else {
            "Absolute"
        };
        self.status = Some((false, format!("{mode} references for new macro steps.")));
        cx.notify();
    }

    pub(super) fn toggle_sheet_macro_recording(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let revision = self.history.revision();
        let expected_revision = self.history.next_document_revision();
        let state = &mut self.sheets.macro_recorder;
        if let Some(recording) = state.active.take() {
            if recording.bad
                || recording.revision != revision
                || recording.expected_revision != expected_revision
            {
                self.set_sheet_error(anyhow!("The recording included an unsupported edit or exceeded its limits. Record up to {MAX_STEPS} steps across {MAX_CELLS} cells on one worksheet."), cx);
                return;
            }
            if recording.steps.is_empty() {
                self.status = Some((false, "No macro steps recorded.".into()));
            } else {
                self.save_recorded_sheet_macro(recording.steps, w, cx);
            }
            cx.notify();
            return;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return;
        };
        if self.grouped_worksheet_targets().len() != 1 {
            self.set_sheet_error(
                anyhow!("Ungroup the worksheets before recording a macro."),
                cx,
            );
            return;
        }
        let Some(name) = self
            .workbook_session()
            .and_then(|book| {
                book.can_edit_sheet_structure()
                    .then(|| book.sheet_names().get(sheet))
                    .flatten()
            })
            .cloned()
        else {
            self.set_sheet_error(
                anyhow!("Choose an editable workbook to record a macro."),
                cx,
            );
            return;
        };
        self.sheets.macro_recorder.active = Some(Recording {
            origin: (row, column),
            sheet: name,
            revision,
            expected_revision,
            steps: Vec::new(),
            bytes: 0,
            cells: 0,
            bad: false,
        });
        self.status = Some((
            false,
            "Recording cell entries, Clear, Merge, and Unmerge.".into(),
        ));
        self.sheets.grid.focus(w, cx);
        cx.notify();
    }

    fn save_recorded_sheet_macro(
        &mut self,
        steps: Vec<MacroStep>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let mut macros = RecordedMacros::read(&book)?;
                ensure!(
                    macros.entries.len() < MAX_MACROS,
                    "Remove a macro before recording another."
                );
                let id = macros.next_id.checked_add(1).ok_or_else(|| {
                    anyhow!("This workbook cannot assign another macro identifier.")
                })?;
                macros.next_id = id;
                macros.entries.push(RecordedMacro { id, steps });
                macros.write(&mut book)?;
                Ok((book, id))
            },
            |view, (book, id), w, cx| {
                view.install_macro_workbook(
                    book,
                    format!("Saved Macro {id} in this workbook."),
                    w,
                    cx,
                );
            },
        );
    }

    pub(in crate::render) fn capture_sheet_macro_step(
        &mut self,
        action: &SheetRepeat,
        range: Option<CellRange>,
    ) {
        if !self.sheet_macro_recording() {
            return;
        }
        let revision = self.history.revision();
        let expected_revision = self.history.next_document_revision();
        let sheet = self
            .workbook_session()
            .and_then(|book| book.sheet_names().get(self.index))
            .cloned();
        let grouped = self.grouped_worksheet_targets().len() != 1;
        let state = &mut self.sheets.macro_recorder;
        let Some(recording) = &mut state.active else {
            return;
        };
        if recording.bad {
            return;
        }
        if revision != recording.expected_revision
            || sheet.as_deref() != Some(&recording.sheet)
            || grouped
            || recording.steps.len() == MAX_STEPS
        {
            recording.bad = true;
            return;
        }
        let (action, range, weight) = match (action, range) {
            (SheetRepeat::EnterCell { value, from }, _) => (
                MacroAction::Entry(value.clone()),
                CellRange::new(*from, *from),
                value.weight(),
            ),
            (SheetRepeat::Tool(SheetTool::Clear), Some(range)) => (MacroAction::Clear, range, 0),
            (SheetRepeat::Merge(mode), Some(range)) => (MacroAction::Merge(*mode), range, 0),
            _ => {
                recording.bad = true;
                return;
            }
        };
        let (rows, columns) = range.dimensions();
        let count = u64::from(rows) * u64::from(columns);
        if recording.bytes.saturating_add(weight) > MAX_BYTES || recording.cells + count > MAX_CELLS
        {
            recording.bad = true;
            return;
        }
        recording.bytes += weight;
        recording.cells += count;
        recording.revision = revision;
        recording.expected_revision = expected_revision;
        let target = if state.relative {
            MacroTarget::Relative(recording.origin)
        } else {
            MacroTarget::Absolute(recording.sheet.clone())
        };
        recording.steps.push(MacroStep {
            range,
            action,
            target,
        });
    }

    pub(crate) fn invalidate_sheet_macro_recording(&mut self) {
        if let Some(recording) = &mut self.sheets.macro_recorder.active {
            recording.bad = true;
        }
    }

    pub(super) fn open_recorded_sheet_macros(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(RecordedMacros::read(&book)),
            |view, saved, w, cx| {
                let (summaries, error) = match saved {
                    Ok(saved) => (
                        saved
                            .entries
                            .iter()
                            .map(|item| (item.id, item.name(), item.steps.len()))
                            .collect(),
                        None,
                    ),
                    Err(error) => (Vec::new(), Some(error.to_string())),
                };
                view.show_recorded_macro_dialog(summaries, error, w, cx);
            },
        );
    }

    fn show_recorded_macro_dialog(
        &mut self,
        saved: Vec<(u64, String, usize)>,
        error: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.weak_entity();
        let selected = Rc::new(Cell::new(None::<u64>));
        w.open_dialog(cx, move |dialog, _, app| {
            let active = selected.get().and_then(|id| saved.iter().find(|item| item.0 == id))
                .or_else(|| saved.first()).map(|item| item.0);
            let items = col().gap_1().children(saved.iter().map(|(id, name, steps)| {
                let select = selected.clone();
                let id = *id;
                action_button(("sheets-recorded-macro", id), name.clone(), move |_, w, _| {
                    select.set(Some(id)); w.refresh();
                }).selected(active == Some(id)).justify_start().w_full()
                    .labeled("", format!("{name} · {steps} steps"))
            }));
            let vba = action_button("sheets-recorded-macro-show-vba", "View workbook VBA", {
                let editor = editor.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    let _ = editor.update(cx, |view, cx| view.open_sheet_macros(w, cx));
                }
            }).labeled("file-text", "View workbook VBA");
            let remove = action_button("sheets-recorded-macro-remove", "Remove", {
                let editor = editor.clone();
                move |_, w, cx| {
                    let Some(id) = active else { return; };
                    let removed = editor.update(cx, |view, cx| view.remove_recorded_sheet_macro(id, w, cx)).unwrap_or(false);
                    if removed { w.close_dialog(cx); }
                }
            }).enabled(active.is_some()).labeled("trash", "Remove");
            let body = col().gap_2()
                .child("Record cell entries, Clear, Merge, and Unmerge. Save the workbook to keep its recorded macros.")
                .when_some(error.clone(), |body, error| body.child(error))
                .child(items)
                .child(ui::row().gap_2().child(vba).child(remove));
            let run = {
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let Some(id) = active else { return false; };
                    editor.update(cx, |view, cx| view.run_sheet_macro(id, w, cx)).unwrap_or(false)
                }
            };
            let button = action_button("sheets-recorded-macro-run", "Run Macro", {
                let run = run.clone();
                move |_, w, cx| { if run(w, cx) { w.close_dialog(cx); } }
            }).enabled(active.is_some()).primary().labeled("", "Run Macro");
            ui::dialog::form(dialog, "sheets-recorded-macros", "Recorded Macros", body, button, ui::palette(app))
                .width(px(435.)).on_ok(move |_, w, cx| run(w, cx))
        });
    }

    fn remove_recorded_sheet_macro(
        &mut self,
        id: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() || self.sheet_macro_recording() || !self.allow_navigation(cx) {
            return false;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return false;
        };
        self.run(
            w,
            cx,
            move || {
                let mut macros = RecordedMacros::read(&book)?;
                let index = macros
                    .entries
                    .iter()
                    .position(|item| item.id == id)
                    .ok_or_else(|| anyhow!("The selected macro is unavailable."))?;
                macros.entries.remove(index);
                macros.write(&mut book)?;
                Ok(book)
            },
            move |view, book, w, cx| {
                view.install_macro_workbook(book, format!("Removed Macro {id}."), w, cx);
                view.open_recorded_sheet_macros(w, cx);
            },
        );
        true
    }

    fn install_macro_workbook(
        &mut self,
        book: WorkbookSession,
        status: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(opened) = &mut self.opened {
            let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
            let weight = previous.snapshot_weight();
            self.history.apply(previous, weight);
            self.refresh_input(w, cx);
            self.refresh_sheet_results(w, cx);
            self.status = Some((false, status));
        }
    }

    fn run_sheet_macro(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy() || !self.allow_navigation(cx) {
            return false;
        }
        if self.sheet_macro_recording() || self.grouped_worksheet_targets().len() != 1 {
            self.set_sheet_error(
                anyhow!("Stop recording and ungroup worksheets before running a macro."),
                cx,
            );
            return false;
        }
        let Some(Target::Cell(sheet, row, col)) = self.selection else {
            return false;
        };
        let Some(book) = self.workbook_session().cloned() else {
            return false;
        };
        self.run(
            w,
            cx,
            move || {
                let macros = RecordedMacros::read(&book)?;
                let item = macros
                    .entries
                    .iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| anyhow!("The selected macro is unavailable."))?;
                Ok((replay(book, item, sheet, (row, col))?, item.name()))
            },
            move |view, (book, name), w, cx| {
                view.install_macro_workbook(book, format!("Ran {name}."), w, cx);
            },
        );
        true
    }
}

fn replay(
    mut book: WorkbookSession,
    item: &RecordedMacro,
    active_sheet: usize,
    anchor: Position,
) -> Result<WorkbookSession> {
    let mut cells = 0;
    for (index, step) in item.steps.iter().enumerate() {
        let (sheet, range) = macro_destination(&book, step, active_sheet, anchor)
            .map_err(|error| anyhow!("Macro step {}. {error}", index + 1))?;
        let (rows, cols) = range.dimensions();
        cells += u64::from(rows) * u64::from(cols);
        ensure!(
            cells <= MAX_CELLS,
            "A macro can edit at most {MAX_CELLS} cells per run."
        );
        apply_step(&mut book, sheet, range, step)
            .map_err(|error| anyhow!("Macro step {}. {error}", index + 1))?;
    }
    Ok(book)
}

fn macro_destination(
    book: &WorkbookSession,
    step: &MacroStep,
    active_sheet: usize,
    anchor: Position,
) -> Result<(usize, CellRange)> {
    match &step.target {
        MacroTarget::Absolute(name) => {
            let sheet = book
                .sheet_names()
                .iter()
                .position(|sheet| sheet.eq_ignore_ascii_case(name))
                .ok_or_else(|| anyhow!("Worksheet {name} was removed or renamed."))?;
            Ok((sheet, step.range))
        }
        MacroTarget::Relative(origin) => {
            let shift = |(row, col): Position| -> Result<Position> {
                let row = i64::from(row) + i64::from(anchor.0) - i64::from(origin.0);
                let col = i64::from(col) + i64::from(anchor.1) - i64::from(origin.1);
                ensure!(
                    (0..i64::from(GRID_ROWS)).contains(&row)
                        && (0..i64::from(GRID_COLUMNS)).contains(&col),
                    "The relative target is outside the worksheet."
                );
                Ok((row as u32, col as u32))
            };
            Ok((
                active_sheet,
                CellRange::new(shift(step.range.first)?, shift(step.range.last)?),
            ))
        }
    }
}

fn apply_step(
    book: &mut WorkbookSession,
    sheet: usize,
    range: CellRange,
    step: &MacroStep,
) -> Result<()> {
    let (row, column) = range.first;
    match &step.action {
        MacroAction::Entry(value) => {
            let translated;
            let value = if let DraftValue::Formula(formula) = value {
                translated =
                    skaf_sheets_engine::translate_formula(formula, step.range.first, range.first)?;
                CellValue::Formula(&translated)
            } else {
                value.cell_value()?
            };
            ensure!(
                book.accepts_validated_entry(sheet, row, column, value),
                "Choose a valid entry for {}{}.",
                column_label(column),
                row + 1
            );
            book.set_cell(sheet, row, column, value)?;
        }
        MacroAction::Clear => {
            let edits = (row..=range.last.0)
                .flat_map(|row| {
                    (column..=range.last.1).map(move |column| CellEdit {
                        sheet,
                        row,
                        column,
                        value: CellValue::Blank,
                    })
                })
                .collect::<Vec<_>>();
            book.edit_cells(&edits)?;
        }
        MacroAction::Merge(mode) => match mode {
            Some(mode) => book.merge_cells(sheet, range.merge(), *mode)?,
            None => book.unmerge_selection(sheet, range.merge())?,
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };

    use super::*;
    use crate::Root;

    #[test]
    fn recorded_macro_replays_relative_formula_and_clear_and_undoes_together() -> Result<()> {
        let output = std::env::var_os("SKAF_SHEET_MACRO_CAPTURE").map(PathBuf::from);
        if let Some(path) = &output {
            std::fs::create_dir_all(path)?;
        }
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1040.), px(680.)), |w, cx| {
                let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
                editor = Some(view.clone());
                cx.new(|cx| Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        let mut visual = VisualTestContext::from_window(window, &app);
        let capture = |cx: &mut HeadlessAppContext, name: &str| -> Result<()> {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            if let Some(path) = &output {
                cx.capture_screenshot(window)?.save(path.join(name))?;
            }
            Ok(())
        };
        capture(&mut cx, "00-macro-before.png")?;
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.select(Target::Cell(0, 0, 0), w, cx);
                view.toggle_sheet_macro_relative_references(cx);
                view.toggle_sheet_macro_recording(w, cx);
                view.stage(Target::Cell(0, 0, 0), DraftValue::Number(12.), w, cx);
            });
        });
        capture(&mut cx, "01-macro-recording.png")?;
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.select(Target::Cell(0, 0, 1), w, cx);
                view.stage(
                    Target::Cell(0, 0, 1),
                    DraftValue::Formula("A1*2".into()),
                    w,
                    cx,
                );
            })
        });
        cx.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.select(Target::Cell(0, 0, 2), w, cx);
                view.sheets.grid.focus(w, cx);
                view.clear_cells(w, cx);
            })
        });
        cx.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.toggle_sheet_macro_recording(w, cx);
            })
        });
        cx.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                let saved_bytes = view.workbook_session().unwrap().save_bytes().unwrap();
                let reopened = WorkbookSession::open(saved_bytes.into()).unwrap();
                let recorded = RecordedMacros::read(&reopened).unwrap();
                assert_eq!(recorded.entries.len(), 1);
                assert_eq!(recorded.entries[0].steps.len(), 3);
                view.select(Target::Cell(0, 2, 0), w, cx);
                view.open_recorded_sheet_macros(w, cx);
            })
        });
        capture(&mut cx, "02-macro-list.png")?;
        let run = visual
            .debug_bounds("sheets-recorded-macro-run")
            .unwrap()
            .center();
        visual.simulate_click(run, Modifiers::default());
        capture(&mut cx, "03-macro-replayed.png")?;
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                let book = view.workbook_session().unwrap();
                assert_eq!(book.cell(0, 2, 1).unwrap().formula.as_deref(), Some("A3*2"));
                assert_eq!(book.cell(0, 2, 1).unwrap().value.unwrap().text, "24");
                view.step_history(false, w, cx);
            })
        });
        capture(&mut cx, "04-macro-undone.png")?;
        visual.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert!(book.cell(0, 2, 1).unwrap().formula.is_none());
            assert_eq!(book.cell(0, 0, 1).unwrap().formula.as_deref(), Some("A1*2"));
        });
        Ok(())
    }

    #[test]
    fn macro_out_of_bounds_does_not_install_partial_edits() -> Result<()> {
        let book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        let item = RecordedMacro {
            id: 1,
            steps: vec![
                MacroStep {
                    target: MacroTarget::Relative((0, 0)),
                    range: CellRange::new((0, 0), (0, 0)),
                    action: MacroAction::Entry(DraftValue::Number(12.)),
                },
                MacroStep {
                    target: MacroTarget::Relative((0, 0)),
                    range: CellRange::new((1, 0), (1, 0)),
                    action: MacroAction::Entry(DraftValue::Number(42.)),
                },
            ],
        };
        assert!(replay(book.clone(), &item, 0, (GRID_ROWS - 1, 0)).is_err());
        assert!(book.cell(0, GRID_ROWS - 1, 0)?.value.is_none());
        Ok(())
    }
}
