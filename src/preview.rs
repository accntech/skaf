//! GPUI displays textures from the engine's asynchronous, cancellable render pool.
use super::*;
mod detail;
use baya_pdf_engine::Style;
use baya_pdf_engine::render::{RenderRequest, RequestKind};
pub(crate) use detail::PageView;
use std::cell::RefCell;

type HighlightFactor = [u16; 3];

fn same_page_revision(a: RenderRequest, b: RenderRequest) -> bool {
    a.page == b.page && a.tag == b.tag
}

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
    scrollbar_backdrop: RefCell<Option<Arc<RenderImage>>>,
    stale: bool,
    pending: Vec<canvas::Mark>,
}

#[derive(Default)]
pub(super) struct Preview {
    detail: detail::Detail,
    thumbs: HashMap<usize, Raster>,
    neighbors: HashMap<usize, (RenderRequest, Raster)>,
    page: Option<(RenderRequest, Raster)>,
    next_page: Option<(RenderRequest, Raster)>,
    next_detail: Option<(RenderRequest, Arc<RenderImage>)>,
    loading_marks: HashMap<usize, Vec<canvas::Mark>>,
    pub text: Option<(usize, Arc<PageText>)>,
    error: Option<(RenderRequest, String)>,
    failed: Vec<RenderRequest>,
    queued: Vec<RenderRequest>,
    generation: u64,
}

/// Keep only the last painted page and thumbnails for recent tabs. The renderer,
/// GPU textures, temporary overlays and in-flight work still go away on switch.
struct TabSnapshot {
    id: DocId,
    revision: u64,
    request: RenderRequest,
    image: Arc<RenderImage>,
    thumbs: HashMap<usize, Arc<RenderImage>>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct TabPreviews {
    recent: std::collections::VecDeque<TabSnapshot>,
}

impl TabPreviews {
    pub(super) fn remove(&mut self, id: DocId) {
        self.take(id);
    }

    fn take(&mut self, id: DocId) -> Option<TabSnapshot> {
        let index = self.recent.iter().position(|tab| tab.id == id)?;
        self.recent.remove(index)
    }

    fn save(&mut self, doc: &Document, page: usize, preview: &Preview) {
        let Some((request, raster)) = &preview.page else {
            return;
        };
        if request.page != page || raster.stale {
            return;
        }
        let thumbs: HashMap<_, _> = preview
            .thumbs
            .iter()
            .filter(|(_, thumb)| !thumb.stale)
            .map(|(&page, thumb)| (page, thumb.image.clone()))
            .collect();
        let bytes = std::iter::once(&raster.image)
            .chain(thumbs.values())
            .map(|image| image.as_bytes(0).expect("single-frame PDF raster").len())
            .sum::<usize>();
        const BUDGET: usize = 64 * 1024 * 1024;
        if bytes > BUDGET {
            return;
        }
        let mut total = bytes;
        self.recent.retain(|tab| {
            total += tab.bytes;
            total <= BUDGET
        });
        self.recent.push_front(TabSnapshot {
            id: doc.id,
            revision: doc.edit_generation(),
            request: *request,
            image: raster.image.clone(),
            thumbs,
            bytes,
        });
    }
}

impl Editor {
    pub(super) fn switch_preview(&mut self, next: Option<DocId>, cx: &mut App) {
        // Take the destination first so a large outgoing page cannot evict it.
        let saved = next.and_then(|id| self.tab_previews.take(id));
        let page = self.page();
        if let Some(doc) = self.active.and_then(|id| self.session.get(id)) {
            self.tab_previews.save(doc, page, &self.preview);
        }
        self.preview.clear(cx);
        if let Some(mut tab) = saved
            && let Some(doc) = self.session.get(tab.id)
            && doc.edit_generation() == tab.revision
            && self
                .tabs
                .get(&tab.id)
                .is_some_and(|view| view.page == tab.request.page)
        {
            tab.request.tag = self.preview.generation;
            self.preview.page = Some((tab.request, Raster::new(tab.image)));
            self.preview.thumbs = tab
                .thumbs
                .into_iter()
                .map(|(page, image)| (page, Raster::new(image)))
                .collect();
        }
    }
}

pub(super) struct RenderScope {
    pub thumbs: Range<usize>,
    pub neighbors: Vec<(usize, f32)>,
}

fn screen_request(page: usize, density: f32, width: f32, height: f32, tag: u64) -> RenderRequest {
    let scale = density
        .min(4050. / width.max(height))
        .min((12_000_000. / (width * height)).sqrt())
        .max(0.001);
    RenderRequest {
        page,
        scale,
        tag,
        ..Default::default()
    }
}

impl Raster {
    fn new(image: Arc<RenderImage>) -> Self {
        Self {
            image,
            highlights: Default::default(),
            scrollbar_backdrop: Default::default(),
            stale: false,
            pending: Vec::new(),
        }
    }

    fn discard(&self, cx: &mut App) {
        let image = self.image.clone();
        let scrollbar_backdrop = self.scrollbar_backdrop.take();
        let highlights: Vec<_> = self
            .highlights
            .borrow_mut()
            .drain()
            .map(|(_, image)| image)
            .collect();
        cx.defer(move |cx| {
            cx.drop_image(image, None);
            if let Some(backdrop) = scrollbar_backdrop {
                cx.drop_image(backdrop, None);
            }
            for highlight in highlights {
                cx.drop_image(highlight, None);
            }
        });
    }

    fn scrollbar_backdrop(&self) -> Arc<RenderImage> {
        self.scrollbar_backdrop
            .borrow_mut()
            .get_or_insert_with(|| {
                let size = self.image.size(0);
                let (width, height): (u32, u32) = (size.width.into(), size.height.into());
                let pixels = self.image.as_bytes(0).expect("single-frame PDF raster");
                let source =
                    image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, pixels)
                        .expect("unchanged PDF raster dimensions");
                // Bound the work even on a high-resolution page. Scrolling reuses this texture.
                let longest = width.max(height);
                let limit = longest.min(512);
                let w = (width * limit / longest).max(1);
                let h = (height * limit / longest).max(1);
                let reduced = image::RgbaImage::from_fn(w, h, |x, y| {
                    *source.get_pixel(x * width / w, y * height / h)
                });
                let blurred = image::imageops::fast_blur(&reduced, 1.5);
                Arc::new(RenderImage::new([image::Frame::new(blurred)]))
            })
            .clone()
    }

    // PDF highlights use Multiply. Tint the raster once per style and clip
    // that texture to the selected lines as the pointer moves.
    fn highlighted(&self, factor: HighlightFactor) -> Arc<RenderImage> {
        self.highlights
            .borrow_mut()
            .entry(factor)
            .or_insert_with(|| {
                let size = self.image.size(0);
                let mut bgra = self
                    .image
                    .as_bytes(0)
                    .expect("single-frame PDF raster")
                    .to_vec();
                let scale = u32::from(u16::MAX);
                let [blue, green, red] = factor.map(u32::from);
                for [b, g, r, _] in bgra.as_chunks_mut::<4>().0 {
                    *b = ((u32::from(*b) * blue + scale / 2) / scale) as u8;
                    *g = ((u32::from(*g) * green + scale / 2) / scale) as u8;
                    *r = ((u32::from(*r) * red + scale / 2) / scale) as u8;
                }
                let buf = image::RgbaImage::from_raw(size.width.into(), size.height.into(), bgra)
                    .expect("unchanged PDF raster dimensions");
                Arc::new(RenderImage::new([image::Frame::new(buf)]))
            })
            .clone()
    }
}

impl Preview {
    pub fn highlight(&self, page: usize, style: &Style) -> Option<Arc<RenderImage>> {
        let factor = highlight_factor(style);
        if factor == [u16::MAX; 3] {
            return None;
        }
        self.raster(page, true)
            .map(|raster| raster.highlighted(factor))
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
                        .pending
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
        self.next_page = None;
        self.next_detail = None;
        self.queued.clear();
        self.failed.clear();
        self.error = None;
    }

    /// Page edits and history can change text and remove marks. Keep the
    /// current pixels visible until each replacement is ready to paint.
    pub fn invalidate(&mut self) {
        self.refresh_rasters(false);
    }

    /// Keep pending marks visible while the saved revision renders them.
    pub(super) fn refresh_after_save(&mut self) {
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
            raster.stale = true;
            if !preserve_marks {
                raster.pending.clear();
            }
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
        let raster = Raster {
            stale: true,
            ..Raster::new(image)
        };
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
            raster.stale = true;
            raster.pending.extend(mark.clone());
        }
    }

    pub fn pending(&self, page: usize) -> &[canvas::Mark] {
        self.raster(page, true)
            .map(|raster| &raster.pending)
            .or_else(|| self.loading_marks.get(&page))
            .map_or(&[], Vec::as_slice)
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
                thumb.stale = true;
                thumb.pending.clear();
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
        let RenderScope { thumbs, neighbors } = scope;
        let neighbors = neighbors
            .into_iter()
            .map(|(page, density)| {
                let info = &doc.info.pages[page];
                screen_request(page, density, info.width, info.height, self.generation)
            })
            .collect::<Vec<_>>();
        if self.error.as_ref().is_some_and(|(r, _)| *r != main) {
            self.error = None;
        }
        if self.error.is_none() {
            // A background failure gets one retry when the sheet becomes active.
            self.failed.retain(|r| *r != main);
        }
        let detail = self.detail.update(doc, main, view, draft, cx);
        self.next_page.take_if(|(r, _)| *r != main || density <= 0.);
        self.next_detail.take_if(|(r, _)| Some(*r) != detail);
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
                || (r.preview && !thumbs.contains(&r.page))
            {
                continue;
            } else {
                content::raster(out.width, out.height, out.rgba.to_vec())
                    .map_err(|err| err.to_string())
            };
            let image = match raster {
                Ok(image) => image,
                Err(err) => {
                    if r == main {
                        self.error = Some((r, err));
                        if let Some((_, old)) = self
                            .page
                            .take_if(|(req, image)| req.page == page && image.stale)
                        {
                            old.discard(cx);
                        }
                    } else if r.preview
                        && let Some(old) = self.thumbs.remove(&r.page)
                    {
                        old.discard(cx);
                    }
                    if !self.failed.contains(&r) {
                        self.failed.push(r);
                    }
                    continue;
                }
            };
            if Some(r) == detail {
                self.next_detail = Some((r, image));
                continue;
            }
            let raster = Raster::new(image);
            if r.preview {
                self.loading_marks.remove(&r.page);
                if let Some(old) = self.thumbs.insert(r.page, raster) {
                    old.discard(cx);
                }
            } else if r == main {
                self.next_page = Some((r, raster));
            } else {
                self.loading_marks.remove(&r.page);
                if let Some((_, old)) = self.neighbors.insert(r.page, (r, raster)) {
                    old.discard(cx);
                }
            }
        }
        if self.next_page.is_none() && self.neighbors.get(&page).is_some_and(|(r, _)| *r == main) {
            self.next_page = self.neighbors.remove(&page);
        }
        self.present_rasters(detail, &neighbors, cx);
        // Discard failures from previous pages and zoom levels. Keep current
        // failures so a malformed page does not trigger a render loop.
        self.failed.retain(|r| {
            *r == main
                || Some(*r) == detail
                || *r == text
                || neighbors.contains(r)
                || (r.preview && thumbs.contains(&r.page))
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
            if thumbs.contains(n) {
                true
            } else {
                thumb.discard(cx);
                false
            }
        });
        let mut queue = vec![];
        if density > 0. {
            if self.next_page.is_none() && self.page.as_ref().is_none_or(|(r, _)| *r != main) {
                queue.push(main);
            }
            if let Some(request) = detail
                && self.next_detail.is_none()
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
        for n in thumbs {
            if self.thumbs.get(&n).is_some_and(|thumb| !thumb.stale) {
                continue;
            }
            if let Some(p) = doc.info.pages.get(n) {
                queue.push(RenderRequest {
                    page: n,
                    scale: 320. / p.height.max(p.width).max(1.),
                    preview: true,
                    tag: self.generation,
                    ..Default::default()
                });
            }
        }
        queue.retain(|r| !self.failed.contains(r));
        if queue != self.queued {
            self.queued = queue.clone();
            doc.set_render_queue(queue);
        }
        if !self.queued.is_empty() {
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
            self.next_detail.is_none()
                && !self.failed.contains(&request)
                && self.page.as_ref().is_some_and(|(shown, raster)| {
                    raster.stale
                        && self
                            .detail
                            .page
                            .as_ref()
                            .is_some_and(|(tile, _)| same_page_revision(*shown, *tile))
                })
        });
        if !waiting_for_detail && let Some((request, raster)) = self.next_page.take() {
            self.error = None;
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
        if let Some(tile) = self.next_detail.take_if(|(r, _)| matches_shown(*r)) {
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
            .is_some_and(|(r, image)| r.page == page && !image.stale)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_ref().map(|(_, error)| error.as_str())
    }

    pub fn previous_page(&self, target: usize) -> Option<(usize, Arc<RenderImage>)> {
        let (request, raster) = self.page.as_ref()?;
        (request.page != target && self.error.is_none())
            .then(|| (request.page, raster.image.clone()))
    }

    pub fn image(&self, n: usize, large: bool) -> Option<Arc<RenderImage>> {
        self.raster(n, large).map(|raster| raster.image.clone())
    }

    pub fn scrollbar_backdrop(&self, n: usize) -> Option<Arc<RenderImage>> {
        self.raster(n, true).map(Raster::scrollbar_backdrop)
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
mod tests {
    use super::{
        Arc, Command, Context, Duration, Editor, Entity, HashMap, Instant, PageText, Preferences,
        Preview, Raster, Rc, RenderImage, RenderRequest, Root, Style, Tool, canvas,
        highlight_factor,
    };
    use gpui::{
        AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size,
    };
    use std::collections::BTreeSet;

    fn pixels() -> Raster {
        Raster::new(Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(2, 2),
        )])))
    }

    #[test]
    fn scrollbar_backdrop_softens_page_edges_and_reuses_the_texture() {
        let mut raster = pixels();
        let edge = image::RgbaImage::from_fn(32, 16, |x, _| {
            let shade = if x < 16 { 0 } else { 255 };
            image::Rgba([shade, shade, shade, 255])
        });
        raster.image = Arc::new(RenderImage::new([image::Frame::new(edge)]));

        let backdrop = raster.scrollbar_backdrop();
        let pixels = backdrop.as_bytes(0).unwrap();
        assert_eq!(pixels[0], 0);
        assert!((1..255).contains(&pixels[15 * 4]));
        assert_eq!(pixels[31 * 4], 255);
        assert!(Arc::ptr_eq(&backdrop, &raster.scrollbar_backdrop()));
    }

    fn stroke() -> canvas::Mark {
        canvas::Mark::Path(Rc::from([[12., 24.], [30., 40.]]), Style::default())
    }

    #[test]
    fn marker_preserves_dark_text_and_reuses_the_tinted_pixels() {
        let mut raster = pixels();
        let line =
            image::RgbaImage::from_raw(2, 1, vec![255, 255, 255, 255, 80, 59, 18, 255]).unwrap();
        raster.image = Arc::new(RenderImage::new([image::Frame::new(line)]));
        let style = Style {
            color: [1., 0.94, 0.],
            ..Style::default()
        };
        let factor = highlight_factor(&style);
        let tinted = raster.highlighted(factor);
        assert_eq!(
            tinted.as_bytes(0).unwrap(),
            &[0, 240, 255, 255, 0, 55, 18, 255]
        );
        assert!(Arc::ptr_eq(&tinted, &raster.highlighted(factor)));
        let blue = Style {
            color: [0., 0.5, 1.],
            opacity: 0.5,
            ..Style::default()
        };
        let blue = raster.highlighted(highlight_factor(&blue));
        assert_eq!(
            blue.as_bytes(0).unwrap(),
            &[255, 191, 128, 255, 80, 44, 9, 255]
        );
        assert_eq!(&raster.image.as_bytes(0).unwrap()[..4], &[255; 4]);
    }

    #[test]
    fn rapid_marks_stay_with_their_own_raster_until_replaced() {
        let mut preview = Preview {
            page: Some((RenderRequest::default(), pixels())),
            thumbs: HashMap::from([(0, pixels()), (1, pixels())]),
            text: Some((0, Arc::new(PageText::default()))),
            ..Preview::default()
        };
        let original = preview.image(0, true).unwrap();
        let thumb = preview.image(0, false).unwrap();
        preview.annotated(0, Some(stroke()));
        preview.annotated(
            0,
            Some(canvas::Mark::text(
                Tool::Highlight,
                Rc::from([[4., 6., 80., 16.]]),
                Style::default(),
            )),
        );
        assert_eq!(preview.generation, 2);
        assert!(Arc::ptr_eq(&original, &preview.image(0, true).unwrap()));
        assert!(Arc::ptr_eq(&thumb, &preview.image(0, false).unwrap()));
        assert!(preview.text(0).is_some());
        assert_eq!(preview.pending(0).len(), 2);
        assert!(preview.thumbs[&0].stale);
        assert!(!preview.thumbs[&1].stale);
        assert!(preview.pending(1).is_empty());

        // The grid may finish its thumbnail first. Returning to the main
        // image must still show both edits, with no double application.
        preview.thumbs.insert(0, pixels());
        assert_eq!(preview.pending(0).len(), 2);
        preview.page = Some((
            RenderRequest {
                tag: 2,
                ..Default::default()
            },
            pixels(),
        ));
        assert!(preview.pending(0).is_empty());
        assert!(!Arc::ptr_eq(&original, &preview.image(0, true).unwrap()));
    }

    #[test]
    fn early_strokes_remain_visible_while_the_first_image_loads() {
        let mut preview = Preview::default();
        preview.annotated(2, Some(stroke()));
        preview.annotated(2, Some(stroke()));
        assert_eq!(preview.pending(2).len(), 2);
        assert!(preview.pending(1).is_empty());
        preview.thumbs.insert(2, pixels());
        assert!(preview.pending(2).is_empty());
    }

    #[test]
    fn a_fallback_thumbnail_retains_only_its_own_marks() {
        let mut preview = Preview {
            page: Some((RenderRequest::default(), pixels())),
            thumbs: HashMap::from([(1, pixels())]),
            ..Preview::default()
        };
        preview.annotated(1, Some(stroke()));
        assert_eq!(preview.pending(1).len(), 1);
        assert!(preview.pending(0).is_empty());
        preview.page = Some((
            RenderRequest {
                page: 1,
                tag: 1,
                ..Default::default()
            },
            pixels(),
        ));
        assert!(preview.pending(1).is_empty());
        preview.page = None;
        assert_eq!(preview.pending(1).len(), 1);
        preview.thumbs.insert(1, pixels());
        assert!(preview.pending(1).is_empty());
    }

    fn add_stroke(editor: &mut Editor, cx: &mut Context<Editor>) {
        editor
            .annotate(
                baya_pdf_engine::Shape::Ink {
                    strokes: vec![vec![[12., 24.], [30., 40.]]],
                },
                String::new(),
                Some(stroke()),
                cx,
            )
            .unwrap();
    }

    fn open_editor(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1000.), px(800.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        (
            editor.unwrap(),
            VisualTestContext::from_window(window.into(), cx),
        )
    }

    #[gpui::test]
    fn clicking_the_active_tab_keeps_the_page_and_tool(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        let image = view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Mode(Tool::Pan), w, cx));
            let deadline = Instant::now() + Duration::from_secs(10);
            while !editor.read(cx).preview.main_ready(0) {
                assert!(Instant::now() < deadline, "first page did not render");
                w.draw(cx).clear(cx);
                std::thread::yield_now();
            }
            let e = editor.read(cx);
            e.preview.image(0, true).unwrap()
        });
        let tab = view.debug_bounds("active-tab").unwrap();
        view.simulate_click(tab.center(), Modifiers::default());
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_eq!(e.tool, Tool::Pan);
            assert!(Arc::ptr_eq(&image, &e.preview.image(0, true).unwrap()));
        });
    }

    #[gpui::test]
    fn selecting_the_pdf_under_combine_reveals_its_existing_preview(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let id = e.active.unwrap();
                e.preview.page = Some((RenderRequest::default(), pixels()));
                let image = e.preview.image(0, true).unwrap();
                e.dispatch(Command::Pick(crate::Pick::Combine), w, cx);
                assert!(e.combine_open());
                e.dispatch(Command::Switch(id), w, cx);
                assert!(!e.combine_open());
                assert!(Arc::ptr_eq(&image, &e.preview.image(0, true).unwrap()));
            });
        });
    }

    #[gpui::test]
    fn returning_to_a_tab_reuses_only_its_unchanged_page_and_thumbnails(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let first = e.active.unwrap();
                let second = e
                    .session
                    .open_new("Second.pdf", Arc::new(crate::GUIDE.to_vec()))
                    .unwrap();
                e.preview.page = Some((RenderRequest::default(), pixels()));
                e.preview.thumbs.insert(0, pixels());
                let image = e.preview.image(0, true).unwrap();
                let thumb = e.preview.image(0, false).unwrap();

                e.dispatch(Command::Switch(second), w, cx);
                assert!(e.preview.image(0, true).is_none());
                e.preview.page = Some((RenderRequest::default(), pixels()));
                let other = e.preview.image(0, true).unwrap();
                e.dispatch(Command::Switch(first), w, cx);
                assert!(Arc::ptr_eq(&image, &e.preview.image(0, true).unwrap()));
                assert!(Arc::ptr_eq(&thumb, &e.preview.image(0, false).unwrap()));

                e.dispatch(Command::Switch(second), w, cx);
                assert!(Arc::ptr_eq(&other, &e.preview.image(0, true).unwrap()));
                e.session
                    .apply(first, crate::Edit::DeletePages { pages: vec![0] })
                    .unwrap();
                e.dispatch(Command::Switch(first), w, cx);
                assert!(e.preview.image(0, true).is_none());
                assert!(e.preview.image(0, false).is_none());
            });
        });
    }

    #[gpui::test]
    fn continuous_scrolling_reuses_neighbor_rasters_on_page_turn(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::ToggleFocusMode, w, cx);
                e.dispatch(Command::ToggleContinuous, w, cx);
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                w.draw(cx).clear(cx);
                let preview = &editor.read(cx).preview;
                if preview.main_ready(0) && preview.neighbors.contains_key(&1) {
                    break;
                }
                assert!(Instant::now() < deadline, "nearby pages did not render");
                std::thread::yield_now();
            }

            let first = editor.read(cx).preview.image(0, true).unwrap();
            let second = editor.read(cx).preview.image(1, true).unwrap();
            editor.update(cx, |e, cx| e.dispatch(Command::Next(1), w, cx));
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_eq!(e.page(), 1);
            assert!(e.preview.main_ready(1));
            assert!(Arc::ptr_eq(&first, &e.preview.image(0, true).unwrap()));
            assert!(Arc::ptr_eq(&second, &e.preview.image(1, true).unwrap()));
        });
    }

    #[gpui::test]
    fn rapid_page_turns_hold_the_last_painted_sheet_until_the_destination_is_ready(
        cx: &mut TestAppContext,
    ) {
        let (editor, mut view) = open_editor(cx);
        let previous = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.left = false;
                e.dispatch(Command::Actual, w, cx);
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            while !editor.read(cx).preview.main_ready(0) {
                assert!(Instant::now() < deadline, "first page did not render");
                w.draw(cx).clear(cx);
                std::thread::yield_now();
            }
            editor.update(cx, |e, _| {
                e.canvas_scroll.set_offset(point(px(0.), px(-100.)))
            });
            w.draw(cx).clear(cx);
            editor.read(cx).page_bounds.get()
        });
        for page in [1, 2] {
            view.update(|w, cx| {
                editor.update(cx, |e, cx| e.dispatch(Command::Jump(page), w, cx));
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                assert_eq!(e.page(), page);
                assert!(e.preview.image(page, true).is_none());
            });
            assert_eq!(view.debug_bounds("page-backdrop"), Some(previous));
        }
        view.update(|w, cx| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !editor.read(cx).preview.main_ready(2) {
                assert!(Instant::now() < deadline, "destination page did not render");
                w.draw(cx).clear(cx);
                std::thread::yield_now();
            }
        });
        assert!(view.debug_bounds("page-backdrop").is_none());
    }

    #[gpui::test]
    fn annotation_commit_preserves_scroll_but_switch_discards_the_old_page(
        cx: &mut TestAppContext,
    ) {
        let (editor, mut view) = open_editor(cx);
        view.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                let offset = point(px(-10.), px(-120.));
                editor.canvas_scroll.set_offset(offset);
                editor.preview.page = Some((RenderRequest::default(), pixels()));
                let pixels = editor.preview.image(0, true).unwrap();
                add_stroke(editor, cx);
                assert!(editor.dirty());
                assert_eq!(editor.canvas_scroll.offset(), offset);
                assert_eq!(editor.preview.pending(0).len(), 1);
                assert!(Arc::ptr_eq(
                    &pixels,
                    &editor.preview.image(0, true).unwrap()
                ));
                editor.switch(None, cx);
                assert!(editor.preview.pending(0).is_empty());
                assert!(editor.preview.image(0, true).is_none());
            })
        });
    }

    #[gpui::test]
    fn deleting_a_component_keeps_the_current_raster_until_it_rerenders(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let offset = point(px(-10.), px(-120.));
                e.canvas_scroll.set_offset(offset);
                e.preview.page = Some((RenderRequest::default(), pixels()));
                let before = e.preview.image(0, true).unwrap();
                add_stroke(e, cx);
                let index = e
                    .doc()
                    .unwrap()
                    .info
                    .annotations
                    .iter()
                    .filter(|annotation| annotation.page == 0)
                    .map(|annotation| annotation.index)
                    .max()
                    .unwrap();
                e.dispatch(Command::DeleteComponent(0, index), w, cx);
                assert!(Arc::ptr_eq(&before, &e.preview.image(0, true).unwrap()));
                assert_eq!(e.canvas_scroll.offset(), offset);
                assert!(!e.preview.main_ready(0));
                assert!(e.preview.pending(0).is_empty());
            });
        });
    }

    #[gpui::test]
    fn save_keeps_the_page_thumbnail_and_pending_ink_visible(cx: &mut TestAppContext) {
        use baya_pdf_engine::render::Tile;

        let (editor, mut view) = open_editor(cx);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Preview.pdf");
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let id = e.active.unwrap();
                crate::document::save(&mut e.session, id, &path).unwrap();

                let request = RenderRequest {
                    tag: e.preview.generation,
                    ..Default::default()
                };
                let tile = RenderRequest {
                    tile: Some(Tile {
                        x: 0,
                        y: 0,
                        w: 2,
                        h: 2,
                    }),
                    scale: 6.,
                    ..request
                };
                e.preview.page = Some((request, pixels()));
                e.preview.thumbs.insert(0, pixels());
                e.preview.detail.set_page(Some((tile, pixels().image)), cx);
                let main = e.preview.image(0, true).unwrap();
                let thumb = e.preview.image(0, false).unwrap();
                let detail = e.preview.detail.page.as_ref().unwrap().1.clone();
                add_stroke(e, cx);
                assert!(e.dirty());

                let generation = e.preview.generation;
                e.dispatch(Command::Save(false), w, cx);

                assert!(!e.dirty());
                let preview = &e.preview;
                assert_ne!(preview.generation, generation);
                assert!(Arc::ptr_eq(&main, &preview.image(0, true).unwrap()));
                assert!(Arc::ptr_eq(&thumb, &preview.image(0, false).unwrap()));
                assert!(Arc::ptr_eq(
                    &detail,
                    &preview.detail.page.as_ref().unwrap().1
                ));
                assert_eq!(preview.pending(0).len(), 1);
                assert_eq!(preview.thumbs[&0].pending.len(), 1);
                assert!(!preview.main_ready(0));
                assert!(preview.thumbs[&0].stale);
            });
        });
    }

    #[gpui::test]
    fn zoomed_history_swaps_the_page_and_detail_together(cx: &mut TestAppContext) {
        use baya_pdf_engine::render::Tile;

        cx.update(|cx| {
            let main = RenderRequest::default();
            let detail = RenderRequest {
                tile: Some(Tile {
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                }),
                scale: 6.,
                ..main
            };
            for main_finishes_first in [true, false] {
                let old_page = pixels();
                let old_image = old_page.image.clone();
                let old_detail = pixels().image;
                let mut preview = Preview {
                    page: Some((main, old_page)),
                    ..Default::default()
                };
                preview
                    .detail
                    .set_page(Some((detail, old_detail.clone())), cx);
                preview.invalidate();
                let main = RenderRequest {
                    tag: preview.generation,
                    ..main
                };
                let detail = RenderRequest {
                    tag: preview.generation,
                    ..detail
                };
                let mut new_page = Some((main, pixels()));
                let mut new_detail = Some((detail, pixels().image));

                if main_finishes_first {
                    preview.next_page = new_page.take();
                } else {
                    preview.next_detail = new_detail.take();
                }
                preview.present_rasters(Some(detail), &[], cx);
                assert!(Arc::ptr_eq(&old_image, &preview.image(0, true).unwrap()));
                assert!(Arc::ptr_eq(
                    &old_detail,
                    &preview.detail.page.as_ref().unwrap().1
                ));
                assert_eq!(preview.detail_layers(0, 6.).count(), 1);

                preview.next_page = preview.next_page.take().or(new_page);
                preview.next_detail = preview.next_detail.take().or(new_detail);
                preview.present_rasters(Some(detail), &[], cx);
                assert!(preview.main_ready(0));
                assert_eq!(preview.page.as_ref().unwrap().0, main);
                assert_eq!(preview.detail.page.as_ref().unwrap().0, detail);
                assert_eq!(preview.detail_layers(0, 6.).count(), 1);
            }

            let mut preview = Preview {
                page: Some((main, pixels())),
                ..Default::default()
            };
            preview.detail.set_page(Some((detail, pixels().image)), cx);
            preview.invalidate();
            let main = RenderRequest {
                tag: preview.generation,
                ..main
            };
            let detail = RenderRequest {
                tag: preview.generation,
                ..detail
            };
            preview.next_page = Some((main, pixels()));
            preview.failed.push(detail);
            preview.present_rasters(Some(detail), &[], cx);
            assert!(preview.main_ready(0));
            assert!(preview.detail.page.is_none());
        });
    }

    #[gpui::test]
    fn undo_and_redo_keep_the_page_visible_until_the_latest_render(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        let offset = point(px(-10.), px(-120.));
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Zoom(6.), w, cx);
                e.canvas_scroll.set_offset(offset);
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                w.draw(cx).clear(cx);
                let preview = &editor.read(cx).preview;
                if preview.queued.is_empty() && preview.detail_layers(0, 6.).count() == 1 {
                    break;
                }
                assert!(Instant::now() < deadline, "zoomed page did not render");
                std::thread::yield_now();
            }
            let main = editor.read(cx).preview.image(0, true).unwrap();
            let thumb = editor.read(cx).preview.image(1, false).unwrap();
            editor.update(cx, add_stroke);
            // Redo while the undo render is still in flight.
            for cmd in [Command::Undo, Command::Redo] {
                editor.update(cx, |e, cx| e.dispatch(cmd, w, cx));
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                let preview = &e.preview;
                assert!(Arc::ptr_eq(&main, &preview.image(0, true).unwrap()));
                assert!(Arc::ptr_eq(&thumb, &preview.image(1, false).unwrap()));
                assert_eq!(preview.detail_layers(0, 6.).count(), 1);
                assert_eq!(e.canvas_scroll.offset(), offset);
                assert!(!preview.main_ready(0));
                assert!(preview.pending(0).is_empty());
                assert!(preview.text(0).is_none());
                assert!(preview.queued.iter().any(|r| r.preview && r.page == 1));
                assert!(preview.queued.iter().all(|r| r.tag == preview.generation));
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while !editor.read(cx).preview.queued.is_empty() {
                assert!(Instant::now() < deadline, "page render did not finish");
                std::thread::yield_now();
                w.draw(cx).clear(cx);
                let preview = &editor.read(cx).preview;
                assert!(preview.image(0, true).is_some());
                assert_eq!(preview.detail_layers(0, 6.).count(), 1);
            }
            let preview = &editor.read(cx).preview;
            assert!(preview.main_ready(0));
            assert_eq!(preview.page.as_ref().unwrap().0.tag, preview.generation);
            assert!(!Arc::ptr_eq(&main, &preview.image(0, true).unwrap()));
            assert!(!Arc::ptr_eq(&thumb, &preview.image(1, false).unwrap()));
            assert!(preview.text(0).is_some());
        });
    }

    #[gpui::test]
    fn find_shows_progress_and_slides_in_the_latest_results(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Search, w, cx));
            w.draw(cx).clear(cx);
        });
        let controls = view.debug_bounds("next-find").unwrap();
        view.update(|w, cx| {
            cx.set_reduce_motion(false);
            editor.update(cx, |e, cx| e.find("Alpine".into(), true, cx));
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("find-spinner").is_some());
        assert!(view.debug_bounds("find-results").is_none());

        view.background_executor
            .advance_clock(Duration::from_millis(140));
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("find-spinner").is_none());
        let entering = view.debug_bounds("find-results").unwrap();
        assert_eq!(
            view.debug_bounds("next-find").unwrap().top(),
            controls.top()
        );

        view.background_executor
            .advance_clock(Duration::from_millis(200));
        view.update(|w, cx| w.draw(cx).clear(cx));
        let settled = view.debug_bounds("find-results").unwrap();
        let remaining_slide = entering.top() - settled.top();
        assert!(remaining_slide > px(0.) && remaining_slide <= px(10.));
        assert_eq!(view.debug_bounds("next-find"), Some(controls));
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Match(false), w, cx);
                assert_eq!(e.result, 1);
            });
            w.draw(cx).clear(cx);
        });
        assert_eq!(view.debug_bounds("find-results"), Some(settled));

        view.update(|w, cx| {
            cx.set_reduce_motion(true);
            editor.update(cx, |e, cx| {
                e.find("needle-never-in-the-sample".into(), true, cx);
                e.find("Alpine".into(), true, cx);
            });
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("find-spinner").is_some());
        view.background_executor
            .advance_clock(Duration::from_millis(140));
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("find-spinner").is_none());
        assert_eq!(view.debug_bounds("find-results"), Some(settled));

        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.find(String::new(), true, cx));
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("find-spinner").is_none());
        assert!(view.debug_bounds("find-results").is_none());
    }

    #[gpui::test]
    fn refreshing_search_after_undo_does_not_jump_to_the_first_match(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Jump(2), w, cx);
                e.panel = Some(super::Panel::Search);
                e.query = "Alpine".into();
                add_stroke(e, cx);
                e.dispatch(Command::Undo, w, cx);
                assert!(e.searching);
            });
        });
        view.background_executor
            .advance_clock(Duration::from_millis(200));
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(!e.searching);
            assert_eq!(e.results[0].0, 0);
            assert_eq!(e.page(), 2);
            assert_eq!(e.results[e.result].0, e.page());
        });
    }

    #[gpui::test]
    fn grid_drop_keeps_thumbnails_with_their_pages(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Grid, w, cx);
                editor.selection = BTreeSet::from([0, 2]);
            });
            w.draw(cx).clear(cx);
        });
        let start = view.debug_bounds("grid-page-0").unwrap().center();
        let end = view.debug_bounds("grid-page-1").unwrap().center();
        let modifiers = Modifiers::default();
        view.simulate_mouse_down(start, MouseButton::Left, modifiers);
        view.simulate_mouse_move(start + point(px(12.), px(0.)), MouseButton::Left, modifiers);
        view.simulate_mouse_move(end, MouseButton::Left, modifiers);
        let images = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.update(cx, |editor, _| {
                (0..3)
                    .map(|page| {
                        let thumb = pixels();
                        let image = thumb.image.clone();
                        editor.preview.thumbs.insert(page, thumb);
                        image
                    })
                    .collect::<Vec<_>>()
            })
        });
        view.simulate_mouse_up(end, MouseButton::Left, modifiers);
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert_eq!(editor.selection, BTreeSet::from([1, 2]));
            assert!(!cx.has_active_drag());
            assert!(editor.grid_reorder.is_none());
            for (new, old) in [1, 0, 2].into_iter().enumerate() {
                assert!(Arc::ptr_eq(
                    &images[old],
                    &editor.preview.image(new, false).unwrap()
                ));
            }
        });
    }

    #[gpui::test]
    fn history_does_not_reuse_pixels_from_a_reordered_page(cx: &mut TestAppContext) {
        let (editor, mut view) = open_editor(cx);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Move(1), w, cx);
                for cmd in [Command::Undo, Command::Redo] {
                    let page = editor.page();
                    editor.preview.page = Some((
                        RenderRequest {
                            page,
                            ..Default::default()
                        },
                        pixels(),
                    ));
                    editor.preview.thumbs.insert(page, pixels());
                    editor.dispatch(cmd, w, cx);
                    assert!(editor.preview.image(page, true).is_none());
                    assert!(editor.preview.image(page, false).is_none());
                }
            })
        });
    }
}
