//! Keep the immediately adjacent sheets warm without blocking the next scroll frame.
use super::*;
use skaf_docs::{layout::DocLayout, render};
use std::sync::Weak;

pub(super) enum PaintMode<'a> {
    Normal,
    Scrolling,
    Resizing,
    Preview(&'a WordDocument),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    revision: u64,
    density: u32,
    header: bool,
    markup: bool,
    marks: bool,
}

impl Key {
    fn render(
        self,
        doc: &WordDocument,
        sheet: &skaf_docs::layout::Page,
    ) -> Option<Arc<RenderImage>> {
        let mut options = render::RenderOptions::default();
        options.display.markup = self.markup;
        options.display.marks = self.marks;
        options.display.dim_header = !self.header;
        options.display.dim_body = self.header;
        options.baseline_snap = true;
        let bitmap = render::render_page(doc, sheet, f32::from_bits(self.density), &options);
        ui::raster(bitmap.width, bitmap.height, bitmap.pixels).ok()
    }
}

#[derive(Default)]
pub(super) struct Rasters {
    preview: Weak<DocLayout>,
    ready: BTreeMap<usize, (Key, Option<Arc<RenderImage>>)>,
    pending: BTreeMap<usize, (Key, Task<()>)>,
}

impl Rasters {
    pub fn image(&self, page: usize) -> Option<&Arc<RenderImage>> {
        self.ready.get(&page)?.1.as_ref()
    }

    pub fn retain(&mut self, keep: Range<usize>, cx: &mut App) {
        self.pending.retain(|i, _| keep.contains(i));
        self.ready.retain(|i, (_, image)| {
            if keep.contains(i) {
                return true;
            }
            if let Some(image) = image.take() {
                cx.defer(move |cx| cx.drop_image(image, None));
            }
            false
        });
    }

    fn replace(&mut self, i: usize, key: Key, image: Option<Arc<RenderImage>>, cx: &mut App) {
        self.pending.remove(&i);
        if let Some((_, Some(old))) = self.ready.insert(i, (key, image)) {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
    }
}

impl WordTab {
    pub(super) fn prepare_pages(
        &mut self,
        id: WordId,
        layout: &Arc<DocLayout>,
        backing: f32,
        mode: PaintMode<'_>,
        cx: &mut Context<Editor>,
    ) {
        let resizing = matches!(mode, PaintMode::Resizing);
        let scrolling = matches!(mode, PaintMode::Scrolling);
        let visible = self.stack.visible();
        let (doc, preview, keep) = if let PaintMode::Preview(doc) = mode {
            // Skip speculative adjacent pages while a new value can arrive every frame.
            (doc, Arc::downgrade(layout), visible.clone())
        } else {
            let keep = visible.start.saturating_sub(1)..(visible.end + 1).min(layout.pages.len());
            (&self.session.doc, Weak::new(), keep)
        };
        // Preview frames share the saved revision. Invalidate on each new layout
        // and when returning to the committed document, including after Escape.
        if !self.rasters.preview.ptr_eq(&preview) {
            self.rasters.preview = preview;
            self.rasters.retain(0..0, cx);
            for (_, thumbnail) in std::mem::take(&mut self.thumbnails) {
                cx.defer(move |cx| cx.drop_image(thumbnail.image, None));
            }
        }
        self.rasters.retain(keep.clone(), cx);
        for i in keep {
            let sheet = &layout.pages[i];
            let density = (self.stack.scale * backing).min(3600. / sheet.w.max(sheet.h));
            let key = Key {
                revision: self.session.rev(),
                density: density.to_bits(),
                header: self.session.in_header_footer(),
                markup: self.session.view.show_markup,
                marks: self.session.view.marks,
            };
            // Rescale the cached bitmap during zoom and sidebar motion, then sharpen it at rest.
            if self.rasters.ready.get(&i).is_some_and(|(old, _)| {
                *old == key
                    || (resizing
                        && *old
                            == Key {
                                density: old.density,
                                ..key
                            })
            }) {
                self.rasters.pending.remove(&i);
                continue;
            }
            let on_screen = visible.contains(&i);
            if (resizing && !on_screen)
                || self
                    .rasters
                    .pending
                    .get(&i)
                    .is_some_and(|(old, _)| *old == key)
            {
                continue;
            }
            if on_screen && !scrolling {
                // Opening a document or typing must paint the new text immediately.
                let image = key.render(doc, sheet);
                self.rasters.replace(i, key, image, cx);
                continue;
            }
            let layout = layout.clone();
            let task = cx.spawn(async move |editor, cx| {
                // Don't start speculative work for each intermediate keystroke.
                if !on_screen {
                    cx.background_executor()
                        .timer(Duration::from_millis(65))
                        .await;
                }
                let Ok(Some(doc)) = editor.read_with(cx, |editor, _| {
                    let tab = editor.words.tabs.get(&id)?;
                    (tab.session.rev() == key.revision).then(|| tab.session.doc.clone())
                }) else {
                    return;
                };
                let image = cx
                    .background_spawn(async move { key.render(&doc, &layout.pages[i]) })
                    .await;
                let _ = editor.update(cx, |editor, cx| {
                    let Some(tab) = editor.words.tabs.get_mut(&id) else {
                        return;
                    };
                    if tab.session.rev() == key.revision
                        && tab
                            .rasters
                            .pending
                            .get(&i)
                            .is_some_and(|(requested, _)| *requested == key)
                    {
                        tab.rasters.replace(i, key, image, cx);
                        if editor.words.active == Some(id) && tab.stack.visible().contains(&i) {
                            cx.notify();
                        }
                    }
                });
            });
            self.rasters.pending.insert(i, (key, task));
        }
    }
}
