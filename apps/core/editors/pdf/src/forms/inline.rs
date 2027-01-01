//! Edit AcroForm widgets at their position on the page.
mod overlay;
use super::*;
use gpui_component::input::{Copy, Cut, Textarea, TextareaState};
use skaf_pdf_engine::form_appearance::ListRows;

const MENU_ROW: f32 = 27.;
const MAX_MENU_HEIGHT: f32 = 216.;

enum FieldInput<'a> {
    Single(&'a Entity<InputState>),
    Multiple(&'a Entity<TextareaState>),
}

impl FieldInput<'_> {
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

    fn render(&self, label: SharedString, height: Pixels, font: Pixels, combo: bool) -> AnyElement {
        match self {
            Self::Single(input) => Input::new(input)
                .appearance(false)
                .aria_label(label)
                .h(height)
                .px(if combo {
                    ::ui::choice::TRIGGER_PADDING
                } else {
                    px(3.)
                })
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

struct InlineInput<S: 'static> {
    entity: Entity<S>,
    _events: Subscription,
}

enum InlineMode {
    Single(InlineInput<InputState>),
    Multiple(InlineInput<TextareaState>),
    Choices(FieldOptions),
    EditableCombo {
        input: InlineInput<InputState>,
        choices: FieldOptions,
    },
}

impl InlineMode {
    fn input(&self) -> Option<FieldInput<'_>> {
        match self {
            Self::Single(input) | Self::EditableCombo { input, .. } => {
                Some(FieldInput::Single(&input.entity))
            }
            Self::Multiple(input) => Some(FieldInput::Multiple(&input.entity)),
            Self::Choices(_) => None,
        }
    }

    fn options(&self) -> Option<&FieldOptions> {
        match self {
            Self::Choices(options)
            | Self::EditableCombo {
                choices: options, ..
            } => Some(options),
            _ => None,
        }
    }

    fn options_mut(&mut self) -> Option<&mut FieldOptions> {
        match self {
            Self::Choices(options)
            | Self::EditableCombo {
                choices: options, ..
            } => Some(options),
            _ => None,
        }
    }
}

pub(crate) struct ActiveField {
    document: DocId,
    pub(super) index: usize,
    page: usize,
    mode: InlineMode,
    focus: FocusHandle,
    error: Option<String>,
}

#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "GPUI's test attribute does not mark its function body as a Rust test for Clippy"
)]
impl ActiveField {
    pub(super) fn mark_input(&self, w: &mut Window, cx: &mut App) {
        use gpui::EntityInputHandler as _;
        let Some(FieldInput::Single(input)) = self.mode.input() else {
            panic!("expected single-line input");
        };
        input.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "に", None, w, cx);
            assert!(state.is_composing());
        });
    }

    pub(super) fn choice_scroll(&self) -> &ScrollHandle {
        &self.mode.options().unwrap().scroll
    }

    pub(super) fn choice_focused(&self, w: &Window, _cx: &App) -> bool {
        self.focus.is_focused(w)
    }
}

impl ActiveField {
    fn select_radio_widget(&mut self, widget: usize) {
        if let Some(options) = self.mode.options_mut() {
            options.state.choose_radio_widget(widget);
        }
    }

    fn radio_widget(&self, fallback: usize) -> usize {
        self.mode
            .options()
            .and_then(|o| o.state.radio_widget())
            .unwrap_or(fallback)
    }
}

pub(super) fn widget_rect(
    info: &skaf_pdf_engine::render::PageInfo,
    widget: &FormWidget,
) -> [f64; 4] {
    crate::geometry::user_to_view(info, widget.rect)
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
        let (field, _) = self
            .form_field_at(index)
            .context("This field is no longer available.")?;
        let document = self.id()?;
        let options = self.field_options(index, Some(page));
        let mode = if field.kind == FormFieldKind::Text
            && field.has(field_flags::MULTILINE)
            && !field.has(field_flags::PASSWORD)
        {
            let text = field.value.first().cloned().unwrap_or_default();
            let input = cx.new(|cx| TextareaState::new(w, cx).default_value(text));
            if !field.has(field_flags::FILE_SELECT) {
                crate::autocorrect::attach(&input, w, cx);
            }
            InlineMode::Multiple(InlineInput {
                _events: cx.subscribe_in(&input, w, Self::on_inline_input),
                entity: input,
            })
        } else if field.kind == FormFieldKind::Text
            || options
                .as_ref()
                .is_some_and(|options| options.state.editable_combo)
        {
            let masked = field.has(field_flags::PASSWORD);
            let text = field
                .selected
                .first()
                .and_then(|&selection| field.options.get(selection))
                .map(fields::option_label)
                .or_else(|| field.value.first().map(String::as_str))
                .map(str::to_owned)
                .unwrap_or_default();
            let input = cx.new(|cx| InputState::new(w, cx).default_value(text).masked(masked));
            if field.kind == FormFieldKind::Text && !masked && !field.has(field_flags::FILE_SELECT)
            {
                crate::autocorrect::attach(&input, w, cx);
            }
            let input = InlineInput {
                _events: cx.subscribe_in(&input, w, Self::on_inline_input),
                entity: input,
            };
            if let Some(choices) = options {
                InlineMode::EditableCombo { input, choices }
            } else {
                InlineMode::Single(input)
            }
        } else {
            InlineMode::Choices(options.context("This field is no longer available.")?)
        };
        let focus = cx.focus_handle();
        if let Some(input) = mode.input() {
            input.focus(true, w, cx);
        } else {
            w.focus(&focus, cx);
        }
        self.clear_notice();
        self.dialog = crate::dialogs::Modal::Closed;
        self.gesture = None;
        self.selected_text = None;
        self.inline_field = Some(ActiveField {
            document,
            index,
            page,
            mode,
            focus,
            error: None,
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
            if let InlineMode::EditableCombo {
                choices: options, ..
            } = &mut field.mode
            {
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
        if self.pdf_active() != Some(active.document) || self.page() != active.page {
            w.focus(&self.focus, cx);
            cx.notify();
            return true;
        }
        let text = active
            .mode
            .input()
            .map_or_else(String::new, |input| input.value(cx));
        // Keep the original scroll position when a field edit regenerates the page.
        let position = self.canvas_scroll.offset();
        match self.apply_field(active.index, active.mode.options(), text, cx) {
            Ok(()) => {
                self.canvas_scroll.set_offset(position);
                if close {
                    w.focus(&self.focus, cx);
                } else {
                    if let Some(options) = active.mode.options_mut() {
                        options.state.mark_committed();
                    }
                    active.error = None;
                    self.inline_field = Some(active);
                }
                cx.notify();
                true
            }
            Err(error) => {
                active.error = Some(error.to_string());
                if let Some(input) = active.mode.input() {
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
            .mode
            .input()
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
            "enter" if !matches!(active.mode, InlineMode::Multiple(_)) => {
                self.finish_inline_field(w, cx);
            }
            "up" | "down"
                if matches!(&active.mode, InlineMode::Choices(_))
                    || matches!(&active.mode, InlineMode::EditableCombo { choices, .. } if choices.expanded) =>
            {
                if let Some(options) = active.mode.options_mut() {
                    options.move_highlight(key_name == "up");
                }
                active.error = None;
                cx.notify();
            }
            "space" if matches!(active.mode, InlineMode::Choices(_)) => {
                if let InlineMode::Choices(options) = &mut active.mode {
                    options.press_space();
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
        let Some(options) = active.mode.options_mut() else {
            return;
        };
        options.state.choose(row);
        active.error = None;
        if matches!(options.state.kind, ChoiceKind::Combo | ChoiceKind::List) {
            self.finish_inline_field(w, cx);
        } else {
            w.focus(&active.focus, cx);
            cx.notify();
        }
    }
}
