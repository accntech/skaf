//! Edit AcroForm widgets at their position on the page.
use super::*;
use baya_pdf_engine::form_appearance::ListRows;
use gpui_component::input::{Copy, Cut, Textarea, TextareaState};

const MENU_ROW: f32 = 27.;
const MAX_MENU_HEIGHT: f32 = 216.;

enum FieldInput {
    Single(Entity<InputState>),
    Multiple(Entity<TextareaState>),
}

impl FieldInput {
    fn value(&self, cx: &App) -> String {
        match self {
            Self::Single(input) => input.read(cx).value().to_string(),
            Self::Multiple(input) => input.read(cx).value().to_string(),
        }
    }

    fn is_composing(&self, cx: &App) -> bool {
        match self {
            Self::Single(input) => input.read(cx).is_composing(),
            Self::Multiple(input) => input.read(cx).is_composing(),
        }
    }

    fn focus(&self, select: bool, w: &mut Window, cx: &mut App) {
        match self {
            Self::Single(input) => input.update(cx, |state, cx| {
                state.focus(w, cx);
                if select {
                    state.select_all(w, cx);
                }
            }),
            Self::Multiple(input) => input.update(cx, |state, cx| {
                state.focus(w, cx);
                if select {
                    state.select_all(w, cx);
                }
            }),
        }
    }

    fn render(&self, label: SharedString, height: Pixels, font: Pixels) -> AnyElement {
        match self {
            Self::Single(input) => Input::new(input)
                .appearance(false)
                .aria_label(label)
                .h(height)
                .px(px(3.))
                .py_0()
                .line_height(height)
                .text_size(font)
                .into_any_element(),
            Self::Multiple(input) => Textarea::new(input)
                .appearance(false)
                .aria_label(label)
                .h(height)
                .text_size(font)
                .line_height(font * 1.2)
                .px(px(3.))
                .py(px(2.))
                .into_any_element(),
        }
    }
}

pub(crate) struct ActiveField {
    document: DocId,
    pub(super) index: usize,
    page: usize,
    input: Option<FieldInput>,
    options: Option<FieldOptions>,
    focus: FocusHandle,
    error: Option<String>,
    _input_events: Option<Subscription>,
}

impl ActiveField {
    fn select_radio_widget(&mut self, widget: usize) {
        if let Some(options) = &mut self.options
            && options.kind == ChoiceKind::Radio
            && let Some(row) = options.items.iter().position(|row| row.index == widget)
        {
            options.choose(row);
        }
    }

    fn radio_widget(&self, fallback: usize) -> usize {
        self.options
            .as_ref()
            .filter(|options| options.kind == ChoiceKind::Radio)
            .and_then(|options| options.items.get(options.highlight))
            .map_or(fallback, |row| row.index)
    }
}

fn widget_rect(info: &baya_pdf_engine::render::PageInfo, widget: &FormWidget) -> [f64; 4] {
    let [left, bottom, right, top] = widget.rect;
    let [ax, ay] = info.user_to_view_f64(left, bottom);
    let [bx, by] = info.user_to_view_f64(right, top);
    [ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)]
}

/// Map a click in PDF user space to a visible option in the widget appearance.
fn list_row_at(widget: &FormWidget, option_count: usize, at: [f64; 2]) -> Option<usize> {
    let [left, bottom, right, top] = widget.rect;
    let (height, row_offset) = match widget.rotation {
        90 => (right - left, at[0] - left),
        180 => (top - bottom, at[1] - bottom),
        270 => (right - left, right - at[0]),
        _ => (top - bottom, top - at[1]),
    };
    let rows = widget.list.unwrap_or(ListRows {
        top: 0,
        inset: 2.,
        row: 12. * 1.15,
        size: 12.,
    });
    let index = rows.option_at(rows.top, row_offset)?;
    let bottom_of_row = rows.inset + (index - rows.top + 1) as f64 * rows.row;
    (index < option_count && bottom_of_row <= height).then_some(index)
}

fn eat_press(_: &MouseDownEvent, _: &mut Window, cx: &mut App) {
    // The field and its popup own the pointer. Leave the canvas gesture idle.
    cx.stop_propagation();
}

impl Editor {
    pub(super) fn start_inline_field(
        &mut self,
        index: usize,
        page: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let (field, widget) = self
            .form_field_at(index)
            .context("This field is no longer available.")?;
        let document = self.id()?;
        let mut options = self.field_options(index);
        if let Some(options) = &mut options
            && options.kind == ChoiceKind::Radio
        {
            // Focus and keyboard selection follow the widgets on the current page.
            options
                .items
                .retain(|item| field.widgets[item.index].page == Some(page));
            options.highlight = options
                .items
                .iter()
                .position(|item| Some(item.index) == widget)
                .unwrap_or(0);
        }
        let mut input_events = None;
        let input = if field.kind == FormFieldKind::Text
            && field.has(field_flags::MULTILINE)
            && !field.has(field_flags::PASSWORD)
        {
            let text = field.value.first().cloned().unwrap_or_default();
            let input = cx.new(|cx| TextareaState::new(w, cx).default_value(text));
            input_events = Some(cx.subscribe_in(&input, w, Self::on_inline_input));
            Some(FieldInput::Multiple(input))
        } else if field.kind == FormFieldKind::Text
            || options
                .as_ref()
                .is_some_and(|options| options.editable_combo)
        {
            let masked = field.has(field_flags::PASSWORD);
            let text = field
                .selected
                .first()
                .and_then(|&selection| field.options.get(selection))
                .map(|(value, label)| if label.is_empty() { value } else { label })
                .or_else(|| field.value.first())
                .cloned()
                .unwrap_or_default();
            let input = cx.new(|cx| InputState::new(w, cx).default_value(text).masked(masked));
            input_events = Some(cx.subscribe_in(&input, w, Self::on_inline_input));
            Some(FieldInput::Single(input))
        } else {
            None
        };
        let focus = cx.focus_handle();
        if let Some(input) = &input {
            input.focus(true, w, cx);
        } else {
            w.focus(&focus, cx);
        }
        self.clear_notice();
        self.dialog = None;
        self.closing = None;
        self.gesture = None;
        self.selected_text = None;
        self.inline_field = Some(ActiveField {
            document,
            index,
            page,
            input,
            options,
            focus,
            error: None,
            _input_events: input_events,
        });
        self.reveal_inline_field(w, cx);
        cx.notify();
        Ok(())
    }

    fn on_inline_input<T: 'static>(
        &mut self,
        _: &Entity<T>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change)
            && let Some(field) = self.inline_field.as_mut()
        {
            field.error = None;
            if let Some(options) = &mut field.options {
                options.custom_changed();
                options.expanded = false;
            }
            cx.notify();
        }
    }

    fn reveal_inline_field(&self, w: &mut Window, cx: &Context<Self>) {
        let editor = cx.weak_entity();
        w.on_next_frame(move |_, cx| {
            let _ = editor.update(cx, |editor, _| {
                let Some(active) = &editor.inline_field else {
                    return;
                };
                let Some((field, Some(i))) = editor.form_field_at(active.index) else {
                    return;
                };
                let Some(info) = editor.doc().and_then(|doc| doc.info.pages.get(active.page))
                else {
                    return;
                };
                editor.reveal_page_rect(widget_rect(info, &field.widgets[i]), px(8.));
            });
        });
    }

    pub(crate) fn activate_page_field(
        &mut self,
        index: usize,
        at: [f64; 2],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((field, widget)) = self.form_field_at(index) else {
            return;
        };
        if !editable(field, widget.and_then(|i| field.widgets.get(i))) {
            self.message("This field is read only.", cx);
            return;
        }
        let radio = widget.filter(|_| field.kind == FormFieldKind::Radio);
        let row = widget
            .filter(|_| field.kind == FormFieldKind::List)
            .and_then(|i| list_row_at(&field.widgets[i], field.options.len(), at));
        if let Err(error) = self.open_form_field(index, w, cx) {
            self.message(error.to_string(), cx);
            return;
        }
        if let Some(widget) = radio
            && let Some(active) = &mut self.inline_field
        {
            active.select_radio_widget(widget);
            self.apply_inline_value(false, w, cx);
        } else if let Some(row) = row {
            self.inline_choice(row, w, cx);
        }
    }

    pub(crate) fn finish_inline_field(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.apply_inline_value(true, w, cx)
    }

    fn apply_inline_value(&mut self, close: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut active) = self.inline_field.take() else {
            return true;
        };
        if self.active != Some(active.document) || self.page() != active.page {
            w.focus(&self.focus, cx);
            cx.notify();
            return true;
        }
        let text = active
            .input
            .as_ref()
            .map_or_else(String::new, |input| input.value(cx));
        // Keep the original scroll position when a field edit regenerates the page.
        let position = self.canvas_scroll.offset();
        match self.apply_field(active.index, active.options.as_ref(), text, cx) {
            Ok(()) => {
                self.canvas_scroll.set_offset(position);
                if close {
                    w.focus(&self.focus, cx);
                } else {
                    if let Some(options) = &mut active.options {
                        options.modified = false;
                    }
                    active.error = None;
                    self.inline_field = Some(active);
                }
                cx.notify();
                true
            }
            Err(error) => {
                active.error = Some(error.to_string());
                if let Some(input) = &active.input {
                    input.focus(false, w, cx);
                } else {
                    w.focus(&active.focus, cx);
                }
                self.inline_field = Some(active);
                cx.notify();
                false
            }
        }
    }

    fn cancel_inline_field(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.inline_field = None;
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn finish_inline_field_for_command(
        &mut self,
        command: &Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.inline_field.is_none() {
            return true;
        }
        match command {
            Command::Dismiss => {
                self.cancel_inline_field(w, cx);
                false
            }
            Command::Accept => {
                self.finish_inline_field(w, cx);
                false
            }
            // Selection and clipboard bindings belong to the focused input.
            Command::Copy | Command::SelectAll => false,
            _ => self.finish_inline_field(w, cx),
        }
    }

    pub(super) fn inline_key(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(active) = self.inline_field.as_mut() else {
            return false;
        };
        if active
            .input
            .as_ref()
            .is_some_and(|input| input.is_composing(cx))
        {
            return false;
        }
        let modifiers = key.modifiers;
        let key_name = key.key.as_str();
        if key_name == "enter" && modifiers.secondary(cx) {
            self.finish_inline_field(w, cx);
            return true;
        }
        if modifiers.alt || modifiers.control || modifiers.platform || modifiers.function {
            return false;
        }
        match key_name {
            "escape" => self.cancel_inline_field(w, cx),
            "tab" => {
                let index = active.index;
                self.form_step(index, modifiers.shift, w, cx);
            }
            "enter" if !matches!(&active.input, Some(FieldInput::Multiple(_))) => {
                self.finish_inline_field(w, cx);
            }
            "up" | "down"
                if active
                    .options
                    .as_ref()
                    .is_some_and(|o| !o.editable_combo || o.expanded) =>
            {
                if let Some(options) = &mut active.options {
                    options.move_highlight(key_name == "up");
                }
                active.error = None;
                cx.notify();
            }
            "space" if active.input.is_none() && active.options.is_some() => {
                if let Some(options) = &mut active.options {
                    if options.kind == ChoiceKind::Combo && !options.expanded {
                        options.expanded = true;
                    } else {
                        options.choose(options.highlight);
                    }
                }
                active.error = None;
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    fn inline_choice(&mut self, row: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = &mut self.inline_field else {
            return;
        };
        let Some(options) = &mut active.options else {
            return;
        };
        options.choose(row);
        active.error = None;
        if matches!(options.kind, ChoiceKind::Combo | ChoiceKind::List) {
            self.finish_inline_field(w, cx);
        } else {
            w.focus(&active.focus, cx);
            cx.notify();
        }
    }

    fn inline_choice_rows(
        &self,
        options: &FieldOptions,
        font: Pixels,
        row_height: Pixels,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let colors = self.colors();
        let name = if options.kind == ChoiceKind::Multiple {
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
        if options.items.is_empty() {
            return rows.child(div().p(px(5.)).child("No choices in this PDF"));
        }
        for (i, item) in options.items.iter().enumerate() {
            let selected = options.selected.contains(&item.index);
            let highlighted = options.highlight == i && !options.custom;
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
                    .when(options.kind == ChoiceKind::Multiple, |row| {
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
        let Some((field, Some(i))) = self.form_field_at(active.index) else {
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
        let label: SharedString = field.tooltip.as_ref().unwrap_or(&field.name).clone().into();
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
        let choice_kind = active.options.as_ref().map(|options| options.kind);
        let mut overlays = vec![];
        if matches!(choice_kind, Some(ChoiceKind::Radio | ChoiceKind::Checkbox)) {
            let toggled = active
                .options
                .as_ref()
                .is_some_and(|options| options.selected.contains(&active.radio_widget(i)));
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
            let answer = active.options.as_ref().and_then(|options| {
                options
                    .items
                    .iter()
                    .find(|row| options.selected.contains(&row.index))
            });
            let field_view = cover
                .bg(c.bg)
                .occlude()
                .on_mouse_down(MouseButton::Left, eat_press);
            if let Some(options) = active
                .options
                .as_ref()
                .filter(|options| matches!(options.kind, ChoiceKind::List | ChoiceKind::Multiple))
            {
                let row_height = widget
                    .list
                    .as_ref()
                    .map_or(MENU_ROW, |rows| (rows.row as f32 * self.scale).max(12.));
                let row_height = px(row_height.min(height));
                overlays.push(
                    field_view
                        .track_focus(&active.focus)
                        .child(
                            self.inline_choice_rows(options, font, row_height, cx)
                                .h_full(),
                        )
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
                    .filter(|o| o.kind == ChoiceKind::Combo)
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
            .filter(|o| o.kind == ChoiceKind::Combo && o.expanded)
        {
            let rows = options.items.len().max(1) as f32 * MENU_ROW;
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
                    .child(
                        self.inline_choice_rows(options, px(12.), px(MENU_ROW), cx)
                            .h_full(),
                    )
                    .into_any_element(),
            );
        }

        let location = field_location(field, Some(widget), &field_pages(&doc.form));
        let linked = location
            .split_once(" · Shares")
            .map(|(_, other)| format!("Shares{other}"));
        if let Some((message, error)) = active
            .error
            .clone()
            .map(|s| (s, true))
            .or_else(|| linked.map(|s| (s, false)))
        {
            let width = width.max(174.).min(page_width);
            let menu_below = active.options.as_ref().is_some_and(|options| {
                if options.kind != ChoiceKind::Combo || !options.expanded {
                    return false;
                }
                let desired =
                    (options.items.len().max(1) as f32 * MENU_ROW).min(MAX_MENU_HEIGHT) + 2.;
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
