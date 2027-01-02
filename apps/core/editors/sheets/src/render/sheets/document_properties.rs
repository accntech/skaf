//! Controls and navigation for the Sheets Document Properties inspector.

use anyhow::{Context as _, Result, ensure};
use gpui::{App, Context, Div, Entity, Focusable, Global, Window, div, prelude::*, px};
use gpui_component::{
    WindowExt as _,
    input::{InputEvent, InputState, Textarea, TextareaState},
};
use skaf_sheets_engine::{CalculationMode, CellState};
use ui::{Button, Checkbox, Colors, action_button, col, icon, row};

use super::{OfficeView, SheetPanel};

const MAX_LISTS: usize = 64;
const MAX_LIST_ITEMS: usize = 128;
const MAX_ENTRY_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::render) enum Category {
    Calculation,
    ErrorChecking,
    CustomLists,
    AutoComplete,
    TablesFilters,
}

impl Category {
    const ALL: [Self; 5] = [
        Self::Calculation,
        Self::ErrorChecking,
        Self::CustomLists,
        Self::AutoComplete,
        Self::TablesFilters,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Calculation => "Calculation",
            Self::ErrorChecking => "Error Checking",
            Self::CustomLists => "Custom Lists",
            Self::AutoComplete => "AutoComplete",
            Self::TablesFilters => "Tables & Filters",
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Calculation => "sum",
            Self::ErrorChecking => "list-checks",
            Self::CustomLists => "list",
            Self::AutoComplete => "autofill",
            Self::TablesFilters => "table",
        }
    }
}

#[derive(Default)]
pub(super) struct DocumentPropertiesState {
    category: Option<Category>,
    entries: Option<Entity<TextareaState>>,
    editing_list: Option<Vec<String>>,
    list_error: Option<String>,
}

impl DocumentPropertiesState {
    pub(super) fn focused_input(&self, w: &Window, cx: &App) -> bool {
        self.entries
            .as_ref()
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(w))
    }
}

#[derive(Clone, Copy)]
pub(super) struct AuditOptions {
    errors: bool,
    stale: bool,
    unavailable: bool,
}

impl Default for AuditOptions {
    fn default() -> Self {
        Self {
            errors: true,
            stale: true,
            unavailable: true,
        }
    }
}

impl AuditOptions {
    pub(super) fn includes(self, state: CellState) -> bool {
        match state {
            CellState::Error => self.errors,
            CellState::Stale => self.stale,
            CellState::Unavailable => self.unavailable,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::render) struct CompletionOptions {
    pub(in crate::render) enabled: bool,
    pub(in crate::render) minimum_letters: usize,
}

impl Default for CompletionOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            minimum_letters: 1,
        }
    }
}

#[derive(Default)]
struct Settings {
    audit: AuditOptions,
    completion: CompletionOptions,
    lists: Vec<Vec<String>>,
    group_filter_dates: bool,
    expand_table_rows: bool,
}

impl Global for Settings {}

pub(super) fn audit_options(cx: &App) -> AuditOptions {
    cx.try_global::<Settings>()
        .map_or_else(AuditOptions::default, |settings| settings.audit)
}

pub(in crate::render) fn completion_options(cx: &App) -> CompletionOptions {
    cx.try_global::<Settings>()
        .map_or_else(CompletionOptions::default, |settings| settings.completion)
}

pub(in crate::render) fn custom_lists(cx: &App) -> &[Vec<String>] {
    cx.try_global::<Settings>()
        .map_or(&[], |settings| settings.lists.as_slice())
}

pub(in crate::render) fn group_filter_dates(cx: &App) -> bool {
    cx.try_global::<Settings>()
        .is_some_and(|settings| settings.group_filter_dates)
}

pub(in crate::render) fn expand_table_rows(cx: &App) -> bool {
    cx.try_global::<Settings>()
        .is_some_and(|settings| settings.expand_table_rows)
}

fn update_settings(cx: &mut Context<OfficeView>, update: impl FnOnce(&mut Settings)) {
    if !cx.has_global::<Settings>() {
        cx.set_global(Settings::default());
    }
    update(cx.global_mut::<Settings>());
    cx.notify();
}

fn read_iteration_limits(count: &str, delta: &str) -> Option<(u32, f64)> {
    let count: u32 = count.trim().parse().ok()?;
    let delta: f64 = delta.trim().parse().ok()?;
    ((1..=32767).contains(&count) && delta.is_finite() && delta >= 0.).then_some((count, delta))
}

fn list_from_items(items: impl IntoIterator<Item = String>) -> Result<Vec<String>> {
    let mut list = Vec::new();
    for item in items {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        ensure!(
            !item.contains(['\r', '\n']) && item.len() <= MAX_ENTRY_BYTES,
            "Keep each list item on one line and under {MAX_ENTRY_BYTES} bytes."
        );
        ensure!(
            list.len() < MAX_LIST_ITEMS,
            "A custom list can have at most {MAX_LIST_ITEMS} items."
        );
        list.push(item.to_owned());
    }
    ensure!(list.len() >= 2, "Enter at least two list items.");
    Ok(list)
}

impl OfficeView {
    pub(super) fn sheet_document_properties_title(&self) -> &'static str {
        self.sheets
            .document_properties
            .category
            .map_or("Document Properties", Category::title)
    }

    pub(super) fn open_sheet_document_properties(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheets.document_properties.category = None;
        self.open_sheet_panel(SheetPanel::DocumentProperties, w, cx);
    }

    pub(super) fn back_from_sheet_document_properties(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sheets.document_properties.category.take().is_some() {
            w.focus(&self.focus, cx);
            cx.notify();
        } else {
            self.open_sheet_panel(SheetPanel::Tools, w, cx);
        }
    }

    pub(in crate::render) fn open_sheet_preference(
        &mut self,
        category: Category,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if category == Category::CustomLists && self.sheets.document_properties.entries.is_none() {
            let input = cx.new(|cx| TextareaState::new(w, cx).placeholder("One entry per line"));
            cx.subscribe(&input, |view, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    view.sheets.document_properties.list_error = None;
                    cx.notify();
                }
            })
            .detach();
            self.sheets.document_properties.entries = Some(input);
        }
        self.sheets.document_properties.category = Some(category);
        self.open_sheet_panel(SheetPanel::DocumentProperties, w, cx);
    }

    pub(super) fn sheet_document_properties(&self, c: Colors, cx: &Context<Self>) -> Div {
        match self.sheets.document_properties.category {
            None => col()
                .debug_selector(|| "sheets-document-properties".into())
                .child(Self::group_caption("Formulas and Lists", c))
                .children(Category::ALL.map(|category| {
                    action_button(
                        ("sheets-document-property-category", category as usize),
                        category.title(),
                        cx.listener(move |view, _, w, cx| {
                            view.open_sheet_preference(category, w, cx)
                        }),
                    )
                    .debug_selector(move || {
                        format!("sheets-document-property-{}", category as usize)
                    })
                    .w_full()
                    .h(px(32.))
                    .px(px(4.))
                    .gap(px(5.))
                    .justify_start()
                    .child(icon(category.symbol(), 16.).text_color(c.accent))
                    .child(div().flex_1().min_w_0().truncate().child(category.title()))
                    .child(icon("chevron-right", 13.).text_color(c.muted))
                })),
            Some(Category::Calculation) => self.document_calculation(c, cx),
            Some(Category::ErrorChecking) => self.document_error_checking(c, cx),
            Some(Category::CustomLists) => self.document_custom_lists(c, cx),
            Some(Category::AutoComplete) => self.document_completion(c, cx),
            Some(Category::TablesFilters) => self.document_tables_filters(c, cx),
        }
    }

    fn document_calculation(&self, c: Colors, cx: &Context<Self>) -> Div {
        let can_calculate = !self.busy() && self.workbook_session().is_some();
        let workbook = self.workbook_session();
        let options = workbook
            .map(|book| book.calculation_options())
            .unwrap_or_default();
        let editor = cx.weak_entity();
        let date_system = Checkbox::new(
            "sheets-preferences-date-system",
            "Use 1904 date system",
            workbook.is_some_and(skaf_sheets_engine::WorkbookSession::uses_1904_date_system),
            move |checked, w, cx| {
                let checked = *checked;
                let _ = editor.update(cx, |view, cx| {
                    view.edit_workbook_settings(w, cx, move |book| {
                        book.set_1904_date_system(checked)
                    });
                });
            },
        )
        .enabled(can_calculate)
        .compact(c);
        let editor = cx.weak_entity();
        let before_saving = Checkbox::new(
            "sheets-preferences-calculate-on-save",
            "Recalculate before saving",
            workbook.is_some_and(skaf_sheets_engine::WorkbookSession::calculate_on_save),
            move |checked, w, cx| {
                let checked = *checked;
                let _ = editor.update(cx, |view, cx| {
                    view.edit_workbook_settings(w, cx, move |book| {
                        book.set_calculate_on_save(checked)
                    });
                });
            },
        )
        .enabled(can_calculate)
        .compact(c);
        let editor = cx.weak_entity();
        let iterative = Checkbox::new(
            "sheets-preferences-iterative",
            "Use iterative calculation",
            options.iterate,
            move |checked, w, cx| {
                let checked = *checked;
                let _ = editor.update(cx, |view, cx| {
                    view.edit_workbook_settings(w, cx, move |book| {
                        let mut options = book.calculation_options();
                        options.iterate = checked;
                        book.set_calculation_options(options)
                    });
                });
            },
        )
        .enabled(can_calculate)
        .compact(c);
        col()
            .gap_1()
            .child(Self::group_caption("Calculation mode", c))
            .children(
                [
                    (CalculationMode::Automatic, "Automatic"),
                    (CalculationMode::Manual, "Manual"),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (mode, label))| {
                    let selected = mode == options.mode;
                    action_button(
                        ("sheets-preferences-mode", index),
                        label,
                        cx.listener(move |view, _, w, cx| {
                            view.edit_workbook_settings(w, cx, move |book| {
                                let mut options = book.calculation_options();
                                options.mode = mode;
                                book.set_calculation_options(options)
                            });
                        }),
                    )
                    .debug_selector(move || format!("sheets-preferences-mode-{index}"))
                    .enabled(can_calculate)
                    .selected(selected)
                    .w_full()
                    .h(px(30.))
                    .px(px(4.))
                    .gap(px(5.))
                    .justify_start()
                    .child(div().flex_none().w(px(16.)).when(selected, |s| {
                        s.child(icon("check", 13.).text_color(c.accent))
                    }))
                    .child(div().min_w_0().truncate().child(label))
                }),
            )
            .when(
                options.mode == CalculationMode::AutomaticExceptDataTables,
                |body| {
                    body.child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(c.muted)
                            .child("Current workbook mode is Automatic except data tables."),
                    )
                },
            )
            .child(Self::group_caption("Iterative calculation", c))
            .child(iterative)
            .child(
                self.document_preference_action(
                    cx,
                    "sheets-preferences-iteration-limits",
                    "Iteration limits…",
                    "settings-2",
                    Self::open_iteration_limits,
                )
                .enabled(can_calculate && options.iterate),
            )
            .when(options.iterate, |body| {
                body.child(div().px_1().text_xs().text_color(c.muted).child(format!(
                    "{} iterations, maximum change {}",
                    options.iterate_count, options.iterate_delta
                )))
            })
            .child(Self::group_caption("Workbook settings", c))
            .child(before_saving)
            .child(date_system)
            .child(div().px_1().text_xs().text_color(c.muted).child(
                "Changing the date system changes displayed dates without changing stored numbers.",
            ))
            .child(Self::group_caption("Recalculate formulas", c))
            .child(
                self.document_preference_action(
                    cx,
                    "sheets-preferences-calculate",
                    "Calculate workbook",
                    "sum",
                    |view, w, cx| {
                        view.recalculate_workbook(w, cx);
                    },
                )
                .enabled(can_calculate),
            )
            .child(
                self.document_preference_action(
                    cx,
                    "sheets-preferences-calculate-open",
                    "Calculate open workbooks",
                    "sum",
                    |view, w, cx| {
                        view.recalculate_open_workbooks(w, cx);
                    },
                )
                .enabled(can_calculate),
            )
    }

    fn open_iteration_limits(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = self.workbook_session() else {
            return;
        };
        let options = book.calculation_options();
        let count =
            cx.new(|cx| InputState::new(w, cx).default_value(options.iterate_count.to_string()));
        let delta =
            cx.new(|cx| InputState::new(w, cx).default_value(options.iterate_delta.to_string()));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let parse = |app: &App| {
                read_iteration_limits(&count.read(app).value(), &delta.read(app).value())
            };
            let valid = parse(app).is_some();
            let apply = {
                let editor = editor.clone();
                let count = count.clone();
                let delta = delta.clone();
                move |w: &mut Window, app: &mut App| {
                    let Some((count, delta)) =
                        read_iteration_limits(&count.read(app).value(), &delta.read(app).value())
                    else {
                        return false;
                    };
                    let _ = editor.update(app, |view, cx| {
                        view.edit_workbook_settings(w, cx, move |book| {
                            let mut options = book.calculation_options();
                            options.iterate_count = count;
                            options.iterate_delta = delta;
                            book.set_calculation_options(options)
                        });
                    });
                    true
                }
            };
            let colors = ui::palette(app);
            let body = col()
                .gap_1()
                .child("Maximum iterations")
                .child(
                    ui::NumberControl::new(&count, "Maximum iterations", "")
                        .range(1., 32767., 1.)
                        .digits_only()
                        .build(),
                )
                .child("Maximum change")
                .child(
                    ui::NumberControl::new(&delta, "Maximum change", "")
                        .hide_step_buttons()
                        .build(),
                )
                .when(!valid, |body| {
                    body.child(div().text_sm().text_color(colors.danger).child(
                        "Enter 1 to 32,767 iterations and a finite, nonnegative maximum change.",
                    ))
                });
            let submit = action_button("sheets-iteration-limits-apply", "Apply", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .enabled(valid)
            .labeled("", "Apply")
            .primary();
            ui::dialog::form(
                dialog,
                "sheets-iteration-limits",
                "Iteration Limits",
                body,
                submit,
                colors,
            )
            .width(px(350.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    fn document_error_checking(&self, c: Colors, cx: &Context<Self>) -> Div {
        let options = audit_options(cx);
        let fields: [(_, _, _, fn(&mut AuditOptions, bool)); 3] = [
            (
                "sheets-preferences-formula-errors",
                "Formulas that result in an error",
                options.errors,
                |options, checked| options.errors = checked,
            ),
            (
                "sheets-preferences-stale",
                "Cells containing stale values",
                options.stale,
                |options, checked| options.stale = checked,
            ),
            (
                "sheets-preferences-unavailable",
                "Formulas with unavailable results",
                options.unavailable,
                |options, checked| options.unavailable = checked,
            ),
        ];
        col()
            .gap_1()
            .child(Self::group_caption("Show in Formula Audit", c))
            .children(fields.map(|(id, label, value, setter)| {
                let editor = cx.weak_entity();
                Checkbox::new(id, label, value, move |checked, _, cx| {
                    let _ = editor.update(cx, |_, cx| {
                        update_settings(cx, |settings| setter(&mut settings.audit, *checked));
                    });
                })
                .compact(c)
            }))
            .child(Self::group_caption("Applies to this Skaf session", c))
            .child(self.document_preference_action(
                cx,
                "sheets-preferences-open-audit",
                "Open Formula Audit",
                "list-checks",
                |view, w, cx| {
                    view.open_sheet_panel(SheetPanel::Audit, w, cx);
                },
            ))
    }

    fn document_completion(&self, c: Colors, cx: &Context<Self>) -> Div {
        let options = completion_options(cx);
        let editor = cx.weak_entity();
        col()
            .gap_1()
            .child(Self::group_caption("Formula entry", c))
            .child(
                Checkbox::new(
                    "sheets-preferences-completion",
                    "Suggest functions and named ranges",
                    options.enabled,
                    move |checked, _, cx| {
                        let _ = editor.update(cx, |_, cx| {
                            update_settings(cx, |settings| settings.completion.enabled = *checked);
                        });
                    },
                )
                .compact(c),
            )
            .child(
                row()
                    .px_2()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child("Minimum letters"))
                    .child(
                        action_button(
                            "sheets-preferences-completion-decrease",
                            "Decrease minimum letters",
                            cx.listener(|_, _, _, cx| {
                                update_settings(cx, |settings| {
                                    let minimum = &mut settings.completion.minimum_letters;
                                    *minimum = minimum.saturating_sub(1);
                                })
                            }),
                        )
                        .tool_icon("minus", "Decrease minimum letters")
                        .enabled(options.minimum_letters > 0 && options.enabled),
                    )
                    .child(div().px_1().child(options.minimum_letters.to_string()))
                    .child(
                        action_button(
                            "sheets-preferences-completion-increase",
                            "Increase minimum letters",
                            cx.listener(|_, _, _, cx| {
                                update_settings(cx, |settings| {
                                    let minimum = &mut settings.completion.minimum_letters;
                                    *minimum = (*minimum + 1).min(9);
                                })
                            }),
                        )
                        .tool_icon("plus", "Increase minimum letters")
                        .enabled(options.minimum_letters < 9 && options.enabled),
                    ),
            )
            .child(Self::group_caption("Applies to this Skaf session", c))
    }

    fn document_custom_lists(&self, c: Colors, cx: &Context<Self>) -> Div {
        let state = &self.sheets.document_properties;
        let current = custom_lists(cx);
        let editing = state
            .editing_list
            .as_ref()
            .filter(|list| current.contains(list));
        let valid_selection = self.selected_range().is_some_and(|range| {
            let (rows, cols) = range.dimensions();
            (rows == 1 || cols == 1) && rows.max(cols) as usize <= MAX_LIST_ITEMS
        });
        col()
            .gap_1()
            .child(Self::group_caption("Custom lists", c))
            .children(current.iter().enumerate().map(|(index, list)| {
                let current = list.clone();
                let selected = editing == Some(list);
                let label = list.join(", ");
                action_button(
                    ("sheets-preferences-custom-list", index),
                    label.clone(),
                    cx.listener(move |view, _, w, cx| {
                        view.select_custom_list(Some(current.clone()), w, cx);
                    }),
                )
                .w_full()
                .h(px(28.))
                .px(px(4.))
                .justify_start()
                .selected(selected)
                .child(div().flex_1().min_w_0().truncate().child(label))
            }))
            .child(self.document_preference_action(
                cx,
                "sheets-preferences-new-list",
                "New list",
                "plus",
                |view, w, cx| {
                    view.select_custom_list(None, w, cx);
                },
            ))
            .child(Self::group_caption("List entries", c))
            .children(state.entries.as_ref().map(|input| {
                Textarea::new(input)
                    .aria_label("List entries, one item per line")
                    .h(px(108.))
            }))
            .child(
                row()
                    .justify_end()
                    .gap_1()
                    .when(editing.is_some(), |row| {
                        row.child(
                            action_button(
                                "sheets-preferences-remove-list",
                                "Delete list",
                                cx.listener(|view, _, w, cx| view.delete_custom_list(w, cx)),
                            )
                            .outline()
                            .labeled("", "Delete"),
                        )
                    })
                    .child(
                        action_button(
                            "sheets-preferences-save-list",
                            "Save list",
                            cx.listener(|view, _, w, cx| view.save_custom_list(w, cx)),
                        )
                        .primary()
                        .labeled("", "Save list"),
                    ),
            )
            .child(
                self.document_preference_action(
                    cx,
                    "sheets-preferences-import-list",
                    "Import selected cells",
                    "clipboard",
                    |view, w, cx| {
                        view.import_custom_list(w, cx);
                    },
                )
                .enabled(valid_selection),
            )
            .when_some(state.list_error.as_ref(), |body, error| {
                body.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(c.danger)
                        .child(error.clone()),
                )
            })
            .child(Self::group_caption(
                "Used by autofill during this Skaf session",
                c,
            ))
    }

    fn document_tables_filters(&self, c: Colors, cx: &Context<Self>) -> Div {
        let tables = self
            .workbook_session()
            .map_or(0, |book| book.sheet_tables(self.index).count());
        let editor = cx.weak_entity();
        let table_editor = cx.weak_entity();
        col()
            .child(
                Checkbox::new(
                    "sheets-preferences-expand-table-rows",
                    "Expand tables when adding a row",
                    expand_table_rows(cx),
                    move |checked, _, cx| {
                        let _ = table_editor.update(cx, |_, cx| {
                            update_settings(cx, |settings| settings.expand_table_rows = *checked)
                        });
                    },
                )
                .compact(c),
            )
            .gap_1()
            .child(Self::group_caption("Tables on this sheet", c))
            .child(div().px_2().text_xs().child(tables.to_string()))
            .child(Self::group_caption("Filters", c))
            .child(
                Checkbox::new(
                    "sheets-preferences-group-filter-dates",
                    "Group dates when filtering",
                    group_filter_dates(cx),
                    move |checked, _, cx| {
                        let _ = editor.update(cx, |_, cx| {
                            update_settings(cx, |settings| settings.group_filter_dates = *checked);
                        });
                    },
                )
                .compact(c),
            )
            .child(Self::group_caption("Applies to this Skaf session", c))
            .child(
                self.document_preference_action(
                    cx,
                    "sheets-preferences-open-filter",
                    "Filter selected column",
                    "table",
                    |view, w, cx| {
                        if let Some(super::Target::Cell(_, row, column)) = view.selection
                            && !view.open_sheet_filter((row, column), w, cx)
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!("Select a filter header first."),
                                cx,
                            );
                        }
                    },
                )
                .enabled(matches!(self.selection, Some(super::Target::Cell(..)))),
            )
    }

    fn document_preference_action(
        &self,
        cx: &Context<Self>,
        id: &'static str,
        title: &'static str,
        symbol: &'static str,
        action: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Button {
        action_button(
            id,
            title,
            cx.listener(move |view, _, w, cx| action(view, w, cx)),
        )
        .debug_selector(move || id.into())
        .w_full()
        .h(px(32.))
        .px(px(4.))
        .gap(px(5.))
        .justify_start()
        .child(icon(symbol, 16.))
        .child(div().flex_1().min_w_0().truncate().child(title))
    }

    fn select_custom_list(
        &mut self,
        selection: Option<Vec<String>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = selection
            .as_ref()
            .map_or_else(String::new, |list| list.join("\n"));
        let state = &mut self.sheets.document_properties;
        state.editing_list = selection;
        state.list_error = None;
        if let Some(entries) = &state.entries {
            entries.update(cx, |entries, cx| entries.set_value(value, w, cx));
        }
        cx.notify();
    }

    fn save_custom_list(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(entries) = self.sheets.document_properties.entries.as_ref() else {
            return;
        };
        let text = entries.read(cx).value();
        match list_from_items(text.lines().map(str::to_owned)) {
            Ok(list) => self.store_custom_list(list, w, cx),
            Err(error) => self.custom_list_error(error, cx),
        }
    }

    fn store_custom_list(&mut self, list: Vec<String>, w: &mut Window, cx: &mut Context<Self>) {
        let editing = self.sheets.document_properties.editing_list.as_ref();
        let lists = custom_lists(cx);
        let existing =
            editing.and_then(|original| lists.iter().position(|known| known == original));
        if let Some(duplicate) = lists
            .iter()
            .find(|known| **known == list && editing != Some(*known))
        {
            self.select_custom_list(Some(duplicate.clone()), w, cx);
            return;
        }
        if existing.is_none() && lists.len() == MAX_LISTS {
            self.custom_list_error(
                anyhow::anyhow!("There are already {MAX_LISTS} custom lists."),
                cx,
            );
            return;
        }
        let selected = list.clone();
        update_settings(cx, |settings| {
            if let Some(index) = existing {
                settings.lists[index] = list;
            } else {
                settings.lists.push(list);
            }
        });
        self.select_custom_list(Some(selected), w, cx);
    }

    fn delete_custom_list(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = &self.sheets.document_properties.editing_list {
            update_settings(cx, |settings| {
                settings.lists.retain(|list| list != selected)
            });
            self.select_custom_list(None, w, cx);
        }
    }

    fn import_custom_list(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let load = || -> Result<_> {
            let range = self
                .selected_range()
                .context("Select one row or column of list items.")?;
            let (rows, cols) = range.dimensions();
            ensure!(
                (rows == 1 || cols == 1) && rows.max(cols) as usize <= MAX_LIST_ITEMS,
                "Select at most {MAX_LIST_ITEMS} cells in one row or column."
            );
            let book = self.workbook_session().context("Open a workbook first.")?;
            let mut items = Vec::new();
            for row in range.first.0..=range.last.0 {
                for column in range.first.1..=range.last.1 {
                    let cell = book.cell(self.index, row, column)?;
                    if let Some(value) = cell.value {
                        items.push(value.text);
                    }
                }
            }
            list_from_items(items)
        };
        match load() {
            Ok(items) => {
                self.sheets.document_properties.editing_list = None;
                self.store_custom_list(items, w, cx);
            }
            Err(error) => self.custom_list_error(error, cx),
        }
    }

    fn custom_list_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.sheets.document_properties.list_error = Some(error.to_string());
        cx.notify();
    }
}
