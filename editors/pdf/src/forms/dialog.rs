use super::*;
use skaf_ui::choice;

impl Editor {
    pub(crate) fn form_rows(&self, cx: &Context<Self>) -> Div {
        let mut list = col().gap(px(6.));
        let Some(doc) = self.doc() else { return list };
        let fields = &doc.form;
        let pages = field_pages(fields);
        let c = self.colors();
        for (section, targets) in field_rows_by_page(fields) {
            let heading = section.label();
            let id: ElementId = match section {
                FieldSection::Page(page) => ("form-page", page).into(),
                FieldSection::Document => "form-document".into(),
            };
            let mut group = col()
                .id(id)
                .role(Role::Group)
                .aria_label(heading.clone())
                .gap(px(3.))
                .child(
                    div()
                        .px(px(4.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(heading.clone()),
                );
            let rows: Vec<_> = targets
                .into_iter()
                .filter_map(|(index, target)| {
                    let (field, widget) = target.resolve(fields)?;
                    Some((index, target, field, widget))
                })
                .collect();
            let mut labels: Vec<_> = rows
                .iter()
                .map(|(_, target, field, _)| field_label(field, target.field))
                .collect();
            number_repeated_labels(&mut labels);
            for ((index, target, field, widget), label) in rows.into_iter().zip(labels) {
                let value = display_values(field, target.widget);
                let details = field_details(field, widget, &pages);
                let aria_label = [label.clone(), value.clone(), heading.clone()]
                    .into_iter()
                    .chain(details.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let contents = col()
                    .w_full()
                    .min_w_0()
                    .gap(px(3.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(label))
                    .child(div().text_color(c.muted).child(value))
                    .when(!details.is_empty(), |s| {
                        s.child(
                            div()
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(details.join(" · ")),
                        )
                    });
                group = if editable(field, widget) {
                    group.child(
                        bind(("field", index), aria_label, Command::Field(index), cx)
                            .px(px(4.))
                            .py(px(6.))
                            .w_full()
                            .child(contents),
                    )
                } else {
                    group.child(div().px(px(4.)).py(px(6.)).child(contents))
                };
            }
            list = list.child(group);
        }
        list
    }

    pub(crate) fn form_dialog(
        &self,
        index: usize,
    ) -> (&'static str, String, &'static str, Option<String>) {
        let Some((field, target)) = self.form_entry_at(index) else {
            return (
                "Fill field",
                "This field is no longer available.".into(),
                "Apply",
                Some(String::new()),
            );
        };
        let widget = target.widget.and_then(|i| field.widgets.get(i));
        let section = FieldSection::for_widget(widget).label();
        let mut location = vec![section];
        if let Some(doc) = self.doc() {
            location.extend(field_details(field, widget, &field_pages(&doc.form)));
        }
        let initial = match field.kind {
            FormFieldKind::Text => Some(field.value.first().cloned().unwrap_or_default()),
            FormFieldKind::Combo if field.has(field_flags::EDIT) => Some(
                field
                    .value
                    .first()
                    .filter(|_| field.selected.is_empty())
                    .cloned()
                    .unwrap_or_default(),
            ),
            _ => None,
        };
        (
            "Fill field",
            format!(
                "{}\n{}",
                field_label(field, target.field),
                location.join(" · ")
            ),
            "Apply",
            initial,
        )
    }
}

impl Editor {
    pub(crate) fn form_extra(&self, d: &Dialog, cx: &Context<Self>) -> Option<Div> {
        let c = self.colors();
        if let Form::DuplicateFields(pages, at) = &d.form {
            let (pages, at) = (pages.clone(), *at);
            let has_actions = self
                .doc()
                .is_some_and(|doc| doc.info.fields.iter().any(|f| f.has_actions));
            return Some(
                col()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(div().child("Independent copies keep their current answers and give the copied fields separate names."))
                    .when(has_actions, |s| {
                        s.child(div().text_color(c.muted).child("Existing scripts keep their original field references."))
                    })
                    .child(
                        control("duplicate-linked", "Keep fields linked", c)
                            .gap(px(8.))
                            .p(px(8.))
                            .child(icon("link-2", 16.))
                            .child("Keep fields linked")
                            .on_click(cx.listener(move |s, _, w, cx| {
                                match s.copy_form_pages(pages.clone(), at, false, cx) {
                                    Ok(()) => s.dispatch(Command::Dismiss, w, cx),
                                    Err(err) => {
                                        if let Some(d) = s.dialog.as_mut() {
                                            d.error = Some(err.to_string());
                                        }
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .child(div().text_color(c.muted).child("Linked fields share answers across the original and copied pages.")),
            );
        }
        let Form::Field(index) = d.form else {
            return None;
        };
        let mut body = col().mt(px(16.)).gap(px(8.)).min_h_0();
        if let Some(options) = &d.field_options {
            let label = match options.state.kind {
                ChoiceKind::Multiple => "Select one or more answers",
                ChoiceKind::Checkbox => "Set checkbox value",
                ChoiceKind::Combo if options.state.editable_combo => {
                    "Choose an answer or type a custom value above"
                }
                _ => "Choose an answer",
            };
            let combo = options.state.kind == ChoiceKind::Combo;
            let group_role = match options.state.kind {
                ChoiceKind::Radio => Role::RadioGroup,
                ChoiceKind::Checkbox => Role::Group,
                _ => Role::ListBox,
            };
            let mut list = col()
                .id("field-options")
                .role(group_role)
                .aria_label(label)
                .track_scroll(&options.scroll)
                .min_h_0()
                .max_h(if combo {
                    px(170.) - choice::INSET * 2.
                } else {
                    px(170.)
                })
                .overflow_y_scroll()
                .gap(px(2.));
            if options.state.items.is_empty() {
                list = list.child(
                    div()
                        .text_color(c.muted)
                        .child("The PDF contains no choices for this field."),
                );
            }
            for (row_i, item) in options.state.items.iter().enumerate() {
                let on = options.state.is_selected(item.index);
                let check = matches!(
                    options.state.kind,
                    ChoiceKind::Multiple | ChoiceKind::Checkbox
                );
                let symbol = match (check, on) {
                    (true, true) => "square-check",
                    (true, false) => "square",
                    (false, true) => "circle-dot",
                    (false, false) => "circle",
                };
                let choice_role = match options.state.kind {
                    ChoiceKind::Radio => Role::RadioButton,
                    ChoiceKind::Checkbox => Role::CheckBox,
                    _ => Role::ListBoxOption,
                };
                let choice = control(("field-option", row_i), item.label.clone(), c)
                    .debug_selector(move || format!("field-option-{row_i}"))
                    .without_pressed_fill()
                    .role(choice_role)
                    .aria_selected(on)
                    .when(
                        matches!(options.state.kind, ChoiceKind::Radio | ChoiceKind::Checkbox),
                        |s| s.aria_toggled(if on { Toggled::True } else { Toggled::False }),
                    )
                    .when(!item.selectable, |s| s.tab_stop(false))
                    .when(options.state.highlighted(row_i), |s| {
                        s.surface(c.hover, Some(c.line))
                    })
                    .when_else(
                        combo,
                        |s| choice::option(s, on, cx).py(px(3.)),
                        |s| {
                            s.w_full()
                                .min_h(px(30.))
                                .gap(px(9.))
                                .px(px(8.))
                                .py(px(4.))
                                .child(icon(symbol, 16.).text_color(if on {
                                    c.accent
                                } else {
                                    c.muted
                                }))
                        },
                    )
                    .child(div().flex_1().min_w_0().child(item.label.clone()))
                    .when(combo, |s| s.child(choice::check(on)));
                list = if item.selectable {
                    list.child(choice.on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(d) = s.dialog.as_mut()
                            && let Some(options) = d.field_options.as_mut()
                        {
                            options.state.choose(row_i);
                            if options.state.kind == ChoiceKind::Combo {
                                options.expanded = false;
                            }
                            d.error = None;
                        }
                        cx.notify();
                    })))
                } else {
                    list.child(choice.aria_description("Read only").opacity(0.55))
                };
            }
            body = body.child(div().text_color(c.muted).child(label));
            if options.state.kind == ChoiceKind::Combo {
                let summary = options
                    .state
                    .selected_row()
                    .map_or("Show choices", |row| row.label.as_str())
                    .to_owned();
                let trigger = control("field-combo", label, c)
                    .debug_selector(|| "field-combo".into())
                    .without_pressed_fill()
                    .role(Role::ComboBox)
                    .w_full()
                    .aria_value(summary.clone())
                    .aria_expanded(options.expanded)
                    .surface(c.bg, Some(c.line))
                    .min_h(px(32.))
                    .text_size(px(13.))
                    .px(choice::TRIGGER_PADDING)
                    .gap(px(4.))
                    .child(div().flex_1().min_w_0().child(summary))
                    .child(icon(
                        if options.expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        16.,
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(options) =
                            s.dialog.as_mut().and_then(|d| d.field_options.as_mut())
                        {
                            options.expanded = !options.expanded;
                        }
                        cx.notify();
                    }));
                body = body.child(col().min_h_0().gap(choice::OFFSET).child(trigger).when(
                    options.expanded,
                    |group| {
                        group.child(
                            choice::panel(cx)
                                .debug_selector(|| "field-combo-menu".into())
                                .min_h_0()
                                .w_full()
                                .child(skaf_ui::smooth_scroll_with(list, &options.scroll)),
                        )
                    },
                ));
            } else {
                body = body.child(skaf_ui::smooth_scroll_with(list, &options.scroll));
            }
        }
        let previous = self.next_eligible_field(Some(index), true).is_some();
        let next = self.next_eligible_field(Some(index), false).is_some();
        Some(
            body.child(
                row()
                    .gap(px(8.))
                    .when(previous, |row| {
                        row.child(
                            control("previous-field", "Previous field", c)
                                .px(px(7.))
                                .py(px(3.))
                                .gap(px(5.))
                                .child(icon("chevron-left", 14.))
                                .child("Previous field")
                                .on_click(
                                    cx.listener(move |s, _, w, cx| s.form_step(index, true, w, cx)),
                                ),
                        )
                    })
                    .when(next, |row| {
                        row.child(
                            control("next-field", "Next field", c)
                                .px(px(7.))
                                .py(px(3.))
                                .gap(px(5.))
                                .child("Next field")
                                .child(icon("chevron-right", 14.))
                                .on_click(
                                    cx.listener(move |s, _, w, cx| {
                                        s.form_step(index, false, w, cx)
                                    }),
                                ),
                        )
                    })
                    .when(previous || next, |row| {
                        row.child(
                            div()
                                .text_color(c.muted)
                                .text_size(px(11.))
                                .child("Tab moves between fields"),
                        )
                    }),
            ),
        )
    }
}
