//! Search for the shortest columns that can hold the last page of a section.
use super::{Ctx, PageBuilder, place};
use crate::page::PaintMark;
use skaf_docs_model::numbering::Counters;
use std::ops::Range;

pub(super) struct Checkpoint<'a> {
    cursor: PageBuilder<'a>,
    sheets: usize,
    paint: PaintMark,
    lists: Counters,
    pending_equations: u32,
    field_page: u32,
    boxes: usize,
    repeat_count: usize,
}

impl<'a> Checkpoint<'a> {
    pub(super) fn new(page: &mut PageBuilder<'a>, ctx: &Ctx) -> Self {
        // Keep earlier sheets out of the snapshot. Their draw lists can be large.
        let paint = page.drawing_mark();
        let sheets = page.pages.len();
        let pages = std::mem::take(&mut page.pages);
        let layers = std::mem::take(&mut page.layers);
        let cursor = page.clone();
        page.pages = pages;
        page.layers = layers;
        Self {
            cursor,
            sheets,
            paint,
            lists: ctx.counters.clone(),
            pending_equations: ctx.eq_count,
            field_page: ctx.fields.page,
            boxes: ctx.boxes.total(),
            repeat_count: ctx.header_repeats,
        }
    }

    pub(super) fn page_count(&self) -> usize {
        self.sheets
    }

    fn rewind(&self, page: &mut PageBuilder<'a>, ctx: &mut Ctx) {
        page.rewind_drawings(self.sheets, self.paint);
        let mut restored = self.cursor.clone();
        restored.pages = std::mem::take(&mut page.pages);
        restored.layers = std::mem::take(&mut page.layers);
        *page = restored;
        ctx.counters.clone_from(&self.lists);
        ctx.eq_count = self.pending_equations;
        ctx.fields.page = self.field_page;
        ctx.header_repeats = self.repeat_count;
    }
}

struct Trial<'a, 'restart> {
    checkpoint: &'restart Checkpoint<'a>,
    blocks: Range<usize>,
    sheet: usize,
    top: f32,
    default_top: f32,
    discarded: usize,
}

impl<'a> Trial<'a, '_> {
    fn fits(&mut self, page: &mut PageBuilder<'a>, ctx: &mut Ctx, height: f32) -> bool {
        self.discarded = ctx.boxes.total().saturating_sub(self.checkpoint.boxes);
        let loosened = page.relaxed;
        self.checkpoint.rewind(page, ctx);
        page.relaxed = loosened;
        page.balance = Some((self.sheet - 1, height));
        page.cap_columns();
        for index in self.blocks.clone() {
            place(ctx, page, None, index, self.default_top);
            if page.pages.len() > self.sheet {
                break;
            }
        }
        page.balance = None;
        page.cap_columns();
        page.pages.len() == self.sheet && page.content_bottom <= self.top + height + 0.5
    }
}

pub(super) fn columns<'a>(ctx: &mut Ctx, page: &mut PageBuilder<'a>, blocks: Range<usize>, checkpoint: &Checkpoint<'a>, default_top: f32) -> usize {
    let sheets = page.pages.len();
    if page.column_count() < 2
        || checkpoint.sheets == 0
        || sheets.saturating_sub(checkpoint.sheets) > 16
        || page.col_break_page == Some(sheets.saturating_sub(1))
    {
        return 0;
    }
    let top = page.top;
    let floor = page.uncapped_bottom();
    let used = page.content_bottom.min(floor) - top;
    let full = floor - top;
    if used <= 1. || full <= 1. {
        return 0;
    }
    let mut trial = Trial { checkpoint, blocks, sheet: sheets, top, default_top, discarded: 0 };
    let mut minimum = (used / page.column_count() as f32 - 1.).max(0.);
    let mut shortest = full;
    let mut attempted = None;
    if used < full - 0.5 {
        let fits = trial.fits(page, ctx, used);
        if fits {
            shortest = used;
        }
        attempted = Some((used, fits));
    }
    for _ in 0..12 {
        if shortest - minimum <= 1. {
            break;
        }
        let try_height = (minimum + shortest) / 2.;
        let fits = trial.fits(page, ctx, try_height);
        if fits {
            shortest = try_height;
        } else {
            minimum = try_height;
        }
        attempted = Some((try_height, fits));
    }
    let fits = attempted == Some((shortest, true)) || trial.fits(page, ctx, shortest) || shortest < full && trial.fits(page, ctx, full);
    if !fits {
        page.relaxed = true;
        trial.fits(page, ctx, full);
        page.relaxed = false;
    }
    trial.discarded
}
