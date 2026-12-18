use super::*;
use gpui_base::ElementExt as _;

/// A clickable row or tab. Keep its interactive surface behind all content,
/// including nested actions such as the tab close button.
#[derive(IntoElement)]
pub struct Control {
    id: ElementId,
    base: Stateful<Div>,
    face: Stateful<Div>,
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
    let face = surface::face(transparent_black(), transparent_black())
        .group_hover(surface::GROUP, |s| s.text_color(c.hover));
    Control {
        id,
        base,
        face,
        pressed_fill: Some(c.line),
        scroll: None,
        children: vec![],
    }
}

impl Control {
    pub(crate) fn without_pressed_fill(mut self) -> Self {
        self.pressed_fill = None;
        self
    }

    pub(crate) fn reveal_on_focus(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    pub fn surface(mut self, fill: Rgba, border: Option<Rgba>) -> Self {
        self.face = self
            .face
            .text_color(fill)
            .when_some(border, |s, color| s.text_bg(color));
        self
    }
}

impl RenderOnce for Control {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = surface::focus_handle(self.id.clone(), w, cx).tab_stop(true);
        let focused = focus.is_focused(w) && w.last_input_was_keyboard();
        let face = self
            .face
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
pub(crate) fn reveal_focused<E: ParentElement>(
    element: E,
    key: impl Into<ElementId>,
    scroll: &ScrollHandle,
    focus: FocusHandle,
) -> E {
    struct FocusViewport(Option<Pixels>);

    let key = key.into();
    let scroll = scroll.clone();
    element.on_prepaint(move |bounds, w, _| {
        let viewport = scroll.bounds();
        let focused = focus.is_focused(w) && w.last_input_was_keyboard();
        let height = focused.then_some(viewport.size.height);
        let changed = w.with_global_id(key, |id, w| {
            w.with_element_state(id, |previous: Option<FocusViewport>, _| {
                (
                    previous.and_then(|state| state.0) != height,
                    FocusViewport(height),
                )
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
                if focus.is_focused(w) && w.last_input_was_keyboard() && scroll.offset() == offset {
                    scroll.set_offset(point(offset.x, target_y));
                    w.refresh();
                }
            });
        }
    })
}
