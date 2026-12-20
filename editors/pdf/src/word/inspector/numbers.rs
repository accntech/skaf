//! Type a paragraph value or scrub its label. Each gesture commits at most once.
use super::*;
use gpui_component::{
    Sizable as _, Size,
    input::{MoveDown, MoveUp},
};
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
            Self::Multiple => "",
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
        LineSpacing::AtLeast(n) => (Measure::AtLeast, "atLeast", "Line (at least)", n),
        LineSpacing::Exactly(n) => (Measure::Exactly, "exactly", "Line (exact)", n),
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

struct Edit {
    field: Entity<InputState>,
    original: SharedString,
    selection: skaf_docs::Selection,
    revision: u64,
    setting: Setting,
    scrub_x: Option<Pixels>,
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
            scrub_x: None,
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
    pub(in crate::word) fn new(w: &mut Window, cx: &mut Context<Editor>) -> Self {
        let (line, _) = line_setting(LineSpacing::Multiple(1.));
        let settings = [BEFORE, AFTER, line];
        let fields = std::array::from_fn(|index| {
            let field = cx.new(|cx| {
                InputState::new(w, cx).validate(|text, _| {
                    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
                    ui::digits_only(whole) && ui::digits_only(fraction)
                })
            });
            cx.subscribe_in(
                &field,
                w,
                move |editor, field, event: &InputEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let Some(inputs) = &mut tab.paragraph_inputs else {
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
            settings: Cell::new(settings),
            edit: None,
        }
    }

    pub(super) fn rows(
        &self,
        editor: &Editor,
        para: &ResolvedPara,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Div {
        let (line, spacing) = line_setting(para.line_spacing);
        let settings = [BEFORE, AFTER, line];
        self.settings.set(settings);
        let values = [para.space_before, para.space_after, spacing];
        let [before, after, line] =
            std::array::from_fn(|index| (&self.fields[index], settings[index], values[index]));
        let mut control = |(field, setting, value): (&Entity<InputState>, Setting, f32)| {
            if let Some(edit) = self.edit.as_ref().filter(|edit| &edit.field == field) {
                return edit.setting.control(field, editor, cx);
            }
            let current = value.to_string();
            if field.read(cx).value().as_str() != current {
                field.update(cx, |input, cx| input.set_value(current, w, cx));
            }
            setting.control(field, editor, cx)
        };
        col()
            .gap(px(5.))
            .pt(px(3.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Spacing"),
            )
            .child(control(before))
            .child(control(after))
            .child(control(line))
            // Track the pointer even when it travels beyond the label or panel.
            .child(Self::tracker(cx))
    }

    fn tracker(cx: &Context<Editor>) -> impl IntoElement + use<> {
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
        self.edit.take_if(|edit| edit.scrub_x.is_some()).is_some()
    }
}

impl WordTab {
    // Build at most one preview per frame, even when multiple pointer events arrive.
    pub(in crate::word) fn paragraph_preview(&mut self, cx: &App) -> Option<Rc<WordPreview>> {
        let inputs = self.paragraph_inputs.as_mut()?;
        let edit = inputs.edit.as_mut()?;
        edit.scrub_x?;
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

impl Editor {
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
            .and_then(|tab| tab.paragraph_inputs.as_mut())
            .and_then(|inputs| inputs.edit.as_mut())
        else {
            return;
        };
        let Some(last_x) = &mut edit.scrub_x else {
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
        let Some(inputs) = &mut tab.paragraph_inputs else {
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
            && let Some(inputs) = &mut tab.paragraph_inputs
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
        let Some(inputs) = &mut tab.paragraph_inputs else {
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
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }
}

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
        let (min, max, _) = self.measure.bounds();
        let next = (value + direction).clamp(min, max);
        let text = ((next * 10000.).round() / 10000.).to_string();
        field.update(cx, |input, cx| {
            input.set_value(text, w, cx);
            input.select_all(w, cx);
        });
        true
    }

    fn steppers(
        self,
        field: &Entity<InputState>,
        enabled: bool,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let button = |action: &'static str, icon: &'static str, direction: f64| {
            let field = field.clone();
            row()
                .id((action, field.entity_id()))
                .debug_selector(move || format!("{}-{action}", self.id))
                .role(Role::Button)
                .aria_disabled(!enabled)
                .aria_label(format!("{action} {}", self.label))
                .justify_center()
                .w(px(24.))
                .h(px(15.))
                .rounded(px(4.))
                .child(ui::icon(icon, 13.))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.hover).text_color(c.accent))
                        .on_mouse_down(MouseButton::Left, |_, w, cx| {
                            w.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |editor, _, w, cx| {
                            editor.step_paragraph_number(&field, self, direction, w, cx);
                            cx.stop_propagation();
                        }))
                })
        };
        col()
            .flex_none()
            .child(button("increase", "chevron-up", 1.))
            .child(button("decrease", "chevron-down", -1.))
    }

    fn control(self, field: &Entity<InputState>, editor: &Editor, cx: &Context<Editor>) -> Div {
        let c = editor.colors();
        let enabled = editor.word_command_enabled(self.command);
        let invalid = self.measure.parse(&field.read(cx).value()).is_none();
        let unit = self.measure.unit();
        let detail = match self.key {
            "before" => Some(("Before", "sort-ascending")),
            "after" => Some(("After", "sort-descending")),
            _ => None,
        };
        let label = match self.measure {
            Measure::AtLeast => "Line spacing, at least, in points".into(),
            Measure::Exactly => "Line spacing, exactly, in points".into(),
            Measure::Multiple => "Line spacing, multiple".into(),
            _ => format!("{} ({unit})", self.label),
        };
        let input = ui::field(field, invalid, |input| {
            input_height(
                input
                    .disabled(!enabled)
                    .aria_label(label)
                    // A suffix takes its trailing padding from the input size.
                    .when(detail.is_some(), |input| input.xsmall())
                    .px(px(8.))
                    .gap(px(2.))
                    .text_size(px(13.))
                    .on_paste(|item, _, _| {
                        item.text()
                            .is_some_and(|text| text.contains(['\n', '\r', '\t']))
                    })
                    .when(!unit.is_empty(), |input| {
                        input.suffix(
                            row()
                                .gap(px(2.))
                                .child(div().text_size(px(11.)).text_color(c.muted).child(unit))
                                .when(detail.is_some(), |suffix| {
                                    suffix
                                        .mr(px(1.) - Size::XSmall.input_px())
                                        .child(self.steppers(field, enabled, c, cx))
                                }),
                        )
                    }),
                px(32.),
            )
        });
        let scrub = field.clone();
        let target = field.clone();
        let keyboard = field.clone();
        row()
            .w_full()
            .gap(px(6.))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .when_some(detail, |label, (_, icon)| {
                        label.gap(px(6.)).child(ui::icon(icon, 18.))
                    })
                    .id(("paragraph-label", field.entity_id()))
                    .debug_selector(move || format!("{}-label", self.id))
                    .when(enabled, |label| {
                        label
                            .cursor(CursorStyle::ResizeLeftRight)
                            .hover(move |s| s.text_color(c.accent))
                            .tooltip(|_, cx| {
                                ui::tooltip(
                                    "Drag left or right to adjust. Hold Shift for 10× steps.",
                                    cx,
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                                    let Some(tab) = editor.word_mut() else { return };
                                    let Some(inputs) = &mut tab.paragraph_inputs else {
                                        return;
                                    };
                                    inputs.edit = Some(Edit {
                                        scrub_x: Some(event.position.x),
                                        ..Edit::new(&scrub, self, &tab.session, cx)
                                    });
                                    w.focus(&editor.focus, cx);
                                    w.prevent_default();
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                    })
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child(
                        div()
                            .min_w_0()
                            .child(detail.map_or(self.label, |(short, _)| short)),
                    ),
            )
            .child(
                col()
                    .min_w_0()
                    .flex_none()
                    .w(px(110.))
                    .debug_selector(move || self.id.into())
                    .child(input.m(px(-ui::FIELD_GUTTER)))
                    .when(!enabled, |s| s.opacity(0.5))
                    .on_mouse_down_out(cx.listener(move |editor, _, w, cx| {
                        if target.focus_handle(cx).is_focused(w) {
                            // Apply before the canvas click moves the document selection.
                            editor.finish_paragraph_number(&target, false, w, cx);
                            w.focus(&editor.focus, cx);
                        }
                    }))
                    .when(detail.is_some() && enabled, |wrapper| {
                        let up = field.clone();
                        let down = field.clone();
                        wrapper
                            .capture_action(cx.listener(move |editor, _: &MoveUp, w, cx| {
                                editor.step_paragraph_number(&up, self, 1., w, cx);
                                cx.stop_propagation();
                            }))
                            .capture_action(cx.listener(move |editor, _: &MoveDown, w, cx| {
                                editor.step_paragraph_number(&down, self, -1., w, cx);
                                cx.stop_propagation();
                            }))
                    })
                    .capture_key_down(cx.listener(move |editor, event: &KeyDownEvent, w, cx| {
                        if !keyboard.focus_handle(cx).is_focused(w) {
                            return;
                        }
                        if event.keystroke.key != "escape" {
                            return;
                        }
                        if let Some(inputs) = editor
                            .word_mut()
                            .and_then(|tab| tab.paragraph_inputs.as_mut())
                        {
                            inputs.cancel_edit();
                        }
                        w.focus(&editor.focus, cx);
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    }
}
