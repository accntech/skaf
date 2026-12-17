//! A single frame around an editable number and its two step buttons.
use super::*;
use gpui_component::{ActiveTheme as _, Sizable as _, Size};

#[derive(Clone, Copy)]
pub(crate) enum NumberStyle {
    Measurement(&'static str),
    Count(Pixels),
}

#[derive(IntoElement)]
pub(crate) struct NumberControl<B: IntoElement + 'static = Control> {
    pub label: &'static str,
    pub style: NumberStyle,
    pub field: Entity<InputState>,
    pub invalid: bool,
    pub colors: Colors,
    pub decrease: B,
    pub increase: B,
}

impl<B: IntoElement + 'static> RenderOnce for NumberControl<B> {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = self.colors;
        let focused = self.field.read(cx).has_selection_focus(w, cx);
        let edge = if self.invalid {
            c.danger
        } else if focused {
            c.ring
        } else {
            c.line
        };
        let width = if focused { px(2.) } else { px(1.) };
        let radius = surface::CONTROL + (width - px(1.));
        let label = self.label;
        let group = row()
            .id(("number", self.field.entity_id()))
            .role(Role::Group)
            .aria_label(label)
            .debug_selector(|| format!("number-{label}"))
            .relative()
            .min_w_0();
        let center = div()
            .min_w_0()
            .debug_selector(|| format!("number-input-{label}"));
        let input = Input::new(&self.field)
            .appearance(false)
            .text_center()
            .aria_label(label);
        let outline = surface::outline(radius, width, edge);
        let (group, center, outline) = match self.style {
            NumberStyle::Measurement(unit) => (
                group.border_1().h(px(31.)),
                center.w(px(65.)).child(
                    input_height(input.with_size(Size::Small), px(29.))
                        .suffix(div().text_size(px(11.)).text_color(c.muted).child(unit)),
                ),
                outline,
            ),
            // Keep the full height available to both touch targets. The frame
            // sits over the controls and grows outwards when the input has focus.
            NumberStyle::Count(height) => (
                group
                    .flex_1()
                    .h(height)
                    .squircle(surface::CONTROL, cx.theme().input_background()),
                center
                    .flex_1()
                    .child(input_height(numeric_input(input), height)),
                outline.inset(px(1.) - width),
            ),
        };
        group
            .child(self.decrease)
            .child(center)
            .child(self.increase)
            .child(outline)
    }
}
