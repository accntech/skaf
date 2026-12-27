//! Editable scalar with an optional unit and two stacked step buttons.
use super::*;
use gpui_component::{
    ActiveTheme as _, Sizable as _,
    input::{MoveDown, MoveUp},
};
use std::rc::Rc;

type FirstPress = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
type Step = Rc<dyn Fn(&f64, &mut Window, &mut App)>;

#[derive(Clone, Copy)]
struct Range {
    min: f64,
    max: f64,
    step: f64,
    fallback: f64,
}

impl Range {
    fn value(self, text: &str) -> Option<f64> {
        text.trim()
            .parse()
            .ok()
            .filter(|v| (self.min..=self.max).contains(v))
    }

    fn next(self, text: &str, direction: f64) -> String {
        let start = self
            .value(text)
            .unwrap_or(self.fallback.clamp(self.min, self.max));
        let value = start + direction * self.step;
        // Avoid showing binary rounding artifacts after repeated decimal steps.
        let rounded = (value * 1e9).round() / 1e9;
        rounded.clamp(self.min, self.max).to_string()
    }
}

/// Call `build` for the standard field gutter. Units stay outside editable text.
/// By default buttons and arrow keys edit the same draft as typing. Editors
/// with immediate commands can provide a single handler for both via `on_step`.
#[derive(IntoElement)]
pub struct NumberControl {
    field: Entity<InputState>,
    input: Input,
    label: SharedString,
    unit: SharedString,
    invalid: bool,
    enabled: bool,
    height: Pixels,
    range: Range,
    show_step_buttons: bool,
    buttons: [bool; 2],
    labels: Option<[String; 2]>,
    selectors: Option<[String; 2]>,
    handler: Option<Step>,
    first_press: Option<FirstPress>,
    trailing: Option<AnyElement>,
}

impl NumberControl {
    pub fn new(
        field: &Entity<InputState>,
        label: impl Into<SharedString>,
        unit: impl Into<SharedString>,
    ) -> Self {
        let label = label.into();
        let unit = unit.into();
        let aria = if unit.is_empty() {
            label.clone()
        } else {
            format!("{label} ({unit})").into()
        };
        Self {
            field: field.clone(),
            input: Input::new(field)
                .small()
                .aria_label(aria)
                .pl(choice::TRIGGER_PADDING)
                .pr(px(6.))
                .py_0()
                .text_size(px(13.)),
            label,
            unit,
            invalid: false,
            enabled: true,
            height: px(32.),
            range: Range {
                min: f64::MIN,
                max: f64::MAX,
                step: 1.,
                fallback: 0.,
            },
            show_step_buttons: true,
            buttons: [true; 2],
            labels: None,
            selectors: None,
            handler: None,
            first_press: None,
            trailing: None,
        }
    }

    pub fn configure(mut self, configure: impl FnOnce(Input) -> Input) -> Self {
        self.input = configure(self.input);
        self
    }

    pub fn digits_only(self) -> Self {
        self.configure(numeric_input)
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    pub fn range(mut self, min: f64, max: f64, step: f64) -> Self {
        debug_assert!(min <= max && step.is_finite() && step > 0.);
        self.range = Range {
            min,
            max,
            step,
            ..self.range
        };
        self
    }

    pub fn fallback(mut self, value: f64) -> Self {
        self.range.fallback = value;
        self
    }

    pub fn selectors(mut self, increase: impl Into<String>, decrease: impl Into<String>) -> Self {
        self.selectors = Some([increase.into(), decrease.into()]);
        self
    }

    pub fn button_labels(
        mut self,
        increase: impl Into<String>,
        decrease: impl Into<String>,
    ) -> Self {
        self.labels = Some([increase.into(), decrease.into()]);
        self
    }

    pub fn step_enabled(mut self, increase: bool, decrease: bool) -> Self {
        self.buttons = [increase, decrease];
        self
    }

    /// Hide the step buttons while keeping keyboard stepping available.
    pub fn hide_step_buttons(mut self) -> Self {
        self.show_step_buttons = false;
        self
    }

    /// Receives +1 for up, -1 for down. The caller owns bounds and commit timing.
    pub fn on_step(mut self, handler: impl Fn(&f64, &mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Rc::new(handler));
        self
    }

    /// Intercept the first press in the text area without stealing button clicks.
    pub fn on_first_press(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.first_press = Some(Box::new(handler));
        self
    }

    /// Attach an inline trailing control (such as a preset menu trigger) inside the same frame.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn build(self) -> Div {
        div().flex_none().min_w_0().p(px(FIELD_GUTTER)).child(self)
    }
}

impl RenderOnce for NumberControl {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = palette(cx);
        let field = self.field;
        let focused = field.read(cx).has_selection_focus(w, cx);
        let edge = if self.invalid {
            c.danger
        } else if focused {
            c.ring
        } else {
            c.line
        };
        let width = if focused && !self.invalid {
            px(2.)
        } else {
            px(1.)
        };
        let radius = surface::CONTROL + width - px(1.);
        let ring = if self.invalid {
            cx.theme().danger.opacity(if c.dark { 0.4 } else { 0.2 })
        } else {
            cx.theme().ring.opacity(0.5)
        };
        let label = self.label;
        let range = self.range;
        let id = field.entity_id();
        let mut enabled = self.buttons.map(|b| b && self.enabled);
        if self.handler.is_none()
            && let Some(value) = range.value(&field.read(cx).value())
        {
            enabled[0] &= value < range.max;
            enabled[1] &= value > range.min;
        }
        let step = self.handler.unwrap_or_else(|| {
            let field = field.clone();
            Rc::new(move |direction, w, cx| {
                field.update(cx, |input, cx| {
                    let value = range.next(&input.value(), *direction);
                    input.focus(w, cx);
                    input.replace_all(value, w, cx);
                });
            })
        });
        let text_field = field.clone();
        let step = Rc::new(move |index: usize, w: &mut Window, cx: &mut App| {
            if enabled[index] && !field.read(cx).is_composing() {
                step(&[1., -1.][index], w, cx);
            }
            cx.stop_propagation();
        });
        let labels = self.labels.unwrap_or_else(|| {
            ["Increase", "Decrease"].map(|verb| format!("{verb} {}", label.to_lowercase()))
        });
        let selectors = self.selectors.unwrap_or_else(|| labels.clone());
        let buttons = ["chevron-up", "chevron-down"]
            .into_iter()
            .enumerate()
            .map(|(i, icon_name)| {
                let action = step.clone();
                let selector = selectors[i].clone();
                row()
                    .id((icon_name, id))
                    .debug_selector(move || selector)
                    .role(Role::Button)
                    .aria_label(labels[i].clone())
                    .aria_disabled(!enabled[i])
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .justify_center()
                    // Keep the field's continuous fill in every pointer state.
                    .text_color(c.fg.alpha(0.75))
                    .when(i == 1, |s| s.border_t_1().border_color(c.line))
                    .child(icon(icon_name, 13.))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .when(!enabled[i], |s| s.opacity(0.45))
                    .when(enabled[i], |s| {
                        s.cursor_pointer()
                            .hover(move |s| s.text_color(c.fg))
                            .active(move |s| s.text_color(c.muted))
                            .on_click(move |_, w, cx| action(i, w, cx))
                    })
            })
            .collect::<Vec<_>>();
        let up = step.clone();
        let input = input_height(
            self.input.disabled(!self.enabled).appearance(false),
            self.height - px(2.),
        );
        row()
            .id(("number", id))
            .role(Role::Group)
            .aria_label(label.clone())
            .debug_selector(|| format!("number-{label}"))
            .relative()
            .min_w_0()
            .w_full()
            .h(self.height)
            .rounded(surface::CONTROL)
            .border_1()
            .child(surface::fill(surface::CONTROL, cx.theme().input_background()).inset(px(-1.)))
            .capture_action(move |_: &MoveUp, w, cx| up(0, w, cx))
            .capture_action(move |_: &MoveDown, w, cx| step(1, w, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| format!("number-input-{label}"))
                    .when_some(self.first_press, |s, press| {
                        s.capture_any_mouse_down(move |event, w, cx| {
                            if self.enabled
                                && event.button == MouseButton::Left
                                && !text_field.focus_handle(cx).is_focused(w)
                            {
                                press(event, w, cx);
                                w.prevent_default();
                                cx.stop_propagation();
                            }
                        })
                    })
                    .child(input),
            )
            .when(!self.unit.is_empty(), |s| {
                s.child(
                    div()
                        .flex_none()
                        .mr(px(6.))
                        .text_size(px(11.))
                        .text_color(c.muted)
                        .child(self.unit),
                )
            })
            .when(self.show_step_buttons, |s| {
                s.child(
                    col()
                        .flex_none()
                        .w(px(22.))
                        .h_full()
                        .border_l_1()
                        .border_color(c.line)
                        .children(buttons),
                )
            })
            .when_some(self.trailing, |s, trailing| {
                s.child(
                    row()
                        .flex_none()
                        .h_full()
                        .items_center()
                        .border_l_1()
                        .border_color(c.line)
                        .child(trailing),
                )
            })
            .child(surface::outline(radius, width, edge))
            .when(focused && cx.theme().focus_ring, |s| {
                s.child(surface::outline(radius + px(3.), px(3.), ring).inset(-width - px(3.)))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::Range;
    #[test]
    fn decimal_steps_clamp_and_recover_invalid_drafts() {
        let range = Range {
            min: 0.,
            max: 100.,
            step: 0.1,
            fallback: 50.,
        };
        assert_eq!(range.next("1.1", 1.), "1.2");
        assert_eq!(range.next("1.1", -1.), "1");
        assert_eq!(range.next("99.98", 1.), "100");
        assert_eq!(range.next("0", -1.), "0");
        for text in ["", "NaN", "101"] {
            assert_eq!(range.next(text, 1.), "50.1");
        }
    }
}
