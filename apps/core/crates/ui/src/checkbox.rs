//! A labeled checkbox with a full-row hit target and focus on the indicator.
use super::*;
use gpui_component::ActiveTheme as _;

#[derive(IntoElement)]
pub struct Checkbox {
    base: gpui_base::Checkbox,
    id: ElementId,
    label: Option<SharedString>,
    checked: bool,
    mixed: bool,
    enabled: bool,
    focus: Option<FocusHandle>,
    scroll: Option<ScrollHandle>,
    compact_hover: Option<Rgba>,
}

impl Checkbox {
    pub fn new(
        id: &'static str,
        label: &'static str,
        checked: bool,
        change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self::named(id, label, checked, change)
    }

    pub fn named(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        checked: bool,
        change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        let id = id.into();
        let label = label.into();
        let debug_id = id.clone();
        let base = gpui_base::Checkbox::new(id.clone())
            .debug_selector(move || debug_id.to_string())
            .accessibility_label(label.clone())
            .checked(checked)
            .on_change(move |next, _, w, cx| {
                change(&(next == gpui_base::CheckboxState::Checked), w, cx)
            });
        Self {
            base,
            id,
            label: Some(label),
            checked,
            mixed: false,
            enabled: true,
            focus: None,
            scroll: None,
            compact_hover: None,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn indicator_only(mut self) -> Self {
        self.label = None;
        self
    }

    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub fn reveal_on_focus(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    /// A full-width checkbox row for inspectors and palettes.
    pub fn compact(mut self, colors: Colors) -> Self {
        self.compact_hover = Some(colors.hover);
        self.base = self
            .base
            .w_full()
            .h(px(27.))
            .px(px(3.))
            .text_size(px(12.))
            .relative()
            .border_1();
        self
    }

    pub fn mixed(mut self, mixed: bool) -> Self {
        self.mixed = mixed;
        self.base = if mixed {
            self.base.indeterminate(true)
        } else {
            self.base.checked(self.checked)
        };
        self
    }
}

impl Styled for Checkbox {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Checkbox {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Checkbox {}

impl RenderOnce for Checkbox {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self
            .focus
            .unwrap_or_else(|| surface::focus_handle(self.id.clone(), w, cx));
        let focused = self.enabled && focus.is_focused(w) && w.last_input_was_keyboard();
        let theme = cx.theme();
        let selected = self.checked || self.mixed;
        let border = if selected { theme.primary } else { theme.input };
        let controls = palette(cx).controls;
        let (size, radius, mark_size) = if self.compact_hover.is_some() {
            (px(13.), px(3.), 10.)
        } else {
            (px(16.), px(4.), 14.)
        };
        let indicator = row()
            .relative()
            .flex_none()
            .size(size)
            .justify_center()
            .rounded(radius)
            .border_1()
            .when_else(
                selected,
                |s| s.child(surface::fill(radius, theme.primary).inset(px(-1.))),
                |s| {
                    s.child(
                        surface::control_background(
                            radius,
                            controls,
                            self.enabled.then_some("checkbox"),
                        )
                        .inset(px(-1.)),
                    )
                },
            )
            .child(surface::outline(
                radius,
                px(1.),
                if focused { theme.ring } else { border },
            ))
            .when(focused, |s| {
                // The absolute outline starts inside the 1 px layout border.
                let band = px(3.);
                s.child(
                    surface::outline(radius + band, band, theme.ring.opacity(0.5))
                        .inset(-(band + px(1.))),
                )
            })
            .when(selected, |s| {
                let mark = if self.mixed { "minus" } else { "check" };
                s.child(icon(mark, mark_size).text_color(theme.primary_foreground))
            });
        self.base
            .group("checkbox")
            .track_focus(&focus)
            .disabled(!self.enabled)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .text_color(theme.foreground)
            .when(self.enabled, |s| s.cursor_pointer())
            .when(!self.enabled, |s| s.opacity(0.5).cursor_not_allowed())
            .when_some(self.scroll, |base, scroll| {
                reveal_focused(base, self.id, &scroll, focus)
            })
            .when_some(
                self.compact_hover.filter(|_| self.enabled),
                |base, hover| {
                    base.child(
                        surface::control_face(transparent_black(), transparent_black(), false)
                            .group_hover("checkbox", move |s| s.text_color(hover)),
                    )
                },
            )
            .child(indicator)
            .children(self.label)
    }
}
