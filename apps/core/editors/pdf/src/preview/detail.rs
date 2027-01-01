//! Keep the whole-page image as a fallback. When zoom would enlarge it,
//! render just the visible region at display density on the PDF worker.
use super::*;
use skaf_pdf_engine::render::Tile;

#[derive(Clone, Copy)]
pub(crate) struct PageView {
    pub number: usize,
    pub density: f32,
    pub viewport: [f32; 4], // visible bounds in page points
}

impl PageView {
    pub(crate) fn new(
        number: usize,
        page: [f32; 2],
        viewport: [f32; 2],
        scroll: Point<Pixels>,
        zoom: f32,
        backing: f32,
    ) -> Self {
        let paper = size(px(page[0] * zoom), px(page[1] * zoom));
        let stage = canvas::page_stage(size(px(viewport[0]), px(viewport[1])), paper);
        Self::from_bounds(
            number,
            Bounds::new(Point::from(stage - paper) / 2., paper),
            Bounds::new(-scroll, size(px(viewport[0]), px(viewport[1]))),
            zoom,
            backing,
        )
    }

    pub(crate) fn from_bounds(
        number: usize,
        paper: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        zoom: f32,
        backing: f32,
    ) -> Self {
        let top_left = viewport.origin - paper.origin;
        let bottom_right = viewport.bottom_right().min(&paper.bottom_right()) - paper.origin;
        Self {
            number,
            density: zoom * backing,
            viewport: [
                top_left.x.max(px(0.)),
                top_left.y.max(px(0.)),
                bottom_right.x,
                bottom_right.y,
            ]
            .map(|distance| f32::from(distance) / zoom),
        }
    }

    fn overlaps(self, request: RenderRequest) -> bool {
        let Some(tile) = request.tile else {
            return false;
        };
        let [left, top, right, bottom] = self.viewport.map(|point| point * request.scale);
        (tile.x as f32) < right
            && (tile.y as f32) < bottom
            && (tile.x + tile.w) as f32 > left
            && (tile.y + tile.h) as f32 > top
    }

    fn region(self, main: RenderRequest) -> Option<RenderRequest> {
        let [l, t, r, b] = self.viewport;
        if self.density <= 0. || r <= l || b <= t {
            return None;
        }
        // Round outward to a stable grid so small pans reuse the same pixels.
        // Leave space for both rounded edges within the renderer's 4096 limit.
        const BLOCK: f32 = 128.;
        let scale = self.density.min((4096. - 2. * BLOCK) / (r - l).max(b - t));
        let low = |v: f32| ((v * scale / BLOCK).floor() * BLOCK) as u32;
        let high = |v: f32| ((v * scale / BLOCK).ceil() * BLOCK) as u32;
        let (x, y) = (low(l), low(t));
        let (w, h) = (high(r).checked_sub(x)?, high(b).checked_sub(y)?);
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return None;
        }
        Some(RenderRequest {
            scale,
            tile: Some(Tile { x, y, w, h }),
            ..main
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
struct DraftKey {
    doc: DocId,
    request: RenderRequest,
    index: usize,
    corners: markup::Corners,
}

struct Draft {
    key: DraftKey,
    phase: DraftRender,
}

enum DraftRender {
    Rendering { _task: Task<()> },
    Ready(Arc<RenderImage>),
    Unavailable,
}

#[derive(Default)]
pub(super) struct Detail {
    pub(super) page: Option<(RenderRequest, Arc<RenderImage>)>,
    draft: Option<Draft>,
}

fn discard(image: Arc<RenderImage>, cx: &mut App) {
    cx.defer(move |cx| {
        cx.drop_image(image, None);
    });
}

impl Detail {
    pub(super) fn clear(&mut self, cx: &mut App) {
        if let Some((_, image)) = self.page.take() {
            discard(image, cx);
        }
        self.clear_draft(cx);
    }

    fn clear_draft(&mut self, cx: &mut App) {
        if let Some(Draft {
            phase: DraftRender::Ready(image),
            ..
        }) = self.draft.take()
        {
            discard(image, cx);
        }
    }

    pub(super) fn update(
        &mut self,
        doc: &Document,
        main: RenderRequest,
        view: PageView,
        draft: Option<(usize, [f64; 4], markup::Corners)>,
        cx: &mut Context<Editor>,
    ) -> Option<RenderRequest> {
        let region = view.region(main);
        let sharp = region.filter(|r| r.scale > main.scale + 0.001);
        if self.page.as_ref().is_some_and(|(old, _)| {
            sharp.is_none_or(|r| r.page != old.page || r.scale != old.scale || !view.overlaps(*old))
        }) {
            self.set_page(None, cx);
        }
        // Crop the temporary rendering to the annotation and its antialiasing
        // fringe. The ordinary page texture stays intact for Cancel.
        let key = draft.and_then(|(index, bounds, corners)| {
            let mut request = region?;
            let tile = request.tile?;
            let [l, t, r, b] = bounds.map(|v| v as f32 * request.scale);
            let x = tile.x.max((l.floor() - 3.) as u32);
            let y = tile.y.max((t.floor() - 3.) as u32);
            let right = (tile.x + tile.w).min((r.ceil() + 3.) as u32);
            let bottom = (tile.y + tile.h).min((b.ceil() + 3.) as u32);
            if right <= x || bottom <= y {
                return None;
            }
            request.tile = Some(Tile {
                x,
                y,
                w: right - x,
                h: bottom - y,
            });
            Some(DraftKey {
                doc: doc.id,
                request,
                index,
                corners,
            })
        });
        if self.draft.as_ref().map(|d| d.key) != key {
            self.clear_draft(cx);
            if let Some(key) = key {
                let task = cx.spawn(async move |editor, cx| {
                    // Coalesce fast edits to a numeric field before rasterizing.
                    cx.background_executor()
                        .timer(Duration::from_millis(24))
                        .await;
                    let job = editor.read_with(cx, |e, _| {
                        let doc = e.doc()?;
                        if e.preview.detail.draft.as_ref()?.key != key
                            || doc.id != key.doc
                            || e.preview.generation != key.request.tag
                        {
                            return None;
                        }
                        doc.rectangle_preview_job(
                            key.request,
                            key.index,
                            key.corners.radius,
                            key.corners.squircle,
                        )
                    });
                    let image = match job {
                        Ok(Some(job)) => {
                            cx.background_spawn(async move {
                                let out = job().ok()?;
                                ::ui::raster_bgra(out.width, out.height, out.bgra).ok()
                            })
                            .await
                        }
                        _ => None,
                    };
                    let _ = editor.update(cx, |e, cx| {
                        if let Some(d) = &mut e.preview.detail.draft
                            && d.key == key
                            && e.preview.generation == key.request.tag
                            && matches!(d.phase, DraftRender::Rendering { .. })
                        {
                            let visible = image.is_some();
                            d.phase = image.map_or(DraftRender::Unavailable, DraftRender::Ready);
                            if visible {
                                cx.notify();
                            }
                        }
                    });
                });
                self.draft = Some(Draft {
                    key,
                    phase: DraftRender::Rendering { _task: task },
                });
            }
        }
        sharp
    }

    pub(super) fn set_page(
        &mut self,
        page: Option<(RenderRequest, Arc<RenderImage>)>,
        cx: &mut App,
    ) {
        if let Some((_, old)) = std::mem::replace(&mut self.page, page) {
            discard(old, cx);
        }
    }
}

impl Preview {
    pub(crate) fn detail_layers(
        &self,
        page: usize,
        zoom: f32,
    ) -> impl Iterator<Item = Img> + use<> {
        let layer = |request: RenderRequest, image: &Arc<RenderImage>| {
            let tile = request.tile?;
            let pos = |n: u32| px(n as f32 * zoom / request.scale);
            Some(
                img(image.clone())
                    .absolute()
                    .left(pos(tile.x))
                    .top(pos(tile.y))
                    .w(pos(tile.w))
                    .h(pos(tile.h))
                    .object_fit(ObjectFit::Fill),
            )
        };
        let main = self.page.as_ref().filter(|(r, _)| r.page == page);
        let base = self
            .detail
            .page
            .as_ref()
            .filter(|(r, _)| main.is_some_and(|(shown, _)| same_page_revision(*shown, *r)))
            .and_then(|(r, im)| layer(*r, im));
        let draft = self
            .detail
            .draft
            .as_ref()
            .filter(|d| {
                d.key.request.page == page
                    && d.key.request.tag == self.generation
                    && self.main_ready(page)
            })
            .and_then(|d| match &d.phase {
                DraftRender::Ready(image) => layer(d.key.request, image),
                _ => None,
            });
        [base, draft].into_iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::{PageView, RenderRequest};
    use gpui::{point, px};

    #[test]
    fn detail_follows_the_scrolled_page_at_device_resolution() {
        let main = RenderRequest {
            page: 2,
            scale: 4.96,
            tag: 17,
            ..Default::default()
        };
        let view = PageView::new(
            2,
            [612., 792.],
            [780., 900.],
            point(px(-991.), px(-1440.)),
            3.5,
            2.,
        );
        let request = view.region(main).unwrap();
        assert_eq!((request.scale, request.page, request.tag), (7., 2, 17));
        let tile = request.tile.unwrap();
        assert!(tile.x > 0 && tile.y > 0);
        assert!(tile.x <= 1938 && tile.y <= 2850);
        assert!(tile.x + tile.w >= 3498 && tile.y + tile.h >= 4650);
        assert!(tile.w <= 1560 + 256 && tile.h <= 1800 + 256);
        assert!(view.overlaps(request));
        assert!(
            !PageView {
                viewport: [0., 0., 200., 200.],
                ..view
            }
            .overlaps(request)
        );
        let grid = PageView {
            density: 0.,
            ..view
        };
        assert!(grid.region(main).is_none());
    }

    #[test]
    fn large_views_stay_within_renderer_limits() {
        let view = PageView::new(
            0,
            [2400., 2400.],
            [4000., 3200.],
            point(px(-2200.), px(-1300.)),
            6.,
            2.,
        );
        let req = view.region(RenderRequest::default()).unwrap();
        let tile = req.tile.unwrap();
        assert!(tile.w <= 4096 && tile.h <= 4096);
        assert!((tile.x + tile.w) as f32 >= view.viewport[2] * req.scale);
        assert!((tile.y + tile.h) as f32 >= view.viewport[3] * req.scale);
    }
}
