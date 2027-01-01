use super::*;
use gpui_base::{Easing, ElementExt as _, Interpolate, Transition, transition};
use gpui_component::ActiveTheme as _;
use std::{cell::Cell, rc::Rc, time::Duration};

#[derive(Clone, Copy, PartialEq)]
struct PaintColor(Hsla);

impl Interpolate for PaintColor {
    fn interpolate(&self, target: &Self, progress: f32) -> Self {
        if progress <= 0. {
            return *self;
        }
        if progress >= 1. {
            return *target;
        }

        // Weight the RGB channels by opacity so a translucent endpoint does
        // not introduce a hue or brightness shift when painted over the dialog.
        let from = Rgba::from(self.0);
        let to = Rgba::from(target.0);
        let incoming = to.a * progress;
        let alpha = from.a * (1. - progress) + incoming;
        if alpha == 0. {
            return Self(transparent_black());
        }
        Self(from.blend(to.alpha(incoming / alpha)).alpha(alpha).into())
    }
}

#[derive(Clone, Copy)]
enum Variant {
    Ghost,
    Plain,
    RowAction,
    TabAction,
    Outline,
    ControlSegment,
    Primary,
    CommentPrimary,
    Danger,
    DangerOnHover { outlined: bool },
    Selected,
    PanelSelected,
    Tab { selected: bool },
}

impl Variant {
    /// Background, foreground and pressed background, respectively.
    fn colors(self, c: Colors, over: bool, idle: Hsla) -> (Rgba, Hsla, Rgba) {
        let text = if over { c.button_fg.into() } else { idle };
        match self {
            Self::Plain => (c.bg.alpha(0.), idle, c.bg.alpha(0.)),
            Self::Primary => {
                let hover = c.button_primary.alpha(0.8);
                (
                    if over { hover } else { c.button_primary },
                    c.button_primary_fg.into(),
                    hover,
                )
            }
            Self::CommentPrimary => {
                let hover = c.bg.blend(c.comment_accent.alpha(0.8));
                let fill = if over { hover } else { c.comment_accent };
                (fill, theme::contrast_foreground(fill).into(), hover)
            }
            Self::Outline => (
                if over { c.controls.hover } else { c.controls.background },
                text,
                c.controls.pressed,
            ),
            Self::ControlSegment => (
                c.controls.hover.alpha(if over { 1. } else { 0. }),
                text,
                c.controls.pressed,
            ),
            Self::RowAction => (
                c.fg.opacity(if over { 0.08 } else { 0. }),
                text,
                c.fg.opacity(0.14),
            ),
            Self::TabAction => {
                let fill = rgb(0x000000).opacity(if c.dark { 0.42 } else { 0.10 });
                let pressed = rgb(0x000000).opacity(if c.dark { 0.56 } else { 0.16 });
                (if over { fill } else { fill.alpha(0.) }, text, pressed)
            }
            Self::Ghost => {
                let accent = c.hover.opacity(if c.dark { 0.5 } else { 1. });
                (if over { accent } else { accent.alpha(0.) }, text, c.tint)
            }
            Self::DangerOnHover { outlined } => {
                let bg = if over {
                    c.danger.alpha(0.1)
                } else if outlined {
                    c.controls.background
                } else {
                    c.danger.alpha(0.)
                };
                (
                    bg,
                    if over { c.danger.into() } else { idle },
                    c.danger.alpha(0.2),
                )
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
            Self::PanelSelected => {
                let fill = c.fg.alpha(if over { 0.17 } else { 0.11 });
                (fill, c.fg.into(), c.fg.alpha(0.2))
            }
            Self::Selected => (c.tint, c.accent.into(), c.line),
            Self::Tab { selected } => {
                let ink = if selected || over { c.fg } else { c.muted };
                let fill = c.fg.alpha(if over && !selected { 0.05 } else { 0. });
                (fill, ink.into(), fill)
            }
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    base: gpui_base::Button,
    variant: Variant,
    shape: Shape,
    pressed_fill: bool,
    disclosure: Option<bool>,
    focus: Option<FocusHandle>,
    scroll: Option<ScrollHandle>,
    tip: Option<(SharedString, gpui_base::Align)>,
    children: Vec<AnyElement>,
}

enum Shape {
    Rounded,
    Square,
    Segment(surface::SegmentEdge, Pixels),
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
        matches!(
            self.variant,
            Variant::Selected | Variant::PanelSelected | Variant::Tab { selected: true }
        )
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
    pub fn element_id(&self) -> &ElementId {
        &self.id
    }

    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let id = id.into();
        // Override `gpui_base::Button`'s `relative(1.)` line height so truncated
        // labels inside buttons do not clip glyph descenders or ascenders.
        let base = gpui_base::Button::new(id.clone())
            .debug_selector(|| id.to_string())
            .accessibility_label(label)
            .flex_none()
            .border_1()
            .line_height(relative(1.4));
        Button {
            id,
            base,
            variant: Variant::Ghost,
            shape: Shape::Rounded,
            pressed_fill: true,
            disclosure: None,
            focus: None,
            scroll: None,
            tip: None,
            children: vec![],
        }
    }
}

pub fn tooltip(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
    cx.new(|_| Tip(text.into(), None)).into()
}

struct Tip(SharedString, Option<(ScrollHandle, usize)>);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let popup = gpui_base::Tooltip::new("tooltip-popup")
            .font_family(theme.font_family.clone())
            .max_w(px(480.))
            .squircle_frame(surface::CONTROL, theme.popover, theme.border)
            .shadow_md()
            .py_0p5()
            .px_2()
            .text_color(theme.popover_foreground)
            .child(div().min_w_0().overflow_hidden().child(self.0.clone()));
        if let Some((scroll, index)) = &self.1
            && let Some((bounds, anchor, edge, offset)) = Button::row_tip_placement(scroll, *index)
        {
            return div().child(
                anchored()
                    .anchor(anchor)
                    .attach(bounds, edge)
                    .offset(offset)
                    .child(popup.text_size(px(12.)).line_height(px(16.))),
            );
        }
        div().child(popup.m_3().text_sm())
    }
}

struct ButtonTip {
    text: SharedString,
    align: gpui_base::Align,
    trigger: Rc<Cell<Bounds<Pixels>>>,
}

impl Render for ButtonTip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trigger = self.trigger.get();
        let colors = palette(cx);
        let fill = colors.fg;
        let arrow = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let below = bounds.center().y > trigger.center().y;
                let edge = if below { bounds.top() } else { bounds.bottom() };
                let direction = if below { -1. } else { 1. };
                let margin = px(12.).min(bounds.size.width / 2.);
                let x = trigger
                    .center()
                    .x
                    .clamp(bounds.left() + margin, bounds.right() - margin);
                let base = edge - px(1.) * direction;
                let mut path = PathBuilder::fill();
                path.move_to(point(x - px(4.), base));
                path.line_to(point(x, edge + px(4.) * direction));
                path.line_to(point(x + px(4.), base));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, fill);
                }
            },
        )
        .absolute()
        .inset_0();
        gpui_base::Positioner::side(trigger)
            .placement(gpui_base::Placement::Bottom)
            .align(self.align)
            .offset(px(4.))
            .child(
                gpui_base::Tooltip::new("button-tooltip")
                    .font_family(cx.theme().font_family.clone())
                    .max_w((window.viewport_size().width - px(8.)).clamp(px(24.), px(320.)))
                    .squircle(surface::CONTROL, fill)
                    .child(arrow)
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(colors.bg)
                    .child(div().min_w_0().overflow_hidden().child(self.text.clone())),
            )
    }
}

impl Button {
    /// Style an icon-only toolbar action with a tooltip.
    pub fn tool_icon(self, symbol: &str, tip: impl Into<SharedString>) -> Self {
        self.size(px(32.))
            .child(icon(symbol, TOOL_ICON_SIZE))
            .tip(tip)
    }

    /// Add a text label and an optional leading icon.
    pub fn labeled(self, symbol: &str, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        self.h(px(32.))
            .px(px(10.))
            .gap(px(7.))
            .font_weight(FontWeight::MEDIUM)
            .when(!symbol.is_empty(), |this| this.child(icon(symbol, 16.)))
            .child(label)
    }

    pub fn tip(self, tip: impl Into<SharedString>) -> Self {
        self.tip_aligned(tip, gpui_base::Align::Start)
    }

    pub fn centered_tip(self, tip: impl Into<SharedString>) -> Self {
        self.tip_aligned(tip, gpui_base::Align::Center)
    }

    fn tip_aligned(mut self, tip: impl Into<SharedString>, align: gpui_base::Align) -> Self {
        self.tip = Some((tip.into(), align));
        self
    }

    // Align the trailing action's tip to the full row, including wrapped names.
    // Prefer the space alongside the previous row's short type caption.
    pub fn row_tip_placement(
        scroll: &ScrollHandle,
        index: usize,
    ) -> Option<(Bounds<Pixels>, Anchor, Anchor, Point<Pixels>)> {
        let mut bounds = scroll.bounds_for_item(index)?;
        bounds.origin += scroll.offset();
        let (anchor, edge, offset) = if bounds.top() - scroll.bounds().top() >= px(28.) {
            (
                Anchor::BottomRight,
                Anchor::TopRight,
                point(px(-30.), px(-4.)),
            )
        } else {
            (
                Anchor::TopRight,
                Anchor::BottomRight,
                point(px(-4.), px(4.)),
            )
        };
        Some((bounds, anchor, edge, offset))
    }

    pub fn row_action(mut self, text: &'static str, scroll: &ScrollHandle, index: usize) -> Self {
        self.variant = Variant::RowAction;
        self.scroll = Some(scroll.clone());
        let scroll = scroll.clone();
        self.base = self.base.tooltip(move |_, cx| {
            cx.new(|_| Tip(text.into(), Some((scroll.clone(), index))))
                .into()
        });
        self
    }

    /// A compact action nested inside a hovered tab surface.
    pub fn tab_action(mut self) -> Self {
        self.variant = Variant::TabAction;
        self
    }

    /// Fill a flush toolbar cell up to its dividers.
    pub fn square(mut self) -> Self {
        self.base = self.base.rounded_none().border_0();
        self.shape = Shape::Square;
        self
    }

    /// Keep the face inside the curved edge of a segmented control.
    pub fn segment(mut self, edge: surface::SegmentEdge, radius: Pixels) -> Self {
        self.base = self.base.rounded_none().border_0();
        self.shape = Shape::Segment(edge, radius);
        if matches!(self.variant, Variant::Ghost) {
            self.variant = Variant::ControlSegment;
        }
        self
    }

    /// Fill the center of a framed segmented control on hover.
    pub fn square_segment(mut self) -> Self {
        if matches!(self.variant, Variant::Ghost) {
            self.variant = Variant::ControlSegment;
        }
        self.square()
    }

    pub fn primary(mut self) -> Self {
        self.variant = Variant::Primary;
        self
    }

    pub fn comment_primary(mut self) -> Self {
        self.variant = Variant::CommentPrimary;
        self
    }

    /// Let a parent row paint hover feedback while keeping this button focusable.
    pub fn plain(mut self) -> Self {
        self.variant = Variant::Plain;
        self.pressed_fill = false;
        self
    }

    pub fn outline(mut self) -> Self {
        self.variant = match self.variant {
            Variant::DangerOnHover { .. } => Variant::DangerOnHover { outlined: true },
            _ => Variant::Outline,
        };
        self
    }

    /// Keep repeated removal actions quiet until the pointer is over them.
    pub fn danger_on_hover(mut self) -> Self {
        self.variant = Variant::DangerOnHover {
            outlined: matches!(
                self.variant,
                Variant::Outline | Variant::DangerOnHover { outlined: true }
            ),
        };
        self
    }

    pub fn danger(mut self) -> Self {
        self.variant = Variant::Danger;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.base = self.base.aria_selected(selected);
        // Keep the hover-to-selection transition continuous for either state.
        self.pressed_fill = false;
        if selected {
            self.variant = Variant::Selected;
        }
        self
    }

    /// Mark an open workspace panel with a neutral fill.
    pub fn panel_selected(mut self, selected: bool) -> Self {
        self.base = self.base.aria_selected(selected);
        self.pressed_fill = false;
        if selected {
            self.variant = Variant::PanelSelected;
        }
        self
    }

    /// A color choice uses a checkmark instead of tinting the button surface.
    pub fn color_option(mut self, color: Rgba, size: Pixels, selected: bool) -> Self {
        self.base = self.base.aria_selected(selected);
        self.pressed_fill = false;
        // The disabled button also halves opacity. Fade unavailable colors to 16%.
        let sample = super::inspector::palette_swatch(color, size, selected)
            .when(self.base.is_disabled(), |sample| sample.opacity(0.32));
        self.p_0().child(sample)
    }

    /// A trigger on a muted, segmented tab bar.
    pub(super) fn tab_segment(mut self, selected: bool) -> Self {
        self.base = self.base.role(Role::Tab).aria_selected(selected);
        self.pressed_fill = false;
        self.variant = Variant::Tab { selected };
        self
    }

    /// Arrow keys move between options. Tab leaves the list as a single control.
    pub fn list_option(mut self, selected: bool) -> Self {
        self.base = self
            .base
            .role(Role::ListBoxOption)
            .tab_stop(false)
            .aria_selected(selected);
        self.pressed_fill = false;
        self
    }

    /// Set tab semantics while retaining the caller's surface styling.
    pub fn tab_role(mut self, selected: bool) -> Self {
        self.base = self.base.role(Role::Tab).aria_selected(selected);
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.base = self.base.aria_description(description);
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.base = self.base.aria_expanded(expanded);
        self.pressed_fill = false;
        self
    }

    /// Style a collapsible section header with a leading disclosure chevron.
    pub fn disclosure(mut self, expanded: bool, title: impl Into<SharedString>) -> Self {
        self.base = self.base.aria_expanded(expanded);
        self.disclosure = Some(expanded);
        self.flex_1()
            .min_w_0()
            .h(px(32.))
            .px(px(6.))
            .gap(px(6.))
            .justify_start()
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().min_w_0().truncate().child(title.into()))
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.base = self.base.disabled(!enabled);
        self
    }

    /// Control whether this button takes focus or supports keyboard activation.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.base = self.base.focusable(focusable);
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
}

impl RenderOnce for Button {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = palette(cx);
        let disabled = self.base.is_disabled();
        let cursor = self
            .base
            .style()
            .mouse_cursor
            .unwrap_or(CursorStyle::PointingHand);
        let focus = self
            .focus
            .unwrap_or_else(|| surface::focus_handle(self.id.clone(), window, cx));
        let focus_visible = focus.is_focused(window) && window.last_input_was_keyboard();
        let row_action = matches!(self.variant, Variant::RowAction);
        let idle_text = self.base.text_style().color.unwrap_or(c.button_fg.into());
        let (hover, background, foreground, border, chevron, pressed) = window
            .with_element_namespace(self.id.clone(), |w| {
                let hover = w.use_state(cx, |_, _| false);
                let over = !disabled && (*hover.read(cx) || (row_action && focus_visible));
                let outline = match self.variant {
                    Variant::DangerOnHover { outlined: true } if over => c.danger.alpha(0.4).into(),
                    Variant::Outline | Variant::DangerOnHover { outlined: true } => c.controls.border.into(),
                    _ => transparent_black(),
                };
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
                    PaintColor(fill.into()),
                    timing.clone(),
                    w,
                    cx,
                );
                let foreground = transition(
                    if c.dark { "dark-fg" } else { "light-fg" },
                    PaintColor(text),
                    timing.clone(),
                    w,
                    cx,
                );
                let border = transition(
                    if c.dark {
                        "dark-border"
                    } else {
                        "light-border"
                    },
                    PaintColor(outline),
                    timing.clone(),
                    w,
                    cx,
                );
                let chevron = self.disclosure.map(|_| {
                    let ink = if over { c.button_fg } else { c.muted };
                    transition(
                        if c.dark {
                            "dark-chevron"
                        } else {
                            "light-chevron"
                        },
                        PaintColor(ink.into()),
                        timing,
                        w,
                        cx,
                    )
                    .0
                });
                (
                    hover,
                    background.0,
                    foreground.0,
                    border.0,
                    chevron,
                    pressed,
                )
            });
        let border = if focus_visible { c.ring.into() } else { border };
        let face = match self.shape {
            Shape::Rounded => surface::face(background, border),
            Shape::Square => surface::control_face(background, border, true),
            Shape::Segment(edge, radius) => surface::segment_face(edge, radius, background, border),
        }
        // Segmented tabs have no layout border for the face to cover.
        .when(matches!(self.variant, Variant::Tab { .. }), |s| s.inset_0())
        // The row's 32 px target keeps a 24 px face inside its one-pixel border.
        .when(row_action, |s| s.inset(px(3.)))
        .when(!disabled, |s| s.cursor(cursor))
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
            .when_some(self.disclosure.zip(chevron), |base, (expanded, color)| {
                base.child(
                    icon(
                        if expanded {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.,
                    )
                    .text_color(color),
                )
            })
            .children(self.children)
            .when(disabled, |b| b.cursor_default().opacity(0.5))
            .when(!disabled, |b| b.cursor(cursor))
            .when_some(self.scroll.filter(|_| !disabled), |base, scroll| {
                super::control::reveal_focused(base, self.id.clone(), &scroll, focus)
            })
            .when_some(self.tip, |base, (text, align)| {
                let trigger = window.with_element_namespace(self.id, |window| {
                    window
                        .use_keyed_state("tip-bounds", cx, |_, _| {
                            Rc::new(Cell::new(Bounds::default()))
                        })
                        .read(cx)
                        .clone()
                });
                let tooltip_trigger = trigger.clone();
                base.tooltip(move |_, cx| {
                    cx.new(|_| ButtonTip {
                        text: text.clone(),
                        align,
                        trigger: tooltip_trigger.clone(),
                    })
                    .into()
                })
                .on_prepaint(move |bounds, _, _| trigger.set(bounds))
            })
    }
}
