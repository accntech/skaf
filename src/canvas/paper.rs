use super::*;

pub(super) fn page_gutter(width: Pixels) -> Pixels {
    if width < px(480.) {
        px(10.)
    } else {
        PAGE_GUTTER.width
    }
}

pub(super) fn page_scale(
    zoom: Zoom,
    viewport: Size<Pixels>,
    clearance: Pixels,
    [width, height]: [f32; 2],
) -> f32 {
    let margin = page_gutter(viewport.width) * 2. + PAGE_TOOLBAR_EDGE;
    let fit = f32::from(viewport.width - margin).max(60.) / width.max(1.);
    match zoom {
        Zoom::Width => fit,
        Zoom::Fit => fit.min(
            f32::from(viewport.height - clearance - PAGE_GUTTER.height * 2.).max(60.)
                / height.max(1.),
        ),
        Zoom::Scale(scale) => scale,
    }
}

pub(crate) fn page_stage(
    viewport: Size<Pixels>,
    paper: Size<Pixels>,
    clearance: Pixels,
) -> Size<Pixels> {
    size(
        viewport
            .width
            .max(paper.width + page_gutter(viewport.width) * 2.),
        (viewport.height - clearance).max(paper.height + PAGE_GUTTER.height * 2.),
    )
}

impl Editor {
    pub(super) fn active_paper(
        &self,
        n: usize,
        viewport: Bounds<Pixels>,
        studio_strip: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let info = &self.doc().expect("active document").info.pages[n];
        let z = self.scale;
        let (pw, ph) = (info.width * z, info.height * z);
        let alignment = self.prefs.alignment;
        let moving = if alignment.snap_page {
            self.markup
                .moving_bounds()
                .or_else(|| self.moving_qr_bounds())
                .or_else(|| self.moving_content_bounds())
                .or_else(|| self.moving_component_bounds())
        } else {
            None
        };
        let bounds = self.page_bounds.clone();
        let painted = self.painted_page.clone();
        let remember_paper = !self.continuous() && self.preview.main_ready(n);
        let text_drag = self.text_drag_mode();
        let custom = cursor::tracks(self.tool)
            && self.dialog.is_none()
            && self.comment.is_none()
            && !text_drag
            && !self.content.is_editing();
        let (picture_background, pictures) = self.picture_drag_layers(n).unzip();
        let moved_background = self.markup.move_background().or(picture_background);
        let moving_layers = moved_background.is_some();
        let mut paper = div()
            .id("paper")
            .relative()
            .flex_none()
            .w(px(pw))
            .h(px(ph))
            .bg(white())
            .shadow_md()
            .overflow_hidden()
            .cursor(if self.in_studio() {
                self.studio_cursor()
            } else if custom || self.comment.is_some() {
                CursorStyle::Arrow
            } else if self.tool == Tool::Select {
                self.markup.move_cursor()
            } else if self.tool == Tool::Move {
                self.component_cursor()
            } else {
                self.text_cursor().unwrap_or_else(|| {
                    if text_drag {
                        CursorStyle::Arrow
                    } else {
                        cursor::system(self.tool)
                    }
                })
            })
            .when_some(
                moved_background.or_else(|| self.preview.image(n, true)),
                |s, image| s.child(img(image).size_full()),
            )
            .when(!moving_layers, |s| {
                s.children(self.preview.detail_layers(n, z))
            })
            .when_some(self.preview.error().map(str::to_owned), |s, msg| {
                s.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bg(white())
                        .text_color(c.danger)
                        .p(px(16.))
                        .child(msg),
                )
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up));
        let mut marks: Vec<_> = if moving_layers {
            Vec::new()
        } else {
            self.preview.pending(n).to_vec()
        };
        if let Some(range) = self.selected_text.clone()
            && let Some(text) = self.preview.text(n)
        {
            let tool = if self.gesture.is_some() {
                self.tool
            } else {
                Tool::Select
            };
            marks.push(Mark::text(
                tool,
                text.line_rects(range).into(),
                self.markup.style(tool),
            ));
        }
        if let Some(g) = &self.gesture
            && g.points.len() > 1
        {
            marks.push(Mark::drawing(self.tool, &g.points, &self.markup));
        }
        // Lay the tinted page below other pending ink so it cannot cover it.
        marks.sort_by_key(|mark| mark.highlight_style().is_none());
        let marks: Vec<_> = marks
            .into_iter()
            .map(|mark| {
                let highlight = mark
                    .highlight_style()
                    .and_then(|style| self.preview.highlight(n, style));
                (mark, highlight)
            })
            .collect();
        #[cfg(target_os = "macos")]
        let tool = self.tool;
        #[cfg(target_os = "macos")]
        let paper_cursor = {
            self.paper_cursor
                .note_glyph(markup::note_glyph(self.markup.note_icon()));
            self.paper_cursor.clone()
        };
        paper = paper.child(
            gpui::canvas(
                move |b, window, _| {
                    bounds.set(b);
                    custom.then(|| window.insert_hitbox(b, HitboxBehavior::Normal))
                },
                move |b, target, window, _cx| {
                    if remember_paper {
                        painted.set(Some(PaintedPage {
                            number: n,
                            bounds: Bounds::new(b.origin - viewport.origin, b.size),
                        }));
                    }
                    #[cfg(target_os = "macos")]
                    paper_cursor.track(tool, target, window, _cx);
                    #[cfg(not(target_os = "macos"))]
                    let _ = target;
                    for (mark, highlight) in &marks {
                        mark.paint(b, z, highlight.as_ref(), window);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        );
        // Search matches stay above both the pending and rendered annotations.
        if let Some(text) = self.preview.text(n) {
            let matches = self
                .results
                .iter()
                .enumerate()
                .filter(|(_, hit)| hit.0 == n && self.panel == Some(Panel::Search))
                .map(|(i, hit)| {
                    (
                        hit.1.clone(),
                        if i == self.result {
                            rgba(0xff8c0077)
                        } else {
                            rgba(0xffd60061)
                        },
                    )
                });
            for (range, color) in matches {
                for [x, y, r, b] in text.line_rects(range) {
                    paper = paper.child(
                        div()
                            .absolute()
                            .left(px(x * z))
                            .top(px(y * z))
                            .w(px((r - x) * z))
                            .h(px((b - y) * z))
                            .bg(color),
                    );
                }
            }
        }
        paper = paper
            .children(self.note_tooltips(n, cx))
            .children(self.markup.move_overlay(
                z,
                [info.width.into(), info.height.into()],
                self.doc(),
                n,
            ))
            .when(self.tool == Tool::Box, |p| {
                if let Some(g) = &self.gesture
                    && g.points.len() > 1
                    && let Some(&[x, y]) = g.points.last()
                {
                    let [l, t] = g.start;
                    let bounds = [l.min(x), t.min(y), l.max(x), t.max(y)].map(f64::from);
                    p.child(markup::measurement(
                        bounds,
                        z,
                        [info.width.into(), info.height.into()],
                    ))
                } else {
                    p
                }
            })
            .children(pictures)
            .children(self.content_overlay(n, cx))
            .when(
                (alignment.grid && self.focus_mode.is_none()) || moving.is_some(),
                |p| {
                    p.child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                alignment::paint(alignment, bounds, viewport, z, moving, window);
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                },
            )
            .children(self.form_overlay(n, cx))
            .children(self.studio_overlay(n, z, studio_strip))
            .children(self.note_preview())
            .children(self.qr_overlay())
            .children(self.selection_toolbar(n, cx));
        paper
    }

    pub fn paper(
        &self,
        n: usize,
        viewport: Bounds<Pixels>,
        studio_strip: bool,
        cx: &Context<Self>,
    ) -> Div {
        let Some(info) = self.doc().and_then(|d| d.info.pages.get(n)) else {
            return div().flex_1().child("No pages to display");
        };
        if self.continuous() {
            return self.continuous_paper(viewport, studio_strip, cx);
        }
        let c = self.colors();
        let paper = self.active_paper(n, viewport, studio_strip, cx);
        let backdrop = self
            .preview
            .previous_page(n)
            .zip(self.painted_page.get())
            .and_then(|((page, image), painted)| {
                (page == painted.number).then_some((painted.bounds, image))
            });
        let paper_size = size(px(info.width * self.scale), px(info.height * self.scale));
        let clearance = self.page_toolbar_clearance();
        let stage = page_stage(viewport.size, paper_size, clearance);
        let paper_bounds = Bounds::new(Point::from(stage - paper_size) / 2., paper_size);
        // Let the bottom of the page scroll clear of the toolbar's default position.
        let stage_height = stage.height + clearance;
        col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .bg(c.canvas)
            .child(
                self.scroll_viewport(cx)
                    .when(stage_height <= viewport.size.height + px(0.5), |s| {
                        s.on_scroll(cx.listener(|this, e: &ScrollEvent, w, cx| {
                            let step = this.wheel.turn(e);
                            if step != 0
                                && !this.studio.dragging()
                                && this.gesture.is_none()
                                && !this.markup.moving()
                                && !this.component_dragging()
                                && this.comment.is_none()
                            {
                                this.dispatch(Command::Next(step), w, cx);
                            }
                        }))
                    })
                    .child(
                        col().w(stage.width).h(stage_height).child(
                            row()
                                .relative()
                                .flex_none()
                                .h(stage.height)
                                .justify_center()
                                .child(paper)
                                .children(self.comment_editor(
                                    viewport.size,
                                    stage.height,
                                    paper_bounds,
                                    cx,
                                )),
                        ),
                    ),
            )
            .when_some(backdrop, |canvas, (bounds, image)| {
                // Keep the previous sheet in place until the new page raster arrives.
                canvas.child(
                    div()
                        .id("page-backdrop")
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .bg(c.canvas)
                        .cursor(CursorStyle::Arrow)
                        .block_mouse_except_scroll()
                        .child(
                            div()
                                .debug_selector(|| "page-backdrop".into())
                                .absolute()
                                .left(bounds.origin.x)
                                .top(bounds.origin.y)
                                .w(bounds.size.width)
                                .h(bounds.size.height)
                                .bg(white())
                                .shadow_md()
                                .child(img(image).size_full()),
                        ),
                )
            })
            .child(self.canvas_scrollbar(c))
            .when(self.focus_mode.is_none(), |s| {
                s.child(self.page_controls(viewport, 1., cx))
            })
    }

    pub(super) fn scroll_viewport(&self, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("viewport")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&self.canvas_scroll)
            .on_pinch(cx.listener(|s, e: &PinchEvent, w, cx| {
                s.dispatch(Command::Zoom((1. + e.delta).max(0.5)), w, cx)
            }))
    }

    pub(super) fn canvas_scrollbar(&self, c: Colors) -> Scrollbar {
        Scrollbar::new(&self.canvas_scroll)
            .mode(if self.focus_mode.is_some() {
                ScrollbarMode::Scrolling
            } else {
                ScrollbarMode::Always
            })
            .styles(|s| {
                s.track(|track| {
                    track
                        .width(Scrollbar::width())
                        .bg(transparent_black())
                        .border_color(transparent_black())
                })
                .thumb(|thumb| thumb.bg(c.muted))
            })
    }
}
