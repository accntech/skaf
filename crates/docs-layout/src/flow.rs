//! Place body paragraphs into page columns.
use super::boxes::{BoxInput, Edges, Joint, frame_float, joined, layout_box, natural_width, push_para};
use super::floats::{
    AnchoredFloat, AreaKind, FloatAnchor, LateFloats, ObjFrame, ObjectPlacement, WrapArea, anchor_floats, body_wraps, continued_exclusions,
    drawing_wrap, drawn_size, fitting, float_rect, floating, late_floats, left_out_objects, place_late, place_objects, rel_exclusions, wrap_area,
};
use super::notes::{DECOR_STORY, NoteBox, para_notes};
use super::page::{FrameColumn, PageBuilder, PageFrame, item_bottom};
use super::{
    Arc, Block, Document, HashMap, Level, LineEnd, Page, ParaLayout, Paragraph, Path, Placed, Rect, StoryRef, TextDirection, ViewMode, WrapText,
    outline, para,
};
use crate::ctx::{Ctx, Joining};
use skaf_docs_model::{PartKind, resolve::ResolvedPara};

mod adornment;
mod body;
mod spacing;

use adornment::{Notes, place_frame};
use body::flow_body;
use spacing::{Rooms, drops_space_after};

pub(crate) fn place_para(ctx: &mut Ctx, page: &mut PageBuilder, paragraph: &Paragraph, index: usize, body_top: f32) {
    let block = BlockPlace { index, body_top };
    if place_frame(ctx, page, paragraph, block) {
        return;
    }

    let spot = location(page);
    let previous = page.joint.take().filter(|(at, line)| !page.web && *at == spot && line.next == index);
    let mark_hidden = ctx.mark_hidden(paragraph, None);
    match previous {
        prior if mark_hidden && ctx.text_hidden(paragraph, None) => {
            place_ordinary(ctx, page, paragraph, block);
            page.joint = prior.map(|(spot, mut line)| {
                line.next = index.saturating_add(1);
                (spot, line)
            });
        }
        join => {
            if let Some((_, line)) = join.filter(|_| can_share(ctx, paragraph, index)) {
                place_shared(ctx, page, paragraph, block, line);
            } else {
                place_ordinary(ctx, page, paragraph, block);
            }
            if mark_hidden {
                page.joint = last_joint(ctx, page, index).map(|line| (location(page), line));
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BlockPlace {
    index: usize,
    body_top: f32,
}

fn location(page: &PageBuilder) -> (usize, usize) {
    (page.pages.len(), page.column_index())
}

fn can_share(ctx: &Ctx, paragraph: &Paragraph, index: usize) -> bool {
    if paragraph.section.is_some() || ctx.quiet_marks.binary_search(&index).is_ok() || ctx.stacked_marks.binary_search(&index).is_ok() {
        return false;
    }
    let style = ctx.doc.styles.resolve_para(&paragraph.props);
    !style.bidi && !style.page_break_before
}

fn last_joint(ctx: &Ctx, page: &mut PageBuilder, index: usize) -> Option<Joint> {
    let path = Path::top(index);
    page.page()?.items.iter().rev().find_map(|item| {
        let Placed::Lines { story: StoryRef::Body, path: source, para, l0, l1, x, y, turn: TextDirection::Horizontal } = item else { return None };
        if *source != path {
            return None;
        }
        let room = if *l1 == para.lines.len() { Rooms::of(ctx, index, para).bottom } else { 0.0 };
        Joint::after(para, (*l0, *l1), index, (*x, *y), room)
    })
}

fn place_shared(ctx: &mut Ctx, page: &mut PageBuilder, paragraph: &Paragraph, block: BlockPlace, previous: Joint) {
    let origin = location(page);
    let mut merged = paragraph.clone();
    let incoming = ctx.joined.replace(Joining::prepare(&mut merged, 0.));
    let (rise, areas) = previous.fit(ctx, &merged, page.col_w(), None);
    if rise > 0.0 {
        ctx.joined = Some(Joining::prepare(&mut merged, rise));
    }
    page.y = previous.top;
    page.prev = None;
    page.unmark_block();
    page.excl.extend_from_slice(&areas);
    place_ordinary(ctx, page, &merged, block);
    ctx.joined = incoming;
    Joint::unfit(&areas, &mut page.excl);
    if location(page) == origin {
        let after = ctx.resolve_spaced(&merged.props).space_after;
        page.y = page.y.max(previous.bottom() + after);
    }
}

fn separate(ctx: &mut Ctx, paragraph: &Paragraph) {
    if let Some(joint) = &mut ctx.joined {
        joint.separate(paragraph.rev);
    }
}

fn place_ordinary(ctx: &mut Ctx, page: &mut PageBuilder, p: &Paragraph, block: BlockPlace) {
    let quiet = !page.web && ctx.quiet_marks.binary_search(&block.index).is_ok();
    let stacked = !page.web && ctx.stacked_marks.binary_search(&block.index).is_ok();
    if !(quiet || stacked) {
        flow_body(ctx, page, p, block);
        return;
    }
    let visible_close =
        quiet && p.section.is_some() && (ctx.opts.show_hidden || !ctx.doc.styles.resolve_char(p.props.style.as_deref(), &p.mark).hidden);
    let was_listed = visible_close && ctx.has_label(p);
    let from_section = block
        .index
        .checked_sub(1)
        .and_then(|previous| ctx.doc.body.get(previous))
        .and_then(|previous| previous.as_para())
        .is_some_and(|previous| previous.section.is_some());
    let own_section = page.sect_idx;
    if visible_close
        && p.objects.is_empty()
        && !was_listed
        && (block.index == 0 || from_section)
        && page.at_top()
        && page.page().is_some_and(|page| page.section == own_section)
    {
        flow_body(ctx, page, p, block);
        return;
    }

    let before = PageCursor::capture(page);
    let start = page.page().map_or(0, |page| page.items.len());
    let at_top = page.at_top();
    page.bottom = f32::MAX / 4.0;
    flow_body(ctx, page, p, block);
    let now = location(page);
    if quiet || now.0 == before.spot.0 {
        page.bottom = before.bottom;
    }
    if now != before.spot {
        return;
    }
    if quiet {
        let mut bottom = before.y;
        let mut prev = before.previous;
        if visible_close {
            let style = ctx.doc.styles.resolve_para(&p.props);
            let listed = ctx.has_label(p);
            if !at_top && let Some(previous) = prev.as_mut().filter(|previous| drops_space_after(previous, &style, was_listed)) {
                bottom -= previous.2;
                previous.2 = 0.0;
            }
            prev = match prev {
                Some((name, contextual, after, automatic, prior_listed)) => {
                    let contextual = contextual && name == style.style;
                    Some((style.style, contextual, after, automatic && prior_listed, listed))
                }
                None if !at_top => Some((style.style, false, 0.0, false, listed)),
                None => None,
            };
        }
        (page.y, page.prev, page.content_bottom) = (bottom, prev, before.content);
        if let Some(sheet) = page.page() {
            strip_label(sheet, start, true);
        }
    } else if page.y > before.bottom + 0.01 {
        (page.y, page.prev, page.content_bottom) = (before.bottom.max(before.y), before.previous, before.content);
        if p.objects.is_empty()
            && let Some(sheet) = page.page()
        {
            strip_label(sheet, start, false);
        }
    }
}

struct PageCursor {
    y: f32,
    bottom: f32,
    content: f32,
    spot: (usize, usize),
    previous: Option<(String, bool, f32, bool, bool)>,
}

impl PageCursor {
    fn capture(page: &PageBuilder) -> Self {
        Self { y: page.y, bottom: page.bottom, content: page.content_bottom, spot: location(page), previous: page.prev.clone() }
    }
}

fn strip_label(page: &mut Page, start: usize, retain_art: bool) {
    let mut index = 0;
    page.items.retain_mut(|item| {
        let prior = index < start;
        index += 1;
        if prior {
            return true;
        }
        match item {
            Placed::Lines { para, .. } if para.label.is_some() => {
                Arc::make_mut(para).label = None;
                true
            }
            Placed::Lines { story, .. } => *story != DECOR_STORY || retain_art,
            _ => retain_art,
        }
    });
}

pub(crate) fn again<T>(ctx: &mut Ctx, number: u32, measure: impl FnOnce(&mut Ctx) -> T) -> T {
    let saved = ctx.eq_count;
    ctx.eq_count = number;
    let result = measure(ctx);
    ctx.eq_count = saved;
    result
}

pub(crate) fn only_markers(paragraph: &Paragraph, range: std::ops::Range<usize>) -> bool {
    let Some(text) = paragraph.text.get(range.clone()) else { return false };
    if text.is_empty() {
        return true;
    }
    if !text.starts_with(skaf_docs_model::para::OBJ) {
        return false;
    }
    let mut objects = paragraph.objects_with_offsets().skip_while(|(offset, _)| *offset < range.start);
    text.char_indices().all(|(offset, ch)| {
        ch == skaf_docs_model::para::OBJ && objects.next().is_some_and(|(at, object)| at == range.start + offset && object.is_marker())
    })
}

pub(crate) struct OutlinePass {
    first_line_only: bool,
    plain: bool,
    levels: Vec<u8>,
    indents: Vec<f32>,
    pub(crate) hidden: Vec<bool>,
}

impl OutlinePass {
    pub(crate) fn new(doc: &Document, view: &outline::OutlineView) -> Self {
        let levels = outline::levels(doc);
        Self {
            hidden: view.hidden_blocks(&levels),
            indents: outline::indents(&levels),
            levels,
            first_line_only: view.first_line_only(),
            plain: view.plain(),
        }
    }
}

pub(crate) fn place_outline_para(ctx: &mut Ctx, page: &mut PageBuilder, paragraph: &Paragraph, index: usize, outline: &OutlinePass) {
    let label = ctx.next_label(paragraph);
    if outline.hidden.get(index) == Some(&true) {
        return;
    }
    let level = outline.levels.get(index).copied().unwrap_or(self::outline::BODY);
    let gutter = outline.indents.get(index).copied().unwrap_or_default() + self::outline::SYMBOL_W;
    let x = page.col_x() + gutter;
    let width = (page.col_w() - gutter).max(72.0);
    let source = self::outline::outline_para(ctx.doc, paragraph, outline.plain);
    ctx.fields.page = page.number;
    let layout = ctx.para_labelled(&source, width, None, &[], 0.0, label);
    page.y += layout.rp.space_before.max(0.0);
    let count = layout.lines.len();
    let end = if outline.first_line_only && level >= self::outline::BODY { count.min(1) } else { count };
    let edges = Edges::own(&layout, 0, end);
    let y = page.y + layout.lines.first().map_or(0.0, |line| line.top.max(0.0)) + edges.top;
    let mut items = Vec::new();
    let path = [index as u32];
    let start = (StoryRef::Body, path.as_slice());
    push_para(&mut items, start, &layout, (0, end), (x, y), width, edges);
    let at = ObjFrame::new(Some(page_frame(ctx, page)), (x, width), y);
    let (below, above) = place_objects(
        ctx,
        &ObjectPlacement {
            story: start.0,
            path: start.1,
            p: &source,
            fragment: crate::floats::PaintSlice::new(&layout, (0, end), (x, y)),
            at: &at,
            floats: &HashMap::new(),
            depth: 0,
        },
    );
    items.extend(above);
    let child = level < self::outline::BODY && self::outline::has_children(&outline.levels, index);
    let folded = child && outline.hidden.get(index + 1) == Some(&true);
    items.extend(self::outline::symbol_items(&layout, x, y, level, child, folded));
    if let Some(sheet) = page.page() {
        sheet.items.splice(0..0, below);
        sheet.items.extend(items);
    }
    if let Some(end) = item_bottom(y, &layout, 0, end) {
        page.y = end;
    }
    page.y += edges.bottom + layout.rp.space_after.max(0.0);
}

fn page_frame<'a>(ctx: &Ctx, page: &PageBuilder<'a>) -> PageFrame<'a> {
    PageFrame::new(page.sect, page.number, ctx.mirror)
}

#[cfg(test)]
mod tests;
