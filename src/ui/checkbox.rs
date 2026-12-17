//! A labeled checkbox with a full-row hit target and focus on the indicator.
use super::*;
use gpui_component::ActiveTheme as _;

#[derive(IntoElement)]
pub(crate) struct Checkbox {
    base: gpui_base::Checkbox,
    id: &'static str,
    label: &'static str,
    checked: bool,
    enabled: bool,
}

impl Checkbox {
    pub(crate) fn new(
        id: &'static str,
        label: &'static str,
        checked: bool,
        change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        let base = gpui_base::Checkbox::new(id)
            .debug_selector(move || id.into())
            .accessibility_label(label)
            .checked(checked)
            .on_change(move |next, _, w, cx| {
                change(&(next == gpui_base::CheckboxState::Checked), w, cx)
            });
        Self {
            base,
            id,
            label,
            checked,
            enabled: true,
        }
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Styled for Checkbox {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Checkbox {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = surface::focus_handle(self.id.into(), w, cx);
        let focused = self.enabled && focus.is_focused(w) && w.last_input_was_keyboard();
        let theme = cx.theme();
        let (fill, border) = if self.checked {
            (theme.primary, theme.primary)
        } else {
            (theme.input_background(), theme.input)
        };
        let radius = px(4.);
        let indicator = row()
            .relative()
            .flex_none()
            .size(px(16.))
            .justify_center()
            .squircle_frame(radius, fill, if focused { theme.ring } else { border })
            .when(focused, |s| {
                // The absolute outline starts inside the 1 px layout border.
                let band = px(3.);
                s.child(
                    surface::outline(radius + band, band, theme.ring.opacity(0.5))
                        .inset(-(band + px(1.))),
                )
            })
            .when(self.checked, |s| {
                s.child(icon("check", 14.).text_color(theme.primary_foreground))
            });
        self.base
            .track_focus(&focus)
            .disabled(!self.enabled)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .text_color(theme.foreground)
            .when(self.enabled, |s| s.cursor_pointer())
            .when(!self.enabled, |s| s.opacity(0.5).cursor_not_allowed())
            .child(indicator)
            .child(self.label)
    }
}
