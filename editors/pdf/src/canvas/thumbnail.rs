//! Shared paper, interaction feedback and page number for navigation and the grid.
use super::{
    DRAG_SOURCE_OPACITY, GRID_COL, GRID_ROW, THUMB, THUMB_LABEL_GAP, THUMB_LABEL_HEIGHT, page_drag,
};
use crate::{Colors, col, motion, row};
use gpui::{prelude::*, *};
use std::sync::Arc;

pub(crate) struct Thumbnail {
    pub(crate) page: usize,
    pub(crate) grid: bool,
    pub(crate) aspect: f32,
    pub(crate) selected: bool,
    pub(crate) settle: Option<(Point<Pixels>, f32)>,
    pub(crate) moving: bool,
}

pub(crate) struct ThumbnailButton {
    pub element: Stateful<Div>,
    pub paper_size: Size<Pixels>,
    pub focus: FocusHandle,
}

impl Thumbnail {
    pub(crate) fn button(
        self,
        id: &'static str,
        c: Colors,
        preview: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut App,
    ) -> ThumbnailButton {
        let n = self.page;
        let grid = self.grid;
        let on = self.selected;
        let (focus, hover, opacity) = window.with_element_namespace((id, n), |w| {
            let focus = ::ui::surface::focus_handle("focus".into(), w, cx).tab_stop(true);
            let hover = w.use_state(cx, |_, _| false);
            let target = if *hover.read(cx) && !cx.has_active_drag() {
                1.
            } else {
                0.
            };
            let opacity = motion::tween("hover", target, 150, w, cx);
            (focus, hover, opacity)
        });
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let (body, paper_size) = self.render(c, preview, focused, opacity);
        let element = col()
            .id((id, n))
            .debug_selector(move || format!("{id}-{n}"))
            .role(Role::Button)
            .aria_label(format!("Page {}", n + 1))
            .track_focus(&focus)
            .cursor_pointer()
            .flex_none()
            .items_center()
            .justify_center()
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |over, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *over;
                    cx.notify();
                });
            })
            .aria_selected(on)
            .h(px(if grid { GRID_ROW } else { THUMB }))
            .when(grid, |s| s.w(px(GRID_COL)))
            .when(!grid, |s| s.w_full())
            .child(body);
        ThumbnailButton {
            element,
            paper_size,
            focus,
        }
    }

    /// Return the painted size for drag pickup so the two views cannot disagree.
    fn render(
        self,
        c: Colors,
        preview: Option<Arc<RenderImage>>,
        focused: bool,
        opacity: f32,
    ) -> (Div, Size<Pixels>) {
        let Self {
            page: n,
            grid,
            aspect,
            selected: on,
            settle,
            moving,
        } = self;
        let (max_w, max_h) = if grid { (143., 175.) } else { (108., 132.) };
        let h = (max_w / aspect).min(max_h);
        let paper_size = size(px(h * aspect), px(h));
        // The frame's two-pixel layout border holds the selection stroke.
        // Hover and focus extend another four pixels around the actual paper.
        let inset = px(-6.);
        let frame = div()
            .border_2()
            .p(px(2.))
            .child(
                ::ui::surface::face(c.tint.opacity(opacity).into(), transparent_black())
                    .inset(inset),
            )
            .when(focused, |s| {
                s.child(
                    ::ui::surface::outline(::ui::surface::CONTROL, px(2.), c.muted).inset(inset),
                )
            })
            .when(on, |s| {
                s.child(::ui::surface::outline(px(5.), px(2.), c.accent))
            })
            .child(page_drag::paper(paper_size, preview).shadow_sm());
        let body = col()
            .items_center()
            .gap(THUMB_LABEL_GAP)
            .when_some(settle, |s, (offset, opacity)| {
                s.relative().left(offset.x).top(offset.y).opacity(opacity)
            })
            .when(moving, |s| s.opacity(DRAG_SOURCE_OPACITY))
            .child(
                row()
                    .w(px(max_w + 10.))
                    .h(px(max_h + 10.))
                    .justify_center()
                    .child(frame),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(THUMB_LABEL_HEIGHT)
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if on { c.accent } else { c.muted })
                    .child((n + 1).to_string()),
            );
        (body, paper_size)
    }
}

#[cfg(test)]
mod tests {
    use super::Thumbnail;
    use crate::Colors;
    use gpui::{px, size};

    #[test]
    fn pickup_uses_the_painted_paper_dimensions_in_both_layouts() {
        for (grid, aspect, width, height) in [
            (false, 2., 108., 54.),
            (false, 0.5, 66., 132.),
            (true, 2., 143., 71.5),
            (true, 0.5, 87.5, 175.),
        ] {
            let (_, paper) = Thumbnail {
                grid,
                page: 0,
                aspect,
                selected: true,
                settle: None,
                moving: false,
            }
            .render(Colors::new(false), None, false, 0.);
            assert_eq!(paper, size(px(width), px(height)));
        }
    }
}
