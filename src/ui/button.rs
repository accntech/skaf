use super::*;
use gpui_base::{Easing, Transition, transition};
use gpui_component::ActiveTheme as _;

#[derive(Clone, Copy)]
enum Variant {
    Ghost,
    Outline,
    Primary,
    Danger,
    Selected,
}

impl Variant {
    /// Background, foreground and pressed background, respectively.
    fn colors(self, c: Colors, over: bool, idle: Hsla) -> (Rgba, Hsla, Rgba) {
        let text = if over { c.button_fg.into() } else { idle };
        match self {
            Self::Primary => {
                let hover = c.button_primary.alpha(0.8);
                (
                    if over { hover } else { c.button_primary },
                    c.button_primary_fg.into(),
                    hover,
                )
            }
            Self::Outline if c.dark => {
                // shadcn's dark input is 15% white, at 30% or 50% opacity.
                let input = rgb(0xffffff).alpha(0.15);
                (
                    input.opacity(if over { 0.5 } else { 0.3 }),
                    text,
                    input.opacity(0.7),
                )
            }
            Self::Outline => (if over { c.hover } else { c.bg }, text, c.tint),
            Self::Ghost => {
                let accent = c.hover.opacity(if c.dark { 0.5 } else { 1. });
                (if over { accent } else { accent.alpha(0.) }, text, c.tint)
            }
            Self::Danger => {
                let rest = if c.dark { 0.2 } else { 0.1 };
                let hover = c.danger.alpha(rest + 0.1);
                (
                    if over { hover } else { c.danger.alpha(rest) },
                    c.danger.into(),
                    hover,
                )
            }
            Self::Selected => (c.tint, c.accent.into(), c.line),
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    base: gpui_base::Button,
    variant: Variant,
    pressed_fill: bool,
    focus: Option<FocusHandle>,
    children: Vec<AnyElement>,
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

// Dropdown triggers use the same painted face, hover state and focus contour
// as action buttons. The menu owns the activation and expanded state.
impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl gpui_component::Selectable for Button {
    fn selected(self, selected: bool) -> Self {
        self.selected(selected)
    }

    fn is_selected(&self) -> bool {
        matches!(self.variant, Variant::Selected)
    }

    fn open(self, open: bool) -> Self {
        self.expanded(open)
    }
}

impl gpui_component::menu::DropdownMenu for Button {}

impl ParentElement for Button {
    fn extend(&mut self, children: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(children);
    }
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cmd: Command,
    cx: &Context<Editor>,
) -> Button {
    action_button(
        id,
        label,
        cx.listener(move |this, _, w, cx| {
            cx.stop_propagation();
            this.dispatch(cmd.clone(), w, cx)
        }),
    )
}

pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let mut button = Button::new(id, label);
    button.base = button.base.on_click(listener);
    button
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let id = id.into();
        let base = gpui_base::Button::new(id.clone())
            .debug_selector(|| id.to_string())
            .accessibility_label(label)
            .flex_none()
            .border_1();
        Button {
            id,
            base,
            variant: Variant::Ghost,
            pressed_fill: true,
            focus: None,
            children: vec![],
        }
    }
}

pub fn btn(
    id: &'static str,
    symbol: &'static str,
    tip: &'static str,
    cmd: Command,
    cx: &Context<Editor>,
) -> Button {
    button(id, tip, cmd, cx)
        .size(px(32.))
        .child(icon(symbol, TOOL_ICON_SIZE))
        .tip(tip)
}

pub fn tooltip(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
    cx.new(|_| Tip(text.into())).into()
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div().child(
            gpui_base::Tooltip::new("tooltip-popup")
                .font_family(theme.font_family.clone())
                .m_3()
                .max_w(px(480.))
                .squircle_frame(surface::CONTROL, theme.popover, theme.border)
                .shadow_md()
                .py_0p5()
                .px_2()
                .text_sm()
                .text_color(theme.popover_foreground)
                .child(div().min_w_0().overflow_hidden().child(self.0.clone())),
        )
    }
}

pub fn labeled(
    id: &'static str,
    symbol: &str,
    label: &'static str,
    cmd: Command,
    cx: &Context<Editor>,
) -> Button {
    button(id, label, cmd, cx)
        .h(px(32.))
        .px(px(10.))
        .gap(px(7.))
        .font_weight(FontWeight::MEDIUM)
        .when(!symbol.is_empty(), |this| this.child(icon(symbol, 16.)))
        .child(label)
}

impl Button {
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        let tip = tip.into();
        self.base = self.base.tooltip(move |_, cx| tooltip(tip.clone(), cx));
        self
    }

    pub fn primary(mut self) -> Self {
        self.variant = Variant::Primary;
        self
    }

    pub fn outline(mut self) -> Self {
        self.variant = Variant::Outline;
        self
    }

    pub fn danger(mut self) -> Self {
        self.variant = Variant::Danger;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.base = self.base.aria_selected(selected);
        if selected {
            self.variant = Variant::Selected;
        }
        self
    }

    /// Arrow keys move between options. Tab leaves the list as a single control.
    pub fn list_option(mut self, selected: bool) -> Self {
        self.base = self.base.role(Role::ListBoxOption).tab_stop(false);
        self.selected(selected)
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.base = self.base.aria_expanded(expanded);
        self
    }

    pub fn without_pressed_fill(mut self) -> Self {
        self.pressed_fill = false;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.base = self.base.disabled(!enabled);
        self
    }

    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }
}

impl RenderOnce for Button {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = palette(cx);
        let disabled = self.base.is_disabled();
        let focus = self
            .focus
            .unwrap_or_else(|| surface::focus_handle(self.id.clone(), window, cx));
        let idle_text = self.base.text_style().color.unwrap_or(c.button_fg.into());
        let (hover, background, foreground, pressed) =
            window.with_element_namespace(self.id, |w| {
                let hover = w.use_state(cx, |_, _| false);
                let over = !disabled && *hover.read(cx);
                let (fill, text, pressed) = self.variant.colors(c, over, idle_text);
                // Separate theme channels so switching themes never fades through gray-on-gray.
                let timing =
                    Transition::new(Duration::from_millis(150)).easing(Easing::CubicBezier {
                        x1: 0.4,
                        y1: 0.,
                        x2: 0.2,
                        y2: 1.,
                    });
                let background = transition(
                    if c.dark { "dark-bg" } else { "light-bg" },
                    Hsla::from(fill),
                    timing.clone(),
                    w,
                    cx,
                );
                let foreground = transition(
                    if c.dark { "dark-fg" } else { "light-fg" },
                    text,
                    timing,
                    w,
                    cx,
                );
                (hover, background, foreground, pressed)
            });
        let border = if focus.is_focused(window) && window.last_input_was_keyboard() {
            c.ring.into()
        } else if matches!(self.variant, Variant::Outline) {
            if c.dark {
                white().alpha(0.15)
            } else {
                c.line.into()
            }
        } else {
            transparent_black()
        };
        let face = surface::face(background, border)
            .when(!disabled, |s| s.cursor_pointer())
            .when(!disabled && self.pressed_fill, |s| {
                s.active(|s| s.text_color(pressed))
            })
            // Track the visual layer so movement during a click keeps hover active.
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |over, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *over;
                    cx.notify();
                });
            });
        self.base
            .track_focus(&focus)
            .text_color(foreground)
            .child(face)
            .children(self.children)
            .when(disabled, |b| b.cursor_default().opacity(0.5))
            .when(!disabled, |b| b.cursor_pointer())
    }
}

#[cfg(all(test, debug_assertions))]
mod tests;
