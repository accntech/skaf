//! Choose a legal row break using borrowed cell contents, then paint its two fragments.
use super::*;
use std::collections::HashSet;

const EPS: f32 = 0.01;
type RowPair = (RowLayout, RowLayout);

pub fn split_row(row: &RowLayout, cut: f32) -> Option<RowPair> {
    fragment(row, cut, false)
}

pub fn split_row_keeping_cells(row: &RowLayout, cut: f32) -> Option<RowPair> {
    fragment(row, cut, true)
}

fn bounds_key(r: &Rect) -> [u32; 4] {
    [r.x, r.y, r.w, r.h].map(|v| if v == 0. { 0 } else { v.to_bits() })
}

struct Break<'a> {
    row: &'a RowLayout,
    cut: f32,
    limit: f32,
    backgrounds: HashSet<[u32; 4]>,
    depth: Option<usize>,
}

impl Break<'_> {
    fn fits(&self, bottom: f32) -> bool {
        bottom <= self.limit + EPS
    }

    fn picture_background(&self, item: &Placed) -> bool {
        matches!(item, Placed::Clip { rect, .. } if self.backgrounds.contains(&bounds_key(rect)))
    }
}

struct CellBreak<'a> {
    format: &'a CellPart,
    items: &'a [Placed],
    lines: Vec<usize>,
    offset: f32,
    end: Option<f32>,
    alignment: Option<&'a CellAlign>,
    first_overflow: Option<f32>,
    kept: bool,
    crossed: bool,
}

impl CellBreak<'_> {
    fn offset_at(&self, i: usize) -> f32 {
        if self.format.content.contains(&self.format.items.start.saturating_add(i)) { self.offset } else { 0. }
    }

    fn text<'item>(&self, i: usize, item: &'item Placed) -> Option<PlacedText<'item>> {
        let Placed::Lines { para, l0, l1, y, turn, .. } = item else { return None };
        if turn.is_turned() {
            return None;
        }
        Some(PlacedText { para, start: *l0, stop: *l1, y: *y + self.offset_at(i) })
    }

    fn kept_bottom(&self, page: &Break<'_>) -> Option<f32> {
        let mut max_bottom: Option<f32> = None;
        for (i, (item, &line)) in self.items.iter().zip(&self.lines).enumerate() {
            let adjusted = self.offset_at(i);
            let height = if let Some(rect) = item.turned_bounds() {
                Some(rect.bottom() + adjusted)
            } else if let Some(text) = self.text(i, item) {
                if line <= text.start {
                    None
                } else if line == text.para.lines.len() && self.end.is_some_and(|end| mark_after(text, line - 1, end)) {
                    self.end
                } else {
                    text.bottom(line).filter(|&bottom| page.fits(bottom)).map(|bottom| {
                        if line == text.para.lines.len() {
                            (bottom + text.para.rp.space_after).min(self.end.unwrap_or(f32::MAX).max(bottom)).min(page.limit)
                        } else {
                            bottom
                        }
                    })
                }
            } else {
                match item {
                    Placed::Image { rect, .. }
                    | Placed::Shape { rect, .. }
                    | Placed::PageArt { rect, .. }
                    | Placed::Graphic { rect, .. }
                    | Placed::Clip { rect, .. } => Some(rect.bottom() + adjusted),
                    _ => None,
                }
            };
            if let Some(height) = height.filter(|&height| page.fits(height)) {
                max_bottom = Some(max_bottom.map_or(height, |previous| previous.max(height)));
            }
        }
        max_bottom
    }

    fn classify(&mut self, page: &Break<'_>) {
        let mut kept = false;
        let mut crossing = false;
        let mut first: Option<f32> = None;
        let mut move_from = |first: &mut Option<f32>, top: f32, bottom: f32| {
            *first = Some(first.map_or(top, |previous| previous.min(top)));
            crossing |= top < page.limit - EPS && bottom > page.limit + EPS;
        };
        for (i, (item, &line)) in self.items.iter().zip(&self.lines).enumerate() {
            if page.picture_background(item) {
                continue;
            }
            let adjustment = self.offset_at(i);
            let rect = item.turned_bounds().or(match item {
                Placed::Image { rect, .. } | Placed::Shape { rect, .. } | Placed::Graphic { rect, .. } | Placed::Clip { rect, .. } => Some(*rect),
                _ => None,
            });
            if let Some(rect) = rect {
                let end = rect.bottom() + adjustment;
                if page.fits(end) {
                    kept = true;
                } else {
                    move_from(&mut first, rect.y + adjustment, end);
                }
                continue;
            }
            if let Some(text) = self.text(i, item) {
                kept |= line > text.start;
                if line < text.stop {
                    let (top, bottom) = text.para.lines.get(line).map_or((text.y, text.y), |entry| {
                        let top = text.y + entry.top - text.baseline();
                        (top, top + entry.height)
                    });
                    move_from(&mut first, top, bottom);
                }
            } else if let Placed::Cell { rect, table, .. } = item
                && Some(table.0.len()) > page.depth
                && rect.y + adjustment < page.cut
                && rect.bottom() + adjustment > page.cut + EPS
                && first.is_none_or(|prev| prev > page.cut)
            {
                // A nested row resumes at the cut without clipping its ink.
                first = Some(page.cut);
            }
        }
        self.first_overflow = first;
        self.kept = kept;
        self.crossed = crossing;
    }
}

#[derive(Clone, Copy)]
struct PlacedText<'a> {
    para: &'a ParaLayout,
    start: usize,
    stop: usize,
    y: f32,
}

impl PlacedText<'_> {
    fn baseline(self) -> f32 {
        self.para.lines.get(self.start).map_or(0., |line| line.top)
    }

    fn bottom(self, stop: usize) -> Option<f32> {
        crate::item_bottom(self.y, self.para, self.start, stop)
    }

    fn split(self, limit: f32, end: Option<f32>, first: bool) -> usize {
        let lines = self.para.lines.len();
        let mut cut = self.start;
        for index in self.start..self.stop {
            let Some(mut bottom) = self.bottom(index + 1) else { break };
            if let Some(end) = end {
                if mark_after(self, index, end) {
                    bottom = end;
                } else if index + 1 == lines {
                    bottom = bottom.max(end);
                }
            }
            if bottom > limit + EPS {
                break;
            }
            cut += 1;
        }
        if !self.para.rp.widow_control || cut == self.start || cut == self.stop {
            return cut;
        }
        if lines == cut + 1 {
            let candidate = cut - 1;
            if !first || candidate > self.start && (self.start > 0 || candidate > 1) {
                cut = candidate;
            }
        }
        if self.start == 0 && cut == 1 && !first { 0 } else { cut }
    }
}

fn mark_after(text: PlacedText<'_>, index: usize, end: f32) -> bool {
    crate::boxes::mark_alone(text.para, index)
        && text.para.lines.get(index).zip(text.para.lines.get(text.start)).is_some_and(|(line, first)| text.y + line.top - first.top >= end - EPS)
}

fn plan_cell<'a>(page: &Break<'a>, cell: &'a CellPart, strict: bool) -> Option<CellBreak<'a>> {
    let items = page.row.items.get(cell.items.clone()).unwrap_or_default();
    let offset = cell.align.as_ref().map_or(0., |alignment| -alignment.dy);
    let end = cell.end.map(|position| position + offset);
    let alignment = cell.align.as_ref().filter(|_| end.is_some_and(|height| page.fits(height)));
    let mut plan = CellBreak {
        format: cell,
        items,
        lines: Vec::with_capacity(items.len()),
        offset,
        end,
        alignment,
        first_overflow: None,
        kept: false,
        crossed: false,
    };
    let mut bottommost = f32::MIN;
    let mut topmost = f32::MAX;
    for (i, item) in items.iter().enumerate() {
        if let Some(text) = plan.text(i, item) {
            if let Some(bottom) = text.bottom(text.stop) {
                bottommost = bottommost.max(bottom);
            }
            topmost = topmost.min(text.y);
        } else if !page.picture_background(item)
            && let Some(boxed) = item.turned_bounds()
        {
            topmost = topmost.min(boxed.y + plan.offset_at(i));
        }
    }
    let mut first_para = true;
    for (i, item) in items.iter().enumerate() {
        let keep = if let Some(text) = plan.text(i, item) {
            let floor = end.filter(|_| text.stop == text.para.lines.len() && text.bottom(text.stop).is_some_and(|b| b >= bottommost - EPS));
            let split = text.split(page.limit, floor, !strict && text.y <= topmost + EPS);
            // A cell whose first paragraph is held back by widow control moves with the row.
            if first_para
                && split == text.start
                && text.para.rp.widow_control
                && text.stop.saturating_sub(text.start) > 1
                && text.bottom(text.stop).is_some_and(|b| !page.fits(b))
                && text.para.lines.get(text.start).is_some_and(|line| page.fits(text.y + line.height))
            {
                return None;
            }
            first_para = false;
            split
        } else {
            0
        };
        plan.lines.push(keep);
    }
    Some(plan)
}

fn fragment(row: &RowLayout, cut: f32, strict: bool) -> Option<RowPair> {
    if !row.height.is_finite() || !(0. < cut && cut < row.height) {
        return None;
    }
    let mut page = Break { row, cut, limit: cut - row.bottom.clamp(0., cut), backgrounds: HashSet::new(), depth: None };
    for item in &row.items {
        if let Placed::Cell { rect, covered, table, .. } = item {
            page.depth = Some(page.depth.map_or(table.0.len(), |min| min.min(table.0.len())));
            if !covered && [rect.x, rect.y, rect.w, rect.h].iter().all(|value| !value.is_nan()) {
                page.backgrounds.insert(bounds_key(rect));
            }
        }
    }
    let mut plans = row.cells.iter().map(|cell| plan_cell(&page, cell, strict)).collect::<Option<Vec<_>>>()?;
    if plans.iter().any(|plan| plan.alignment.is_some()) {
        let part_height = plans
            .iter()
            .filter(|p| p.alignment.is_none())
            .filter_map(|p| p.kept_bottom(&page))
            .max_by(f32::total_cmp)
            .map_or(cut, |height| height + row.bottom);
        for plan in &mut plans {
            if let (Some(align), Some(end)) = (plan.alignment, plan.end) {
                let down = valign_offset(align.valign, part_height, align.height).min((page.limit - end).max(0.));
                plan.offset += down;
                plan.end = Some(end + down);
            }
        }
    }
    for plan in &mut plans {
        plan.classify(&page);
        if strict && !plan.kept && plan.crossed {
            return None;
        }
    }
    if !plans.iter().any(|plan| plan.kept) {
        return None;
    }
    let first_move = plans.iter().filter_map(|plan| plan.first_overflow).min_by(f32::total_cmp)?;
    let shift = |plan: &CellBreak<'_>| (plan.first_overflow.unwrap_or(first_move) - plan.format.top).max(0.);
    let mut tallest = 4.0f32;
    let mut need = row.height - cut;
    for plan in &plans {
        let offset = shift(plan);
        tallest = tallest.max(row.height - offset);
        if plan.first_overflow.is_some() {
            need = need.max(plan.end.map_or(row.height, |value| value + row.bottom) - offset);
        }
    }
    let continuation_height = need.clamp(4., tallest);
    let mut output = Painter { page: &page, continuation_height, top: Vec::new(), tail: Vec::new(), cells: Vec::with_capacity(plans.len()) };
    for plan in &plans {
        output.paint_cell(plan, shift(plan));
    }
    Some(output.rows())
}

struct Painter<'a> {
    page: &'a Break<'a>,
    continuation_height: f32,
    top: Vec<Placed>,
    tail: Vec<Placed>,
    cells: Vec<CellPart>,
}

impl Painter<'_> {
    fn paint_cell(&mut self, plan: &CellBreak<'_>, shift: f32) {
        let start = self.tail.len();
        let source = &plan.format.content;
        let mut content = start..start;
        for (index, (item, &lines)) in plan.items.iter().zip(&plan.lines).enumerate() {
            let original = plan.format.items.start + index;
            if original == source.start {
                content.start = self.tail.len()
            }
            if original == source.end {
                content.end = self.tail.len()
            }
            self.paint_item(item, lines, plan.offset_at(index), shift);
        }
        if plan.format.items.end == source.start {
            content.start = self.tail.len();
        }
        if plan.format.items.end == source.end {
            content.end = self.tail.len();
        }
        self.cells.push(CellPart { top: plan.format.top, items: start..self.tail.len(), content, end: plan.end.map(|end| end - shift), align: None });
    }

    fn geometry_shift(&self, bottom: f32, shift: f32) -> f32 {
        if bottom >= self.page.row.height - EPS { self.rest() } else { shift }
    }

    fn rest(&self) -> f32 {
        (self.page.row.height - self.continuation_height).max(0.)
    }

    fn split_area(&self, rect: Rect, shift: f32) -> (Option<Rect>, Option<Rect>) {
        let cut = self.page.cut;
        let bottom = rect.bottom();
        let down = self.geometry_shift(bottom, shift);
        let above = (rect.y < cut).then(|| Rect::new(rect.x, rect.y, rect.w, (bottom.min(cut) - rect.y).max(0.)));
        let below = (bottom > cut).then(|| {
            let start = (rect.y - down).max(0.);
            Rect::new(rect.x, start, rect.w, (bottom - down - start).max(0.))
        });
        (above, below)
    }

    fn paint_item(&mut self, item: &Placed, lines: usize, adjust: f32, shift: f32) {
        let translated = |rect: Rect| Rect::new(rect.x, rect.y + adjust, rect.w, rect.h);
        if let Placed::Clip { rect, spin, items } = item
            && self.page.picture_background(item)
        {
            let actual = translated(*rect);
            let (above, below) = self.split_area(actual, shift);
            if let Some(rect) = above {
                self.top.push(Placed::Clip { rect, spin: *spin, items: items.iter().map(|part| moved(part, adjust)).collect() });
            }
            if let Some(rect) = below {
                let delta = adjust + rect.y - actual.y.max(self.page.cut);
                self.tail.push(Placed::Clip { rect, spin: *spin, items: items.iter().map(|part| moved(part, delta)).collect() });
            }
        } else if let Some(turn) = item.turned_bounds() {
            self.unsplittable(item, turn.bottom() + adjust, adjust, shift);
        } else {
            match item {
                Placed::Lines { story, path, para, l0, l1, x, y, turn } => {
                    let current_top = *y + adjust;
                    let line_item = |start, end, top| Placed::Lines {
                        story: *story,
                        path: path.clone(),
                        para: para.clone(),
                        l0: start,
                        l1: end,
                        x: *x,
                        y: top,
                        turn: *turn,
                    };
                    if lines > *l0 {
                        self.top.push(line_item(*l0, lines, current_top));
                    }
                    if lines < *l1 {
                        let y =
                            para.lines.get(lines).zip(para.lines.get(*l0)).map_or(current_top, |(line, first)| current_top + line.top - first.top);
                        self.tail.push(line_item(lines, *l1, y - shift));
                    }
                }
                Placed::Image { rect, .. }
                | Placed::Shape { rect, .. }
                | Placed::PageArt { rect, .. }
                | Placed::Graphic { rect, .. }
                | Placed::Clip { rect, .. }
                | Placed::Object { rect, .. } => {
                    self.unsplittable(item, rect.bottom() + adjust, adjust, shift);
                }
                Placed::Fill { rect, color } => {
                    let (a, b) = self.split_area(translated(*rect), shift);
                    let paint = |rect| Placed::Fill { rect, color: *color };
                    self.top.extend(a.map(paint));
                    self.tail.extend(b.map(paint));
                }
                Placed::Cell { rect, covered, table, row, cell, story, clip } => {
                    let (a, b) = self.split_area(translated(*rect), shift);
                    let paint =
                        |rect| Placed::Cell { rect, covered: *covered, table: table.clone(), row: *row, cell: *cell, story: *story, clip: *clip };
                    self.top.extend(a.map(paint));
                    self.tail.extend(b.map(paint));
                }
                Placed::Rule { x0, y0, x1, y1, border } => self.border((*x0, *y0 + adjust), (*x1, *y1 + adjust), *border, shift),
                Placed::PageRule { y0, y1, .. } => self.unsplittable(item, y0.max(*y1) + adjust, adjust, shift),
            }
        }
    }

    fn unsplittable(&mut self, item: &Placed, bottom: f32, adjust: f32, shift: f32) {
        if self.page.fits(bottom) {
            self.top.push(moved(item, adjust));
        } else {
            self.tail.push(moved(item, adjust - shift));
        }
    }

    fn border(&mut self, a: (f32, f32), b: (f32, f32), pen: Border, shift: f32) {
        let cut = self.page.cut;
        let draw = |(x0, y0), (x1, y1)| Placed::Rule { x0, y0, x1, y1, border: pen };
        let horizontal = |y| draw((a.0, y), (b.0, y));
        if (a.1 - b.1).abs() < EPS {
            if a.1 <= EPS {
                self.top.push(draw(a, b));
                self.tail.push(horizontal(0.));
            } else if a.1 >= self.page.row.height - EPS {
                self.top.push(horizontal(cut));
                self.tail.push(draw((a.0, a.1 - self.rest()), (b.0, b.1 - self.rest())));
            } else if a.1 <= cut {
                self.top.push(draw(a, b));
            } else {
                self.tail.push(draw((a.0, a.1 - shift), (b.0, b.1 - shift)));
            }
            return;
        }
        let (a, b) = if a.1 < b.1 { (a, b) } else { (b, a) };
        let x_at = |y| border_x_at(a.0, a.1, b.0, b.1, y);
        if a.1 < cut {
            let end = cut.min(b.1);
            self.top.push(draw(a, (x_at(end), end)));
        }
        if b.1 > cut {
            let offset = self.geometry_shift(b.1, shift);
            let start = a.1.max(offset);
            self.tail.push(draw((x_at(start), start - offset), (b.0, b.1 - offset)));
        }
    }

    fn rows(self) -> RowPair {
        let row = self.page.row;
        let cut = self.page.cut;
        let continuation_height = self.continuation_height;
        let close_at = |y| {
            row.merge.decoration[1]
                .iter()
                .map(|item| match item {
                    Placed::Rule { x0, x1, border, .. } => Placed::Rule { x0: *x0, y0: y, x1: *x1, y1: y, border: *border },
                    _ => item.clone(),
                })
                .collect()
        };
        let adjusted = row.merge.decoration[0].iter().map(|item| shortened_background(item, row.height - continuation_height)).collect();
        let make = |height, items, edge, cells, merge| RowLayout {
            height,
            cant_split: row.cant_split,
            header: row.header,
            items,
            bottom: row.bottom,
            edge,
            cells,
            merge,
        };
        (
            make(
                cut,
                self.top,
                0.,
                Vec::new(),
                MergeEdges { decoration: [row.merge.decoration[0].clone(), close_at(cut)], coverage: [row.merge.spans_at_split(), Vec::new()] },
            ),
            make(
                continuation_height,
                self.tail,
                row.edge,
                self.cells,
                MergeEdges {
                    decoration: [adjusted, close_at(continuation_height)],
                    coverage: [row.merge.coverage[0].clone(), row.merge.coverage[1].clone()],
                },
            ),
        )
    }
}

fn moved(item: &Placed, dy: f32) -> Placed {
    let mut copy = item.clone();
    if dy != 0. {
        copy.translate(0., dy);
    }
    copy
}

fn shortened_background(item: &Placed, difference: f32) -> Placed {
    let mut fragment = item.clone();
    match &mut fragment {
        Placed::Clip { rect, items, .. } => {
            let original = *rect;
            rect.h -= difference;
            if let [Placed::Image { rect: image, .. }] = items.as_mut_slice()
                && *image == original
            {
                *image = *rect;
            } else {
                items.retain(|part| !matches!(part, Placed::Image { rect: image, .. } if !rect.intersects(image)));
            }
        }
        Placed::Fill { rect, .. } => rect.h -= difference,
        _ => {}
    }
    fragment
}
