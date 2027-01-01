use super::*;

impl PageStack {
    pub(crate) fn jump(&mut self) {
        self.thumbnail_scroll = ThumbnailScroll::Manual;
        self.motion = ReadingMotion::Jump(PageJump::Instant);
    }

    pub(crate) fn animating_jump(&self) -> bool {
        matches!(self.motion, ReadingMotion::Jump(PageJump::Animated { .. }))
    }

    pub(crate) fn animate_jump(&mut self, from: Point<Pixels>, sidebar: Pixels, cx: &App) {
        self.follow_thumbnail(sidebar);
        self.last_scroll = -from.y;
        self.motion = ReadingMotion::Jump(PageJump::animated(from, cx));
    }

    pub(super) fn follow_thumbnail(&mut self, expected: Pixels) {
        self.thumbnail_scroll = ThumbnailScroll::Following { expected };
    }

    pub(super) fn cancel_jump(&mut self) {
        if matches!(self.motion, ReadingMotion::Jump(_)) {
            self.motion = ReadingMotion::Manual;
        }
    }

    pub(super) fn key_step(
        &mut self,
        offset: Pixels,
        limit: Pixels,
        delta: Pixels,
        now: std::time::Instant,
    ) {
        let mut scroll = match std::mem::take(&mut self.motion) {
            ReadingMotion::Keyboard(scroll) => scroll,
            _ => ::ui::ScrollMotion::default(),
        };
        scroll.key_step(offset, limit, delta, now);
        if scroll.is_active() {
            self.motion = ReadingMotion::Keyboard(scroll);
        }
    }

    pub(super) fn jump_offset(
        &mut self,
        page: usize,
        window: &Window,
        cx: &App,
    ) -> Option<Point<Pixels>> {
        let ReadingMotion::Jump(jump) = &self.motion else {
            return None;
        };
        let target = self.sheets.get(page).zip(self.key).map(|(sheet, key)| {
            point(px(0.), -sheet.scroll_top.min(self.max_scroll(key.viewport)))
        });
        let offset = target.map(|target| jump.offset(target, window, cx));
        if offset == target {
            self.motion = ReadingMotion::Manual;
        }
        offset
    }

    fn layout(&mut self, key: StackKey, doc: &Document) {
        let gutter = page_gutter(key.viewport.width);
        let mut top = PAGE_GUTTER.height;
        self.sheets.clear();
        for page in &doc.info.pages {
            let scale = page_scale(key.zoom, key.viewport, [page.width, page.height]);
            let paper = size(px(page.width * scale), px(page.height * scale));
            let left = ((key.viewport.width - paper.width) / 2.).max(gutter);
            self.sheets.push(Sheet {
                scale,
                scroll_top: top - PAGE_GUTTER.height,
                bounds: Bounds::new(point(left, top), paper),
            });
            top += paper.height + PAGE_GAP;
        }
        self.height = (top - PAGE_GAP + PAGE_GUTTER.height).max(key.viewport.height);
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

    pub(in crate::canvas) fn max_scroll(&self, viewport: Size<Pixels>) -> Pixels {
        (self.height - viewport.height).max(px(0.))
    }

    pub(super) fn reflow(&mut self, key: StackKey, doc: &Document, top: Pixels) -> Pixels {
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

    pub(super) fn visible_range(&self, top: Pixels, height: Pixels) -> Range<usize> {
        let start = self
            .sheets
            .partition_point(|sheet| sheet.bounds.bottom() <= top);
        let end = self
            .sheets
            .partition_point(|sheet| sheet.bounds.top() < top + height);
        start..end.max(start)
    }

    pub(super) fn current_page(&self, top: Pixels, viewport: Size<Pixels>) -> usize {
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
