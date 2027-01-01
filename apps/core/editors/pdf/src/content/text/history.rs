use super::*;

impl Editor {
    pub(in crate::content) fn start_format_history(&mut self) {
        let Some(Draft::Text(draft)) = self.content.draft.as_ref() else {
            return;
        };
        if draft.format_history.is_some() {
            return;
        }
        let Some(source) = self.doc().and_then(Document::paragraph_source) else {
            return;
        };
        let original_blocks = self
            .inventory()
            .map(|items| items.blocks.clone())
            .unwrap_or_default();
        let glyphs = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .and_then(|info| {
                self.preview.text(self.page()).map(|layer| {
                    cell_map(
                        &draft.source.editor_text,
                        layer,
                        user_to_view(info, draft.source.rect),
                        draft.original,
                    )
                })
            })
            .unwrap_or_default();
        let applied = FormatState {
            text: draft.source.editor_text.clone(),
            style: BlockStyle::default(),
            area: draft.original,
            frame: draft.frame.original(),
            index: draft.index,
            bounds: draft.source.rect,
            glyphs,
        };
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        draft.format_history = Some(FormatHistory {
            source,
            applied,
            original_blocks,
            undo: Vec::new(),
            redo: Vec::new(),
        });
    }

    pub(crate) fn clean_text_format(&self, cx: &App) -> bool {
        matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if
            d.format_history.as_ref().is_some_and(|h| !h.undo.is_empty() || !h.redo.is_empty())
                && !d.changed(cx) && !d.preview.checking())
    }

    pub(crate) fn can_step_text_format(&self, undo: bool, cx: &App) -> bool {
        self.clean_text_format(cx)
            && matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if
            d.format_history.as_ref().is_some_and(|h|
                if undo { !h.undo.is_empty() } else { !h.redo.is_empty() }))
    }

    pub(crate) fn step_text_format(
        &mut self,
        undo: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return Ok(());
        };
        let Some(history) = draft.format_history.as_mut() else {
            return Ok(());
        };
        self.workspace
            .primary
            .session
            .step_paragraph_history(&mut history.source, undo)?;
        let (from, to) = if undo {
            (&mut history.undo, &mut history.redo)
        } else {
            (&mut history.redo, &mut history.undo)
        };
        if let Some(next) = from.pop() {
            to.push(std::mem::replace(&mut history.applied, next));
        }
        draft.show_committed_format(w, cx);
        draft.backdrop = None;
        self.preview.invalidate();
        self.refresh_after_change(cx);
        cx.notify();
        Ok(())
    }

    pub(in crate::content) fn apply_text_format(
        &mut self,
        allow_overlap: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Draft::Text(draft)) = self.content.draft.as_ref() else {
            return false;
        };
        if !draft.preview.ready()
            || !draft.changed(cx)
            || (!allow_overlap && self.text_overlaps(draft))
        {
            return false;
        }
        let page = self.page();
        let active = self.pdf_active();
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return false;
        };
        let Some(history) = draft.format_history.as_mut() else {
            return false;
        };
        let Some(ParagraphResult {
            prepared,
            after,
            bounds,
            ..
        }) = draft.preview.take_ready()
        else {
            return false;
        };
        if let Err(error) = self.workspace.primary.session.commit_paragraph(
            &mut history.source,
            prepared,
            draft.format == FormatIntent::ApplyAfterPreview,
        ) {
            draft.preview.fail(error.to_string());
            return false;
        }
        let bounds = bounds.unwrap_or(history.applied.bounds);
        let value = draft.input.read(cx).value().to_string();
        let index = (|| {
            let text = value.split_whitespace().collect::<String>();
            let mut candidates = after.blocks.iter().enumerate().filter(|(_, block)| {
                intersects(bounds, block.rect)
                    && block.editor_text.split_whitespace().collect::<String>() == text
            });
            let (index, _) = candidates.next()?;
            candidates.next().is_none().then_some(index)
        })();
        let state = FormatState {
            text: value,
            style: draft.style.clone(),
            area: draft.area,
            frame: draft.frame,
            index,
            bounds,
            glyphs: draft.glyphs.clone(),
        };
        history
            .undo
            .push(std::mem::replace(&mut history.applied, state));
        if active
            .and_then(|id| self.workspace.primary.session.get(id))
            .is_some_and(|doc| history.undo.len() > doc.undo_depth())
        {
            history.undo.remove(0);
        }
        history.redo.clear();
        let image = draft.preview.image().cloned();
        draft.show_committed_format(w, cx);
        draft.backdrop = None;
        self.preview.invalidate();
        self.install_text_preview(page, Some(after), image, cx);
        self.refresh_after_change(cx);
        cx.notify();
        true
    }
}
