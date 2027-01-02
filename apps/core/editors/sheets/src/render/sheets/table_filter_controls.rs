//! Native table value and date controls backed by Excel auto filters.

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::{AutoFilterRule, FilterDateGroup};

use super::OfficeView;
use crate::document::{Target, column_label};

#[derive(Clone, Copy)]
enum Control {
    Values,
    Months,
}

impl Control {
    fn title(self) -> &'static str {
        match self {
            Self::Values => "Table Slicer",
            Self::Months => "Table Timeline",
        }
    }
}

#[derive(Clone, Default)]
struct Selection {
    values: BTreeSet<String>,
    extent: Option<(usize, usize)>,
    choosing_end: bool,
}

impl Selection {
    fn month(&mut self, index: usize) {
        if self.choosing_end
            && let Some((first, _)) = self.extent
        {
            self.extent = Some((first.min(index), first.max(index)));
            self.choosing_end = false;
        } else {
            self.extent = Some((index, index));
            self.choosing_end = true;
        }
    }
}

impl OfficeView {
    pub(super) fn open_sheet_slicer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_table_filter_control(Control::Values, w, cx);
    }

    pub(super) fn open_sheet_timeline(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_table_filter_control(Control::Months, w, cx);
    }

    fn open_table_filter_control(
        &mut self,
        control: Control,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return;
        };
        let Some(book) = self.workbook_session() else {
            return;
        };
        let Some((_, table)) = book
            .sheet_tables(sheet)
            .find(|(_, table)| table.range.contains(row, column))
        else {
            self.set_sheet_error(
                anyhow::anyhow!("Select a cell in an Excel Table column."),
                cx,
            );
            return;
        };
        let header = table.range.first_row;
        let Some(filter) = book.auto_filter(sheet, header, column) else {
            self.set_sheet_error(
                anyhow::anyhow!("The selected table column does not support filtering."),
                cx,
            );
            return;
        };
        let caption = book
            .cell(sheet, header, column)
            .ok()
            .and_then(|cell| cell.value)
            .map_or_else(|| column_label(column), |value| value.text);
        let caption = format!("{} · {caption}", table.name);
        let mut choices = Vec::new();
        let mut state = Selection::default();
        let mut blanks = false;
        match control {
            Control::Values => {
                choices = filter.values;
                if choices.len() > 300 {
                    self.set_sheet_error(
                        anyhow::anyhow!("A table slicer supports up to 300 distinct values."),
                        cx,
                    );
                    return;
                }
                state
                    .values
                    .extend(filter.selected.unwrap_or_else(|| choices.clone()));
                blanks = filter.has_blanks && filter.blanks_selected;
            }
            Control::Months => {
                choices.extend(
                    book.auto_filter_date_labels(sheet, header, column)
                        .into_values()
                        .map(|(month, _)| month)
                        .filter(|month| parse_month(month).is_some())
                        .collect::<BTreeSet<_>>(),
                );
                if choices.is_empty() || choices.len() > 240 {
                    self.set_sheet_error(
                        anyhow::anyhow!(
                            "Select a date-formatted table column with up to 240 distinct months."
                        ),
                        cx,
                    );
                    return;
                }
                if let Some(AutoFilterRule::Values { dates, .. }) = filter.rule {
                    let positions: Vec<_> = choices
                        .iter()
                        .enumerate()
                        .filter_map(|(index, text)| {
                            let month = parse_month(text)?;
                            dates.contains(&month).then_some(index)
                        })
                        .collect();
                    if let Some((&first, &last)) = positions.first().zip(positions.last())
                        && positions.len() == last - first + 1
                    {
                        state.extent = Some((first, last));
                    }
                }
            }
        }
        let has_blanks = filter.has_blanks && matches!(control, Control::Values);
        let blanks = Rc::new(CellFlag::new(blanks));
        let state = Rc::new(RefCell::new(state));
        let revision = self.history.revision();
        let editor = cx.weak_entity();
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("Find values"));
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let selected = state.borrow();
            let query = search.read(app).value().to_lowercase();
            let tiles = ui::row().gap_1().flex_wrap().children(
                choices
                    .iter()
                    .enumerate()
                    .filter(|(_, value)| {
                        !matches!(control, Control::Values) || value.to_lowercase().contains(&query)
                    })
                    .map(|(i, value)| {
                        let active = match control {
                            Control::Values => selected.values.contains(value),
                            Control::Months => selected
                                .extent
                                .is_some_and(|(first, last)| (first..=last).contains(&i)),
                        };
                        let label = value.clone();
                        let state = state.clone();
                        ui::action_button(
                            ("sheet-table-filter-tile", i),
                            value.clone(),
                            move |_, w, _| {
                                let mut selection = state.borrow_mut();
                                match control {
                                    Control::Values => {
                                        if !selection.values.remove(&label) {
                                            selection.values.insert(label.clone());
                                        }
                                    }
                                    Control::Months => selection.month(i),
                                }
                                w.refresh();
                            },
                        )
                        .max_w(px(240.))
                        .outline()
                        .selected(active)
                        .labeled("", value.clone())
                    }),
            );
            let apply = {
                let (editor, state, blanks, choices) = (
                    editor.clone(),
                    state.clone(),
                    blanks.clone(),
                    choices.clone(),
                );
                move |clear: bool, w: &mut Window, cx: &mut App| {
                    let chosen = state.borrow();
                    let rule = if clear {
                        None
                    } else {
                        let dates = chosen
                            .extent
                            .map(|(first, last)| {
                                choices[first..=last]
                                    .iter()
                                    .filter_map(|month| parse_month(month))
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some(AutoFilterRule::Values {
                            values: chosen.values.clone(),
                            blanks: blanks.get(),
                            dates,
                        })
                    };
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || view.history.revision() != revision || view.busy()
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!("The workbook changed. Open this filter again."),
                                cx,
                            );
                            return;
                        }
                        view.commit_filter_rule(sheet, (header, column), rule, w, cx);
                    });
                }
            };
            let clear = ui::action_button("table-filter-clear", "Clear Filter", {
                let apply = apply.clone();
                move |_, w, cx| {
                    apply(true, w, cx);
                    w.close_dialog(cx);
                }
            })
            .outline()
            .labeled("", "Clear Filter");
            let body = ui::col()
                .gap_3()
                .child(caption.clone())
                .when(matches!(control, Control::Values), |body| {
                    body.child(ui::field(&search, false, |field| {
                        field.aria_label("Find values")
                    }))
                })
                .when(matches!(control, Control::Months), |body| {
                    body.child("Select a month, then another to extend the date range.")
                })
                .child(tiles)
                .when(has_blanks, |body| {
                    let blanks = blanks.clone();
                    body.child(ui::Checkbox::new(
                        "table-filter-blanks",
                        "Include blank cells",
                        blanks.get(),
                        move |checked, w, _| {
                            blanks.set(*checked);
                            w.refresh();
                        },
                    ))
                })
                .child(ui::row().child(clear));
            let enabled = matches!(control, Control::Values) || selected.extent.is_some();
            let primary = ui::action_button("table-filter-apply", "Apply Filter", {
                let apply = apply.clone();
                move |_, w, cx| {
                    apply(false, w, cx);
                    w.close_dialog(cx);
                }
            })
            .primary()
            .enabled(enabled)
            .labeled("funnel", "Apply Filter");
            ui::dialog::form(
                dialog,
                "sheet-table-filter",
                control.title(),
                body,
                primary,
                colors,
            )
            .width(px(520.))
            .on_ok(move |_, w, cx| {
                if enabled {
                    apply(false, w, cx);
                }
                enabled
            })
        });
    }
}

use std::cell::Cell as CellFlag;

fn parse_month(value: &str) -> Option<FilterDateGroup> {
    let (year, month) = value.split_once('-')?;
    let year = year
        .parse::<u16>()
        .ok()
        .filter(|year| (1..=9999).contains(year))?;
    let month = month
        .parse::<u8>()
        .ok()
        .filter(|month| (1..=12).contains(month))?;
    Some(FilterDateGroup {
        year,
        month: Some(month),
        day: None,
        hour: None,
        minute: None,
        second: None,
    })
}

#[cfg(test)]
mod tests {
    use gpui::{
        AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, TestAppContext,
        VisualTestContext, px, size,
    };
    use skaf_sheets_engine::{CellMerge, CellValue, WorkbookSession, new_workbook};
    use std::sync::Arc;

    use super::{Selection, parse_month};
    use crate::{PreparedOffice, Root};

    #[test]
    fn timeline_selects_months_and_reopens_excel_criteria() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Sales timeline.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_cell(0, 0, 0, CellValue::Text("Sale date"))?;
        for (row, date) in [45_000., 45_001., 45_045.].into_iter().enumerate() {
            book.edit_cell(0, row as u32 + 1, 0, CellValue::Number(date))?;
        }
        book.format_cells(0, (1, 0), (3, 0), |style| {
            style.set_builtin_number_format(14)
        })?;
        book.create_table(
            0,
            CellMerge {
                first_row: 0,
                first_col: 0,
                last_row: 3,
                last_col: 0,
            },
            true,
        )?;
        std::fs::write(&path, book.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
        let output = std::env::var_os("SKAF_PIVOT_CONTROLS_CAPTURE").map(std::path::PathBuf::from);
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
                let entity = cx.new(|cx| super::OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(entity.clone());
                cx.new(|cx| Root::new(entity, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let draw = |cx: &mut HeadlessAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
        };
        draw(&mut cx)?;
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.open_sheet_timeline(w, cx));
        })?;
        draw(&mut cx)?;
        let mut test = TestAppContext::single();
        test.app = cx.app.clone();
        let mut visual = VisualTestContext::from_window(window, &test);
        let first = visual
            .debug_bounds("sheet-table-filter-tile-0")
            .unwrap()
            .center();
        visual.simulate_click(first, Modifiers::default());
        draw(&mut cx)?;
        if let Some(output) = output {
            std::fs::create_dir_all(&output)?;
            cx.capture_screenshot(window)?
                .save(output.join("table-timeline.png"))?;
        }
        let apply = visual.debug_bounds("table-filter-apply").unwrap().center();
        visual.simulate_click(apply, Modifiers::default());
        draw(&mut cx)?;
        let bytes = cx.update(|cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
        let reopened = WorkbookSession::open(bytes.into())?;
        let hidden = &reopened.sheet_layout(0).unwrap().hidden_rows;
        assert!(hidden.contains(&3));
        assert!(!hidden.contains(&1));
        let rule = reopened.auto_filter(0, 0, 0).unwrap().rule.unwrap();
        assert!(
            matches!(rule, skaf_sheets_engine::AutoFilterRule::Values { dates, .. }
            if dates == [parse_month("2023-03").unwrap()])
        );
        Ok(())
    }

    #[test]
    fn month_tiles_reorder_the_endpoints_and_start_a_new_range() {
        let mut selection = Selection::default();
        selection.month(5);
        selection.month(2);
        assert_eq!(selection.extent, Some((2, 5)));
        selection.month(9);
        assert_eq!(selection.extent, Some((9, 9)));
        assert_eq!(parse_month("2027-01").unwrap().month, Some(1));
        assert!(parse_month("2027-99").is_none());
    }
}
