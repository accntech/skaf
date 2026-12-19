use super::*;

impl Editor {
    pub(crate) fn page_thumbnail(
        &self,
        n: usize,
        grid: bool,
        settle: Option<(Point<Pixels>, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let on = self.selection.contains(&n);
        let doc = self.doc();
        let aspect = doc
            .and_then(|d| d.info.pages.get(n))
            .map_or(0.77, |p| p.width / p.height.max(1.));
        let preview = self.preview.image(n, false);
        let id = if grid { "grid-page" } else { "nav-page" };
        let cell_height = px(if grid { GRID_ROW } else { THUMB });
        let drag_page = doc.map(|doc| DragPage::new(doc, n));
        let moving = cx.has_active_drag()
            && self.dragging_page.is_some_and(|drag| {
                drag.source == n || (on && self.selection.contains(&drag.source))
            });
        let (focus, hover, opacity) = window.with_element_namespace((id, n), |w| {
            let focus = ui::surface::focus_handle("focus".into(), w, cx).tab_stop(true);
            let hover = w.use_state(cx, |_, _| false);
            let target = if *hover.read(cx) && !cx.has_active_drag() {
                1.
            } else {
                0.
            };
            let opacity = motion::tween("hover", target, 150, w, cx);
            (focus, hover, opacity)
        });
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        if focused {
            // Only reveal on keyboard entry, so scrolling away remains possible.
            window.use_keyed_state((id, n), cx, |_, _| {
                if grid {
                    self.reveal_grid_page(n);
                } else {
                    self.reveal_page(n);
                }
            });
        }
        let (body, paper_size) = thumbnail::Thumbnail {
            page: n,
            grid,
            aspect,
            selected: on,
            focused,
            hover_opacity: opacity,
            settle,
            moving,
        }
        .render(c, preview.clone());
        col()
            .id((id, n))
            .debug_selector(move || format!("{id}-{n}"))
            .role(Role::Button)
            .aria_label(format!("Page {}", n + 1))
            .track_focus(&focus)
            .cursor_pointer()
            .flex_none()
            .items_center()
            .justify_center()
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |over, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *over;
                    cx.notify();
                });
            })
            .aria_selected(on)
            .h(cell_height)
            .when(grid, |s| s.w(px(GRID_COL)))
            .when(!grid, |s| s.w_full())
            .child(body)
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if this.organizer.busy() {
                    return;
                }
                if !grid {
                    this.dispatch(Command::ScrollToPage(n), window, cx);
                    return;
                }
                if e.click_count() > 1 {
                    this.dispatch(Command::Jump(n), window, cx);
                    return;
                }
                if grid && e.modifiers().shift {
                    this.selection = (this.page().min(n)..=this.page().max(n)).collect();
                } else if grid && e.modifiers().secondary(cx) {
                    if !this.selection.insert(n) && this.selection.len() > 1 {
                        this.selection.remove(&n);
                        if n == this.page()
                            && let Some(id) = this.active
                            && let Some(&first) = this.selection.first()
                        {
                            this.tabs.view_mut(id).page = first;
                        }
                    }
                } else {
                    this.goto(n, cx);
                }
                if grid {
                    this.sync_organizer_range(window, cx);
                }
                cx.notify();
            }))
            .when_some(
                drag_page.filter(|_| {
                    self.dialog.is_none() && !self.content.is_editing() && !self.organizer.busy()
                }),
                |s, page| {
                    let cell_width = if grid {
                        px(GRID_COL)
                    } else {
                        self.nav_scroll.bounds().size.width
                    };
                    let paper_center = point(
                        cell_width / 2.,
                        (cell_height - THUMB_LABEL_GAP - THUMB_LABEL_HEIGHT) / 2.,
                    );
                    let editor = cx.weak_entity();
                    let count = if on { self.selection.len() } else { 1 };
                    s.child(page_drag::drop_marker(page, c))
                        .on_drag(page, move |drag, grab, _, cx| {
                            if let Some(editor) = editor.upgrade() {
                                editor.update(cx, |editor, cx| {
                                    editor.dragging_page = Some(*drag);
                                    editor.grid_reorder = None;
                                    cx.notify();
                                });
                            }
                            cx.new(|_| {
                                page_drag::Preview::new(
                                    paper_size,
                                    paper_center,
                                    grab,
                                    preview.clone(),
                                    count,
                                    c,
                                )
                            })
                        })
                        .on_drop(cx.listener(move |this, drag: &DragPage, window, cx| {
                            this.drop_page(*drag, n, grid, window, cx);
                        }))
                },
            )
    }

    fn split_page(
        &self,
        page: usize,
        manual: bool,
        marks: &BTreeSet<usize>,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let after = page + 1;
        let marked = marks.contains(&after);
        let color = if self.prefs.dark {
            rgb(0x60a5fa)
        } else {
            rgb(0x2563eb)
        };
        let aspect = self
            .doc()
            .and_then(|doc| doc.info.pages.get(page))
            .map_or(0.77, |info| info.width / info.height.max(1.));
        let height = (126. / aspect).min(175.);
        let paper = page_drag::paper(
            size(px(height * aspect), px(height)),
            self.preview.image(page, false),
        );
        let divider = || {
            col()
                .items_center()
                .justify_center()
                .size_full()
                .gap(px(4.))
                .when(marked, |s| s.child(div().w(px(2.)).h(px(112.)).bg(color)))
                .when(!marked, |s| {
                    s.children((0..17).map(|_| div().w(px(2.)).h(px(3.)).bg(c.muted)))
                })
        };
        col()
            .relative()
            .w(px(GRID_COL))
            .h(px(GRID_ROW))
            .items_center()
            .justify_center()
            .gap(THUMB_LABEL_GAP)
            .child(row().h(px(185.)).justify_center().child(paper.shadow_sm()))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(THUMB_LABEL_HEIGHT)
                    .text_color(c.muted)
                    .child(after.to_string()),
            )
            .when(after < self.count() && (manual || marked), |s| {
                let label = format!("Split after page {after}");
                s.child(
                    col()
                        .absolute()
                        .right_0()
                        .top(px(19.))
                        .h(px(152.))
                        .w(px(26.))
                        .child(if manual {
                            let toggle = cx.listener(move |this, _: &ClickEvent, w, cx| {
                                this.toggle_split_mark(after, w, cx);
                            });
                            control(("split-divider", after), label.clone(), c)
                                .without_pressed_fill()
                                .debug_selector(move || format!("split-divider-{after}"))
                                .size_full()
                                .aria_selected(marked)
                                .tooltip(move |_, cx| ui::tooltip(label.clone(), cx))
                                .child(divider())
                                .on_click(toggle)
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, w, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                        {
                                            w.prevent_default();
                                            cx.stop_propagation();
                                            this.toggle_split_mark(after, w, cx);
                                        }
                                    },
                                ))
                                .into_any_element()
                        } else {
                            divider().into_any_element()
                        }),
                )
            })
    }

    pub fn organizer(
        &self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors();
        let split = self.split_setup.as_ref().map(|_| self.split_marks(cx));
        let cols = ((width - 28.) / GRID_COL).floor().max(1.) as usize;
        let range = self.visible_thumbs(width, height, true);
        let before = (range.start / cols) as f32 * GRID_ROW;
        let after = (self.count().saturating_sub(range.end).div_ceil(cols)) as f32 * GRID_ROW;
        let reorder = self.grid_reorder.as_ref().and_then(|reorder| {
            reorder
                .progress(self.doc()?, window, cx)
                .map(|t| (reorder, t))
        });
        let content = col()
            .py(px(16.))
            .items_center()
            .child(div().flex_none().h(px(before)))
            .child(
                row()
                    .flex_wrap()
                    .flex_none()
                    .w(px(GRID_COL * cols as f32))
                    .children(range.map(|n| {
                        if let Some((manual, marks)) = &split {
                            return self.split_page(n, *manual, marks, cx).into_any_element();
                        }
                        let settle = reorder.and_then(|(reorder, t)| reorder.thumbnail(n, cols, t));
                        self.page_thumbnail(n, true, settle, window, cx)
                            .into_any_element()
                    })),
            )
            .child(div().flex_none().h(px(after)));
        col()
            .flex_1()
            .min_w_0()
            .bg(c.canvas)
            .child(self.page_list(PageList::Grid, content, cx))
    }
}
