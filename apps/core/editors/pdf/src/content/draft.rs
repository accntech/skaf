use super::*;

fn is_save_command(command: &Command) -> bool {
    matches!(command, Command::Save(_) | Command::SaveTabAs(_))
}

impl Editor {
    pub(super) fn draft_edit(&self) -> Option<Edit> {
        let page = self.page();
        let doc = self.doc()?;
        let info = doc.info.pages.get(page)?;
        match self.content.draft.as_ref()? {
            Draft::Text(draft) => draft.preview.result().map(|result| result.edit.clone()),
            Draft::Image(draft) => {
                let added = match draft.committed().map(|placement| placement.target) {
                    Some(PictureTarget::Added(index)) => added_image(doc, page, index),
                    _ => None,
                };
                draft.source.edit(page, info, draft.area?, added)
            }
        }
    }

    pub(super) fn refresh_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.content.draft, Some(Draft::Text(_))) {
            self.refresh_paragraph(window, cx);
            return;
        }
        let Some(key) = self.inventory_key() else {
            return;
        };
        let page = key.1;
        let resolution = window.scale_factor().max(1.5);
        let job = self.draft_edit().and_then(|edit| {
            let doc = self.doc()?;
            let info = doc.info.pages.get(page)?;
            let scale = plan::capped_scale(info, self.scale * resolution);
            Some(
                doc.canvas_picture_draft_job(page, edit.clone(), scale)
                    .map(|job| (job, edit)),
            )
        });
        let version = self.content.ticket.clone();
        let ticket = version.fetch_add(1, Ordering::Relaxed) + 1;
        let Some(Draft::Image(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let preview = &mut draft.preview;
        let Some(job) = job else {
            *preview = PicturePreview::Idle;
            if let Some(pending) = self.content.continuation.take_command()
                && self.clean_picture_selection()
            {
                pending.resume(self, window, cx);
            }
            cx.notify();
            return;
        };
        let (job, edit) = match job {
            Ok(job) => job,
            Err(error) => {
                *preview = PicturePreview::Failed {
                    error,
                    previous: None,
                };
                self.content.cancel_pending_command();
                cx.notify();
                return;
            }
        };
        preview.check();
        let running = cx.background_spawn(async move {
            if version.load(Ordering::Relaxed) != ticket {
                return None;
            }
            Some(job().and_then(|(rendered, placement)| {
                let image = raster(rendered.width, rendered.height, rendered.rgba.to_vec())
                    .map_err(|error| error.to_string())?;
                Ok((image, placement))
            }))
        });
        cx.spawn_in(window, async move |editor, cx| {
            let Some(result) = running.await else { return };
            let _ = cx.update(|window, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) != ticket {
                        return;
                    }
                    if editor.inventory_key() != Some(key) {
                        editor.content.clear();
                        cx.notify();
                        return;
                    }
                    let Some(info) = editor
                        .doc()
                        .and_then(|doc| doc.info.pages.get(page))
                        .cloned()
                    else {
                        return;
                    };
                    let Some(Draft::Image(draft)) = editor.content.draft.as_mut() else {
                        return;
                    };
                    match result {
                        Ok((image, placement)) => {
                            let edit = PictureValidation {
                                edit,
                                key,
                                placement: placement.and_then(|(target, rect)| {
                                    let area = if matches!(target, ContentTarget::Image(_)) {
                                        draft.area?
                                    } else {
                                        BoxFrame::from_rect(user_to_view(&info, rect))
                                    };
                                    PicturePlacement::from_target(target, area, draft.qr_code)
                                }),
                            };
                            draft.preview = PicturePreview::Validated { edit, raster: image };
                            editor.apply_picture_adjustment(false, cx);
                            editor.apply_queued_picture_nudges(window, cx);
                            if !matches!(editor.content.draft.as_ref(), Some(Draft::Image(d)) if d.preview.checking())
                                && let Some(pending) = editor.content.continuation.take_command()
                                && (!editor.content.is_editing()
                                    || editor.clean_picture_selection()
                                    || is_save_command(&pending.command))
                            {
                                pending.resume(editor, window, cx);
                            }
                            editor.open_next(window, cx);
                        }
                        Err(error) => {
                            draft.preview = PicturePreview::Failed { error, previous: None };
                            editor.content.picture_nudges.clear();
                            editor.content.cancel_pending_command();
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }
}

impl Editor {
    pub(crate) fn finish_content_for_command(
        &mut self,
        command: &mut Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let document = self.doc().map(|doc| (doc.id, doc.edit_generation()));
        let page = self.page();
        let waiting = match self.content.draft.as_mut() {
            Some(Draft::Text(draft)) if draft.preview.checking() => {
                draft.show_validation = true;
                self.content.continuation.cancel_text_action();
                true
            }
            Some(Draft::Image(draft)) => draft.preview.checking() || draft.drag.is_some(),
            _ => false,
        };
        if waiting {
            if let Some(document) = document {
                self.content.continuation =
                    DraftContinuation::ResumeCommand(PendingContentCommand {
                        command: command.clone(),
                        document,
                        page,
                    });
                cx.notify();
            }
            return false;
        }
        if self.content.image_load.active()
            || matches!(self.content.draft.as_ref(), Some(Draft::Image(d)) if d.area.is_none())
        {
            self.content.clear();
        } else {
            self.apply_content_draft(w, cx, false);
        }
        if let (Some(before), Some(doc)) = (document, self.doc()) {
            command.follow_page_edit(before, doc);
        }
        if !self.content.is_editing() || self.clean_picture_selection() {
            return true;
        }
        if is_save_command(command)
            && self
                .content
                .draft
                .as_ref()
                .is_some_and(|draft| match draft {
                    Draft::Text(text) => self.text_overlaps(text),
                    Draft::Image(image) => {
                        image.preview.ready() && self.picture_overlaps(image) > 0
                    }
                })
        {
            self.show(
                Form::SaveOverlap {
                    command: Box::new(command.clone()),
                    ticket: self.content.ticket.load(Ordering::Relaxed),
                },
                w,
                cx,
            );
        }
        false
    }

    pub(crate) fn save_with_content_overlap(
        &mut self,
        command: Command,
        ticket: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.close_dialog(w, cx);
        ensure!(
            self.content.ticket.load(Ordering::Relaxed) == ticket,
            "The edit changed. Try saving again."
        );
        self.apply_content_draft(w, cx, true);
        if !self.content.is_editing() || self.clean_picture_selection() {
            self.dispatch(command, w, cx);
            self.open_next(w, cx);
        } else {
            let error = self
                .content
                .draft
                .as_ref()
                .and_then(|draft| draft.preview_error().map(String::as_str));
            anyhow::bail!(
                error
                    .unwrap_or("Couldn’t apply the edit. Try saving again.")
                    .to_owned()
            );
        }
        Ok(())
    }

    pub(super) fn apply_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        allow_overlap: bool,
    ) {
        self.content.cancel_pending_command();
        self.apply_content_draft(window, cx, allow_overlap);
        self.open_next(window, cx);
    }

    fn apply_content_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        allow_overlap: bool,
    ) {
        if matches!(self.content.draft, Some(Draft::Image(_))) {
            self.apply_picture_adjustment(allow_overlap, cx);
            return;
        }
        if let Some(Draft::Text(text)) = self.content.draft.as_mut() {
            text.show_validation = true;
            cx.notify();
            if text.preview.checking() {
                if self.content.continuation.command().is_none() {
                    self.content.continuation = DraftContinuation::ApplyText { allow_overlap };
                }
                return;
            }
            if !text.changed(cx) {
                self.close_draft(window, cx);
                return;
            }
        }
        if !self
            .content
            .draft
            .as_ref()
            .is_some_and(|d| d.preview_ready())
        {
            return;
        }
        if !allow_overlap
            && self
                .content
                .draft
                .as_ref()
                .is_some_and(|draft| match draft {
                    Draft::Text(text) => self.text_overlaps(text),
                    Draft::Image(_) => false,
                })
        {
            return;
        }
        if matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if d.has_format_source()) {
            if self.apply_text_format(allow_overlap, window, cx) {
                self.close_draft(window, cx);
            }
            return;
        }
        let Some(edit) = self.draft_edit() else {
            return;
        };
        let offset = self.canvas_scroll.offset();
        // The preview was rendered from this exact edit, including any reordered
        // text blocks. Keep it for the next click while the main raster reloads.
        let target = (self.pdf_active(), self.page());
        let (after, applied_image) = match self.content.draft.as_mut() {
            Some(Draft::Text(text)) => (
                text.preview.take_ready().map(|result| result.after),
                text.preview.image().cloned(),
            ),
            _ => (None, None),
        };
        match self.edit(edit, cx) {
            Ok(()) => {
                self.content.clear();
                if target == (self.pdf_active(), self.page()) {
                    self.install_text_preview(target.1, after, applied_image, cx);
                }
                self.canvas_scroll.set_offset(offset);
                window.focus(&self.focus, cx);
            }
            Err(error) => {
                if let Some(draft) = self.content.draft.as_mut() {
                    draft.fail_preview(error.to_string());
                }
            }
        }
        cx.notify();
    }
}

impl Editor {
    pub(super) fn install_text_preview(
        &mut self,
        page: usize,
        after: Option<text::PageAfterEdit>,
        image: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(image) = image {
            self.preview.show_applied_raster(page, image, cx);
        }
        if let Some(after) = after
            && let Some(key) = self.inventory_key()
        {
            self.content.inventory = InventoryState::Ready(Inventory {
                key,
                blocks: after.blocks,
                frames: after.frames,
                images: vec![],
                qr_images: BTreeSet::new(),
                vectors: vec![],
            });
            self.preview.text = after.layer.map(|layer| (key.1, layer));
        }
    }

    pub(super) fn cancel_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_draft(window, cx);
        self.open_next(window, cx);
    }

    fn close_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.content.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn delete_selected_content(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let page = self.page();
        let (edit, message) = match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) if self.text_drag_mode() => {
                let Some((block, _)) = draft.committed_target() else {
                    return false;
                };
                (
                    Edit::EditTextBlock {
                        page,
                        block,
                        text: String::new(),
                        style: BlockStyle::default(),
                    },
                    "Text deleted",
                )
            }
            Some(Draft::Image(draft)) => {
                let Some(original) = draft.committed() else {
                    return false;
                };
                let edit = match original.target {
                    PictureTarget::Vector(index) => Edit::DeleteVectorArtwork { page, index },
                    PictureTarget::Image(index) => Edit::EditPageImage {
                        page,
                        index,
                        change: ImageEdit::Delete,
                    },
                    PictureTarget::Added(index) => Edit::DeleteContent { page, index },
                };
                (edit, "Object deleted")
            }
            _ => return false,
        };
        match self.apply_canvas_deletion(edit, message, cx) {
            Ok(()) => self.open_next(w, cx),
            Err(error) => self.notice_error(error, cx),
        }
        true
    }
}
