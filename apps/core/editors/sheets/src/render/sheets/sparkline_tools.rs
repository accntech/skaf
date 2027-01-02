use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Context, Div, PathBuilder, Pixels, Window, canvas, fill, point, prelude::*, px,
    rgb,
};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::SparklineKind;

use super::OfficeView;
use crate::document::Edits;

impl OfficeView {
    pub(super) fn open_sheet_sparklines(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let range = range.merge();
        let sheet = self.index;
        let revision = self.history.revision();
        let kind = Rc::new(Cell::new(SparklineKind::Line));
        let rows = Rc::new(Cell::new(range.last_col > range.first_col));
        let view = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let body = ui::col().gap_2()
                .child("Use the selection as source data. Sparklines go in the first empty column to the right or the first row below.")
                .child(ui::row().gap_2().children([(SparklineKind::Line, "Line"), (SparklineKind::Column, "Column"),
                    (SparklineKind::WinLoss, "Win/Loss")].map(|(value, text)| choice(value, text, &kind))))
                .child(ui::row().gap_2().children([(true, "One per row"), (false, "One per column")]
                    .map(|(value, text)| choice(value, text, &rows))));
            let apply = {
                let (kind, rows, view) = (kind.clone(), rows.clone(), view.clone());
                move |w: &mut Window, cx: &mut App| {
                    let (kind, rows) = (kind.get(), rows.get());
                    let _ = view.update(cx, |view, cx| {
                        if view.index != sheet || view.history.revision() != revision || !view.allow_navigation(cx) {
                            view.set_sheet_error(anyhow::anyhow!("The worksheet changed. Open Sparklines again."), cx);
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else { return; };
                        view.run(w, cx, move || {
                            let count = book.insert_sparklines(sheet, range, kind, rows)?;
                            Ok((book, count))
                        }, |view, (book, count), w, cx| {
                            if let Some(opened) = &mut view.opened {
                                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                let weight = previous.snapshot_weight();
                                view.history.apply(previous, weight);
                                view.status = Some((false, if count == 1 { "Inserted one sparkline.".into() } else { format!("Inserted {count} sparklines.") }));
                                view.refresh_sheet_results(w, cx);
                            }
                        });
                    });
                    true
                }
            };
            let button = ui::action_button("sheets-sparkline-insert", "Insert", {
                let apply = apply.clone();
                move |_, w, cx| { if apply(w, cx) { w.close_dialog(cx); } }
            }).primary().labeled("", "Insert");
            ui::dialog::form(dialog, "sheets-sparklines", "Sparklines", body, button, ui::palette(app))
                .width(px(405.)).on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

fn choice<T: Copy + Eq + 'static>(
    value: T,
    label: &'static str,
    state: &Rc<Cell<T>>,
) -> ui::Button {
    let selected = state.get() == value;
    let state = state.clone();
    ui::action_button(label, label, move |_, w, _| {
        state.set(value);
        w.refresh();
    })
    .outline()
    .selected(selected)
    .labeled("", label)
}

pub(in crate::render) fn sparkline_element(
    cell: (u32, u32),
    kind: SparklineKind,
    color: u32,
    values: Vec<Option<f64>>,
    bounds: Bounds<Pixels>,
) -> Div {
    let ink = rgb(color);
    gpui::div()
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
        .debug_selector(move || format!("sheet-sparkline-{}-{}", cell.0, cell.1))
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    if values.is_empty()
                        || bounds.size.width <= px(4.)
                        || bounds.size.height <= px(4.)
                    {
                        return;
                    }
                    let size = bounds.size - gpui::size(px(4.), px(4.));
                    let origin = bounds.origin + point(px(2.), px(2.));
                    let mut min = if kind == SparklineKind::Line {
                        f64::INFINITY
                    } else {
                        0.
                    };
                    let mut max = if kind == SparklineKind::Line {
                        f64::NEG_INFINITY
                    } else {
                        0.
                    };
                    for value in values.iter().flatten() {
                        min = min.min(*value);
                        max = max.max(*value);
                    }
                    if !min.is_finite() || !max.is_finite() {
                        return;
                    }
                    if kind == SparklineKind::WinLoss {
                        min = -1.;
                        max = 1.;
                    }
                    let scale = min.abs().max(max.abs()).max(f64::MIN_POSITIVE);
                    let extent = max / scale - min / scale;
                    let y = |value: f64| {
                        let offset = if extent == 0. {
                            0.5
                        } else {
                            ((max / scale - value / scale) / extent) as f32
                        };
                        origin.y + size.height * offset
                    };
                    let pitch = size.width / values.len() as f32;
                    if kind == SparklineKind::Line {
                        let mut path = PathBuilder::stroke(px(1.2));
                        let mut continues = false;
                        for (index, value) in values.iter().enumerate() {
                            if let Some(value) = value {
                                let p = point(origin.x + pitch * (0.5 + index as f32), y(*value));
                                if continues {
                                    path.line_to(p);
                                } else {
                                    path.move_to(p);
                                }
                                continues = true;
                            } else {
                                continues = false;
                            }
                        }
                        if let Ok(path) = path.build() {
                            w.paint_path(path, ink);
                        }
                    } else {
                        let baseline = y(0.);
                        for (index, value) in values.iter().enumerate() {
                            let Some(value) = value else {
                                continue;
                            };
                            if *value == 0. {
                                continue;
                            }
                            let x = origin.x + pitch * (index as f32 + 0.1);
                            let end = y(if kind == SparklineKind::WinLoss {
                                value.signum()
                            } else {
                                *value
                            });
                            w.paint_quad(fill(
                                Bounds::from_corners(
                                    point(x, baseline.min(end)),
                                    point(x + pitch * 0.8, baseline.max(end)),
                                ),
                                ink,
                            ));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
}
