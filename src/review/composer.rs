//! A comment stays attached to its mark while the page moves beneath the editor.
use super::*;
use gpui_component::input::{Textarea, TextareaState};
use baya_pdf_engine::{NOTE_SIZE, render::quad_contains};

enum Pending {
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
            _ => "Write a comment…",
        };
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 4)
                .placeholder(placeholder)
                .default_value(text)
        });
        cx.subscribe(&input, |editor, _, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut editor.comment
            {
                draft.error = None;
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
            && let Err(error) = self.apply_comment(&draft, text, cx)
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
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.id == draft.doc
                && self.page() == draft.page
                && doc.edit_generation() == draft.generation,
            "The document changed. Copy your text and reopen the comment."
        );
        match &draft.pending {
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
        stage: Size<Pixels>,
        paper: Size<Pixels>,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let draft = self.comment.as_ref()?;
        let c = self.colors();
        let submit = match draft.pending {
            Pending::Note(_) => "Add note",
            Pending::Selection(_) => "Add comment",
            Pending::Edit(_) => "Update comment",
        };
        let enabled = !draft.input.read(cx).value().trim().is_empty();
        // Use the centered paper's parent so the input stays usable at tiny zoom levels.
        let origin = point(
            (stage.width - paper.width) / 2.,
            (stage.height - paper.height) / 2.,
        );
        let visible = Bounds::new(-self.canvas_scroll.offset(), viewport).inset(px(8.));
        let sheet = Bounds::new(origin, paper).inset(px(6.)).intersect(&visible);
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
                .debug_selector(|| "comment-editor".into())
                .absolute()
                .left(x)
                .w(width)
                .when(up, |s| {
                    s.bottom(stage.height - above.clamp(vertical.top() + room, vertical.bottom()))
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
                                    .aria_label("Comment")
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .px(px(6.))
                                    .py_0(),
                            ),
                        )
                        .child(
                            btn("cancel-comment", "x", "Cancel  Esc", Command::Dismiss, cx)
                                .text_color(c.muted),
                        )
                        .child(
                            button("submit-comment", submit, Command::Accept, cx)
                                .size(px(32.))
                                .primary()
                                .enabled(enabled)
                                .tip("Save comment  Enter")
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
    use gpui::{
        AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, TestAppContext,
        VisualTestContext, point, px, size,
    };
    use baya_pdf_engine::{Markup, Shape};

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
