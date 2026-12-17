//! Notes, comments and QR codes share the same anchored text editor.
use super::*;
use baya_pdf_engine::{NOTE_SIZE, render::quad_contains};
use gpui_component::input::{Textarea, TextareaState};

#[derive(Default)]
struct QrDraft {
    index: Option<usize>,
    preview: Option<qr_code::Preview>,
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

impl Editor {
    pub(crate) fn start_qr(&mut self, at: [f32; 2], w: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        if !doc.allows_modification() {
            self.message("This document is read-only.", cx);
            return;
        }
        if let Some((index, anchor, text)) = self.qr_at(at.map(f64::from)) {
            self.begin_qr_edit(index, anchor, cx);
            let mut qr = QrDraft {
                index: Some(index),
                ..Default::default()
            };
            let error = qr_code::update(&mut qr.preview, &text, cx);
            self.compose_comment(Pending::QrCode(Box::new(qr)), anchor, text, w, cx);
            if let Some(draft) = &mut self.comment {
                draft.error = error;
            }
            return;
        }
        let info = &doc.info.pages[self.page()];
        let page = [f64::from(info.width), f64::from(info.height)];
        let side = 108_f64.min(0.4 * page[0].min(page[1]));
        let rect = [0., 0., side, side];
        let snap = self.prefs.alignment.snap(page, self.scale);
        let anchor =
            content::move_within(rect, snap.movement(rect, at.map(f64::from), false), page);
        self.compose_comment(
            Pending::QrCode(Default::default()),
            anchor,
            String::new(),
            w,
            cx,
        );
    }

    pub(crate) fn editing_qr_index(&self) -> Option<usize> {
        match &self.comment.as_ref()?.pending {
            Pending::QrCode(qr) => qr.index,
            _ => None,
        }
    }

    pub(crate) fn qr_overlay(&self) -> Vec<AnyElement> {
        let Some(CommentDraft {
            pending: Pending::QrCode(qr),
            anchor,
            ..
        }) = &self.comment
        else {
            return Vec::new();
        };
        let Some(page) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return Vec::new();
        };
        let mut overlay = Vec::new();
        let tile = content::frame(*anchor, self.scale)
            .bg(white())
            .overflow_hidden();
        let tile = match &qr.preview {
            Some(preview) => tile.child(img(preview.image.clone()).size_full()),
            None => tile
                .flex()
                .items_center()
                .justify_center()
                .child(icon("qr-code", 28.).text_color(rgb(0x737373))),
        };
        overlay.push(tile.into_any_element());
        overlay.extend(content::picture_controls(
            *anchor,
            self.scale,
            [page.width.into(), page.height.into()],
            rgb(0x1d73bc),
            qr.drag,
        ));
        overlay
    }

    fn begin_qr_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if !self.page_bounds.get().contains(&position) {
            return false;
        }
        let at = self.position(position).map(f64::from);
        let Some(CommentDraft {
            pending: Pending::QrCode(qr),
            anchor,
            ..
        }) = &mut self.comment
        else {
            return false;
        };
        qr.drag = content::Drag::pick(*anchor, at, self.scale);
        if qr.drag.is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn update_qr_drag(
        &mut self,
        position: Point<Pixels>,
        shift: bool,
        release: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool != Tool::QrCode {
            return false;
        }
        let Some(page) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return false;
        };
        let size = [page.width.into(), page.height.into()];
        let at = self.position(position).map(f64::from);
        let Some(CommentDraft {
            pending: Pending::QrCode(qr),
            anchor,
            input,
            ..
        }) = &mut self.comment
        else {
            return false;
        };
        let Some(drag) = qr.drag else { return false };
        *anchor = drag.update(
            at,
            size,
            self.prefs.alignment.snap(size, self.scale),
            shift,
            true,
        );
        if release {
            qr.drag = None;
            w.focus(&input.focus_handle(cx), cx);
        }
        cx.notify();
        true
    }

    fn save_inline_qr(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.comment else {
            return;
        };
        let Pending::QrCode(qr) = &draft.pending else {
            return;
        };
        let Some(preview) = &qr.preview else { return };
        match preview.png() {
            Ok(bytes) => {
                self.dispatch(Command::Dismiss, w, cx);
                self.export("QR code.png".into(), bytes, w, cx);
            }
            Err(error) => {
                draft.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    pub(crate) fn moving_qr_bounds(&self) -> Option<[f64; 4]> {
        let draft = self.comment.as_ref()?;
        let Pending::QrCode(qr) = &draft.pending else {
            return None;
        };
        qr.drag?.moving().then_some(draft.anchor)
    }

    pub(crate) fn start_note(&mut self, at: [f32; 2], w: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        if !doc.allows_annotation() {
            self.message("This PDF does not permit annotations.", cx);
            return;
        }
        let info = &doc.info.pages[self.page()];
        // NOTE_SIZE is in PDF user units. Keep the upright icon inside the visible crop.
        let [width, height] =
            content::dimensions(content::user_to_view(info, [0., 0., NOTE_SIZE, NOTE_SIZE]));
        let page = [info.width.into(), info.height.into()];
        let snap = self.prefs.alignment.snap(page, self.scale);
        let rect = [0., 0., width, height];
        let anchor =
            content::move_within(rect, snap.movement(rect, at.map(f64::from), false), page);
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
        let canvas::Mark::Text(_, rects, _) = &mark else {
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
        let bounds = content::user_to_view(info, a.shown(a.rect.map(f64::from), info.rotation));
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
        cx.subscribe(&input, |editor, input, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut editor.comment
            {
                draft.error = if let Pending::QrCode(qr) = &mut draft.pending {
                    qr_code::update(&mut qr.preview, &input.read(cx).value(), cx)
                } else {
                    None
                };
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
                let preview = qr.preview.as_ref().with_context(|| {
                    draft
                        .error
                        .clone()
                        .unwrap_or_else(|| "Enter text or a URL.".into())
                })?;
                return self.stage_qr_code(draft.anchor, qr.index, text, preview, w, cx);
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
                let index = *index;
                let a = doc
                    .info
                    .annotations
                    .iter()
                    .find(|a| key(a) == (page, index))
                    .context("This comment is unavailable.")?;
                if a.contents.as_deref() == Some(&text) {
                    return Ok(());
                }
                self.session
                    .apply(draft.doc, Edit::SetAnnotationContents { page, index, text })?;
                // Only the message changed. Keep the page position and mark selection.
                if let Some(doc) = self.session.get(draft.doc) {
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
            Pending::QrCode(qr) => qr.preview.is_some(),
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
        let [left, top, _, bottom] = draft.anchor.map(|v| px(v as f32 * self.scale));
        let x = (origin.x + left).clamp(region.left(), region.right() - width);
        let above = origin.y + top - px(8.);
        let below = origin.y + bottom + px(8.);
        let vertical = if sheet.size.height >= px(240.) {
            sheet
        } else {
            visible
        };
        // Grow away from the mark, reserving enough room for four wrapped lines.
        let room = px(if draft.error.is_some() { 148. } else { 110. }).min(vertical.size.height);
        let up =
            below + room > vertical.bottom() && above - vertical.top() > vertical.bottom() - below;
        let border = if draft.error.is_some() {
            c.danger
        } else {
            c.ring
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
                .p(px(ui::FIELD_GUTTER))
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
                                .primary()
                                .enabled(enabled)
                                .tip(format!("{submit}  Enter"))
                                .child(icon("arrow-up", 16.)),
                        ),
                )
                .when_some(draft.error.clone(), |s, error| {
                    s.child(
                        div()
                            .id("comment-error")
                            .max_h(px(38.))
                            .overflow_y_scroll()
                            .px(px(6.))
                            .text_color(c.danger)
                            .child(error),
                    )
                }),
        )
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use crate::{Command, Edit, Editor, Panel, Preferences, Root, Tool, content};
    use baya_pdf_engine::{Markup, Shape};
    use gpui::{
        AppContext as _, Entity, Focusable as _, Modifiers, MouseButton, MouseDownEvent,
        TestAppContext, VisualTestContext, point, px, size,
    };

    fn setup(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1000.), px(800.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e.session.create_blank(400., 500., 2).unwrap();
                let id = e.session.open_new("Notes.pdf", bytes).unwrap();
                e.switch(Some(id), cx);
                e.prefs.comment_author = "Reviewer".into();
            });
        });
        view.run_until_parked();
        (editor, view)
    }

    #[gpui::test]
    fn qr_inline_png_download_does_not_insert_an_image(cx: &mut TestAppContext) {
        let (editor, mut view) = setup(cx);
        view.simulate_keystrokes("q");
        let center = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.read(cx).page_bounds.get().center()
        });
        view.simulate_click(center, Modifiers::default());
        view.simulate_input("https://example.com");
        view.update(|w, cx| w.draw(cx).clear(cx));
        let save = view.debug_bounds("save-inline-qr").unwrap().center();
        view.simulate_click(save, Modifiers::default());
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("code.png");
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        view.run_until_parked();
        assert!(image::open(path).is_ok());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.comment.is_none());
            assert!(e.doc().unwrap().page_images(0).is_empty());
        });
    }

    #[gpui::test]
    fn qr_click_edits_in_place_and_survives_reopen(cx: &mut TestAppContext) {
        let (editor, mut view) = setup(cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.edit(
                    Edit::AddText {
                        page: 0,
                        text: baya_pdf_engine::AddedText {
                            rect: [15., 420., 150., 460.],
                            text: "Keep this label".into(),
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
                e.dispatch(Command::Mode(Tool::QrCode), w, cx);
            });
        });
        let center = |view: &mut VisualTestContext| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                editor.read(cx).page_bounds.get().center()
            })
        };
        let at = center(&mut view);
        view.simulate_click(at, Modifiers::default());
        view.simulate_input("original");
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        let (rect, depth) = view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tool, Tool::QrCode);
            let doc = e.doc().unwrap();
            (doc.page_images(0)[0].rect, doc.undo_depth())
        });
        let hit = at + point(px(20.), px(20.));
        for cancel in [true, false] {
            // The original placement point is also a resize grip while selected.
            view.simulate_click(if cancel { at } else { hit }, Modifiers::default());
            view.run_until_parked();
            view.update(|_, cx| {
                let e = editor.read(cx);
                let draft = e.comment.as_ref().unwrap();
                assert_eq!(e.editing_qr_index(), Some(1));
                assert_eq!(draft.input.read(cx).value().to_string(), "original");
                assert_eq!(e.doc().unwrap().undo_depth(), depth);
            });
            view.simulate_input("Café • 東京");
            view.simulate_keystrokes(if cancel { "escape" } else { "enter" });
            view.run_until_parked();
        }
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let doc = e.doc().unwrap();
                assert_eq!(doc.undo_depth(), depth + 1);
                assert_eq!(doc.added().len(), 2);
                assert_eq!(doc.page_images(0).len(), 1);
                assert_eq!(doc.page_images(0)[0].rect, rect);
                assert_eq!(e.qr_at([220., 270.]).unwrap().2, "Café • 東京");
                let (_, png) = doc.added_image_file(0, 1).unwrap();
                let expected = crate::qr_code::Preview::new("Café • 東京")
                    .unwrap()
                    .png()
                    .unwrap();
                assert_eq!(
                    image::load_from_memory(&png).unwrap().into_luma8(),
                    image::load_from_memory(&expected).unwrap().into_luma8()
                );
                e.dispatch(Command::Undo, w, cx);
                assert_eq!(e.qr_at([220., 270.]).unwrap().2, "original");
                e.dispatch(Command::Redo, w, cx);
                let bytes = e.session.save_bytes(e.id().unwrap()).unwrap();
                let id = e.session.open("reopened.pdf", None, bytes, None).unwrap();
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::QrCode), w, cx);
            });
        });
        view.run_until_parked();
        let hit = center(&mut view) + point(px(20.), px(20.));
        view.simulate_click(hit, Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            let draft = e.comment.as_ref().unwrap();
            assert_eq!(draft.input.read(cx).value().to_string(), "Café • 東京");
            assert!(e.picture_drag_layers(0).is_some());
        });
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.comment.is_none());
            assert_eq!(e.doc().unwrap().undo_depth(), 0);
        });
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Mode(Tool::EditImage), w, cx)
            });
        });
        view.run_until_parked();
        let hit = center(&mut view) + point(px(20.), px(20.));
        view.simulate_click(hit, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(!e.content.is_editing());
            assert!(e.comment.is_none());
        });
    }

    #[gpui::test]
    fn qr_inline_drag_resize_cancel_and_click_away(cx: &mut TestAppContext) {
        let (editor, mut view) = setup(cx);
        view.simulate_keystrokes("q");
        let (page, zoom) = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_eq!(e.tool, Tool::QrCode);
            assert!(e.dialog.is_none());
            (e.page_bounds.get(), e.scale)
        });
        let pos = |x, y| page.origin + point(px(x * zoom), px(y * zoom));
        view.simulate_click(pos(395., 495.), Modifiers::default());
        view.simulate_input("cancel");
        view.run_until_parked();
        let popup = view.debug_bounds("qr-editor").unwrap();
        assert_eq!(popup.intersect(&page), popup);
        view.simulate_keystrokes("escape");
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert!(e.comment.is_none() && e.focus.is_focused(w));
            assert!(e.doc().unwrap().page_images(0).is_empty());
        });

        view.simulate_click(pos(40., 40.), Modifiers::default());
        view.simulate_keystrokes("q r shift-enter c o d e");
        let drag = |v: &mut VisualTestContext, from, to, shift| {
            let modifiers = Modifiers {
                shift,
                ..Default::default()
            };
            v.simulate_mouse_down(from, MouseButton::Left, modifiers);
            v.simulate_mouse_move(to, MouseButton::Left, modifiers);
            v.simulate_mouse_up(to, MouseButton::Left, modifiers);
            v.run_until_parked();
        };
        drag(&mut view, pos(70., 70.), pos(90., 100.), false);
        // Grab just inside the bottom-right grip. Even Shift must keep the QR square.
        drag(&mut view, pos(166., 176.), pos(186., 185.), true);
        view.update(|w, cx| {
            let e = editor.read(cx);
            let draft = e.comment.as_ref().unwrap();
            assert!(draft.input.read(cx).focus_handle(cx).is_focused(w));
            assert_eq!(draft.input.read(cx).value().to_string(), "qr\ncode");
            for (v, expect) in draft.anchor.into_iter().zip([60., 70., 188., 198.]) {
                assert!((v - expect).abs() < 0.1, "{:?}", draft.anchor);
            }
            assert!(e.doc().unwrap().page_images(0).is_empty());
        });
        view.simulate_click(pos(360., 370.), Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.comment.is_none());
            assert_eq!(e.tool, Tool::QrCode);
            let doc = e.doc().unwrap();
            assert_eq!(doc.page_images(0).len(), 1);
            assert!(doc.info.annotations.is_empty());
        });
        drag(&mut view, pos(188., 198.), pos(215., 205.), true);
        view.update(|_, cx| {
            let doc = editor.read(cx).doc().unwrap();
            let [width, height] = content::dimensions(doc.page_images(0)[0].rect);
            assert!((width - height).abs() < 0.01 && width > 145.);
        });
    }

    #[gpui::test]
    fn note_at_rotated_page_edge_cancels_then_saves_once_on_click_away(cx: &mut TestAppContext) {
        let (editor, mut view) = setup(cx);
        let page = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Rotate(90), w, cx);
                e.dispatch(Command::Mode(Tool::Note), w, cx);
            });
            w.draw(cx).clear(cx);
            editor.read(cx).page_bounds.get()
        });
        let corner = page.bottom_right() - point(px(2.), px(2.));
        view.simulate_click(corner, Modifiers::default());
        view.run_until_parked();
        let popup = view.debug_bounds("comment-editor").unwrap();
        assert_eq!(popup.intersect(&page), popup);
        assert!(popup.bottom() < corner.y);
        view.simulate_keystrokes("n o escape");
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none() && e.comment.is_none() && e.focus.is_focused(w));
            assert!(e.doc().unwrap().info.annotations.is_empty());
        });
        view.simulate_click(corner, Modifiers::default());
        view.simulate_keystrokes("space enter");
        view.simulate_click(page.center(), Default::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.comment.is_none() && e.doc().unwrap().info.annotations.is_empty());
        });
        view.simulate_click(corner, Modifiers::default());
        view.simulate_keystrokes("n e w shift-enter n o t e");
        view.run_until_parked();
        assert!(view.debug_bounds("comment-editor").unwrap().size.height > popup.size.height);
        view.simulate_click(page.center(), Default::default());
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                assert!(e.comment.is_none() && e.gesture.is_none());
                assert_eq!(e.tool, Tool::Select);
                assert_eq!(e.panel, Some(Panel::Comments));
                let saved = e.session.save_bytes(e.id().unwrap()).unwrap();
                let id = e.session.open("Reopened.pdf", None, saved, None).unwrap();
                let doc = e.session.get(id).unwrap();
                let [a] = doc.info.annotations.as_slice() else {
                    panic!("expected one note")
                };
                assert_eq!(a.subtype, "Text");
                assert_eq!(a.author.as_deref(), Some("Reviewer"));
                assert_eq!(a.contents.as_deref(), Some("new\nnote"));
                let info = &doc.info.pages[0];
                let bounds =
                    content::user_to_view(info, a.shown(a.rect.map(f64::from), info.rotation));
                assert_eq!(bounds, [480., 380., 500., 400.]);
            });
        });
    }

    #[gpui::test]
    fn double_click_changes_only_the_highlight_comment_and_respects_locks(cx: &mut TestAppContext) {
        let (editor, mut view) = setup(cx);
        let quads = vec![
            [60., 400., 180., 400., 60., 380., 180., 380.],
            [60., 372., 120., 372., 60., 352., 120., 352.],
        ];
        let mark = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.annotate(
                    Shape::TextMarkup {
                        kind: Markup::Highlight,
                        quads: quads.clone(),
                    },
                    "Original".into(),
                    None,
                    cx,
                )
                .unwrap();
                assert!(e.text_comment_at([150., 360.]).is_none());
            });
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            e.page_bounds.get().origin + point(px(100. * e.scale), px(110. * e.scale))
        });
        let double_click = |view: &mut VisualTestContext| {
            view.simulate_click(mark, Default::default());
            view.simulate_event(MouseDownEvent {
                position: mark,
                button: MouseButton::Left,
                click_count: 2,
                modifiers: Modifiers::default(),
                first_mouse: false,
            });
            view.simulate_mouse_up(mark, MouseButton::Left, Modifiers::default());
            view.run_until_parked();
        };
        double_click(&mut view);
        assert!(view.debug_bounds("comment-editor").unwrap().top() > mark.y);
        view.simulate_keystrokes("m y space e d i t");
        view.run_until_parked();
        let save = view.debug_bounds("submit-comment").unwrap().center();
        view.simulate_click(save, Default::default());
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert!(e.dialog.is_none() && e.comment.is_none());
                let [a] = e.doc().unwrap().info.annotations.as_slice() else {
                    panic!("expected one highlight")
                };
                assert_eq!(a.contents.as_deref(), Some("my edit"));
                assert_eq!(
                    a.quads,
                    quads
                        .iter()
                        .map(|q| q.map(|v| v as f32))
                        .collect::<Vec<_>>()
                );
                e.dispatch(Command::Undo, w, cx);
                assert_eq!(
                    e.doc().unwrap().info.annotations[0].contents.as_deref(),
                    Some("Original")
                );
                e.edit(
                    Edit::LockAnnotation {
                        page: 0,
                        index: 0,
                        locked: true,
                    },
                    cx,
                )
                .unwrap();
            });
        });
        double_click(&mut view);
        assert!(view.debug_bounds("comment-editor").is_none());
    }
}
