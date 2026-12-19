use super::*;
use skaf_docs::{Selection, render};
use ui::{btn, button, labeled, rule, spacer};

pub(super) struct CachedPage {
    key: (u64, usize, u32, bool, bool),
    image: Arc<RenderImage>,
}

impl Editor {
    fn word_pointer(
        &mut self,
        point: Point<Pixels>,
        extend: bool,
        clicks: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let p = point - tab.bounds.get().origin;
        let layout = tab.session.layout();
        if let Some(pos) = layout.hit(
            tab.page,
            f32::from(p.x) / tab.scale,
            f32::from(p.y) / tab.scale,
            tab.session.story(),
        ) {
            let mut selection = Selection::caret(pos);
            if extend && tab.session.sel.anchor.story == selection.focus.story {
                selection.anchor = tab.session.sel.anchor.clone();
            }
            tab.session.set_selection(selection);
            tab.session.page_hint = tab.page;
            tab.session.close_typing();
            tab.input_epoch = tab.input_epoch.wrapping_add(1);
            tab.composition = None;
            tab.preedit.clear();
            if clicks >= 2 {
                self.run_word(
                    if clicks == 2 {
                        "select.word"
                    } else {
                        "select.paragraph"
                    },
                    serde_json::json!({}),
                    w,
                    cx,
                );
            }
            w.focus(&self.focus, cx);
            w.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
    }

    pub(crate) fn word_body(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = self.colors();
        let viewport = w.viewport_size();
        let width = f32::from(viewport.width);
        let compact = width < 900.;
        let phone = width < 520.;
        let focus = self.focus.clone();
        let accepting = self.dialog.is_none() && focus.is_focused(w);
        let entity = cx.entity();
        let Some(id) = self.words.active else {
            return div();
        };
        let Some(tab) = self.word_mut() else {
            return div();
        };
        let epoch = tab.input_epoch;
        let tools = tab.inspector;
        let pages = tab.pages && !(compact && tools);
        let page = tab.page;
        let layout = tab.session.layout();
        let count = layout.pages.len();
        let Some(sheet) = layout.pages.get(page) else {
            return div().child("No page to display.");
        };
        let canvas_width = width
            - if compact {
                0.
            } else {
                (if tools { 242. } else { 0. }) + (if pages { 126. } else { 0. })
            };
        let canvas_height = (f32::from(viewport.height) - 146.).max(100.);
        let fit_width = (canvas_width - 36.) / sheet.w;
        let fit_height = (canvas_height - 36.) / sheet.h;
        let scale = tab
            .zoom
            .unwrap_or_else(|| {
                if tab.fit_width {
                    fit_width.min(1.5)
                } else {
                    fit_width.min(fit_height)
                }
            })
            .clamp(0.08, 4.);
        tab.scale = scale;
        let (pw, ph) = (sheet.w * scale, sheet.h * scale);
        let density = (scale * w.scale_factor()).min(3600. / sheet.w.max(sheet.h));
        let key = (
            tab.session.rev(),
            page,
            density.to_bits(),
            tab.session.in_header_footer(),
            tab.session.view.show_markup,
        );
        if tab.image.as_ref().is_none_or(|i| i.key != key) {
            let mut options = render::RenderOptions::default();
            options.display.markup = tab.session.view.show_markup;
            options.display.dim_header = !key.3;
            options.display.dim_body = key.3;
            options.baseline_snap = true;
            let bitmap = render::render_page(&tab.session.doc, sheet, density, &options);
            tab.image = ui::raster(bitmap.width, bitmap.height, bitmap.pixels)
                .ok()
                .map(|image| CachedPage { key, image });
        }
        let hook = tab.bounds.clone();
        let mut paper = div()
            .id("word-paper")
            .debug_selector(|| "word-paper".into())
            .flex_none()
            .relative()
            .w(px(pw))
            .h(px(ph))
            .bg(white())
            .shadow_md()
            .overflow_hidden()
            .cursor_text()
            .when_some(tab.image.as_ref(), |s, cache| {
                s.child(img(cache.image.clone()).absolute().size_full())
            })
            .when(tab.image.is_none(), |s| {
                s.child("This page could not be rendered.")
            })
            .child(
                gpui::canvas(
                    move |bounds, _, _| hook.set(bounds),
                    move |bounds, _, win, cx| {
                        if accepting {
                            win.handle_input(
                                &focus,
                                input::WordInput::new(bounds, entity.clone(), id, epoch),
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, event: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    s.word_pointer(
                        event.position,
                        event.modifiers.shift,
                        event.click_count,
                        w,
                        cx,
                    );
                }),
            )
            .on_mouse_move(cx.listener(|s, event: &MouseMoveEvent, w, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    s.word_pointer(event.position, true, 1, w, cx);
                }
            }));
        let sel = &tab.session.sel;
        if !sel.is_collapsed() {
            paper = paper.children(
                layout
                    .selection_rects(&tab.session.doc, &sel.anchor, &sel.focus, page)
                    .into_iter()
                    .filter(|(n, _)| *n == page)
                    .map(|(_, r)| {
                        div()
                            .absolute()
                            .left(px(r.x * scale))
                            .top(px(r.y * scale))
                            .w(px(r.w * scale))
                            .h(px(r.h * scale))
                            .bg(rgba(0x4094ff55))
                    }),
            );
        }
        let cursor = tab.composition.as_ref().map(|state| state.origin());
        let cursor = cursor.as_ref().unwrap_or(&sel.focus);
        if let Some(caret) = layout.caret_on(cursor, page).filter(|k| k.page == page) {
            let x = px(caret.x * scale);
            let y = px(caret.top * scale);
            let height = px((caret.height * scale).max(1.5));
            let bar = px((caret.width * scale).max(1.5));
            tab.caret_on_paper = Bounds::new(point(x, y), size(bar, height));
            if tab.reveal {
                tab.reveal = false;
                let mut offset = tab.scroll.offset();
                let edge = px(24.);
                for (position, limit, delta) in [
                    (x, px(canvas_width), &mut offset.x),
                    (y + height, px(canvas_height), &mut offset.y),
                ] {
                    if position + *delta > limit - edge * 2. {
                        *delta = limit - edge * 2. - position;
                    }
                    if position + *delta < edge {
                        *delta = (edge - position).min(px(0.));
                    }
                }
                tab.scroll.set_offset(offset);
            }
            if accepting && sel.is_collapsed() {
                paper = paper.child(
                    div()
                        .absolute()
                        .left(x)
                        .top(y)
                        .w(bar)
                        .h(height)
                        .bg(rgb(0x1564d2)),
                );
            }
            if !tab.preedit.is_empty() {
                paper = paper.child(
                    div()
                        .absolute()
                        .left(x)
                        .top(y)
                        .bg(white())
                        .text_color(black())
                        .underline()
                        .child(tab.preedit.clone()),
                );
            }
        }
        let body = col()
            .id("word-canvas")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&tab.scroll)
            .bg(c.canvas)
            .child(
                col()
                    .flex_none()
                    .w(px((pw + 36.).max(canvas_width)))
                    .h(px((ph + 36.).max(canvas_height)))
                    .items_center()
                    .justify_center()
                    .child(paper),
            );
        let mut toolbar = skaf_ui::chrome::toolbar(compact, c)
            .child(
                btn(
                    "word-pages",
                    "panel-left",
                    "Pages",
                    Command::Word(Action::Pages),
                    cx,
                )
                .selected(pages),
            )
            .when(!compact, |s| {
                s.child(
                    labeled(
                        "word-open",
                        "folder-open",
                        "Open",
                        Command::Pick(Pick::Open),
                        cx,
                    )
                    .outline(),
                )
                .child(rule(c))
            })
            .child(
                btn("word-undo", "undo-2", "Undo", Command::Undo, cx)
                    .enabled(tab.session.can_undo()),
            )
            .child(
                btn("word-redo", "redo-2", "Redo", Command::Redo, cx)
                    .enabled(tab.session.can_redo()),
            )
            .child(spacer());
        if !phone {
            let props = tab.session.caret_props();
            for (label, title, action, selected) in [
                ("B", "Bold", "format.bold", props.bold.unwrap_or(false)),
                (
                    "I",
                    "Italic",
                    "format.italic",
                    props.italic.unwrap_or(false),
                ),
                (
                    "U",
                    "Underline",
                    "format.underline",
                    props
                        .underline
                        .is_some_and(|u| u != skaf_docs::doc::props::Underline::None),
                ),
            ] {
                toolbar = toolbar.child(
                    button(action, title, Command::Word(Action::Run(action)), cx)
                        .enabled(!tab.storage.read_only())
                        .selected(selected)
                        .w(px(32.))
                        .h(px(32.))
                        .child(
                            div()
                                .when(label == "B", |s| s.font_weight(FontWeight::BOLD))
                                .when(label == "I", |s| s.italic())
                                .when(label == "U", |s| s.underline())
                                .child(label),
                        ),
                );
            }
            toolbar = toolbar.child(spacer()).child(btn(
                "word-search",
                "search",
                "Find",
                Command::Search,
                cx,
            ));
        }
        toolbar = toolbar
            .child(
                btn(
                    "word-inspector",
                    "panel-right",
                    "Document tools",
                    Command::Word(Action::Inspector),
                    cx,
                )
                .selected(tools),
            )
            .child(if compact {
                btn(
                    "word-export",
                    "download",
                    "Export PDF",
                    Command::Word(Action::Export),
                    cx,
                )
            } else {
                labeled(
                    "word-export",
                    "download",
                    "Export PDF",
                    Command::Word(Action::Export),
                    cx,
                )
                .outline()
            })
            .child(labeled("word-save", "save", "Save", Command::Save(false), cx).primary());
        // Bound thumbnail rendering and memory independently of the document length.
        tab.thumbnails
            .retain(|index, _| index.abs_diff(page) <= 2 && *index < count);
        if pages {
            for (i, target) in layout
                .pages
                .iter()
                .enumerate()
                .take(page + 3)
                .skip(page.saturating_sub(2))
            {
                let density = 160. / target.w.max(target.h);
                let key = (key.0, i, density.to_bits(), false, key.4);
                if tab.thumbnails.get(&i).is_none_or(|image| image.key != key) {
                    let mut options = render::RenderOptions::default();
                    options.display.markup = key.4;
                    let bitmap = render::render_page(&tab.session.doc, target, density, &options);
                    if let Ok(image) = ui::raster(bitmap.width, bitmap.height, bitmap.pixels) {
                        tab.thumbnails.insert(i, CachedPage { key, image });
                    }
                }
            }
        }
        let nav = col()
            .w(px(126.))
            .h_full()
            .flex_none()
            .bg(c.bg)
            .border_r_1()
            .border_color(c.line)
            .child(
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Pages"),
            )
            .child(
                col()
                    .id("word-navigator")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(8.))
                    .gap(px(4.))
                    .children((0..count).map(|i| {
                        let preview = tab.thumbnails.get(&i);
                        let target = &layout.pages[i];
                        let ratio = 96. / target.w.max(target.h);
                        button(
                            ("word-page", i),
                            format!("Page {}", i + 1),
                            Command::Word(Action::Page(i)),
                            cx,
                        )
                        .selected(i == page)
                        .h(px(if preview.is_some() { 138. } else { 36. }))
                        .flex_none()
                        .gap(px(6.))
                        .when_some(preview, |s, cache| {
                            s.flex_col().child(
                                img(cache.image.clone())
                                    .w(px(target.w * ratio))
                                    .h(px(target.h * ratio))
                                    .bg(white())
                                    .shadow_sm(),
                            )
                        })
                        .child(format!("Page {}", i + 1))
                    })),
            );
        let mut nav = pages.then_some(nav);
        let footer = row()
            .h(px(46.))
            .flex_none()
            .px(px(if phone { 4. } else { 14. }))
            .bg(c.bg)
            .border_t_1()
            .border_color(c.line)
            .when(tab.live.is_some(), |s| {
                s.child(div().text_size(px(12.)).child(if tab.session.dirty {
                    "Syncing"
                } else {
                    "Live"
                }))
            })
            .when(!phone && tab.live.is_none(), |s| {
                s.child(
                    div()
                        .text_color(c.muted)
                        .child(format!("{} words", tab.session.word_count())),
                )
            })
            .child(spacer())
            .child(
                btn(
                    "word-previous",
                    "chevron-left",
                    "Previous page",
                    Command::Next(-1),
                    cx,
                )
                .enabled(page > 0),
            )
            .child(format!("{} / {}", page + 1, count))
            .child(
                btn(
                    "word-next",
                    "chevron-right",
                    "Next page",
                    Command::Next(1),
                    cx,
                )
                .enabled(page + 1 < count),
            )
            .child(spacer())
            .child(btn(
                "word-out",
                "minus",
                "Zoom out",
                Command::Zoom(1. / 1.2),
                cx,
            ))
            .child(
                button("word-actual", "Actual size", Command::Actual, cx)
                    .w(px(54.))
                    .child(format!("{:.0}%", scale * 75.)),
            )
            .child(btn("word-in", "plus", "Zoom in", Command::Zoom(1.2), cx))
            .child(btn("word-fit", "maximize", "Fit page", Command::Fit, cx))
            .when(!phone, |s| {
                s.child(btn(
                    "word-width",
                    "move-horizontal",
                    "Fit width",
                    Command::Width,
                    cx,
                ))
            });
        let notice = if tab.storage.read_only() {
            Some("Read-only · Only an unchanged copy can be saved.")
        } else if tab.storage.path().is_some() && !tab.storage.can_overwrite() {
            Some("Save creates a copy. Some Word features may change.")
        } else {
            None
        };
        col()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .when_some(notice, |s, msg| {
                s.child(
                    div()
                        .bg(c.tint)
                        .px(px(14.))
                        .py(px(4.))
                        .text_size(px(12.))
                        .child(msg),
                )
            })
            .child(
                row()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(!compact, |s| s.children(nav.take()))
                    .child(body)
                    .when_some(nav, |s, panel| {
                        s.child(panel.absolute().left_0().top_0().bottom_0().shadow_md())
                    })
                    .when(tools, |s| {
                        s.child(self.word_inspector(w, cx).when(compact, |i| {
                            i.absolute().right_0().top_0().bottom_0().shadow_md()
                        }))
                    }),
            )
            .child(footer)
    }
}
