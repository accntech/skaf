use super::*;

const LAYOUTS: [Layout; 5] = [
    Layout::Auto,
    Layout::Columns(1),
    Layout::Columns(2),
    Layout::Columns(3),
    Layout::Columns(4),
];

fn layout_labels(layout: Layout) -> (&'static str, &'static str, &'static str) {
    match layout {
        Layout::Auto => ("auto", "Auto", "Choose columns automatically"),
        Layout::Columns(1) => ("stacked", "One per line", "One answer per line"),
        Layout::Columns(2) => ("two", "2", "Two columns"),
        Layout::Columns(3) => ("three", "3", "Three columns"),
        Layout::Columns(_) => ("four", "4", "Four columns"),
    }
}

impl ExamChoices {
    pub fn view<Editor: crate::Host>(
        &self,
        c: Colors,
        viewport: Size<Pixels>,
        cx: &Context<Editor>,
    ) -> Div {
        let scope = row().flex_wrap().gap(px(6.)).children(
            [
                (Scope::Document, "exam-scope-document", "Whole document"),
                (
                    Scope::Selection,
                    "exam-scope-selection",
                    "Selected questions",
                ),
                (Scope::Manual, "exam-scope-manual", "Selected answers"),
            ]
            .into_iter()
            .map(|(scope, id, label)| {
                ::ui::action_button(
                    id,
                    label,
                    cx.listener(move |editor, _, _, cx| {
                        editor.refresh_exam_choices(Some(scope), None, cx)
                    }),
                )
                .enabled(scope == Scope::Document || self.has_selection)
                .outline()
                .selected(self.scope == scope)
                .h(px(30.))
                .px(px(9.))
                .child(label)
            }),
        );
        let batch_label = if self.scope == Scope::Manual {
            "Columns"
        } else {
            "Batch columns"
        };
        let controls = col().gap(px(8.)).child(scope).child(
            row()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(div().text_color(c.muted).child(batch_label))
                .child(layout_buttons(self.layout, None, cx)),
        );
        let body = col()
            .mt(px(12.))
            .gap(px(12.))
            .text_size(px(13.))
            .child(controls);
        let groups = match &self.report {
            Ok(report) => &report.items,
            Err(error) => return body.child(div().text_color(c.danger).child(error.to_string())),
        };
        if groups.is_empty() {
            let empty = match self.scope {
                Scope::Selection => {
                    "No questions found in the selection. Select the question's answers and choose Selected answers."
                }
                Scope::Manual => {
                    "Select two or more complete answers in the document, then reopen the formatter."
                }
                Scope::Document => {
                    "No questions found. Select the answers for a missed question, then choose Selected answers."
                }
            };
            return body.child(div().text_color(c.muted).child(empty));
        }
        let preview_height = (viewport.height * 0.45).min(px(440.));
        if self.scope == Scope::Manual {
            return body.child(self.manual_preview(&groups[0], c, preview_height));
        }
        let skipped = groups
            .iter()
            .filter(|item| item.status == Status::Skipped)
            .count();
        let summary = format!(
            "{} found · {} to change · {} skipped",
            groups.len(),
            self.changes(),
            skipped
        );
        let side_by_side = viewport.width >= px(685.) && viewport.height >= px(500.);
        let list_height = if side_by_side {
            preview_height
        } else {
            px(152.)
        };
        let list = self.question_list(c, list_height, cx);
        let detail = self
            .selected
            .and_then(|id| groups.iter().find(|item| item.id == id))
            .map(|item| self.detail(item, c, preview_height, side_by_side, cx));
        let workspace = if side_by_side {
            row()
                .items_start()
                .gap(px(16.))
                .min_h_0()
                .child(list.w(px(228.)).flex_none())
                .children(detail.map(|pane| pane.flex_1().min_w_0()))
        } else {
            col().gap(px(12.)).child(list).children(detail)
        };
        body.child(
            div()
                .text_color(c.muted)
                .child(gpui_component::live_region::LiveRegion::new(
                    "exam-choices-summary",
                    summary,
                )),
        )
        .child(workspace)
    }

    fn question_list<Editor: crate::Host>(
        &self,
        c: Colors,
        height: Pixels,
        cx: &Context<Editor>,
    ) -> Div {
        let query = self.query(cx);
        let mut visible = self
            .groups()
            .iter()
            .filter(|item| item.matches(&query))
            .peekable();
        let is_empty = visible.peek().is_none();
        let input = ::ui::field(&self.search, false, |input| {
            ::ui::input_height(
                input
                    .aria_label("Find question by number or text")
                    .text_size(::ui::SEARCH_TEXT_SIZE)
                    .prefix(icon("search", 14.).text_color(c.muted)),
                px(32.),
            )
        })
        .mx(px(-::ui::FIELD_GUTTER))
        .mt(px(-::ui::FIELD_GUTTER))
        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
        .debug_selector(|| "exam-question-search".into());
        let list = col()
            .id("exam-question-list")
            .track_scroll(&self.list_scroll)
            .max_h(height)
            .overflow_y_scroll()
            .gap(px(2.))
            .when(is_empty, |list| {
                list.child(
                    div()
                        .p(px(8.))
                        .text_color(c.muted)
                        .child("No matching questions."),
                )
            })
            .children(visible.map(|item| {
                let id = item.id;
                let text = item.question.clone();
                let preview = if item.status == Status::Skipped {
                    Some("Review")
                } else if self.excluded.contains(&id) {
                    Some("Excluded")
                } else {
                    None
                };
                ::ui::action_button(
                    ("exam-question", id),
                    text.clone(),
                    cx.listener(move |editor, _, _, cx| editor.select_exam_question(id, cx)),
                )
                .debug_selector(move || format!("exam-question-{id}"))
                .selected(self.selected == Some(id))
                .reveal_on_focus(&self.list_scroll)
                .justify_start()
                .items_center()
                .w_full()
                .h_auto()
                .px(px(8.))
                .py(px(7.))
                .child(
                    col()
                        .min_w_0()
                        .flex_1()
                        .gap(px(2.))
                        .child(div().line_height(px(17.)).truncate().child(text))
                        .when_some(preview, |label, text| {
                            label.child(div().text_size(px(11.)).text_color(c.muted).child(text))
                        }),
                )
            }));
        col()
            .min_w_0()
            .child(input)
            .child(::ui::smooth_scroll_with(list, &self.list_scroll))
    }

    fn detail<Editor: crate::Host>(
        &self,
        batch_item: &ChoiceGroup,
        c: Colors,
        height: Pixels,
        side_by_side: bool,
        cx: &Context<Editor>,
    ) -> Div {
        let id = batch_item.id;
        let own = self.item.as_ref().filter(|item| item.id == id);
        let individual_layout = own.map_or(self.layout, |item| item.layout);
        let individual = own
            .and_then(|item| item.report.as_ref().ok())
            .and_then(|report| report.items.first());
        let example = individual.unwrap_or(batch_item);
        let detail = col()
            .gap(px(10.))
            .min_w_0()
            .border_color(c.line)
            .when(side_by_side, |s| s.border_l_1().pl(px(12.)))
            .when(!side_by_side, |s| s.pt(px(10.)))
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(batch_item.question.clone()),
            );
        let preview = self.answer_panel(
            example,
            c,
            (height - px(126.)).min(px(335.)),
            "exam-selected-preview",
        );
        if example.status == Status::Skipped && example.choices.is_empty() {
            return detail.child(preview).child(
                ::ui::action_button(
                    "exam-jump-question",
                    "Go to question in the document",
                    cx.listener(move |editor, _, w, cx| editor.jump_to_exam_question(id, w, cx)),
                )
                .outline()
                .h(px(30.))
                .px(px(9.))
                .child("Go to question"),
            );
        }

        let included = !self.excluded.contains(&id);
        detail
            .child(
                row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(div().text_color(c.muted).child("Columns for this question"))
                    .child(layout_buttons(individual_layout, Some(id), cx)),
            )
            .when_some(
                own.and_then(|item| item.report.as_ref().err()),
                |pane, error| pane.child(div().text_color(c.danger).child(error.to_string())),
            )
            .child(preview)
            .child(
                row()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        ::ui::Checkbox::new(
                            "exam-include-in-batch",
                            "Include in batch",
                            included,
                            cx.listener(move |editor, include: &bool, _, cx| {
                                if let Some(exam) =
                                    editor.dialog_mut().and_then(|d| d.body.exam_choices_mut())
                                {
                                    if *include {
                                        exam.excluded.remove(&id);
                                    } else {
                                        exam.excluded.insert(id);
                                    }
                                    cx.notify();
                                }
                            }),
                        )
                        .enabled(batch_item.changed || !included)
                        .h(px(30.)),
                    )
                    .child(
                        ::ui::action_button(
                            "exam-apply-question",
                            "Apply to this question",
                            cx.listener(move |editor, _, w, cx| {
                                if let Err(error) = editor.apply_exam_choices(Some(id), w, cx)
                                    && let Some(d) = editor.dialog_mut()
                                {
                                    *d.error = Some(error.to_string());
                                    cx.notify();
                                }
                            }),
                        )
                        .outline()
                        .enabled(individual.is_some_and(|item| item.changed))
                        .h(px(32.))
                        .px(px(9.))
                        .child("Apply to this question"),
                    ),
            )
    }

    fn manual_preview(&self, item: &ChoiceGroup, c: Colors, height: Pixels) -> Div {
        col()
            .gap(px(8.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Selected answer choices"),
            )
            .child(self.answer_panel(item, c, height, "exam-manual-preview"))
    }

    fn answer_panel(
        &self,
        group: &ChoiceGroup,
        c: Colors,
        height: Pixels,
        id: &'static str,
    ) -> Div {
        let columns = group.column_count();
        let outcome = match group.status {
            Status::Skipped => "Needs review".to_owned(),
            Status::Stacked => "One per line".to_owned(),
            Status::Compact => format!("{columns} columns"),
        };
        let panel = col()
            .gap(px(6.))
            .child(div().text_size(px(12.)).text_color(c.muted).child(outcome))
            .when_some(group.reason.clone(), |s, reason| {
                s.child(div().text_size(px(12.)).text_color(c.muted).child(reason))
            });
        if group.choices.is_empty() {
            return panel;
        }
        let choices = group
            .choices
            .iter()
            .enumerate()
            .map(|(i, choice)| {
                group
                    .choice_order
                    .get(i)
                    .and_then(|&index| group.choices.get(index))
                    .unwrap_or(choice)
            })
            .collect::<Vec<_>>();
        let preview = col()
            .id(id)
            .track_scroll(&self.detail_scroll)
            .max_h(height.max(px(80.)))
            .overflow_y_scroll()
            .p(px(8.))
            .gap(px(6.))
            .bg(c.footer)
            .rounded(px(6.))
            .children(choices.chunks(columns).map(|answers| {
                row()
                    .items_start()
                    .gap(px(8.))
                    .children(answers.iter().map(|text| {
                        let (label, body) = if group.marked {
                            text.trim_start()
                                .split_once(char::is_whitespace)
                                .unwrap_or(("", text))
                        } else {
                            ("", text.as_str())
                        };
                        row()
                            .items_start()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .when(!label.is_empty(), |s| {
                                s.child(
                                    div()
                                        .flex_none()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(label.to_owned()),
                                )
                            })
                            .child(
                                col().flex_1().min_w_0().gap(px(2.)).children(
                                    body.trim_start()
                                        .split('\n')
                                        .map(|line| div().child(line.to_owned())),
                                ),
                            )
                    }))
                    .children((answers.len()..columns).map(|_| div().flex_1().min_w_0()))
            }));
        panel.child(::ui::smooth_scroll_with(preview, &self.detail_scroll))
    }
}

fn layout_buttons<Editor: crate::Host>(
    active: Layout,
    item: Option<usize>,
    cx: &Context<Editor>,
) -> Div {
    row()
        .items_center()
        .flex_wrap()
        .gap(px(4.))
        .children(LAYOUTS.map(|layout| {
            let (name, label, accessibility) = layout_labels(layout);
            let id = if item.is_some() {
                format!("exam-item-layout-{name}")
            } else {
                format!("exam-layout-{name}")
            };
            ::ui::action_button(
                SharedString::from(id.clone()),
                accessibility,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(id) = item {
                        editor.preview_exam_question(id, layout, cx);
                    } else {
                        editor.refresh_exam_choices(None, Some(layout), cx);
                    }
                }),
            )
            .debug_selector(move || id.clone())
            .tip(accessibility)
            .outline()
            .selected(active == layout)
            .h(px(30.))
            .min_w(px(30.))
            .px(px(7.))
            .child(label)
        }))
}
