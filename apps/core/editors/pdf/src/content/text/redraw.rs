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
        d.edit = None;
        d.after = None;
        d.prepared = None;
        d.apply_when_ready = None;
        d.moved.clear();
        if !d.changed(cx) {
            if self.content.pending_command.is_some() {
                cx.defer_in(w, |editor, w, cx| {
                    if let Some(pending) = editor.content.pending_command.take() {
                        pending.resume(editor, w, cx);
                    }
                });
            }
            d.format_pending = false;
            if d.format_history
                .as_ref()
                .is_some_and(|h| !h.undo.is_empty() || !h.redo.is_empty())
            {
                d.show_committed_format(w, cx);
                cx.notify();
                return;
            }
            d.preview = DraftPreview::default();
            d.painted_reflowed = false;
            if d.index.is_some() {
                d.area = d.original;
            }
            d.painted_area = d.area;
            d.painted_text = d.index.map(|_| PaintedText {
                value: d.source.editor_text.clone(),
                area: d.area,
            });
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
        d.show_validation |= self.content.pending_command.is_some();
        d.preview.checking = true;
        d.preview.error = None;
        // Keep only the newest draft while the worker finishes its current render.
        if d.rendering.is_none() {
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
        d.rendering = Some(ticket);
        let rendered_area = d.area;
        let request = plan::Paragraph {
            page,
            block: d.index,
            area: d.area,
            original: d.original,
            framed: d.framed,
            saved_frame: d.saved_frame,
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
                let preview = DraftPreview {
                    bounds: p.bounds,
                    error,
                    ..Default::default()
                };
                let after = PageAfterEdit {
                    blocks: p.blocks,
                    frames: p.frames,
                    layer: p.rendered.text,
                };
                (preview, p.edit, p.prepared, after, p.moved)
            }))
        });
        cx.spawn_in(w, async move |editor, cx| {
            if let Ok((image, reflowed)) = pixels.recv().await {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) == ticket
                        && let Some(Draft::Text(d)) = editor.content.draft.as_mut()
                        && d.rendering == Some(ticket)
                    {
                        d.preview.image = Some(image);
                        d.painted_area = rendered_area;
                        // The old glyph positions no longer describe the displayed raster.
                        d.painted_text = None;
                        d.painted_reflowed = reflowed;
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
                    if d.rendering != Some(ticket) {
                        return;
                    }
                    d.rendering = None;
                    let Some(result) =
                        result.filter(|_| editor.content.ticket.load(Ordering::Relaxed) == ticket)
                    else {
                        if d.preview.checking {
                            editor.render_paragraph(info, w, cx);
                        }
                        return;
                    };
                    match result {
                        Ok((mut preview, edit, prepared, after, moved)) => {
                            let bounds = preview
                                .bounds
                                .map(|r| user_to_view(&info, r))
                                .unwrap_or_else(|| rendered_area.bounds());
                            let mapping_is_current =
                                d.area == rendered_area && d.transform().is_none();
                            d.remap(
                                &rendered_text,
                                after.layer.as_deref(),
                                bounds,
                                rendered_area,
                            );
                            if mapping_is_current {
                                d.painted_area = d.area;
                            }
                            d.painted_text = mapping_is_current.then_some(PaintedText {
                                value: rendered_text,
                                area: d.area,
                            });
                            preview.image = d.preview.image.take();
                            d.preview = preview;
                            d.after = Some(after);
                            d.edit = Some(edit);
                            d.prepared = Some(prepared);
                            d.moved = moved;
                        }
                        Err(e) => {
                            d.preview.checking = false;
                            d.preview.error = Some(e);
                        }
                    }
                    if d.transform() == Some(Control::Rotate) && d.area != rendered_area {
                        if !d.changed(cx) {
                            editor.refresh_paragraph(w, cx);
                            return;
                        }
                        d.preview.checking = true;
                        d.preview.error = None;
                        editor.render_paragraph(info, w, cx);
                        cx.notify();
                        return;
                    }
                    let apply = d.apply_when_ready.take();
                    let pending = editor.content.pending_command.take();
                    if d.format_pending && d.transform().is_none() {
                        editor.apply_text_format(false, w, cx);
                    }
                    if editor.run_queued_text_format(w, cx) {
                        if let Some(Draft::Text(d)) = editor.content.draft.as_mut() {
                            d.apply_when_ready = apply;
                        }
                        editor.content.pending_command = pending;
                        return;
                    }
                    if let Some(pending) = pending {
                        pending.resume(editor, w, cx);
                        return;
                    }
                    match apply {
                        Some(TextApply::Apply(allow_overlap)) => {
                            editor.apply_draft(w, cx, allow_overlap);
                        }
                        Some(TextApply::ClickPage(at, ev)) => {
                            let target = (editor.pdf_active(), editor.page(), editor.tool);
                            editor.apply_draft(w, cx, false);
                            if editor.content.draft.is_none()
                                && editor.dialog.is_none()
                                && target == (editor.pdf_active(), editor.page(), editor.tool)
                            {
                                editor.text_down(at, &info, &ev, w, cx);
                                editor.text_up(w, cx);
                            }
                        }
                        None => (),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}
