use super::common::{WidgetRest, clamp_opt, divide, flows_as_subform, moved, solid_extent, split_line, split_widget, widget_box};
use super::items::Item;
use super::{
    Ctx, Cursor, FragmentContent, Frame, FrameBorder, Layout, Layouter, MAX_DEPTH, MAX_INSTANCES, MAX_MEASURES, Node, Rect, SomIndices, Splitting,
    Subform, XfaError, data_path, subform_instances,
};

impl Layouter<'_> {
    /// Place `node` as one block of size (`w`, `h`) at the cursor: in this content area when it fits,
    /// in the next when it fits there, and across as many as it takes when it is taller than a
    /// content area (a positioned or fixed-height subform holding more than a page).
    fn flow_block(&mut self, node: &Node, x: f64, size: (f64, f64), ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        self.place_block(node, x, size, ctx, depth, sib, true)
    }

    /// [`Self::flow_block`]; `may_split` is false when a field that might have been split turned
    /// out not to be (see below), to place it as any other block.
    #[allow(clippy::too_many_arguments)]
    fn place_block(&mut self, node: &Node, x: f64, (w, h): (f64, f64), ctx: &Ctx, depth: usize, sib: usize, may_split: bool) -> Result<(), XfaError> {
        #[derive(Clone, Copy)]
        enum Placement {
            Whole,
            Flowing,
            TrialSplit,
        }

        let mut placement = match node {
            Node::Subform(sf) if sf.common.h.is_none() && matches!(sf.layout, Layout::RlTb | Layout::LrTb) => Placement::Flowing,
            Node::Field(field) if may_split && field.splits_at_page_break() => Placement::TrialSplit,
            _ => Placement::Whole,
        };
        loop {
            let (area, y, _) = self.cursor();
            if matches!(placement, Placement::Whole) && y + h > area.bottom() + 0.01 && h <= area.h + 0.01 {
                self.make_room(h, 0.)?;
            }
            let (area, y, _) = self.cursor();
            let frame = Rect::new(x, y, w, h);
            let overflow = frame.bottom() > area.bottom() + 0.01;
            let rollback = match placement {
                Placement::TrialSplit if overflow => Some((self.fields, self.items, self.names.clone(), self.taken.clone())),
                _ => None,
            };
            let first = self.item_count();
            self.leaves.clear();
            self.field_border = None;
            self.draw_node(node, frame, ctx, depth, sib)?;
            let edges = self.field_border.take();
            let (bottom, page_h) = self.pages.last().map_or((frame.bottom(), f64::INFINITY), |page| {
                let end = page.items.iter().skip(first).filter_map(solid_extent).fold(frame.bottom(), |y, (_, b)| y.max(b));
                (end, page.height)
            });
            if !overflow && bottom <= page_h + 0.01 {
                self.leaves.clear();
                self.place(h);
                return Ok(());
            }
            let widget = match placement {
                Placement::TrialSplit => self.splittable_widget_since(first, area.bottom() - self.frames_bottom()),
                _ => None,
            };
            if let Some(som) = widget {
                self.leaves.clear();
                let border = match (node, edges) {
                    (Node::Field(f), Some((start, end))) if start >= first => {
                        if let Some(page) = self.pages.last_mut()
                            && start < end
                            && end <= page.items.len()
                        {
                            page.items.drain(start..end);
                        }
                        f.common.border.as_ref()
                    }
                    _ => None,
                };
                self.splitting = Some(Splitting { som, rect: frame, pieces: Vec::new() });
                let result = self.split_block(first, y, bottom, false);
                let split = self.splitting.take();
                result?;
                if let (Some(border), Some(split)) = (border, split) {
                    for (page, at, piece) in split.pieces.into_iter().rev() {
                        self.insert_border(border, piece, page, at)?;
                    }
                }
                return Ok(());
            }
            let Some((fields, items, names, taken)) = rollback else {
                return self.split_block(first, y, bottom, matches!(placement, Placement::Flowing));
            };
            if let Some(page) = self.pages.last_mut() {
                page.items.truncate(first);
            }
            (self.fields, self.items, self.names, self.taken) = (fields, items, names, taken);
            placement = Placement::Whole;
        }
    }

    /// The SOM path of the empty widget drawn on the last page since item `first`, when the page
    /// break at `bottom` leaves room above it for a line of its text: only then is the field split.
    /// A value can't run on from one widget into the next piece, and a field with no line on this
    /// page moves on whole.
    fn splittable_widget_since(&self, first: usize, bottom: f64) -> Option<String> {
        for item in self.pages.last()?.items.iter().skip(first) {
            let Item::Widget(widget) = item else { continue };
            if widget.value.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                continue;
            }
            if widget.rect.y + split_line(widget) <= bottom {
                return Some(widget.som.clone());
            }
        }
        None
    }

    /// Remember that the items the last page got since `start` are one field or draw at
    /// `rect`, to be kept together by a page break.
    pub(super) fn keep_whole(&mut self, start: usize, rect: Rect) {
        let end = self.item_count();
        if start < end {
            self.leaves.push((start, end, rect.y, rect.bottom()));
        }
    }

    pub(super) fn item_count(&self) -> usize {
        self.pages.last().map_or(0, |p| p.items.len())
    }

    /// Spread the items the last page holds from index `first` on (a block drawn from `top` to
    /// `end`, past the bottom of its content area) over this and the following content areas.
    /// Breaks fall between text, pictures and fields, never through one that fits in an area;
    /// fills and lines are cut at the break. A flowing subform (`flows_on`: one [`Self::flow_block`]
    /// splits where it would otherwise move whole) breaks the flowed subforms round it there too
    /// ([`Self::break_frames`]), so they keep their border; anything else just moves on, and
    /// those subforms are drawn without theirs ([`Self::finish_frame`]).
    fn split_block(&mut self, first: usize, top: f64, end: f64, flows_on: bool) -> Result<(), XfaError> {
        let initial = self.cursor().0;
        let Some(page) = self.pages.last_mut().filter(|page| first <= page.items.len()) else { return Ok(()) };
        let mut pending: Vec<_> = page.items.drain(first..).map(|item| (item, None)).collect();
        for (from, to, y, bottom) in self.leaves.drain(..) {
            if bottom - y > initial.h + 0.01 {
                continue;
            }
            if let Some(range) = from.checked_sub(first).and_then(|offset| pending.get_mut(offset..to.saturating_sub(first))) {
                for (_, bounds) in range {
                    *bounds = Some((y, bottom));
                }
            }
        }
        let active = self.splitting.as_ref().map(|split| (split.rect, split.som.clone()));
        let field = active.as_ref().map(|entry| entry.0);
        let is_split = |item: &Item| matches!((item,&active), (Item::Widget(widget),Some((_,name))) if widget.som == *name);
        enum AreaPass {
            First,
            Continuing { origin: f64, dx: f64, dy: f64, widget: Option<WidgetRest> },
        }

        let mut pass = AreaPass::First;
        let mut next = Vec::new();
        loop {
            let (origin, dx, mut dy, mut continuation, first_area) = match pass {
                AreaPass::First => (top, 0., 0., None, true),
                AreaPass::Continuing { origin, dx, dy, widget } => (origin, dx, dy, widget, false),
            };
            let work = self.measures.get().saturating_add(pending.len());
            self.measures.set(work);
            if work > MAX_MEASURES {
                return Err(XfaError::TooLarge("a subform is split across too many content areas to lay out".into()));
            }
            let (area, _, occupied) = self.cursor();
            let mut available = area.bottom() - dy;
            if field.is_some() {
                available -= self.frames_bottom();
                if !first_area && available <= origin + 0.01 {
                    if area.bottom() - dy <= origin + 0.01 {
                        dy = area.y - origin;
                    }
                    available = area.bottom() - dy;
                    for frame in &mut self.frames {
                        frame.omit_border();
                    }
                }
            }
            let cut = if area.h < 1. {
                f64::INFINITY
            } else {
                let bounds = pending.iter().filter_map(|(item, extent)| if is_split(item) { None } else { extent.or_else(|| solid_extent(item)) });
                lowest_break(bounds, available, origin, first_area && occupied && origin > area.y + 0.01)
            };
            let at = self.item_count();
            let page_index = self.pages.len().saturating_sub(1);
            if let Some(page) = self.pages.last_mut() {
                let mut emit = |item| page.items.push(moved(item, dx, dy));
                continuation = draw_widget_segment(continuation.take(), cut, &mut emit);
                for (item, extent) in pending.drain(..) {
                    if is_split(&item) {
                        let (upper, lower, tail) = split_widget(item, cut);
                        upper.into_iter().for_each(&mut emit);
                        next.extend(lower.map(|item| (item, None)));
                        continuation = tail.or(continuation);
                    } else if let Some((start, _)) = extent {
                        if start < cut - 0.01 { emit(item) } else { next.push((item, extent)) }
                    } else {
                        let (above, below) = divide(item, cut);
                        above.into_iter().for_each(&mut emit);
                        next.extend(below.map(|item| (item, None)));
                    }
                }
            }
            if let Some(bounds) = field {
                let y = origin.max(bounds.y);
                let height = cut.min(bounds.bottom()) - y;
                if height > 0.01 {
                    if let Some(split) = self.splitting.as_mut() {
                        split.pieces.push((page_index, at, Rect::new(bounds.x + dx, y + dy, bounds.w, height)));
                    }
                    for i in 0..self.frames.len() {
                        if self.on_area(&self.frames[i].part) {
                            self.frames[i].content = FragmentContent::HoldsSplitField;
                        }
                    }
                }
            }
            let finished = next.is_empty() && continuation.is_none() && field.is_none_or(|bounds| bounds.bottom() <= cut + 0.01);
            if finished || field.is_some() || flows_on {
                let y = if finished { end } else { cut };
                if let Some(cursor) = &mut self.cur {
                    cursor.y = cursor.y.max(cursor.rect.bottom().min(y + dy));
                    if finished || field.is_some() {
                        cursor.record_placement();
                    }
                }
            }
            if finished {
                self.overflowed(end + dy);
                return Ok(());
            }
            let (dest, y) = if field.is_some() || flows_on {
                let remaining = (end - cut).max(0.);
                let reserve = if flows_on && remaining <= area.h + 0.01 { remaining } else { 0. };
                self.break_frames(reserve, false)?;
                let (rect, y, _) = self.cursor();
                (rect, y)
            } else {
                self.next_area()?;
                let area = self.cursor().0;
                (area, area.y)
            };
            pass = AreaPass::Continuing { origin: cut, dx: dest.x - initial.x, dy: y - cut, widget: continuation };
            std::mem::swap(&mut pending, &mut next);
        }
    }

    pub(super) fn page_has_flow(&self) -> bool {
        self.cur.as_ref().is_some_and(Cursor::page_has_flow)
    }

    // ───────────────────────────────────────────────────────────────────────── flow

    /// Flow subform `node` (each instance the data asks for; anything else is ignored) into the
    /// content areas, shown where it and what it is inside say ([`Common::views`]); hidden from
    /// both, it still takes its room.
    pub(super) fn flow_subform(&mut self, node: &Node, avail: Option<(f64, f64)>, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        let common = node.common();
        self.warn_other_views(common);
        self.in_views(self.views.and(common.views()), |layout| layout.flow_subform_in(node, avail, ctx, depth, sib))
    }

    /// [`Self::flow_subform`] once where the subform shows is set.
    pub(super) fn flow_subform_in(&mut self, node: &Node, avail: Option<(f64, f64)>, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        let Node::Subform(sf) = node else { return Ok(()) };
        if depth > MAX_DEPTH {
            return Ok(());
        }
        self.check_measures()?;
        let placement = (avail, self.cursor().0);
        let overflow = sf.overflow_target.as_deref().and_then(|target| self.find_page_area(target));
        let count = self.laid_out_instances(node, &ctx.som);
        for offset in 0..count {
            self.charge_instance()?;
            self.break_before(sf, depth == 0)?;
            let previous = overflow.map(|target| self.page_preference.enter_overflow(target));
            let result = self.flow_instance(node, sf, placement, ctx, depth, sib.saturating_add(offset));
            if let Some(previous) = previous {
                self.page_preference.leave_overflow(previous);
            }
            result?;
            self.break_after(sf)?;
        }
        Ok(())
    }

    /// One instance of flowed subform `sf` (`node`), at SOM sibling index `sib`. `avail`: the
    /// room the parent gave, which holds while the flow is still in `prev_rect`.
    fn flow_instance(
        &mut self,
        node: &Node,
        sf: &Subform,
        (available, previous): (Option<(f64, f64)>, Rect),
        parent: &Ctx,
        depth: usize,
        sib: usize,
    ) -> Result<(), XfaError> {
        let area = self.cursor().0;
        let (x, capacity) = available.filter(|_| area == previous).unwrap_or_else(|| self.frames.last().map_or((area.x, area.w), Frame::inner_width));
        let common = &sf.common;
        let width = clamp_opt(common.w.unwrap_or(capacity), common.min_w, common.max_w).min(capacity.max(1.));
        if common.h.is_some() || !matches!(sf.layout, Layout::Table | Layout::Tb) {
            let height = self.size_at(node, width, parent, depth, sib).1;
            return self.flow_block(node, x, (width, height), parent, depth, sib);
        }
        let scope = parent.with_som(common, sib);
        let frame_count = self.frames.len();
        let margin = common.margin;
        if let Some(part) = self.flow_mark() {
            self.frames.push(Frame {
                x,
                w: width,
                margin,
                border: common.border.clone(),
                width_limits: common.w.is_none().then_some((common.min_w, common.max_w)),
                part,
                parts: Vec::new(),
                border_state: FrameBorder::Intact,
                content: FragmentContent::ItemsOnly,
            });
        }
        self.advance(margin.top);
        let mut column = (x + margin.left, (width - margin.horizontal()).max(1.));
        if sf.layout == Layout::Table {
            self.flow_table(sf, column.0, column.1, &scope, depth)?;
        } else {
            let mut current = area;
            let siblings = SomIndices::of(&sf.children);
            for (at, child) in sf.children.iter().enumerate().filter(|(_, child)| child.common().presence.occupies()) {
                if common.w.is_none() && self.frames.len() > frame_count && current != self.cursor().0 {
                    current = self.cursor().0;
                    column = self.frames[frame_count].inner_width();
                }
                self.flow_child(child, column, &scope, depth + 1, siblings.at(at))?;
            }
        }
        self.advance(margin.bottom);
        if self.frames.len() > frame_count
            && let Some(frame) = self.frames.pop()
        {
            self.finish_frame(frame)?;
        }
        Ok(())
    }

    fn flow_child(&mut self, child: &Node, (x, w): (f64, f64), ctx: &Ctx, depth: usize, index: usize) -> Result<(), XfaError> {
        if flows_as_subform(child) {
            self.flow_subform(child, Some((x, w)), ctx, depth, index)
        } else {
            self.flow_instances(child, x, w, ctx, depth, index)
        }
    }

    pub(super) fn columns<'t>(&self, sf: &'t Subform, inner_w: f64) -> std::borrow::Cow<'t, [f64]> {
        if !sf.column_widths.is_empty() {
            return std::borrow::Cow::Borrowed(&sf.column_widths);
        }
        let count = sf.children.iter().fold(1, |largest, node| match node {
            Node::Subform(row) => largest.max(row.children.len()),
            _ => largest,
        });
        vec![inner_w / count as f64; count].into()
    }

    fn flow_table(&mut self, sf: &Subform, x: f64, width: f64, ctx: &Ctx, depth: usize) -> Result<(), XfaError> {
        let depth = depth + 1;
        let cols = self.columns(sf, width);
        let siblings = SomIndices::of(&sf.children);
        let leader = sf.overflow_leader.as_deref().and_then(|name| {
            sf.children.iter().enumerate().find_map(|(at, child)| match child {
                Node::Subform(row) if row.layout == Layout::Row && row.common.name.as_deref() == Some(name) => {
                    let index = siblings.at(at);
                    Some((at, row, index, self.row_height(row, &cols, width, ctx, depth, index)))
                }
                _ => None,
            })
        });
        for (at, child) in sf.children.iter().enumerate().filter(|(_, child)| child.common().presence.occupies()) {
            let index = siblings.at(at);
            if let Node::Subform(row) = child
                && row.layout == Layout::Row
            {
                let header = leader.filter(|(pos, ..)| *pos != at);
                for repeat in 0..self.laid_out_instances(child, &ctx.som) {
                    let row_index = index.saturating_add(repeat);
                    let height = self.row_height(row, &cols, width, ctx, depth, row_index);
                    let new_area = self.make_room(height, header.map_or(0., |entry| entry.3))?;
                    if new_area && let Some((_, row, sib, h)) = header {
                        self.draw_row(row, &cols, Rect::new(x, self.cursor().1, width, h), ctx, depth, sib)?;
                        self.place(h);
                    }
                    self.draw_row(row, &cols, Rect::new(x, self.cursor().1, width, height), ctx, depth, row_index)?;
                    self.place(height);
                }
            } else {
                self.flow_child(child, (x, width), ctx, depth, index)?;
            }
        }
        Ok(())
    }

    /// Flow `node`, which isn't split across content areas, as one block per instance (a
    /// repeating positioned subform gets one for each row the data or its `occur` gives it, XFA
    /// 3.3, "Repeating Elements using Occurrence Limits", p. 263), each as tall as its own
    /// content; the data rows past them are reported.
    fn charge_instance(&self) -> Result<(), XfaError> {
        self.measures.set(self.measures.get().saturating_add(1));
        self.check_measures()
    }

    fn flow_instances(&mut self, node: &Node, x: f64, inner_w: f64, ctx: &Ctx, depth: usize, sib: usize) -> Result<(), XfaError> {
        let count = self.laid_out_instances(node, &ctx.som);
        for ordinal in (0..count).map(|n| sib.saturating_add(n)) {
            self.charge_instance()?;
            let bounds = self.size_at(node, inner_w, ctx, depth, ordinal);
            self.flow_block(node, x, bounds, ctx, depth, ordinal)?;
        }
        Ok(())
    }

    // ───────────────────────────────────────────────────────────────────────── sizing

    /// The size a node takes when given `avail_w` of width. Containers are measured once per
    /// (node, width, depth): measuring a width-less container measures its content twice (for
    /// its width, then its height), which would otherwise be exponential in the nesting.
    /// How many instances of `node` to lay out under the container at `parent_som`: a
    /// repeating subform's `occur` and data instances ([`instance_count`]); one for anything else.
    pub(super) fn instances(&self, node: &Node, parent_som: &str) -> usize {
        let Node::Subform(sf) = node else { return 1 };
        subform_instances(self.tpl, self.data, sf, parent_som)
    }

    /// [`Self::instances`] for laying `node` out: the count every layout that repeats a subform
    /// draws (flowed or positioned, top to bottom, wrapped or a table's rows), with the data rows
    /// past it reported ([`Self::warn_truncated`]).
    pub(super) fn laid_out_instances(&mut self, node: &Node, parent_som: &str) -> usize {
        let instances = self.instances(node, parent_som);
        self.warn_truncated(node, parent_som, instances);
        instances
    }

    /// The data holds more instances of `node` than `laid_out`: say so, since calculations
    /// then see only those, and say why. (The template's own counts can't ask for more: the
    /// parser reads `initial` and `max` up to [`MAX_INSTANCES`].)
    pub(super) fn warn_truncated(&mut self, node: &Node, parent_som: &str, laid_out: usize) {
        let (Node::Subform(sf), Some(data)) = (node, self.data) else { return };
        let Some(name) = sf.common.name.as_deref().filter(|_| sf.occur.max != Some(1)) else { return };
        let count = data.count(&data_path(self.tpl, parent_som), name);
        if count > laid_out {
            let mut note = format!("{name}: the data holds {count} rows; only the first {laid_out} are laid out (calculations see those)");
            if sf.occur.max.is_none_or(|m| m > laid_out) {
                use std::fmt::Write;
                let _ = write!(note, "; {MAX_INSTANCES} is the most one repeating subform lays out");
            }
            self.warn_once(note);
        }
    }
}

fn draw_widget_segment(rest: Option<WidgetRest>, cut: f64, emit: impl FnMut(Item)) -> Option<WidgetRest> {
    let (bounds, border) = rest?;
    let height = cut.min(bounds.bottom()) - bounds.y;
    if height > 0.01 {
        widget_box(Rect::new(bounds.x, bounds.y, bounds.w, height), &border).into_iter().for_each(emit);
    }
    (bounds.bottom() > cut + 0.01).then(|| {
        let y = cut.max(bounds.y);
        (Rect::new(bounds.x, y, bounds.w, bounds.bottom() - y), border)
    })
}

/// The lowest break at or above `limit` that crosses none of the `solid` items' extents: going
/// through them from the lowest top up, a break moved to an item's top can't cross one already
/// passed. When that leaves nothing below `seg_top` (an item taller than what is left), the
/// item starts in a fresh area if this one already holds something (`fresh`); otherwise the
/// break cuts through it at `limit`.
fn lowest_break(solid: impl Iterator<Item = (f64, f64)>, limit: f64, seg_top: f64, fresh: bool) -> f64 {
    let mut extents = solid.filter(|(top, _)| *top < limit - 0.01).collect::<Vec<_>>();
    // If no solid crosses the nominal break, avoid sorting the page's extents.
    if !extents.iter().any(|(_, bottom)| *bottom > limit + 0.01) && limit > seg_top + 0.01 {
        return limit;
    }
    extents.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let cut = extents.iter().fold(limit, |cut, &(top, bottom)| if top < cut - 0.01 && bottom > cut + 0.01 { top } else { cut });
    if cut > seg_top + 0.01 {
        cut
    } else if fresh {
        seg_top
    } else {
        limit
    }
}
