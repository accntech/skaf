use super::*;
use ::ui::choice;

impl Editor {
    fn inline_choice_rows(
        &self,
        options: &FieldOptions,
        font: Pixels,
        row_height: Pixels,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let colors = self.colors();
        let combo = options.state.kind == ChoiceKind::Combo;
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
            .when(combo, |rows| rows.gap(choice::GAP))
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
                    .when_else(
                        combo,
                        |row| {
                            choice::option(row, selected, cx)
                                .debug_selector(move || format!("inline-combo-row-{i}"))
                                .when(highlighted, |row| {
                                    row.surface(colors.hover, Some(colors.line))
                                })
                        },
                        |row| {
                            row.surface(background, None)
                                .rounded_none()
                                .w_full()
                                .gap(px(4.))
                                .px(px(5.))
                                .text_size(font)
                        },
                    )
                    .h(row_height)
                    .items_center()
                    .when(options.state.kind == ChoiceKind::Multiple, |row| {
                        let symbol = if selected { "square-check" } else { "square" };
                        row.child(icon(symbol, f32::from(font)))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(item.label.clone()),
                    )
                    .when(combo, |row| row.child(choice::check(selected)))
                    .on_click(cx.listener(move |editor, _, w, cx| editor.inline_choice(i, w, cx))),
            );
        }
        rows
    }

    pub(crate) fn form_overlay(&self, page: usize, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(active) = self
            .inline_field
            .as_ref()
            .filter(|active| active.page == page && Some(active.document) == self.pdf_active())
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
            .debug_selector(|| "inline-form-field".into())
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(heights)
            .border_1()
            .border_color(edge)
            .overflow_hidden();
        let choice_kind = active.mode.options().map(|options| options.state.kind);
        let mut overlays = vec![];
        if matches!(choice_kind, Some(ChoiceKind::Radio | ChoiceKind::Checkbox)) {
            let toggled = active
                .mode
                .options()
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
                .mode
                .options()
                .and_then(|options| options.state.selected_row());
            let field_view = cover
                .bg(c.bg)
                .occlude()
                .on_mouse_down(MouseButton::Left, eat_press);
            if let Some(options) = active.mode.options().filter(|options| {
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
                        .child(::ui::smooth_scroll_with(
                            self.inline_choice_rows(options, font, row_height, cx)
                                .h_full(),
                            &options.scroll,
                        ))
                        .into_any_element(),
                );
            } else {
                let mut content = row().size_full().items_center().gap_0();
                if let Some(input) = active.mode.input() {
                    content = content.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(!doc.allows_copying(), |div| {
                                div.capture_action(|_: &Copy, _, cx| cx.stop_propagation())
                                    .capture_action(|_: &Cut, _, cx| cx.stop_propagation())
                            })
                            .child(input.render(
                                label.clone(),
                                heights - px(2.),
                                font,
                                choice_kind == Some(ChoiceKind::Combo),
                            )),
                    );
                } else if choice_kind == Some(ChoiceKind::Combo) {
                    content = content.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(choice::TRIGGER_PADDING)
                            .text_size(font)
                            .truncate()
                            .child(answer.map_or_else(String::new, |row| row.label.clone())),
                    );
                }
                if let Some(options) = active
                    .mode
                    .options()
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
                                    && let Some(o) = field.mode.options_mut()
                                {
                                    o.expanded = !o.expanded;
                                    if let Some(input) = field.mode.input() {
                                        input.focus(false, w, cx);
                                    } else {
                                        w.focus(&field.focus, cx);
                                    }
                                    cx.notify();
                                }
                            }));
                    content = content.child(button);
                }
                let field_view = if active.mode.input().is_none() {
                    field_view
                        .track_focus(&active.focus)
                        .aria_label(label.clone())
                } else {
                    field_view
                };
                overlays.push(field_view.child(content).into_any_element());
            }
        }

        let mut menu_below = false;
        if let Some(options) = active
            .mode
            .options()
            .filter(|o| o.state.kind == ChoiceKind::Combo && o.expanded)
        {
            let count = options.state.items.len().max(1) as f32;
            let rows = choice::ROW_HEIGHT * count + choice::GAP * (count - 1.);
            let desired = f32::from(rows.min(px(MAX_MENU_HEIGHT)) + choice::INSET * 2.);
            let gap = f32::from(choice::OFFSET);
            let available_below = page_height - bottom;
            let above = available_below < desired + gap && y > available_below;
            menu_below = !above;
            let available = if above { y } else { available_below };
            let height = desired.min(available - gap).max(1.);
            let top = if above {
                y - height - gap
            } else {
                bottom + gap
            };
            let menu_width = width.max(145.).min(page_width);
            let left = (x - (menu_width - width)).clamp(0., page_width - menu_width);
            overlays.push(
                choice::panel(cx)
                    .id("inline-choice-popup")
                    .debug_selector(|| "inline-choice-popup".into())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(menu_width))
                    .h(px(height))
                    .overflow_hidden()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, eat_press)
                    .child(::ui::smooth_scroll_with(
                        self.inline_choice_rows(options, px(13.), choice::ROW_HEIGHT, cx)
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
