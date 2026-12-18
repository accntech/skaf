use super::*;
use gpui_base::{Easing, Spring, spring};

const PAGE_GAP: Pixels = px(18.);
const PAGE_SCROLL_DURATION: Duration = Duration::from_millis(240);
const READING_SCROLL: Spring = Spring::new(Duration::from_millis(155)).with_epsilon(0.15);
const THUMB_SCROLL: Spring = Spring::new(Duration::from_millis(185)).with_epsilon(0.25);

// Precise devices already supply momentum. Only ease discrete vertical steps.
fn smooth_wheel(delta: ScrollDelta, cx: &App) -> bool {
    matches!(delta, ScrollDelta::Lines(lines) if lines.x == 0.) && !cx.reduce_motion()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageList {
    Pages,
    Bookmarks,
    Grid,
}

impl PageList {
    fn viewport(self, editor: &Editor) -> (&'static str, &ScrollHandle) {
        match self {
            Self::Pages => ("thumbs", &editor.nav_scroll),
            Self::Bookmarks => ("outline", &editor.bookmark_scroll),
            Self::Grid => ("grid", &editor.grid_scroll),
        }
    }
}

struct ListWheel {
    list: PageList,
    offset: Pixels,
    target: Pixels,
}

enum PageJump {
    Instant,
    Animated {
        from: Point<Pixels>,
        started: Instant,
    },
}

#[derive(Clone, Copy, PartialEq)]
struct StackKey {
    document: DocId,
    generation: u64,
    viewport: Size<Pixels>,
    zoom: Zoom,
    focus: bool,
    clearance: Pixels,
}

#[derive(Clone, Copy)]
struct Sheet {
    bounds: Bounds<Pixels>,
    scroll_top: Pixels,
    scale: f32,
}

pub(super) struct StackedView {
    pub scale: f32,
    pub page: preview::PageView,
    pub neighbors: Vec<(usize, f32)>,
}

#[derive(Default)]
pub(crate) struct PageStack {
    key: Option<StackKey>,
    sheets: Vec<Sheet>,
    height: Pixels,
    width: Pixels,
    visible: Range<usize>,
    last_scroll: Pixels,
    scroll_target: Option<Pixels>,
    jump: Option<PageJump>,
    following_thumbnail: Option<Pixels>,
    list_wheel: Option<ListWheel>,
}

impl PageStack {
    pub(crate) fn jump(&mut self) {
        self.scroll_target = None;
        self.following_thumbnail = None;
        self.jump = Some(PageJump::Instant);
    }

    pub(crate) fn animating_jump(&self) -> bool {
        matches!(self.jump, Some(PageJump::Animated { .. }))
    }

    pub(crate) fn animate_jump(&mut self, from: Point<Pixels>, sidebar: Pixels, cx: &App) {
        self.scroll_target = None;
        self.following_thumbnail = Some(sidebar);
        self.last_scroll = -from.y;
        self.jump = Some(PageJump::Animated {
            from,
            started: cx.background_executor().now(),
        });
    }

    fn jump_offset(&mut self, page: usize, window: &Window, cx: &App) -> Option<Point<Pixels>> {
        let jump = self.jump.take()?;
        let top = self.sheets.get(page)?.scroll_top;
        let target = point(px(0.), -top.min(self.max_scroll(self.key?.viewport)));
        if let PageJump::Animated { from, started } = jump {
            let elapsed = cx
                .background_executor()
                .now()
                .saturating_duration_since(started);
            if !cx.reduce_motion() && elapsed < PAGE_SCROLL_DURATION && from != target {
                let t = Easing::EaseInOut
                    .sample(elapsed.as_secs_f32() / PAGE_SCROLL_DURATION.as_secs_f32());
                self.jump = Some(jump);
                window.request_animation_frame();
                return Some(from + (target - from) * t);
            }
        }
        Some(target)
    }

    fn layout(&mut self, key: StackKey, doc: &Document) {
        let gutter = page_gutter(key.viewport.width);
        let mut top = PAGE_GUTTER.height;
        self.sheets.clear();
        for page in &doc.info.pages {
            let scale = page_scale(
                key.zoom,
                key.viewport,
                key.clearance,
                [page.width, page.height],
            );
            let paper = size(px(page.width * scale), px(page.height * scale));
            let left = ((key.viewport.width - paper.width) / 2.).max(gutter);
            self.sheets.push(Sheet {
                scale,
                scroll_top: top - PAGE_GUTTER.height,
                bounds: Bounds::new(point(left, top), paper),
            });
            top += paper.height + PAGE_GAP;
        }
        self.height =
            (top - PAGE_GAP + PAGE_GUTTER.height + key.clearance).max(key.viewport.height);
        // Spread the last few focus-mode destinations over the remaining scroll
        // range so Previous moves even when several sheets fit at the bottom.
        let end = self.max_scroll(key.viewport);
        if key.focus
            && let Some(last) = self.sheets.last().map(|sheet| sheet.scroll_top)
            && last > end
        {
            let start = (end - key.viewport.height).max(px(0.));
            for sheet in self.sheets.iter_mut().rev() {
                if sheet.scroll_top <= start {
                    break;
                }
                let fraction = (sheet.scroll_top - start) / (last - start);
                sheet.scroll_top = start + (end - start) * fraction;
            }
        }
        self.key = Some(key);
    }

    pub(super) fn max_scroll(&self, viewport: Size<Pixels>) -> Pixels {
        (self.height - viewport.height).max(px(0.))
    }

    fn reflow(&mut self, key: StackKey, doc: &Document, top: Pixels) -> Pixels {
        let old_max = self.key.map_or(px(0.), |old| self.max_scroll(old.viewport));
        let at_bottom = old_max > px(0.) && top >= old_max - px(0.5);
        // Anchor to the paper at the top of the viewport. Clicking a lower sheet
        // can change the selected page without moving the viewport there.
        let anchor = (top > px(0.) && !at_bottom).then(|| {
            self.sheets
                .partition_point(|sheet| sheet.bounds.bottom() <= top)
        });
        let old_sheet = anchor.and_then(|page| self.sheets.get(page).copied());
        self.layout(key, doc);
        if at_bottom {
            return self.max_scroll(key.viewport);
        }
        if let Some((old, new)) = old_sheet.zip(anchor.and_then(|page| self.sheets.get(page))) {
            let within = top - old.bounds.top();
            // Keep the gap above a page in screen pixels and the point on paper in PDF units.
            return new.bounds.top()
                + within.min(px(0.))
                + within.max(px(0.)) * (new.scale / old.scale);
        }
        px(0.)
    }

    fn visible_range(&self, top: Pixels, height: Pixels) -> Range<usize> {
        let start = self
            .sheets
            .partition_point(|sheet| sheet.bounds.bottom() <= top);
        let end = self
            .sheets
            .partition_point(|sheet| sheet.bounds.top() < top + height);
        start..end.max(start)
    }

    fn current_page(&self, top: Pixels, viewport: Size<Pixels>) -> usize {
        if top <= px(0.) {
            return 0;
        }
        if top >= self.max_scroll(viewport) - px(0.5) {
            return self.sheets.len().saturating_sub(1);
        }
        // Use the same destinations for manual scrolling and page buttons.
        self.sheets
            .partition_point(|sheet| sheet.scroll_top < top + PAGE_GAP / 2.)
            .saturating_sub(1)
    }
}

impl Editor {
    pub(crate) fn continuous(&self) -> bool {
        if let Some(mode) = &self.focus_mode {
            return mode.continuous;
        }
        self.active
            .and_then(|id| self.tabs.get(&id))
            .is_some_and(|view| view.continuous)
    }

    fn can_follow_scroll(&self, cx: &App) -> bool {
        !self.studio.dragging()
            && self.gesture.is_none()
            && !self.markup.moving()
            && !self.component_dragging()
            && !self.content.is_editing()
            && !self.markup.draft_changed(cx)
            && self.inline_field.is_none()
            && self.comment.is_none()
    }

    fn activate_scrolled_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if page != self.page()
            && let Some(view) = self.active.and_then(|id| self.tabs.get_mut(&id))
        {
            view.page = page;
            self.record_reading_position(cx);
            self.reset_page_selection(page, cx);
            self.page_stack.following_thumbnail = Some(self.nav_scroll.offset().y);
        }
    }

    pub(crate) fn page_list(
        &self,
        list: PageList,
        content: Div,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (id, handle) = list.viewport(self);
        col()
            .id(id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(handle)
            // Handle discrete steps before they bubble to the native scroll container.
            .child(content.w_full().flex_none().on_scroll(cx.listener(
                move |this, event, w, cx| {
                    this.list_wheel(list, event, w, cx);
                },
            )))
    }

    fn list_wheel(
        &mut self,
        list: PageList,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height());
        if delta == Point::default() {
            return;
        }
        self.page_stack.following_thumbnail = None;
        let pending = self.page_stack.list_wheel.take();
        let (_, handle) = list.viewport(self);
        let limit = handle.max_offset().y;
        if smooth_wheel(event.delta, cx)
            && limit > px(0.)
            && !(list == PageList::Grid && cx.has_active_drag())
        {
            let offset = handle.offset().y;
            let base = pending
                .filter(|wheel| wheel.list == list && wheel.offset == offset)
                .map_or(offset, |wheel| wheel.target);
            self.page_stack.list_wheel = Some(ListWheel {
                list,
                offset,
                target: (base + delta.y).clamp(-limit, px(0.)),
            });
            cx.stop_propagation();
        }
        cx.notify();
    }

    pub(super) fn update_page_list_scroll(
        &mut self,
        sidebar_visible: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let list = if self.grid {
            PageList::Grid
        } else if self.bookmarks {
            PageList::Bookmarks
        } else {
            PageList::Pages
        };
        // Stop moving drop targets as soon as a drag starts.
        let visible = if self.grid {
            !cx.has_active_drag()
        } else {
            sidebar_visible
        };
        let following =
            self.page_stack.following_thumbnail.take() == Some(self.nav_scroll.offset().y);
        if following && list != PageList::Pages {
            self.reveal_page(self.page());
        }
        let pending = self.page_stack.list_wheel.take();
        let (id, handle) = list.viewport(self);
        let offset = handle.offset().y;
        // A changed offset means a scrollbar or direct gesture has taken over.
        let wheel = pending.filter(|wheel| visible && wheel.list == list && wheel.offset == offset);
        let (target, motion) = if following && list == PageList::Pages {
            (self.thumbnail_offset(self.page()), THUMB_SCROLL)
        } else if let Some(wheel) = wheel {
            (
                wheel.target.clamp(-handle.max_offset().y, px(0.)),
                READING_SCROLL,
            )
        } else {
            (offset, READING_SCROLL)
        };
        let y = spring(
            id,
            target,
            motion.with_travel(visible && target != offset),
            window,
            cx,
        );
        if y != offset {
            handle.set_offset(point(px(0.), y));
        }
        if y != target {
            if following && list == PageList::Pages {
                self.page_stack.following_thumbnail = Some(y);
            } else {
                self.page_stack.list_wheel = Some(ListWheel {
                    list,
                    offset: y,
                    target,
                });
            }
        }
    }

    pub(super) fn update_page_stack(
        &mut self,
        viewport: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.active.and_then(|id| self.session.get(id)) else {
            return;
        };
        let view = &self.tabs[&doc.id];
        let key = StackKey {
            document: doc.id,
            generation: doc.edit_generation(),
            viewport,
            zoom: view.zoom,
            focus: self.focus_mode.is_some(),
            clearance: self.page_toolbar_clearance(),
        };
        let page = view.page;
        let follow = self.can_follow_scroll(cx);
        let mut offset = self.canvas_scroll.offset();
        let stack = &mut self.page_stack;
        // Let the wheel, scrollbar or keyboard take over from an animated jump.
        let manual = -offset.y != stack.last_scroll;
        if stack.animating_jump() && manual {
            stack.jump = None;
        }
        let reflow = stack.key != Some(key);
        if reflow {
            offset.y = -stack.reflow(key, doc, -offset.y);
        }
        // Keep the selected thumbnail active even as other sheets pass through the viewport.
        let jump = stack.jump.is_some();
        offset = stack.jump_offset(page, window, cx).unwrap_or(offset);
        if manual || reflow || jump || !follow {
            stack.scroll_target = None;
        }
        // Keep the spring at the actual viewport position between keyboard or wheel steps.
        let target = stack.scroll_target.unwrap_or(offset.y);
        offset.y = spring(
            "reading-scroll",
            target,
            READING_SCROLL.with_travel(stack.scroll_target.is_some()),
            window,
            cx,
        );
        if offset.y == target {
            stack.scroll_target = None;
        }
        let top = (-offset.y).clamp(px(0.), stack.max_scroll(viewport));
        let current = if !jump && !reflow && top != stack.last_scroll && follow {
            stack.current_page(top, viewport)
        } else {
            page
        };
        if jump || reflow || follow {
            stack.last_scroll = top;
        }
        let overscan = viewport.height / 3.;
        stack.visible = stack.visible_range(top - overscan, viewport.height + overscan * 2.);
        let on_screen = stack.visible_range(top, viewport.height);
        let gutter = page_gutter(viewport.width);
        stack.width = stack.sheets[on_screen]
            .iter()
            .map(|sheet| sheet.bounds.right() + gutter)
            .fold(viewport.width, Pixels::max);
        offset.x = offset.x.clamp(viewport.width - stack.width, px(0.));
        offset.y = -top;
        self.canvas_scroll.set_offset(offset);
        self.activate_scrolled_page(current, cx);
    }

    pub(super) fn stacked_view(&self, page: usize, backing: f32) -> Option<StackedView> {
        let stack = &self.page_stack;
        let sheet = stack.sheets.get(page)?;
        let viewport = stack.key?.viewport;
        let view = preview::PageView::from_bounds(
            page,
            sheet.bounds,
            Bounds::new(-self.canvas_scroll.offset(), viewport),
            sheet.scale,
            backing,
        );
        let neighbors = stack
            .visible
            .clone()
            .filter(|n| *n != page)
            .map(|n| (n, stack.sheets[n].scale * backing))
            .collect();
        Some(StackedView {
            scale: sheet.scale,
            page: view,
            neighbors,
        })
    }

    pub(crate) fn scroll_reading_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.continuous() || self.grid {
            return false;
        }
        let viewport = self.canvas_scroll.bounds().size;
        let step = (viewport.height - self.page_toolbar_clearance() - px(32.)).max(px(32.));
        let delta = match key {
            "up" => px(40.),
            "down" => px(-40.),
            "pageup" => step,
            "pagedown" => -step,
            _ => return false,
        };
        self.scroll_reading_step(delta, cx);
        true
    }

    fn scroll_reading_step(&mut self, delta: Pixels, cx: &mut Context<Self>) {
        let offset = self.canvas_scroll.offset();
        self.page_stack.jump = None;
        if !cx.reduce_motion() && self.can_follow_scroll(cx) {
            // Repeated key and wheel steps add to the pending destination between frames.
            let base = self.page_stack.scroll_target.unwrap_or(offset.y);
            self.page_stack.scroll_target =
                Some((base + delta).clamp(-self.canvas_scroll.max_offset().y, px(0.)));
        } else {
            self.page_stack.scroll_target = None;
            self.canvas_scroll.set_offset(offset + point(px(0.), delta));
        }
        cx.notify();
    }

    fn reading_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(window.line_height());
        if delta == Point::default() {
            return;
        }
        if smooth_wheel(event.delta, cx) {
            self.scroll_reading_step(delta.y, cx);
            cx.stop_propagation();
        } else {
            self.page_stack.scroll_target = None;
            self.page_stack.jump = None;
        }
    }

    pub(super) fn continuous_paper(
        &self,
        viewport: Bounds<Pixels>,
        studio_strip: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let active = self.page();
        let stack = &self.page_stack;
        let stage = div().relative().flex_none().w(stack.width).h(stack.height);
        let stage = stage
            .on_scroll(cx.listener(Self::reading_scroll))
            .children(stack.visible.clone().map(|n| {
                let sheet = stack.sheets[n];
                let paper = if n == active {
                    self.active_paper(n, viewport, studio_strip, cx)
                } else {
                    div()
                        .id(("reading-paper", n))
                        .size_full()
                        .bg(white())
                        .shadow_md()
                        .when_some(self.preview.image(n, true), |s, image| {
                            s.child(img(image).size_full())
                        })
                        .children(self.studio_overlay(n, sheet.scale, false))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event, w, cx| {
                                if !this.can_follow_scroll(cx) {
                                    return;
                                }
                                this.page_stack.jump = None;
                                this.activate_scrolled_page(n, cx);
                                this.scale = sheet.scale;
                                let origin = this.canvas_scroll.bounds().origin
                                    + this.canvas_scroll.offset();
                                this.page_bounds.set(Bounds::new(
                                    origin + sheet.bounds.origin,
                                    sheet.bounds.size,
                                ));
                                this.mouse_down(event, w, cx);
                            }),
                        )
                };
                div()
                    .absolute()
                    .left(sheet.bounds.left())
                    .top(sheet.bounds.top())
                    .w(sheet.bounds.size.width)
                    .h(sheet.bounds.size.height)
                    .child(paper)
            }))
            .when_some(stack.sheets.get(active), |s, sheet| {
                s.children(self.comment_editor(viewport.size, stack.height, sheet.bounds, cx))
            });
        col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .bg(c.canvas)
            .child(self.scroll_viewport(cx).child(stage))
            .child(self.canvas_scrollbar(c))
            .when(self.focus_mode.is_none(), |s| {
                s.child(self.page_controls(viewport, 1., cx))
            })
    }
}
