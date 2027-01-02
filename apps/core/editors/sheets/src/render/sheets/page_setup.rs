//! Edit a worksheet's saved print layout.
use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Div, Entity, SharedString, Window, prelude::*, px};
use gpui_component::{
    IndexPath, WindowExt as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use skaf_sheets_engine::{PageMargins, PageOrientation, PageScale, PageSetup};
use ui::{InputState, action_button, col, row};

use super::OfficeView;
use crate::document::Edits;

type Choice = Entity<SelectState<SearchableVec<SharedString>>>;

const ORIENTATIONS: [(PageOrientation, &str); 3] = [
    (PageOrientation::Automatic, "Use printer setting"),
    (PageOrientation::Portrait, "Portrait"),
    (PageOrientation::Landscape, "Landscape"),
];
const PAPER: [(Option<u32>, &str); 8] = [
    (None, "Use printer setting"),
    (Some(1), "Letter"),
    (Some(5), "Legal"),
    (Some(3), "Tabloid"),
    (Some(7), "Executive"),
    (Some(8), "A3"),
    (Some(9), "A4"),
    (Some(11), "A5"),
];
const MARGIN_NAMES: [&str; 6] = ["Left", "Right", "Top", "Bottom", "Header", "Footer"];

#[derive(Clone)]
struct PageSetupForm {
    orientation: Choice,
    paper: Choice,
    paper_sizes: Vec<Option<u32>>,
    margins: [Entity<InputState>; 6],
    gridlines: Rc<Cell<bool>>,
    headings: Rc<Cell<bool>>,
    scaling: Choice,
    percent: Entity<InputState>,
    fit_width: Entity<InputState>,
    fit_height: Entity<InputState>,
}

impl OfficeView {
    pub(super) fn open_sheet_page_setup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let Some(book) = self.workbook_session() else {
            return;
        };
        if book.sheet_protected(sheet) {
            self.set_sheet_error(
                anyhow::anyhow!("Unprotect the worksheet before changing its page setup."),
                cx,
            );
            return;
        }
        let setup = match book.page_setup(sheet) {
            Ok(setup) => setup,
            Err(error) => {
                self.set_sheet_error(error.into(), cx);
                return;
            }
        };
        let form = PageSetupForm::new(setup, w, cx);
        let invalid = Rc::new(Cell::new(None::<&'static str>));
        let editor = cx.weak_entity();
        let colors = ui::palette(cx);
        w.open_dialog(cx, move |dialog, _, cx| {
            let body = form.render(cx).when_some(invalid.get(), |body, error| {
                body.child(gpui::div().text_color(colors.danger).child(error))
            });
            let apply = {
                let form = form.clone();
                let invalid = invalid.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let settings = match form.settings(cx) {
                        Ok(settings) => settings,
                        Err(error) => {
                            invalid.set(Some(error));
                            w.refresh();
                            return false;
                        }
                    };
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || view.history.revision() != revision {
                            view.set_sheet_error(
                                anyhow::anyhow!("The workbook changed. Open Page Setup again."),
                                cx,
                            );
                        } else {
                            view.apply_sheet_page_setup(sheet, settings, w, cx);
                        }
                    });
                    true
                }
            };
            let primary = action_button("sheets-page-setup-apply", "Apply", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Apply");
            ui::dialog::form(
                dialog,
                "sheets-page-setup",
                "Page Setup",
                body,
                primary,
                colors,
            )
            .width(px(440.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    fn apply_sheet_page_setup(
        &mut self,
        sheet: usize,
        setup: PageSetup,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_sheet_print_settings(
            "Page setup updated.",
            move |book| book.set_page_setup(sheet, setup),
            w,
            cx,
        );
    }

    pub(super) fn set_sheet_print_area(
        &mut self,
        clear: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let area = if clear {
            None
        } else {
            let Some(range) = self.selected_range() else {
                return;
            };
            Some(range.merge())
        };
        let sheet = self.index;
        let status = if clear {
            "Print area cleared."
        } else {
            "Print area set."
        };
        self.change_sheet_print_settings(
            status,
            move |book| book.set_print_area(sheet, area),
            w,
            cx,
        );
    }

    pub(super) fn change_sheet_print_settings(
        &mut self,
        status: &'static str,
        edit: impl FnOnce(
            &mut skaf_sheets_engine::WorkbookSession,
        ) -> Result<bool, skaf_sheets_engine::Error>
        + Send
        + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(edit(&mut book)?.then_some(book)),
            move |view, book, w, cx| {
                if let Some(book) = book
                    && let Some(opened) = &mut view.opened
                {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.status = Some((false, status.into()));
                    view.refresh_sheet_results(w, cx);
                }
                view.sheets.grid.focus(w, cx);
            },
        );
    }
}

impl PageSetupForm {
    fn new(setup: PageSetup, w: &mut Window, cx: &mut App) -> Self {
        let orientation = ORIENTATIONS
            .iter()
            .position(|(mode, _)| *mode == setup.orientation)
            .unwrap_or(0);
        let mut paper_sizes: Vec<_> = PAPER.iter().map(|(size, _)| *size).collect();
        let mut paper_names: Vec<SharedString> = PAPER
            .iter()
            .map(|(_, label)| SharedString::from(*label))
            .collect();
        let paper = paper_sizes
            .iter()
            .position(|&size| size == setup.paper_size)
            .unwrap_or_else(|| {
                let index = paper_sizes.len();
                paper_sizes.push(setup.paper_size);
                paper_names.push(
                    format!(
                        "Current paper size ({})",
                        setup.paper_size.unwrap_or_default()
                    )
                    .into(),
                );
                index
            });
        let PageMargins {
            left,
            right,
            top,
            bottom,
            header,
            footer,
        } = setup.margins;
        let (scaling, percent, fit_width, fit_height) = match setup.scale {
            PageScale::Percent(percent) => (0, percent, 1, 1),
            PageScale::Fit { width, height } => (1, 100, width, height),
        };
        Self {
            orientation: choice(
                ORIENTATIONS.map(|(_, name)| name.into()).into(),
                orientation,
                w,
                cx,
            ),
            paper: choice(paper_names, paper, w, cx),
            paper_sizes,
            margins: [left, right, top, bottom, header, footer]
                .map(|value| field_state(value, w, cx)),
            gridlines: Rc::new(Cell::new(setup.print_gridlines)),
            headings: Rc::new(Cell::new(setup.print_headings)),
            scaling: choice(
                vec!["Scale by percentage".into(), "Fit to pages".into()],
                scaling,
                w,
                cx,
            ),
            percent: field_state(percent, w, cx),
            fit_width: field_state(fit_width, w, cx),
            fit_height: field_state(fit_height, w, cx),
        }
    }

    fn settings(&self, cx: &App) -> Result<PageSetup, &'static str> {
        let mut margins = [0.; 6];
        for (value, input) in margins.iter_mut().zip(&self.margins) {
            *value = input
                .read(cx)
                .value()
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && *value >= 0.)
                .ok_or("Enter nonnegative margins in inches.")?;
        }
        let [left, right, top, bottom, header, footer] = margins;
        let scale = if index(&self.scaling, cx) == 0 {
            let percent = self
                .percent
                .read(cx)
                .value()
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|value| (10..=400).contains(value))
                .ok_or("Enter a scale between 10% and 400%.")?;
            PageScale::Percent(percent)
        } else {
            let pages = |field: &Entity<InputState>| {
                field
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| "Enter a whole number of pages. Use 0 for automatic.")
            };
            PageScale::Fit {
                width: pages(&self.fit_width)?,
                height: pages(&self.fit_height)?,
            }
        };
        Ok(PageSetup {
            orientation: ORIENTATIONS[index(&self.orientation, cx)].0,
            paper_size: self.paper_sizes[index(&self.paper, cx)],
            margins: PageMargins {
                left,
                right,
                top,
                bottom,
                header,
                footer,
            },
            print_gridlines: self.gridlines.get(),
            print_headings: self.headings.get(),
            scale,
        })
    }

    fn render(&self, cx: &App) -> Div {
        let page = row()
            .gap_2()
            .child(picker("Orientation", &self.orientation))
            .child(picker("Paper size", &self.paper));
        let margins = col().gap_2().child("Margins (inches)").children(
            self.margins
                .chunks_exact(2)
                .zip(MARGIN_NAMES.chunks_exact(2))
                .map(|(fields, names)| {
                    row()
                        .gap_2()
                        .child(text_field(names[0], &fields[0]))
                        .child(text_field(names[1], &fields[1]))
                }),
        );
        let scaling = col().gap_2().child(picker("Scaling", &self.scaling)).child(
            if index(&self.scaling, cx) == 0 {
                text_field("Scale (%)", &self.percent)
            } else {
                col()
                    .gap_1()
                    .child(
                        row()
                            .gap_2()
                            .child(text_field("Pages wide", &self.fit_width))
                            .child(text_field("Pages tall", &self.fit_height)),
                    )
                    .child(gpui::div().text_size(px(12.)).child("Use 0 for automatic."))
            },
        );
        col()
            .gap_3()
            .child(page)
            .child(margins)
            .child(scaling)
            .child(
                row()
                    .gap_3()
                    .child(checkbox(
                        "sheets-print-gridlines",
                        "Print gridlines",
                        &self.gridlines,
                    ))
                    .child(checkbox(
                        "sheets-print-headings",
                        "Print headings",
                        &self.headings,
                    )),
            )
    }
}

fn choice(labels: Vec<SharedString>, selected: usize, w: &mut Window, cx: &mut App) -> Choice {
    let entity = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(labels),
            Some(IndexPath::new(selected)),
            w,
            cx,
        )
        .searchable(false)
    });
    let window = w.window_handle();
    cx.subscribe(&entity, move |_, _: &SelectEvent<_>, cx| {
        let _ = window.update(cx, |_, w, _| w.refresh());
    })
    .detach();
    entity
}

fn index(choice: &Choice, cx: &App) -> usize {
    choice
        .read(cx)
        .selected_index(cx)
        .map_or(0, |index| index.row)
}

fn picker(label: &'static str, state: &Choice) -> Div {
    col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(label)
        .child(Select::new(state).accessibility_label(label).w_full())
}

fn field_state(value: impl ToString, w: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).default_value(value.to_string()))
}

fn text_field(label: &'static str, state: &Entity<InputState>) -> Div {
    col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(label)
        .child(ui::field(state, false, |input| input.aria_label(label)))
}

fn checkbox(
    id: &'static str,
    label: &'static str,
    value: &Rc<Cell<bool>>,
) -> impl IntoElement + use<> {
    let value = value.clone();
    ui::Checkbox::new(id, label, value.get(), move |checked, w, _| {
        value.set(*checked);
        w.refresh();
    })
}
