use super::*;
use std::collections::BTreeMap;

pub(super) struct NestedBands(Vec<(f32, f32)>);

impl NestedBands {
    pub(super) fn new(doc: &Document, row: &RowLayout) -> Self {
        let own = row
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Cell { table, .. } => Some(table.0.len()),
                _ => None,
            })
            .min();
        let Some(own) = own else { return Self(vec![]) };
        let shifts: Vec<_> = row.cells.iter().filter_map(|part| Some((part.content.clone(), part.align.as_ref()?.dy))).collect();
        let mut levels = BTreeMap::<(StoryRef, &Path, usize), Option<(f32, f32)>>::new();
        for (slot, item) in row.items.iter().enumerate() {
            let Placed::Cell { table, story, row, rect, .. } = item else { continue };
            if table.0.len() <= own {
                continue;
            }
            let shift =
                shifts.get(shifts.partition_point(|(span, _)| span.end <= slot)).filter(|(span, _)| span.contains(&slot)).map_or(0., |(_, dy)| *dy);
            let top = rect.y - shift;
            let bottom = top + rect.h;
            let segment = levels.entry((*story, table, *row)).or_insert_with(|| {
                let attached = doc.table(*story, table)?;
                let style = attached.props.style.as_deref().and_then(|name| doc.styles.table_style(name));
                (table::effective_style_row(attached, style.as_ref(), *row).cant_split == Some(true)).then_some((top, bottom))
            });
            if let Some((first, last)) = segment {
                *first = first.min(top);
                *last = last.min(bottom);
            }
        }
        let mut ranges: Vec<_> = levels.into_values().flatten().collect();
        ranges.sort_by(|first, second| second.0.total_cmp(&first.0));
        Self(ranges)
    }

    pub(super) fn cut(&self, row: &RowLayout, room: f32) -> f32 {
        let inset = row.bottom.clamp(0., room.max(0.));
        let mut adjusted = room;
        for &(start, end) in &self.0 {
            let content = adjusted - inset;
            if start < content && content + 0.01 < end {
                adjusted = start + inset;
            }
        }
        adjusted
    }
}

fn extent(row: &RowLayout, ignore_alignment: bool) -> (f32, f32) {
    let mut bounds = (0_f32, 0_f32);
    for cell in &row.cells {
        let frame = row.items.get(cell.items.clone()).and_then(|items| items.last());
        if !matches!(frame, Some(Placed::Cell { rect, covered: false, .. }) if rect.h > row.height + 0.01) {
            continue;
        }
        let dy = if ignore_alignment { cell.align.as_ref().map_or(0., |alignment| alignment.dy) } else { 0. };
        let content = row.items.get(cell.content.clone()).unwrap_or_default();
        for item in content {
            let estimate = match item {
                Placed::Lines { .. } | Placed::Fill { .. } => Some(item.vertical_span()),
                Placed::Rule { x0, x1, y0, y1, border } if border.is_visible() => {
                    let dx = x1 - x0;
                    let length = dx.hypot(y1 - y0);
                    (length > 0.).then(|| {
                        let extra = table::border_axis_outset(border, dx.abs() / length);
                        (y0.min(*y1) - extra, y0.max(*y1) + extra)
                    })
                }
                Placed::Clip { rect, spin, .. }
                | Placed::Graphic { rect, spin, .. }
                | Placed::Image { rect, spin, .. }
                | Placed::Shape { rect, spin, .. } => {
                    let outline = spin.bounds(*rect);
                    Some((outline.y, outline.bottom()))
                }
                _ => None,
            };
            if let Some((from, to)) = estimate {
                bounds = (bounds.0.min(from - dy), bounds.1.max(to - dy));
            }
        }
    }
    bounds
}

pub(super) fn fits_start(source: &Row, row: &RowLayout, room: f32, height: f32, obstacle: bool, split_at: impl FnOnce() -> f32) -> bool {
    if obstacle && extent(row, true).1 > room + 0.01 {
        return false;
    }
    if row.height + row.edge <= room + 0.01 {
        return true;
    }
    !row.header
        && can_split(source, row.cant_split)
        && !minimum_height(source).is_some_and(|h| h > room + 0.01 && h <= height + 0.01)
        && table::split_row_keeping_cells(row, split_at()).is_some()
}

fn start_row(doc: &Document, source: &Row, row: &RowLayout, room: f32, height: f32, obstacle: bool) -> bool {
    fits_start(source, row, room, height, obstacle, || NestedBands::new(doc, row).cut(row, room))
}

/// Tracks the paint belonging to the current fragment of a continuing merge.
#[derive(Default)]
struct FragmentPaint {
    region: Option<(u32, usize)>,
    first_item: Option<usize>,
    trailing: Vec<Placed>,
    merges: Vec<(f32, f32)>,
}

fn merge_area(item: &mut Placed) -> Option<&mut Rect> {
    match item {
        Placed::Fill { rect, .. } | Placed::Clip { rect, .. } | Placed::Cell { rect, .. } => Some(rect),
        _ => None,
    }
}

fn along_merge(area: &Rect, spans: &[(f32, f32)]) -> bool {
    spans.iter().any(|&(x, w)| (area.x - x).abs() < 0.01 && (area.w - w).abs() < 0.01)
}

impl FragmentPaint {
    fn place(&mut self, page: &mut PageBuilder, band: (f32, f32), row: &RowLayout, body: bool) {
        let (x, bottom) = band;
        let y = page.y;
        let allowed_bottom = page.bottom.min(bottom).max(y + row.height);
        let region = Some((page.number, page.column_index()));
        let starts = body && self.region != region;
        let edges = row.merge.fragment(starts);
        if body {
            self.region = region;
            self.merges.clear();
            self.merges.extend(edges.coverage[0].iter().map(|&(left, width)| (x + left, width)));
            self.trailing.clear();
            self.trailing.extend(edges.decoration[1].iter().cloned().map(|mut end| {
                end.translate(x, y);
                end
            }));
        }
        if let Some(sheet) = page.page() {
            if starts {
                self.first_item = Some(sheet.items.len())
            }
            let top = edges.decoration[0];
            let background = |item: &&Placed| matches!(item, Placed::Fill { .. } | Placed::Clip { .. });
            for mut item in top.iter().filter(background).chain(&row.items).chain(top.iter().filter(|p| !background(p))).cloned() {
                let merged = merge_area(&mut item).is_some_and(|r| along_merge(r, edges.coverage[0]));
                item.translate(x, y);
                if merged && let Some(rect) = merge_area(&mut item).filter(|r| r.bottom() > allowed_bottom) {
                    rect.h = (allowed_bottom - rect.y).max(0.);
                }
                sheet.items.push(item);
            }
        }
        page.y = y + row.height;
        page.content_bottom = page.content_bottom.max(page.y);
    }

    fn close(&mut self, page: &mut PageBuilder) {
        let edge = page.y;
        if let Some(sheet) = page.page() {
            let previous = self.first_item.unwrap_or(sheet.items.len());
            for area in sheet.items.iter_mut().skip(previous).filter_map(merge_area) {
                if edge > area.y && edge < area.bottom() && along_merge(area, &self.merges) {
                    area.h = edge - area.y;
                }
            }
            sheet.items.append(&mut self.trailing);
        } else {
            self.trailing.clear();
        }
        self.merges.clear();
        self.first_item = None;
        self.region = None;
    }
}

struct Headings {
    count: usize,
    size: f32,
    top: f32,
    ink_bottom: f32,
    cost: usize,
    budget: usize,
}

impl Headings {
    fn collect(layout: &TableLayout) -> Self {
        let mut headers = Self { count: 0, size: 0., top: 0., ink_bottom: 0., cost: 0, budget: header_items_cap() };
        for row in layout.rows.iter().take_while(|r| r.header) {
            let (top, bottom) = extent(row, false);
            headers.top = headers.top.min(headers.size + top);
            headers.ink_bottom = headers.ink_bottom.max(headers.size + bottom);
            headers.size += row.height;
            headers.count += 1;
            let cost = row.items.iter().fold(0_usize, |total, item| total.saturating_add(placed_cost(item, headers.budget))).max(1);
            headers.cost = headers.cost.saturating_add(cost);
        }
        headers
    }

    fn bounds(&self, row: &RowLayout, heading_height: f32) -> ((f32, f32), f32) {
        let (ink_top, ink_bottom) = extent(row, true);
        let (above, below) = if heading_height > 0. { (-self.top, self.ink_bottom) } else { (0., 0.) };
        let clearance = above.max(-heading_height - ink_top);
        let minimum = (heading_height + (row.height + row.edge).max(ink_bottom)).max(below);
        ((minimum, clearance), below)
    }
}

pub(super) struct Flow<'a> {
    source: &'a Table,
    layout: &'a TableLayout,
    begins: usize,
    content_top: f32,
    wrap: bool,
    header: Headings,
    keep: Vec<(usize, f32)>,
    remaining: f64,
}

impl<'a> Flow<'a> {
    pub(super) fn new(source: &'a Table, layout: &'a TableLayout, block: usize, top: f32, wrap: bool) -> Self {
        let header = Headings::collect(layout);
        let mut keep = vec![(0, 0.); layout.rows.len()];
        let length = keep.len();
        for (index, row) in layout.rows.iter().enumerate().rev() {
            keep[index] = if index >= header.count && index + 1 < length && row_keeps_next(row) {
                let (end, height) = keep[index + 1];
                (end, height + row.height)
            } else {
                (index, 0.)
            };
        }
        let remaining = layout.rows.iter().map(|r| f64::from(r.height)).sum();
        Self { source, layout, begins: block, content_top: top, wrap, header, keep, remaining }
    }

    fn height(&self, changed_by: f64) -> f32 {
        (self.remaining + changed_by) as f32 + self.layout.rows.last().map_or(0., |r| r.edge)
    }

    fn short_for_minimum(&self, index: usize, room: f32) -> bool {
        self.source.rows.get(index).and_then(minimum_height).is_some_and(|h| h > room + 0.01)
    }

    fn defers_group(&self, doc: &Document, row: usize, room: f32, height: f32, obstacle: bool) -> bool {
        if row.checked_sub(1).and_then(|i| self.keep.get(i)).is_some_and(|&(last, _)| last >= row) {
            return false;
        }
        let Some(&(last, used)) = self.keep.get(row) else { return false };
        if last == row || used > height + 0.01 {
            return false;
        }
        self.source
            .rows
            .get(last)
            .zip(self.layout.rows.get(last))
            .is_some_and(|(source, target)| !start_row(doc, source, target, room - used, height, obstacle))
    }

    fn first_band(&self, ctx: &mut Ctx, page: &mut PageBuilder) -> (f32, f32) {
        if self.wrap {
            let row = self.layout.rows.first().map_or((0., 0.), |r| (r.height + r.edge, -extent(r, true).0));
            if let Some(found) = bands::locate(ctx, page, (self.layout, self.begins), self.height(0.), row, (page.y, None), true) {
                page.y = found.top;
                return (found.x, found.bottom);
            }
        }
        let left = page.col_x() + self.layout.x;
        page.y = below(&body_wraps(ctx, page), page.y, left, left + self.layout.width);
        (left, f32::INFINITY)
    }

    fn resume(
        &self,
        ctx: &mut Ctx,
        page: &PageBuilder,
        band: (f32, f32),
        cell: (usize, &RowLayout),
        height: f32,
        headers: f32,
    ) -> Option<bands::Fit> {
        let (x, obstruction) = band;
        if obstruction >= page.bottom {
            return None;
        }
        let (index, row) = cell;
        let (min, header_ink) = self.header.bounds(row, headers);
        let top = obstruction.max(page.y);
        let fit = bands::locate(ctx, page, (self.layout, self.begins), (height + headers).max(min.0), min, (top, Some(x)), false)?;
        let room = page.bottom.min(fit.bottom) - fit.top - headers;
        let available = page.bottom - page.top - headers;
        let source = self.source.rows.get(index)?;
        (header_ink <= headers + room + 0.01 && start_row(ctx.doc, source, row, room, available, true)).then_some(fit)
    }

    fn advance(&self, ctx: &mut Ctx, page: &mut PageBuilder, cell: (usize, &RowLayout), height: f32, headers: f32) -> (f32, f32) {
        let (index, row) = cell;
        let (min, ink) = self.header.bounds(row, headers);
        let attempts = page.column_count().max(1);
        for n in 0..=attempts {
            page.advance(self.begins, self.content_top);
            let plain_top = page.y;
            let mut band = (page.col_x() + self.layout.x, f32::INFINITY);
            if self.wrap
                && let Some(fit) = bands::locate(ctx, page, (self.layout, self.begins), (height + headers).max(min.0), min, (plain_top, None), false)
            {
                page.y = fit.top;
                band = (fit.x, fit.bottom);
            }
            if n == attempts || (band.1 >= page.bottom && page.y <= plain_top) {
                return band;
            }
            let room = page.bottom.min(band.1) - page.y - headers;
            let full = page.bottom - plain_top - headers;
            let good = self.source.rows.get(index).is_some_and(|source| start_row(ctx.doc, source, row, room, full, true));
            if ink <= headers + room + 0.01 && good && !self.defers_group(ctx.doc, index, room, full, true) {
                return band;
            }
        }
        (page.col_x() + self.layout.x, f32::INFINITY)
    }

    fn align(&self, ctx: &mut Ctx, index: usize, room: f32) -> Option<RowLayout> {
        self.layout.align_row_in(ctx, self.source, &[self.begins as u32], index, room.max(0.))
    }

    fn move_headings(&self, ctx: &mut Ctx, page: &mut PageBuilder, band: &mut (f32, f32)) {
        let head = &self.header;
        let index = head.count;
        if index == 0 || ctx.doc.settings.effective_compat_mode() < COMPAT_MODE_CURRENT || page.at_top() && band.1 >= page.bottom {
            return;
        }
        let Some(row) = self.layout.rows.get(index) else { return };
        let obstacle = band.1 < page.bottom;
        let room = page.bottom.min(band.1) - page.y - head.size;
        let splittable = self.source.rows.get(index).is_some_and(|source| can_split(source, row.cant_split));
        let adjusted = obstacle.then(|| self.align(ctx, index, room)).flatten();
        let crosses_obstacle = obstacle && extent(adjusted.as_ref().unwrap_or(row), false).1 > room + 0.01;
        let whole = row.height + row.edge <= room + 0.01;
        let can_begin = || {
            splittable
                && !self.short_for_minimum(index, room)
                && table::split_row_keeping_cells(row, NestedBands::new(ctx.doc, row).cut(row, room)).is_some()
        };
        let keeps_next = whole && !page.web && self.defers_group(ctx.doc, index, room, page.bottom - self.content_top - head.size, obstacle);
        if !crosses_obstacle && !keeps_next && (whole || can_begin()) {
            return;
        }
        let height = self.height(0.) - head.size;
        let proposed = self.resume(ctx, page, *band, (index, row), height, head.size).filter(|place| {
            let room = page.bottom.min(place.bottom) - place.top - head.size;
            !self.defers_group(ctx.doc, index, room, page.bottom - self.content_top - head.size, true)
        });
        if let Some(found) = proposed {
            page.y = found.top;
            band.1 = found.bottom;
        } else {
            *band = self.advance(ctx, page, (index, row), height, head.size);
        }
    }

    fn merge_space(&self, doc: &Document, page: &PageBuilder, from: usize, room: f32, obstacle: bool) -> f32 {
        let mut painted = 0.;
        let height = page.bottom - self.content_top - self.header.size;
        for (index, row) in self.layout.rows.iter().enumerate().skip(from) {
            let remainder = room - painted;
            if painted + row.height + row.edge > room + 0.01 {
                let starts = self.source.rows.get(index).is_some_and(|source| start_row(doc, source, row, remainder, height, obstacle));
                return if !starts && painted > 0. { painted } else { room };
            }
            if painted > 0.
                && ((!page.web && self.defers_group(doc, index, remainder, height, obstacle))
                    || (obstacle && painted + extent(row, true).1 > room + 0.01))
            {
                return painted;
            }
            painted += row.height;
        }
        room
    }

    pub(super) fn run(mut self, ctx: &mut Ctx, page: &mut PageBuilder) {
        let mut band = self.first_band(ctx, page);
        self.move_headings(ctx, page, &mut band);
        let follows_empty = page.at_top();
        let mut painter = FragmentPaint::default();
        for (index, original) in self.layout.rows.iter().enumerate() {
            self.paint_row(ctx, page, &mut band, &mut painter, (index, original), follows_empty);
            self.remaining -= f64::from(original.height);
        }
    }

    fn paint_row(
        &self,
        ctx: &mut Ctx,
        page: &mut PageBuilder,
        band: &mut (f32, f32),
        painter: &mut FragmentPaint,
        (index, original): (usize, &RowLayout),
        top_of_table: bool,
    ) {
        let headings = &self.header;
        let source = self.source.rows.get(index);
        let body = index >= headings.count;
        let normal_split = body && source.is_some_and(|r| can_split(r, original.cant_split));
        let split_oversized = body && original.cant_split && source.is_some_and(|r| !fixed(r));
        let under_first_headers = index == headings.count && top_of_table;
        enum RowFragment {
            Entire { alignment: Option<RowLayout> },
            Remainder(RowLayout),
        }

        impl RowFragment {
            fn current<'a>(&'a self, original: &'a RowLayout) -> &'a RowLayout {
                match self {
                    Self::Entire { alignment } => alignment.as_ref().unwrap_or(original),
                    Self::Remainder(row) => row,
                }
            }
        }

        enum Region {
            Existing,
            Fresh,
        }

        let mut fragment = RowFragment::Entire { alignment: None };
        let mut region = Region::Existing;
        for _ in 0..1000 {
            let bottom = page.bottom.min(band.1);
            let obstacle = bottom < page.bottom;
            let room = bottom - page.y;
            if let RowFragment::Entire { alignment } = &mut fragment
                && self.layout.has_adjustable_merge(index)
            {
                let available = self.merge_space(ctx.doc, page, index, room.max(0.), obstacle);
                *alignment = self.align(ctx, index, available);
            }
            let entire = matches!(fragment, RowFragment::Entire { .. });
            let fresh = matches!(region, Region::Fresh);
            let current = fragment.current(original);
            let full_height = page.bottom - self.content_top - headings.size;
            let overhang = obstacle && page.y + extent(current, false).1 > bottom + 0.01;
            let keep = !page.web
                && entire
                && (obstacle || !page.at_top() && !fresh)
                && page.y + current.height <= bottom + 0.01
                && self.defers_group(ctx.doc, index, room, full_height, obstacle);
            if !keep && !overhang && page.y + current.height + current.edge <= bottom + 0.01 {
                break;
            }
            let starts_here = entire && (obstacle || !page.at_top() && !fresh && !under_first_headers);
            let blocked = (starts_here && self.short_for_minimum(index, room)) || keep || overhang;
            let oversized = split_oversized && !starts_here && current.height > room + 0.01;
            let pair = (!blocked && (normal_split || oversized))
                .then(|| {
                    let limit = NestedBands::new(ctx.doc, current).cut(current, room);
                    if starts_here {
                        table::split_row_keeping_cells(current, limit)
                    } else {
                        table::split_row(current, limit).or_else(|| table::split_row(current, room))
                    }
                })
                .flatten();
            if let Some((front, rest)) = pair {
                painter.place(page, *band, &front, true);
                table_notes(ctx, page, &front.items);
                fragment = RowFragment::Remainder(rest);
            } else if !obstacle && (page.at_top() || fresh) {
                break;
            }
            let next = match &fragment {
                RowFragment::Entire { .. } => original,
                RowFragment::Remainder(rest) => rest,
            };
            let todo = self.height(f64::from(next.height) - f64::from(original.height));
            let next_band = self.resume(ctx, page, *band, (index, next), todo, 0.).filter(|found| {
                matches!(fragment, RowFragment::Remainder(_))
                    || !self.defers_group(ctx.doc, index, page.bottom.min(found.bottom) - found.top, full_height, true)
            });
            painter.close(page);
            if let Some(found) = next_band {
                page.y = found.top;
                band.1 = found.bottom;
                region = Region::Existing;
            } else {
                let repeat = body && ctx.header_repeats.saturating_add(headings.cost) <= headings.budget;
                *band = self.advance(ctx, page, (index, next), todo, if repeat { headings.size } else { 0. });
                if repeat {
                    ctx.header_repeats = ctx.header_repeats.saturating_add(headings.cost);
                    for heading in self.layout.rows.iter().take(headings.count) {
                        painter.place(page, *band, heading, false);
                    }
                }
                region = Region::Fresh;
            }
        }
        let last = fragment.current(original);
        painter.place(page, *band, last, true);
        table_notes(ctx, page, &last.items);
    }
}

fn row_keeps_next(row: &RowLayout) -> bool {
    let Some(content) = row.cells.first().and_then(|cell| row.items.get(cell.items.clone())) else { return false };
    let top_level = content
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { story, table, .. } => Some((table.0.len() + 3, *story)),
            _ => None,
        })
        .min_by_key(|&(depth, _)| depth);
    let Some((length, owner)) = top_level else { return false };
    content
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, story, path, .. } if path.0.len() == length && *story == owner && path.0.last() == Some(&0) => {
                Some(para.rp.keep_next)
            }
            _ => None,
        })
        .unwrap_or(false)
}
