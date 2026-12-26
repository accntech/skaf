//! Pagination of floats whose wrapping or anchor lines cross a page boundary.
use std::collections::HashSet;
use std::ops::Range;

use super::{
    Arc, Ctx, HashMap, PageBuilder, PageFrame, Paragraph, Rect, WrapArea, contains_wrap, drawing_wrap, drawn_size, exclusions_from, float_rect,
    floating, footer_table_wraps, left_out_objects, para, wrap_area,
};
use crate::{Anchor, Level, LineEnd, ParaLayout};

#[derive(Clone, Copy)]
pub(crate) struct FloatAnchor<'a> {
    pub p: &'a Paragraph,
    pub block: usize,
    pub y0: f32,
    pub before: f32,
    /// First exclusion to replace. Continuation lines reuse existing placements.
    pub replace_from: Option<usize>,
    pub label: &'a Option<(String, Level)>,
}

pub(crate) struct AnchoredFloat {
    pub(super) rect: Rect,
    pub(super) pushed_origin: Option<f32>,
}

impl AnchoredFloat {
    pub(crate) fn new(rect: Rect) -> Self {
        Self { rect, pushed_origin: None }
    }
}

type AnchorResult = (HashMap<usize, AnchoredFloat>, Arc<ParaLayout>, Vec<para::Exclusion>);

pub(crate) fn anchor_floats(
    ctx: &mut Ctx,
    page: &mut PageBuilder,
    request: FloatAnchor,
    forced: &[usize],
) -> (HashMap<usize, AnchoredFloat>, Arc<ParaLayout>, Vec<para::Exclusion>, Vec<usize>) {
    let original_eq_count = ctx.eq_count;
    let (positions, layout, relative) = place_and_wrap(ctx, page, request, forced);
    if request.replace_from.is_none() || page.web || request.p.objects.is_empty() {
        return (positions, layout, relative, forced.to_vec());
    }

    let remaining = page.column_count().saturating_sub(page.column_index() + 1);
    let end = |layout: &ParaLayout| {
        let top = request.y0 + layout.lines.first().map_or(0.0, |line| line.top.max(0.0));
        fitting(layout, 0, top, page.bottom, (remaining, page.top))
    };
    let available = end(&layout);
    let column = (page.bottom, page.top);
    let index = page.pages.len().saturating_sub(1);
    let seeded: HashSet<usize> = page
        .early
        .get(&index)
        .into_iter()
        .flatten()
        .take(page.seeded)
        .filter_map(|(block, object, _)| (*block == request.block).then_some(*object))
        .collect();
    let excluded = left_out_objects(ctx.doc, request.p, None, ctx.opts.show_hidden, ctx.hide_deleted);
    let mut late = late_floats(request.p, &layout, available);
    late.extend(forced);
    late.retain(|&object| !excluded(object) && !seeded.contains(&object));
    late.sort_unstable();
    late.dedup();
    if late == forced {
        return (positions, layout, relative, late);
    }

    ctx.eq_count = original_eq_count;
    let (positions, layout, relative) = place_and_wrap(ctx, page, request, &late);
    let top = request.y0 + layout.lines.first().map_or(0.0, |line| line.top.max(0.0));
    let available = fitting(&layout, 0, top, column.0, (remaining, column.1));
    let mapped = anchor_lines(request.p, &layout);
    let count = late.len();
    late.retain(|i| forced.binary_search(i).is_ok() || mapped.get(*i).copied().flatten().is_some_and(|line| line >= available));
    if late.len() == count {
        return (positions, layout, relative, late);
    }

    ctx.eq_count = original_eq_count;
    let (positions, layout, relative) = place_and_wrap(ctx, page, request, &late);
    (positions, layout, relative, late)
}

fn place_and_wrap(ctx: &mut Ctx, page: &mut PageBuilder, request: FloatAnchor, late: &[usize]) -> AnchorResult {
    ctx.fields.page = page.number;
    ctx.fields.page_format = page.page_format;
    let col = (page.col_x(), page.col_w());
    let mut positions = HashMap::new();
    let mut wrapping = Vec::new();
    if let Some(first) = request.replace_from.filter(|_| !page.web) {
        page.excl.truncate(first.max(page.seeded));
        if !request.p.objects.is_empty() {
            install_wraps(ctx, page, request, late, &mut positions, &mut wrapping);
        }
    }

    let footer = footer_table_wraps(ctx, page);
    let relative: Vec<_> = exclusions_from(footer.iter().chain(&page.excl), col.0, request.y0, request.before).collect();
    let layout = ctx.para_labelled(request.p, col.1, None, &relative, request.before, request.label.clone());
    if let Some(lead) = layout.lines.first().map(|line| line.top).filter(|offset| *offset > 0.0) {
        move_with_text(ctx, page, request, lead, &wrapping, &mut positions);
    }
    (positions, layout, relative)
}

fn install_wraps(
    ctx: &mut Ctx,
    page: &mut PageBuilder,
    request: FloatAnchor,
    late: &[usize],
    positions: &mut HashMap<usize, AnchoredFloat>,
    wrapping: &mut Vec<(usize, Option<(usize, f32)>)>,
) {
    let column = (page.col_x(), page.col_w());
    let page_index = page.pages.len().saturating_sub(1);
    let base = request.y0 - request.before;
    let earlier_text = base > page.top + 0.5 || page.column_index() > 0;
    let bounds = PageFrame::new(page.sect, page.number, ctx.mirror);
    let omitted = left_out_objects(ctx.doc, request.p, None, ctx.opts.show_hidden, ctx.hide_deleted);
    let seeds: HashMap<_, _> = page
        .early
        .get(&page_index)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, (block, object, area))| (*block == request.block).then_some((*object, (i, area))))
        .collect();
    for (index, object) in request.p.objects.iter().enumerate() {
        let Some((w, h, position)) = floating(object).filter(|_| !omitted(index)) else { continue };
        let key = (request.block, index);
        if late.binary_search(&index).is_ok() {
            ctx.floats_above.remove(&key);
            continue;
        }

        let (width, height) = drawn_size(ctx, Some(&bounds), object, w, h, position);
        let mut rect = float_rect(Some(bounds), column, base, width, height, position);
        let contour = ctx.wrap_outline(object, (rect.w, rect.h));
        let placement = drawing_wrap(ctx.doc, position);
        let make_wrap = |rect| wrap_area(rect, &placement, contour.as_deref().map(Vec::as_slice));
        let seed = seeds.get(&index).copied();
        let mut area = make_wrap(rect);
        if page.settle
            && earlier_text
            && let Some(unsettled) = area.as_ref().filter(|area| area.0.y < base - 0.5)
        {
            let prior = seed.map(|(_, prior)| prior);
            if !prior.is_some_and(|prior| contains_wrap(prior, unsettled)) {
                let candidate = prior.and_then(|prior| {
                    let mut moved = rect;
                    moved.x += prior.0.x - unsettled.0.x;
                    moved.y += prior.0.y - unsettled.0.y;
                    let adjusted = make_wrap(moved)?;
                    contains_wrap(prior, &adjusted).then_some((moved, adjusted))
                });
                if let Some((moved, adjusted)) = candidate {
                    (rect, area) = (moved, Some(adjusted));
                } else {
                    rect.y += base - unsettled.0.y;
                    area = make_wrap(rect);
                }
            }
        }

        positions.insert(index, AnchoredFloat::new(rect));
        ctx.floats_above.insert(key, area.as_ref().filter(|area| earlier_text && area.0.y < base - 0.5).map(|area| (page_index, area.clone())));
        let slot = area.map(|area| {
            let bottom = area.0.bottom();
            let existing = seed.map(|(slot, _)| slot).filter(|&slot| slot < page.seeded);
            let index = if let Some(slot) = existing {
                if let Some(target) = page.excl.get_mut(slot) {
                    *target = area;
                }
                slot
            } else {
                let start = page.excl.len();
                page.excl.push(area);
                start
            };
            (index, bottom)
        });
        wrapping.push((index, slot));
    }
}

fn move_with_text(
    ctx: &mut Ctx,
    page: &mut PageBuilder,
    request: FloatAnchor,
    lead: f32,
    wrapping: &[(usize, Option<(usize, f32)>)],
    positions: &mut HashMap<usize, AnchoredFloat>,
) {
    let base = request.y0 - request.before;
    let limit = request.y0 + lead - 0.5;
    let anchor = base + lead;
    let column = (page.col_x(), page.col_w());
    let earlier = base > page.top + 0.5 || page.column_index() > 0;
    let page_index = page.pages.len().saturating_sub(1);
    let frame = PageFrame::new(page.sect, page.number, ctx.mirror);
    for &(index, area) in wrapping {
        let Some((_, _, placement)) = request.p.objects.get(index).and_then(floating) else { continue };
        let Some(object) = positions.get_mut(&index) else { continue };
        let old = object.rect;
        if !(placement.y < 0.0 && area.map_or(old.bottom(), |(_, bottom)| bottom) < limit) {
            continue;
        }
        let y = float_rect(Some(frame), column, anchor, old.w, old.h, placement).y;
        let change = y - old.y;
        if area.is_some_and(|(_, bottom)| bottom + change > limit) {
            continue;
        }
        object.rect.y = y;
        object.pushed_origin = match placement.v_rel {
            Anchor::Page | Anchor::Margin | Anchor::TopMargin | Anchor::BottomMargin | Anchor::InsideMargin | Anchor::OutsideMargin => None,
            _ => Some(anchor),
        };
        if let Some((slot, _)) = area
            && let Some(updated) = page.excl.get_mut(slot)
        {
            updated.0.y += change;
            let above = (earlier && updated.0.y < base - 0.5).then(|| (page_index, updated.clone()));
            ctx.floats_above.insert((request.block, index), above);
        }
    }
}

pub(crate) fn fitting(layout: &ParaLayout, first: usize, top: f32, bottom: f32, (mut columns, column_top): (usize, f32)) -> usize {
    let fragment = layout.lines.get(first..).unwrap_or_default();
    let mut end = first;
    let mut next_column = true;
    let mut shift = fragment.first().map_or(0.0, |line| top - line.top);
    for line in fragment {
        if next_column {
            next_column = false;
        } else if shift + line.top + line.height > bottom + 0.01 {
            if columns == 0 {
                break;
            }
            columns -= 1;
            shift = column_top - line.top;
        }
        end += 1;
        match line.end {
            LineEnd::PageBreak => break,
            LineEnd::ColumnBreak if columns == 0 => break,
            LineEnd::ColumnBreak => {
                columns -= 1;
                next_column = true;
                if let Some(next) = layout.lines.get(end) {
                    shift = column_top - next.top;
                }
            }
            _ => {}
        }
    }
    end
}

fn anchor_lines(p: &Paragraph, layout: &ParaLayout) -> Vec<Option<usize>> {
    let mut result = vec![None; p.objects.len()];
    let mut page_boundary = false;
    for (row, line) in layout.lines.iter().enumerate() {
        let clusters = layout.clusters.get(line.c0..line.c1).unwrap_or_default();
        let has_anchor = clusters.iter().any(|cluster| matches!(cluster.kind, para::ClKind::Object(_)));
        if has_anchor {
            let index = if page_boundary
                && !clusters.iter().any(para::takes_room)
                && !layout
                    .lines
                    .iter()
                    .skip(row + 1)
                    .take_while(|line| line.beside)
                    .any(|other| layout.clusters.get(other.c0..other.c1).is_some_and(|span| span.iter().any(para::takes_room)))
            {
                row - 1
            } else {
                row
            };
            for cluster in clusters {
                if let para::ClKind::Object(object) = cluster.kind
                    && let Some(slot) = result.get_mut(object)
                {
                    slot.get_or_insert(index);
                }
            }
        }
        page_boundary = matches!(line.end, LineEnd::PageBreak | LineEnd::ColumnBreak);
    }
    result
}

pub(crate) fn late_floats(paragraph: &Paragraph, layout: &ParaLayout, fit: usize) -> Vec<usize> {
    if fit >= layout.lines.len() || paragraph.objects.is_empty() {
        return Vec::new();
    }
    anchor_lines(paragraph, layout)
        .into_iter()
        .zip(&paragraph.objects)
        .enumerate()
        .filter_map(|(i, (anchor, object))| (anchor.is_some_and(|line| line >= fit) && floating(object).is_some()).then_some(i))
        .collect()
}

#[derive(Clone, Copy)]
pub(crate) struct LatePlace {
    pub(super) rect: Rect,
    pub(super) top: f32,
    spot: (usize, usize),
    drawn: bool,
    area: Option<Rect>,
}

type Piece = (usize, usize);

pub(crate) struct LateFloats {
    pub(crate) placed: HashMap<usize, Option<LatePlace>>,
    pub(crate) piece: Piece,
    lines: Option<(Arc<ParaLayout>, Vec<Option<usize>>)>,
    held: HashSet<(Piece, usize)>,
    kept: HashSet<(Piece, usize)>,
}

impl LateFloats {
    pub(crate) fn new(indices: &[usize]) -> Self {
        Self { placed: indices.iter().map(|&index| (index, None)).collect(), piece: (0, 0), lines: None, held: HashSet::new(), kept: HashSet::new() }
    }

    pub(crate) fn refresh(&mut self, paragraph: &Paragraph, layout: &Arc<ParaLayout>) {
        if self.lines.as_ref().is_none_or(|(prior, _)| !Arc::ptr_eq(prior, layout)) {
            self.lines = Some((Arc::clone(layout), anchor_lines(paragraph, layout)));
        }
    }

    pub(crate) fn anchor(&self, index: usize) -> Option<usize> {
        self.lines.as_ref()?.1.get(index).copied().flatten()
    }

    pub(crate) fn release(&mut self, paragraph: &Paragraph, layout: &Arc<ParaLayout>, end: usize, exclusions: &mut Vec<WrapArea>) -> bool {
        self.refresh(paragraph, layout);
        let mapping = self.lines.as_ref().map_or(&[][..], |(_, lines)| lines.as_slice());
        let mut released = false;
        for (&index, state) in &mut self.placed {
            let Some(place) = *state else { continue };
            let anchor = mapping.get(index).copied().flatten();
            if place.drawn || place.spot != self.piece || self.kept.contains(&(self.piece, index)) || anchor.is_none_or(|line| line < end) {
                continue;
            }
            if let Some(bounds) = place.area
                && let Some(area) = exclusions.iter().rposition(|area| area.0 == bounds)
            {
                exclusions.remove(area);
            }
            *state = None;
            self.held.insert((self.piece, index));
            released = true;
        }
        released
    }

    pub(crate) fn keep_back(&mut self, paragraph: &Paragraph, layout: &Arc<ParaLayout>, range: Range<usize>) -> bool {
        self.refresh(paragraph, layout);
        let mapping = self.lines.as_ref().map_or(&[][..], |(_, lines)| lines.as_slice());
        let count = self.kept.len();
        self.held.retain(|&(piece, index)| {
            let include = piece == self.piece && mapping.get(index).copied().flatten().is_some_and(|line| range.contains(&line));
            if include {
                self.kept.insert((piece, index));
            }
            !include
        });
        self.kept.len() != count
    }

    pub(crate) fn due(&mut self, paragraph: &Paragraph, layout: &Arc<ParaLayout>, range: Range<usize>) -> Vec<usize> {
        self.refresh(paragraph, layout);
        let mut result = Vec::new();
        for (&index, state) in &self.placed {
            if state.is_none_or(|place| place.spot != self.piece && !place.drawn)
                && !self.held.contains(&(self.piece, index))
                && self.anchor(index).is_some_and(|line| range.contains(&line))
            {
                result.push(index);
            }
        }
        result.sort_unstable();
        result
    }

    pub(super) fn here(&self, index: usize) -> Option<LatePlace> {
        self.placed.get(&index).copied().flatten().filter(|place| place.spot == self.piece && !place.drawn)
    }

    pub(super) fn lines_here(&self) -> impl Iterator<Item = usize> + '_ {
        self.placed
            .keys()
            .filter_map(move |&index| {
                self.here(index)?;
                self.anchor(index)
            })
            .flat_map(|line| [line, line.saturating_add(1)])
    }

    pub(crate) fn drew(&mut self) {
        for place in self.placed.values_mut().flatten() {
            if place.spot == self.piece {
                place.drawn = true;
            }
        }
    }
}

pub(crate) fn place_late(ctx: &mut Ctx, page: &mut PageBuilder, paragraph: &Paragraph, index: usize, top: f32, late: &mut LateFloats) {
    let Some(object) = paragraph.objects.get(index) else { return };
    let Some((w, h, placement)) = floating(object) else { return };
    let frame = PageFrame::new(page.sect, page.number, ctx.mirror);
    let (w, h) = drawn_size(ctx, Some(&frame), object, w, h, placement);
    let rect = float_rect(Some(frame), (page.col_x(), page.col_w()), top, w, h, placement);
    let contour = ctx.wrap_outline(object, (rect.w, rect.h));
    let placement = drawing_wrap(ctx.doc, placement);
    let area = if let Some(area) = wrap_area(rect, &placement, contour.as_deref().map(Vec::as_slice)) {
        let bounds = area.0;
        page.excl.push(area);
        Some(bounds)
    } else {
        None
    };
    late.placed.insert(index, Some(LatePlace { rect, top, spot: (page.pages.len(), page.column_index()), drawn: false, area }));
}
