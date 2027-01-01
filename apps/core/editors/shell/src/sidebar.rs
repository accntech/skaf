use crate::motion;
use ::ui::{Colors, row};
use gpui::{prelude::*, *};
use gpui_base::{HandleEdge, ResizeHandleState, resize_handle};
use std::{ops::RangeInclusive, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sidebar {
    Navigation,
    Inspector,
}

/// Use a second row when two panels fit across the window but leave too
/// little room for the page between them. Short windows still use drawers.
pub fn below_page(window: &Window) -> bool {
    let size = window.viewport_size();
    let width = f32::from(size.width);
    crate::controls::compact_workspace(width) && width >= 160. + 224. && size.height >= px(540.)
}

pub struct PanelRow {
    pub navigation: f32,
    pub inspector: f32,
    pub height: f32,
}

impl PanelRow {
    pub fn new(width: f32, left: f32, right: f32) -> Self {
        let navigation = if left == 0. {
            0.
        } else if right == 0. {
            width
        } else {
            (width * 0.47).min(width - 224.)
        };
        Self { navigation, inspector: width - navigation, height: 219. * left.max(right) }
    }

    pub fn render(&self, c: Colors) -> Stateful<Div> {
        row()
            .id("bottom-panels")
            .debug_selector(|| "bottom-panels".into())
            .items_stretch()
            .flex_none()
            .w_full()
            .h(px(self.height))
            .border_t_1()
            .border_color(c.line)
            .bg(c.bg)
            .overflow_hidden()
    }
}

struct SidebarDrag(&'static str);

impl Render for SidebarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Sidebar {
    pub fn drawer(self, content: impl IntoElement, width: f32, progress: f32) -> Stateful<Div> {
        let right = self == Self::Inspector;
        let id = if right { "right-drawer" } else { "left-drawer" };
        let offset = px(-(width + 16.) * (1. - progress));
        row()
            .id(id)
            .debug_selector(move || id.into())
            .absolute()
            .top_0()
            .bottom_0()
            .when(right, |s| s.right(offset))
            .when(!right, |s| s.left(offset))
            .occlude()
            .items_stretch()
            .shadow_lg()
            .child(content)
    }

    pub fn divider<Editor: 'static>(
        self,
        id: &'static str,
        width: f32,
        limits: RangeInclusive<f32>,
        c: Colors,
        cx: &Context<Editor>,
        save: fn(&mut Editor, Option<f32>, &mut Context<Editor>),
    ) -> Div {
        let edge = match self {
            Self::Navigation => HandleEdge::Leading,
            Self::Inspector => HandleEdge::Trailing,
        };
        let resize = move |editor: &mut Editor, w: &Window, cx: &mut Context<Editor>| {
            let x = f32::from(w.mouse_position().x);
            let width = match self {
                Self::Navigation => x,
                Self::Inspector => f32::from(w.viewport_size().width) - x,
            };
            let width = Some(width.clamp(*limits.start(), limits.end().max(*limits.start())));
            save(editor, width, cx);
        };
        let start_resize = resize.clone();
        let editor = cx.weak_entity();
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(5.))
            // Keep the hit area on the canvas side of each panel's border.
            .when(self == Self::Navigation, |d| d.left(px(width - 1.)))
            .when(self == Self::Inspector, |d| d.right(px(width - 1.)))
            .child(
                resize_handle(id, Axis::Horizontal)
                    .inside(edge)
                    .debug_selector(move || id.into())
                    .with_appearance(Rc::new(move |handle, w, cx| {
                        let target = match handle.state() {
                            ResizeHandleState::Idle => 0.,
                            ResizeHandleState::Hovered => 0.2,
                            ResizeHandleState::Pressed | ResizeHandleState::Dragging => 1.,
                        };
                        let progress = motion::tween(id, target, 150, w, cx);
                        let color = c.line.blend(c.accent.alpha(progress));
                        Some(div().size_full().bg(color).into_any_element())
                    }))
                    .on_drag(SidebarDrag(id), move |drag, _, w, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            start_resize(editor, w, cx);
                        });
                        cx.new(|_| SidebarDrag(drag.0))
                    })
                    .on_drag_move(cx.listener(move |editor, event: &DragMoveEvent<SidebarDrag>, w, cx| {
                        if event.drag(cx).0 == id {
                            resize(editor, w, cx);
                            cx.stop_propagation();
                        }
                    })),
            )
    }
}

#[derive(Default, Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct Widths {
    pub navigation: Option<f32>,
    pub inspector: Option<f32>,
}

impl Widths {
    pub fn set(&mut self, panel: Sidebar, width: Option<f32>) -> bool {
        let slot = match panel {
            Sidebar::Navigation => &mut self.navigation,
            Sidebar::Inspector => &mut self.inspector,
        };
        if *slot == width {
            return false;
        }
        *slot = width;
        true
    }

    pub fn normalize(&mut self) {
        self.navigation = self.navigation.filter(|x| x.is_finite()).map(|x| x.clamp(160., 400.));
        self.inspector = self.inspector.filter(|x| x.is_finite()).map(|x| x.clamp(224., 480.));
    }
}
