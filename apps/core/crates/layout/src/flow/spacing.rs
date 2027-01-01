//! Borders and spacing at paragraph boundaries, including keep-with-next lookahead.
use super::*;
use crate::{Counters, table_flow::table_start_need};
use adornment::line_room;

#[derive(Clone, Copy)]
pub(super) struct Rooms {
    pub(super) above: bool,
    pub(super) below: bool,
    pub(super) top: f32,
    pub(super) bottom: f32,
}

impl Rooms {
    pub(super) fn of(ctx: &Ctx, index: usize, layout: &ParaLayout) -> Self {
        let related = |neighbor| joined(ctx.doc, &ctx.doc.body, index, neighbor, None);
        let above = related(index.checked_sub(1));
        let below = related(index.checked_add(1));
        let edges = Edges::own(layout, 0, layout.lines.len()).sharing(layout);
        Self { above, below, top: if above { 0.0 } else { edges.top }, bottom: if below { 0.0 } else { edges.bottom } }
    }
}

pub(super) fn drops_space_after(
    (style, contextual, _, automatic, listed): &(String, bool, f32, bool, bool),
    next: &ResolvedPara,
    next_is_listed: bool,
) -> bool {
    *contextual && style == &next.style || *listed && next_is_listed && *automatic
}

pub(super) fn gap_before(
    ctx: &Ctx,
    page: &mut PageBuilder,
    source: &Paragraph,
    (index, broke): (usize, bool),
    layout: &ParaLayout,
    (fresh, listed): (bool, bool),
) -> f32 {
    let style = &layout.rp;
    let mut before = style.space_before;
    let mark = page.breaks.take_page_marker();
    let current = ctx.doc.settings.effective_compat_mode() >= 15;
    let under_previous = page.at_top() && !fresh && page.column_index() == 0 && page.prev_at_top && ctx.quiet_marks.binary_search(&index).is_err();
    if page.at_top() {
        if mark || broke && current {
            before = 0.0;
        } else if !under_previous
            && !ctx.doc.settings.sum_paragraph_spacing
            && let Some((_, _, after, _, _)) = page.prev.as_ref()
        {
            before = (before - after.max(0.0)).max(0.0);
        }
    }
    if let Some((above, contextual, mut after, automatic, prev_listed)) = page.prev.take().filter(|_| !page.at_top() || under_previous) {
        let same = above == style.style;
        let consecutive = prev_listed && listed;
        if same && contextual {
            page.y -= after;
            before = (before - after).max(0.0);
            after = 0.0;
        }
        if consecutive && automatic {
            page.y -= after;
            after = 0.0;
        }
        if same && style.contextual_spacing || consecutive && style.before_auto {
            before = 0.0;
        }
        if before > 0.0 && after > 0.0 && !ctx.doc.settings.sum_paragraph_spacing {
            before = (before - after).max(0.0);
        }
        if under_previous && page.y < page.top {
            if let Some((slot, room)) = page.balance
                && slot + 1 == page.pages.len()
                && page.bottom <= page.top + room + 0.01
            {
                page.bottom = page.bottom.min(page.y + room);
            }
            (page.top, page.max_y) = (page.y, page.y);
            page.restart_column_rules(index);
        }
    }
    if index == 0 && style.before_auto {
        return 0.0;
    }
    if index == 1
        && fresh
        && !page.web
        && page.pages.last().is_some_and(|sheet| sheet.float_tables.contains(&Path::top(0)))
        && only_markers(source, 0..source.text.len())
    {
        return 0.0;
    }
    before
}

pub(super) fn space_after_kept(ctx: &Ctx, index: usize, style: &ResolvedPara, listed: bool) -> f32 {
    let after = style.space_after.max(0.0);
    if after <= 0.0 {
        return 0.0;
    }
    let next = ctx.doc.body.get(index.saturating_add(1)).and_then(|block| block.as_para());
    if let Some(next) = next {
        let resolved = ctx.doc.styles.resolve_para(&next.props);
        if style.contextual_spacing && resolved.style == style.style || listed && style.after_auto && ctx.has_label(next) {
            return 0.0;
        }
    }
    after
}

pub(super) fn gap_after(ctx: &Ctx, index: usize, style: &ResolvedPara, listed: bool) -> f32 {
    let amount = space_after_kept(ctx, index, style, listed);
    if amount == 0.0 || ctx.doc.settings.sum_paragraph_spacing {
        return amount;
    }
    let Some(next) = ctx.doc.body.get(index.saturating_add(1)).and_then(|entry| entry.as_para()) else { return amount };
    let resolved = ctx.resolve_spaced(&next.props);
    let automatic = listed && resolved.before_auto && ctx.has_label(next);
    if automatic || resolved.contextual_spacing && resolved.style == style.style {
        amount
    } else {
        (amount - resolved.space_before.max(0.0)).max(0.0)
    }
}

pub(super) fn holds_break(layout: &ParaLayout) -> bool {
    layout.lines.iter().any(|line| explicit_break(line.end))
}

pub(super) fn explicit_break(end: LineEnd) -> bool {
    matches!(end, LineEnd::PageBreak | LineEnd::ColumnBreak)
}

pub(super) fn ends_with_mark(source: &Paragraph, layout: &ParaLayout) -> bool {
    let [.., penultimate, last] = layout.lines.as_slice() else { return false };
    penultimate.end == LineEnd::PageBreak && only_markers(source, last.start..last.stop)
}

pub(super) fn strict(ctx: &Ctx, page: &PageBuilder) -> bool {
    ctx.doc.settings.effective_compat_mode() >= 15 && !page.relaxed && page.balance.is_some_and(|(active, _)| active + 1 == page.pages.len())
}

pub(super) fn keep_start(
    ctx: &mut Ctx,
    page: &PageBuilder,
    source: &Paragraph,
    block: BlockPlace,
    (layout, width, rooms): (&ParaLayout, f32, Rooms),
    fresh: bool,
) -> bool {
    let style = &layout.rp;
    let keep = style.keep_next && (page.web || !holds_break(layout));
    let own = layout.height + rooms.top + if !page.web && ends_with_mark(source, layout) { 0.0 } else { rooms.bottom };
    let body = layout.lines.last().map_or(own, |line| own - line.height + line_room(page, line, style, page.notes.is_empty()));
    let closes = page.breaks.next_starts_page() && source.section.is_some();
    if !style.keep_lines && (!keep || closes || page.y + body > page.bottom + 0.01) {
        return false;
    }
    let mut total = own;
    if keep && !closes {
        let gap = if matches!(ctx.doc.body.get(block.index + 1).map(Arc::as_ref), Some(Block::Grid(_))) { style.space_after } else { 0.0 };
        total += gap + next_first_line(ctx, block.index, width, 0, page.breaks.next_starts_page(), &mut ctx.counters.clone());
    }
    page.y + total > page.bottom + 0.01 && (!fresh || strict(ctx, page)) && total <= page.next_room(block.body_top) + 0.01
}

pub(super) fn next_first_line(ctx: &mut Ctx, prior: usize, width: f32, depth: usize, starts_page: bool, counters: &mut Counters) -> f32 {
    let doc = ctx.doc;
    let previous = doc.body.get(prior).and_then(|block| block.as_para());
    if previous.is_some_and(|paragraph| paragraph.section.is_some()) {
        counters.section_break(&doc.numbering);
    }
    let next = prior.saturating_add(1);
    match doc.body.get(next).map(Arc::as_ref) {
        Some(Block::Grid(table)) if table.props.float.is_none() => {
            let saved = std::mem::replace(&mut ctx.counters, counters.clone());
            let size = table_start_need(ctx, table, next, width);
            ctx.counters = saved;
            size
        }
        Some(Block::Grid(_)) => 24.0,
        Some(Block::Text(paragraph)) => {
            let style = doc.styles.resolve_para(&paragraph.props);
            if starts_page && paragraph.section.is_some() && paragraph.text.is_empty() && !style.keep_lines {
                return 0.0;
            }
            let numbering = paragraph.props.numbering.or(style.numbering).filter(|value| value.num() != 0);
            let label = numbering.and_then(|value| counters.next_label_indexed(&ctx.numbering, value.num(), value.level()));
            let layout = probe(ctx, paragraph, width, label);
            let borders = Rooms::of(ctx, next, &layout);
            let style = &layout.rp;
            let omit_before = previous.is_some_and(|before| {
                let prior_style = doc.styles.resolve_para(&before.props);
                style.style == prior_style.style && style.contextual_spacing || style.before_auto && ctx.has_label(before) && ctx.has_label(paragraph)
            });
            let before = if omit_before { 0.0 } else { style.space_before };
            let break_ends_chain = style.keep_next && holds_break(&layout);
            let closes = starts_page && paragraph.section.is_some();
            if style.keep_next && !break_ends_chain && depth < 8 && !closes {
                before
                    + borders.top
                    + layout.height
                    + borders.bottom
                    + style.space_after
                    + next_first_line(ctx, next, width, depth + 1, starts_page, counters)
            } else {
                let needed = if style.keep_lines {
                    let bottom = if break_ends_chain && !ends_with_mark(paragraph, &layout) { borders.bottom } else { 0.0 };
                    layout.height + bottom
                } else {
                    let prefix = match (style.widow_control, layout.lines.len()) {
                        (true, 3) => 3,
                        (true, 2..) => 2,
                        _ => 1,
                    };
                    item_bottom(0.0, &layout, 0, prefix).unwrap_or_default()
                };
                before + borders.top + needed
            }
        }
        None => 0.0,
    }
}

fn probe(ctx: &mut Ctx, paragraph: &Paragraph, width: f32, label: Option<(String, Level)>) -> Arc<ParaLayout> {
    if let Some(layout) = ctx.para_ahead(paragraph, width, label.clone()) {
        return layout;
    }
    ctx.para_ahead_uncached(paragraph, width, label)
}
