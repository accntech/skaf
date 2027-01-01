use super::*;
use gpui_base::ElementExt as _;

/// A clickable row or tab. Keep its interactive surface behind all content,
/// including nested actions such as the tab close button.
#[derive(IntoElement)]
pub struct Control {
    id: ElementId,
    base: Stateful<Div>,
    fill: Hsla,
    border: Hsla,
    hover: Rgba,
    square: bool,
    pressed_fill: Option<Rgba>,
    scroll: Option<ScrollHandle>,
    children: Vec<AnyElement>,
}

impl Styled for Control {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Control {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Control {}

impl ParentElement for Control {
    fn extend(&mut self, children: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(children);
    }
}

pub fn control(id: impl Into<ElementId>, label: impl Into<SharedString>, c: Colors) -> Control {
    let id = id.into();
    let base = row()
        .id(id.clone())
        .group(surface::GROUP)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .rounded(surface::CONTROL)
        .border_1()
        .hover(move |s| s.text_color(c.fg))
        .active(move |s| s.text_color(c.fg));
    Control {
        id,
        base,
        fill: transparent_black(),
        border: transparent_black(),
        hover: c.hover,
        square: false,
        pressed_fill: Some(c.line),
        scroll: None,
        children: vec![],
    }
}

impl Control {
    /// Keep the interactive face inside the dividers of a flush row or tab.
    pub fn square(mut self) -> Self {
        self.base = self.base.rounded_none().border_0();
        self.square = true;
        self
    }

    pub fn without_pressed_fill(mut self) -> Self {
        self.pressed_fill = None;
        self
    }

    pub fn reveal_on_focus(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    pub fn surface(mut self, fill: Rgba, border: Option<Rgba>) -> Self {
        self.fill = fill.into();
        if let Some(border) = border {
            self.border = border.into();
        }
        self
    }
}

impl RenderOnce for Control {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = surface::focus_handle(self.id.clone(), w, cx).tab_stop(true);
        let focused = focus.is_focused(w) && w.last_input_was_keyboard();
        let face = surface::control_face(self.fill, self.border, self.square)
            .group_hover(surface::GROUP, |s| s.text_color(self.hover))
            .when_some(self.pressed_fill, |face, fill| {
                face.group_active(surface::GROUP, |s| s.text_color(fill))
            })
            .when(focused, |s| s.text_bg(palette(cx).ring));
        self.base
            .track_focus(&focus)
            .child(face)
            .children(self.children)
            .when_some(self.scroll, |base, scroll| {
                reveal_focused(base, self.id, &scroll, focus)
            })
    }
}

/// Keep a newly focused descendant inside its scroll viewport, including nested rows.
/// The key must be unique within the element's nearest identified ancestor.
pub fn reveal_focused<E: ParentElement>(
    element: E,
    key: impl Into<ElementId>,
    scroll: &ScrollHandle,
    focus: FocusHandle,
) -> E {
    reveal_in_viewport(element, key, scroll, focus, true)
}

pub(super) fn reveal_in_viewport<E: ParentElement>(
    element: E,
    key: impl Into<ElementId>,
    scroll: &ScrollHandle,
    focus: FocusHandle,
    keyboard_only: bool,
) -> E {
    #[derive(Clone, Copy, Default, PartialEq)]
    enum FocusViewport {
        #[default]
        Unfocused,
        Focused(Pixels),
    }

    let key = key.into();
    let scroll = scroll.clone();
    element.on_prepaint(move |bounds, w, _| {
        let viewport = scroll.bounds();
        let focused = focus.is_focused(w) && (!keyboard_only || w.last_input_was_keyboard());
        let next = if focused {
            FocusViewport::Focused(viewport.size.height)
        } else {
            FocusViewport::Unfocused
        };
        let changed = w.with_global_id(key, |id, w| {
            w.with_element_state(id, |previous: Option<FocusViewport>, _| {
                (previous.unwrap_or_default() != next, next)
            })
        });
        if !focused || !changed || viewport.is_empty() {
            return;
        }

        let margin = px(2.).min(((viewport.size.height - bounds.size.height) / 2.).max(px(0.)));
        let available_top = viewport.top() + margin;
        let available_bottom = viewport.bottom() - margin;
        let adjustment =
            if bounds.top() < available_top || bounds.size.height > viewport.size.height {
                available_top - bounds.top()
            } else if bounds.bottom() > available_bottom {
                available_bottom - bounds.bottom()
            } else {
                return;
            };
        let offset = scroll.offset();
        let target_y = (offset.y + adjustment).clamp(-scroll.max_offset().y, px(0.));
        if target_y != offset.y {
            // The current frame has already positioned the scroll content.
            w.on_next_frame(move |w, _| {
                if focus.is_focused(w)
                    && (!keyboard_only || w.last_input_was_keyboard())
                    && scroll.offset() == offset
                {
                    scroll.set_offset(point(offset.x, target_y));
                    w.refresh();
                }
            });
        }
    })
}
