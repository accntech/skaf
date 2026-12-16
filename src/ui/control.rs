use super::*;

/// A clickable row or tab. Keep its interactive surface behind all content,
/// including nested actions such as the tab close button.
#[derive(IntoElement)]
pub struct Control {
    id: ElementId,
    base: Stateful<Div>,
    face: Stateful<Div>,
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
        .group_hover(surface::GROUP, |s| s.text_color(c.hover))
        .group_active(surface::GROUP, |s| s.text_color(c.line));
    Control {
        id,
        base,
        face,
        children: vec![],
    }
}

impl Control {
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
        let focus = surface::focus_handle(self.id, w, cx).tab_stop(true);
        let focused = focus.is_focused(w) && w.last_input_was_keyboard();
        self.base
            .track_focus(&focus)
            .child(self.face.when(focused, |s| s.text_bg(palette(cx).ring)))
            .children(self.children)
    }
}
