use super::*;
use gpui_component::ActiveTheme as _;

impl Editor {
    /// Passive targets leave click, selection and drag handling on the paper.
    pub(super) fn note_tooltips(&self, page: usize, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        if self.gesture.is_some()
            || self.markup.moving()
            || self.dialog.is_some()
            || self.comment.is_some()
            || self.inline_field.is_some()
            || self.content.is_editing()
        {
            return Vec::new();
        }
        let Some(doc) = self.doc().filter(|d| !d.comments_hidden()) else {
            return Vec::new();
        };
        let info = &doc.info.pages[page];
        let mut notes = doc
            .info
            .annotations
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                a.page == page
                    && a.subtype == "Text"
                    && a.is_comment()
                    && a.contents
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
            })
            .collect::<Vec<_>>();
        // The list is in reading order. PDF paint order decides which overlapping note wins.
        notes.sort_unstable_by_key(|(_, a)| a.index);
        let id = doc.id;
        let generation = doc.edit_generation();
        notes
            .into_iter()
            .filter_map(|(slot, note)| {
                let rect = note.shown(note.rect.map(f64::from), info.rotation);
                let [l, t, r, b] =
                    crate::geometry::user_to_view(info, rect).map(|v| v as f32 * self.scale);
                if !(r > l && b > t) || ![l, t, r, b].iter().all(|v| v.is_finite()) {
                    return None;
                }
                let editor = cx.weak_entity();
                let index = note.index;
                Some(
                    div()
                        .id(format!("note-hover-{}-{generation}-{page}-{index}", id.0))
                        .absolute()
                        .left(px(l))
                        .top(px(t))
                        .w(px(r - l))
                        .h(px(b - t))
                        .tooltip_show_delay(Duration::from_millis(300))
                        .hoverable_tooltip(move |_, cx| {
                            // Resolve PDF visibility flags and copy text only after a real hover.
                            let message = editor.upgrade().and_then(|editor| {
                                let editor = editor.read(cx);
                                let doc = editor.doc()?;
                                if doc.id != id
                                    || doc.edit_generation() != generation
                                    || editor.page() != page
                                    || !doc.annotation_drag_hit(page, index, [rect[0], rect[1]], 0.)
                                {
                                    return None;
                                }
                                let text =
                                    doc.info.annotations.get(slot)?.contents.as_deref()?.trim();
                                Some(text.replace("\r\n", "\n").replace('\r', "\n"))
                            });
                            match message {
                                Some(text) => cx.new(|_| NoteTip(text.into())).into(),
                                None => cx.new(|_| EmptyView).into(),
                            }
                        }),
                )
            })
            .collect()
    }
}

struct NoteTip(SharedString);

impl Render for NoteTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = ::ui::palette(cx);
        div().child(
            gpui_base::Tooltip::new("note-message")
                .m(px(12.))
                .max_w(px(304.))
                .px(px(11.))
                .py(px(8.))
                .squircle_frame(
                    ::ui::surface::CONTROL,
                    theme.popover,
                    colors.comment_ink(colors.bg),
                )
                .shadow_md()
                .font_family(theme.font_family.clone())
                .text_color(theme.popover_foreground)
                .text_size(px(13.))
                .line_height(px(19.))
                .child(::ui::smooth_scroll(
                    div()
                        .id("note-body")
                        .debug_selector(|| "note-hover-message".to_owned())
                        .min_w_0()
                        .max_h(px(190.))
                        .overflow_y_scroll()
                        .child(self.0.clone()),
                )),
        )
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use crate::{Command, Edit, Editor, Preferences, Root};
    use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use skaf_pdf_engine::Shape;
    use std::time::Duration;

    #[gpui::test]
    fn hover_shows_and_dismisses_messages_on_movable_and_locked_notes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(880.), px(680.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e
                    .workspace
                    .primary
                    .session
                    .create_blank(300., 400., 1)
                    .unwrap();
                let id = e
                    .workspace
                    .primary
                    .session
                    .open_new("Hover.pdf", bytes)
                    .unwrap();
                e.switch(Some(id), cx);
                e.annotate(
                    Shape::Note {
                        at: [110., 250.],
                        icon: Default::default(),
                    },
                    "Meet at the gate.\nBring a photo ID.".into(),
                    None,
                    cx,
                )
                .unwrap();
            });
        });
        let settle = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.background_executor
                .advance_clock(Duration::from_millis(550));
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        for turn in 0..2 {
            if turn == 1 {
                view.update(|w, cx| {
                    editor.update(cx, |e, cx| {
                        e.edit(
                            Edit::LockAnnotation {
                                page: 0,
                                index: 0,
                                locked: true,
                            },
                            cx,
                        )
                        .unwrap();
                        e.dispatch(Command::Rotate(90), w, cx)
                    })
                });
            }
            settle(&mut view);
            let center = view.update(|_, cx| {
                let e = editor.read(cx);
                let page = &e.doc().unwrap().info.pages[0];
                let [x, y] = page.user_to_view(110., 250.);
                e.page_bounds.get().origin + point(px((x + 10.) * e.scale), px((y + 10.) * e.scale))
            });
            view.simulate_mouse_move(center, None, Modifiers::default());
            assert!(view.debug_bounds("note-hover-message").is_none());
            settle(&mut view);
            let popup = view.debug_bounds("note-hover-message").expect("note text");
            assert!(popup.size.height >= px(38.));
            view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
            settle(&mut view);
            assert!(view.debug_bounds("note-hover-message").is_none());
        }
    }
}
