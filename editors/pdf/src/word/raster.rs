//! Keep the immediately adjacent sheets warm without blocking the next scroll frame.
use super::*;
use skaf_docs::{doc::props::Rgb, layout::DocLayout, render};
use std::sync::Weak;

const LINK_BLUE: Rgb = Rgb(0x05, 0x63, 0xc1);

pub(super) fn screen_options(markup: bool, marks: bool) -> render::RenderOptions {
    let mut options = render::RenderOptions::default();
    options.display.markup = markup;
    options.display.marks = marks;
    // Use the same eligibility as the browser action, including for imported links.
    options.display.link_color = Some(|url| links::web_address(url).ok().map(|_| LINK_BLUE));
    options
}

pub(super) enum PaintMode<'a> {
    Normal,
    Scrolling,
    AppearanceChanged,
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
        let mut options = screen_options(self.markup, self.marks);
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

    pub fn is_pending(&self, page: usize) -> bool {
        self.pending.contains_key(&page)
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
        let background = matches!(mode, PaintMode::Scrolling | PaintMode::AppearanceChanged);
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
            if on_screen && !background {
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
                        if tab.picture.raster_revision == Some(key.revision)
                            && tab.stack.visible().all(|page| {
                                tab.rasters
                                    .ready
                                    .get(&page)
                                    .is_some_and(|(ready, _)| ready.revision == key.revision)
                            })
                        {
                            tab.picture.raster_revision = None;
                        }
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

#[cfg(test)]
mod tests {
    use super::{LINK_BLUE, Pos, Rgb, WordDocument, WordSession, screen_options};
    use skaf_docs::doc::props::{TextColor, Underline};
    use skaf_docs::layout::display::{Draw, Stroke, page_display};

    #[test]
    fn clickable_link_uses_blue_ink_and_one_underline_until_removed() {
        let mut doc = WordDocument::from_text("Guide and Notes");
        let original = Rgb(90, 25, 40);
        // Imported hyperlinks need not use the Hyperlink character style.
        for (start, end, url) in [(0, 5, "https://example.org"), (10, 15, "file:///notes")] {
            doc.format_range(&Pos::body(0, start), &Pos::body(0, end), &|props| {
                props.link = Some(url.into());
                props.color = Some(TextColor::Rgb(original));
                props.underline = Some(Underline::None);
                props.underline_color = Some(original);
            })
            .unwrap();
        }
        let mut session = skaf_docs::editor_session(doc);
        let options = screen_options(false, false);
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
}
