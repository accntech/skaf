#[cfg(test)]
use super::EMBED_COPIED;
use super::items::{Item, Page, UNDERLINE_DROP};
use super::{
    AreaFlow, Block, Border, Common, Ctx, Cursor, FlowMark, Font, FragmentContent, Frame, FrameBorder, Layouter, MAX_DRAW_CHARS, MAX_ITEMS,
    MAX_MEASURES, MAX_PAGES, PAGE_COUNT_MARK, PageRole, Para, Rc, Rect, SomIndices, Views, XfaError, data_path, text,
};

/// What a break `target` names: an `#id`, or a name or a SOM path whose last segment is one.
#[derive(Clone, Copy)]
pub(super) struct TargetKeys<'a> {
    raw: &'a str,
    leaf: &'a str,
    /// The last part is an `#id` (`#PA1`, `pageSet.#PA1`): only an `id` matches. In
    /// `#pageSet.Page3[0]` the `#` starts a SOM path and the last part is a name.
    by_id: bool,
}

impl<'a> TargetKeys<'a> {
    pub(super) fn of(target: &'a str) -> Option<Self> {
        let trimmed = target.trim();
        let leaf = trimmed.rsplit_once('.').map_or(trimmed, |(_, last)| last).trim();
        let by_id = leaf.starts_with('#');
        let name = leaf.split_once('[').map_or(leaf, |(name, _)| name).trim_end().trim_start_matches('#');
        if name.is_empty() { None } else { Some(Self { raw: trimmed.trim_start_matches('#'), leaf: name, by_id }) }
    }

    /// Whether an object with this `name` and `id` is the one named. A plain name also matches
    /// an `id`, as a name-only lookup would miss an object that has only an id.
    pub(super) fn names(&self, name: Option<&str>, id: Option<&str>) -> bool {
        [self.leaf, self.raw].iter().any(|k| id == Some(k) || (!self.by_id && name == Some(k)))
    }
}

/// Where a break moves the flow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Dest {
    /// The next content area, or a new page after the last.
    Next,
    /// A new page, of the page area untargeted pages use.
    Page,
    /// A new page of page area `0`.
    PageOf(usize),
    /// Content area `1` of page area `0`: later on this page when it is one, else a new page.
    Content(usize, usize),
}

impl Layouter<'_> {
    pub(super) fn warn_once(&mut self, msg: impl Into<String>) {
        if self.warnings.len() >= 100 {
            return;
        }
        let m = msg.into();
        if self.warned.insert(m.clone()) {
            self.warnings.push(m);
        }
    }

    /// Say once when `c`'s `relevant` names a view other than print, which is drawn as if it
    /// didn't: for drawn objects, flowed subforms and table rows alike.
    pub(super) fn warn_other_views(&mut self, c: &Common) {
        if let Some(other) = &c.relevant_other {
            self.warn_once(format!("the form limits some objects to views other than print (relevant \"{other}\"); they are drawn as if it didn't"));
        }
    }

    fn page_no(&self) -> usize {
        self.pages.len()
    }

    /// The text an embedded field `id` shows, at most `max` bytes of a field value (the page
    /// number and count are a few bytes; the text layout cuts them): its first instance's.
    pub(super) fn embed(&self, id: &str, max: usize) -> String {
        self.embed_in(id, max, "")
    }

    /// [`Self::embed`] in text laid out at `scope` (the SOM of what holds it): a field in a
    /// repeating subform shows the value of the instance the text is in, the one whose data path
    /// takes the instance numbers `scope` gives the same names.
    pub(super) fn embed_in(&self, id: &str, max: usize, scope: &str) -> String {
        let v = if let Some((_, role)) = self.tpl.page_roles.iter().find(|(key, _)| key == id) {
            match role {
                PageRole::Number => self.page_no().to_string(),
                PageRole::Count => PAGE_COUNT_MARK.into(),
            }
        } else if let Some(source) = self.values.get(id) {
            let path = super::common::instance_path(&source.path, &data_path(self.tpl, scope));
            if path == source.path {
                text::prefix(&source.value, max).to_owned()
            } else {
                let mut shown = source.shown(super::common::data_value(self.data, &path));
                shown.truncate(shown.floor_char_boundary(max));
                shown
            }
        } else {
            String::new()
        };
        #[cfg(test)]
        EMBED_COPIED.with(|c| c.set(c.get().saturating_add(v.len() as u64)));
        v
    }

    /// `TooLarge` once the measurement budget is spent (sizes measured after that are guesses).
    fn work_limit(count: usize, max: usize, reason: &str) -> Result<(), XfaError> {
        if count > max { Err(XfaError::TooLarge(reason.into())) } else { Ok(()) }
    }

    pub(super) fn check_measures(&self) -> Result<(), XfaError> {
        Self::work_limit(self.measures.get(), MAX_MEASURES, "the form is nested too deeply to lay out")
    }

    /// `TooLarge` once the draw phase has laid out far more text than a real form does.
    pub(super) fn check_drawn_chars(&self) -> Result<(), XfaError> {
        Self::work_limit(self.drawn_chars.get(), MAX_DRAW_CHARS, "the form draws far more text than the reader lays out")
    }

    /// Put `item` on the last page, shown where what it is inside is shown ([`Self::views`]): a
    /// field's widget carries that itself, anything else drawn only on screen or only in print
    /// goes in an [`Item::Only`], and what shows nowhere isn't put at all.
    pub(super) fn push(&mut self, item: Item) -> Result<(), XfaError> {
        self.check_measures()?;
        self.items = self.items.saturating_add(1);
        if self.items > MAX_ITEMS {
            return Err(XfaError::TooLarge("the form has too many objects to lay out".into()));
        }
        let Some(page) = self.pages.last_mut() else { return Ok(()) };
        if let Item::Widget(mut field) = item {
            field.views = self.views;
            page.items.push(Item::Widget(field));
        } else if self.views == Views::ALL {
            page.items.push(item);
        } else if self.views.any() {
            page.items.push(Item::Only { views: self.views, item: Box::new(item) });
        }
        Ok(())
    }

    pub(super) fn push_block(&mut self, b: Block) -> Result<(), XfaError> {
        for span in b.spans {
            let ink = &span.face;
            if ink.underline {
                let baseline = span.baseline + ink.size * UNDERLINE_DROP;
                let start = (span.x, baseline);
                let end = (start.0 + ink.width(&span.text), baseline);
                self.push(Item::Line { from: start, to: end, width: (ink.size * 0.06).max(0.3), color: ink.color, dashed: false })?;
            }
            if span.text.chars().any(|ch| !ch.is_whitespace()) {
                self.push(Item::Text(span))?;
            }
        }
        Ok(())
    }

    // ───────────────────────────────────────────────────────────────────────── pages

    /// Find the `pageArea` index matching a `target` attribute (by `name` or `#id`, or the final
    /// SOM segment), preferring an area whose `occur_max` is not yet exhausted.
    pub(super) fn find_page_area(&self, target: &str) -> Option<usize> {
        let keys = TargetKeys::of(target)?;
        self.areas
            .iter()
            .enumerate()
            .find_map(|(id, area)| (keys.names(area.name.as_deref(), area.id.as_deref()) && self.area_left(id)).then_some(id))
    }

    /// Whether page area `idx` may start another page (its `occur max` is not used up).
    pub(super) fn area_left(&self, idx: usize) -> bool {
        let Some(area) = self.areas.get(idx) else { return false };
        match area.occur_max {
            None => true,
            Some(limit) => matches!(self.uses.get(idx),Some(&used) if used<limit),
        }
    }

    /// Remember an explicit break target for later untargeted pages. A later explicit break
    /// replaces it. An `overflow` target may hide it while that subform is open; it returns
    /// afterwards unless a later explicit break replaced the overflow.
    pub(super) fn select_break_area(&mut self, idx: usize) {
        self.page_preference.select_break(idx);
    }

    pub(super) fn new_page(&mut self) -> Result<(), XfaError> {
        let area = self
            .page_preference
            .area()
            .into_iter()
            .chain(0..self.areas.len())
            .find(|&id| self.area_left(id))
            .unwrap_or_else(|| self.areas.len().saturating_sub(1));
        self.new_page_of(area)
    }

    /// Replace the current page when nothing from the flow has been placed on it yet and a
    /// subform's `breakBefore` targets a different `pageArea` `idx`, entering its content area
    /// `content` before the open subforms take their top margins there.
    pub(super) fn switch_empty_page(&mut self, idx: usize, content: usize) -> Result<(), XfaError> {
        if let Some(use_count) = self.cur.as_ref().and_then(|c| self.uses.get_mut(c.area)) {
            *use_count = use_count.saturating_sub(1);
        }
        self.items = self.items.saturating_sub(self.pages.pop().map_or(0, |old| old.items.len()));
        self.fields = self.page_fields;
        for name in self.page_taken.drain(..) {
            self.taken.remove(&name);
        }
        self.page_names.drain().for_each(|(name, count)| match count {
            Some(count) => {
                self.names.insert(name, count);
            }
            None => {
                self.names.remove(&name);
            }
        });
        self.new_page_of(idx)?;
        if content != 0 {
            self.enter_content(content);
        }
        self.reopen_frames(0., false);
        Ok(())
    }

    /// Once the body has been laid out, give every page area that has been used fewer times than
    /// its `occur min` the pages it still needs, in template order, after the body's pages.
    pub(super) fn satisfy_page_area_minimums(&mut self) -> Result<(), XfaError> {
        let areas = self.areas;
        for (idx, area) in areas.iter().enumerate() {
            while self.uses.get(idx).is_some_and(|u| *u < area.occur_min) {
                self.new_page_of(idx)?;
            }
        }
        Ok(())
    }

    /// Start a page from page area `idx`.
    fn new_page_of(&mut self, idx: usize) -> Result<(), XfaError> {
        if self.pages.len() >= MAX_PAGES {
            return Err(XfaError::TooLarge(format!("the form lays out to more than {MAX_PAGES} pages")));
        }
        let master = self.areas.get(idx).ok_or_else(|| XfaError::Malformed("the template has no page area".into()))?;
        let before = self.cursor().0;
        let bounds = Rect::new(0., 0., master.width, master.height);
        let region = master.content.first().copied().unwrap_or(bounds);
        let ordinal = self.uses[idx];
        self.uses[idx] += 1;
        self.pages.push(Page { area: master.name.clone(), width: bounds.w, height: bounds.h, items: Vec::new() });
        self.cur = Some(Cursor { area: idx, content: 0, rect: region, y: region.y, flow: AreaFlow::Empty });
        self.refresh_frame_widths(before);
        self.page_fields = self.fields;
        self.page_names.clear();
        self.page_taken.clear();
        if master.items.is_empty() {
            return Ok(());
        }
        let ctx = Ctx {
            font: Font::default(),
            para: Para::default(),
            som: master.name.as_deref().map(|name| format!("{name}[{ordinal}]")).unwrap_or_default(),
        };
        let copy = self
            .overrides
            .filter(|changes| {
                if ctx.som.is_empty() {
                    return false;
                }
                let prefix = format!("{}.", ctx.som);
                [&changes.access, &changes.presence]
                    .into_iter()
                    .any(|map| map.range(prefix.clone()..).next().is_some_and(|(key, _)| key.starts_with(&prefix)))
            })
            .map(|changes| {
                let mut objects = master.items.clone();
                crate::script::apply_overrides_to(&mut objects, &ctx.som, changes, 1);
                let objects = Rc::new(objects);
                self.master_copies.push(Rc::clone(&objects));
                objects
            });
        let nodes = copy.as_deref().unwrap_or(&master.items);
        let siblings = SomIndices::of(nodes);
        let saved = std::mem::replace(&mut self.views, Views::ALL);
        let result = nodes.iter().enumerate().try_for_each(|(at, node)| self.draw_positioned_child(node, bounds, &ctx, 1, siblings.at(at)));
        self.views = saved;
        result
    }

    /// Move to the next content area, or the next page.
    pub(super) fn next_area(&mut self) -> Result<(), XfaError> {
        if let Some(c) = &self.cur
            && let Some(i) = c.content.checked_add(1)
            && self.enter_content(i)
        {
            Ok(())
        } else {
            self.new_page()
        }
    }

    /// Move to content area `i` of the current page, from its top; `false` when the page has no
    /// such area.
    pub(super) fn enter_content(&mut self, i: usize) -> bool {
        let Some(cursor) = self.cur.as_mut() else { return false };
        let Some(&rect) = self.areas[cursor.area].content.get(i) else { return false };
        let prior = std::mem::replace(&mut cursor.rect, rect);
        cursor.content = i;
        cursor.y = rect.y;
        cursor.flow = AreaFlow::Empty;
        self.refresh_frame_widths(prior);
        true
    }

    /// Refresh outer frames before their children, preserving each parent's available width
    /// and margins. A fixed-width frame keeps its position. Raw area moves (a split block) keep
    /// their existing lost-border bookkeeping.
    fn refresh_frame_widths(&mut self, old_area: Rect) {
        let (rect, _, _) = self.cursor();
        if rect != old_area {
            self.frames.iter_mut().fold((rect.x, rect.w), |available, frame| {
                frame.fit_width(available);
                frame.inner_width()
            });
        }
    }

    /// The current content area, how far down it the flow is, and whether anything has been
    /// placed in it; before the first page, an empty letter-size page from its top.
    pub(super) fn cursor(&self) -> (Rect, f64, bool) {
        match &self.cur {
            Some(c) => (c.rect, c.y, c.occupied()),
            None => (Rect::new(0.0, 0.0, 612.0, 792.0), 0.0, false),
        }
    }

    /// Where the flow is now ([`FlowMark`]); `None` before the first page.
    pub(super) fn flow_mark(&self) -> Option<FlowMark> {
        self.cur.as_ref().map(|c| FlowMark { page: self.page_no(), items: self.item_count(), content: c.content, area: c.area, y: c.y })
    }

    /// Whether the flow is still in the content area `m` was taken in.
    pub(super) fn on_area(&self, m: &FlowMark) -> bool {
        self.pages.len() == m.page && self.cur.as_ref().is_some_and(|c| c.area == m.area && c.content == m.content)
    }

    /// Whether page `page` (an index) got anything from item `at` on.
    fn has_items_from(&self, page: usize, at: usize) -> bool {
        self.pages.get(page).is_some_and(|p| p.items.len() > at)
    }

    /// Break the flowed subforms being laid out ([`Self::frames`]) across content areas, as
    /// another viewer breaks such a section on a synthetic form: each one's part here ends after
    /// its content and its bottom margin (the innermost first, each inside the next), the flow
    /// moves to the next content area, and each starts a new part there after its top margin
    /// (the outermost first). The top margins take only what the `need` points of what comes next
    /// leave of the new area: a child that fits a fresh area but not after the margins would
    /// otherwise run past its bottom, out of its border. `to_page` moves to a new page instead (a
    /// child's own page break), which breaks the subforms around it the same way.
    pub(super) fn break_frames(&mut self, need: f64, to_page: bool) -> Result<(), XfaError> {
        self.break_frames_to(need, to_page, None)
    }

    pub(super) fn break_frames_to(&mut self, need: f64, to_page: bool, target_area: Option<usize>) -> Result<(), XfaError> {
        let dest = match target_area {
            Some(idx) => Dest::PageOf(idx),
            None if to_page => Dest::Page,
            None => Dest::Next,
        };
        self.break_frames_into(need, dest)
    }

    /// [`Self::break_frames`] to `dest`.
    pub(super) fn break_frames_into(&mut self, need: f64, dest: Dest) -> Result<(), XfaError> {
        let (area, mut y, _) = self.cursor();
        let page = self.pages.len().saturating_sub(1);
        for i in (0..self.frames.len()).rev() {
            let frame = &self.frames[i];
            let same = self.on_area(&frame.part);
            let has_items = frame.holds_split_field() || self.has_items_from(page, frame.part.items);
            let frame = &mut self.frames[i];
            y = (y + frame.margin.bottom).min(area.bottom());
            if !same {
                frame.omit_border();
            }
            let height = y - frame.part.y;
            if same && has_items && height >= 0.01 {
                frame.parts.push((page, frame.part.items, Rect::new(frame.x, frame.part.y, frame.w, height)));
            }
        }
        self.move_to(dest)?;
        self.reopen_frames(need, true);
        Ok(())
    }

    fn reopen_frames(&mut self, needed: f64, clear: bool) {
        let (area, y, _) = self.cursor();
        let mut remaining = (area.bottom() - y - needed).max(0.);
        for i in 0..self.frames.len() {
            let Some(mark) = self.flow_mark() else { break };
            let frame = &mut self.frames[i];
            frame.part = mark;
            if clear {
                frame.content = FragmentContent::ItemsOnly;
            }
            let top = frame.margin.top.max(0.).min(remaining);
            remaining -= top;
            self.advance(top);
        }
    }

    /// Move the flow to `dest`, leaving frames as they are.
    pub(super) fn move_to(&mut self, dest: Dest) -> Result<(), XfaError> {
        let (page, slot) = match dest {
            Dest::Next => return self.next_area(),
            Dest::Page => return self.new_page(),
            Dest::PageOf(id) => return self.new_page_of(id),
            Dest::Content(page, slot) => (page, slot),
        };
        if self.cur.as_ref().is_some_and(|at| at.area == page && at.content < slot) && self.enter_content(slot) {
            return Ok(());
        }
        self.new_page_of(page)?;
        if slot != 0 {
            self.enter_content(slot);
        }
        Ok(())
    }

    /// The bottom margins of the flowed subforms being laid out, which a break leaves below their
    /// content ([`Self::break_frames`]).
    pub(super) fn frames_bottom(&self) -> f64 {
        // `max` first: a NaN margin counts as none.
        self.frames.iter().map(|f| f.margin.bottom.max(0.0)).sum()
    }

    /// Close flowed subform `f` once its content is placed: its last part ends where the flow
    /// is, and its border (edges and fill) is drawn round each part, closed on every side, under
    /// that part's content. One holding something that didn't fit its content area
    /// is drawn without its border, and the layout says so.
    pub(super) fn finish_frame(&mut self, mut f: Frame) -> Result<(), XfaError> {
        let Some(border) = f.border.take().filter(|b| b.fill().is_some() || b.visible_edges().contains(&true)) else { return Ok(()) };
        if matches!(f.border_state, FrameBorder::Omitted) || !self.on_area(&f.part) {
            self.warn_once("a bordered section holding an item that doesn't fit on its page is drawn without its border");
            return Ok(());
        }
        let (region, y, _) = self.cursor();
        let page = self.pages.len().saturating_sub(1);
        let h = y.min(region.bottom()).max(y - f.margin.bottom) - f.part.y;
        if h >= 0.01 && (f.holds_split_field() || self.has_items_from(page, f.part.items)) {
            f.parts.push((page, f.part.items, Rect::new(f.x, f.part.y, f.w, h)));
        }
        f.parts.into_iter().rev().try_for_each(|(page, at, box_)| self.insert_border(&border, box_, page, at))
    }

    /// Draw border `b` round `rect` on page `page` (an index), under what that page got from item
    /// `at` on.
    pub(super) fn insert_border(&mut self, b: &Border, rect: Rect, page: usize, at: usize) -> Result<(), XfaError> {
        let last = self.pages.len().checked_sub(1);
        let start = self.pages.last().map_or(0, |p| p.items.len());
        self.draw_border(b, rect)?;
        let Some(last) = last else { return Ok(()) };
        let produced = self.pages[last].items.len().saturating_sub(start);
        if page == last {
            let pos = at.min(start);
            self.pages[last].items[pos..].rotate_right(produced);
        } else {
            let tail = self.pages[last].items.split_off(start);
            if let Some(dest) = self.pages.get_mut(page) {
                let pos = at.min(dest.items.len());
                dest.items.splice(pos..pos, tail);
            }
        }
        Ok(())
    }

    /// Move the cursor down (margins and spacing: the area still counts as empty).
    pub(super) fn advance(&mut self, dy: f64) {
        if let Some(c) = &mut self.cur {
            c.y += dy.max(0.0);
        }
    }

    /// Move past something that was placed.
    pub(super) fn place(&mut self, dy: f64) {
        self.advance(dy);
        if let Some(c) = &mut self.cur {
            c.record_placement();
            let y = c.y;
            self.overflowed(y);
        } else {
            self.overflowed(self.cursor().1);
        }
    }

    /// Something was placed down to `bottom`: past the content area's bottom, the flowed subforms
    /// it is inside can't hold it in a part, and are drawn without their border.
    pub(super) fn overflowed(&mut self, bottom: f64) {
        let (rect, _, _) = self.cursor();
        if bottom > rect.bottom() + 0.01 {
            for f in &mut self.frames {
                f.omit_border();
            }
        }
    }

    /// Make room for `h`, with `after` more drawn before it should it move (a table's overflow
    /// leader): stay, or move to the next content area / page. Returns whether a break happened.
    /// Something that fits a fresh area breaks the flowed subforms it is in with it
    /// ([`Self::break_frames`]), a table's rows included; one taller than an area just moves on,
    /// and those subforms are drawn without their border ([`Self::finish_frame`]).
    pub(super) fn make_room(&mut self, h: f64, after: f64) -> Result<bool, XfaError> {
        let (area, y, has_items) = self.cursor();
        match (has_items, y + h > area.bottom() + 0.01, h <= area.h + 0.01) {
            (true, true, true) => self.break_frames(h + after, false)?,
            (true, true, false) => self.next_area()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}
