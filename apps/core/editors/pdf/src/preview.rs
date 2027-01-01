//! GPUI displays textures from the engine's asynchronous, cancellable render pool.
mod tabs;
use request::{same_page_revision, screen_request};
pub(crate) use tabs::TabPreviews;
mod request;
use super::*;
mod detail;
pub(crate) use detail::PageView;
mod staging;
mod work;
use skaf_pdf_engine::Style;
use skaf_pdf_engine::render::{RenderRequest, RequestKind};
use staging::StagedRasters;
use std::cell::RefCell;
use work::RenderWork;

type HighlightFactor = [u16; 3];

fn highlight_factor(style: &Style) -> HighlightFactor {
    let opacity = style.fill_opacity.unwrap_or(style.opacity).clamp(0., 1.);
    let [r, g, b] = style.color;
    [b, g, r].map(|component| {
        let factor = 1. - opacity * (1. - component.clamp(0., 1.));
        (factor * f64::from(u16::MAX)).round() as u16
    })
}

struct Raster {
    image: Arc<RenderImage>,
    highlights: RefCell<HashMap<HighlightFactor, Arc<RenderImage>>>,
    contents: RasterContents,
}

enum RasterContents {
    Current,
    Stale { marks: Vec<canvas::Mark> },
}

#[derive(Default)]
pub(super) struct Preview {
    detail: detail::Detail,
    thumbs: HashMap<usize, Raster>,
    neighbors: HashMap<usize, (RenderRequest, Raster)>,
    page: Option<(RenderRequest, Raster)>,
    staged: StagedRasters,
    loading_marks: HashMap<usize, Vec<canvas::Mark>>,
    pub text: Option<(usize, Arc<PageText>)>,
    work: RenderWork,
    generation: u64,
}

pub(super) struct RenderScope {
    pub thumbs: Range<usize>,
    pub export_thumbs: Vec<usize>,
    pub neighbors: Vec<(usize, f32)>,
}

impl Raster {
    fn new(image: Arc<RenderImage>) -> Self {
        Self {
            image,
            highlights: Default::default(),
            contents: RasterContents::Current,
        }
    }

    fn is_current(&self) -> bool {
        matches!(self.contents, RasterContents::Current)
    }

    fn invalidate(&mut self, preserve_marks: bool) {
        if !preserve_marks || self.is_current() {
            self.contents = RasterContents::Stale { marks: Vec::new() };
        }
    }

    fn annotated(&mut self, mark: Option<canvas::Mark>) {
        self.invalidate(true);
        if let RasterContents::Stale { marks } = &mut self.contents {
            marks.extend(mark);
        }
    }

    fn marks(&self) -> &[canvas::Mark] {
        match &self.contents {
            RasterContents::Current => &[],
            RasterContents::Stale { marks } => marks,
        }
    }

    fn discard(&self, cx: &mut App) {
        let image = self.image.clone();
        let highlights: Vec<_> = self
            .highlights
            .borrow_mut()
            .drain()
            .map(|(_, image)| image)
            .collect();
        cx.defer(move |cx| {
            cx.drop_image(image, None);
            for highlight in highlights {
                cx.drop_image(highlight, None);
            }
        });
    }

    // PDF highlights use Multiply. Tint the raster once per style and clip
    // that texture to the selected lines as the pointer moves.
    fn highlighted(&self, factor: HighlightFactor) -> Option<Arc<RenderImage>> {
        let mut highlights = self.highlights.borrow_mut();
        if let Some(image) = highlights.get(&factor) {
            return Some(image.clone());
        }
        let mut bgra = self.image.as_bytes(0)?.to_vec();
        let size = self.image.size(0);
        let scale = u32::from(u16::MAX);
        let [blue, green, red] = factor.map(u32::from);
        for [b, g, r, _] in bgra.as_chunks_mut::<4>().0 {
            *b = ((u32::from(*b) * blue + scale / 2) / scale) as u8;
            *g = ((u32::from(*g) * green + scale / 2) / scale) as u8;
            *r = ((u32::from(*r) * red + scale / 2) / scale) as u8;
        }
        let image = ::ui::raster_bgra(size.width.into(), size.height.into(), bgra).ok()?;
        highlights.insert(factor, image.clone());
        Some(image)
    }
}

impl Preview {
    pub fn highlight(&self, page: usize, style: &Style) -> Option<Arc<RenderImage>> {
        let factor = highlight_factor(style);
        if factor == [u16::MAX; 3] {
            return None;
        }
        self.raster(page, true)
            .and_then(|raster| raster.highlighted(factor))
    }

    pub(super) fn retain_highlights(&self, page: usize, current: &Style, cx: &mut App) {
        let Some(raster) = self.raster(page, true) else {
            return;
        };
        let current = highlight_factor(current);
        let expired: Vec<_> = raster
            .highlights
            .borrow_mut()
            .extract_if(|factor, _| {
                *factor != current
                    && !raster
                        .marks()
                        .iter()
                        .filter_map(canvas::Mark::highlight_style)
                        .any(|style| highlight_factor(style) == *factor)
            })
            .map(|(_, image)| image)
            .collect();
        if !expired.is_empty() {
            cx.defer(move |cx| {
                for image in expired {
                    cx.drop_image(image, None);
                }
            });
        }
    }

    fn next_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.staged = StagedRasters::Empty;
        self.work = RenderWork::default();
    }

    /// Page edits and history can change text and remove marks. Keep the
    /// current pixels visible until each replacement is ready to paint.
    pub fn invalidate(&mut self) {
        self.refresh_rasters(false);
    }

    /// Saves and form fills leave pending marks intact until the new pixels arrive.
    pub(super) fn refresh_preserving_marks(&mut self) {
        self.refresh_rasters(true);
    }

    fn refresh_rasters(&mut self, preserve_marks: bool) {
        self.next_generation();
        self.text = None;
        if !preserve_marks {
            self.loading_marks.clear();
        }
        let main = self.page.as_mut().map(|(_, raster)| raster);
        for raster in main
            .into_iter()
            .chain(self.thumbs.values_mut())
            .chain(self.neighbors.values_mut().map(|(_, raster)| raster))
        {
            raster.invalidate(preserve_marks);
        }
    }

    /// Hold the applied draft on screen while the normal page request renders at the current zoom.
    pub(super) fn show_applied_raster(
        &mut self,
        page: usize,
        image: Arc<RenderImage>,
        cx: &mut App,
    ) {
        let request = RenderRequest {
            page,
            tag: self.generation,
            ..Default::default()
        };
        let mut raster = Raster::new(image);
        raster.invalidate(false);
        if let Some((_, old)) = self.page.replace((request, raster)) {
            old.discard(cx);
        }
    }

    /// A new annotation leaves the page geometry and text intact. Keep the old
    /// pixels and every stroke since that raster until the new revision arrives.
    pub fn annotated(&mut self, page: usize, mark: Option<canvas::Mark>) {
        self.next_generation();
        // Keep overlays with each image. A thumbnail may finish before the
        // full page (or vice versa), and navigation can interrupt either one.
        let main = self
            .page
            .as_mut()
            .filter(|(r, _)| r.page == page)
            .map(|(_, raster)| raster);
        let thumb = self.thumbs.get_mut(&page);
        let neighbor = self.neighbors.get_mut(&page).map(|(_, raster)| raster);
        // Drawing can start on a complex page before even a thumbnail arrives.
        if main.is_none() && thumb.is_none() && neighbor.is_none() {
            if let Some(mark) = mark {
                self.loading_marks.entry(page).or_default().push(mark);
            }
            return;
        }
        for raster in main.into_iter().chain(thumb).chain(neighbor) {
            raster.annotated(mark.clone());
        }
    }

    pub fn pending(&self, page: usize) -> &[canvas::Mark] {
        self.raster(page, true)
            .map(Raster::marks)
            .or_else(|| self.loading_marks.get(&page).map(Vec::as_slice))
            .unwrap_or(&[])
    }

    pub fn clear(&mut self, cx: &mut App) {
        self.detail.clear(cx);
        if let Some((_, img)) = self.page.take() {
            img.discard(cx);
        }
        for (_, thumb) in self.thumbs.drain() {
            thumb.discard(cx);
        }
        for (_, (_, raster)) in self.neighbors.drain() {
            raster.discard(cx);
        }
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Default::default()
        };
    }

    pub(super) fn reorder_thumbnails(&mut self, order: &[usize], cx: &mut App) {
        let mut previous = std::mem::take(&mut self.thumbs);
        self.clear(cx);
        for (new, old) in order.iter().enumerate() {
            if let Some(mut thumb) = previous.remove(old) {
                thumb.invalidate(false);
                self.thumbs.insert(new, thumb);
            }
        }
        for thumb in previous.into_values() {
            thumb.discard(cx);
        }
    }

    pub fn update(
        &mut self,
        doc: &Document,
        view: PageView,
        draft: Option<(usize, [f64; 4], markup::Corners)>,
        scope: RenderScope,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        let page = view.number;
        let density = view.density;
        let Some(info) = doc.info.pages.get(page) else {
            return;
        };
        let main = screen_request(page, density, info.width, info.height, self.generation);
        let RenderScope {
            thumbs,
            export_thumbs,
            neighbors,
        } = scope;
        let is_thumbnail = |page| thumbs.contains(&page) || export_thumbs.contains(&page);
        let neighbors = neighbors
            .into_iter()
            .map(|(page, density)| {
                let info = &doc.info.pages[page];
                screen_request(page, density, info.width, info.height, self.generation)
            })
            .collect::<Vec<_>>();
        // A background failure gets one retry when the sheet becomes active.
        self.work.activate_page(main);
        let detail = self.detail.update(doc, main, view, draft, cx);
        let main_raster = if density <= 0. { None } else { Some(main) };
        self.staged.retain_requests(main_raster, detail);
        let text = RenderRequest {
            page,
            kind: RequestKind::Text,
            tag: self.generation,
            ..Default::default()
        };
        while let Some(out) = doc.try_rendered_page() {
            let r = out.request;
            if r.tag != self.generation {
                continue;
            }
            let raster = if let Some(err) = out.error {
                Err(err)
            } else if let Some(content) = out.text {
                if r == text {
                    self.text = Some((page, content));
                }
                continue;
            } else if (!r.preview && r != main && Some(r) != detail && !neighbors.contains(&r))
                || (r.preview && !is_thumbnail(r.page))
            {
                continue;
            } else {
                ::ui::raster_bgra(out.width, out.height, out.bgra).map_err(|err| err.to_string())
            };
            let image = match raster {
                Ok(image) => image,
                Err(err) => {
                    if r == main {
                        self.work.fail(r, Some(err));
                        if let Some((_, old)) = self
                            .page
                            .take_if(|(req, image)| req.page == page && !image.is_current())
                        {
                            old.discard(cx);
                        }
                    } else {
                        self.work.fail(r, None);
                        if r.preview
                            && let Some(old) = self.thumbs.remove(&r.page)
                        {
                            old.discard(cx);
                        }
                    }
                    continue;
                }
            };
            if Some(r) == detail {
                self.staged.stage_detail((r, image));
                continue;
            }
            let raster = Raster::new(image);
            if r.preview {
                self.loading_marks.remove(&r.page);
                if let Some(old) = self.thumbs.insert(r.page, raster) {
                    old.discard(cx);
                }
            } else if r == main {
                self.staged.stage_main((r, raster));
            } else {
                self.loading_marks.remove(&r.page);
                if let Some((_, old)) = self.neighbors.insert(r.page, (r, raster)) {
                    old.discard(cx);
                }
            }
        }
        if !self.staged.has_main()
            && self.neighbors.get(&page).is_some_and(|(r, _)| *r == main)
            && let Some(raster) = self.neighbors.remove(&page)
        {
            self.staged.stage_main(raster);
        }
        self.present_rasters(detail, &neighbors, cx);
        // Discard failures from previous pages and zoom levels. Keep current
        // failures so a malformed page does not trigger a render loop.
        self.work.retain_failures(|r| {
            r == main
                || Some(r) == detail
                || r == text
                || neighbors.contains(&r)
                || (r.preview && is_thumbnail(r.page))
        });
        let keep_active_fallback = density > 0. && !self.main_ready(page);
        self.neighbors.retain(|n, (_, raster)| {
            if neighbors.iter().any(|r| r.page == *n) || (*n == page && keep_active_fallback) {
                true
            } else {
                raster.discard(cx);
                false
            }
        });
        self.thumbs.retain(|n, thumb| {
            if is_thumbnail(*n) {
                true
            } else {
                thumb.discard(cx);
                false
            }
        });
        let mut queue = vec![];
        if density > 0. {
            if !self.staged.has_main() && self.page.as_ref().is_none_or(|(r, _)| *r != main) {
                queue.push(main);
            }
            if let Some(request) = detail
                && !self.staged.has_detail()
                && self.detail.page.as_ref().is_none_or(|(r, _)| *r != request)
            {
                queue.push(request);
            }
            if self.text.as_ref().is_none_or(|(n, _)| *n != page) {
                queue.push(text);
            }
        }
        queue.extend(neighbors.into_iter().filter(|request| {
            !self
                .neighbors
                .get(&request.page)
                .is_some_and(|(r, _)| r == request)
                && !self.page.as_ref().is_some_and(|(r, _)| r == request)
        }));
        for n in thumbs.clone().chain(
            export_thumbs
                .iter()
                .copied()
                .filter(|n| !thumbs.contains(n)),
        ) {
            if self.thumbs.get(&n).is_some_and(Raster::is_current) {
                continue;
            }
            if let Some(p) = doc.info.pages.get(n) {
                queue.push(RenderRequest {
                    page: n,
                    kind: RequestKind::Bgra,
                    scale: 320. / p.height.max(p.width).max(1.),
                    preview: true,
                    tag: self.generation,
                    ..Default::default()
                });
            }
        }
        queue.retain(|r| !self.work.failed(*r));
        if let Some(queue) = self.work.update_queue(queue) {
            doc.set_render_queue(queue);
        }
        if !self.work.queued().is_empty() {
            window.request_animation_frame();
        }
    }

    fn present_rasters(
        &mut self,
        detail: Option<RenderRequest>,
        neighbors: &[RenderRequest],
        cx: &mut App,
    ) {
        // Present a revision's full page and sharp tile together. Either can
        // finish first, and showing only the new full page would flash blurry.
        let waiting_for_detail = detail.is_some_and(|request| {
            !self.staged.has_detail()
                && !self.work.failed(request)
                && self.page.as_ref().is_some_and(|(shown, raster)| {
                    !raster.is_current()
                        && self
                            .detail
                            .page
                            .as_ref()
                            .is_some_and(|(tile, _)| same_page_revision(*shown, *tile))
                })
        });
        if !waiting_for_detail && let Some((request, raster)) = self.staged.take_main() {
            self.work.clear_active_error();
            self.loading_marks.remove(&request.page);
            if let Some((previous, old)) = self.page.replace((request, raster)) {
                if neighbors.iter().any(|r| r.page == previous.page)
                    && !self.neighbors.contains_key(&previous.page)
                {
                    self.neighbors.insert(previous.page, (previous, old));
                } else {
                    old.discard(cx);
                }
            }
        }

        let matches_shown = |r: RenderRequest| {
            self.page
                .as_ref()
                .is_some_and(|(shown, _)| same_page_revision(r, *shown))
        };
        if let Some(tile) = self.staged.take_detail_if(matches_shown) {
            self.detail.set_page(Some(tile), cx);
        } else if self
            .detail
            .page
            .as_ref()
            .is_some_and(|(r, _)| !matches_shown(*r))
        {
            self.detail.set_page(None, cx);
        }
    }

    pub fn main_ready(&self, page: usize) -> bool {
        self.page
            .as_ref()
            .is_some_and(|(r, image)| r.page == page && image.is_current())
    }

    pub fn error(&self) -> Option<&str> {
        self.work.error()
    }

    pub fn previous_page(&self, target: usize) -> Option<(usize, Arc<RenderImage>)> {
        let (request, raster) = self.page.as_ref()?;
        (request.page != target && self.work.error().is_none())
            .then(|| (request.page, raster.image.clone()))
    }

    pub fn image(&self, n: usize, large: bool) -> Option<Arc<RenderImage>> {
        self.raster(n, large).map(|raster| raster.image.clone())
    }

    fn raster(&self, n: usize, large: bool) -> Option<&Raster> {
        if large
            && let Some((r, image)) = &self.page
            && n == r.page
        {
            return Some(image);
        }
        if large && let Some((_, raster)) = self.neighbors.get(&n) {
            return Some(raster);
        }
        self.thumbs.get(&n)
    }

    pub fn text(&self, n: usize) -> Option<&PageText> {
        self.text
            .as_ref()
            .filter(|(page, _)| *page == n)
            .map(|(_, text)| text.as_ref())
    }
}

#[cfg(test)]
mod tests;
