use super::*;
use desktop_shell::controls::PAGE_TOOLBAR_HEIGHT;
use gpui_base::Positioner;
use skaf_docs_ui::chrome::PageControls;

const TARGET: Pixels = px(24.);
const FOCUS_BAR_INSET: Pixels = px(40.);

#[derive(Default)]
struct FocusToolbarDrag {
    grab_offset: Cell<Option<Point<Pixels>>>,
}

impl Render for FocusToolbarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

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

    pub(super) fn active_page_input(&self) -> &Entity<InputState> {
        self.word()
            .map_or(&self.page_input, word::WordTab::page_input)
    }

    pub(crate) fn focus_page_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reveal_focus_toolbar(cx);
        self.active_page_input().update(cx, |field, cx| {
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

    pub(super) fn anchor_single_page(
        &self,
        page: Size<Pixels>,
        viewport: Size<Pixels>,
        scale: f32,
    ) {
        let scroll = &self.canvas_scroll;
        let offset = scroll.offset();
        // An offset queued before the first layout is already in destination coordinates.
        if offset.y >= px(0.) || scroll.max_offset().y == px(0.) {
            return;
        }
        let paper_at = |zoom| size(page.width * zoom, page.height * zoom);
        let old_paper = paper_at(self.scale);
        let old_stage = page_stage(scroll.bounds().size, old_paper);
        let new_paper = paper_at(scale);
        let new_stage = page_stage(viewport, new_paper);
        let new_max = (new_stage.height - viewport.height).max(px(0.));
        let top = if -offset.y >= scroll.max_offset().y - px(0.5) {
            new_max
        } else {
            let old_margin = (old_stage.height - old_paper.height) / 2.;
            let new_margin = (new_stage.height - new_paper.height) / 2.;
            (new_margin + (-offset.y - old_margin) * (scale / self.scale)).clamp(px(0.), new_max)
        };
        scroll.set_offset(point(offset.x, -top));
    }

    fn page_number_field(&self, floating: bool, cx: &Context<Self>) -> Stateful<Div> {
        let count = self.count();
        let digits = count.to_string().len().max(2);
        let current = self.page_target(cx).unwrap_or_else(|| self.page());
        ::ui::NumberControl::new(&self.page_input, format!("Page number, 1 to {count}"), "")
            .invalid(self.page_target(cx).is_none())
            .height(px(if floating { 26. } else { 21. }))
            .configure(|input| {
                input
                    .text_center()
                    .font_weight(FontWeight::MEDIUM)
                    .px(px(4.))
            })
            .digits_only()
            .hide_step_buttons()
            .on_first_press(cx.listener(|editor, _, w, cx| {
                editor.dispatch(Command::GoToPage, w, cx);
            }))
            .selectors("page-increase", "page-decrease")
            .step_enabled(current + 1 < count, current > 0)
            .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
                let next = current.saturating_add_signed(*direction as isize);
                editor.dispatch(Command::ScrollToPage(next), w, cx);
            }))
            .build()
            .id("jump")
            .debug_selector(|| "jump".into())
            .w(px(14. + 8. * digits as f32 + 2. * ::ui::FIELD_GUTTER))
            .mx(px(-2.))
            .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
            .tooltip(|_, cx| ::ui::tooltip("Go to page", cx))
    }

    pub(crate) fn pdf_page_controls(&self, floating: bool, cx: &Context<Self>) -> PageControls {
        let zoom = self
            .pdf_active()
            .and_then(|id| self.workspace.primary.tabs.get(&id))
            .map_or(Zoom::Fit, |view| view.zoom);
        let tool = match self.tool {
            Tool::Select => "Select",
            Tool::Move => "Move",
            Tool::Pan => "Pan",
            Tool::Text => "Add text",
            Tool::Highlight => "Highlight",
            Tool::Underline => "Underline",
            Tool::Pen => "Draw",
            Tool::Note => "Sticky note",
            Tool::QrCode => "QR code",
            Tool::Box => "Rectangle",
            Tool::Sign => "Draw signature",
            Tool::EditText => "Edit text",
            Tool::EditImage => "Edit image",
        };
        let comments = self.doc().map_or(0, |doc| {
            doc.info
                .annotations
                .iter()
                .filter(|a| a.is_comment())
                .count()
        });
        let status = match comments {
            0 => tool.into(),
            1 => format!("{tool} · 1 comment"),
            n => format!("{tool} · {n} comments"),
        };
        PageControls {
            page: self.page(),
            count: self.count(),
            zoom,
            field: self.page_number_field(floating, cx),
            details: None,
            status: Some(status),
        }
    }

    pub(crate) fn page_toolbar(
        &self,
        controls: PageControls,
        width: f32,
        transition: &motion::FocusTransition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fullscreen_progress = self.fullscreen_toolbar_progress(window, cx);
        if transition.focus_controls {
            return self.focus_toolbar_opacity(window, cx).map_or_else(
                || Empty.into_any_element(),
                |opacity| {
                    self.focus_page_toolbar(
                        controls,
                        window.viewport_size(),
                        opacity,
                        fullscreen_progress,
                        transition.toolbar_reveal,
                        cx,
                    )
                    .into_any_element()
                },
            );
        }

        let PageControls {
            page,
            count,
            zoom,
            field,
            details,
            status,
        } = controls;
        let c = self.colors();
        let docs = self.word().is_some();
        let id = if docs {
            "word-page-toolbar"
        } else {
            "page-toolbar"
        };
        let width = width - 16. * count.to_string().len().saturating_sub(2) as f32;
        // On narrow windows the percentage opens the full Page view menu.
        let has_details = details.is_some();
        let compact = width < if has_details { 570. } else { 490. };
        let show_steps = width >= if has_details { 460. } else { 350. };
        let slider = (width >= if has_details { 640. } else { 550. })
            .then(|| self.status_zoom_slider(window, cx));
        let show_status = width >= if has_details { 720. } else { 590. };
        let total = if docs || width < 350. {
            format!("of {count}")
        } else if count == 1 {
            "of 1 page".into()
        } else {
            format!("of {count} pages")
        };
        let action = |pdf: &'static str,
                      word: &'static str,
                      symbol: &'static str,
                      tip: &'static str,
                      command| {
            button(if docs { word } else { pdf }, tip, command, cx)
                .tip(tip)
                .size(TARGET)
                .child(icon(symbol, 14.))
        };
        let dock = row()
            .id(id)
            .debug_selector(move || id.into())
            .flex_none()
            .w_full()
            .h(px(PAGE_TOOLBAR_HEIGHT))
            .opacity(transition.toolbar_reveal)
            .when(fullscreen_progress < 1., |s| {
                s.relative()
                    .top(px(8.) * (1. - fullscreen_progress))
                    .opacity(0.65 + 0.35 * fullscreen_progress)
            })
            .bg(c.bg)
            .border_t_1()
            .border_color(c.line)
            .text_color(c.fg)
            .text_size(px(12.))
            .px(px(6.))
            .gap(px(2.))
            .child(
                action(
                    "prev",
                    "word-previous",
                    "chevron-left",
                    "Previous page",
                    Command::Next(-1),
                )
                .enabled(page > 0),
            )
            .when(
                docs && width >= if has_details { 410. } else { 350. },
                |s| s.child(div().mx(px(3.)).child("Page")),
            )
            .child(field)
            .child(
                div()
                    .id("page-total")
                    .debug_selector(|| "page-total".into())
                    .flex_none()
                    .mx(px(3.))
                    .text_color(c.muted)
                    .child(total),
            )
            .child(
                action(
                    "next",
                    "word-next",
                    "chevron-right",
                    "Next page",
                    Command::Next(1),
                )
                .enabled(page + 1 < count),
            )
            .when_some(details, |s, details| {
                s.when(width >= 410., |s| s.child(rule(c))).child(details)
            })
            .when_some(status.filter(|_| show_status), |s, status| {
                s.when_else(
                    has_details,
                    |s| s.child(div().px(px(4.)).text_color(c.muted).child("·")),
                    |s| s.child(rule(c)),
                )
                .child(div().min_w_0().truncate().text_color(c.muted).child(status))
            })
            .child(::ui::spacer())
            .when(!compact, |s| {
                s.child(
                    action("fit", "word-fit", "fit-page", "Fit page  ⌘0", Command::Fit)
                        .selected(zoom == Zoom::Fit),
                )
                .child(
                    action(
                        "width",
                        "word-width",
                        "move-horizontal",
                        "Fit width",
                        Command::Width,
                    )
                    .selected(zoom == Zoom::Width),
                )
                .child(self.page_view_button(cx))
            })
            .child(self.alignment_button(TARGET, cx))
            .when(show_steps, |s| {
                s.child(rule(c))
                    .child(action(
                        "out",
                        "word-out",
                        "minus",
                        "Zoom out",
                        Command::Zoom(1. / 1.2),
                    ))
                    .children(slider)
                    .child(action(
                        "in",
                        "word-in",
                        "plus",
                        "Zoom in",
                        Command::Zoom(1.2),
                    ))
            })
            .child(self.zoom_button(compact, TARGET, cx));
        // The fixed-height row follows the top of its shrinking slot. The window
        // clips the part that slides below the viewport.
        col()
            .flex_none()
            .h(px(transition.dock_height()))
            .child(dock)
            .into_any_element()
    }

    fn focus_page_toolbar(
        &self,
        controls: PageControls,
        size: Size<Pixels>,
        opacity: f32,
        fullscreen_progress: f32,
        reveal: f32,
        cx: &Context<Self>,
    ) -> Positioner {
        let PageControls {
            page, count, field, ..
        } = controls;
        let c = self.colors();
        let docs = self.word().is_some();
        let width = f32::from(size.width) - 16. * count.to_string().len().saturating_sub(2) as f32;
        let visibility = self
            .focus_mode()
            .and_then(|mode| mode.toolbar.as_ref());
        // Keep the compact dropdown mounted if the window grows while it is open.
        let compact = width < 500. || visibility.is_some_and(|state| state.menu_open);
        let target = px(if compact { 36. } else { 32. });
        let height = px(if compact { 52. } else { 46. });
        let mode_offset = point(px(0.), (FOCUS_BAR_INSET + height) * (1. - reveal));
        let id = if docs {
            "word-page-toolbar"
        } else {
            "page-toolbar"
        };
        let action = |pdf, word, symbol, tip, command| {
            button(if docs { word } else { pdf }, tip, command, cx)
                .tip(tip)
                .size(target)
                .child(icon(symbol, 16.))
        };

        let viewport = Bounds::new(Point::default(), size);
        let boundary = viewport.inset(px(8.));
        let anchor = self
            .focus_toolbar_position
            .unwrap_or(viewport.bottom_center() - point(px(0.), FOCUS_BAR_INSET));
        let slide = px(8.) * (1. - opacity * fullscreen_progress);
        let anchor = anchor + point(px(0.), slide);
        let resolved_anchor = Rc::new(Cell::new(anchor));
        let hit_bounds = visibility.map(|state| state.bounds.clone());
        let grip = row()
            .id("page-toolbar-grip")
            .debug_selector(|| "page-toolbar-grip".into())
            .size(px(28.))
            .flex_none()
            .justify_center()
            .rounded(::ui::surface::CONTROL)
            .hover(|s| s.bg(c.hover))
            .cursor(CursorStyle::OpenHand)
            .tooltip(|_, cx| ::ui::tooltip("Move page toolbar", cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let resolved_anchor = resolved_anchor.clone();
                    move |editor, event: &MouseDownEvent, window, _| {
                        editor.focus_toolbar_pickup = Some(event.position - resolved_anchor.get());
                        window.prevent_default();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| editor.focus_toolbar_pickup = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| editor.focus_toolbar_pickup = None),
            )
            .on_drag(FocusToolbarDrag::default(), {
                let editor = cx.weak_entity();
                move |drag, _, _, cx| {
                    let offset = editor
                        .update(cx, |editor, _| editor.focus_toolbar_pickup.take())
                        .ok()
                        .flatten();
                    drag.grab_offset.set(offset);
                    cx.new(|_| FocusToolbarDrag::default())
                }
            })
            .on_drag_move(cx.listener(
                move |editor, event: &DragMoveEvent<FocusToolbarDrag>, _, cx| {
                    let Some(offset) = event.drag(cx).grab_offset.get() else {
                        return;
                    };
                    editor.focus_toolbar_position =
                        Some(event.event.position - offset - mode_offset);
                    editor.reveal_focus_toolbar(cx);
                    cx.notify();
                },
            ))
            .child(icon("drag-handle", 16.));

        Positioner::corner(Anchor::BottomCenter, anchor)
            .boundary(boundary)
            .on_position(move |position| {
                let bounds_at_offset =
                    Bounds::new(position.bounds.origin + mode_offset, position.bounds.size);
                resolved_anchor.set(bounds_at_offset.bottom_center());
                if let Some(bounds) = &hit_bounds {
                    bounds.set(bounds_at_offset);
                }
            })
            .child(
                row()
                    .id(id)
                    .debug_selector(move || id.into())
                    .max_w(boundary.size.width)
                    .relative()
                    .top(mode_offset.y)
                    .opacity(reveal * opacity * (0.65 + 0.35 * fullscreen_progress))
                    .when_some(visibility, |s, state| {
                        s.track_focus(&state.controls)
                            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                            .on_hover(cx.listener(Self::hover_focus_toolbar))
                    })
                    .h(height)
                    .px(px(5.))
                    .gap(px(2.))
                    .text_color(c.fg)
                    .squircle_frame(px(11.), c.bg, c.line)
                    .shadow_sm()
                    .block_mouse_except_scroll()
                    .cursor(CursorStyle::Arrow)
                    .child(grip)
                    .when(!compact, |s| s.child(rule(c)))
                    .child(
                        action(
                            "prev",
                            "word-previous",
                            "chevron-left",
                            "Previous page",
                            Command::Next(-1),
                        )
                        .enabled(page > 0),
                    )
                    .child(field)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted)
                            .child(format!("/ {count}")),
                    )
                    .child(
                        action(
                            "next",
                            "word-next",
                            "chevron-right",
                            "Next page",
                            Command::Next(1),
                        )
                        .enabled(page + 1 < count),
                    )
                    .when(!compact, |s| {
                        s.child(rule(c)).child(action(
                            "out",
                            "word-out",
                            "minus",
                            "Zoom out",
                            Command::Zoom(1. / 1.2),
                        ))
                    })
                    .child(self.zoom_button(compact, target, cx))
                    .when(!compact, |s| {
                        s.child(action(
                            "in",
                            "word-in",
                            "plus",
                            "Zoom in",
                            Command::Zoom(1.2),
                        ))
                        .child(rule(c))
                    })
                    .when(width >= 400., |s| {
                        s.child(action(
                            "fit",
                            "word-fit",
                            "fit-page",
                            "Fit page  ⌘0",
                            Command::Fit,
                        ))
                    })
                    .child(self.exit_focus_button(target, compact, cx)),
            )
    }

    fn exit_focus_button(&self, target: Pixels, compact: bool, cx: &Context<Self>) -> ::ui::Button {
        let c = self.colors();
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
        })
    }
}
