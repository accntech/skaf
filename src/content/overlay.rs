//! Paint the current selection and preview without holding a document or editor.
use super::{Drag, frame, handles::BoxFrame, picture_controls};
use crate::{
    cursor,
    geometry::{Rect, dimensions},
};
use baya_pdf_engine::render::PageInfo;
use gpui::{prelude::*, *};
use std::sync::Arc;

pub(super) fn locked(area: BoxFrame, info: &PageInfo, scale: f32) -> Vec<AnyElement> {
    let mut overlay = Vec::new();
    area.draw(
        scale,
        [info.width.into(), info.height.into()],
        rgb(0x64748b),
        None,
        true,
        &mut overlay,
    );

    overlay
}

pub(super) struct Picture {
    pub(super) rect: Option<Rect>,
    pub(super) drag: Option<Drag>,
    pub(super) preview: Option<Arc<RenderImage>>,
    pub(super) thumbnail: Option<Arc<RenderImage>>,
    pub(super) vector: Option<(Rect, Arc<RenderImage>)>,
    pub(super) overlaps: bool,
    pub(super) show_cursor: bool,
}

impl Picture {
    pub(super) fn render(self, info: &PageInfo, scale: f32) -> Vec<AnyElement> {
        let mut overlay = Vec::new();
        if let Some(image) = self.preview {
            overlay.push(page_preview(image));
        }
        if let Some(rect) = self.rect {
            if let Some(thumbnail) = self.thumbnail {
                overlay.push(
                    frame(rect, scale)
                        .overflow_hidden()
                        .child(img(thumbnail).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                );
            }
            // Vector artwork still uses a clipped page preview.
            if let Some((original, page_image)) = self.vector {
                let [ow, oh] = dimensions(original);
                let [dw, dh] = dimensions(rect);
                let sx = scale * (dw / ow.max(0.01)) as f32;
                let sy = scale * (dh / oh.max(0.01)) as f32;
                overlay.push(
                    frame(rect, scale)
                        .overflow_hidden()
                        .opacity(0.82)
                        .child(
                            img(page_image)
                                .absolute()
                                .left(px(-(original[0] as f32) * sx))
                                .top(px(-(original[1] as f32) * sy))
                                .w(px(info.width * sx))
                                .h(px(info.height * sy))
                                .object_fit(ObjectFit::Fill),
                        )
                        .into_any_element(),
                );
            }

            let border = if self.overlaps {
                rgb(0xb45309)
            } else {
                rgb(0x1d73bc)
            };
            overlay.extend(picture_controls(
                rect,
                scale,
                [info.width.into(), info.height.into()],
                border,
                self.drag,
            ));
        } else if self.show_cursor
            && let Some(thumbnail) = self.thumbnail
        {
            overlay.push(cursor::image_preview(thumbnail).into_any_element());
        }
        overlay
    }
}

pub(super) fn outlines(
    bounds: impl Iterator<Item = Rect>,
    scale: f32,
    cursor: CursorStyle,
) -> Vec<AnyElement> {
    bounds
        .take(400)
        .map(|rect| {
            frame(rect, scale)
                .border_1()
                .border_dashed()
                .border_color(rgba(0x1d73bc55))
                .cursor(cursor)
                .into_any_element()
        })
        .collect()
}

pub(super) fn page_preview(image: Arc<RenderImage>) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(img(image).size_full().object_fit(ObjectFit::Fill))
        .into_any_element()
}
