use super::*;

impl Editor {
    pub(super) fn apply_picture_adjustment(&mut self, allow_overlap: bool, cx: &mut Context<Self>) {
        let Some(Draft::Image(draft)) = self.content.draft.as_ref() else {
            return;
        };
        let PicturePreview::Validated {
            edit: validated,
            raster,
        } = &draft.preview
        else {
            return;
        };
        let key = validated.key;
        if draft.drag.is_some()
            || self.inventory_key() != Some(key)
            || (!allow_overlap && self.picture_overlaps(draft) > 0)
        {
            return;
        }
        let edit = validated.edit.clone();
        let mut step = PictureStep {
            before: draft.committed(),
            after: validated.placement,
        };
        // QR codes always use the added item so that resizing retains their text.
        // Regular pictures also use it when clipping prevents inventory lookup.
        let (id, page, _, _) = key;
        let Some(doc) = self.doc() else { return };
        let added = if step.after.is_none() {
            match &edit {
                Edit::AddImage { .. } | Edit::SetQrCode { index: None, .. } => {
                    Some(doc.added().iter().filter(|item| item.page == page).count())
                }
                Edit::SetQrCode {
                    index: Some(index), ..
                } => {
                    step.before = added_image(doc, page, *index).map(|image| PicturePlacement {
                        qr_code: true,
                        target: PictureTarget::Added(*index),
                        area: picture::added_frame(&doc.info.pages[page], image),
                    });
                    Some(*index)
                }
                Edit::UpdateContent { index, .. } => Some(*index),
                _ => None,
            }
        } else {
            None
        };
        let qr_code = draft.qr_code;
        let image = raster.clone();
        let placed = match &draft.source {
            ImageSource::New { .. } | ImageSource::QrCode { index: None, .. }
                if self.preview.main_ready(page) =>
            {
                self.preview.image(page, true).zip(draft.thumbnail.clone())
            }
            _ => None,
        };
        let replaces_code = matches!(edit, Edit::SetQrCode { index: Some(_), .. });
        if let Err(error) = self.workspace.primary.session.apply(id, edit) {
            if let Some(Draft::Image(draft)) = self.content.draft.as_mut() {
                draft.preview.fail(error.to_string());
            }
            self.content.picture_nudges.clear();
            cx.notify();
            return;
        }

        if let Some(index) = added
            && let Some(doc) = self.doc()
            && let Some(image) = added_image(doc, page, index)
        {
            step.after = Some(PicturePlacement {
                qr_code,
                target: PictureTarget::Added(index),
                area: picture::added_frame(&doc.info.pages[page], image),
            });
        }
        if let Some(next_key) = self.inventory_key() {
            let mut history = self
                .content
                .picture_history
                .take()
                .filter(|history| history.key == key)
                .unwrap_or(PictureHistory {
                    key,
                    undo: Vec::new(),
                    redo: Vec::new(),
                });
            if let (Some(placement), Some((paper, thumbnail))) = (step.after, placed) {
                self.remember_placement(next_key, placement, paper, thumbnail, cx);
            } else if replaces_code {
                self.discard_picture_drag(cx);
            } else {
                self.follow_placement(key, next_key, step);
            }
            history.key = next_key;
            self.content
                .replace_draft(step.after.map(PicturePlacement::draft));
            history.undo.push(step);
            if self
                .doc()
                .is_some_and(|doc| history.undo.len() > doc.undo_depth())
            {
                history.undo.remove(0);
            }
            history.redo.clear();
            self.content.picture_history = Some(history);
        }
        self.preview.invalidate();
        self.preview.show_applied_raster(page, image, cx);
        self.prepare_content_targets(cx);
        self.refresh_after_change(cx);
        cx.notify();
    }

    pub(crate) fn step_picture_history(
        &mut self,
        undo: bool,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let Some(key) = self.inventory_key() else {
            return Ok(false);
        };
        let Some(history) = self
            .content
            .picture_history
            .as_mut()
            .filter(|history| history.key == key)
        else {
            return Ok(false);
        };
        let (from, to) = if undo {
            (&mut history.undo, &mut history.redo)
        } else {
            (&mut history.redo, &mut history.undo)
        };
        let Some(step) = from.last().copied() else {
            return Ok(false);
        };
        if undo {
            self.workspace.primary.session.undo(key.0)?;
        } else {
            self.workspace.primary.session.redo(key.0)?;
        }
        from.pop();
        self.content.locked = None;
        self.content.picture_nudges.clear();
        to.push(step);
        if let Some(generation) = self
            .workspace
            .primary
            .session
            .get(key.0)
            .map(Document::edit_generation)
        {
            history.key.2 = generation;
        }
        self.content.replace_draft(
            (if undo { step.before } else { step.after }).map(PicturePlacement::draft),
        );
        self.preview.invalidate();
        self.prepare_content_targets(cx);
        self.refresh_after_change(cx);
        cx.notify();
        Ok(true)
    }
}

impl Editor {
    pub(super) fn nudge_image(
        &mut self,
        movement: [f64; 2],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(size) = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .map(|page| [f64::from(page.width), f64::from(page.height)])
        else {
            return false;
        };
        let Some(Draft::Image(draft)) = self.content.draft.as_mut() else {
            return false;
        };
        let Some(area) = draft.area.filter(|_| draft.drag.is_none()) else {
            return false;
        };
        if draft.preview.checking() {
            self.content.picture_nudges.push_back(movement);
        } else {
            let moved = area.drag(Control::Move, [0.; 2], movement, false, size);
            if moved != area {
                draft.area = Some(moved);
                self.refresh_draft(w, cx);
            }
        }
        true
    }

    pub(super) fn apply_queued_picture_nudges(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        while let Some(movement) = self.content.picture_nudges.pop_front() {
            if !self.nudge_image(movement, w, cx) {
                self.content.picture_nudges.clear();
                return;
            }
            if matches!(self.content.draft.as_ref(), Some(Draft::Image(draft)) if draft.preview.checking())
            {
                return;
            }
        }
    }

    pub(super) fn center_image(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(size) = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .map(|page| [f64::from(page.width), f64::from(page.height)])
        else {
            return;
        };
        let Some(Draft::Image(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let ImageSource::New { shape, .. } = &draft.source else {
            return;
        };
        let [width, height] = dimensions(image_box([0., 0.], *shape, size));
        draft.area = Some(BoxFrame::from_rect(move_within(
            [0., 0., width, height],
            [(size[0] - width) / 2., (size[1] - height) / 2.],
            size,
        )));
        self.refresh_draft(w, cx);
    }
}
