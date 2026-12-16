use super::*;

const PAGE_GAP: Pixels = px(18.);

#[derive(Clone, Copy, PartialEq)]
struct StackKey {
    document: DocId,
    generation: u64,
    viewport: Size<Pixels>,
    zoom: Zoom,
    clearance: Pixels,
}

#[derive(Clone, Copy)]
struct Sheet {
    bounds: Bounds<Pixels>,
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
    jump: bool,
}

impl PageStack {
    pub(crate) fn jump(&mut self) {
        self.jump = true;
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
                bounds: Bounds::new(point(left, top), paper),
            });
            top += paper.height + PAGE_GAP;
        }
        self.height =
            (top - PAGE_GAP + PAGE_GUTTER.height + key.clearance).max(key.viewport.height);
        self.key = Some(key);
    }

    fn max_scroll(&self, viewport: Size<Pixels>) -> Pixels {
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
        let reading_line = top + PAGE_GUTTER.height;
        self.sheets
            .partition_point(|sheet| sheet.bounds.bottom() + PAGE_GAP / 2. < reading_line)
            .min(self.sheets.len().saturating_sub(1))
    }
}

impl Editor {
    pub(crate) fn continuous(&self) -> bool {
        self.active
            .and_then(|id| self.tabs.get(&id))
            .is_some_and(|view| view.continuous)
    }

    fn can_follow_scroll(&self, cx: &App) -> bool {
        self.gesture.is_none()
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
            self.reset_page_selection(page, cx);
            self.reveal_page(page);
        }
    }

    pub(super) fn update_page_stack(&mut self, viewport: Size<Pixels>, cx: &mut Context<Self>) {
        let Some(doc) = self.active.and_then(|id| self.session.get(id)) else {
            return;
        };
        let view = &self.tabs[&doc.id];
        let key = StackKey {
            document: doc.id,
            generation: doc.edit_generation(),
            viewport,
            zoom: view.zoom,
            clearance: self.page_toolbar_clearance(),
        };
        let page = view.page;
        let follow = self.can_follow_scroll(cx);
        let mut offset = self.canvas_scroll.offset();
        let stack = &mut self.page_stack;
        let reflow = stack.key != Some(key);
        if reflow {
            offset.y = -stack.reflow(key, doc, -offset.y);
        }
        let jump = std::mem::take(&mut stack.jump);
        if jump && let Some(sheet) = stack.sheets.get(page) {
            offset = point(px(0.), PAGE_GUTTER.height - sheet.bounds.top());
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
        self.canvas_scroll
            .set_offset(self.canvas_scroll.offset() + point(px(0.), delta));
        cx.notify();
        true
    }

    pub(super) fn continuous_paper(&self, viewport: Bounds<Pixels>, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let active = self.page();
        let stack = &self.page_stack;
        let stage = div().relative().flex_none().w(stack.width).h(stack.height);
        let stage = stage
            .children(stack.visible.clone().map(|n| {
                let sheet = stack.sheets[n];
                let paper = if n == active {
                    self.active_paper(n, viewport, cx)
                } else {
                    div()
                        .id(("reading-paper", n))
                        .size_full()
                        .bg(white())
                        .shadow_md()
                        .when_some(self.preview.image(n, true), |s, image| {
                            s.child(img(image).size_full())
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event, w, cx| {
                                if !this.can_follow_scroll(cx) {
                                    return;
                                }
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
            .when(!self.focus_mode, |s| {
                s.child(self.page_controls(viewport, cx))
            })
    }
}
