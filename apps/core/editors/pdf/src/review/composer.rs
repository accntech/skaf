//! Notes, comments and QR codes share the same anchored text editor.
mod qr;
use super::*;
use gpui_component::input::{Textarea, TextareaState};
use skaf_pdf_engine::{NOTE_SIZE, render::quad_contains};

#[derive(Default)]
struct QrDraft {
    index: Option<usize>,
    angle: f64,
    preview: qr_code::PreviewState,
    drag: Option<content::Drag>,
}

enum Pending {
    QrCode(Box<QrDraft>),
    Note([f64; 2]),
    Selection(Box<(Shape, canvas::Mark)>),
    Edit(usize),
}

pub(crate) struct CommentDraft {
    doc: DocId,
    generation: u64,
    page: usize,
    // Unscaled view coordinates, including page rotation.
    anchor: [f64; 4],
    pending: Pending,
    pub(super) input: Entity<TextareaState>,
    error: Option<String>,
}

impl CommentDraft {
    fn displayed_error(&self) -> Option<&String> {
        self.error.as_ref().or_else(|| match &self.pending {
            Pending::QrCode(qr) => qr.preview.error(),
            _ => None,
        })
    }
}

impl Editor {
    pub(crate) fn start_note(&mut self, at: [f32; 2], w: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        if !doc.allows_annotation() {
            self.message("This PDF does not permit annotations.", cx);
            return;
        }
        let info = &doc.info.pages[self.page()];
        // NOTE_SIZE is in PDF user units. Keep the upright icon inside the visible crop.
        let [width, height] = crate::geometry::dimensions(crate::geometry::user_to_view(
            info,
            [0., 0., NOTE_SIZE, NOTE_SIZE],
        ));
        let page = [info.width.into(), info.height.into()];
        let snap = self.prefs.alignment.snap(page, self.scale);
        let anchor = snap.place([width, height], at.map(f64::from));
        self.compose_comment(
            Pending::Note(info.view_to_user_f64(anchor[0], anchor[1])),
            anchor,
            String::new(),
            w,
            cx,
        );
    }

    pub(crate) fn note_preview(&self) -> Option<AnyElement> {
        let draft = self.comment.as_ref()?;
        matches!(draft.pending, Pending::Note(_)).then(|| {
            markup::draw_symbol(
                self.markup.note_icon(),
                &self.markup.style(Tool::Note),
                content::handles::BoxFrame::from_rect(draft.anchor),
                self.scale,
            )
            .into_any_element()
        })
    }

    pub(crate) fn comment_selection(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let (shape, mark) = self.selection_markup(Tool::Highlight)?;
        let canvas::Mark::Text(_, rects, ..) = &mark else {
            anyhow::bail!("Select text on a page.");
        };
        let anchor = rects
            .iter()
            .copied()
            .reduce(|[l, t, r, b], [x, y, u, v]| [l.min(x), t.min(y), r.max(u), b.max(v)])
            .context("Select text on a page.")?;
        self.compose_comment(
            Pending::Selection(Box::new((shape, mark))),
            anchor.map(f64::from),
            String::new(),
            w,
            cx,
        );
        Ok(())
    }

    pub(crate) fn note_target(&self, index: usize) -> Option<CommentTarget> {
        let doc = self.doc()?;
        let a = doc
            .info
            .annotations
            .iter()
            .find(|a| key(a) == (self.page(), index))?;
        (a.subtype == "Text").then(|| CommentTarget::for_row(doc, a))
    }

    pub(crate) fn text_comment_at(&self, [x, y]: [f32; 2]) -> Option<CommentTarget> {
        let doc = self
            .doc()
            .filter(|doc| doc.allows_annotation() && !doc.comments_hidden())?;
        let page = self.page();
        // A multi-line highlight's overall rectangle includes unmarked text.
        let a = doc
            .info
            .annotations
            .iter()
            .filter(|a| {
                a.page == page
                    && a.is_comment()
                    && is_text_mark(a)
                    && a.quads.iter().any(|q| quad_contains(q, x, y))
                    && doc.annotation_visible_on_page(page, a.index)
            })
            .max_by_key(|a| a.index)?;
        (!a.locked).then(|| CommentTarget::for_row(doc, a))
    }

    pub(crate) fn edit_comment(
        &mut self,
        target: CommentTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let a = target.resolve(doc)?;
        ensure!(
            doc.allows_annotation() && !a.locked && !a.fill_sign,
            "This comment cannot be edited."
        );
        let (page, index) = target.key;
        let text = a.contents.clone().unwrap_or_default();
        let info = &doc.info.pages[page];
        let bounds =
            crate::geometry::user_to_view(info, a.shown(a.rect.map(f64::from), info.rotation));
        // Replies and hidden marks have no independent location on the paper.
        if !(a.subtype == "Text" || is_text_mark(a))
            || !doc.annotation_visible_on_page(page, index)
            || !bounds.iter().all(|v| v.is_finite())
            || bounds[2] <= bounds[0]
            || bounds[3] <= bounds[1]
        {
            self.show(Form::EditNote(page, index, text), w, cx);
            return Ok(());
        }
        if self.markup.draft_changed(cx) {
            self.warn_draft(cx);
            return Ok(());
        }
        self.select_comment(page, index, w, cx)?;
        self.compose_comment(Pending::Edit(index), bounds, text, w, cx);
        Ok(())
    }

    fn compose_comment(
        &mut self,
        pending: Pending,
        anchor: [f64; 4],
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.doc() else { return };
        let placeholder = match pending {
            Pending::Note(_) => "Write a note…",
            Pending::QrCode(_) => "Enter text or a URL…",
            _ => "Write a comment…",
        };
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .placeholder(placeholder)
                .default_value(text)
        });
        if !matches!(pending, Pending::QrCode(_)) {
            crate::autocorrect::attach(&input, w, cx);
        }
        cx.subscribe(&input, |editor, input, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut editor.comment
            {
                draft.error = None;
                if let Pending::QrCode(qr) = &mut draft.pending {
                    qr.preview.update(&input.read(cx).value(), cx);
                }
                cx.notify();
            }
        })
        .detach();
        self.comment = Some(CommentDraft {
            doc: doc.id,
            generation: doc.edit_generation(),
            page: self.page(),
            pending,
            anchor,
            input: input.clone(),
            error: None,
        });
        self.gesture = None;
        self.clear_notice();
        input.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.notify();
    }

    pub(crate) fn reveal_comment_editor(&self, w: &mut Window, cx: &Context<Self>) {
        if self.comment.is_none() {
            return;
        }
        let editor = cx.weak_entity();
        w.on_next_frame(move |_, cx| {
            let _ = editor.update(cx, |s, cx| {
                if let Some(draft) = &s.comment {
                    s.reveal_page_rect(draft.anchor, px(36.));
                    cx.notify();
                }
            });
        });
    }

    pub(crate) fn comment_key(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(draft) = &self.comment else {
            return false;
        };
        let input = draft.input.read(cx);
        if input.is_composing() {
            return false;
        }
        match key.key.as_str() {
            "escape" => self.dispatch(Command::Dismiss, w, cx),
            "enter" if !key.modifiers.shift && input.focus_handle(cx).is_focused(w) => {
                if !input.value().trim().is_empty() {
                    self.dispatch(Command::Accept, w, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn cancel_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.comment = None;
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn finish_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut draft) = self.comment.take() else {
            return true;
        };
        let text = draft.input.read(cx).value().to_string();
        if !text.trim().is_empty()
            && let Err(error) = self.apply_comment(&draft, text, w, cx)
        {
            draft.error = Some(error.to_string());
            w.focus(&draft.input.focus_handle(cx), cx);
            self.comment = Some(draft);
            cx.notify();
            return false;
        }
        w.focus(&self.focus, cx);
        cx.notify();
        true
    }

    fn apply_comment(
        &mut self,
        draft: &CommentDraft,
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.id == draft.doc
                && self.page() == draft.page
                && doc.edit_generation() == draft.generation,
            "The document changed. Copy your text and try again."
        );
        match &draft.pending {
            Pending::QrCode(qr) => {
                let preview = qr.preview.preview().with_context(|| {
                    draft
                        .displayed_error()
                        .cloned()
                        .unwrap_or_else(|| "Enter text or a URL.".into())
                })?;
                return self.stage_qr_code(qr.area(draft.anchor), qr.index, text, preview, w, cx);
            }
            Pending::Note(at) => {
                self.annotate(
                    Shape::Note {
                        at: *at,
                        icon: self.markup.note_icon(),
                    },
                    text,
                    None,
                    cx,
                )?;
                self.exit_markup();
            }
            Pending::Selection(selection) => {
                self.annotate(selection.0.clone(), text, Some(selection.1.clone()), cx)?;
            }
            Pending::Edit(index) => {
                let page = draft.page;
                let Some(edit) = plan::contents_edit(doc, page, *index, text)? else {
                    return Ok(());
                };
                self.workspace.primary.session.apply(draft.doc, edit)?;
                // Only the message changed. Keep the page position and mark selection.
                if let Some(doc) = self.workspace.primary.session.get(draft.doc) {
                    self.markup.after_save(doc, draft.generation);
                }
                self.preview.annotated(page, None);
                return Ok(());
            }
        }
        self.panel = Some(Panel::Comments);
        Ok(())
    }

    pub(crate) fn comment_editor(
        &self,
        viewport: Size<Pixels>,
        stage_height: Pixels,
        paper: Bounds<Pixels>,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let draft = self.comment.as_ref()?;
        let c = self.colors();
        let is_qr = matches!(draft.pending, Pending::QrCode(_));
        let submit = match &draft.pending {
            Pending::QrCode(qr) if qr.index.is_some() => "Update QR code",
            Pending::QrCode(_) => "Add QR code",
            Pending::Note(_) => "Add note",
            Pending::Selection(_) => "Add comment",
            Pending::Edit(_) => "Update comment",
        };
        let enabled = match &draft.pending {
            Pending::QrCode(qr) => qr.preview.preview().is_some(),
            _ => !draft.input.read(cx).value().trim().is_empty(),
        };
        let origin = paper.origin;
        let visible = Bounds::new(-self.canvas_scroll.offset(), viewport).inset(px(8.));
        let sheet = paper.inset(px(6.)).intersect(&visible);
        let width = px(312.).min(visible.size.width);
        let region = if sheet.size.width >= width {
            sheet
        } else {
            visible
        };
        let anchor = if let Pending::QrCode(qr) = &draft.pending {
            let area = qr.area(draft.anchor);
            let mut bounds = area.bounds();
            let pt = 1. / f64::from(self.scale);
            let knob = area
                .rotation_handle(
                    pt,
                    [
                        f64::from(paper.size.width) * pt,
                        f64::from(paper.size.height) * pt,
                    ],
                )
                .1;
            bounds[1] = bounds[1].min(knob[1] - 6. * pt);
            bounds[3] = bounds[3].max(knob[1] + 6. * pt);
            bounds
        } else {
            draft.anchor
        };
        let [left, top, _, bottom] = anchor.map(|v| px(v as f32 * self.scale));
        let x = (origin.x + left).clamp(region.left(), region.right() - width);
        let above = origin.y + top - px(8.);
        let below = origin.y + bottom + px(8.);
        let vertical = if sheet.size.height >= px(240.) {
            sheet
        } else {
            visible
        };
        // Grow away from the mark, reserving enough room for four wrapped lines.
        let room = px(if draft.displayed_error().is_some() { 148. } else { 110. }).min(vertical.size.height);
        let up =
            below + room > vertical.bottom() && above - vertical.top() > vertical.bottom() - below;
        let border = if draft.displayed_error().is_some() {
            c.danger
        } else if is_qr {
            c.ring
        } else {
            c.comment_ink(c.bg)
        };
        Some(
            col()
                .id("comment-editor")
                .debug_selector(move || {
                    if is_qr {
                        "qr-editor".into()
                    } else {
                        "comment-editor".into()
                    }
                })
                .absolute()
                .left(x)
                .w(width)
                .when(up, |s| {
                    s.bottom(stage_height - above.clamp(vertical.top() + room, vertical.bottom()))
                })
                .when(!up, |s| {
                    s.top(below.clamp(vertical.top(), vertical.bottom() - room))
                })
                .squircle_frame(px(12.), c.bg, border)
                .shadow_md()
                .p(px(::ui::FIELD_GUTTER))
                .cursor(CursorStyle::Arrow)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|s, ev: &MouseDownEvent, w, cx| {
                    if ev.button != MouseButton::Left || s.comment.is_none() {
                        return;
                    }
                    if s.begin_qr_drag(ev.position, cx) {
                        w.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    let paper_click = s.page_bounds.get().contains(&ev.position);
                    s.dispatch(Command::Accept, w, cx);
                    if s.comment.is_some() || paper_click {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    row()
                        .gap(px(4.))
                        .child(
                            div().flex_1().min_w_0().child(
                                Textarea::new(&draft.input)
                                    .appearance(false)
                                    .aria_label(if is_qr {
                                        "QR code text or URL"
                                    } else {
                                        "Comment"
                                    })
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .px(px(6.))
                                    .py_0(),
                            ),
                        )
                        .when(is_qr, |r| {
                            r.child(
                                action_button(
                                    "save-inline-qr",
                                    "Save QR code as PNG",
                                    cx.listener(|e, _, w, cx| {
                                        cx.stop_propagation();
                                        e.save_inline_qr(w, cx);
                                    }),
                                )
                                .enabled(enabled)
                                .size(px(32.))
                                .tip("Save PNG without changing the document")
                                .child(icon("download", 16.)),
                            )
                        })
                        .child(
                            btn("cancel-comment", "x", "Cancel  Esc", Command::Dismiss, cx)
                                .text_color(c.muted),
                        )
                        .child(
                            button("submit-comment", submit, Command::Accept, cx)
                                .size(px(32.))
                                .when(is_qr, |b| b.primary())
                                .when(!is_qr, |b| b.comment_primary())
                                .enabled(enabled)
                                .tip(format!("{submit}  Enter"))
                                .child(icon("arrow-up", 16.)),
                        ),
                )
                .when_some(draft.displayed_error().cloned(), |s, error| {
                    s.child(::ui::smooth_scroll(
                        div()
                            .id("comment-error")
                            .max_h(px(38.))
                            .overflow_y_scroll()
                            .px(px(6.))
                            .text_color(c.danger)
                            .child(error),
                    ))
                }),
        )
    }
}

#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "GPUI's test attribute does not mark its function body as a Rust test for Clippy"
)]
mod tests;
