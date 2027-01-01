use super::*;

impl Editor {
    pub(in crate::content) fn refresh_paragraph(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let page = self.page();
        let Some(info) = self.doc().and_then(|d| d.info.pages.get(page)).cloned() else {
            return;
        };
        let Some(Draft::Text(d)) = self.content.draft.as_mut() else {
            return;
        };
        self.content.ticket.fetch_add(1, Ordering::Relaxed);
        d.preview.check();
        self.content.continuation.cancel_text_action();
        if !d.changed(cx) {
            if self.content.continuation.command().is_some() {
                cx.defer_in(w, |editor, w, cx| {
                    if let Some(pending) = editor.content.continuation.take_command() {
                        pending.resume(editor, w, cx);
                    }
                });
            }
            d.format = FormatIntent::KeepDraft;
            if d.format_history
                .as_ref()
                .is_some_and(|h| !h.undo.is_empty() || !h.redo.is_empty())
            {
                d.show_committed_format(w, cx);
                cx.notify();
                return;
            }
            if d.index.is_some() {
                d.area = d.original;
            }
            d.preview =
                DraftPreview::original(d.area, d.index.map(|_| d.source.editor_text.clone()));
            d.glyphs = self
                .preview
                .text(page)
                .map(|layer| {
                    cell_map(
                        &d.previous,
                        layer,
                        user_to_view(&info, d.source.rect),
                        d.area,
                    )
                })
                .unwrap_or_default();
            cx.notify();
            return;
        }
        if let Some(width) = d.style.width {
            d.area = d.area.with_size([width / unit(&info), d.area.size[1]]);
        }
        d.show_validation |= self.content.continuation.command().is_some();
        // Keep only the newest draft while the worker finishes its current render.
        if d.render.ticket().is_none() {
            self.render_paragraph(info, w, cx);
        }
        cx.notify();
    }

    fn render_paragraph(&mut self, info: PageInfo, w: &mut Window, cx: &mut Context<Self>) {
        let page = self.page();
        let version = self.content.ticket.clone();
        let ticket = version.load(Ordering::Relaxed);
        let Some(Draft::Text(d)) = self.content.draft.as_mut() else {
            return;
        };
        d.render = ParagraphWork::Rendering { ticket };
        let rendered_area = d.area;
        let request = plan::Paragraph {
            page,
            block: d.index,
            area: d.area,
            original: d.original,
            frame: d.frame,
            invisible: d.source.invisible,
            text: d.input.read(cx).value().to_string(),
            style: d.style.clone(),
            reflow: d.reflow,
            imports: d.imports.clone(),
        }
        .request(&info);
        let scale = preview_scale(&info, self.scale, w.scale_factor());
        let rendered_text = request.text.clone();
        let Some(doc) = self.doc() else { return };
        let current = move || version.load(Ordering::Relaxed) == ticket;
        let (send, pixels) = async_channel::bounded(1);
        let source = match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) => draft.format_history.as_ref().map(|h| &h.source),
            _ => None,
        };
        let job = doc.paragraph_job_from(
            source,
            request,
            scale,
            current.clone(),
            move |page, _, reflowed| {
                let image = raster(page.width, page.height, page.rgba.to_vec())
                    .map_err(|e| e.to_string())?;
                let _ = send.try_send((image, reflowed));
                Ok(())
            },
        );
        let work = cx.background_spawn(async move {
            let result = job.and_then(|job| job());
            if !current() {
                return None;
            }
            Some(result.map(|p| {
                let error = p.overflow.then(|| {
                    "Text extends beyond the page. Widen the box, shorten the text or reduce the size.".to_owned()
                });
                let result = ParagraphResult {
                    bounds: p.bounds,
                    edit: p.edit,
                    prepared: p.prepared,
                    after: PageAfterEdit {
                        blocks: p.blocks,
                        frames: p.frames,
                        layer: p.rendered.text,
                    },
                    moved: p.moved,
                };
                (result, error)
            }))
        });
        cx.spawn_in(w, async move |editor, cx| {
            if let Ok((image, reflowed)) = pixels.recv().await {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) == ticket
                        && let Some(Draft::Text(d)) = editor.content.draft.as_mut()
                        && d.render.ticket() == Some(ticket)
                    {
                        // The old glyph positions no longer describe the displayed raster.
                        d.preview.show_raster(image, rendered_area, reflowed);
                        cx.notify();
                    }
                });
            }
            let result = work.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(Draft::Text(d)) = editor.content.draft.as_mut() else {
                        return;
                    };
                    if d.render.ticket() != Some(ticket) {
                        return;
                    }
                    d.render = ParagraphWork::Idle;
                    let Some(result) =
                        result.filter(|_| editor.content.ticket.load(Ordering::Relaxed) == ticket)
                    else {
                        if d.preview.checking() {
                            editor.render_paragraph(info, w, cx);
                        }
                        return;
                    };
                    match result {
                        Ok((result, error)) => {
                            let bounds = result
                                .bounds
                                .map(|r| user_to_view(&info, r))
                                .unwrap_or_else(|| rendered_area.bounds());
                            let mapping_is_current =
                                d.area == rendered_area && d.transform().is_none();
                            d.remap(
                                &rendered_text,
                                result.after.layer.as_deref(),
                                bounds,
                                rendered_area,
                            );
                            d.preview
                                .resolve_mapping(mapping_is_current.then_some(PaintedText {
                                    value: rendered_text,
                                    area: d.area,
                                }));
                            d.preview.resolve(result, error);
                        }
                        Err(e) => {
                            d.preview.fail(e);
                        }
                    }
                    if d.transform() == Some(Control::Rotate) && d.area != rendered_area {
                        if !d.changed(cx) {
                            editor.refresh_paragraph(w, cx);
                            return;
                        }
                        d.preview.check();
                        editor.render_paragraph(info, w, cx);
                        cx.notify();
                        return;
                    }
                    let commit_format =
                        d.format == FormatIntent::ApplyAfterPreview && d.transform().is_none();
                    editor.finish_paragraph_preview(commit_format, &info, w, cx);
                })
            });
        })
        .detach();
    }
    fn finish_paragraph_preview(
        &mut self,
        commit_format: bool,
        info: &PageInfo,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let continuation = std::mem::take(&mut self.content.continuation);
        if commit_format {
            self.apply_text_format(false, w, cx);
        }
        if let FormatProgress::WaitingForPreview = self.run_queued_text_format(w, cx) {
            self.content.continuation = continuation;
            return;
        }
        match continuation {
            DraftContinuation::Idle => {}
            DraftContinuation::ResumeCommand(command) => {
                command.resume(self, w, cx);
                return;
            }
            DraftContinuation::ApplyText { allow_overlap } => {
                self.apply_draft(w, cx, allow_overlap);
            }
            DraftContinuation::ApplyTextThenClick { at, event } => {
                let target = (self.pdf_active(), self.page(), self.tool);
                self.apply_draft(w, cx, false);
                if self.content.draft.is_none()
                    && self.dialog.is_none()
                    && target == (self.pdf_active(), self.page(), self.tool)
                {
                    self.text_down(at, info, &event, w, cx);
                    self.text_up(w, cx);
                }
            }
        }
        cx.notify();
    }
}
