use super::*;

impl Editor {
    fn inline_choice_rows(
        &self,
        options: &FieldOptions,
        font: Pixels,
        row_height: Pixels,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let colors = self.colors();
        let name = if options.state.kind == ChoiceKind::Multiple {
            "Select one or more answers"
        } else {
            "Choices"
        };
        let mut rows = col()
            .id("inline-field-choices")
            .role(Role::ListBox)
            .aria_label(name)
            .track_scroll(&options.scroll)
            .overflow_y_scroll();
        if options.state.items.is_empty() {
            return rows.child(div().p(px(5.)).child("No choices in this PDF"));
        }
        for (i, item) in options.state.items.iter().enumerate() {
            let selected = options.state.is_selected(item.index);
            let highlighted = options.state.highlighted(i);
            let background = if selected {
                colors.tint
            } else if highlighted {
                colors.hover
            } else {
                colors.bg
            };
            rows = rows.child(
                control(("inline-field-option", i), item.label.clone(), colors)
                    .without_pressed_fill()
                    .role(Role::ListBoxOption)
                    .aria_selected(selected)
                    .surface(background, None)
                    .rounded_none()
                    .w_full()
                    .h(row_height)
                    .items_center()
                    .gap(px(4.))
                    .px(px(5.))
                    .text_size(font)
                    .when(options.state.kind == ChoiceKind::Multiple, |row| {
                        let symbol = if selected { "square-check" } else { "square" };
                        row.child(icon(symbol, f32::from(font)))
                    })
                    .child(div().min_w_0().truncate().child(item.label.clone()))
                    .on_click(cx.listener(move |editor, _, w, cx| editor.inline_choice(i, w, cx))),
            );
        }
        rows
    }

    pub(crate) fn form_overlay(&self, page: usize, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(active) = self
            .inline_field
            .as_ref()
            .filter(|active| active.page == page && Some(active.document) == self.active)
        else {
            return vec![];
        };
        let Some(doc) = self.doc() else { return vec![] };
        let Some(info) = doc.info.pages.get(page) else {
            return vec![];
        };
        let Some((field, target)) = self.form_entry_at(active.index) else {
            return vec![];
        };
        let Some(i) = target.widget else {
            return vec![];
        };
        let Some(widget) = field
            .widgets
            .get(active.radio_widget(i))
            .filter(|w| w.page == Some(page))
        else {
            return vec![];
        };
        let [x, y, right, bottom] = widget_rect(info, widget).map(|v| v as f32 * self.scale);
        let (page_width, page_height) = (info.width * self.scale, info.height * self.scale);
        let (width, height) = (right - x, bottom - y);
        if width <= 0. || height <= 0. {
            return vec![];
        }
        let c = self.colors();
        let edge = if active.error.is_some() {
            c.danger
        } else {
            c.accent
        };
        let label: SharedString = field_label(field, target.field).into();
        let font = px((12. * self.scale).clamp(8., 24.).min(height));
        let heights = px(height);
        let cover = div()
            .id(("inline-form-field", active.index))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(heights)
            .border_1()
            .border_color(edge)
            .overflow_hidden();
        let choice_kind = active.options.as_ref().map(|options| options.state.kind);
        let mut overlays = vec![];
        if matches!(choice_kind, Some(ChoiceKind::Radio | ChoiceKind::Checkbox)) {
            let toggled = active
                .options
                .as_ref()
                .is_some_and(|options| options.state.is_selected(active.radio_widget(i)));
            overlays.push(
                cover
                    .track_focus(&active.focus)
                    .role(if choice_kind == Some(ChoiceKind::Radio) {
                        Role::RadioButton
                    } else {
                        Role::CheckBox
                    })
                    .aria_label(label.clone())
                    .aria_toggled(if toggled {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .into_any_element(),
            );
        } else {
            let answer = active
                .options
                .as_ref()
                .and_then(|options| options.state.selected_row());
            let field_view = cover
                .bg(c.bg)
                .occlude()
                .on_mouse_down(MouseButton::Left, eat_press);
            if let Some(options) = active.options.as_ref().filter(|options| {
                matches!(options.state.kind, ChoiceKind::List | ChoiceKind::Multiple)
            }) {
                let row_height = widget
                    .list
                    .as_ref()
                    .map_or(MENU_ROW, |rows| (rows.row as f32 * self.scale).max(12.));
                let row_height = px(row_height.min(height));
                overlays.push(
                    field_view
                        .track_focus(&active.focus)
                        .child(skaf_ui::smooth_scroll_with(
                            self.inline_choice_rows(options, font, row_height, cx)
                                .h_full(),
                            &options.scroll,
                        ))
                        .into_any_element(),
                );
            } else {
                let mut content = row().size_full().items_center().gap_0();
                if let Some(input) = &active.input {
                    content = content.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(!doc.allows_copying(), |div| {
                                div.capture_action(|_: &Copy, _, cx| cx.stop_propagation())
                                    .capture_action(|_: &Cut, _, cx| cx.stop_propagation())
                            })
                            .child(input.render(label.clone(), heights - px(2.), font)),
                    );
                } else if choice_kind == Some(ChoiceKind::Combo) {
                    content = content.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(4.))
                            .text_size(font)
                            .truncate()
                            .child(answer.map_or_else(String::new, |row| row.label.clone())),
                    );
                }
                if let Some(options) = active
                    .options
                    .as_ref()
                    .filter(|o| o.state.kind == ChoiceKind::Combo)
                {
                    let button =
                        control("inline-toggle-choices", format!("Choices for {label}"), c)
                            .without_pressed_fill()
                            .role(Role::ComboBox)
                            .aria_expanded(options.expanded)
                            .surface(c.bg, None)
                            .rounded_none()
                            .px(px(1.))
                            .h_full()
                            .child(icon(
                                if options.expanded {
                                    "chevron-up"
                                } else {
                                    "chevron-down"
                                },
                                height.clamp(10., 16.),
                            ))
                            .on_click(cx.listener(|editor, _, w, cx| {
                                if let Some(field) = &mut editor.inline_field
                                    && let Some(o) = &mut field.options
                                {
                                    o.expanded = !o.expanded;
                                    if let Some(input) = &field.input {
                                        input.focus(false, w, cx);
                                    } else {
                                        w.focus(&field.focus, cx);
                                    }
                                    cx.notify();
                                }
                            }));
                    content = content.child(button);
                }
                let field_view = if active.input.is_none() {
                    field_view
                        .track_focus(&active.focus)
                        .aria_label(label.clone())
                } else {
                    field_view
                };
                overlays.push(field_view.child(content).into_any_element());
            }
        }

        if let Some(options) = active
            .options
            .as_ref()
            .filter(|o| o.state.kind == ChoiceKind::Combo && o.expanded)
        {
            let rows = options.state.items.len().max(1) as f32 * MENU_ROW;
            let desired = rows.min(MAX_MENU_HEIGHT) + 2.;
            let available_below = page_height - bottom;
            let above = available_below < desired && y > available_below;
            let available = if above { y } else { available_below };
            let height = desired.min(available - 2.).max(1.);
            let top = if above { y - height - 2. } else { bottom + 2. };
            let width = width.max(145.).min(page_width);
            overlays.push(
                div()
                    .id("inline-choice-popup")
                    .absolute()
                    .left(px(x.min(page_width - width)))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.))
                    .shadow_md()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, eat_press)
                    .child(skaf_ui::smooth_scroll_with(
                        self.inline_choice_rows(options, px(12.), px(MENU_ROW), cx)
                            .h_full(),
                        &options.scroll,
                    ))
                    .into_any_element(),
            );
        }

        let linked = shared_answer(field, Some(widget), &field_pages(&doc.form));
        if let Some((message, error)) = active
            .error
            .clone()
            .map(|s| (s, true))
            .or_else(|| linked.map(|s| (s, false)))
        {
            let width = width.max(174.).min(page_width);
            let menu_below = active.options.as_ref().is_some_and(|options| {
                if options.state.kind != ChoiceKind::Combo || !options.expanded {
                    return false;
                }
                let desired =
                    (options.state.items.len().max(1) as f32 * MENU_ROW).min(MAX_MENU_HEIGHT) + 2.;
                let below = page_height - bottom;
                !(below < desired && y > below)
            });
            let top = if !menu_below && bottom + 50. <= page_height {
                bottom + 3.
            } else {
                (y - 48.).max(0.)
            };
            overlays.push(
                div()
                    .absolute()
                    .left(px(x.min(page_width - width)))
                    .top(px(top))
                    .w(px(width))
                    .border_1()
                    .border_color(if error { c.danger } else { c.line })
                    .bg(c.bg)
                    .text_color(if error { c.danger } else { c.muted })
                    .rounded(px(4.))
                    .px(px(5.))
                    .py(px(3.))
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .child(message)
                    .into_any_element(),
            );
        }
        overlays
    }
}
