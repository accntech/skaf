//! Place successive fragments of one body paragraph.
use std::ops::Range;

use super::*;
use adornment::{can_split_notes, line_numbers, line_room};
use spacing::{explicit_break, gap_after, gap_before, keep_start, next_first_line, space_after_kept, strict};

const REFLOWS: usize = 64;
const TOLERANCE: f32 = 0.01;

pub(super) struct Flow<'a> {
    p: &'a Paragraph,
    block: BlockPlace,
    label: Option<(String, Level)>,
    width: f32,
    equations: u32,
    exclusions_mark: usize,
    measured: Measured,
    notes: Option<(Arc<ParaLayout>, Notes)>,
    wrap_reflows: usize,
    page_reflows: usize,
    page_numbers: Vec<(usize, u32)>,
    page_number_field: Option<bool>,
    original_y: f32,
    anchor_y: f32,
    body_spacing: f32,
    pub(super) l0: usize,
    late: LateFloats,
    examined_late: bool,
    deferred: Vec<usize>,
    fresh_place: Option<(usize, usize)>,
}

struct Measured {
    layout: Arc<ParaLayout>,
    exclusions: Vec<para::Exclusion>,
    floats: HashMap<usize, AnchoredFloat>,
    page: u32,
    width: f32,
    space_before: f32,
}

pub(super) struct Fit {
    pub(super) l1: usize,
    reason: Option<LineEnd>,
    final_mark: bool,
    overflow_mark: bool,
    notes: Vec<NoteBox>,
}

pub(super) fn flow_body(ctx: &mut Ctx, page: &mut PageBuilder, p: &Paragraph, block: BlockPlace) {
    if let Some(&first) = page.early.anchor_pages.get(&block.index) {
        while page.pages.len() <= first {
            page.new_page(block.index, block.body_top);
        }
    }
    let mut flow = Flow::new(ctx, page, p, (block.index, block.body_top));
    let from = location(page);
    let broke = flow.layout().rp.page_break_before && !page.web && !page.at_page_top();
    if broke {
        page.new_page(block.index, block.body_top);
    }
    let old_top = page.top;
    let fresh = flow.fresh(page);
    let before = gap_before(ctx, page, p, (block.index, broke), flow.layout(), (fresh, flow.label.is_some()));
    flow.fresh_place = flow.fresh(page).then(|| location(page));
    page.y += before;
    let mut rooms = Rooms::of(ctx, block.index, flow.layout());
    let applied = flow.keep(ctx, page, rooms).unwrap_or(before);
    if location(page) != from || (page.y - flow.original_y).abs() > TOLERANCE && (!page.excl.is_empty() || (page.top - old_top).abs() > TOLERANCE) {
        flow.start_at(ctx, page, applied, &[]);
    }

    while flow.l0 < flow.line_count() {
        rooms = Rooms::of(ctx, block.index, flow.layout());
        flow.keep_at_column_top(ctx, page, rooms);
        rooms = Rooms::of(ctx, block.index, flow.layout());
        flow.place_due_late(ctx, page);
        flow.rewrap(ctx, page);
        flow.renumber(ctx, page);
        ctx.fields.page = page.number;

        let start = flow.l0;
        let Some(first) = flow.layout().lines.get(start) else { break };
        let lead = if start == 0 { first.top.max(0.0) + rooms.top } else { 0.0 };
        let references = flow
            .notes
            .take()
            .filter(|(layout, _)| Arc::ptr_eq(layout, flow.layout()))
            .unwrap_or_else(|| (Arc::clone(flow.layout()), Notes::of(ctx.doc, p, flow.layout())));
        let mut fit = flow.fit_lines(ctx, page, &references.1, lead);
        let (end, widow_move) = flow.settled_end(ctx, page, &fit);
        fit.l1 = end;
        fit.l1 = flow.reserve_following(ctx, page, rooms, &fit);
        let tail_move = fit.l1 < end;
        let overflow = fit.l1 == start && flow.fresh_start(page) && !widow_move && !tail_move;
        if flow.settle_late(page, fit.l1, overflow) {
            flow.notes = Some(references);
            continue;
        }
        if fit.l1 == start {
            if !overflow {
                flow.advance(ctx, page);
                flow.notes = Some(references);
                continue;
            }
            fit.l1 = start + 1;
        }
        if flow.reconsider_anchors(ctx, page, fit.l1) {
            flow.notes = Some(references);
            continue;
        }

        let transition = (fit.reason, fit.final_mark);
        flow.emit(ctx, page, rooms, lead, fit, &references.1);
        flow.notes = Some(references);
        flow.after_fragment(ctx, page, transition);
    }
    flow.finish(page, rooms);
}

impl<'a> Flow<'a> {
    pub(super) fn new(ctx: &mut Ctx, page: &mut PageBuilder, p: &'a Paragraph, (index, body_top): (usize, f32)) -> Self {
        let block = BlockPlace { index, body_top };
        let width = page.col_w();
        let declared = ctx.resolve_spaced(&p.props).space_before;
        let anchor_y = page.y;
        let original_y = anchor_y + declared;
        let label = ctx.next_label(p);
        let equations = ctx.eq_count;
        let exclusions_mark = page.excl.len();
        let (floats, layout, exclusions, later) = anchor_floats(
            ctx,
            page,
            FloatAnchor { p, block: index, y0: original_y, before: declared, replace_from: Some(exclusions_mark), label: &label },
            &[],
        );
        Self {
            p,
            block,
            label,
            width,
            equations,
            exclusions_mark,
            measured: Measured { layout, exclusions, floats, page: page.number, width: page.col_w(), space_before: declared },
            notes: None,
            wrap_reflows: 0,
            page_reflows: 0,
            page_numbers: Vec::new(),
            page_number_field: None,
            original_y,
            anchor_y,
            body_spacing: 0.0,
            l0: 0,
            late: LateFloats::new(&later),
            examined_late: false,
            deferred: Vec::new(),
            fresh_place: None,
        }
    }

    fn layout(&self) -> &Arc<ParaLayout> {
        &self.measured.layout
    }
    fn line_count(&self) -> usize {
        self.layout().lines.len()
    }

    pub(super) fn fresh(&self, page: &PageBuilder) -> bool {
        let p = &self.layout().rp;
        let indent = if self.l0 > 0 {
            p.indent_left
        } else if self.line_count() > 1 {
            p.indent_left.min(p.indent_left + p.indent_first)
        } else {
            p.indent_left + p.indent_first
        };
        let overhang = ((-indent).max(0.0), (-p.indent_right).max(0.0));
        page.fresh(if p.bidi { (overhang.1, overhang.0) } else { overhang })
    }

    fn fresh_start(&self, page: &PageBuilder) -> bool {
        self.fresh(page) || self.l0 == 0 && self.fresh_place == Some(location(page))
    }

    fn start_at(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, before: f32, skip: &[usize]) {
        let request =
            FloatAnchor { p: self.p, block: self.block.index, y0: page.y, before, replace_from: Some(self.exclusions_mark), label: &self.label };
        let (floats, layout, exclusions, later) = again(ctx, self.equations, |ctx| anchor_floats(ctx, page, request, skip));
        self.anchor_y = request.y0 - before;
        self.late = LateFloats::new(&later);
        self.measured = Measured { layout, exclusions, floats, page: page.number, width: page.col_w(), space_before: before };
    }

    fn reset_anchors(&mut self) {
        self.examined_late = false;
        self.deferred.clear();
    }

    fn keep(&self, ctx: &mut Ctx, page: &mut PageBuilder, borders: Rooms) -> Option<f32> {
        if !keep_start(ctx, page, self.p, self.block, (self.layout(), self.measured.width, borders), self.fresh(page)) {
            return None;
        }
        page.advance(self.block.index, self.block.body_top);
        separate(ctx, self.p);
        let before = self.layout().rp.space_before.min(0.0);
        page.y += before;
        Some(before)
    }

    fn keep_at_column_top(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, borders: Rooms) {
        while self.l0 == 0 && self.fresh(page) && strict(ctx, page) {
            let rp = &self.layout().rp;
            if !(rp.keep_lines || rp.keep_next) {
                return;
            }
            let Some(before) = self.keep(ctx, page, borders) else { return };
            self.start_at(ctx, page, before, &[]);
            self.reset_anchors();
        }
    }

    fn advance(&mut self, ctx: &mut Ctx, page: &mut PageBuilder) {
        page.advance(self.block.index, self.block.body_top);
        if self.l0 == 0 {
            separate(ctx, self.p);
            self.start_at(ctx, page, 0.0, &[]);
            self.reset_anchors();
        }
    }

    fn resume(&self) -> Option<(usize, f32)> {
        let line = self.layout().lines.get(self.l0)?;
        Some((line.start, line.top))
    }

    fn replay(
        ctx: &mut Ctx,
        p: &Paragraph,
        label: &Option<(String, Level)>,
        measured: &Measured,
        numbering: &mut Vec<(usize, u32)>,
        (equations, exclusions): (u32, &[para::Exclusion]),
    ) -> Arc<ParaLayout> {
        ctx.fields.page_from = std::mem::take(numbering);
        let result = again(ctx, equations, |ctx| ctx.para_labelled(p, measured.width, None, exclusions, measured.space_before, label.clone()));
        *numbering = std::mem::take(&mut ctx.fields.page_from);
        result
    }

    fn rewrap(&mut self, ctx: &mut Ctx, page: &PageBuilder) {
        if self.l0 == 0 || page.web || self.wrap_reflows >= REFLOWS {
            return;
        }
        let Some((start, top)) = self.resume() else { return };
        let exclusions = continued_exclusions(&self.measured.exclusions, &body_wraps(ctx, page), page.col_x(), page.y, top, self.measured.width);
        if exclusions == self.measured.exclusions {
            return;
        }

        self.wrap_reflows += 1;
        ctx.fields.page = self.measured.page;
        #[cfg(test)]
        crate::WRAP_RELAYS.with(|counter| counter.set(counter.get() + 1));
        let layout = Self::replay(ctx, self.p, &self.label, &self.measured, &mut self.page_numbers, (self.equations, &exclusions));
        if let Some(index) = layout.lines.iter().position(|line| line.start == start)
            && layout.lines.get(index).is_some_and(|line| (line.top - top).abs() < TOLERANCE)
        {
            self.measured.exclusions = exclusions;
            self.measured.layout = layout;
            self.l0 = index;
        }
    }

    fn renumber(&mut self, ctx: &mut Ctx, page: &PageBuilder) {
        if self.l0 == 0
            || !self.layout().has_page_fields
            || page.web
            || self.page_reflows >= REFLOWS
            || self.page_numbers.last().map_or(self.measured.page, |entry| entry.1) == page.number
        {
            return;
        }
        // The same paragraph may be continued on many sheets. Inspect its
        // field vocabulary only if a continuation may need a fresh page number.
        let needs_page = self.page_number_field.get_or_insert_with(|| {
            self.p.objects.iter().any(|candidate| match candidate {
                document::para::InlineObject::Field { instr, .. } => crate::fields::keyword(instr).eq_ignore_ascii_case("PAGE"),
                _ => false,
            })
        });
        if !*needs_page {
            return;
        }
        let Some((start, _)) = self.resume() else { return };
        self.page_reflows += 1;
        self.page_numbers.push((start, page.number));
        ctx.fields.page = self.measured.page;
        let layout = Self::replay(ctx, self.p, &self.label, &self.measured, &mut self.page_numbers, (self.equations, &self.measured.exclusions));
        if let Some(index) = layout.lines.iter().position(|line| line.start == start) {
            self.measured.layout = layout;
            self.l0 = index;
        } else {
            self.page_numbers.pop();
        }
    }

    pub(super) fn fit_lines(&self, ctx: &mut Ctx, page: &PageBuilder, references: &Notes, lead: f32) -> Fit {
        let mut result = Fit { l1: self.l0, reason: None, final_mark: false, overflow_mark: false, notes: Vec::new() };
        let text = self.layout();
        let Some(start) = text.lines.get(self.l0) else { return result };
        let (mut note_height, mut has_fresh_notes) = (0.0, false);
        let paints_mark = self.label.is_some() || text.rp.shading.is_some() || text.rp.borders.is_some();
        for (index, line) in text.lines.iter().enumerate().skip(self.l0) {
            let notes = references.for_line(ctx, page, line, &result.notes);
            let empty = page.notes.is_empty();
            let free = empty && !has_fresh_notes && notes.is_empty();
            let separator = page.seps.sep_h(false);
            let incoming_separator = if empty && !has_fresh_notes && !notes.is_empty() { separator } else { 0.0 };
            let existing_separator = if empty && has_fresh_notes { separator } else { 0.0 };
            let new_height = notes.iter().map(|note| note.h).sum::<f32>();
            let ceiling = page.bottom - note_height - existing_separator - (new_height + incoming_separator);
            let line_bottom = page.y + lead + (line.top + line_room(page, line, &text.rp, free) - start.top);
            let tail =
                if !free && index + 1 == self.line_count() { space_after_kept(ctx, self.block.index, &text.rp, self.label.is_some()) } else { 0.0 };
            let too_low = line_bottom + tail > ceiling + TOLERANCE;
            let split = line_bottom > ceiling + TOLERANCE && can_split_notes(page, &result.notes, &notes, line_bottom);
            if too_low && !split {
                if index > self.l0 {
                    break;
                }
                if !self.fresh_start(page) {
                    if !self.allow_at_floor(page, line) {
                        break;
                    }
                    result.overflow_mark = !paints_mark && !explicit_break(line.end);
                }
            }
            has_fresh_notes |= !notes.is_empty();
            for note in notes {
                note_height += note.h;
                result.notes.push(note);
            }
            result.l1 = index + 1;
            if !page.web && explicit_break(line.end) {
                result.reason = Some(line.end);
                let one_remains = result.l1 + 1 == self.line_count();
                if line.end == LineEnd::PageBreak
                    && one_remains
                    && text.lines.get(result.l1).is_some_and(|last| only_markers(self.p, last.start..last.stop))
                {
                    result.l1 += 1;
                    result.final_mark = true;
                }
                break;
            }
            if split {
                break;
            }
        }
        result
    }

    fn allow_at_floor(&self, page: &PageBuilder, line: &para::Line) -> bool {
        use document::para::{COLUMN_BREAK, PAGE_BREAK};
        if page.breaks.next_starts_page() && self.p.section.is_some() && self.p.text.is_empty() {
            return true;
        }
        if !explicit_break(line.end) {
            return false;
        }
        let closes_with_mark = line.end == LineEnd::PageBreak
            && self.layout().lines.get(self.l0 + 1..).is_some_and(|tail| tail.iter().all(|line| only_markers(self.p, line.start..line.stop)));
        !closes_with_mark && self.p.text.get(line.start..line.stop).is_some_and(|text| text.chars().all(|ch| matches!(ch, PAGE_BREAK | COLUMN_BREAK)))
    }

    pub(super) fn settled_end(&self, ctx: &Ctx, page: &PageBuilder, fit: &Fit) -> (usize, bool) {
        let count = self.line_count();
        let start = self.l0;
        let mut end = fit.l1;
        let strict = strict(ctx, page);
        if fit.reason.is_none() && end < count && count >= 2 && self.layout().rp.widow_control {
            let placed = end - start;
            let remaining = count - end;
            if start == 0 && (placed == 1 || placed == 2 && remaining == 1) && (strict || !self.fresh(page)) {
                end = start;
            } else if remaining == 1 && (placed >= 3 || start > 0 && placed >= 2) {
                end -= 1;
            }
            if strict && start > 0 && end - start == 1 && end < count {
                end = start;
            }
        }
        (self.whole_row(end), strict && end == start && fit.l1 > start)
    }

    fn whole_row(&self, mut end: usize) -> usize {
        while end > self.l0 && self.layout().lines.get(end).is_some_and(|line| line.beside) {
            end -= 1;
        }
        end
    }

    fn reserve_following(&self, ctx: &mut Ctx, page: &PageBuilder, rooms: Rooms, fit: &Fit) -> usize {
        let style = &self.layout().rp;
        let available = page.uncapped_bottom() - page.top;
        let balancing = page.balance.is_some_and(|(active, height)| active + 1 == page.pages.len() && height + TOLERANCE < available);
        if self.l0 == 0
            || fit.l1 < self.line_count()
            || fit.reason.is_some()
            || !style.keep_next
            || self.p.section.is_some()
            || !balancing
            || page.web
        {
            return fit.l1;
        }
        let Some(height) = item_bottom(0.0, self.layout(), self.l0, self.line_count()) else { return fit.l1 };
        let below = gap_after(ctx, self.block.index, style, self.label.is_some());
        let next = next_first_line(ctx, self.block.index, self.measured.width, 0, page.breaks.next_starts_page(), &mut ctx.counters.clone());
        let total = height + rooms.bottom + below + next;
        if page.y + total <= page.bottom + TOLERANCE || total > available + TOLERANCE {
            return fit.l1;
        }
        let retain = if style.widow_control { 2 } else { 1 };
        self.whole_row(self.line_count().saturating_sub(retain).max(self.l0))
    }

    pub(super) fn place_due_late(&mut self, ctx: &mut Ctx, page: &mut PageBuilder) {
        if self.l0 == 0 || page.web || self.late.placed.is_empty() {
            return;
        }
        self.late.piece = location(page);
        let range = self.l0..fitting(self.layout(), self.l0, page.y, page.bottom, (0, page.top));
        self.place_due(ctx, page, range, page.y - self.body_spacing);
    }

    fn place_due(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, range: Range<usize>, top: f32) {
        for index in self.late.due(self.p, &self.measured.layout, range) {
            place_late(ctx, page, self.p, index, top, &mut self.late);
        }
    }

    pub(super) fn settle_late(&mut self, page: &mut PageBuilder, end: usize, overflow: bool) -> bool {
        if self.l0 == 0 || page.web || self.late.placed.is_empty() || self.wrap_reflows >= REFLOWS {
            return false;
        }
        let cutoff = end + usize::from(overflow);
        let text = &self.measured.layout;
        let changed = self.late.release(self.p, text, cutoff, &mut page.excl) || self.late.keep_back(self.p, text, self.l0..cutoff);
        changed && end > self.l0
    }

    fn reconsider_anchors(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, end: usize) -> bool {
        if self.l0 != 0 || page.web {
            return false;
        }
        let anchor_gap = page.y - self.anchor_y;
        if end < self.line_count() && !self.examined_late && page.last_column() {
            self.examined_late = true;
            let mut late = late_floats(self.p, self.layout(), end);
            late.retain(|index| !self.late.placed.contains_key(index));
            self.deferred = late;
            if !self.deferred.is_empty() {
                let mut all: Vec<usize> = self.late.placed.keys().copied().collect();
                all.extend_from_slice(&self.deferred);
                all.sort_unstable();
                self.start_at(ctx, page, anchor_gap, &all);
                return true;
            }
        }
        if self.deferred.is_empty() {
            return false;
        }
        let due = self.late.due(self.p, &self.measured.layout, 0..end);
        let before = self.deferred.len();
        self.deferred.retain(|index| due.binary_search(index).is_err());
        if self.deferred.len() == before {
            return false;
        }
        let remaining = std::mem::take(&mut self.deferred);
        self.start_at(ctx, page, anchor_gap, &remaining);
        true
    }

    fn emit(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, rooms: Rooms, lead: f32, fit: Fit, references: &Notes) {
        let start = self.l0;
        let end = fit.l1;
        let last = end >= self.line_count();
        if fit.overflow_mark && !page.web {
            page.mark_floor = Some(page.body_floor());
        }
        let cluster_end = self.layout().lines.get(end.saturating_sub(1)).map_or(0, |line| line.c1);
        references.attach(page, fit.notes, cluster_end);

        let rp = &self.layout().rp;
        let offset = if rp.mirror_indents && !page.web && page.number.is_multiple_of(2) {
            let (left, right) = rp.visual_indents();
            right - left
        } else {
            0.0
        };
        let (x, y) = (page.col_x() + offset, page.y + lead);
        let content_end = item_bottom(y, self.layout(), start, end);
        if !page.web
            && !page.notes.is_empty()
            && !fit.overflow_mark
            && let Some(bottom) = content_end.filter(|&bottom| bottom > page.bottom + TOLERANCE)
        {
            page.bottom = page.body_floor().max(bottom).min(page.orig_bottom);
        }

        let spot = location(page);
        let bridge = (start == 0 && rooms.above).then(|| match page.para_end {
            Some((sheet, column, bottom)) if (sheet, column) == spot => (y - bottom).max(0.0),
            _ => 0.0,
        });
        let edges = Edges {
            top: if start == 0 { rooms.top } else { 0.0 },
            bottom: if last { rooms.bottom } else { 0.0 },
            bridge,
            below: last && rooms.below,
        };
        let mut items = Vec::new();
        let path = [self.block.index as u32];
        let run = (start, end);
        let position = (x, y);
        let text_end = push_para(&mut items, (StoryRef::Body, &path), self.layout(), run, position, self.width, edges);
        page.para_end = Some((spot.0, spot.1, text_end));

        self.late.piece = spot;
        if !page.web && !self.late.placed.is_empty() {
            let from = if start == 0 { self.anchor_y } else { y - self.body_spacing };
            self.place_due(ctx, page, 0..end, from);
        }
        self.body_spacing = 0.0;
        let frame = ObjFrame::new(Some(page_frame(ctx, page)), (x, self.width), if page.web { y } else { self.anchor_y }).with_breaks(&self.late);
        let (rear, front) = place_objects(
            ctx,
            &ObjectPlacement {
                story: StoryRef::Body,
                path: &path,
                p: self.p,
                fragment: crate::floats::PaintSlice::new(self.layout(), run, position),
                at: &frame,
                floats: &self.measured.floats,
                depth: 0,
            },
        );
        self.late.drew();
        let lift = items.len()..items.len() + front.len();
        items.extend(front);
        let closing_mark = (fit.final_mark && last).then_some(end.saturating_sub(1));
        items.extend(line_numbers(ctx, page, self.layout(), start..end, y, closing_mark));
        page.add_drawings(rear, items, lift);
        if let (Some(first), Some(last_line)) = (self.layout().lines.get(start), self.layout().lines.get(end.saturating_sub(1))) {
            page.y = y + (last_line.top + last_line.height - first.top);
            page.content_bottom = page.content_bottom.max(page.y);
            if start == 0 && last {
                self.clear_drop_cap(page, position);
            }
        }
        self.l0 = end;
    }

    fn clear_drop_cap(&self, page: &mut PageBuilder, (x, y): (f32, f32)) {
        let text = self.layout();
        let Some((_, depth, width)) = text.drop_cap else { return };
        let Some(first) = text.lines.first() else { return };
        let bottom = y + (text.height - first.top);
        if width <= 0.0 || text.lines.len() >= usize::from(depth) || bottom <= page.y {
            return;
        }
        let Some(edge) = first.cl_left(0) else { return };
        let left = x + edge - if first.rtl { 0.0 } else { width };
        let rect = Rect::new(left, page.y, width, bottom - page.y);
        if page.web {
            page.excl.retain(|(rect, ..)| rect.bottom() > page.y);
        }
        page.excl.push((rect, false, None, WrapText::BothSides, AreaKind::Object));
        page.content_bottom = page.content_bottom.max(bottom);
    }

    fn after_fragment(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, (end, final_mark): (Option<LineEnd>, bool)) {
        let (block, top) = (self.block.index, self.block.body_top);
        match end {
            Some(LineEnd::PageBreak) => {
                page.new_page(block, top);
                if final_mark {
                    page.breaks.mark_page_break();
                } else if self.l0 == 1 && !page.web {
                    let break_only = self
                        .layout()
                        .lines
                        .first()
                        .and_then(|line| self.p.text.get(line.start..line.stop))
                        .is_some_and(|text| !text.is_empty() && text.chars().all(|ch| ch == document::para::PAGE_BREAK));
                    if break_only {
                        self.body_spacing = self.layout().rp.space_before.max(0.0);
                        page.y += self.body_spacing;
                    }
                }
            }
            Some(LineEnd::ColumnBreak) => {
                page.breaks.mark_column_break(page.pages.len().saturating_sub(1));
                page.advance(block, top);
                self.resize_for_column(ctx, page);
            }
            _ if self.l0 < self.line_count() => page.advance(block, top),
            _ => {}
        }
    }

    fn resize_for_column(&mut self, ctx: &mut Ctx, page: &mut PageBuilder) {
        if (page.col_w() - self.width).abs() <= 0.5 {
            return;
        }
        let Some((start, _)) = self.resume() else { return };
        let request = FloatAnchor { p: self.p, block: self.block.index, y0: page.y, before: 0.0, replace_from: None, label: &self.label };
        ctx.fields.page_from = std::mem::take(&mut self.page_numbers);
        let (floats, layout, exclusions, _) = again(ctx, self.equations, |ctx| anchor_floats(ctx, page, request, &[]));
        self.page_numbers = std::mem::take(&mut ctx.fields.page_from);
        if let Some(line) = layout.lines.iter().position(|line| line.start == start) {
            self.measured = Measured { layout, exclusions, floats, page: page.number, width: page.col_w(), space_before: 0.0 };
            self.anchor_y = request.y0;
            self.l0 = line;
        }
    }

    fn finish(&self, page: &mut PageBuilder, rooms: Rooms) {
        let p = &self.layout().rp;
        let after = if page.breaks.after_break_marker() { 0.0 } else { p.space_after };
        if !page.breaks.after_break_marker() {
            page.y += rooms.bottom + after;
        }
        page.prev = Some((p.style.clone(), p.contextual_spacing, after, p.after_auto, self.label.is_some()));
    }
}
