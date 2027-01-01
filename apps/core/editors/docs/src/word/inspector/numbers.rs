//! Type a paragraph value or scrub its label. Each gesture commits at most once.
use super::*;
use skaf_docs::doc::{props::LineSpacing, resolve::ResolvedPara};

#[derive(Clone, Copy, PartialEq)]
enum Measure {
    Points,
    Multiple,
    AtLeast,
    Exactly,
}

impl Measure {
    fn unit(self) -> &'static str {
        match self {
            Self::Multiple => "×",
            _ => "pt",
        }
    }

    fn bounds(self) -> (f64, f64, f64) {
        match self {
            Self::Points | Self::AtLeast => (0., 1584., 1.),
            Self::Multiple => (0.06, 132., 0.01),
            Self::Exactly => (0.7, 1584., 1.),
        }
    }

    fn parse(self, text: &str) -> Option<f64> {
        let (min, max, _) = self.bounds();
        text.parse().ok().filter(|v| (min..=max).contains(v))
    }
}

#[derive(Clone, Copy)]
struct Setting {
    id: &'static str,
    label: &'static str,
    command: &'static str,
    key: &'static str,
    measure: Measure,
}

fn line_setting(line: LineSpacing) -> (Setting, f32) {
    let (measure, key, label, value) = match line {
        LineSpacing::Multiple(n) => (Measure::Multiple, "value", "Line spacing", n),
        LineSpacing::Physical {
            length: n,
            exact: false,
        } => (Measure::AtLeast, "atLeast", "Line (at least)", n),
        LineSpacing::Physical {
            length: n,
            exact: true,
        } => (Measure::Exactly, "exactly", "Line (exact)", n),
    };
    (
        Setting {
            id: "word-format-line-spacing",
            label,
            command: "para.lineSpacing",
            key,
            measure,
        },
        value,
    )
}

enum EditMode {
    Typing,
    Scrubbing { last_x: Pixels },
}

struct Edit {
    field: Entity<InputState>,
    original: SharedString,
    selection: skaf_docs::Selection,
    revision: u64,
    setting: Setting,
    mode: EditMode,
    preview: Option<Rc<WordPreview>>,
}

impl Edit {
    fn new(field: &Entity<InputState>, setting: Setting, session: &WordSession, cx: &App) -> Self {
        Self {
            field: field.clone(),
            original: field.read(cx).value(),
            selection: session.sel.clone(),
            revision: session.rev(),
            setting,
            mode: EditMode::Typing,
            preview: None,
        }
    }

    fn matches(&self, session: &WordSession) -> bool {
        session.sel == self.selection && session.rev() == self.revision
    }

    fn params(&self, value: f64) -> Option<Value> {
        let measure = self.setting.measure;
        if Some(value) == measure.parse(&self.original) {
            return None;
        }
        Some(json!({(self.setting.key):value}))
    }
}

pub(in crate::word) struct ParagraphInputs {
    pub(in crate::word) collapsed: std::collections::HashSet<&'static str>,
    fields: [Entity<InputState>; 3],
    settings: Cell<[Setting; 3]>,
    edit: Option<Edit>,
}

const BEFORE: Setting = Setting {
    id: "word-format-before",
    label: "Space before",
    command: "para.spacing",
    key: "before",
    measure: Measure::Points,
};
const AFTER: Setting = Setting {
    id: "word-format-after",
    label: "Space after",
    key: "after",
    ..BEFORE
};

impl ParagraphInputs {
    pub(in crate::word) fn focus_spacing(&self, w: &mut Window, cx: &mut App) {
        w.focus(&self.fields[0].read(cx).focus_handle(cx), cx);
    }

    pub(in crate::word) fn new<Editor: crate::Host>(
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let (line, _) = line_setting(LineSpacing::Multiple(1.));
        let settings = [BEFORE, AFTER, line];
        let fields = std::array::from_fn(|index| {
            let field = cx.new(|cx| {
                InputState::new(w, cx).validate(|text, _| {
                    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
                    crate::ui::digits_only(whole) && crate::ui::digits_only(fraction)
                })
            });
            cx.subscribe_in(
                &field,
                w,
                move |editor, field, event: &InputEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let Some(inputs) = &mut tab.fields.paragraph_inputs else {
                        return;
                    };
                    if !inputs.fields.contains(field) {
                        return;
                    }
                    match event {
                        InputEvent::Focus => {
                            let setting = inputs.settings.get()[index];
                            inputs.edit = Some(Edit::new(field, setting, &tab.session, cx));
                            field.update(cx, |input, cx| input.select_all(w, cx));
                        }
                        InputEvent::PressEnter { .. } => {
                            editor.finish_paragraph_number(field, true, w, cx)
                        }
                        InputEvent::Blur => editor.finish_paragraph_number(field, false, w, cx),
                        _ => {}
                    }
                    cx.notify();
                },
            )
            .detach();
            field
        });
        Self {
            fields,
            collapsed: ["word-format-pagination"].into(),
            settings: Cell::new(settings),
            edit: None,
        }
    }

    pub(super) fn rows<Editor: crate::Host>(
        &self,
        id: WordId,
        tab: &WordTab,
        editor: &Editor,
        para: &ResolvedPara,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Div {
        let c = editor.colors();
        let (line, spacing) = line_setting(para.line_spacing);
        let settings = [BEFORE, AFTER, line];
        self.settings.set(settings);
        let values = [para.space_before, para.space_after, spacing];
        let [before_setting, after_setting, line_setting] = std::array::from_fn(|index| {
            let field = &self.fields[index];
            let setting = settings[index];
            if let Some(edit) = self.edit.as_ref().filter(|edit| &edit.field == field) {
                return edit.setting;
            }
            let current = values[index].to_string();
            if field.read(cx).value().as_str() != current {
                field.update(cx, |input, cx| input.set_value(current, w, cx));
            }
            setting
        });
        let [before_field, after_field, line_field] = &self.fields;
        let mode_label = match line_setting.measure {
            Measure::Multiple => "Multiple",
            Measure::AtLeast => "At least",
            Measure::Exactly => "Exactly",
            Measure::Points => "Multiple",
        };
        col()
            .gap(px(8.))
            .child(
                col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c.muted)
                            .child("Paragraph spacing"),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(px(6.))
                            .child(before_setting.compact_column(
                                before_field,
                                "Before",
                                editor,
                                cx,
                            ))
                            .child(after_setting.compact_column(after_field, "After", editor, cx)),
                    ),
            )
            .child(
                col()
                    .gap(px(4.))
                    .child(line_setting.scrub_label(line_field, "Line spacing", editor, cx))
                    .child(
                        row()
                            .w_full()
                            .gap(px(6.))
                            .child(div().flex_1().min_w_0().child(
                                toolbar::panel_line_spacing_button(id, tab, para, mode_label, cx),
                            ))
                            .child(line_setting.input_box(line_field, editor, cx)),
                    ),
            )
            // Track the pointer even when it travels beyond the label or panel.
            .child(Self::tracker(cx))
    }

    fn tracker<Editor: crate::Host>(cx: &Context<Editor>) -> impl IntoElement + use<Editor> {
        let moved = cx.listener(|editor, event: &MouseMoveEvent, w, cx| {
            editor.scrub_paragraph(event.position.x, event.modifiers.shift, false, w, cx);
        });
        let released = cx.listener(|editor, event: &MouseUpEvent, w, cx| {
            editor.scrub_paragraph(event.position.x, event.modifiers.shift, true, w, cx);
        });
        gpui::canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                w.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture
                        && event.pressed_button == Some(MouseButton::Left)
                    {
                        moved(event, w, cx);
                    }
                });
                w.on_mouse_event(move |event: &MouseUpEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        released(event, w, cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    pub(in crate::word) fn cancel_edit(&mut self) {
        self.edit = None;
    }

    pub(in crate::word) fn cancel_scrub(&mut self) -> bool {
        self.edit
            .take_if(|edit| matches!(edit.mode, EditMode::Scrubbing { .. }))
            .is_some()
    }
}

impl WordTab {
    // Build at most one preview per frame, even when multiple pointer events arrive.
    pub(in crate::word) fn paragraph_preview(&mut self, cx: &App) -> Option<Rc<WordPreview>> {
        let inputs = self.fields.paragraph_inputs.as_mut()?;
        let edit = inputs.edit.as_mut()?;
        if !matches!(edit.mode, EditMode::Scrubbing { .. }) {
            return None;
        }
        if !self.inspector
            || self.panel != DocsPanel::Format
            || !edit.matches(&self.session)
            || self.storage.read_only()
        {
            inputs.cancel_edit();
            return None;
        }
        if let Some(preview) = &edit.preview {
            return Some(preview.clone());
        }
        let value = edit.setting.measure.parse(&edit.field.read(cx).value())?;
        let params = edit.params(value)?;
        let (doc, selection, layout) =
            self.session.preview_layout(edit.setting.command, &params)?;
        let preview = Rc::new(WordPreview {
            doc,
            selection,
            layout,
        });
        edit.preview = Some(preview.clone());
        Some(preview)
    }
}

trait WordInspectorNumbersExt: crate::Host {
    fn scrub_paragraph(
        &mut self,
        x: Pixels,
        shift: bool,
        release: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self
            .word_mut()
            .and_then(|tab| tab.fields.paragraph_inputs.as_mut())
            .and_then(|inputs| inputs.edit.as_mut())
        else {
            return;
        };
        let EditMode::Scrubbing { last_x } = &mut edit.mode else {
            return;
        };
        let field = edit.field.clone();
        let (min, max, step) = edit.setting.measure.bounds();
        let stride = if step == 1. { 4. } else { 2. };
        let ticks = (f32::from(x - *last_x) / stride).trunc();
        // Apply Shift only to new movement, so releasing it never jumps the value.
        if ticks != 0.
            && let Ok(start) = field.read(cx).value().parse::<f64>()
        {
            *last_x += px(ticks * stride);
            let delta = f64::from(ticks) * step * if shift { 10. } else { 1. };
            let value = (start + delta).clamp(min, max);
            let text = ((value * 10000.).round() / 10000.).to_string();
            if field.read(cx).value().as_str() != text {
                edit.preview = None;
                field.update(cx, |input, cx| input.set_value(text, w, cx));
                cx.notify();
            }
        }
        if release {
            self.finish_paragraph_number(&field, false, w, cx);
        }
        cx.stop_propagation();
    }

    fn step_paragraph_number(
        &mut self,
        field: &Entity<InputState>,
        setting: Setting,
        direction: f64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let Some(inputs) = &mut tab.fields.paragraph_inputs else {
            return;
        };
        if !inputs.fields.contains(field)
            || !tab.inspector
            || tab.panel != DocsPanel::Format
            || tab.storage.read_only()
        {
            return;
        }
        // Commit a typed value and its step together, preserving the original selection.
        let edit = inputs
            .edit
            .get_or_insert_with(|| Edit::new(field, setting, &tab.session, cx));
        if &edit.field != field
            || !edit.matches(&tab.session)
            || !setting.step(field, direction, w, cx)
        {
            return;
        }
        let focused = field.focus_handle(cx).is_focused(w);
        self.finish_paragraph_number(field, !focused, w, cx);
        // Repeated arrow keys stay in this field, each with a fresh undo boundary.
        if focused
            && let Some(tab) = self.word_mut()
            && let Some(inputs) = &mut tab.fields.paragraph_inputs
        {
            inputs.edit = Some(Edit::new(field, setting, &tab.session, cx));
        }
    }

    fn finish_paragraph_number(
        &mut self,
        field: &Entity<InputState>,
        enter: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let Some(inputs) = &mut tab.fields.paragraph_inputs else {
            return;
        };
        let Some(edit) = inputs.edit.as_ref().filter(|edit| &edit.field == field) else {
            return;
        };
        let setting = edit.setting;
        let text = field.read(cx).value();
        let value = setting.measure.parse(&text);
        if enter && value.is_none() {
            field.update(cx, |input, cx| input.select_all(w, cx));
            return;
        }
        let valid_target =
            tab.inspector && tab.panel == DocsPanel::Format && edit.matches(&tab.session);
        let params = value.and_then(|value| edit.params(value));
        inputs.edit = None;
        if valid_target
            && let Some(params) = params
            && self.word_command_enabled(setting.command)
        {
            self.apply_word(setting.command, params, enter, w, cx);
        } else if enter {
            w.focus(self.focus(), cx);
        }
        cx.notify();
    }
}
impl<T: crate::Host> WordInspectorNumbersExt for T {}

impl Setting {
    fn step(
        self,
        field: &Entity<InputState>,
        direction: f64,
        w: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(value) = self.measure.parse(&field.read(cx).value()) else {
            return false;
        };
        let (min, max, increment) = self.measure.bounds();
        let next = (value + direction * increment).clamp(min, max);
        let text = ((next * 10000.).round() / 10000.).to_string();
        field.update(cx, |input, cx| {
            input.set_value(text, w, cx);
            input.select_all(w, cx);
        });
        true
    }

    fn scrub_label<Editor: crate::Host>(
        self,
        field: &Entity<InputState>,
        text: &'static str,
        editor: &Editor,
        cx: &Context<Editor>,
    ) -> Stateful<Div> {
        let c = editor.colors();
        let enabled = editor.word_command_enabled(self.command);
        let scrub = field.clone();
        row()
            .min_w_0()
            .text_color(c.muted)
            .id(("paragraph-label", field.entity_id()))
            .debug_selector(move || format!("{}-label", self.id))
            .when(enabled, |label| {
                label
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(move |s| s.text_color(c.accent))
                    .tooltip(|_, cx| {
                        ::ui::tooltip(
                            "Drag left or right to adjust. Hold Shift for 10× steps.",
                            cx,
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                            let Some(tab) = editor.word_mut() else { return };
                            let Some(inputs) = &mut tab.fields.paragraph_inputs else {
                                return;
                            };
                            inputs.edit = Some(Edit {
                                mode: EditMode::Scrubbing {
                                    last_x: event.position.x,
                                },
                                ..Edit::new(&scrub, self, &tab.session, cx)
                            });
                            w.focus(editor.focus(), cx);
                            w.prevent_default();
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
            })
            .text_size(px(11.5))
            .line_height(px(15.))
            .child(div().min_w_0().truncate().child(text))
    }

    fn input_box<Editor: crate::Host>(
        self,
        field: &Entity<InputState>,
        editor: &Editor,
        cx: &Context<Editor>,
    ) -> Div {
        let enabled = editor.word_command_enabled(self.command);
        let invalid = self.measure.parse(&field.read(cx).value()).is_none();
        let unit = self.measure.unit();
        let label = match self.measure {
            Measure::AtLeast => "Line spacing, at least",
            Measure::Exactly => "Line spacing, exactly",
            Measure::Multiple => "Line spacing, multiple",
            Measure::Points => self.label,
        };
        let step_field = field.clone();
        let input = ::ui::NumberControl::new(field, label, unit)
            .invalid(invalid)
            .enabled(enabled)
            .height(px(32.))
            .selectors(
                format!("{}-increase", self.id),
                format!("{}-decrease", self.id),
            )
            .configure(|input| {
                input.on_paste(|item, _, _| {
                    item.text()
                        .is_some_and(|text| text.contains(['\n', '\r', '\t']))
                })
            })
            .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
                editor.step_paragraph_number(&step_field, self, *direction, w, cx);
            }))
            .build();
        let target = field.clone();
        let keyboard = field.clone();
        col()
            .flex_1()
            .min_w_0()
            .debug_selector(move || self.id.into())
            .child(input.m(px(-::ui::FIELD_GUTTER)))
            .when(!enabled, |s| s.opacity(0.5))
            .on_mouse_down_out(cx.listener(move |editor, _, w, cx| {
                if target.focus_handle(cx).is_focused(w) {
                    // Apply before the canvas click moves the document selection.
                    editor.finish_paragraph_number(&target, false, w, cx);
                    w.focus(editor.focus(), cx);
                }
            }))
            .capture_key_down(cx.listener(move |editor, event: &KeyDownEvent, w, cx| {
                if !keyboard.focus_handle(cx).is_focused(w) {
                    return;
                }
                if event.keystroke.key != "escape" {
                    return;
                }
                if let Some(inputs) = editor
                    .word_mut()
                    .and_then(|tab| tab.fields.paragraph_inputs.as_mut())
                {
                    inputs.cancel_edit();
                }
                w.focus(editor.focus(), cx);
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
    }

    fn compact_column<Editor: crate::Host>(
        self,
        field: &Entity<InputState>,
        short_label: &'static str,
        editor: &Editor,
        cx: &Context<Editor>,
    ) -> Div {
        col()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .child(self.scrub_label(field, short_label, editor, cx))
            .child(self.input_box(field, editor, cx))
    }
}
