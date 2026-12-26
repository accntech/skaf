//! Place inline and floating table fragments without dropping repeated headers.
#[path = "table_bands.rs"]
mod bands;
#[path = "table_rows.rs"]
mod rows;

use super::{
    Anchor, Arc, HeightRule, Path, Rect, StoryRef, TableFloat, ViewMode, WrapText,
    boxes::{BoxInput, clear_of_float_tables, layout_box},
    ctx::{Ctx, with_pct_base},
    floats::{AreaKind, WrapArea, align_in, body_wraps},
    flow::again,
    headers::{begins_section, header_items_cap, header_table_areas, placed_cost},
    notes::table_notes,
    page::{PageBuilder, PageFrame, page_frame},
    placed::Placed,
    table::{self, RowLayout, TableLayout},
};
use skaf_docs_model::{COMPAT_MODE_CURRENT, Document, Row, Table};

pub(crate) use bands::below;

pub(crate) fn footer_table_wraps(ctx: &mut Ctx, page: &PageBuilder) -> Vec<WrapArea> {
    if page.web || ctx.opts.view == ViewMode::Read {
        return vec![];
    }
    let Some(sheet) = page.pages.last() else { return vec![] };
    let links = Arc::clone(&ctx.hf);
    let first = begins_section(&links.sections, page.pages.iter().rev().nth(1), sheet);
    let key = (sheet.section, sheet.number, first);
    if let Some(result) = ctx.footer_wraps.get(&key) {
        return result.clone();
    }
    ctx.footer_wraps.insert(key, Vec::new());
    let Some(&(_, section)) = links.sections.get(sheet.section) else { return vec![] };
    if section.text_direction.is_turned() {
        return vec![];
    }
    let doc = ctx.doc;
    let footer = links.feet.set(sheet.section);
    let chosen = match (first && section.title_page, sheet.number % 2 == 0 && doc.settings.even_odd_headers) {
        (true, _) => footer.first,
        (false, true) => footer.even.or(footer.default),
        _ => footer.default,
    };
    let Some((id, part)) = chosen.and_then(|id| Some((id, doc.parts.get(&id)?))) else { return vec![] };

    let save_lists = std::mem::take(&mut ctx.counters);
    let save_boxes = std::mem::take(&mut ctx.boxes);
    let save_chains = std::mem::take(&mut ctx.chains);
    let save_grid = std::mem::take(&mut ctx.grid);
    let save_fields = ctx.fields.clone();
    let track = std::mem::replace(&mut ctx.track_totals, false);
    ctx.fields.page = sheet.number;
    let story = StoryRef::part(id);
    let content = &part.blocks;
    let available = section.text_width();
    let areas = again(ctx, 0, |ctx| {
        with_pct_base(ctx, links.defining_width(true, sheet.section, Some(id)), |ctx| {
            let height = layout_box(ctx, BoxInput::other(story, content, available, 0, None)).height;
            let x = section.margin_left + section.gutter;
            let y = section.page_h - section.footer - height;
            let frame = PageFrame::new(section, sheet.number, ctx.mirror).at(x, y);
            layout_box(ctx, BoxInput::other(story, content, available, 0, Some(frame))).into_page_wraps(x, y)
        })
    });
    (ctx.counters, ctx.boxes, ctx.chains, ctx.grid, ctx.fields, ctx.track_totals) =
        (save_lists, save_boxes, save_chains, save_grid, save_fields, track);
    ctx.footer_wraps.insert(key, areas.clone());
    areas
}

fn starts_page(doc: &Document, table: &Table) -> bool {
    let first = || table.rows.first()?.cells.first()?.blocks.first()?.as_para();
    first().is_some_and(|p| doc.styles.resolve_para(&p.props).page_break_before)
}

fn spacing(raw: Option<f32>) -> f32 {
    raw.filter(|n| n.is_finite()).unwrap_or_default().clamp(0., 1584.)
}

struct StartPlan {
    heading_rows: usize,
    prefix: usize,
    heading_only: bool,
}

impl StartPlan {
    fn from(ctx: &Ctx, t: &Table) -> Self {
        let formatting = table::table_style(ctx, t);
        let rule = |row| table::effective_style_row(t, formatting.as_ref(), row);
        let heading_rows = (0..t.rows.len()).take_while(|&index| rule(index).header == Some(true)).count();
        let heading_only = heading_rows != 0 && ctx.doc.settings.effective_compat_mode() < COMPAT_MODE_CURRENT;
        let mut prefix = heading_rows;
        if !heading_only && let Some(row) = t.rows.get(heading_rows) {
            prefix += 1;
            if can_split(row, rule(heading_rows).cant_split.unwrap_or_default()) {
                prefix += table::merge_rows_after(t, heading_rows);
            }
        }
        Self { heading_rows, prefix, heading_only }
    }

    fn room(&self, doc: &Document, t: &Table, layout: &TableLayout) -> f32 {
        if starts_page(doc, t) {
            return 0.;
        }
        let headers = &layout.rows[..self.heading_rows.min(layout.rows.len())];
        let above = spacing(t.props.space_before) + headers.iter().map(|row| row.height).sum::<f32>();
        if self.heading_only {
            return above + headers.last().map_or(0., |r| r.edge);
        }
        let Some((source, row)) = t.rows.get(self.heading_rows).zip(layout.rows.get(self.heading_rows)) else { return above };
        let nested = rows::NestedBands::new(doc, row);
        let mut fail = 0.;
        let mut fit = row.height + row.edge;
        for _ in 0..40 {
            if fit - fail <= 0.004 {
                break;
            }
            let room = (fail + fit) / 2.;
            if rows::fits_start(source, row, room, f32::MAX, false, || nested.cut(row, room)) {
                fit = room;
            } else {
                fail = room;
            }
        }
        above + fit + 0.01
    }
}

pub(crate) fn table_start_need(ctx: &mut Ctx, t: &Table, block: usize, width: f32) -> f32 {
    if starts_page(ctx.doc, t) {
        return 0.;
    }
    let plan = StartPlan::from(ctx, t);
    let saved = (ctx.counters.clone(), ctx.eq_count);
    let geometry = table::layout_table_prefix(ctx, StoryRef::Body, t, &[block as u32], width, 1, plan.prefix);
    (ctx.counters, ctx.eq_count) = saved;
    plan.room(ctx.doc, t, &geometry)
}

fn fixed(row: &Row) -> bool {
    row.props.height_rule == HeightRule::Exact && row.props.height.is_some_and(|height| height > 0.)
}

fn can_split(row: &Row, keep: bool) -> bool {
    !keep && !fixed(row)
}

fn minimum_height(row: &Row) -> Option<f32> {
    (row.props.height_rule == HeightRule::AtLeast).then_some(row.props.height).flatten()
}

pub(crate) fn place_table(ctx: &mut Ctx, page: &mut PageBuilder, source: &Table, block: usize, top: f32) {
    page.prev = None;
    if source.props.float.is_none() && !page.at_top() && !page.web && starts_page(ctx.doc, source) {
        page.new_page(block, top);
        ctx.fields.page = page.number;
    }
    let width = page.col_w();
    let mut table = table::layout_table(ctx, StoryRef::Body, source, &[block as u32], width, 1, false);
    if let Some(position) = source.props.float.filter(|_| !page.web) {
        let legacy = table::float_offset_shift(ctx, source);
        let height: f32 = table.rows.iter().map(|r| r.height).sum();
        if height <= page.uncapped_bottom() - page.top + 0.01 {
            floating(ctx, page, &table, &position, (height, legacy), (block, top));
            return;
        }
        table.x = float_x(page, &position, table.width, legacy, ctx.mirror) - page.col_x();
    }
    if !page.at_top() {
        page.y += spacing(source.props.space_before);
    }
    rows::Flow::new(source, &table, block, top, source.props.float.is_none() && !page.web).run(ctx, page);
    page.y += spacing(source.props.space_after);
}

fn anchor_width(page: &PageBuilder, anchor: Anchor, mirror: bool) -> (f32, f32) {
    let actual = page_frame(page, mirror);
    let (left, _, shift) = actual.sides();
    match anchor {
        Anchor::Page => (-shift, page.sect.page_w),
        Anchor::Margin => (left - shift, page.sect.text_width()),
        _ => (page.col_x(), page.col_w()),
    }
}

fn float_x(page: &PageBuilder, position: &TableFloat, width: f32, legacy: f32, mirror: bool) -> f32 {
    let anchor = anchor_width(page, position.h_rel, mirror);
    let alignment = PageFrame::h_align(Some(&page_frame(page, mirror)), position.h_align);
    let edge = align_in(anchor, position.x, width, alignment);
    edge - if position.h_align.is_none() { legacy } else { 0. }
}

fn float_area(ctx: &mut Ctx, page: &PageBuilder, position: &TableFloat, (width, height): (f32, f32), legacy: f32) -> Rect {
    let source = page.sect;
    let vertical = match position.v_rel {
        Anchor::Page => (0., source.page_h),
        Anchor::Margin => (source.margin_top.abs(), source.text_height()),
        _ => (page.y, 0.),
    };
    let x = float_x(page, position, width, legacy, ctx.mirror);
    let y = align_in(vertical, position.y, height, position.v_align);
    let mut blockers = if position.overlap { Vec::new() } else { header_table_areas(ctx, page) };
    blockers.extend_from_slice(&page.float_tables);
    let original = anchor_width(page, position.h_rel, ctx.mirror).0 - legacy;
    clear_of_float_tables(Rect::new(x, y, width, height), position, ctx.doc.settings.effective_compat_mode() >= 15, original, &blockers)
}

fn floating(
    ctx: &mut Ctx,
    page: &mut PageBuilder,
    table: &TableLayout,
    position: &TableFloat,
    (height, legacy): (f32, f32),
    (block, top): (usize, f32),
) {
    let size = (table.width.clamp(1., 100_000.), height.clamp(0., 100_000.));
    let mut frame = float_area(ctx, page, position, size, legacy);
    if !page.at_top() {
        let must_move = if position.v_rel == Anchor::Paragraph {
            frame.bottom() > page.bottom + 0.01
        } else {
            page.y + size.1 > page.bottom + 0.01 && page.page().is_some_and(|sheet| sheet.items.iter().any(|item| touches(item, frame)))
        };
        if must_move {
            page.advance(block, top);
            frame = float_area(ctx, page, position, size, legacy);
        }
    }
    if let Some(sheet) = page.page() {
        let mut y = frame.y;
        for row in &table.rows {
            sheet.items.extend(row.items.iter().cloned().map(|mut item| {
                item.translate(frame.x, y);
                item
            }));
            y += row.height;
        }
        sheet.float_tables.push(Path::top(block));
    }
    let [left, above, right, below] = position.dist_from_text();
    let area = frame.inset(-left, -above, -right, -below);
    page.excl.push((area, false, None, WrapText::BothSides, AreaKind::Table));
    page.float_tables.push(area);
}

fn touches(item: &Placed, area: Rect) -> bool {
    let rect = match item {
        Placed::Lines { para, l0, l1, x, y, .. } => {
            use crate::para::ClKind::*;
            let lines = para.lines.get(*l0..*l1).unwrap_or_default();
            return lines.iter().enumerate().any(|(index, line)| {
                if *l0 + index == 0 && para.label.is_some() {
                    return Rect::new(x + line.left, y + line.top, line.right - line.left, line.height).intersects(&area);
                }
                let clusters = para.clusters.get(line.c0..line.c1).unwrap_or_default();
                clusters.iter().enumerate().filter(|(_, c)| matches!(c.kind, Text | Space | Tab | Object(_))).any(|(relative, _)| {
                    let slot = line.c0 + relative;
                    line.cl_left(slot)
                        .zip(line.cl_right(slot))
                        .is_some_and(|(left, right)| Rect::new(x + left, y + line.top, right - left, line.height).intersects(&area))
                })
            });
        }
        Placed::Rule { x0, y0, x1, y1, .. } | Placed::PageRule { x0, y0, x1, y1, .. } => {
            Rect::new(x0.min(*x1), y0.min(*y1), (x1 - x0).abs(), (y1 - y0).abs())
        }
        Placed::Object { rect, .. }
        | Placed::PageArt { rect, .. }
        | Placed::Graphic { rect, .. }
        | Placed::Cell { rect, .. }
        | Placed::Clip { rect, .. }
        | Placed::Image { rect, .. }
        | Placed::Fill { rect, .. }
        | Placed::Shape { rect, .. } => *rect,
    };
    rect.intersects(&area)
}

#[cfg(test)]
#[path = "table_flow_tests.rs"]
mod tests;
