use super::*;

#[derive(Debug)]
struct InvalidImage;

impl std::fmt::Display for InvalidImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Couldn’t open the selected image.")
    }
}

impl std::error::Error for InvalidImage {}

impl Editor {
    fn begin_image_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        ensure!(
            !self.content.is_editing() || self.clean_picture_selection(),
            "Finish the current edit before adding another image."
        );
        self.clear_notice();
        self.select_editor_tool(
            Tool::EditImage,
            crate::ui::compact_workspace(window.viewport_size().width.into()),
            window,
            cx,
        );
        Ok(())
    }

    fn place_new_image(
        &mut self,
        source: ImageSource,
        thumbnail: Arc<RenderImage>,
        area: Option<BoxFrame>,
    ) {
        self.content
            .replace_draft(Some(Draft::Image(Box::new(ImageDraft {
                thumbnail: Some(thumbnail),
                qr_code: matches!(source, ImageSource::QrCode { .. }),
                source,
                area,
                drag: None,
                preview: Default::default(),
            }))));
    }

    pub(crate) fn stage_qr_code(
        &mut self,
        area: BoxFrame,
        index: Option<usize>,
        text: String,
        qr: &qr_code::Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            self.doc().is_some_and(Document::allows_modification),
            "This document is read-only."
        );
        if let Some(index) = index {
            let doc = self.doc().context("Open a PDF first.")?;
            let old =
                added_image(doc, self.page(), index).context("The QR code is unavailable.")?;
            if old.qr_text.as_ref() == Some(&text)
                && picture::added_frame(&doc.info.pages[self.page()], old) == area
            {
                return Ok(());
            }
        }
        self.place_new_image(
            ImageSource::QrCode {
                index,
                text,
                bytes: qr.png()?,
            },
            qr.image.clone(),
            Some(area),
        );
        self.refresh_draft(window, cx);
        Ok(())
    }

    pub fn stage_image(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.begin_image_placement(window, cx)?;
        let path = path.to_owned();
        let name = document::name(&path);
        let ticket = self.content.ticket.fetch_add(1, Ordering::Relaxed) + 1;
        self.content.image_load = ImageLoad::Loading { ticket };
        let open = cx.background_spawn(async move {
            let bytes = skaf_pdf_engine::input::read(&path)?;
            let (width, height, rgba) = skaf_pdf_engine::Document::canvas_image_thumbnail(&bytes)
                .map_err(anyhow::Error::msg)
                .context(InvalidImage)?;
            let thumbnail = raster(width, height, rgba)?;
            Ok::<_, anyhow::Error>((
                ImageSource::New {
                    name,
                    bytes: Arc::new(bytes),
                    shape: [f64::from(width), f64::from(height)],
                },
                thumbnail,
            ))
        });
        cx.spawn_in(window, async move |editor, cx| {
            let result = open.await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) != ticket
                        || !editor.content.image_load.finish(ticket)
                    {
                        return;
                    }
                    match result {
                        Ok((source, thumbnail)) => editor.place_new_image(source, thumbnail, None),
                        Err(error) if error.is::<InvalidImage>() => {
                            editor.notice_error(format!("{error:#}"), cx);
                        }
                        Err(error) => editor.error(error, window, cx),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn overlapping_fields(&self, rect: Rect) -> usize {
        let page = self.page();
        let Some(doc) = self.doc() else { return 0 };
        let Some(info) = doc.info.pages.get(page) else {
            return 0;
        };
        doc.form
            .iter()
            .flat_map(|field| field.widgets.iter())
            .filter(|widget| {
                !widget.hidden
                    && widget.page == Some(page)
                    && intersects(rect, user_to_view(info, widget.rect))
            })
            .count()
    }

    pub(super) fn picture_overlaps(&self, draft: &ImageDraft) -> usize {
        if draft
            .committed()
            .is_some_and(|placement| draft.area == Some(placement.area))
        {
            return 0;
        }
        draft
            .preview
            .validation()
            .and_then(|validated| validated.placement)
            .map(|placement| placement.area)
            .or(draft.area)
            .map(BoxFrame::bounds)
            .map_or(0, |rect| self.overlapping_fields(rect))
    }

    pub(crate) fn begin_qr_edit(&mut self, index: usize, rect: Rect, cx: &mut Context<Self>) {
        self.content.replace_draft(None);
        self.prepare_picture_drag(vec![PictureTarget::Added(index)], rect, cx);
    }

    pub(crate) fn clean_picture_selection(&self) -> bool {
        matches!(self.content.draft.as_ref(), Some(Draft::Image(draft)) if draft.clean())
    }
}
