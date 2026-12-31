//! Keep the immediately adjacent sheets warm without blocking the next scroll frame.
use super::*;
use skaf_docs::{
    doc::props::Rgb,
    layout::{DocLayout, display::SpellingException},
    proofing::{
        SpellingDisplayGeneration, spelling_display_exceptions, spelling_display_generation,
    },
    render,
};
use std::sync::Weak;

const LINK_BLUE: Rgb = Rgb(0x05, 0x63, 0xc1);
const MAX_RASTER_SIDE: f32 = 3600.;
const BAND_PIXELS: f32 = 1024.;

fn screen_options(markup: bool, marks: bool, comment_accent: Rgb) -> render::RenderOptions {
    let mut options = render::RenderOptions::default();
    options.display.markup = markup;
    options.display.comment_selector_color = Some(comment_accent);
    options.display.marks = marks;
    // Use the same eligibility as the browser action, including for imported links.
    options.display.link_color = Some(|url| links::web_address(url).ok().map(|_| LINK_BLUE));
    options
}

pub(super) fn comment_accent(cx: &App) -> Rgb {
    let [r, g, b, _] = u32::from(::ui::palette(cx).primary).to_be_bytes();
    Rgb(r, g, b)
}

pub(super) enum PaintMode<'a> {
    Normal,
    Scrolling,
    AppearanceChanged,
    Resizing,
    Preview(&'a WordDocument),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BandArea {
    Full,
    Strip { top: u32, bottom: u32 },
}

#[derive(Clone)]
pub(super) struct RasterBand {
    pub top: f32,
    pub bottom: f32,
    pub image: Arc<RenderImage>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    revision: u64,
    spelling_generation: SpellingDisplayGeneration,
    density: u32,
    header: bool,
    show_page_numbers: bool,
    autofill_fields: bool,
    active_autofill_field: Option<u64>,
    markup: bool,
    marks: bool,
    comment_accent: Rgb,
    area: BandArea,
}

impl Key {
    fn same_content(self, other: Self) -> bool {
        self.revision == other.revision
            && self.spelling_generation == other.spelling_generation
            && self.header == other.header
            && self.show_page_numbers == other.show_page_numbers
            && self.autofill_fields == other.autofill_fields
            && self.active_autofill_field == other.active_autofill_field
            && self.markup == other.markup
            && self.marks == other.marks
            && self.comment_accent == other.comment_accent
    }

    fn current(self, session: &WordSession) -> bool {
        session.rev() == self.revision
            && spelling_display_generation(session) == self.spelling_generation
    }

    fn render(
        self,
        doc: &WordDocument,
        sheet: &skaf_docs::layout::Page,
        spelling_exceptions: Arc<[SpellingException]>,
    ) -> Option<RasterBand> {
        let mut options = screen_options(self.markup, self.marks, self.comment_accent);
        options.display.spelling_exceptions = spelling_exceptions;
        options.display.autofill_fields = self.autofill_fields;
        options.display.active_autofill_field = self.active_autofill_field;
        options.display.dim_header = !self.header && !self.show_page_numbers;
        options.display.dim_body = self.header;
        options.glyphs.baseline_snap = true;
        let density = f32::from_bits(self.density);
        let (top, bottom, bitmap) = match self.area {
            BandArea::Full => (
                0.,
                sheet.h,
                render::render_page(doc, sheet, density, &options),
            ),
            BandArea::Strip { top, bottom } => {
                let top = f32::from_bits(top);
                let bottom = f32::from_bits(bottom);
                let area = skaf_docs::doc::geom::Rect {
                    x: 0.,
                    y: top,
                    w: sheet.w,
                    h: (bottom - top).max(1e-3),
                };
                let w = (sheet.w * density).round().max(1.) as u32;
                let h = ((bottom - top) * density).round().max(1.) as u32;
                (
                    top,
                    bottom,
                    render::render_area_to(doc, sheet, area, w, h, &options),
                )
            }
        };
        let image = ::ui::raster(bitmap.width(), bitmap.height(), bitmap.pixels).ok()?;
        Some(RasterBand { top, bottom, image })
    }
}

#[derive(Default)]
pub(super) struct Rasters {
    preview: Weak<DocLayout>,
    thumbnail_preview: Weak<DocLayout>,
    preview_thumbnails: BTreeMap<usize, page::CachedPage>,
    parked: Option<Instant>,
    thumbnails: Option<(ThumbRequest, Task<()>)>,
    ready: BTreeMap<(usize, usize), (Key, Option<RasterBand>)>,
    pending: BTreeMap<(usize, usize), (Key, Task<()>)>,
}

impl Rasters {
    pub fn image(&self, page: usize) -> Option<&Arc<RenderImage>> {
        let (key, band) = self.ready.get(&(page, 0))?;
        (key.area == BandArea::Full).then_some(&band.as_ref()?.image)
    }

    pub fn bands(&self, page: usize) -> Vec<&RasterBand> {
        self.ready
            .range((page, 0)..(page + 1, 0))
            .filter_map(|(_, (_, band))| band.as_ref())
            .collect()
    }

    pub fn retain(&mut self, keep: Range<usize>, cx: &mut App) {
        if keep.is_empty() {
            self.thumbnails = None;
        }
        self.pending.retain(|&(page, _), _| keep.contains(&page));
        self.ready.retain(|&(page, _), (_, band)| {
            if keep.contains(&page) {
                return true;
            }
            if let Some(band) = band.take() {
                let image = band.image;
                cx.defer(move |cx| cx.drop_image(image, None));
            }
            false
        });
    }

    fn retain_bands(&mut self, page: usize, keep: Range<usize>, cx: &mut App) {
        self.pending
            .retain(|&(p, b), _| p != page || keep.contains(&b));
        self.ready.retain(|&(p, b), (_, band)| {
            if p != page || keep.contains(&b) {
                return true;
            }
            if let Some(band) = band.take() {
                let image = band.image;
                cx.defer(move |cx| cx.drop_image(image, None));
            }
            false
        });
    }

    fn has_page_for_resize(&self, page: usize, key: Key) -> bool {
        self.ready
            .range((page, 0)..(page + 1, 0))
            .any(|(_, (old, band))| band.is_some() && old.same_content(key))
    }

    fn clear_pending_page(&mut self, page: usize) {
        self.pending.retain(|&(p, _), _| p != page);
    }

    fn replace(&mut self, slot: (usize, usize), key: Key, band: Option<RasterBand>, cx: &mut App) {
        self.pending.remove(&slot);
        if let Some((_, Some(old))) = self.ready.insert(slot, (key, band)) {
            let image = old.image;
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }
}

const PARKED_BYTES: usize = 64 * 1024 * 1024;

impl Words {
    /// Only the last viewed page of each inactive tab can survive a switch.
    /// Charge its actual pixels against one shared, most-recent-first budget.
    pub(super) fn park_pages(&mut self, id: WordId, cx: &mut App) {
        let Some(tab) = self.tabs.get_mut(&id) else {
            return;
        };
        tab.rasters.pending.clear();
        tab.clear_thumbnails(cx);
        let page = tab.viewport.view.page;
        let keep = if tab.rasters.preview.ptr_eq(&Weak::new()) {
            page..page + 1
        } else {
            0..0
        };
        tab.rasters.retain(keep, cx);
        tab.rasters.parked = Some(Instant::now());
        self.trim_parked(PARKED_BYTES, cx);
    }

    fn trim_parked(&mut self, mut remaining: usize, cx: &mut App) {
        let mut tabs: Vec<_> = self
            .tabs
            .values_mut()
            .filter(|t| !t.rasters.ready.is_empty())
            .collect();
        tabs.sort_unstable_by_key(|t| std::cmp::Reverse(t.rasters.parked));
        for tab in tabs {
            let cost = tab
                .rasters
                .ready
                .values()
                .filter_map(|(_, band)| band.as_ref()?.image.as_bytes(0))
                .map(<[u8]>::len)
                .sum::<usize>();
            if let Some(left) = remaining.checked_sub(cost) {
                remaining = left;
            } else {
                tab.rasters.retain(0..0, cx);
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ThumbRequest {
    revision: u64,
    spelling_generation: SpellingDisplayGeneration,
    markup: bool,
    marks: bool,
    comment_accent: Rgb,
    rows: Range<usize>,
}

fn retain_thumbnail_rows(
    cache: &mut BTreeMap<usize, page::CachedPage>,
    rows: Range<usize>,
    cx: &mut App,
) {
    cache.retain(|i, thumb| {
        if rows.contains(i) {
            return true;
        }
        let image = thumb.image.clone();
        cx.defer(move |cx| cx.drop_image(image, None));
        false
    });
}

impl WordTab {
    pub(super) fn thumbnail(
        &self,
        page: usize,
        autofill_preview: bool,
    ) -> Option<&page::CachedPage> {
        if autofill_preview {
            self.rasters.preview_thumbnails.get(&page)
        } else {
            self.thumbnails.get(&page)
        }
    }

    pub(super) fn clear_thumbnails(&mut self, cx: &mut App) {
        self.rasters.thumbnails = None;
        self.rasters.thumbnail_preview = Weak::new();
        retain_thumbnail_rows(&mut self.rasters.preview_thumbnails, 0..0, cx);
        retain_thumbnail_rows(&mut self.thumbnails, 0..0, cx);
    }

    /// Let edits settle before cloning the document once for the whole rail.
    /// Keep existing thumbnails visible while the replacement batch renders.
    pub(super) fn prepare_thumbnails<Editor: crate::Host>(
        &mut self,
        id: WordId,
        layout: &Arc<DocLayout>,
        rows: Range<usize>,
        autofill_preview: bool,
        cx: &mut Context<Editor>,
    ) {
        let preview = if autofill_preview {
            Arc::downgrade(layout)
        } else {
            Weak::new()
        };
        if !self.rasters.thumbnail_preview.ptr_eq(&preview) {
            self.rasters.thumbnail_preview = preview.clone();
            self.rasters.thumbnails = None;
            retain_thumbnail_rows(&mut self.rasters.preview_thumbnails, 0..0, cx);
        }
        let thumbnails = if autofill_preview {
            &mut self.rasters.preview_thumbnails
        } else {
            &mut self.thumbnails
        };
        retain_thumbnail_rows(thumbnails, rows.clone(), cx);
        let request = ThumbRequest {
            revision: self.session.rev(),
            spelling_generation: spelling_display_generation(&self.session),
            markup: self.session.view.show_markup,
            marks: self.session.view.marks,
            comment_accent: comment_accent(cx),
            rows,
        };
        if self
            .rasters
            .thumbnails
            .as_ref()
            .is_some_and(|(old, _)| old == &request)
        {
            return;
        }
        self.rasters.thumbnails = None;
        let pending: Vec<_> = request
            .rows
            .clone()
            .filter(|i| {
                thumbnails.get(i).is_none_or(|thumb| {
                    thumb.key
                        != (
                            request.revision,
                            request.spelling_generation,
                            request.marks,
                            request.markup,
                            request.comment_accent,
                        )
                })
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        let job = request.clone();
        let spelling_exceptions = spelling_display_exceptions(&self.session);
        let layout = Arc::downgrade(layout);
        let replacing = !thumbnails.is_empty();
        let task = cx.spawn(async move |editor, cx| {
            if replacing {
                cx.background_executor()
                    .timer(Duration::from_millis(75))
                    .await;
            }
            let current = |tab: &WordTab| {
                tab.session.rev() == job.revision
                    && spelling_display_generation(&tab.session) == job.spelling_generation
                    && tab.session.view.show_markup == job.markup
                    && tab.session.view.marks == job.marks
                    && tab.rasters.thumbnail_preview.ptr_eq(&preview)
                    && tab
                        .rasters
                        .thumbnails
                        .as_ref()
                        .is_some_and(|(key, _)| key == &job)
            };
            let Some(layout) = layout.upgrade() else {
                let _ = editor.update(cx, |editor, cx| {
                    if let Some(tab) = editor
                        .words_mut()
                        .tabs
                        .get_mut(&id)
                        .filter(|tab| current(tab))
                    {
                        tab.rasters.thumbnails = None;
                        cx.notify();
                    }
                });
                return;
            };
            let Ok(Some(doc)) = editor.read_with(cx, |editor, _| {
                let tab = editor.words().tabs.get(&id)?;
                if !current(tab) {
                    return None;
                }
                if autofill_preview {
                    let frame = tab.autofill_frame()?;
                    Arc::ptr_eq(&frame.layout, &layout).then(|| frame.doc.clone())
                } else {
                    Some(tab.session.doc.clone())
                }
            }) else {
                return;
            };
            let ThumbRequest {
                revision,
                spelling_generation,
                marks,
                markup,
                comment_accent,
                ..
            } = job;
            let images: Vec<_> = cx
                .background_spawn(async move {
                    let mut options = screen_options(markup, marks, comment_accent);
                    options.display.spelling_exceptions = spelling_exceptions;
                    pending
                        .into_iter()
                        .filter_map(|i| {
                            let page = &layout.pages[i];
                            let bitmap = render::render_page(
                                &doc,
                                page,
                                160. / page.w.max(page.h),
                                &options,
                            );
                            let image =
                                ::ui::raster(bitmap.width(), bitmap.height(), bitmap.pixels)
                                    .ok()?;
                            Some((
                                i,
                                page::CachedPage {
                                    key: (
                                        revision,
                                        spelling_generation,
                                        marks,
                                        markup,
                                        comment_accent,
                                    ),
                                    image,
                                },
                            ))
                        })
                        .collect()
                })
                .await;
            let _ = editor.update(cx, |editor, cx| {
                let Some(tab) = editor
                    .words_mut()
                    .tabs
                    .get_mut(&id)
                    .filter(|tab| current(tab))
                else {
                    return;
                };
                let thumbnails = if autofill_preview {
                    &mut tab.rasters.preview_thumbnails
                } else {
                    &mut tab.thumbnails
                };
                for (i, thumb) in images {
                    if let Some(old) = thumbnails.insert(i, thumb) {
                        cx.defer(move |cx| cx.drop_image(old.image, None));
                    }
                }
                cx.notify();
            });
        });
        self.rasters.thumbnails = Some((request, task));
    }

    pub(super) fn prepare_pages<Editor: crate::Host>(
        &mut self,
        id: WordId,
        layout: &Arc<DocLayout>,
        backing: f32,
        mode: PaintMode<'_>,
        (autofill_fields, active_autofill_field): (bool, Option<u64>),
        cx: &mut Context<Editor>,
    ) {
        self.rasters.parked = None;
        let resizing = matches!(mode, PaintMode::Resizing);
        let background = matches!(mode, PaintMode::Scrolling | PaintMode::AppearanceChanged);
        let visible = self.viewport.stack.visible();
        let (preview, keep) = if matches!(mode, PaintMode::Preview(_)) {
            // Skip speculative adjacent pages while a new value can arrive every frame.
            (Arc::downgrade(layout), visible.clone())
        } else {
            let keep = visible.start.saturating_sub(1)..(visible.end + 1).min(layout.pages.len());
            (Weak::new(), keep)
        };
        // Preview frames share the saved revision. Invalidate on each new layout
        // and when returning to the committed document, including after Escape.
        if !self.rasters.preview.ptr_eq(&preview) {
            self.rasters.preview = preview;
            self.rasters.retain(0..0, cx);
            if !self.rasters.thumbnail_preview.ptr_eq(&Weak::new()) {
                self.rasters.thumbnail_preview = Weak::new();
                retain_thumbnail_rows(&mut self.rasters.preview_thumbnails, 0..0, cx);
            }
        }
        self.rasters.retain(keep.clone(), cx);
        let doc = match mode {
            PaintMode::Preview(doc) => doc,
            _ => &self.session.doc,
        };
        let spelling_exceptions = std::cell::OnceCell::new();
        let comment_accent = comment_accent(cx);
        for i in keep {
            let sheet = &layout.pages[i];
            let density =
                (self.viewport.stack.scale * backing).min(MAX_RASTER_SIDE / sheet.w.max(1.));
            let base_key = Key {
                revision: self.session.rev(),
                spelling_generation: spelling_display_generation(&self.session),
                density: density.to_bits(),
                header: self.session.in_header_footer(),
                show_page_numbers: self.inspector && self.panel == super::DocsPanel::Numbers,
                autofill_fields,
                active_autofill_field,
                markup: self.session.view.show_markup,
                marks: self.session.view.marks,
                comment_accent,
                area: BandArea::Full,
            };
            // Rescale the cached bitmap during zoom and sidebar motion, then sharpen it at rest.
            if resizing && self.rasters.has_page_for_resize(i, base_key) {
                self.rasters.clear_pending_page(i);
                continue;
            }
            let page_on_screen = visible.contains(&i);
            let banded = sheet.h * density > MAX_RASTER_SIDE;
            let (band_pt, keep_bands, on_screen_bands) = if banded {
                let band_pt = (BAND_PIXELS / density).max(1.);
                let band_count = (sheet.h / band_pt).ceil().max(1.) as usize;
                let vis = self.viewport.stack.visible_vertical(i, sheet.h);
                let first_vis =
                    ((vis.start / band_pt).floor().max(0.) as usize).min(band_count - 1);
                let last_vis = ((vis.end / band_pt).ceil() as usize)
                    .max(first_vis + 1)
                    .min(band_count);
                let on_screen = if page_on_screen {
                    first_vis..last_vis
                } else {
                    0..0
                };
                let keep_bands = first_vis.saturating_sub(1)..(last_vis + 1).min(band_count);
                (band_pt, keep_bands, on_screen)
            } else {
                let on_screen = if page_on_screen { 0..1 } else { 0..0 };
                (sheet.h, 0..1, on_screen)
            };
            self.rasters.retain_bands(i, keep_bands.clone(), cx);
            for b in keep_bands {
                let area = if banded {
                    let top = (b as f32 * band_pt).min(sheet.h);
                    let bottom = ((b + 1) as f32 * band_pt).min(sheet.h);
                    BandArea::Strip {
                        top: top.to_bits(),
                        bottom: bottom.to_bits(),
                    }
                } else {
                    BandArea::Full
                };
                let key = Key { area, ..base_key };
                let slot = (i, b);
                if self
                    .rasters
                    .ready
                    .get(&slot)
                    .is_some_and(|(old, _)| *old == key || (resizing && old.same_content(key)))
                {
                    self.rasters.pending.remove(&slot);
                    continue;
                }
                let on_screen = on_screen_bands.contains(&b);
                if (resizing && !on_screen)
                    || self
                        .rasters
                        .pending
                        .get(&slot)
                        .is_some_and(|(old, _)| *old == key)
                {
                    continue;
                }
                let exceptions = spelling_exceptions
                    .get_or_init(|| spelling_display_exceptions(&self.session))
                    .clone();
                if on_screen && !background {
                    // Opening a document or typing must paint the new text immediately.
                    let band = key.render(doc, sheet, exceptions);
                    self.rasters.replace(slot, key, band, cx);
                    continue;
                }
                let layout = Arc::downgrade(layout);
                let task = cx.spawn(async move |editor, cx| {
                    // Don't start speculative work for each intermediate keystroke.
                    if !on_screen {
                        cx.background_executor()
                            .timer(Duration::from_millis(65))
                            .await;
                    }
                    let Some(layout) = layout.upgrade() else {
                        let _ = editor.update(cx, |editor, cx| {
                            if let Some(tab) = editor.words_mut().tabs.get_mut(&id)
                                && tab
                                    .rasters
                                    .pending
                                    .get(&slot)
                                    .is_some_and(|(old, _)| *old == key)
                            {
                                tab.rasters.pending.remove(&slot);
                                cx.notify();
                            }
                        });
                        return;
                    };
                    let Ok(Some(doc)) = editor.read_with(cx, |editor, _| {
                        let tab = editor.words().tabs.get(&id)?;
                        key.current(&tab.session).then(|| tab.session.doc.clone())
                    }) else {
                        return;
                    };
                    let band = cx
                        .background_spawn(
                            async move { key.render(&doc, &layout.pages[i], exceptions) },
                        )
                        .await;
                    let _ = editor.update(cx, |editor, cx| {
                        let is_active = editor.active_word() == Some(id);
                        let Some(tab) = editor.words_mut().tabs.get_mut(&id) else {
                            return;
                        };
                        if key.current(&tab.session)
                            && tab
                                .rasters
                                .pending
                                .get(&slot)
                                .is_some_and(|(requested, _)| *requested == key)
                        {
                            tab.rasters.replace(slot, key, band, cx);
                            if tab.picture.raster_revision == Some(key.revision)
                                && tab.viewport.stack.visible().all(|page| {
                                    tab.rasters
                                        .ready
                                        .range((page, 0)..(page + 1, 0))
                                        .any(|(_, (ready, _))| ready.revision == key.revision)
                                })
                            {
                                tab.picture.raster_revision = None;
                            }
                            if is_active && tab.viewport.stack.visible().contains(&i) {
                                cx.notify();
                            }
                        }
                    });
                });
                self.rasters.pending.insert(slot, (key, task));
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[allow(
    clippy::unwrap_used,
    reason = "Integration test helpers assert required fixture state"
)]
pub mod tests {
    use super::*;
    #[cfg(feature = "test-support")]
    use gpui_component::Root;

    #[cfg(test)]
    use skaf_docs::doc::props::{TextColor, Underline};
    #[cfg(test)]
    use skaf_docs::layout::display::{Draw, Stroke, page_display};

    #[cfg(feature = "test-support")]
    pub fn inactive_tabs_release_thumbnails_and_share_one_pixel_budget<
        Editor: crate::Host + gpui::Render,
    >(
        cx: &mut gpui::TestAppContext,
        new: fn(&mut gpui::Window, &mut gpui::Context<Editor>) -> Editor,
    ) {
        use gpui::{AppContext as _, VisualTestContext, px, size};
        cx.update(|cx| {
            ::ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
            let e = cx.new(|cx| new(w, cx));
            e.update(cx, |e, cx| {
                e.add_word(Default::default(), WordDocument::from_text("First"), w, cx);
                e.word_mut().unwrap().pages = true;
            });
            editor = Some(e.clone());
            Root::new(e, w, cx)
        });
        let e = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.run_until_parked();
        let first = view.update(|w, cx| {
            e.update(cx, |e, cx| {
                let id = e.active_word().unwrap();
                let tab = e.word().unwrap();
                assert!(tab.thumbnails.contains_key(&0));
                assert!(tab.rasters.image(0).is_some());
                e.add_word(Default::default(), WordDocument::from_text("Second"), w, cx);
                let parked = &e.words().tabs[&id];
                assert!(parked.thumbnails.is_empty());
                assert!(parked.rasters.pending.is_empty());
                assert!(parked.rasters.thumbnails.is_none());
                assert_eq!(parked.rasters.ready.len(), 1);
                id
            })
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.update(|_, cx| {
            e.update(cx, |e, cx| {
                let second = e.active_word().unwrap();
                e.words_mut().park_pages(second, cx);
                let bytes = e.words().tabs[&second]
                    .rasters
                    .image(0)
                    .unwrap()
                    .as_bytes(0)
                    .unwrap()
                    .len();
                e.words_mut().trim_parked(bytes, cx);
                assert!(e.words().tabs[&first].rasters.ready.is_empty());
                assert!(e.words().tabs[&second].rasters.image(0).is_some());
                e.words_mut().trim_parked(bytes - 1, cx);
                assert!(e.words().tabs[&second].rasters.ready.is_empty());
            })
        });
    }

    #[cfg(test)]
    #[::core::prelude::v1::test]
    fn clickable_link_uses_blue_ink_and_one_underline_until_removed() {
        let mut doc = WordDocument::from_text("Guide and Notes");
        let original = Rgb(90, 25, 40);
        // Imported hyperlinks need not use the Hyperlink character style.
        for (start, end, url) in [(0, 5, "https://example.org"), (10, 15, "file:///notes")] {
            doc.format_range(&Pos::body(0, start), &Pos::body(0, end), &|props| {
                props.link = Some(url.into());
                props.color = Some(TextColor::explicit(original));
                props.underline = Some(Underline::None);
                props.underline_color = Some(original);
            })
            .unwrap();
        }
        let mut session = skaf_docs::editor_session(doc);
        let options = screen_options(false, false, Rgb(70, 150, 128));
        let draw = |session: &mut WordSession| {
            let layout = session.layout();
            page_display(&session.doc, &layout.pages[0], &options.display)
        };
        let items = draw(&mut session);
        let ink = |items: &[Draw], word: &str| {
            items.iter().find_map(|item| match item {
                Draw::Glyphs { text, color, .. } if text.trim() == word => Some(*color),
                _ => None,
            })
        };
        assert_eq!(ink(&items, "Guide"), Some(LINK_BLUE));
        assert_eq!(ink(&items, "and"), Some(Rgb::BLACK));
        assert_eq!(ink(&items, "Notes"), Some(original));
        let lines: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                Draw::Line {
                    color,
                    stroke: Stroke::Solid,
                    ..
                } => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(lines, [LINK_BLUE]);
        session
            .run("select.text", &serde_json::json!({"text":"Guide"}))
            .unwrap();
        session
            .run("insert.removeLink", &serde_json::json!({}))
            .unwrap();
        let items = draw(&mut session);
        assert_eq!(ink(&items, "Guide"), Some(original));
        assert!(!items.iter().any(|item| matches!(item, Draw::Line { .. })));
    }

    #[cfg(feature = "test-support")]
    pub fn tall_outline_view_bands_render_at_full_display_density<
        Editor: crate::Host + gpui::Render,
    >(
        cx: &mut gpui::TestAppContext,
        new: fn(&mut gpui::Window, &mut gpui::Context<Editor>) -> Editor,
    ) {
        use gpui::{AppContext as _, VisualTestContext, px, size};
        use serde_json::json;
        cx.update(|cx| {
            ::ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let long_text = (0..320)
            .map(|i| format!("Section {i}: financial statement note body paragraph."))
            .collect::<Vec<_>>()
            .join("\n");
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
            let e = cx.new(|cx| new(w, cx));
            e.update(cx, |e, cx| {
                e.add_word(
                    Default::default(),
                    WordDocument::from_text(&long_text),
                    w,
                    cx,
                );
                e.run_word("view.outline", json!({}), w, cx);
            });
            editor = Some(e.clone());
            Root::new(e, w, cx)
        });
        let e = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.run_until_parked();
        view.update(|w, cx| {
            e.update(cx, |e, _| {
                let tab = e.word_mut().unwrap();
                let layout = tab.session.layout();
                assert_eq!(layout.pages.len(), 1);
                let sheet = &layout.pages[0];
                let expected_density = tab.viewport.stack.scale * w.scale_factor();
                assert!(
                    sheet.h * expected_density > super::MAX_RASTER_SIDE,
                    "test document should exceed full-page raster limit (h={}, density={})",
                    sheet.h,
                    expected_density
                );
                let bands = tab.rasters.bands(0);
                assert!(!bands.is_empty(), "visible outline bands should be rendered");
                let first = bands[0];
                let rendered_width = first.image.size(0).width.0 as f32;
                let expected_width = (sheet.w * expected_density).round();
                assert!(
                    (rendered_width - expected_width).abs() <= 2.,
                    "outline band should render at full density width {expected_width}, got {rendered_width}"
                );
                assert!(
                    first.bottom < sheet.h,
                    "tall outline page should be split into bands rather than one full-page raster"
                );
            })
        });
    }
}
