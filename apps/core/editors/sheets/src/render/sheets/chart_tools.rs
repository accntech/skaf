//! Chart selection and native preview for a worksheet range.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Context, Div, PathBuilder, Pixels, Rgba, Window, canvas, fill, point, prelude::*,
    px, rgb,
};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::{CellKind, ChartData, ChartKind};

use super::OfficeView;
use crate::document::{Edits, column_label};

impl OfficeView {
    pub(super) fn open_sheet_chart(
        &mut self,
        initial: Option<ChartKind>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let (Some(selected), Some(book)) =
            (self.selected_range(), self.workbook_session().cloned())
        else {
            return;
        };
        let range = selected.merge();
        let sheet = self.index;
        let revision = self.history.revision();
        let two_columns = range.last_col > range.first_col;
        let header = (range.last_row > range.first_row)
            && (range.first_col..=range.last_col).take(13).all(|col| {
                book.cell(sheet, range.first_row, col)
                    .is_ok_and(|cell| cell.value.is_some_and(|value| value.kind == CellKind::Text))
            });
        let first_category = two_columns
            && (header
                || book
                    .cell(sheet, range.first_row, range.first_col)
                    .is_ok_and(|cell| {
                        cell.value.is_some_and(|value| value.kind == CellKind::Text)
                    }));
        let kind = Rc::new(Cell::new(initial.unwrap_or_else(|| {
            if first_category && range.last_row - range.first_row >= 8 {
                ChartKind::Line
            } else {
                ChartKind::Column
            }
        })));
        let has_header = Rc::new(Cell::new(header));
        let categories = Rc::new(Cell::new(
            first_category || (two_columns && initial == Some(ChartKind::Scatter)),
        ));
        let name = cx.new(|cx| InputState::new(w, cx).placeholder("Chart title"));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let choices = ui::row()
                .flex_wrap()
                .gap_1()
                .children(ChartKind::ALL.map(|choice| {
                    let state = kind.clone();
                    ui::action_button(
                        ("sheets-chart-kind", choice as usize),
                        choice.label(),
                        move |_, w, _| {
                            state.set(choice);
                            w.refresh();
                        },
                    )
                    .outline()
                    .selected(kind.get() == choice)
                    .labeled("", choice.label())
                }));
            let data =
                book.chart_data(sheet, range, has_header.get(), categories.get(), kind.get());
            let enabled = data.is_ok();
            let range_label = format!(
                "{}{}:{}{}",
                column_label(range.first_col),
                range.first_row + 1,
                column_label(range.last_col),
                range.last_row + 1
            );
            let contents = ui::col()
                .gap_3()
                .child(choices)
                .child(gpui::div().text_color(colors.muted).child(range_label))
                .child(ui::field(&name, false, |field| {
                    field.aria_label("Chart title")
                }))
                .child(
                    ui::row()
                        .gap_3()
                        .flex_wrap()
                        .child(option(
                            "sheets-chart-headers",
                            "First row contains headers",
                            &has_header,
                        ))
                        .child(option(
                            "sheets-chart-categories",
                            "First column contains labels or X values",
                            &categories,
                        )),
                )
                .child(match data {
                    Ok(data) => chart_preview(kind.get(), data, colors),
                    Err(error) => gpui::div()
                        .text_color(colors.muted)
                        .child(error.to_string()),
                });
            let apply = {
                let (kind, has_header, categories, name, editor) = (
                    kind.clone(),
                    has_header.clone(),
                    categories.clone(),
                    name.clone(),
                    editor.clone(),
                );
                move |w: &mut Window, cx: &mut App| {
                    if !enabled {
                        return false;
                    }
                    let title = name.read(cx).value().trim().to_owned();
                    let (kind, has_header, categories) =
                        (kind.get(), has_header.get(), categories.get());
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet
                            || view.history.revision() != revision
                            || !view.allow_navigation(cx)
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!(
                                    "The workbook changed. Open the chart dialog again."
                                ),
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
                                book.create_chart(
                                    sheet, range, &title, has_header, categories, kind,
                                )?;
                                Ok(book)
                            },
                            |view, book, w, cx| {
                                if let Some(opened) = &mut view.opened {
                                    let previous =
                                        std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = previous.snapshot_weight();
                                    view.history.apply(previous, weight);
                                    view.status =
                                        Some((false, "Chart added to the worksheet.".into()));
                                    view.refresh_sheet_results(w, cx);
                                }
                            },
                        );
                    });
                    true
                }
            };
            let primary = ui::action_button("sheets-insert-chart-apply", "Insert Chart", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .enabled(enabled)
            .labeled("chart-column", "Insert Chart");
            ui::dialog::form(
                dialog,
                "sheets-insert-chart",
                "Insert Chart",
                contents,
                primary,
                colors,
            )
            .width(px(540.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

fn option(id: &'static str, label: &'static str, state: &Rc<Cell<bool>>) -> ui::Checkbox {
    ui::Checkbox::new(id, label, state.get(), {
        let state = state.clone();
        move |checked, w, _| {
            state.set(*checked);
            w.refresh();
        }
    })
}

const COLORS: [u32; 8] = [
    0x4085e9, 0x199c76, 0xd67135, 0x9d61df, 0xcc5094, 0x537d86, 0x91a837, 0xd1484c,
];

fn series_color(index: usize) -> Rgba {
    rgb(COLORS[index % COLORS.len()])
}

pub(super) fn chart_preview(kind: ChartKind, data: ChartData, c: ui::Colors) -> Div {
    let names = if kind.circular() {
        data.labels.iter().take(12).cloned().collect::<Vec<_>>()
    } else {
        data.series
            .iter()
            .map(|series| series.name.clone())
            .collect()
    };
    ui::col()
        .gap_2()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    if kind.circular() {
                        paint_circle(kind, &data, bounds, c.bg, w);
                    } else {
                        paint_cartesian(kind, &data, bounds, c.line, w);
                    }
                },
            )
            .h(px(172.))
            .w_full(),
        )
        .child(
            ui::row()
                .gap_3()
                .flex_wrap()
                .children(names.into_iter().enumerate().map(|(index, label)| {
                    ui::row()
                        .gap_1()
                        .child(gpui::div().size(px(7.)).bg(series_color(index)))
                        .child(label)
                })),
        )
}

pub(in crate::render) fn placed_chart(
    chart: &skaf_sheets_engine::WorksheetChart,
    data: ChartData,
    rect: Bounds<Pixels>,
) -> Div {
    let colors = ui::Colors::new(false);
    let kind = chart.kind;
    let title = chart.title.clone();
    let anchor = chart.anchor;
    let axis_labels = matches!(kind, ChartKind::Column | ChartKind::Line | ChartKind::Area)
        .then(|| data.labels.clone())
        .filter(|labels| labels.len() <= 16);
    let legend = if kind.circular() {
        data.labels.iter().take(12).cloned().collect::<Vec<_>>()
    } else if data.series.len() > 1 {
        data.series
            .iter()
            .map(|series| series.name.clone())
            .collect()
    } else {
        Vec::new()
    };
    let chart_key = chart.anchor;
    ui::col()
        .debug_selector(move || format!("sheet-chart-{}-{}", anchor.0, anchor.1))
        .absolute()
        .left(rect.left())
        .top(rect.top())
        .w(rect.size.width)
        .h(rect.size.height)
        .px_3()
        .py_2()
        .border_1()
        .border_color(colors.line)
        .bg(colors.bg)
        .text_color(colors.fg)
        .overflow_hidden()
        .when(!title.is_empty(), |chart| {
            chart.child(
                gpui::div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
        })
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    if kind.circular() {
                        paint_circle(kind, &data, bounds, colors.bg, w);
                    } else {
                        paint_cartesian(kind, &data, bounds, colors.line, w);
                    }
                },
            )
            .flex_1()
            .w_full(),
        )
        .when_some(axis_labels, |chart, labels| {
            chart.child(
                ui::row()
                    .px(px(12.))
                    .text_color(colors.muted)
                    .text_size(px(10.))
                    .debug_selector(move || {
                        format!("sheet-chart-labels-{}-{}", chart_key.0, chart_key.1)
                    })
                    .children(labels.into_iter().map(|label| {
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_center()
                            .child(label)
                    })),
            )
        })
        .when(!legend.is_empty(), |chart| {
            chart.child(
                ui::row()
                    .pt_1()
                    .gap_2()
                    .flex_wrap()
                    .text_size(px(10.))
                    .children(legend.into_iter().enumerate().map(|(index, label)| {
                        ui::row()
                            .gap_1()
                            .child(gpui::div().size(px(7.)).bg(series_color(index)))
                            .child(label)
                    })),
            )
        })
}

fn paint_circle(
    kind: ChartKind,
    data: &ChartData,
    bounds: Bounds<Pixels>,
    bg: Rgba,
    w: &mut Window,
) {
    let center = bounds.center();
    let radius = (bounds.size.height.min(bounds.size.width) - px(12.)) / 2.;
    let values = &data.series[0].values;
    let max = values.iter().flatten().copied().fold(0., f64::max);
    let total: f64 = values.iter().flatten().map(|value| value / max).sum();
    let mut start = -std::f64::consts::FRAC_PI_2;
    for (index, value) in values.iter().enumerate() {
        let Some(value) = value.filter(|value| *value > 0.) else {
            continue;
        };
        let span = std::f64::consts::TAU * (value / max) / total;
        let segments = (span * 20.).ceil() as usize;
        let mut shape = PathBuilder::fill();
        shape.move_to(center);
        for segment in 0..=segments {
            let angle = start + span * segment as f64 / segments as f64;
            shape.line_to(point(
                center.x + radius * angle.cos() as f32,
                center.y + radius * angle.sin() as f32,
            ));
        }
        shape.close();
        if let Ok(path) = shape.build() {
            w.paint_path(path, series_color(index));
        }
        start += span;
    }
    if kind == ChartKind::Doughnut {
        let mut hole = PathBuilder::fill();
        let radius = radius * 0.55;
        for index in 0..=96 {
            let angle = std::f32::consts::TAU * index as f32 / 96.;
            let position = point(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            );
            if index == 0 {
                hole.move_to(position);
            } else {
                hole.line_to(position);
            }
        }
        hole.close();
        if let Ok(path) = hole.build() {
            w.paint_path(path, bg);
        }
    }
}

fn paint_cartesian(
    kind: ChartKind,
    data: &ChartData,
    bounds: Bounds<Pixels>,
    ink: Rgba,
    w: &mut Window,
) {
    let (min, max) = limits(
        data.series
            .iter()
            .flat_map(|series| series.values.iter().flatten().copied())
            .chain([0.]),
    );
    let (x_min, x_max) = limits(data.x_values.iter().flatten().copied());
    let plot = Bounds::from_corners(
        bounds.origin + point(px(12.), px(9.)),
        point(bounds.right() - px(12.), bounds.bottom() - px(9.)),
    );
    let horizontal = kind == ChartKind::Bar;
    let slot = if horizontal {
        plot.size.height
    } else {
        plot.size.width
    } / data.labels.len() as f32;
    let edge = |value| ratio(value, min, max);
    let zero = if horizontal {
        plot.left() + plot.size.width * edge(0.)
    } else {
        plot.bottom() - plot.size.height * edge(0.)
    };
    let line = if horizontal {
        Bounds::from_corners(point(zero, plot.top()), point(zero + px(1.), plot.bottom()))
    } else {
        Bounds::from_corners(point(plot.left(), zero), point(plot.right(), zero + px(1.)))
    };
    w.paint_quad(fill(line, ink));
    let series_count = data.series.len() as f32;
    for (index, series) in data.series.iter().enumerate() {
        let ink = series_color(index);
        let bar = slot * 0.79 / series_count;
        let mut points = Vec::new();
        for (i, value) in series.values.iter().enumerate() {
            let Some(value) = value else {
                paint_segment(kind, &mut points, zero, ink, w);
                continue;
            };
            let offset = slot * i as f32;
            let y = plot.bottom() - plot.size.height * edge(*value);
            match kind {
                ChartKind::Bar => {
                    let x = plot.left() + plot.size.width * edge(*value);
                    let row = plot.top() + offset + slot * 0.1 + bar * index as f32;
                    w.paint_quad(fill(
                        Bounds::from_corners(
                            point(zero.min(x), row),
                            point(zero.max(x), row + bar),
                        ),
                        ink,
                    ));
                }
                ChartKind::Column => {
                    let x = plot.left() + offset + slot * 0.1 + bar * index as f32;
                    w.paint_quad(fill(
                        Bounds::from_corners(point(x, zero.min(y)), point(x + bar, zero.max(y))),
                        ink,
                    ));
                }
                ChartKind::Scatter => {
                    if let Some(x) = data.x_values[i] {
                        let x = plot.left() + plot.size.width * ratio(x, x_min, x_max);
                        w.paint_quad(fill(
                            Bounds::from_corners(
                                point(x - px(2.), y - px(2.)),
                                point(x + px(2.), y + px(2.)),
                            ),
                            ink,
                        ));
                    }
                }
                _ => points.push(point(plot.left() + offset + slot / 2., y)),
            }
        }
        paint_segment(kind, &mut points, zero, ink, w);
    }
}

fn paint_segment(
    kind: ChartKind,
    points: &mut Vec<gpui::Point<Pixels>>,
    zero: Pixels,
    color: Rgba,
    w: &mut Window,
) {
    let Some(first) = points.first().copied() else {
        return;
    };
    if kind == ChartKind::Area {
        let mut area = PathBuilder::fill();
        area.move_to(point(first.x, zero));
        for &position in points.iter() {
            area.line_to(position);
        }
        area.line_to(point(points.last().unwrap().x, zero));
        area.close();
        if let Ok(path) = area.build() {
            w.paint_path(path, color.opacity(0.4));
        }
    }
    let mut line = PathBuilder::stroke(px(2.));
    line.move_to(first);
    for &position in &points[1..] {
        line.line_to(position);
    }
    if let Ok(path) = line.build() {
        w.paint_path(path, color);
    }
    points.clear();
}

fn limits(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), n| {
        (min.min(n), max.max(n))
    })
}

fn ratio(value: f64, min: f64, max: f64) -> f32 {
    let scale = min.abs().max(max.abs()).max(f64::MIN_POSITIVE);
    let span = max / scale - min / scale;
    if span == 0. {
        0.5
    } else {
        ((value / scale - min / scale) / span) as f32
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
        VisualTestContext, size,
    };
    use skaf_sheets_engine::{CellValue, WorkbookSession, new_workbook};

    use super::*;
    use crate::{PreparedOffice, Root, document::Target};

    #[test]
    fn inserts_selects_and_resizes_a_worksheet_chart() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_SHEET_CHART_CAPTURE").map(PathBuf::from);
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
        }
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("Chart sample.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 2, 0, CellValue::Text("Month"))?;
        book.set_cell(0, 2, 1, CellValue::Text("Units"))?;
        for (index, (month, number)) in [("Jan", 12.), ("Feb", 17.), ("Mar", 15.), ("Apr", 24.)]
            .into_iter()
            .enumerate()
        {
            book.set_cell(0, index as u32 + 3, 0, CellValue::Text(month))?;
            book.set_cell(0, index as u32 + 3, 1, CellValue::Number(number))?;
        }
        let source_bytes = book.save_bytes()?;
        std::fs::write(&file, &source_bytes)?;
        let prepared = PreparedOffice::open(file.clone())?;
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
            .open_window(size(px(1250.), px(660.)), |w, cx| {
                let book = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(book.clone());
                cx.new(|cx| Root::new(book, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        let mut view = VisualTestContext::from_window(window, &app);
        let capture = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            if let Some(output) = &output {
                cx.capture_screenshot(window)?.save(output.join(name))?;
            }
            Ok(())
        };
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.go_to_range((0, 2, 0), (0, 6, 1), w, cx);
                view.open_sheet_chart(Some(ChartKind::Column), w, cx);
            })
        })?;
        capture(&mut cx, "chart-dialog.png")?;
        let insert = view.debug_bounds("sheets-insert-chart-apply").unwrap();
        view.simulate_click(insert.center(), Modifiers::default());
        capture(&mut cx, "chart-on-sheet.png")?;
        let chart = view.debug_bounds("sheet-chart-2-3").unwrap();
        assert!(view.debug_bounds("sheet-chart-labels-2-3").is_some());
        assert!(view.debug_bounds("sheet-chart-resize-1-1").is_none());
        if let Some(output) = &output {
            let bytes =
                view.update(|_, cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
            std::fs::write(output.join("original-chart.xlsx"), bytes)?;
        }
        view.simulate_click(chart.center(), Modifiers::default());
        capture(&mut cx, "chart-selected.png")?;
        assert!(view.debug_bounds("sheet-chart-rotate").is_none());
        for handle in [
            "sheet-chart-resize--1--1",
            "sheet-chart-resize-0--1",
            "sheet-chart-resize-1--1",
            "sheet-chart-resize--1-0",
            "sheet-chart-resize-1-0",
            "sheet-chart-resize--1-1",
            "sheet-chart-resize-0-1",
            "sheet-chart-resize-1-1",
        ] {
            assert!(view.debug_bounds(handle).is_some(), "Missing {handle}");
        }
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert_eq!(editor.selection, Some(Target::Cell(0, 2, 0)));
            assert!(editor.selected_range().is_none());
            let book = editor.workbook_session().unwrap();
            assert_eq!(book.worksheet_charts(0).len(), 1);
        });
        view.simulate_keystrokes("escape");
        capture(&mut cx, "chart-escape.png")?;
        assert!(view.debug_bounds("sheet-chart-resize-1-1").is_none());
        view.simulate_click(chart.center(), Modifiers::default());
        capture(&mut cx, "chart-selected.png")?;

        let handle = view
            .debug_bounds("sheet-chart-resize-1-1")
            .unwrap()
            .center();
        view.simulate_mouse_down(handle, MouseButton::Left, Modifiers::default());
        capture(&mut cx, "chart-grabbed.png")?;
        let delta = point(px(100.), px(56.));
        for step in 1..=12 {
            view.simulate_mouse_move(
                handle + delta * (step as f32 / 12.),
                MouseButton::Left,
                Modifiers::default(),
            );
            capture(&mut cx, &format!("chart-drag-{step:02}.png"))?;
        }
        let preview = view.debug_bounds("sheet-chart-2-3").unwrap();
        assert_eq!(preview.origin, chart.origin);
        assert_eq!(
            preview.size,
            size(chart.size.width + delta.x, chart.size.height + delta.y)
        );
        view.simulate_mouse_up(handle + delta, MouseButton::Left, Modifiers::default());
        capture(&mut cx, "chart-resized.png")?;
        assert_eq!(view.debug_bounds("sheet-chart-2-3"), Some(preview));
        let bytes =
            view.update(|_, cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
        let reopened = WorkbookSession::open(bytes.clone().into())?;
        let saved_chart = &reopened.worksheet_charts(0)[0];
        assert_eq!(saved_chart.anchor, (2, 3));
        assert!((saved_chart.size.0 - f32::from(preview.size.width)).abs() < 0.5);
        assert!((saved_chart.size.1 - f32::from(preview.size.height)).abs() < 0.5);
        if let Some(output) = &output {
            std::fs::write(output.join("resized-chart.xlsx"), bytes)?;
        }

        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.step_history(false, w, cx));
        })?;
        capture(&mut cx, "chart-undo.png")?;
        assert_eq!(view.debug_bounds("sheet-chart-2-3"), Some(chart));
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.step_history(true, w, cx));
        })?;
        capture(&mut cx, "chart-redo.png")?;
        assert_eq!(view.debug_bounds("sheet-chart-2-3"), Some(preview));

        let cell = view.debug_bounds("sheet-cell-B2").unwrap();
        view.simulate_click(cell.center(), Modifiers::default());
        capture(&mut cx, "chart-deselected.png")?;
        assert!(view.debug_bounds("sheet-chart-resize-1-1").is_none());
        view.update(|_, cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 1, 1))));
        let center = preview.center();
        let delta = point(px(20.), px(12.));
        view.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
        capture(&mut cx, "chart-move-grabbed.png")?;
        view.simulate_mouse_move(center + delta, MouseButton::Left, Modifiers::default());
        capture(&mut cx, "chart-move-preview.png")?;
        let moved = view.debug_bounds("sheet-chart-2-3").unwrap();
        assert_eq!(moved.origin, preview.origin + delta);
        assert_eq!(moved.size, preview.size);
        view.simulate_mouse_up(center + delta, MouseButton::Left, Modifiers::default());
        capture(&mut cx, "chart-moved.png")?;
        assert_eq!(view.debug_bounds("sheet-chart-2-3"), Some(moved));
        let bytes =
            view.update(|_, cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
        let saved = WorkbookSession::open(bytes.clone().into())?;
        assert_eq!(saved.worksheet_charts(0)[0].offset, (20., 12.));
        assert_eq!(saved.worksheet_charts(0)[0].size, saved_chart.size);
        if let Some(output) = &output {
            std::fs::write(output.join("moved-chart.xlsx"), bytes)?;
        }
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.step_history(false, w, cx));
        })?;
        capture(&mut cx, "chart-undo-move.png")?;
        assert_eq!(view.debug_bounds("sheet-chart-2-3"), Some(preview));
        assert_eq!(std::fs::read(file)?, source_bytes);
        Ok(())
    }
}
