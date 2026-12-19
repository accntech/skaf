//! Shared paper, interaction feedback and page number for navigation and the grid.
use super::{DRAG_SOURCE_OPACITY, THUMB_LABEL_GAP, THUMB_LABEL_HEIGHT, page_drag};
use crate::{Colors, col, row, ui};
use gpui::{prelude::*, *};
use std::sync::Arc;

pub(super) struct Thumbnail {
    pub(super) page: usize,
    pub(super) grid: bool,
    pub(super) aspect: f32,
    pub(super) selected: bool,
    pub(super) focused: bool,
    pub(super) hover_opacity: f32,
    pub(super) settle: Option<(Point<Pixels>, f32)>,
    pub(super) moving: bool,
}

impl Thumbnail {
    /// Return the painted size for drag pickup so the two views cannot disagree.
    pub(super) fn render(
        self,
        c: Colors,
        preview: Option<Arc<RenderImage>>,
    ) -> (Div, Size<Pixels>) {
        let Self {
            page: n,
            grid,
            aspect,
            selected: on,
            focused,
            hover_opacity: opacity,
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
                ui::surface::face(c.tint.opacity(opacity).into(), transparent_black()).inset(inset),
            )
            .when(focused, |s| {
                s.child(ui::surface::outline(ui::surface::CONTROL, px(2.), c.muted).inset(inset))
            })
            .when(on, |s| {
                s.child(ui::surface::outline(px(5.), px(2.), c.accent))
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
                focused: false,
                hover_opacity: 0.,
                settle: None,
                moving: false,
            }
            .render(Colors::new(false), None);
            assert_eq!(paper, size(px(width), px(height)));
        }
    }
}
