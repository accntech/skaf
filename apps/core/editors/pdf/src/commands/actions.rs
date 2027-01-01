use super::*;

impl Editor {
    pub(super) fn step_command_history(
        &mut self,
        undo: bool,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        if self.can_step_text_format(undo, cx) {
            self.step_text_format(undo, window, cx)?;
            return Ok(false);
        }
        if self.step_picture_history(undo, cx)? {
            return Ok(false);
        }
        let doc = self.doc().context("Open a PDF first.")?;
        let id = doc.id;
        let inspected = self.markup.inspected_comment(doc);
        let (same_pages, label) = if undo {
            if doc.can_undo().is_none() {
                return Ok(false);
            }
            let same_pages = doc.undo_preserves_pages();
            (same_pages, self.workspace.primary.session.undo(id)?)
        } else {
            if doc.can_redo().is_none() {
                return Ok(false);
            }
            let same_pages = doc.redo_preserves_pages();
            (same_pages, self.workspace.primary.session.redo(id)?)
        };
        if same_pages {
            self.preview.invalidate();
            self.reset_page_selection(page, cx);
            if label.as_str() == markup::FORMAT_MARKUP_LABEL
                && let Some((page, index)) = inspected
            {
                self.format_existing(page, index, window, cx)?;
            }
            self.refresh_after_change(cx);
        } else {
            self.changed(page, cx);
        }

        Ok(true)
    }
}

impl Editor {
    pub(super) fn insert_blank_after(&mut self, page: usize, cx: &mut Context<Self>) -> Result<()> {
        let p = &self.doc().context("No document")?.info.pages[page];
        self.edit(
            Edit::InsertBlankPage {
                at: page + 1,
                width: p.width as f64,
                height: p.height as f64,
            },
            cx,
        )?;
        self.goto(page + 1, cx);

        Ok(())
    }

    pub(super) fn delete_command_pages(
        &mut self,
        pages: Vec<usize>,
        first: usize,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if pages.len() >= self.count() {
            self.message("Keep at least one page in the document.", cx);
            return Ok(());
        }
        self.edit(Edit::DeletePages { pages }, cx)?;
        self.goto(first, cx);
        self.message_with_undo("Pages deleted", cx);

        Ok(())
    }

    pub(super) fn select_page_or_text(
        &mut self,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.grid() {
            self.selection = (0..self.count()).collect();
            self.sync_organizer_range(window, cx);
        } else if let Some(t) = self.preview.text(page) {
            self.selected_text = Some(0..t.glyphs.len());
        }
    }

    pub(super) fn copy_selected_text(&mut self, page: usize, cx: &mut Context<Self>) -> Result<()> {
        self.doc().context("No document")?.check_copying()?;
        if let (Some(t), Some(range)) = (self.preview.text(page), self.selected_text.clone()) {
            cx.write_to_clipboard(ClipboardItem::new_string(t.text_of(range)));
            self.message("Text copied", cx);
        }

        Ok(())
    }

    pub(super) fn compress_document(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let id = self.id()?;
        let old = self.doc().context("No document")?.bytes.len();
        let (data, _, _) = self.workspace.primary.session.reduced_bytes(id)?;
        if data.len() >= old {
            self.message(
                format!(
                    "Already compact · {} before, {} after. No copy saved.",
                    document::size_label(old),
                    document::size_label(data.len())
                ),
                cx,
            );
        } else {
            self.show(Form::Compressed(data, old), window, cx);
        }

        Ok(())
    }

    pub(super) fn toggle_layer(
        &mut self,
        i: usize,
        page: usize,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("No document")?;
        let layer = doc.info.layers.get(i).context("Layer not found")?;
        ensure!(
            self.workspace
                .primary
                .session
                .set_layer_visible(doc.id, i, !layer.visible),
            "The layer could not be changed."
        );
        self.changed(page, cx);

        Ok(())
    }

    pub(super) fn export_attachment(
        &mut self,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("No document")?;
        doc.check_copying()?;
        let att = doc
            .info
            .attachments
            .get(i)
            .context("Attachment not found")?;
        let data =
            skaf_pdf_engine::render::attachment_data(&doc.bytes, doc.password.as_deref(), att)
                .map_err(anyhow::Error::msg)?;
        self.export(
            document::attachment_name(&att.name),
            Arc::new(data),
            window,
            cx,
        );

        Ok(())
    }

    pub fn move_pages(
        &mut self,
        pages: Vec<usize>,
        to: usize,
        cx: &mut Context<Self>,
    ) -> Result<Vec<usize>> {
        ensure!(
            !self.content.is_editing() && self.dialog.is_none() && self.comment.is_none(),
            "Finish the current action before moving pages."
        );
        let id = self.id()?;
        let count = self.count();
        let len = pages.len();
        // The PDF keeps the moved pages in their original relative order.
        let moved: BTreeSet<_> = pages.iter().copied().collect();
        self.workspace
            .primary
            .session
            .apply(id, Edit::MovePages { pages, to })?;
        let mut order: Vec<_> = (0..count).filter(|n| !moved.contains(n)).collect();
        let to = to.min(order.len());
        order.splice(to..to, moved);
        self.preview.reorder_thumbnails(&order, cx);
        self.goto(to, cx);
        self.selection = (to..to + len).collect();
        self.refresh_after_change(cx);
        Ok(order)
    }

    pub fn annotate(
        &mut self,
        shape: Shape,
        contents: String,
        mark: Option<canvas::Mark>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        // Deferred comments keep the exact appearance of the original selection.
        let style = match &mark {
            Some(mark) => mark.style().clone(),
            None if matches!(shape, Shape::Note { .. }) => self.markup.style(Tool::Note),
            None => skaf_pdf_engine::Style::default_for(&shape),
        };
        let page = self.page();
        let annotation = NewAnnotation {
            page,
            shape,
            style,
            contents,
            author: self.prefs.annotation_author().into(),
        };
        let edit =
            if matches!(annotation.shape, Shape::Note { .. }) && self.markup.print_note_icon() {
                Edit::AddPrintableNote(annotation)
            } else if let Some(canvas::Mark::Text(Tool::Underline, _, _, style)) = &mark
                && *style != skaf_pdf_engine::UnderlineStyle::Single
            {
                Edit::AddStyledUnderline {
                    annotation,
                    style: *style,
                }
            } else if let Some(canvas::Mark::Rectangle(_, corners, _)) = &mark
                && (corners.radius > 0. || corners.squircle)
            {
                Edit::AddRoundedRectangle {
                    annotation,
                    radius: corners.radius,
                    squircle: corners.squircle,
                }
            } else {
                Edit::AddAnnotation(annotation)
            };
        self.workspace.primary.session.apply(self.id()?, edit)?;
        // Annotation edits keep text, search hits and the current scroll offset valid.
        self.selected_text = None;
        self.clear_notice();
        self.preview.annotated(page, mark);
        cx.notify();
        Ok(())
    }
}
