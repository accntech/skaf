//! The page beneath an inline text editor, with the source glyphs removed on a COS clone; and,
//! the same way, the page beneath a dragged added item or the marks an Update replaces.

use std::sync::Arc;

use baya_pdf_render::{PageRenderer, RenderConfig, RenderPool, RenderRequest, RenderedPage};

use crate::{ContentTarget, Document, Edit, ImageEdit, PageImage, guard};

/// Rendered page, proposed text bounds in PDF coordinates, and overflow flag.
pub type CanvasDraft = (RenderedPage, Option<[f64; 4]>, bool);

/// Editable objects and the optional saved frame for each text block.
pub type CanvasTargets = (Vec<crate::TextBlock>, Vec<crate::PageImage>, Vec<Option<crate::TextFrame>>);

type PicturePlacement = (ContentTarget, [f64; 4]);
type PicturePreview = (RenderedPage, Option<PicturePlacement>);
type CanvasDraftWithPlacement = (CanvasDraft, Option<PicturePlacement>);

enum PictureBefore {
    Add(usize),
    Image { index: usize, count: usize, stream: usize, name: String, object: Option<craft_pdf::cos::ObjRef>, is_form: bool },
    Vector { index: usize, count: usize },
}

impl PictureBefore {
    fn capture(cos: &craft_pdf::cos::Document, page: usize, edit: &Edit) -> Option<Self> {
        match edit {
            Edit::AddImage { .. } => Some(Self::Add(baya_pdf_edit::page_images(cos, page).ok()?.len())),
            Edit::EditPageImage { index, change: ImageEdit::Move(_), .. } => {
                let images = baya_pdf_edit::page_images(cos, page).ok()?;
                let PageImage { stream, name, object, is_form, .. } = images.get(*index)?;
                Some(Self::Image { index: *index, count: images.len(), stream: *stream, name: name.clone(), object: *object, is_form: *is_form })
            }
            Edit::MoveVectorArtwork { index, .. } => {
                Some(Self::Vector { index: *index, count: crate::artwork::vector_artwork(cos, page).ok()?.len() })
            }
            _ => None,
        }
    }

    fn placement(self, cos: &craft_pdf::cos::Document, page: usize) -> Option<PicturePlacement> {
        match self {
            // Added content appends its own drawing stream. Verify exactly one new invocation.
            Self::Add(count) => {
                let images = baya_pdf_edit::page_images(cos, page).ok()?;
                (images.len() == count + 1).then(|| (ContentTarget::Image(count), images[count].rect))
            }
            Self::Image { index, count, stream, name, object, is_form } => {
                let images = baya_pdf_edit::page_images(cos, page).ok()?;
                let image = images.get(index)?;
                (images.len() == count && image.stream == stream && image.name == name && image.object == object && image.is_form == is_form)
                    .then_some((ContentTarget::Image(index), image.rect))
            }
            Self::Vector { index, count } => {
                let vectors = crate::artwork::vector_artwork(cos, page).ok()?;
                // The transform preserves paint order, but a completely clipped path can
                // disappear from the inventory. In that case its ordinal may now be a neighbour.
                if vectors.len() != count {
                    return None;
                }
                vectors.into_iter().find(|vector| vector.index == index).map(|vector| (ContentTarget::Vector(index), vector.rect))
            }
        }
    }
}

pub struct TextEditPreview {
    page: usize,
    bytes: Arc<Vec<u8>>,
    config: RenderConfig,
}

impl TextEditPreview {
    pub fn renderer(&self) -> RenderPool {
        RenderPool::new(self.bytes.clone(), 1, self.config.clone())
    }

    pub fn render_background(&self, scale: f32) -> Result<RenderedPage, String> {
        render_one(&self.bytes, &self.config, self.page, scale)
    }
}

/// A document's pages without its marks of one kind ([`Document::without_marks`]).
pub struct UnmarkedPages {
    bytes: Arc<Vec<u8>>,
    config: RenderConfig,
    /// Parsed on the first [`Self::render_page`], once (a copy that can't be parsed isn't tried
    /// again), and kept: parsing costs about as much as reading the document.
    parsed: Option<PageRenderer>,
    /// How many times it was parsed.
    #[cfg(test)]
    builds: u64,
}

impl UnmarkedPages {
    pub fn renderer(&self) -> RenderPool {
        RenderPool::new(self.bytes.clone(), 1, self.config.clone())
    }

    /// `page` at `scale`, on this thread.
    pub fn render_page(&mut self, page: usize, scale: f32) -> Result<RenderedPage, String> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err("preview scale must be finite and positive".into());
        }
        if self.parsed.is_none() {
            self.parsed = Some(PageRenderer::new(self.bytes.clone(), self.config.clone()));
            #[cfg(test)]
            {
                self.builds += 1;
            }
        }
        let Some(renderer) = self.parsed.as_mut() else { return Err("the document could not be parsed".into()) };
        let out = guard(|| renderer.render(RenderRequest { page, scale, ..Default::default() }));
        let out = match out {
            Ok(out) => out,
            Err(e) => {
                // A panic may have left it half-way: parse afresh next time.
                self.parsed = None;
                return Err(e);
            }
        };
        if let Some(e) = &out.error {
            return Err(e.clone());
        }
        Ok(out)
    }

    /// How many times [`Self::render_page`] has parsed the document.
    #[cfg(test)]
    pub(crate) fn parser_builds(&self) -> u64 {
        self.builds
    }
}

/// `page` of `bytes` at `scale`, on this thread.
fn render_one(bytes: &Arc<Vec<u8>>, config: &RenderConfig, page: usize, scale: f32) -> Result<RenderedPage, String> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err("preview scale must be finite and positive".into());
    }
    guard(|| {
        let mut renderer = PageRenderer::new(bytes.clone(), config.clone());
        let out = renderer.render(RenderRequest { page, scale, ..Default::default() });
        if let Some(e) = &out.error {
            return Err(e.clone());
        }
        Ok(out)
    })?
}

impl Document {
    /// Background for retyping an added text item, without changing its saved content.
    pub fn added_text_preview(&self, page: usize, index: usize) -> Result<TextEditPreview, String> {
        guard(|| {
            if !self.added().iter().filter(|a| a.page == page).nth(index).is_some_and(|a| matches!(a.content, crate::AddedContent::Text(_))) {
                return Err("the selected added item is not text".into());
            }
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            let mut cos = editor.cos.clone();
            baya_pdf_edit::delete_content(&mut cos, page, index).map_err(|e| e.to_string())?;
            let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
            Ok(TextEditPreview { page, bytes, config: self.config.clone() })
        })?
    }

    /// Measure a draft without changing bytes, dirty state, or undo history.
    pub fn text_edit_layout(
        &self,
        page: usize,
        block: usize,
        text: &str,
        style: &baya_pdf_edit::BlockStyle,
    ) -> Result<baya_pdf_edit::text::TextEditLayout, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            baya_pdf_edit::text::text_edit_layout(&editor.cos, page, block, text, style).map_err(|e| e.to_string())
        })?
    }

    /// Embedded source faces for a text editor, bounded and validated as sfnt programs.
    /// This is read-only; no source font is installed or exported.
    pub fn text_editor_fonts(&self, page: usize) -> Vec<baya_pdf_edit::text::TextEditorFont> {
        self.editor.as_ref().and_then(|e| baya_pdf_edit::text::text_editor_fonts(&e.cos, page).ok()).unwrap_or_default()
    }

    /// Preparing the background never changes working bytes, dirty state or undo history.
    pub fn text_edit_preview(&self, page: usize, block: usize) -> Result<TextEditPreview, String> {
        self.text_edit_preview_job(page, block).ok_or("the document can't be read")?()
    }

    /// Snapshot the page so clearing its source text and writing the backdrop can run off the UI thread.
    pub fn text_edit_preview_job(&self, page: usize, block: usize) -> Option<impl FnOnce() -> Result<TextEditPreview, String> + Send + 'static> {
        let mut cos = self.editor.as_ref()?.cos.clone();
        let config = self.config.clone();
        Some(move || {
            guard(|| {
                baya_pdf_edit::clear_block(&mut cos, page, block).map_err(|e| e.to_string())?;
                let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
                Ok(TextEditPreview { page, bytes, config })
            })?
        })
    }

    /// The page beneath an added item while it is dragged: `index` counts the page's added
    /// items, as `Edit::DeleteContent` does. Read-only, like [`Self::text_edit_preview`].
    pub fn added_content_preview(&self, page: usize, index: usize) -> Result<TextEditPreview, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            let mut cos = editor.cos.clone();
            baya_pdf_edit::delete_content(&mut cos, page, index).map_err(|e| e.to_string())?;
            let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
            Ok(TextEditPreview { page, bytes, config: self.config.clone() })
        })?
    }

    /// The document without its marks of `kind`, on every page: what Update replaces them on, so
    /// its preview doesn't draw the new marks over the old ones (or tint the old background).
    /// Made once for all the pages a dialog steps through, as cloning and writing the document
    /// costs about a save. `None` when the document has none, and the thumbnails already are
    /// those pages. Read-only, like [`Self::text_edit_preview`].
    pub fn without_marks(&self, kind: crate::MarkKind) -> Result<Option<UnmarkedPages>, String> {
        if !self.marks().contains(&kind) {
            return Ok(None);
        }
        self.unmarked_by(false, |cos| {
            let n = baya_pdf_model::pages(cos).len();
            baya_pdf_edit::remove_marks(cos, &(0..n).collect::<Vec<_>>(), kind)
        })
    }

    /// The pages under the one header and footer recorded with `old`: without it and without what
    /// is drawn after it on its pages, with every other mark under it. Update of that header and
    /// footer puts the new one in its place (#5785), so its preview draws the draft on these and
    /// [`Self::over_header_footer`] over the draft. `None` when nothing records `old`. Read-only,
    /// like [`Self::without_marks`].
    pub fn without_header_footer(&self, old: &baya_pdf_edit::HeaderFooter) -> Result<Option<UnmarkedPages>, String> {
        if !self.marks().contains(&crate::MarkKind::HeaderFooter) {
            return Ok(None);
        }
        // A header and footer gone since the dialog read it removes nothing here: the thumbnail is the page.
        self.unmarked_by(false, |cos| baya_pdf_edit::under_header_footer(cos, old).or(Ok(0)))
    }

    /// What is drawn after the header and footer recorded with `old` on its pages, alone on
    /// transparent pages: what Update keeps over the one replacing it. `None` when nothing is.
    /// Read-only, like [`Self::without_marks`].
    pub fn over_header_footer(&self, old: &baya_pdf_edit::HeaderFooter) -> Result<Option<UnmarkedPages>, String> {
        if !self.marks().contains(&crate::MarkKind::HeaderFooter) {
            return Ok(None);
        }
        self.unmarked_by(true, |cos| baya_pdf_edit::over_header_footer(cos, old))
    }

    /// A copy of the document with `remove` applied, for the preview, on `transparent` pages:
    /// `None` when it removed nothing.
    fn unmarked_by(
        &self,
        transparent: bool,
        remove: impl FnOnce(&mut craft_pdf::cos::Document) -> Result<usize, baya_pdf_edit::EditError>,
    ) -> Result<Option<UnmarkedPages>, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            let mut cos = editor.cos.clone();
            if remove(&mut cos).map_err(|e| e.to_string())? == 0 {
                return Ok(None);
            }
            let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
            Ok(Some(UnmarkedPages {
                bytes,
                config: RenderConfig { transparent, ..self.config.clone() },
                parsed: None,
                #[cfg(test)]
                builds: 0,
            }))
        })?
    }

    /// Every page on a transparent sheet, as a mark placed behind the page content would find
    /// it: without the marks of `without` when it names a kind (what Update replaces), and with
    /// the white backdrops a background replaces taken away when `replace_backdrops`. Clear
    /// where a page paints nothing, so a preview can draw the mark over white paper and these
    /// pages over it. Read-only, like [`Self::text_edit_preview`].
    pub fn pages_on_glass(&self, without: Option<crate::MarkKind>, replace_backdrops: bool) -> Result<UnmarkedPages, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            let mut cos = editor.cos.clone();
            let all: Vec<usize> = (0..baya_pdf_model::pages(&cos).len()).collect();
            if let Some(kind) = without {
                baya_pdf_edit::remove_marks(&mut cos, &all, kind).map_err(|e| e.to_string())?;
            }
            if replace_backdrops {
                // A background that paints nothing, added as OK adds one: the backdrops go the same way.
                let clear = baya_pdf_edit::Background { opacity: 0.0, replace_backdrop: true, ..Default::default() };
                baya_pdf_edit::add_background(&mut cos, &all, &clear, false).map_err(|e| e.to_string())?;
            }
            let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
            Ok(UnmarkedPages {
                bytes,
                config: RenderConfig { transparent: true, ..self.config.clone() },
                parsed: None,
                #[cfg(test)]
                builds: 0,
            })
        })?
    }

    /// An added item alone, on a transparent page: what follows the pointer while it is dragged,
    /// so the page under its first place doesn't come along. Read-only, like
    /// [`Self::added_content_preview`].
    pub fn added_content_alone(&self, page: usize, index: usize) -> Result<TextEditPreview, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            let mut cos = editor.cos.clone();
            baya_pdf_edit::isolate_content(&mut cos, page, index).map_err(|e| e.to_string())?;
            let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
            Ok(TextEditPreview { page, bytes, config: RenderConfig { transparent: true, ..self.config.clone() } })
        })?
    }
}

impl Document {
    /// Render the page without the selected images and those placements alone
    /// on transparency. Both renders use one revision and leave history untouched.
    pub fn image_drag_job(
        &self,
        page: usize,
        images: Vec<PageImage>,
        scale: f32,
    ) -> Option<impl FnOnce() -> Result<(RenderedPage, RenderedPage), String> + Send + 'static> {
        if images.is_empty() || !scale.is_finite() || scale <= 0. {
            return None;
        }
        let cos = self.editor.as_ref()?.cos.clone();
        let config = crate::live_scripts::screen_config(self);
        Some(move || {
            guard(|| {
                let (paper, overlay) = baya_pdf_edit::objects::image_drag_layers(cos, page, &images).map_err(|e| e.to_string())?;
                let render = |doc, transparent| {
                    let bytes = craft_pdf::cos::write_incremental(doc, &Default::default()).map_err(|e| e.to_string())?;
                    render_one(&Arc::new(bytes), &RenderConfig { transparent, ..config.clone() }, page, scale)
                };
                Ok((render(&paper, false)?, render(&overlay, true)?))
            })?
        })
    }

    /// Inventory the source objects on a worker, using the document revision at the time of selection.
    pub fn canvas_targets_job(&self, page: usize, images: bool) -> Option<impl FnOnce() -> CanvasTargets + Send + 'static> {
        let editor = self.editor.as_ref()?;
        let cos = editor.cos.clone();
        Some(move || {
            guard(|| {
                if images {
                    (vec![], baya_pdf_edit::page_images(&cos, page).unwrap_or_default(), vec![])
                } else {
                    let blocks = baya_pdf_edit::text_blocks(&cos, page).unwrap_or_default();
                    let frames = crate::text_frame::frames(&cos, page, &blocks);
                    (blocks, vec![], frames)
                }
            })
            .unwrap_or_default()
        })
    }

    /// Render a proposed content edit without updating history or the working document.
    /// The desktop canvas uses this for exact typography and image stacking in draft mode.
    /// The final flag indicates draft text extending beyond the page crop.
    pub fn canvas_draft_job(
        &self,
        page: usize,
        edit: crate::Edit,
        scale: f32,
    ) -> Result<impl FnOnce() -> Result<CanvasDraft, String> + Send + 'static, String> {
        let job = self.canvas_draft(page, edit, scale, false)?;
        Ok(move || job().map(|(draft, _)| draft))
    }

    /// Render the exact prospective picture edit and identify its resulting placement.
    pub fn canvas_picture_draft_job(
        &self,
        page: usize,
        edit: Edit,
        scale: f32,
    ) -> Result<impl FnOnce() -> Result<PicturePreview, String> + Send + 'static, String> {
        let job = self.canvas_draft(page, edit, scale, true)?;
        Ok(move || job().map(|((rendered, _, _), target)| (rendered, target)))
    }

    fn canvas_draft(
        &self,
        page: usize,
        edit: Edit,
        scale: f32,
        track_picture: bool,
    ) -> Result<impl FnOnce() -> Result<CanvasDraftWithPlacement, String> + Send + 'static, String> {
        use crate::edit::{EditCtx, check_permission};
        let editor = self.editor.as_ref().ok_or("This document cannot be edited.")?;
        if let Some(permissions) = editor.cos.permissions() {
            check_permission(&edit, &permissions).map_err(|error| error.to_string())?;
        }
        let page_info = self.info.pages.get(page).ok_or("This page is no longer available.")?.clone();
        let mut cos = editor.cos.clone();
        let config = self.config.clone();
        Ok(move || {
            guard(|| {
                let mut edit = edit;
                let mut bounds = None;
                let mut overflow = false;
                if let crate::Edit::EditTextBlock { page, block, text, style } = &mut edit {
                    if style.cover.is_none()
                        && let Some(block) = baya_pdf_edit::text_blocks(&cos, *page).ok().and_then(|blocks| blocks.into_iter().nth(*block))
                        && block.invisible
                        && let Some((paper, ink)) = crate::scan_colours::sample(&cos, &page_info, *page, &block)
                    {
                        style.changed_words_only = *style == baya_pdf_edit::BlockStyle::default();
                        style.cover = Some(paper);
                        style.color = style.color.or(Some(ink));
                    }
                    let layout = baya_pdf_edit::text::text_edit_layout(&cos, *page, *block, text, style).map_err(|error| error.to_string())?;
                    let crop = page_info.crop.map(f64::from);
                    bounds = layout.draft_rect;
                    overflow = bounds
                        .is_some_and(|rect| rect[0] < crop[0] - 0.5 || rect[1] < crop[1] - 0.5 || rect[2] > crop[2] + 0.5 || rect[3] > crop[3] + 0.5);
                }
                let before = track_picture.then(|| PictureBefore::capture(&cos, page, &edit)).flatten();
                crate::session::run_checked_edit(&mut cos, &edit, &mut EditCtx::new(None, 0)).map_err(|error| error.to_string())?;
                let placement = before.and_then(|before| before.placement(&cos, page));
                let bytes =
                    Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|error| error.to_string())?);
                Ok(((render_one(&bytes, &config, page, scale)?, bounds, overflow), placement))
            })?
        })
    }
}

impl Document {
    /// Decode the selected image using the same formats as PDF image insertion, then
    /// downsample for interactive placement. Full-resolution source bytes are used when the placement is committed.
    pub fn canvas_image_thumbnail(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
        use craft_image_codecs::{DecodeOptions, Limits};
        let options = DecodeOptions { limits: Limits { max_pixels: 32_000_000, max_alloc: 160_000_000, ..Default::default() }, ..Default::default() };
        let image = craft_image_codecs::decode_with(bytes, &options).map_err(|error| error.to_string())?;
        let (width, height) = (image.width(), image.height());
        let [out_w, out_h] = [width, height].map(|n| ((u64::from(n) * 768).div_ceil(u64::from(width.max(height).max(768)))) as u32);
        let rgba = image.to_rgba8();
        if (width, height) == (out_w, out_h) {
            return Ok((width, height, rgba));
        }
        let mut thumbnail = Vec::with_capacity(out_w as usize * out_h as usize * 4);
        for y in 0..out_h {
            for x in 0..out_w {
                let offset = ((u64::from(y) * u64::from(height) / u64::from(out_h)) * u64::from(width)
                    + u64::from(x) * u64::from(width) / u64::from(out_w)) as usize
                    * 4;
                thumbnail.extend_from_slice(&rgba[offset..offset + 4]);
            }
        }
        Ok((out_w, out_h, thumbnail))
    }
}

#[cfg(test)]
mod canvas_tests {
    use crate::{BlockStyle, Edit, FontFamily, ImageEdit, Session};
    use std::sync::Arc;

    #[test]
    fn clipping_a_moved_vector_does_not_identify_its_neighbour_as_the_selection() {
        let mut session = Session::new();
        let pdf = baya_pdf_testkit::Pdf::new()
            .objs([
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
            ])
            .stream("", "q 0 0 80 200 re W n 10 30 30 40 re f Q 140 120 30 30 re f")
            .build();
        let id = session.open_new("Clipped.pdf", Arc::new(pdf)).unwrap();
        let doc = session.get(id).unwrap();
        let edit = Edit::MoveVectorArtwork { page: 0, index: 0, rect: [100., 30., 130., 70.] };
        let (_, placement) = doc.canvas_picture_draft_job(0, edit.clone(), 0.5).unwrap()().unwrap();
        assert!(placement.is_none());
        session.apply(id, edit).unwrap();
        let remaining = session.get(id).unwrap().canvas_vectors_job(0).unwrap()();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].rect, [140., 120., 170., 150.]);
    }

    #[test]
    fn canvas_draft_checks_text_bounds_and_does_not_change_history() {
        let mut session = Session::new();
        let input = session.create_from_text("Draft", "An original line of text.").unwrap();
        let id = session.open("draft.pdf", None, input, None).unwrap();
        let doc = session.get(id).unwrap();
        let block = doc.text_blocks(0).iter().position(|block| block.text.contains("original")).unwrap();
        let edit = Edit::EditTextBlock {
            page: 0,
            block,
            text: "A shorter line".into(),
            style: BlockStyle { family: Some((FontFamily::Helvetica, true, false)), size: Some(10.), ..Default::default() },
        };
        let (rendered, rect, overflow) = doc.canvas_draft_job(0, edit.clone(), 0.5).unwrap()().unwrap();
        assert!(rendered.width > 0 && rect.is_some() && !overflow);
        assert!(doc.can_undo().is_none());
        assert!(doc.text_blocks(0)[block].text.contains("original"));

        let too_tall =
            Edit::EditTextBlock { page: 0, block, text: "Too tall\n".repeat(18), style: BlockStyle { size: Some(80.), ..Default::default() } };
        let (_, _, overflow) = doc.canvas_draft_job(0, too_tall, 0.25).unwrap()().unwrap();
        assert!(overflow, "A draft that crosses the page edge must not be applied.");

        session.apply(id, edit).unwrap();
        let reopened = session.open("copy.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        assert!(session.get(reopened).unwrap().text_lines(0).iter().any(|line| line.text.contains("shorter") && line.bold));
        session.undo(id).unwrap();
        assert!(session.get(id).unwrap().text_blocks(0)[block].text.contains("original"));
    }

    #[test]
    fn image_drag_reveals_artwork_and_lifts_both_pictures_once() {
        let mut session = Session::new();
        let input = session.create_blank(200., 300., 1).unwrap();
        let id = session.open("layers.pdf", None, input, None).unwrap();
        for (color, rect) in
            [([15, 25, 230], [0., 0., 200., 300.]), ([230, 25, 15], [20., 240., 80., 280.]), ([15, 230, 25], [110., 240., 180., 280.])]
        {
            let picture = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, color.repeat(4)).unwrap();
            let bytes = craft_image_codecs::encode(&picture, craft_image_codecs::Format::Png, &Default::default()).unwrap();
            session.apply(id, Edit::AddImage { page: 0, rect: Some(rect), name: "picture.png".into(), bytes: Arc::new(bytes) }).unwrap();
        }
        let doc = session.get(id).unwrap();
        let (paper, overlay) = doc.image_drag_job(0, doc.page_images(0)[1..].to_vec(), 1.).unwrap()().unwrap();
        for (x, channel) in [(30, 0), (120, 1)] {
            let offset = (30 * paper.width as usize + x) * 4;
            assert!(paper.rgba[offset + 2] > 200 && paper.rgba[offset + channel] < 50);
            assert!(overlay.rgba[offset + channel] > 200 && overlay.rgba[offset + 2] < 50);
            assert_eq!(overlay.rgba[offset + 3], 255);
        }
        assert_eq!(overlay.rgba[(30 * overlay.width as usize + 95) * 4 + 3], 0);
        assert_eq!(doc.page_images(0).len(), 3);
    }

    #[test]
    fn canvas_image_preview_and_saved_move_keep_display_geometry() {
        let mut session = Session::new();
        let input = session.create_blank(200., 300., 1).unwrap();
        let id = session.open("blank.pdf", None, input, None).unwrap();
        let picture = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, [230, 20, 25].repeat(4)).unwrap();
        let bytes = craft_image_codecs::encode(&picture, craft_image_codecs::Format::Png, &Default::default()).unwrap();
        let edit = Edit::AddImage { page: 0, rect: Some([20., 240., 80., 280.]), name: "red.png".into(), bytes: Arc::new(bytes) };
        let doc = session.get(id).unwrap();
        let (rendered, ..) = doc.canvas_draft_job(0, edit.clone(), 1.).unwrap()().unwrap();
        let offset = (30 * rendered.width as usize + 30) * 4;
        assert!(rendered.rgba[offset] > 200 && rendered.rgba[offset + 1] < 50);
        assert!(doc.page_images(0).is_empty());
        session.apply(id, edit).unwrap();
        let doc = session.get(id).unwrap();
        let first = doc.page_images(0)[0].rect;
        let (paper, overlay) = doc.image_drag_job(0, doc.page_images(0), 1.).unwrap()().unwrap();
        assert_eq!(&paper.rgba[offset..offset + 4], &[255; 4]);
        assert!(overlay.rgba[offset] > 200 && overlay.rgba[offset + 1] < 50);
        assert_eq!(overlay.rgba[offset + 3], 255);
        assert_eq!(overlay.rgba[3], 0);
        assert_eq!(doc.page_images(0)[0].rect, first);
        session.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([90., 115., 175., 163.]) }).unwrap();
        let bytes = session.save_bytes(id).unwrap();
        let reopened = session.open("moved.pdf", None, bytes, None).unwrap();
        assert_eq!(session.get(reopened).unwrap().page_images(0)[0].rect, [90., 115., 175., 163.]);
        session.undo(id).unwrap();
        assert_eq!(session.get(id).unwrap().page_images(0)[0].rect, first);
    }
}
