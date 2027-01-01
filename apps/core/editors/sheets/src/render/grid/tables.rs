use gpui::{prelude::*, *};
use skaf_sheets_engine::SheetTable;

use super::{CellRange, GridFrame, GridPointer, Position};
use crate::document::Target;

#[derive(Clone, Copy)]
pub(super) struct TableDrag {
    pub(super) sheet: usize,
    pub(super) index: usize,
    pub(super) original: CellRange,
    pub(super) preview: Option<CellRange>,
    started_at: Point<Pixels>,
    first_data_end: u32,
}

impl TableDrag {
    pub(super) fn range_at(self, pointer: Point<Pixels>, cell: Position) -> Option<CellRange> {
        let delta = pointer - self.started_at;
        let first = self.original.first;
        let old = self.original.last;
        let row = if delta.y.abs() >= px(4.) {
            cell.0.max(self.first_data_end)
        } else {
            old.0
        };
        let column = if delta.x.abs() >= px(4.) {
            cell.1.max(first.1)
        } else {
            old.1
        };
        ((row, column) != old).then(|| CellRange::new(first, (row, column)))
    }
}

#[derive(Clone, Copy)]
enum TableSelection {
    Rows,
    Column,
    All,
}

impl GridFrame {
    pub(super) fn table_handles(
        &self,
        selection: Option<CellRange>,
        viewport: Bounds<Pixels>,
        offset: Point<Pixels>,
        rect_of: &impl Fn(u32, u32, u32, u32) -> Bounds<Pixels>,
    ) -> Vec<AnyElement> {
        if !self.selection_handles
            || self.inline_input.is_some()
            || !self.references.is_empty()
            || self.border_draw_mode.is_some()
            || self.format_painter
            || self.grid.scroll.pointer.get().transfer().is_some()
            || self.grid.scroll.pointer.get().filling()
        {
            return Vec::new();
        }
        self.book
            .sheet_tables(self.sheet)
            .flat_map(|(index, table)| {
                self.table_targets(index, table, selection, viewport, offset, rect_of)
            })
            .collect()
    }

    fn table_targets(
        &self,
        index: usize,
        table: &SheetTable,
        selection: Option<CellRange>,
        viewport: Bounds<Pixels>,
        offset: Point<Pixels>,
        rect_of: &impl Fn(u32, u32, u32, u32) -> Bounds<Pixels>,
    ) -> Vec<AnyElement> {
        let first = (table.range.first_row, table.range.first_col);
        let last = (table.range.last_row, table.range.last_col);
        let original = CellRange::new(first, last);
        let drag = self.grid.scroll.pointer.get().table();
        let display = drag
            .filter(|drag| drag.index == index)
            .and_then(|drag| drag.preview)
            .unwrap_or(original);
        let bounds = rect_of(
            display.first.0,
            display.first.1,
            display.last.0,
            display.last.1,
        );
        let mut handles = Vec::new();
        let selected = selection.is_some_and(|range| original.contains(range.first));
        if table.can_resize && selected {
            let grip = Bounds::new(
                bounds.bottom_right() - point(px(5.), px(5.)),
                size(px(9.), px(9.)),
            )
            .intersect(&viewport);
            if grip.size.width > px(0.) && grip.size.height > px(0.) {
                let editor = self.editor.clone();
                let sheet = self.sheet;
                let first_data_end =
                    first.0 + u32::from(table.has_header) + u32::from(table.has_totals);
                handles.push(
                    div()
                        .id("sheet-table-resize")
                        .debug_selector(|| "sheet-table-resize".into())
                        .role(Role::Button)
                        .aria_label(format!("Resize table {}", table.name))
                        .absolute()
                        .left(offset.x + grip.left())
                        .top(offset.y + grip.top())
                        .w(grip.size.width)
                        .h(grip.size.height)
                        .border_1()
                        .border_color(super::selection_accent(self.colors))
                        .bg(white())
                        .block_mouse_except_scroll()
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                            let _ = editor.update(cx, |view, cx| {
                                if view.allow_navigation(cx) {
                                    view.sheets.grid.scroll.pointer.set(GridPointer::ResizeTable(TableDrag {
                                        sheet,
                                        index,
                                        original,
                                        preview: None,
                                        started_at: event.position,
                                        first_data_end,
                                    }));
                                    view.sheets.grid.focus(w, cx);
                                    w.prevent_default();
                                    cx.notify();
                                }
                            });
                            cx.stop_propagation();
                        })
                        .into_any_element(),
                );
            }
        }
        if drag.is_some() {
            return handles;
        }

        let strips = [
            (
                TableSelection::Column,
                Bounds::new(
                    bounds.origin + point(px(5.), px(0.)),
                    size((bounds.size.width - px(5.)).max(px(0.)), px(4.)),
                ),
            ),
            (
                TableSelection::Rows,
                Bounds::new(
                    bounds.origin + point(px(0.), px(4.)),
                    size(px(5.), (bounds.size.height - px(4.)).max(px(0.))),
                ),
            ),
            (
                TableSelection::All,
                Bounds::new(bounds.origin, size(px(5.), px(4.))),
            ),
        ];
        let body_first = (first.0 + u32::from(table.has_header)).min(last.0);
        let body_last = last
            .0
            .saturating_sub(u32::from(table.has_totals))
            .max(body_first);
        for (target, strip) in strips {
            let bounds = strip.intersect(&viewport);
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                continue;
            }
            let editor = self.editor.clone();
            let sheet = self.sheet;
            handles.push(
                div()
                    .absolute()
                    .left(offset.x + bounds.left())
                    .top(offset.y + bounds.top())
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .block_mouse_except_scroll()
                    .cursor(match target {
                        TableSelection::Column => CursorStyle::ResizeDown,
                        TableSelection::Rows => CursorStyle::ResizeRight,
                        TableSelection::All => CursorStyle::ResizeUpLeftDownRight,
                    })
                    .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                        let _ = editor.update(cx, |view, cx| {
                            let Some((row, col)) = view.sheets.grid.scroll.cell_at(event.position)
                            else {
                                return;
                            };
                            if !view.allow_navigation(cx) {
                                return;
                            }
                            let (top, bottom) = if event.click_count == 1 {
                                (body_first, body_last)
                            } else {
                                (first.0, last.0)
                            };
                            let (start, end) = match target {
                                TableSelection::Column => ((top, col), (bottom, col)),
                                TableSelection::Rows => ((row, first.1), (row, last.1)),
                                TableSelection::All => ((top, first.1), (bottom, last.1)),
                            };
                            view.select(Target::Cell(sheet, start.0, start.1), w, cx);
                            view.sheets.grid.set_selection_end(Some(end));
                            view.sheets.grid.focus(w, cx);
                            w.prevent_default();
                            cx.notify();
                        });
                        cx.stop_propagation();
                    })
                    .into_any_element(),
            );
        }
        handles
    }
}

#[cfg(test)]
mod tests {
    use super::{CellRange, TableDrag};
    use crate::{OfficeView, PreparedOffice, Root};
    use gpui::{
        AppContext as _, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
        VisualTestContext, point, px, size,
    };
    use std::{path::PathBuf, sync::Arc, time::Duration};

    #[test]
    fn resizing_requires_pointer_motion_and_keeps_the_other_axis() {
        let start = point(px(100.), px(100.));
        let drag = TableDrag {
            sheet: 0,
            index: 0,
            original: CellRange::new((0, 0), (4, 2)),
            preview: None,
            started_at: start,
            first_data_end: 2,
        };
        // The handle straddles the bottom-right corner. A click on its outer
        // half can report the next grid cell, but it does not resize the table.
        assert!(drag.range_at(start, (5, 3)).is_none());
        let down = point(start.x, start.y + px(50.));
        assert_eq!(
            drag.range_at(down, (7, 3)).map(|range| range.last),
            Some((7, 2))
        );
        let up = point(start.x, start.y - px(50.));
        assert_eq!(
            drag.range_at(up, (0, 3)).map(|range| range.last),
            Some((2, 2))
        );
    }

    #[::core::prelude::v1::test]
    fn table_grip_moves_the_totals_row_through_the_grid() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_SHEET_TABLE_CAPTURE").map(PathBuf::from);
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
        }
        let fixture = tempfile::tempdir()?;
        let source = fixture.path().join("Orders.xlsx");
        std::fs::write(
            &source,
            include_bytes!("../../../../../engines/sheets/testdata/worksheet-table-totals.xlsx"),
        )?;
        let prepared = PreparedOffice::open(source)?;
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        app.update(ui::init);
        let mut editor = None;
        let window = app
            .open_window(size(px(800.), px(430.)), |window, cx| {
                let workbook = cx.new(|cx| {
                    let mut editor = OfficeView::workbook_tab(Some(prepared), window, cx);
                    editor.show_inspector = false;
                    editor.show_navigation = false;
                    editor
                });
                editor = Some(workbook.clone());
                cx.new(|cx| Root::new(workbook, window, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut selectors = TestAppContext::single();
        selectors.app = app.app.clone();
        let mut view = VisualTestContext::from_window(window, &selectors);
        let frame = |app: &mut HeadlessAppContext, screenshot: &str| -> anyhow::Result<()> {
            app.advance_clock(Duration::from_millis(17));
            app.run_until_parked();
            app.update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            })?;
            if let Some(output) = &output {
                app.capture_screenshot(window)?
                    .save(output.join(screenshot))?;
            }
            Ok(())
        };

        frame(&mut app, "table-initial.png")?;
        let modifiers = Modifiers::default();
        let cell = view.debug_bounds("sheet-cell-A2").unwrap().center();
        view.simulate_click(cell, modifiers);
        frame(&mut app, "table-before.png")?;
        let grip = view.debug_bounds("sheet-table-resize").unwrap().center();
        let destination = point(
            grip.x,
            view.debug_bounds("sheet-cell-C7").unwrap().center().y,
        );
        view.simulate_mouse_down(grip, MouseButton::Left, modifiers);
        view.simulate_mouse_move(destination, MouseButton::Left, modifiers);
        frame(&mut app, "table-drag-preview.png")?;
        view.simulate_mouse_up(destination, MouseButton::Left, modifiers);
        frame(&mut app, "table-after.png")?;

        app.update(|cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.sheet_tables(0).next().unwrap().1.range.last_row, 6);
            assert_eq!(book.cell(0, 6, 0).unwrap().value.unwrap().text, "Total");
            assert_eq!(book.cell(0, 4, 2).unwrap().value.unwrap().text, "99");
            assert_eq!(
                book.cell(0, 5, 2).unwrap().formula.as_deref(),
                Some("[@Amount]*2")
            );
        });
        Ok(())
    }
}
