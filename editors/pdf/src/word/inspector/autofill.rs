//! Spreadsheet data and selections belong to the current template tab.
use super::*;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use skaf_docs::mail::{self, AutofillSource};
use std::collections::HashMap;

const ROWS_PER_PAGE: usize = 8;
const INSERT_FIELDS_GROUP: &str = "word-autofill-insert";

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Step {
    #[default]
    Data,
    Match,
    Preview,
}

impl Step {
    fn index(self) -> usize {
        match self {
            Self::Data => 0,
            Self::Match => 1,
            Self::Preview => 2,
        }
    }
}

#[derive(Default)]
pub(in crate::word) struct Autofill {
    step: Step,
    path: Option<PathBuf>,
    sheets: Vec<String>,
    sheet: Option<String>,
    source: Option<mail::MergeState>,
    matches: HashMap<String, usize>,
    included: Vec<bool>,
    missing: Vec<bool>,
    row: usize,
    busy: bool,
    error: Option<String>,
}

impl Autofill {
    pub(in crate::word) fn leave_preview(&mut self) {
        if self.step == Step::Preview {
            self.step = Step::Match;
        }
    }

    fn first_incomplete(&self) -> Option<usize> {
        self.included
            .iter()
            .zip(&self.missing)
            .position(|(&included, &missing)| included && missing)
    }

    fn selected_count(&self) -> usize {
        self.included.iter().filter(|&&included| included).count()
    }

    fn source_name(&self) -> String {
        self.path
            .as_deref()
            .map_or_else(String::new, document::name)
    }
}

fn detail(c: Colors, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(c.muted)
        .child(text.into())
}

fn section(c: Colors, heading: &'static str, text: &'static str) -> Div {
    col()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading),
        )
        .child(detail(c, text))
}

impl Editor {
    pub(super) fn autofill_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let state = &tab.autofill;
        let current = state.step.index();
        let steps = [
            (Step::Data, "Data"),
            (Step::Match, "Match"),
            (Step::Preview, "Preview"),
        ];
        let mut progress = row().w_full().items_center().gap(px(4.));
        for (index, (step, label)) in steps.into_iter().enumerate() {
            let done = index < current;
            let active = index == current;
            let badge = div()
                .w(px(20.))
                .h(px(20.))
                .rounded_full()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(done || active, |badge| {
                    badge.bg(c.button_primary).text_color(c.button_primary_fg)
                })
                .when(!done && !active, |badge| {
                    badge
                        .border_1()
                        .border_color(c.line)
                        .bg(c.bg)
                        .text_color(c.muted)
                })
                .child(if done {
                    ::ui::icon("check", 11.).into_any_element()
                } else {
                    format!("{}", index + 1).into_any_element()
                });
            let caption = div()
                .text_size(px(12.))
                .when(active, |text| {
                    text.font_weight(FontWeight::SEMIBOLD).text_color(c.fg)
                })
                .when(done, |text| text.text_color(c.fg))
                .when(!done && !active, |text| text.text_color(c.muted))
                .child(label);
            let button = action_button(
                ("word-autofill-step", index),
                label,
                cx.listener(move |editor, _, _, cx| {
                    if step == Step::Preview {
                        editor.begin_autofill_preview(cx);
                    } else {
                        editor.autofill_step(step, cx);
                    }
                }),
            )
            .enabled(
                !state.busy
                    && match step {
                        Step::Data => true,
                        Step::Match => state.source.is_some(),
                        Step::Preview => state.step != Step::Data && !tab.storage.read_only(),
                    },
            )
            .flex_none()
            .h(px(28.))
            .px(px(4.))
            .gap(px(6.))
            .child(badge)
            .child(caption);
            progress = progress.child(button);
            if index + 1 < steps.len() {
                progress = progress.child(div().flex_1().h(px(1.)).min_w(px(8.)).bg(
                    if index < current {
                        c.button_primary
                    } else {
                        c.line
                    },
                ));
            }
        }
        let content = match state.step {
            Step::Data => self.autofill_data(tab, c, cx),
            Step::Match => self.autofill_fields(tab, c, cx),
            Step::Preview => self.autofill_review(tab, c, cx),
        };
        col()
            .gap(px(17.))
            .px(px(9.))
            .pt(px(8.))
            .child(progress)
            .when_some(state.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .border_1()
                        .border_color(c.line)
                        .rounded(px(6.))
                        .p(px(8.))
                        .child(error),
                )
            })
            .child(content)
    }

    fn autofill_data(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let heading = if state.source.is_some() {
            "Check your spreadsheet"
        } else {
            "Add a spreadsheet"
        };
        col()
            .gap(px(10.))
            .child(section(
                c,
                heading,
                "Use one row per document. Put column names in the first row.",
            ))
            .child(
                action_button(
                    "word-autofill-source",
                    "Choose spreadsheet",
                    cx.listener(|editor, _, w, cx| editor.pick_autofill_source(w, cx)),
                )
                .enabled(!state.busy && !tab.storage.read_only())
                .outline()
                .labeled(
                    "folder-open",
                    if state.path.is_some() {
                        "Change spreadsheet…"
                    } else {
                        "Choose spreadsheet…"
                    },
                ),
            )
            .when(state.busy, |group| {
                group.child(detail(c, "Reading spreadsheet…"))
            })
            .when(state.path.is_some(), |group| {
                group.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(state.source_name()),
                )
            })
            .when(!state.sheets.is_empty(), |group| {
                group
                    .child(detail(c, "Sheet"))
                    .child(self.autofill_sheet_menu(tab, cx))
            })
            .when_some(state.source.as_ref(), |group, source| {
                let columns = source.headers.len().min(4);
                let header = row().gap(px(8.)).px(px(9.)).py(px(7.)).bg(c.soft).children(
                    source.headers.iter().take(columns).map(|name| {
                        detail(c, name.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                    }),
                );
                let sample = source.rows.iter().take(3).map(|values| {
                    row()
                        .gap(px(8.))
                        .px(px(9.))
                        .py(px(7.))
                        .border_t_1()
                        .border_color(c.line)
                        .children((0..columns).map(|index| {
                            let value = values.get(index).filter(|value| !value.is_empty());
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(value.is_none(), |cell| cell.text_color(c.muted))
                                .child(value.cloned().unwrap_or_else(|| "Blank".into()))
                        }))
                });
                group
                    .child(detail(
                        c,
                        format!(
                            "{} rows, {} columns",
                            source.rows.len(),
                            source.headers.len()
                        ),
                    ))
                    .child(
                        col()
                            .border_1()
                            .border_color(c.line)
                            .rounded(px(8.))
                            .overflow_hidden()
                            .child(header)
                            .children(sample),
                    )
            })
    }

    fn autofill_sheet_menu(&self, tab: &WordTab, cx: &Context<Self>) -> impl IntoElement {
        let id = self.words.active;
        let entity = cx.entity().downgrade();
        let sheets = tab.autofill.sheets.clone();
        let selected = tab.autofill.sheet.clone();
        let label = selected.clone().unwrap_or_else(|| "Choose a sheet".into());
        Button::new("word-autofill-sheet", "Choose a sheet")
            .enabled(!tab.autofill.busy && !tab.storage.read_only())
            .outline()
            .h(px(32.))
            .justify_between()
            .px(px(8.))
            .gap(px(5.))
            .child(div().min_w_0().truncate().child(label))
            .child(::ui::icon("chevron-down", 12.).flex_none())
            .dropdown_menu(move |mut menu, _, _| {
                for (index, sheet) in sheets.iter().enumerate() {
                    let entity = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(sheet.clone())
                            .checked(selected.as_ref() == Some(sheet))
                            .on_click(move |_, w, cx| {
                                let _ = entity.update(cx, |editor, cx| {
                                    if editor.words.active == id
                                        && let Some(path) =
                                            editor.word().and_then(|tab| tab.autofill.path.clone())
                                    {
                                        editor.load_autofill_source(path, Some(index), w, cx);
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }

    fn autofill_fields(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let Some(source) = &state.source else {
            return div();
        };
        let fields = mail::autofill_fields(&tab.session);
        let matched = fields
            .iter()
            .filter(|name| mail::autofill_column(name, source, &state.matches).is_some())
            .count();
        let total = fields.len();
        let mapping = fields.into_iter().enumerate().map(|(index, field)| {
            let column = mail::autofill_column(&field, source, &state.matches);
            let example = column.and_then(|column| {
                source
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .find(|text| !text.trim().is_empty())
            });
            row()
                .gap(px(10.))
                .items_start()
                .px(px(9.))
                .py(px(7.))
                .border_t_1()
                .border_color(c.line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pt(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(field.clone()),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(self.autofill_column_menu(tab, index, field, source, column, cx))
                        .when_some(example, |body, example| {
                            body.child(detail(c, example.clone()).px(px(2.)).truncate())
                        }),
                )
        });
        let insert = source.headers.iter().enumerate().map(|(index, field)| {
            let name = field.clone();
            let label = format!("Insert {name}");
            action_button(
                ("word-autofill-insert", index),
                label.clone(),
                cx.listener(move |editor, _, w, cx| {
                    editor.run_word("mailings.insertField", json!({"field":name}), w, cx)
                }),
            )
            .enabled(tab.command_enabled("mailings.insertField"))
            .reveal_on_focus(&tab.inspector_scroll)
            .h(px(30.))
            .gap(px(5.))
            .justify_start()
            .child(::ui::icon("plus", 13.))
            .child(div().truncate().child(field.clone()))
        });
        col()
            .gap(px(10.))
            .child(section(
                c,
                "Match template fields",
                "Choose where each field gets its value.",
            ))
            .when(total > 0, |body| {
                let header = row()
                    .gap(px(10.))
                    .px(px(9.))
                    .py(px(7.))
                    .bg(c.soft)
                    .child(detail(c, "Template field").flex_1().min_w_0())
                    .child(detail(c, "Spreadsheet column").flex_1().min_w_0());
                body.child(detail(c, format!("{matched} of {total} fields matched")))
                    .child(
                        col()
                            .border_1()
                            .border_color(c.line)
                            .rounded(px(8.))
                            .overflow_hidden()
                            .child(header)
                            .children(mapping),
                    )
            })
            .child(
                tab.property_group(
                    INSERT_FIELDS_GROUP,
                    "Insert fields",
                    col()
                        .child(detail(
                            c,
                            "Place the caret in the template, then choose a column.",
                        ))
                        .children(insert),
                    cx,
                ),
            )
    }

    fn autofill_column_menu(
        &self,
        tab: &WordTab,
        index: usize,
        field: String,
        source: &mail::MergeState,
        column: Option<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let columns = source.headers.clone();
        let label = column
            .and_then(|column| columns.get(column))
            .cloned()
            .unwrap_or_else(|| "Choose a column".into());
        let entity = cx.entity().downgrade();
        let id = self.words.active;
        Button::new(
            ("word-autofill-column", index),
            format!("Column for {field}"),
        )
        .enabled(!tab.storage.read_only())
        .outline()
        .w_full()
        .h(px(30.))
        .justify_between()
        .px(px(7.))
        .gap(px(5.))
        .child(div().min_w_0().truncate().child(label))
        .child(::ui::icon("chevron-down", 12.).flex_none())
        .dropdown_menu(move |mut menu, _, _| {
            for (index, label) in columns.iter().enumerate() {
                let entity = entity.clone();
                let field = field.clone();
                let item = PopupMenuItem::new(label.clone())
                    .checked(column == Some(index))
                    .on_click(move |_, _, cx| {
                        let _ = entity.update(cx, |editor, cx| {
                            if editor.words.active == id
                                && let Some(tab) = editor.word_mut()
                            {
                                tab.autofill.matches.insert(field.clone(), index);
                                tab.autofill.error = None;
                                cx.notify();
                            }
                        });
                    });
                menu = menu.item(item);
            }
            menu
        })
    }

    fn autofill_review(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let Some(source) = &state.source else {
            return div();
        };
        let total = source.rows.len();
        let index = state.row;
        let start = index / ROWS_PER_PAGE * ROWS_PER_PAGE;
        let navigate = |id, title, target, enabled| {
            action_button(
                id,
                title,
                cx.listener(move |editor, _, _, cx| editor.preview_autofill_row(target, cx)),
            )
            .enabled(enabled)
            .outline()
            .h(px(30.))
            .px(px(6.))
            .child(title)
        };
        let records = source
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(ROWS_PER_PAGE)
            .map(|(index, values)| {
                let included = state.included[index];
                let name = values
                    .iter()
                    .find(|text| !text.trim().is_empty())
                    .map_or_else(|| format!("Row {}", index + 1), ToOwned::to_owned);
                row()
                    .gap(px(5.))
                    .w_full()
                    .border_t_1()
                    .border_color(c.line)
                    .px(px(7.))
                    .py(px(4.))
                    .child(
                        action_button(
                            ("word-autofill-include", index),
                            format!(
                                "{} row {}",
                                if included { "Exclude" } else { "Include" },
                                index + 1
                            ),
                            cx.listener(move |editor, _, _, cx| {
                                if let Some(tab) = editor.word_mut()
                                    && let Some(value) = tab.autofill.included.get_mut(index)
                                {
                                    *value = !*value;
                                    cx.notify();
                                }
                            }),
                        )
                        .selected(included)
                        .outline()
                        .h(px(27.))
                        .w(px(30.))
                        .child(if included { "✓" } else { " " }),
                    )
                    .child(
                        action_button(
                            ("word-autofill-row", index),
                            format!("Preview row {}", index + 1),
                            cx.listener(move |editor, _, _, cx| {
                                editor.preview_autofill_row(index, cx)
                            }),
                        )
                        .selected(state.row == index)
                        .min_w_0()
                        .flex_1()
                        .justify_start()
                        .px(px(5.))
                        .h(px(27.))
                        .child(div().min_w_0().truncate().child(name)),
                    )
                    .when(state.missing[index], |row| {
                        row.child(detail(c, "Missing value").flex_none())
                    })
            });
        let set_selection = |id, label, include, enabled| {
            action_button(
                id,
                label,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut() {
                        tab.autofill.included.fill(include);
                        cx.notify();
                    }
                }),
            )
            .enabled(enabled)
            .outline()
            .h(px(27.))
            .px(px(6.))
            .child(label)
        };
        col()
            .gap(px(9.))
            .child(section(
                c,
                "Preview and select",
                "Review the filled pages and choose which rows to include.",
            ))
            .when_some(state.first_incomplete(), |group, missing| {
                let jump = action_button(
                    "word-autofill-missing",
                    "Preview incomplete row",
                    cx.listener(move |editor, _, _, cx| editor.preview_autofill_row(missing, cx)),
                )
                .outline()
                .px(px(7.))
                .child(format!("View row {}", missing + 1));
                group.child(
                    col()
                        .gap(px(7.))
                        .border_1()
                        .border_color(c.line)
                        .bg(c.soft)
                        .p(px(9.))
                        .rounded(px(8.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Row {} needs a value", missing + 1)),
                        )
                        .child(detail(c, "Update the spreadsheet or exclude this row."))
                        .child(jump),
                )
            })
            .child(
                row()
                    .gap(px(6.))
                    .justify_between()
                    .child(navigate(
                        "word-autofill-previous",
                        "Previous",
                        index.saturating_sub(1),
                        index > 0,
                    ))
                    .child(detail(c, format!("Row {} of {total}", index + 1)))
                    .child(navigate(
                        "word-autofill-next",
                        "Next",
                        index + 1,
                        index + 1 < total,
                    )),
            )
            .child(
                col()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(
                        row()
                            .gap(px(10.))
                            .px(px(9.))
                            .py(px(7.))
                            .bg(c.soft)
                            .child(detail(c, "Include"))
                            .child(detail(c, "Spreadsheet row")),
                    )
                    .children(records),
            )
            .child(
                row()
                    .gap(px(5.))
                    .child(set_selection(
                        "word-autofill-select-all",
                        "Select all",
                        true,
                        state.selected_count() < total,
                    ))
                    .child(set_selection(
                        "word-autofill-clear-selection",
                        "Clear all",
                        false,
                        state.selected_count() > 0,
                    )),
            )
            .child(detail(
                c,
                format!("{} of {total} rows selected", state.selected_count()),
            ))
    }

    pub(super) fn autofill_footer(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let editable = !tab.storage.read_only() && !state.busy;
        let back = |target| {
            action_button(
                "word-autofill-back",
                "Back",
                cx.listener(move |editor, _, _, cx| editor.autofill_step(target, cx)),
            )
            .outline()
            .px(px(8.))
            .child("Back")
        };
        let c = self.colors();
        let footer = row()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .border_t_1()
            .border_color(c.line)
            .bg(c.bg)
            .px(px(16.))
            .py(px(10.));
        match state.step {
            Step::Data if state.source.is_some() => footer.justify_end().child(
                action_button(
                    "word-autofill-match",
                    "Match fields",
                    cx.listener(|editor, _, _, cx| editor.autofill_step(Step::Match, cx)),
                )
                .primary()
                .enabled(editable)
                .px(px(8.))
                .child("Match fields"),
            ),
            Step::Match => footer.child(back(Step::Data)).child(
                action_button(
                    "word-autofill-preview",
                    "Preview documents",
                    cx.listener(|editor, _, _, cx| editor.begin_autofill_preview(cx)),
                )
                .primary()
                .enabled(editable)
                .px(px(8.))
                .child("Preview documents"),
            ),
            Step::Preview => {
                let count = state.selected_count();
                let label = document_count("Create", count);
                footer.child(back(Step::Match)).child(
                    action_button(
                        "word-autofill-create",
                        label.clone(),
                        cx.listener(|editor, _, w, cx| editor.create_autofill(w, cx)),
                    )
                    .primary()
                    .enabled(editable && count > 0 && state.first_incomplete().is_none())
                    .px(px(8.))
                    .child(label),
                )
            }
            Step::Data => div(),
        }
    }

    fn autofill_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(tab) = self.word_mut() {
            if tab.autofill.busy || (step == Step::Match && tab.autofill.source.is_none()) {
                return;
            }
            if tab.autofill.step == Step::Data && step == Step::Match {
                if mail::autofill_has_fields(&tab.session) {
                    tab.collapsed_groups.insert(INSERT_FIELDS_GROUP);
                } else {
                    tab.collapsed_groups.remove(INSERT_FIELDS_GROUP);
                }
            }
            tab.autofill.step = step;
            tab.autofill.error = None;
            tab.autofill_preview = None;
            tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    fn pick_autofill_source(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.words.active;
        let answer = crate::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose a spreadsheet".into()),
            },
            Some(crate::file_picker::FileTypes::Recipients),
        );
        cx.spawn_in(w, async move |this, cx| {
            let answer = answer.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    if editor.words.active != id {
                        return;
                    }
                    match answer {
                        Ok(Some(paths)) => {
                            if let Some(path) = paths.into_iter().next() {
                                editor.load_autofill_source(path, None, w, cx);
                            }
                        }
                        Ok(None) => {}
                        Err(error) => editor.notice_error(error, cx),
                    }
                })
            });
        })
        .detach();
    }

    fn load_autofill_source(
        &mut self,
        path: PathBuf,
        sheet: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.words.active else { return };
        let Some(tab) = self.word_mut() else { return };
        if tab.autofill.busy || tab.storage.read_only() {
            return;
        }
        tab.autofill.busy = true;
        tab.autofill.error = None;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let work_path = path.clone();
            let result = cx
                .background_spawn(async move { mail::read_autofill_source(&work_path, sheet) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                let Some(tab) = editor.words.tabs.get_mut(&id) else {
                    return;
                };
                let state = &mut tab.autofill;
                state.busy = false;
                match result {
                    Ok(result) => {
                        let sheets = if sheet.is_some() {
                            std::mem::take(&mut state.sheets)
                        } else {
                            Vec::new()
                        };
                        *state = Autofill {
                            path: Some(path),
                            sheets,
                            ..Default::default()
                        };
                        match result {
                            AutofillSource::Sheets(sheets) => state.sheets = sheets,
                            AutofillSource::Data { merge, sheet } => {
                                state.included = vec![true; merge.rows.len()];
                                state.source = Some(merge);
                                state.sheet = sheet;
                            }
                        }
                        tab.autofill_preview = None;
                    }
                    Err(error) => state.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_autofill_preview(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let state = &mut tab.autofill;
        let Some(source) = &state.source else { return };
        let fields = mail::autofill_fields(&tab.session);
        state.error = if fields.is_empty() && !mail::autofill_has_fields(&tab.session) {
            Some("Insert at least one field in the template.".into())
        } else {
            fields
                .iter()
                .find(|field| mail::autofill_column(field, source, &state.matches).is_none())
                .map(|field| format!("Choose a spreadsheet column for {field}."))
        };
        if state.error.is_some() {
            cx.notify();
            return;
        }
        state.missing = mail::autofill_missing_rows(&fields, source, &state.matches);
        let row = state.row;
        self.preview_autofill_row(row, cx);
    }

    fn preview_autofill_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let Some(source) = &tab.autofill.source else {
            return;
        };
        if row >= source.rows.len() {
            return;
        }
        let preview =
            mail::autofill_preview_document(&tab.session, source, &tab.autofill.matches, row);
        match preview {
            Ok(document) => {
                if tab.set_autofill_preview(document) {
                    if tab.autofill.step != Step::Preview {
                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                    }
                    tab.autofill.step = Step::Preview;
                    tab.autofill.row = row;
                    tab.autofill.error = None;
                } else {
                    tab.autofill.error = Some(
                        "The document changed. Return to Match and try the preview again.".into(),
                    );
                }
            }
            Err(error) => tab.autofill.error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn create_autofill(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        let state = &tab.autofill;
        let Some(source) = &state.source else { return };
        if tab.storage.read_only()
            || state.first_incomplete().is_some()
            || state.selected_count() == 0
        {
            return;
        }
        match mail::create_autofill_documents(&tab.session, source, &state.matches, &state.included)
        {
            Ok((document, count)) => {
                if let Some(tab) = self.word_mut() {
                    tab.autofill_preview = None;
                    tab.autofill.leave_preview();
                }
                self.add_word(Storage::default(), document, w, cx);
                if let Some(tab) = self.word_mut() {
                    tab.session.dirty = true;
                }
                self.message(
                    format!("{} in a new tab.", document_count("Created", count)),
                    cx,
                );
            }
            Err(error) => self.notice_error(error, cx),
        }
    }
}

fn document_count(verb: &str, count: usize) -> String {
    let noun = if count == 1 { "document" } else { "documents" };
    format!("{verb} {count} {noun}")
}
