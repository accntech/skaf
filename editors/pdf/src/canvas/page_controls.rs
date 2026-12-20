use super::*;

impl Editor {
    fn page_target(&self, cx: &App) -> Option<usize> {
        self.page_input
            .read(cx)
            .value()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=self.count()).contains(n))
            .map(|n| n - 1)
    }

    pub(crate) fn focus_page_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reveal_focus_toolbar(cx);
        self.page_input.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    pub(crate) fn page_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus if w.last_input_was_keyboard() => {
                if self.content.is_editing()
                    || self.inline_field.is_some()
                    || self.comment.is_some()
                {
                    self.dispatch(Command::GoToPage, w, cx);
                } else {
                    self.focus_page_input(w, cx);
                }
            }
            InputEvent::PressEnter { .. } => {
                if let Some(page) = self.page_target(cx) {
                    self.dispatch(Command::ScrollToPage(page), w, cx);
                } else {
                    input.update(cx, |field, cx| field.select_all(w, cx));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn page_toolbar_clearance(&self) -> Pixels {
        self.page_toolbar
            .clearance
            .unwrap_or(PAGE_TOOLBAR_CLEARANCE)
    }

    pub(super) fn anchor_single_page(
        &self,
        page: Size<Pixels>,
        viewport: Size<Pixels>,
        scale: f32,
        old_clearance: Pixels,
        clearance: Pixels,
    ) {
        let scroll = &self.canvas_scroll;
        let offset = scroll.offset();
        // An offset queued before the first layout is already in destination coordinates.
        if offset.y >= px(0.) || scroll.max_offset().y == px(0.) {
            return;
        }
        let paper_at = |zoom| size(page.width * zoom, page.height * zoom);
        let old_paper = paper_at(self.scale);
        let old_stage = page_stage(scroll.bounds().size, old_paper, old_clearance);
        let new_paper = paper_at(scale);
        let new_stage = page_stage(viewport, new_paper, clearance);
        let new_max = (new_stage.height + clearance - viewport.height).max(px(0.));
        let top = if -offset.y >= scroll.max_offset().y - px(0.5) {
            new_max
        } else {
            let old_margin = (old_stage.height - old_paper.height) / 2.;
            let new_margin = (new_stage.height - new_paper.height) / 2.;
            (new_margin + (-offset.y - old_margin) * (scale / self.scale)).clamp(px(0.), new_max)
        };
        scroll.set_offset(point(offset.x, -top));
    }

    pub(crate) fn page_number_field(&self, compact: bool, cx: &Context<Self>) -> Stateful<Div> {
        let count = self.count();
        let digits = count.to_string().len().max(2);
        ui::field(&self.page_input, self.page_target(cx).is_none(), |input| {
            ui::input_height(
                ui::numeric_input(input),
                px(if compact { 38. } else { 26. }),
            )
            .aria_label(format!("Page number, 1 to {count}"))
            .text_center()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .line_height(px(19.))
            .py_0()
            .px(px(4.))
        })
        .id("jump")
        .debug_selector(|| "jump".into())
        .w(px(14. + 8. * digits as f32 + 2. * ui::FIELD_GUTTER))
        .mx(px(-2.))
        // Select on the first press, before the text editor places its caret.
        .capture_any_mouse_down(cx.listener(|s, ev: &MouseDownEvent, w, cx| {
            if ev.button == MouseButton::Left && !s.page_input.focus_handle(cx).is_focused(w) {
                s.dispatch(Command::GoToPage, w, cx);
                w.prevent_default();
                cx.stop_propagation();
            }
        }))
        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
        .tooltip(|_, cx| ui::tooltip("Go to page", cx))
    }

    pub(crate) fn page_toolbar_grip(
        toolbar_anchor: Rc<Cell<Point<Pixels>>>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id("page-toolbar-grip")
            .debug_selector(|| "page-toolbar-grip".into())
            .size(px(28.))
            .flex_none()
            .justify_center()
            .rounded(ui::surface::CONTROL)
            .text_color(c.muted)
            .hover(|s| s.bg(c.hover))
            .cursor(CursorStyle::OpenHand)
            .tooltip(|_, cx| ui::tooltip("Move page toolbar", cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let toolbar_anchor = toolbar_anchor.clone();
                    move |this, event: &MouseDownEvent, window, _| {
                        this.page_toolbar.grab = event.position - toolbar_anchor.get();
                        window.prevent_default();
                    }
                }),
            )
            .on_drag(PageToolbarDrag, |_, _, _, cx| cx.new(|_| PageToolbarDrag))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<PageToolbarDrag>, _, cx| {
                    let origin = this.word().map_or_else(
                        || this.canvas_scroll.bounds().origin,
                        |tab| tab.scroll.bounds().origin,
                    );
                    let position = event.event.position - this.page_toolbar.grab - origin;
                    if this.focus_mode.is_some() {
                        this.page_toolbar.focus_position = Some(position);
                        this.reveal_focus_toolbar(cx);
                    } else {
                        this.page_toolbar.position = Some(position);
                    }
                    cx.notify();
                }),
            )
            .child(icon("grip-vertical", 16.))
    }

    pub(super) fn page_controls(
        &self,
        viewport: Bounds<Pixels>,
        focus: bool,
        opacity: f32,
        cx: &Context<Self>,
    ) -> Positioner {
        let c = self.colors();
        let slide = px(8.) * (1. - opacity);
        let mut boundary = viewport.inset(PAGE_TOOLBAR_EDGE);
        boundary.size.height += slide;
        let bottom = if focus { px(40.) } else { PAGE_TOOLBAR_EDGE };
        let centered = viewport.bottom_center() - point(px(0.), bottom);
        let p = self.page();
        let count = self.count();
        let digits = count.to_string().len().max(2);
        // Each extra digit needs space in both the page field and the total.
        let extra_width = px(16. * (digits - 2) as f32);
        let compact = viewport.size.width < px(if focus { 500. } else { 504. }) + extra_width;
        let show_fit = viewport.size.width >= px(400.) + extra_width;
        let fit = self
            .active
            .and_then(|id| self.tabs.get(&id))
            .map(|v| v.zoom);
        let position = if focus {
            self.page_toolbar.focus_position
        } else {
            self.page_toolbar.position.filter(|_| !compact)
        };
        let anchor = position.map_or(centered, |position| viewport.origin + position);
        let anchor = anchor + point(px(0.), slide);
        let mode = self.focus_mode.as_ref().filter(|_| focus);
        let focus_bounds = mode.map(|mode| mode.bounds.clone());
        let target = if compact && focus {
            px(36.)
        } else if compact {
            px(44.)
        } else {
            px(32.)
        };
        let toolbar_anchor = Rc::new(Cell::new(anchor));
        let grip = Self::page_toolbar_grip(toolbar_anchor.clone(), c, cx);
        Positioner::corner(Anchor::BottomCenter, anchor)
            .boundary(boundary)
            .on_position(move |position| {
                toolbar_anchor.set(position.bounds.bottom_center());
                if let Some(bounds) = &focus_bounds {
                    bounds.set(position.bounds);
                }
            })
            .child(
                row()
                    .id("page-toolbar")
                    .debug_selector(|| "page-toolbar".into())
                    .max_w(boundary.size.width)
                    .h(px(if compact {
                        52.
                    } else if focus {
                        46.
                    } else {
                        42.
                    }))
                    .opacity(opacity)
                    .text_color(c.fg)
                    .when_some(mode, |s, mode| {
                        s.track_focus(&mode.controls)
                            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                            .on_hover(cx.listener(Self::hover_focus_toolbar))
                    })
                    .px(px(5.))
                    .gap(px(2.))
                    .squircle_frame(px(11.), c.bg, c.line)
                    .shadow_sm()
                    .when(focus, |s| s.block_mouse_except_scroll())
                    .when(!focus, |s| s.occlude())
                    .cursor(CursorStyle::Arrow)
                    .when(focus || !compact, |s| s.child(grip))
                    .when(!compact, |s| s.child(rule(c)))
                    .child(
                        btn(
                            "prev",
                            "chevron-left",
                            "Previous page",
                            Command::Next(-1),
                            cx,
                        )
                        .size(target)
                        .enabled(p > 0),
                    )
                    .child(self.page_number_field(compact, cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(!compact, |s| s.mx(px(4.)))
                            .text_color(c.muted)
                            .child(format!("/  {count}")),
                    )
                    .child(
                        btn("next", "chevron-right", "Next page", Command::Next(1), cx)
                            .size(target)
                            .enabled(p + 1 < count),
                    )
                    .when(!compact, |s| {
                        s.child(rule(c)).child(btn(
                            "out",
                            "minus",
                            "Zoom out",
                            Command::Zoom(1. / 1.2),
                            cx,
                        ))
                    })
                    .child(self.zoom_button(compact, cx))
                    .when(!compact, |s| {
                        s.child(btn("in", "plus", "Zoom in", Command::Zoom(1.2), cx))
                            .child(rule(c))
                    })
                    .when(show_fit, |s| {
                        s.child(
                            btn("fit", "fit-page", "Fit page  ⌘0", Command::Fit, cx)
                                .size(target)
                                .selected(!focus && fit == Some(Zoom::Fit)),
                        )
                    })
                    .when(!compact && !focus, |s| {
                        s.child(
                            btn("width", "move-horizontal", "Fit width", Command::Width, cx)
                                .selected(fit == Some(Zoom::Width)),
                        )
                    })
                    .when(!compact && !focus, |s| {
                        s.child(rule(c)).child(self.page_view_button(cx))
                    })
                    .when(!focus, |s| s.child(self.alignment_button(target, cx)))
                    .when(focus, |s| {
                        s.when(!compact, |s| s.child(rule(c))).child(
                            button(
                                "exit-focus",
                                "Exit focus mode  Esc",
                                Command::ToggleFocusMode,
                                cx,
                            )
                            .tip("Exit focus mode  Esc")
                            .h(target)
                            .min_w(target)
                            .px(px(5.))
                            .gap(px(8.))
                            .justify_center()
                            .child(icon("minimize-2", 17.))
                            .when(!compact, |s| {
                                s.child(
                                    div()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(c.muted.opacity(0.55))
                                        .px(px(4.))
                                        .text_size(px(12.))
                                        .line_height(px(18.))
                                        .child("Esc"),
                                )
                            }),
                        )
                    }),
            )
    }
}
