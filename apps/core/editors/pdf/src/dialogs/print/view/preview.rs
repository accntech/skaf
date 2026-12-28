use super::*;
use gpui_base::{Spring, spring};

const THUMB_SCROLL: Spring = Spring::new(Duration::from_millis(185)).with_epsilon(0.25);

fn stage_bg(c: Colors) -> Rgba {
    if c.dark {
        c.canvas
    } else {
        c.bg.blend(c.fg.alpha(0.075))
    }
}

fn paper_edge(c: Colors) -> Rgba {
    if c.dark {
        rgba(0xffffff1a)
    } else {
        rgba(0x00000018)
    }
}

fn hud_bg(c: Colors) -> Rgba {
    if c.dark {
        c.bg.blend(c.fg.alpha(0.06)).alpha(0.94)
    } else {
        c.bg.alpha(0.94)
    }
}

fn hud_divider(c: Colors) -> Div {
    div().w(px(1.)).h(px(16.)).flex_none().mx(px(3.)).bg(c.line)
}

fn stage_frame(c: Colors, inner: impl IntoElement) -> Div {
    // Keep overflow clipping on an inner wrapper so the -1px squircle outline is never clipped
    // and paints cleanly above child backgrounds (such as the thumbnail rail).
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .rounded(px(10.))
        .border_1()
        .child(::ui::surface::fill(px(10.), stage_bg(c)).inset(px(-1.)))
        .child(
            div()
                .size_full()
                .rounded(px(9.))
                .overflow_hidden()
                .child(inner),
        )
        .child(::ui::surface::outline(px(10.), px(1.), c.line))
}

fn fit_dimensions(raw_w: f32, raw_h: f32, available: Size<Pixels>) -> Size<Pixels> {
    let rw = raw_w.max(1.);
    let rh = raw_h.max(1.);
    let aw = f32::from(available.width).max(40.);
    let ah = f32::from(available.height).max(40.);
    let scale = (aw / rw).min(ah / rh);
    size(
        px((rw * scale).round().max(1.)),
        px((rh * scale).round().max(1.)),
    )
}

fn fit_sheet(image: &RenderImage, available: Size<Pixels>) -> Size<Pixels> {
    let raw = image.size(0);
    fit_dimensions(raw.width.0 as f32, raw.height.0 as f32, available)
}

fn fit_sheet_points(sheet_size: (f64, f64), available: Size<Pixels>) -> Size<Pixels> {
    fit_dimensions(sheet_size.0 as f32, sheet_size.1 as f32, available)
}

fn thumb_dimensions(sheet_size: (f64, f64)) -> Size<Pixels> {
    let w = (sheet_size.0 as f32).max(1.);
    let h = (sheet_size.1 as f32).max(1.);
    let scale = (64. / w).min(82. / h);
    size(
        px((w * scale).round().max(24.)),
        px((h * scale).round().max(24.)),
    )
}

fn measure_bounds(cell: std::rc::Rc<Cell<Bounds<Pixels>>>) -> Canvas<()> {
    gpui::canvas(
        move |bounds, w, _| {
            let previous = cell.get();
            let dx = (f32::from(bounds.size.width) - f32::from(previous.size.width)).abs();
            let dy = (f32::from(bounds.size.height) - f32::from(previous.size.height)).abs();
            cell.set(bounds);
            if dx > 0.5 || dy > 0.5 {
                w.refresh();
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .inset_0()
}

fn track_continuous_scroll(
    scroll: ScrollHandle,
    last_y: std::rc::Rc<Cell<Pixels>>,
    expanded: bool,
    weak: WeakEntity<Editor>,
) -> Canvas<()> {
    gpui::canvas(
        move |_, _, cx| {
            let y = scroll.offset().y;
            if (f32::from(y) - f32::from(last_y.get())).abs() > 0.5 {
                last_y.set(y);
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |editor, cx| {
                        editor.sync_continuous_index(expanded, cx);
                    });
                });
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .inset_0()
}

fn hud_pill(c: Colors) -> Div {
    row()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .p(px(4.))
        .squircle_frame(px(11.), hud_bg(c), c.line)
        .shadow_md()
        .occlude()
}

impl Setup {
    pub(in crate::dialogs::print) fn sheet_spec(&self, with_paper: bool) -> Option<String> {
        let job = self.prepared.as_ref()?;
        let current = job.sheets().get(self.index)?;
        let (w, h) = current.size;
        let mut scales = current.placed.iter().map(|p| {
            let m = p.matrix.0;
            m[0].hypot(m[1]) * 100.
        });
        let scale = scales
            .next()
            .filter(|first| scales.all(|s| (s - first).abs() < 0.01))
            .map(|s| format!("  ·  Scale {s:.0}%"))
            .unwrap_or_default();
        let dims = format!("{:.1} × {:.1} mm{scale}", w * 25.4 / 72., h * 25.4 / 72.);
        if with_paper {
            let paper = self.paper_label();
            if !paper.contains("mm") && paper != "Match document" {
                return Some(format!("{paper}  ·  {dims}"));
            }
        }
        Some(dims)
    }

    fn paper_card(
        &self,
        image: Option<&Arc<RenderImage>>,
        dimensions: Size<Pixels>,
        c: Colors,
    ) -> Div {
        div()
            .relative()
            .flex_none()
            .w(dimensions.width)
            .h(dimensions.height)
            .bg(white())
            .rounded(px(2.))
            .border_1()
            .border_color(paper_edge(c))
            .shadow_md()
            .overflow_hidden()
            .when_some(image, |card, img_arc| {
                card.child(img(img_arc.clone()).size_full())
            })
    }

    fn side_arrow(
        id: &'static str,
        label: &'static str,
        glyph: &'static str,
        delta: isize,
        enabled: bool,
        size_px: Pixels,
        cx: &Context<Editor>,
    ) -> ::ui::Button {
        ::ui::action_button(
            id,
            label,
            cx.listener(move |e, _, _, cx| {
                if let Some(s) = e.print_setup() {
                    let index = s.index.saturating_add_signed(delta);
                    e.preview_side(index, cx);
                }
            }),
        )
        .enabled(enabled)
        .size(size_px)
        .child(icon(glyph, 16.))
    }

    fn thumbnails_rail(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let Some(job) = &self.prepared else {
            return div();
        };
        let sheets = job.sheets();
        let rail_bg = c.bg.blend(c.fg.alpha(if c.dark { 0.02 } else { 0.025 }));
        let mut offsets = Vec::with_capacity(sheets.len());
        let mut y = 14.;
        let items: Vec<_> = sheets
            .iter()
            .enumerate()
            .map(|(i, sheet)| {
                let selected = i == self.index;
                let dims = thumb_dimensions(sheet.size);
                // Match button padding (4*2) + gap (4) + 11px label line (~15px).
                let item_h = f32::from(dims.height) + 27.;
                offsets.push((y, item_h));
                y += item_h + 12.;
                let mut page = div()
                    .w(dims.width)
                    .h(dims.height)
                    .bg(white())
                    .rounded(px(2.))
                    .overflow_hidden()
                    .shadow_sm()
                    .when(selected, |d| d.border_2().border_color(c.accent))
                    .when(!selected, |d| d.border_1().border_color(paper_edge(c)));
                if let Some(thumb) = self.thumbs.get(&i).or_else(|| self.side_images.get(&i)) {
                    page = page.child(img(thumb.clone()).size_full());
                } else {
                    page = page.child(
                        col()
                            .size_full()
                            .p(px(7.))
                            .gap(px(4.))
                            .child(div().h(px(4.)).w(relative(0.65)).bg(rgba(0x27272a33)))
                            .child(div().h(px(2.5)).w(relative(0.85)).bg(rgba(0x71717a26)))
                            .child(div().h(px(2.5)).w(relative(0.72)).bg(rgba(0x71717a26))),
                    );
                }
                ::ui::action_button(
                    ("print-thumb", i),
                    format!("Side {}", i + 1),
                    cx.listener(move |e, _, _, cx| {
                        e.preview_side(i, cx);
                    }),
                )
                .debug_selector(move || format!("print-thumb-{i}"))
                .flex_col()
                .h_auto()
                .p(px(4.))
                .gap(px(4.))
                .child(page)
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { c.fg } else { c.muted })
                        .child(format!("{}", i + 1)),
                )
            })
            .collect();
        *self.thumb_offsets.borrow_mut() = offsets;
        let list = col()
            .id("print-thumbs-list")
            .min_h_0()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.thumbs_scroll)
            .items_center()
            .gap(px(12.))
            .pt(px(14.))
            .pb(px(72.))
            .px(px(10.))
            .children(items);
        div()
            .relative()
            .flex_none()
            .w(px(104.))
            .h_full()
            .bg(rail_bg)
            .border_r_1()
            .border_color(c.line)
            .child(
                ::ui::smooth_scroll_with(list, &self.thumbs_scroll).on_input(cx.listener(
                    |e, _, _, _| {
                        if let Some(s) = e.print_setup() {
                            s.following_thumb.set(None);
                        }
                    },
                )),
            )
            .child(scrollbar(&self.thumbs_scroll))
    }

    pub(super) fn expanded_preview(
        &self,
        c: Colors,
        compact: bool,
        layout: PreviewLayout,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Div {
        let sides = self.prepared.as_ref().map_or(0, |job| job.sheets().len());
        let continuous = self.continuous && sides > 1;
        let rail_target = if sides > 1 && self.show_thumbs && !compact {
            104.
        } else {
            0.
        };
        let rail_space = motion::tween("print-preview-rail", rail_target, 195, window, cx);
        let pad_x = if compact { 14. } else { 28. };
        let pad_top = if layout == PreviewLayout::Inset {
            36.
        } else if compact {
            14.
        } else {
            24.
        };
        let pad_bottom = if compact { 60. } else { 72. };
        let measured = self.preview_viewport.get().size;
        let fallback = if compact {
            size(px(260.), px(280.))
        } else {
            size(px(680.), px(460.))
        };
        let box_size = if measured.width > px(1.) && measured.height > px(1.) {
            measured
        } else {
            fallback
        };
        let avail = size(
            (box_size.width - px(pad_x * 2.)).max(px(60.)),
            (box_size.height - px(pad_top + pad_bottom)).max(px(60.)),
        );
        let zoomed_in = self.preview_zoom.is_zoomed();

        let mut viewport = div()
            .id("print-pan")
            .debug_selector(|| "print-pan".into())
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.preview_scroll)
            .cursor(if zoomed_in {
                if self.preview_pan.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                }
            } else {
                CursorStyle::Arrow
            })
            .capture_pinch(cx.listener(|e, event: &PinchEvent, _, cx| {
                if event.delta != 0.
                    && let Some(s) = e.print_setup()
                    && s.fallback_image().is_some()
                    && s.preview_viewport.get().contains(&event.position)
                {
                    s.preview_zoom = s.preview_zoom.zoom_by((1. + event.delta).max(0.5));
                    s.preview_pan = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|e, event: &ScrollEvent, _, cx| {
                let Some(s) = e.print_setup() else {
                    return;
                };
                if event.modifiers.platform || event.modifiers.control {
                    let delta = f32::from(event.delta.pixel_delta(px(48.)).y);
                    if delta != 0. && s.fallback_image().is_some() {
                        s.preview_zoom = s
                            .preview_zoom
                            .zoom_by((1. + delta / 240.).clamp(0.75, 1.35));
                        s.preview_pan = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                let sides = s.prepared.as_ref().map_or(0, |job| job.sheets().len());
                if s.continuous && sides > 1 {
                    let weak = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |editor, cx| {
                            editor.sync_continuous_index(true, cx);
                        });
                    });
                    return;
                }
                if !s.preview_zoom.is_zoomed() {
                    let step = s.preview_wheel.turn(event);
                    if step != 0 {
                        let next = s.index.saturating_add_signed(step as isize);
                        cx.stop_propagation();
                        e.preview_side(next, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|e, event: &MouseDownEvent, _, cx| {
                    if let Some(s) = e.print_setup()
                        && s.preview_zoom.is_zoomed()
                    {
                        s.preview_pan = Some((event.position, s.preview_scroll.offset()));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|e, event: &MouseMoveEvent, w, cx| {
                if let Some(s) = e.print_setup()
                    && let Some((start, origin)) = s.preview_pan
                {
                    if event.pressed_button != Some(MouseButton::Left) {
                        s.preview_pan = None;
                        cx.notify();
                        return;
                    }
                    let delta = event.position - start;
                    s.preview_scroll.set_offset(origin + delta);
                    if s.continuous {
                        let weak = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |editor, cx| {
                                editor.sync_continuous_index(true, cx);
                            });
                        });
                    }
                    w.refresh();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|e, _, _, cx| {
                    if let Some(s) = e.print_setup()
                        && s.preview_pan.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|e, _, _, cx| {
                    if let Some(s) = e.print_setup()
                        && s.preview_pan.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            );

        if continuous && let Some(job) = &self.prepared {
            let factor = self.preview_zoom.factor();
            let gap = if compact { 12. } else { 16. };
            let mut offsets = Vec::with_capacity(job.sheets().len());
            let mut y = 0.;
            let mut max_w = f32::from(box_size.width);
            let mut cards = Vec::with_capacity(job.sheets().len());
            for (i, sheet) in job.sheets().iter().enumerate() {
                let base = fit_sheet_points(sheet.size, avail);
                let paper_size = size(
                    px((f32::from(base.width) * factor).round().max(1.)),
                    px((f32::from(base.height) * factor).round().max(1.)),
                );
                let h = f32::from(paper_size.height);
                offsets.push((y, h));
                y += h + gap;
                max_w = max_w.max(f32::from(paper_size.width) + pad_x * 2.);
                let img_opt = self.displayed_for(i);
                cards.push(
                    div()
                        .id(("print-expanded-sheet", i))
                        .flex_none()
                        .when(!zoomed_in, |d| {
                            d.cursor(CursorStyle::PointingHand).on_click(cx.listener(
                                move |e, _, _, cx| {
                                    if let Some(s) = e.print_setup() {
                                        s.index = i;
                                        s.preview_zoom = PreviewZoom::Percent(150);
                                        s.preview_pan = None;
                                        cx.notify();
                                    }
                                },
                            ))
                        })
                        .child(self.paper_card(img_opt, paper_size, c)),
                );
            }
            *self.expanded_sheet_offsets.borrow_mut() = offsets;
            let total_h = (pad_top + y - gap + pad_bottom).max(f32::from(box_size.height));
            let max_scroll = (total_h - f32::from(box_size.height)).max(0.);
            if let Some(target) = self.pending_scroll.take()
                && target == self.index
            {
                self.start_continuous_jump(false, cx);
            }
            self.apply_continuous_jump(true, max_scroll, window, cx);
            viewport = viewport.child(
                col()
                    .w(px(max_w))
                    .min_h(px(total_h))
                    .items_center()
                    .gap(px(gap))
                    .pt(px(pad_top))
                    .pb(px(pad_bottom))
                    .px(px(pad_x))
                    .children(cards),
            );
        } else if let Some(image) = self.fallback_image() {
            let base = fit_sheet(image, avail);
            let factor = self.preview_zoom.factor();
            let paper_size = size(
                px((f32::from(base.width) * factor).round().max(1.)),
                px((f32::from(base.height) * factor).round().max(1.)),
            );
            let card = div()
                .id("print-expanded-paper")
                .flex_none()
                .when(!zoomed_in, |d| {
                    d.cursor(CursorStyle::PointingHand)
                        .on_click(cx.listener(|e, _, _, cx| {
                            if let Some(s) = e.print_setup() {
                                s.preview_zoom = PreviewZoom::Percent(150);
                                s.preview_pan = None;
                                cx.notify();
                            }
                        }))
                })
                .child(self.paper_card(Some(image), paper_size, c));
            let content_w = (paper_size.width + px(pad_x * 2.)).max(box_size.width);
            let content_h = (paper_size.height + px(pad_top + pad_bottom)).max(box_size.height);
            viewport = viewport.child(
                div()
                    .w(content_w)
                    .h(content_h)
                    .flex()
                    .items_center()
                    .justify_center()
                    .pt(px(pad_top))
                    .pb(px(pad_bottom))
                    .px(px(pad_x))
                    .child(card),
            );
        } else if self.problem.is_none() {
            viewport = viewport.child(
                row()
                    .size_full()
                    .justify_center()
                    .text_color(c.muted)
                    .child(LiveRegion::new("print-loading", "Preparing preview…")),
            );
        } else {
            viewport = viewport.child(
                row()
                    .size_full()
                    .justify_center()
                    .text_color(c.muted)
                    .child("Check settings"),
            );
        }

        let btn_size = px(if compact { 34. } else { 28. });
        let mut hud = hud_pill(c);
        if sides > 1 {
            if !compact {
                hud = hud
                    .child(
                        ::ui::action_button(
                            "print-thumbs",
                            "Toggle page strip",
                            cx.listener(|e, _, _, cx| {
                                if let Some(s) = e.print_setup() {
                                    s.show_thumbs ^= true;
                                    let should_load = s.show_thumbs;
                                    if should_load {
                                        s.follow_thumbnail();
                                    }
                                    cx.notify();
                                    if should_load {
                                        e.ensure_print_thumbs(cx);
                                    }
                                }
                            }),
                        )
                        .selected(self.show_thumbs)
                        .size(btn_size)
                        .child(icon("panel-left", 15.))
                        .tip("Toggle pages"),
                    )
                    .child(
                        ::ui::action_button(
                            "print-continuous",
                            "Toggle continuous scroll",
                            cx.listener(|e, _, _, cx| {
                                if let Some(s) = e.print_setup() {
                                    s.continuous ^= true;
                                    s.preview_pan = None;
                                    if s.continuous {
                                        s.pending_scroll.set(Some(s.index));
                                        cx.notify();
                                        e.ensure_continuous_sheets(cx);
                                    } else {
                                        s.preview_scroll.set_offset(Point::default());
                                        cx.notify();
                                    }
                                }
                            }),
                        )
                        .selected(self.continuous)
                        .size(btn_size)
                        .child(icon("continuous-scroll", 15.))
                        .tip("Continuous scroll"),
                    )
                    .child(hud_divider(c));
            }
            hud = hud
                .child(Self::side_arrow(
                    "print-prev",
                    "Previous side",
                    "chevron-left",
                    -1,
                    self.index > 0,
                    btn_size,
                    cx,
                ))
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.fg)
                        .child(if compact {
                            format!("{}/{}", self.index + 1, sides)
                        } else {
                            format!("Side {} of {sides}", self.index + 1)
                        }),
                )
                .child(Self::side_arrow(
                    "print-next",
                    "Next side",
                    "chevron-right",
                    1,
                    self.index + 1 < sides,
                    btn_size,
                    cx,
                ))
                .child(hud_divider(c));
        }
        hud = hud
            .child(
                ::ui::action_button(
                    "print-zoom-out",
                    "Zoom out",
                    cx.listener(|e, _, _, cx| {
                        if let Some(s) = e.print_setup() {
                            s.preview_zoom = s.preview_zoom.zoom_out();
                            s.preview_pan = None;
                            cx.notify();
                        }
                    }),
                )
                .enabled(self.fallback_image().is_some() && self.preview_zoom.can_zoom_out())
                .size(btn_size)
                .child(icon("minus", 14.))
                .tip("Zoom out"),
            )
            .child(
                ::ui::action_button(
                    "print-zoom",
                    "Toggle preview zoom",
                    cx.listener(|e, _, _, cx| {
                        if let Some(s) = e.print_setup() {
                            s.preview_zoom = s.preview_zoom.toggle();
                            s.preview_pan = None;
                            cx.notify();
                        }
                    }),
                )
                .enabled(self.fallback_image().is_some())
                .h(btn_size)
                .min_w(px(if compact { 44. } else { 48. }))
                .px(px(8.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(self.preview_zoom.label())
                .tip("Switch Fit and 150%"),
            )
            .child(
                ::ui::action_button(
                    "print-zoom-in",
                    "Zoom in",
                    cx.listener(|e, _, _, cx| {
                        if let Some(s) = e.print_setup() {
                            s.preview_zoom = s.preview_zoom.zoom_in();
                            s.preview_pan = None;
                            cx.notify();
                        }
                    }),
                )
                .enabled(self.fallback_image().is_some() && self.preview_zoom.can_zoom_in())
                .size(btn_size)
                .child(icon("plus", 14.))
                .tip("Zoom in"),
            );

        let stage_area = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .child(measure_bounds(self.preview_viewport.clone()))
            .when(continuous, |d| {
                d.child(track_continuous_scroll(
                    self.preview_scroll.clone(),
                    self.expanded_scroll_y.clone(),
                    true,
                    cx.weak_entity(),
                ))
            })
            .child(
                ::ui::smooth_scroll_with(viewport, &self.preview_scroll).on_input(cx.listener(
                    |e, _, _, _| {
                        if let Some(s) = e.print_setup() {
                            s.cancel_continuous_jump(true);
                        }
                    },
                )),
            )
            .when(zoomed_in || continuous, |d| {
                d.child(gpui_base::Scrollbar::new(&self.preview_scroll).viewport_from_layout())
            })
            .when(zoomed_in && !compact, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .right(px(12.))
                        .px(px(9.))
                        .py(px(3.))
                        .squircle_frame(::ui::surface::CONTROL, hud_bg(c), c.line)
                        .text_size(px(11.))
                        .text_color(c.muted)
                        .child("Drag or scroll to pan"),
                )
            })
            .when(layout == PreviewLayout::Inset, |d| {
                d.when_some(self.sheet_spec(false), |d, spec| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .left(px(10.))
                            .px(px(8.))
                            .py(px(2.))
                            .squircle_frame(::ui::surface::CONTROL, hud_bg(c), c.line)
                            .text_size(px(11.))
                            .text_color(c.muted)
                            .child(spec),
                    )
                })
            })
            .child(
                row()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(if compact { 10. } else { 14. }))
                    .justify_center()
                    .child(hud),
            );

        let rail = (rail_space > 0.).then(|| self.thumbnails_rail(c, cx));
        if rail.is_some() {
            let following = self.following_thumb.take() == Some(self.thumbs_scroll.offset().y);
            let offset = self.thumbs_scroll.offset().y;
            let target = if following {
                self.thumbnail_offset(self.index)
            } else {
                offset
            };
            let y = spring(
                "print-thumbs-scroll",
                target,
                THUMB_SCROLL.with_travel(rail_space > 0. && following),
                window,
                cx,
            );
            if y != offset {
                self.thumbs_scroll.set_offset(point(px(0.), y));
            }
            if y != target {
                self.following_thumb.set(Some(y));
            }
        }
        let inner = row()
            .size_full()
            .items_stretch()
            .when_some(rail, |r, rail| {
                r.child(
                    row()
                        .items_stretch()
                        .flex_none()
                        .justify_end()
                        .overflow_hidden()
                        .w(px(rail_space))
                        .child(rail),
                )
            })
            .child(stage_area);
        stage_frame(c, inner)
    }

    pub(super) fn expand_button(&self, compact: bool, cx: &Context<Editor>) -> ::ui::Button {
        ::ui::action_button(
            "print-expand",
            "Enlarge preview",
            cx.listener(|e, _, w, cx| {
                if let Some(s) = e.print_setup() {
                    s.expanded = true;
                    s.preview_zoom = PreviewZoom::Fit;
                    s.preview_pan = None;
                    if s.continuous {
                        s.pending_scroll.set(Some(s.index));
                    }
                    if s.show_thumbs {
                        s.follow_thumbnail();
                    }
                    w.focus(&s.trigger("Back", cx), cx);
                    cx.notify();
                    e.ensure_print_thumbs(cx);
                    e.ensure_continuous_sheets(cx);
                }
            }),
        )
        .track_focus(&self.trigger("Enlarge preview", cx))
        .enabled(self.fallback_image().is_some())
        .size(px(if compact { 44. } else { 32. }))
        .when(!compact, |b| b.outline())
        .child(icon("maximize", 16.))
        .tip("Enlarge preview")
    }

    pub(super) fn dimensions(&self, c: Colors) -> Div {
        let Some(spec) = self.sheet_spec(false) else {
            return div();
        };
        div()
            .flex_none()
            .text_size(px(12.))
            .text_color(c.muted)
            .text_center()
            .child(spec)
    }

    pub(super) fn preview(
        &self,
        controls: &Controls<'_>,
        layout: PreviewLayout,
        window: &Window,
    ) -> Div {
        let inset = layout == PreviewLayout::Inset;
        let horizontal = layout == PreviewLayout::Beside;
        let c = controls.c;
        let sides = self.prepared.as_ref().map_or(0, |job| job.sheets().len());
        let continuous = !inset && !horizontal && self.continuous && sides > 1;
        let pad_x = if inset {
            6.
        } else if horizontal {
            10.
        } else if controls.compact {
            12.
        } else {
            20.
        };
        let pad_top = if inset {
            6.
        } else if horizontal {
            10.
        } else {
            42.
        };
        let pad_bottom = if inset {
            6.
        } else if horizontal {
            10.
        } else if controls.compact {
            72.
        } else {
            64.
        };

        let measured = self.inline_viewport.get().size;
        let fallback = if inset {
            size(px(180.), px(180.))
        } else if horizontal {
            size(px(220.), px(180.))
        } else if controls.compact {
            size(px(280.), px(360.))
        } else {
            size(px(460.), px(460.))
        };
        let box_size = if measured.width > px(1.) && measured.height > px(1.) {
            measured
        } else {
            fallback
        };
        let avail = size(
            (box_size.width - px(pad_x * 2.)).max(px(60.)),
            (box_size.height - px(pad_top + pad_bottom)).max(px(60.)),
        );

        let mut paper = row()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .justify_center()
            .debug_selector(|| "print-paper".into());

        if continuous && let Some(job) = &self.prepared {
            let gap = if controls.compact { 12. } else { 14. };
            let mut offsets = Vec::with_capacity(sides);
            let mut y = 0.;
            let mut cards = Vec::with_capacity(sides);
            for (i, sheet) in job.sheets().iter().enumerate() {
                let fitted = fit_sheet_points(sheet.size, avail);
                let h = f32::from(fitted.height);
                offsets.push((y, h));
                y += h + gap;
                let img_opt = self.displayed_for(i);
                cards.push(
                    div()
                        .id(("print-inline-sheet", i))
                        .flex_none()
                        .cursor(CursorStyle::PointingHand)
                        .on_click(controls.cx.listener(move |e, _, w, cx| {
                            if let Some(s) = e.print_setup()
                                && s.fallback_image().is_some()
                            {
                                s.index = i;
                                s.expanded = true;
                                s.preview_zoom = PreviewZoom::Fit;
                                s.preview_pan = None;
                                s.pending_scroll.set(Some(i));
                                if s.show_thumbs {
                                    s.follow_thumbnail();
                                }
                                w.focus(&s.trigger("Back", cx), cx);
                                cx.notify();
                                e.ensure_print_thumbs(cx);
                                e.ensure_continuous_sheets(cx);
                            }
                        }))
                        .child(self.paper_card(img_opt, fitted, c)),
                );
            }
            *self.inline_sheet_offsets.borrow_mut() = offsets;
            let total_h = (pad_top + y - gap + pad_bottom).max(f32::from(box_size.height));
            let max_scroll = (total_h - f32::from(box_size.height)).max(0.);
            self.apply_continuous_jump(false, max_scroll, window, controls.cx);
            let list = col()
                .id("print-inline-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.inline_scroll)
                .items_center()
                .gap(px(gap))
                .pt(px(pad_top))
                .pb(px(pad_bottom))
                .px(px(pad_x))
                .on_scroll(controls.cx.listener(|_, _: &ScrollEvent, _, cx| {
                    let weak = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |editor, cx| {
                            editor.sync_continuous_index(false, cx);
                        });
                    });
                }))
                .children(cards);
            paper = paper
                .child(track_continuous_scroll(
                    self.inline_scroll.clone(),
                    self.inline_scroll_y.clone(),
                    false,
                    controls.cx.weak_entity(),
                ))
                .child(
                    ::ui::smooth_scroll_with(list, &self.inline_scroll).on_input(
                        controls.cx.listener(|e, _, _, _| {
                            if let Some(s) = e.print_setup() {
                                s.cancel_continuous_jump(false);
                            }
                        }),
                    ),
                )
                .child(scrollbar(&self.inline_scroll));
        } else if let Some(image) = self.fallback_image() {
            let fitted = fit_sheet(image, avail);
            let card = div()
                .id("print-inline-sheet")
                .flex_none()
                .cursor(CursorStyle::PointingHand)
                .on_click(controls.cx.listener(|e, _, w, cx| {
                    if let Some(s) = e.print_setup()
                        && s.fallback_image().is_some()
                    {
                        s.expanded = true;
                        s.preview_zoom = PreviewZoom::Fit;
                        s.preview_pan = None;
                        if s.continuous {
                            s.pending_scroll.set(Some(s.index));
                        }
                        if s.show_thumbs {
                            s.follow_thumbnail();
                        }
                        w.focus(&s.trigger("Back", cx), cx);
                        cx.notify();
                        e.ensure_print_thumbs(cx);
                        e.ensure_continuous_sheets(cx);
                    }
                }))
                .child(self.paper_card(Some(image), fitted, c));
            paper = paper
                .when(!inset && !horizontal, |p| {
                    p.pt(px(pad_top)).pb(px(pad_bottom)).px(px(pad_x))
                })
                .child(card);
        } else if self.problem.is_none() {
            paper = paper
                .text_color(c.muted)
                .child(LiveRegion::new("print-loading", "Preparing preview…"));
        } else {
            paper = paper.text_color(c.muted).child("Check settings");
        }

        let mut sheet = row()
            .id("print-preview")
            .debug_selector(|| "print-preview".into())
            .size_full()
            .justify_center()
            .relative()
            .when(inset || horizontal, |s| {
                s.p(px(if inset { 6. } else { 8. }))
            })
            .when(!continuous, |s| {
                s.on_scroll(controls.cx.listener(|e, event: &ScrollEvent, _, cx| {
                    if let Some(s) = e.print_setup() {
                        let step = s.preview_wheel.turn(event);
                        if step != 0 {
                            let next = s.index.saturating_add_signed(step as isize);
                            cx.stop_propagation();
                            e.preview_side(next, cx);
                        }
                    }
                }))
            })
            .child(measure_bounds(self.inline_viewport.clone()));

        let mut preview = col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .gap(px(6.))
            .when(horizontal, |s| s.flex_row());

        let effective_sides = self
            .prepared
            .as_ref()
            .map_or(self.displayed_sides, |job| job.sheets().len());
        let has_chrome =
            self.prepared.is_some() || (self.problem.is_none() && self.displayed_image.is_some());
        if has_chrome && effective_sides > 0 {
            let sides = effective_sides;
            let ready = self.prepared.is_some();
            let target = controls.target();
            let previous = Self::side_arrow(
                "print-prev",
                "Previous side",
                "chevron-left",
                -1,
                ready && self.index > 0,
                target,
                controls.cx,
            );
            let next = Self::side_arrow(
                "print-next",
                "Next side",
                "chevron-right",
                1,
                ready && self.index + 1 < sides,
                target,
                controls.cx,
            );

            if inset {
                return preview.child(stage_frame(
                    c,
                    sheet.child(previous).child(paper).child(next),
                ));
            }

            if horizontal {
                let navigation = col()
                    .flex_none()
                    .w(px(235.))
                    .gap(px(4.))
                    .justify_center()
                    .items_center()
                    .child(self.dimensions(c))
                    .child(
                        row()
                            .flex_none()
                            .justify_center()
                            .w_full()
                            .gap(px(6.))
                            .child(previous)
                            .child(format!("Side {} of {sides}", self.index + 1))
                            .child(next)
                            .child(self.expand_button(controls.compact, controls.cx)),
                    );
                return preview
                    .child(stage_frame(c, sheet.child(paper)))
                    .child(navigation);
            }

            let hud_size = px(if controls.compact { 44. } else { 28. });
            let mut hud = hud_pill(c);
            if sides > 1 {
                hud = hud
                    .child(Self::side_arrow(
                        "print-prev",
                        "Previous side",
                        "chevron-left",
                        -1,
                        ready && self.index > 0,
                        hud_size,
                        controls.cx,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.fg)
                            .child(format!("{} / {sides}", (self.index + 1).min(sides))),
                    )
                    .child(Self::side_arrow(
                        "print-next",
                        "Next side",
                        "chevron-right",
                        1,
                        ready && self.index + 1 < sides,
                        hud_size,
                        controls.cx,
                    ))
                    .child(hud_divider(c));
            }
            let expand = ::ui::action_button(
                "print-expand",
                "Enlarge preview",
                controls.cx.listener(|e, _, w, cx| {
                    if let Some(s) = e.print_setup() {
                        s.expanded = true;
                        s.preview_zoom = PreviewZoom::Fit;
                        s.preview_pan = None;
                        if s.continuous {
                            s.pending_scroll.set(Some(s.index));
                        }
                        if s.show_thumbs {
                            s.follow_thumbnail();
                        }
                        w.focus(&s.trigger("Back", cx), cx);
                        cx.notify();
                        e.ensure_print_thumbs(cx);
                        e.ensure_continuous_sheets(cx);
                    }
                }),
            )
            .track_focus(&self.trigger("Enlarge preview", controls.cx))
            .enabled(self.fallback_image().is_some())
            .h(hud_size)
            .when(controls.compact, |b| b.w(hud_size))
            .when(!controls.compact, |b| b.px(px(9.)).gap(px(5.)))
            .child(icon("maximize", 14.))
            .when(!controls.compact, |b| b.text_size(px(12.)).child("Enlarge"))
            .tip("Enlarge preview");

            hud = hud.child(expand);

            let spec = self
                .sheet_spec(false)
                .or_else(|| self.displayed_spec.clone());
            sheet = sheet
                .child(paper)
                .when_some(spec, |s, spec| {
                    s.child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .left(px(12.))
                            .px(px(8.))
                            .py(px(3.))
                            .squircle_frame(::ui::surface::CONTROL, hud_bg(c), c.line)
                            .text_size(px(11.))
                            .text_color(c.muted)
                            .child(spec),
                    )
                })
                .child(
                    row()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(if controls.compact { 10. } else { 12. }))
                        .justify_center()
                        .child(hud),
                );
            preview = preview.child(stage_frame(c, sheet));
        } else {
            preview = preview.child(stage_frame(c, sheet.child(paper)));
        }
        preview
    }
}
