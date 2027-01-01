use super::*;
use skaf_docs::{
    can_position_equation, equation_end, layout::DocLayout, movable_equation, selected_equation,
};

const MOVE_THRESHOLD: f64 = 4.;

pub(in crate::word) struct EquationDrag {
    source: Pos,
    revision: u64,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    phase: DragPhase,
    grab: Option<Point<Pixels>>,
    last_scroll: Instant,
    turn: Option<(usize, Instant)>,
}

enum DragPhase {
    Pressed,
    Moving { destination: Option<DropTarget> },
}

enum DropTarget {
    Text(Pos, Caret),
    Page(Caret),
}

impl EquationDrag {
    fn moved(&self) -> bool {
        matches!(self.phase, DragPhase::Moving { .. })
    }

    fn preview_destination(&self) -> Option<&DropTarget> {
        match &self.phase {
            DragPhase::Pressed => None,
            DragPhase::Moving { destination } => destination.as_ref(),
        }
    }

    pub(in crate::word) fn cursor(&self) -> CursorStyle {
        if matches!(self.phase, DragPhase::Moving { destination: None }) {
            CursorStyle::OperationNotAllowed
        } else {
            CursorStyle::ClosedHand
        }
    }

    fn destination(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        point: Point<Pixels>,
    ) -> Option<DropTarget> {
        if (!self.moved() && (point - self.start).magnitude() < MOVE_THRESHOLD)
            || self.revision != tab.session.rev()
            || tab.session.sel.ordered() != (self.source.clone(), equation_end(&self.source))
            || !tab.viewport.scroll.bounds().contains(&point)
        {
            return None;
        }
        let stack_point =
            point - tab.viewport.scroll.bounds().origin - tab.viewport.scroll.offset();
        let page = tab
            .viewport
            .stack
            .visible()
            .find(|&page| tab.viewport.stack.sheet(page).contains(&stack_point))?;
        let local =
            (stack_point - tab.viewport.stack.sheet(page).origin) / tab.viewport.stack.scale;
        let (x, y) = (local.x.into(), local.y.into());
        let sheet = layout.pages.get(page)?;
        if notes::story_at(&tab.session.doc, sheet, x, y)
            .is_some_and(|story| story != self.source.story)
        {
            return None;
        }
        let end = equation_end(&self.source);
        let hit = layout.hit(page, x, y, self.source.story);
        if let Some(grab) = self.grab
            && let Some(eq) = layout.equation_box(&self.source, page)
        {
            // A nearest-caret hit can be a whole page away. Snap only when
            // the pointer is actually over another text insertion point.
            if let Some(target) = &hit
                && *target != self.source
                && *target != end
                && let Some(caret) = layout.caret_on(target, page)
                && caret.page == page
                && (caret.x - x).abs() * tab.viewport.stack.scale <= 7.
                && (caret.top..=caret.top + caret.height).contains(&y)
                && tab
                    .session
                    .doc
                    .para_at(target)
                    .is_some_and(|para| !para.text.is_empty() && para.props.frame.is_none())
            {
                return Some(DropTarget::Text(target.clone(), caret));
            }
            let width = eq.math.width;
            let height = eq.bottom - eq.top;
            return Some(DropTarget::Page(Caret::within(
                page,
                skaf_docs::doc::geom::Rect::new(
                    (x - f32::from(grab.x)).clamp(0., (sheet.w - width).max(0.)),
                    (y - f32::from(grab.y)).clamp(0., (sheet.h - height).max(0.)),
                    width,
                    height,
                ),
            )));
        }
        let mut target = hit?;
        if target == self.source || target == end {
            // The nearest line by x and y can still be a centered equation when
            // the pointer is already above or below it, far from left-aligned text.
            let equation = layout.equation_box(&self.source, page)?;
            let direction = if y < equation.top {
                -1
            } else if y > equation.bottom {
                1
            } else {
                return None;
            };
            if equation.page != page {
                return None;
            }
            target = layout.line_toward(&self.source, page, x, y, direction)?;
        }
        if target == self.source || target == end {
            return None;
        }
        let caret = layout.caret_on(&target, page)?;
        Some(DropTarget::Text(target, caret))
    }
}

impl WordTab {
    pub(in crate::word) fn scroll_equation_drag(
        &mut self,
        layout: &DocLayout,
        w: &Window,
        cx: &App,
    ) {
        let Some(drag) = self
            .drags
            .equation_drag
            .as_mut()
            .filter(|drag| drag.moved())
        else {
            return;
        };
        let now = cx.background_executor().now();
        let elapsed = now
            .saturating_duration_since(drag.last_scroll)
            .as_secs_f32()
            .min(0.05);
        drag.last_scroll = now;
        let bounds = self.viewport.scroll.bounds();
        let edge = px(40.);
        let speed = if bounds.contains(&drag.pointer) {
            let y = drag.pointer.y;
            (bounds.top() + edge - y).max(px(0.)) - (y + edge - bounds.bottom()).max(px(0.))
        } else {
            px(0.)
        };
        if speed == px(0.) {
            drag.turn = None;
            return;
        }
        let offset = self.viewport.scroll.offset();
        let min = (bounds.size.height - self.viewport.stack.size.height).min(px(0.));
        let down = speed < px(0.);
        if (down && offset.y > min) || (!down && offset.y < px(0.)) {
            drag.turn = None;
            let next = (offset.y + speed * (24. * elapsed)).clamp(min, px(0.));
            self.viewport.scroll.set_offset(point(offset.x, next));
            w.request_animation_frame();
        } else if !self.viewport.view.continuous
            && let Some(page) =
                self.viewport
                    .view
                    .page
                    .checked_add_signed(if down { 1 } else { -1 })
            && let Some(sheet) = layout.pages.get(page)
        {
            // In single-page view pause at the edge before turning a sheet.
            if !matches!(drag.turn, Some((target, _)) if target == page) {
                drag.turn = Some((page, now));
            }
            if let Some((_, since)) = drag.turn
                && now.saturating_duration_since(since) >= Duration::from_millis(500)
            {
                drag.turn = None;
                self.viewport.view.page = page;
                self.viewport.reveal = Some(stack::Reveal::Zoom {
                    page,
                    viewport_point: point(offset.x, px(0.)),
                    page_point: point(px(0.), if down { px(0.) } else { px(sheet.h) }),
                });
            }
            w.request_animation_frame();
        }
    }

    pub(in crate::word) fn refresh_equation_drag(&mut self, layout: &DocLayout) {
        if let Some(mut drag) = self.drags.equation_drag.take() {
            if drag.moved() {
                drag.phase = DragPhase::Moving {
                    destination: drag.destination(self, layout, drag.pointer),
                };
            }
            self.drags.equation_drag = Some(drag);
        }
    }

    pub(in crate::word) fn equation_grip<Editor: crate::Host>(
        &self,
        page: usize,
        layout: &DocLayout,
        preview: Option<&EquationPreview>,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        let scale = self.viewport.stack.scale;
        let paper = Colors::new(false);
        let accent = FileFormat::Docs.color(paper);
        if let Some(DropTarget::Text(_, caret)) = self
            .drags
            .equation_drag
            .as_ref()
            .and_then(EquationDrag::preview_destination)
            && caret.page == page
        {
            overlays.push(
                div()
                    .absolute()
                    .debug_selector(|| "word-equation-drop-caret".into())
                    .left(px(caret.x * scale))
                    .top(px(caret.top * scale))
                    .w(px((caret.width * scale).max(2.5)))
                    .h(px((caret.height * scale).max(2.5)))
                    .bg(accent)
                    .into_any_element(),
            );
        }
        if let Some(drag) = self
            .drags
            .equation_drag
            .as_ref()
            .filter(|drag| drag.moved())
        {
            let sheet = self.viewport.stack.sheet(page);
            let pointer =
                drag.pointer - self.viewport.scroll.bounds().origin - self.viewport.scroll.offset();
            if sheet.contains(&pointer)
                && let Some(InlineObject::Equation { math, .. }) =
                    movable_equation(&self.session.doc, &drag.source)
            {
                let local = pointer - sheet.origin;
                let preview = div()
                    .absolute()
                    .debug_selector(|| "word-equation-drag-preview".into());
                // Reuse the page raster for a full-size preview of the actual
                // formula, including imported math that has no linear equivalent.
                let preview = if let Some(DropTarget::Page(frame)) = drag.preview_destination()
                    && let Some(eq) = layout.equation_box(&drag.source, page)
                    && let Some(image) = self.rasters.image(eq.page)
                {
                    let source = &layout.pages[eq.page];
                    preview
                        .left(px(frame.x * scale - 1.))
                        .top(px(frame.top * scale - 1.))
                        .w(px(frame.width * scale + 2.))
                        .h(px(frame.height * scale + 2.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(accent)
                        .child(
                            img(image.clone())
                                .absolute()
                                .left(px(-eq.x * scale))
                                .top(px(-eq.top * scale))
                                .w(px(source.w * scale))
                                .h(px(source.h * scale)),
                        )
                } else {
                    let origin = match drag.preview_destination() {
                        Some(DropTarget::Page(frame)) => {
                            point(px(frame.x * scale), px(frame.top * scale))
                        }
                        _ => local + point(px(10.), px(10.)),
                    };
                    preview
                        .left(origin.x)
                        .top(origin.y)
                        .px(px(6.))
                        .py(px(3.))
                        .squircle_frame(
                            px(4.),
                            paper.bg,
                            if drag.preview_destination().is_some() {
                                accent
                            } else {
                                paper.line
                            },
                        )
                        .text_color(paper.fg)
                        .child(
                            math_row(&math.nodes, paper, 0)
                                .font_family("Times New Roman")
                                .text_size(px(12.)),
                        )
                };
                overlays.push(preview.into_any_element());
            }
            return overlays;
        }

        let (source, frame, selected) = if let Some(preview) = preview {
            let Some(source) = self.equation.draft().and_then(|draft| draft.target.clone()) else {
                return overlays;
            };
            (source, preview.caret(), false)
        } else {
            let Some((source, _)) = selected_equation(&self.session) else {
                return overlays;
            };
            let Some(eq) = layout.equation_box(&source, self.session.page_hint) else {
                return overlays;
            };
            (
                source,
                Caret::within(
                    eq.page,
                    skaf_docs::doc::geom::Rect::new(
                        eq.x,
                        eq.base - eq.math.ascent,
                        eq.math.width,
                        eq.math.ascent + eq.math.descent,
                    ),
                ),
                true,
            )
        };
        if frame.page != page || self.storage.read_only() {
            return overlays;
        }
        if movable_equation(&self.session.doc, &source).is_none() {
            return overlays;
        }

        let hit_size = px(20.);
        let gap = px(4.);
        let x = px(frame.x * scale);
        let sheet = self.viewport.stack.sheet(page).size;
        let on_left = x >= hit_size + gap;
        let left = if on_left {
            x - hit_size - gap
        } else {
            px((frame.x + frame.width) * scale) + gap
        };
        let top = px((frame.top + frame.height / 2.) * scale) - hit_size / 2.;
        let id = ("word-equation-grip", page);
        let focus = ::ui::surface::focus_handle(id.into(), w, cx).tab_stop(true);
        let clicked = source.clone();
        overlays.push(
            div()
                .id(id)
                .debug_selector(|| "word-equation-grip".into())
                .role(Role::Button)
                .aria_label("Select or move equation")
                .track_focus(&focus)
                .absolute()
                .left(left.clamp(px(0.), (sheet.width - hit_size).max(px(0.))))
                .top(top.clamp(px(0.), (sheet.height - hit_size).max(px(0.))))
                .size(hit_size)
                .flex()
                .items_center()
                .when_else(on_left, |s| s.justify_end(), |s| s.justify_start())
                .rounded(px(4.))
                .border_1()
                .border_color(transparent_black())
                .text_color(accent)
                .cursor(CursorStyle::OpenHand)
                .focus_visible(move |s| s.border_color(accent))
                .tooltip(|_, cx| {
                    ::ui::tooltip("Drag to move the equation or drop it into text", cx)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                        if !event.modifiers.modified() {
                            editor.select_equation_object(
                                &clicked,
                                page,
                                Some(event.position),
                                w,
                                cx,
                            );
                        }
                    }),
                )
                .on_click(cx.listener(move |editor, event: &ClickEvent, w, cx| {
                    if matches!(event, ClickEvent::Keyboard(_)) {
                        editor.select_equation_object(&source, page, None, w, cx);
                    }
                }))
                .child(
                    div()
                        .debug_selector(|| "word-equation-grip-icon".into())
                        .size(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(::ui::move_handle(selected)),
                )
                .into_any_element(),
        );
        overlays
    }
}

trait WordEquationGripExt: crate::Host {
    fn select_equation_object(
        &mut self,
        source: &Pos,
        page: usize,
        start: Option<Point<Pixels>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_word_equation(w, cx) {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        if movable_equation(&tab.session.doc, source).is_none() {
            return;
        }
        tab.session.math = None;
        tab.session.member = None;
        tab.session.clear_column_block();
        tab.session.also_selected.clear();
        tab.session
            .set_selection(Selection::new(source.clone(), equation_end(source)));
        tab.session.close_typing();
        tab.session.page_hint = page;
        tab.viewport.view.page = page;
        tab.drags.equation_drag = start.map(|start| {
            // Retain the grab offset in document points, independent of the
            // source sheet's position, scroll offset and zoom at drop time.
            let grab = if can_position_equation(&tab.session, source) {
                tab.session.layout().equation_box(source, page).map(|eq| {
                    let local =
                        (start - tab.bounds.get().origin - tab.viewport.stack.sheet(page).origin)
                            / tab.viewport.stack.scale;
                    local - point(px(eq.x), px(eq.top))
                })
            } else {
                None
            };
            EquationDrag {
                source: source.clone(),
                revision: tab.session.rev(),
                start,
                pointer: start,
                phase: DragPhase::Pressed,
                grab,
                last_scroll: cx.background_executor().now(),
                turn: None,
            }
        });
        w.focus(self.focus(), cx);
        w.notify_text_selection_changed(self.focus());
        cx.notify();
    }

    fn finish_equation_drag(
        &mut self,
        event: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        let Some(drag) = tab.drags.equation_drag.take() else {
            return;
        };
        cx.notify();
        cx.stop_propagation();
        let layout = tab.session.layout();
        let Some(destination) = drag.destination(tab, &layout, event.position) else {
            return;
        };
        let (page, params) = match destination {
            DropTarget::Text(target, caret) => (caret.page, json!({ "to": target })),
            DropTarget::Page(frame) => (
                frame.page,
                json!({ "page": frame.page, "position": [frame.x, frame.top] }),
            ),
        };
        tab.session.page_hint = page;
        self.run_word("equation.moveObject", params, w, cx);
    }
}
impl<T: crate::Host> WordEquationGripExt for T {}

pub(in crate::word) fn track<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::finish_equation_drag))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::finish_equation_drag))
        .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
            let Some(tab) = editor.word_mut() else { return };
            let Some(mut drag) = tab.drags.equation_drag.take() else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                drag.pointer = event.position;
                if !drag.moved() && (event.position - drag.start).magnitude() >= MOVE_THRESHOLD {
                    drag.phase = DragPhase::Moving { destination: None };
                }
                tab.drags.equation_drag = Some(drag);
                cx.stop_propagation();
            }
            cx.notify();
        }))
}
