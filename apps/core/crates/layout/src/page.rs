//! Page geometry, column transitions and bottom-aligned notes.
use std::sync::Arc;

use document::{
    Block, Rgb, SectionProps, StoryRef,
    para::FloatAlign,
    props::{Border, BorderStyle, LineSpacing},
    section::{LineNumberRestart, NumFormat, PageBorderPages, PageVAlign},
};

use super::{
    Page, ParaLayout, Rect,
    boxes::{BoxInput, Joint, layout_box},
    ctx::{Ctx, with_pin},
    floats::{EarlyFloats, WrapArea},
    notes::{NOTE_SEP, NOTE_SEP_W, NoteBox, NoteSeps, v_span},
    placed::Placed,
};

mod columns;
mod layers;
pub(crate) use columns::ColumnFlow;
pub(crate) use layers::PaintMark;

const EPSILON: f32 = 0.01;
const CONTINUOUS_H: f32 = f32::MAX / 4.;
const CONTINUOUS_BOTTOM: f32 = f32::MAX / 8.;

#[derive(Clone, Copy)]
pub(crate) enum FrameColumn {
    FixedWidth(f32),
    Positioned { origins: [f32; 2], width: Option<f32> },
}

#[derive(Clone, Copy, Default)]
enum PageMarker {
    #[default]
    Ordinary,
    AfterBreak,
}

#[derive(Clone, Copy, Default)]
enum SectionTransition {
    #[default]
    Continue,
    NewPage,
}

#[derive(Clone, Default)]
pub(crate) struct FlowBreaks {
    page_marker: PageMarker,
    next_section: SectionTransition,
    column_break_page: Option<usize>,
}

impl FlowBreaks {
    pub(crate) fn open_section(&mut self, starts_new_page: bool) {
        self.column_break_page = None;
        self.next_section = if starts_new_page { SectionTransition::NewPage } else { SectionTransition::Continue };
    }

    pub(crate) fn next_starts_page(&self) -> bool {
        matches!(self.next_section, SectionTransition::NewPage)
    }

    pub(crate) fn after_break_marker(&self) -> bool {
        matches!(self.page_marker, PageMarker::AfterBreak)
    }

    pub(crate) fn mark_page_break(&mut self) {
        self.page_marker = PageMarker::AfterBreak;
    }

    pub(crate) fn take_page_marker(&mut self) -> bool {
        matches!(std::mem::take(&mut self.page_marker), PageMarker::AfterBreak)
    }

    pub(crate) fn mark_column_break(&mut self, page: usize) {
        self.column_break_page = Some(page);
    }

    pub(crate) fn column_broke_on(&self, page: usize) -> bool {
        self.column_break_page == Some(page)
    }
}

// Flow cursors and deferred drawing state for the current column and page.
#[derive(Clone)]
pub(crate) struct PageBuilder<'a> {
    pub(crate) pages: Vec<Page>,
    pub(crate) sect: &'a SectionProps,
    pub(crate) sect_idx: usize,
    pub(crate) number: u32,
    pub(crate) restart_at: Option<u32>,
    pub(crate) page_format: NumFormat,
    pub(crate) web: bool,
    pub(crate) columns: ColumnFlow<'a>,
    pub(crate) frame_column: Option<FrameColumn>,
    /// Position within the current column.
    pub(crate) y: f32,
    pub(crate) top: f32,
    pub(crate) bottom: f32,
    /// Page bounds before continuous sections, notes and balancing.
    pub(crate) page_top: f32,
    pub(crate) orig_bottom: f32,
    pub(crate) leading_floor: f32,
    pub(crate) foot_top: f32,
    pub(crate) notes: Vec<NoteBox>,
    pub(crate) carry: Vec<NoteBox>,
    pub(crate) sect_beneath: bool,
    pub(crate) beneath: bool,
    pub(crate) seps: NoteSeps,
    /// Text floor before an otherwise overflowing closing section mark.
    pub(crate) mark_floor: Option<f32>,
    /// Previous style, contextual spacing, after-spacing and list flags.
    pub(crate) prev: Option<(String, bool, f32, bool, bool)>,
    pub(crate) breaks: FlowBreaks,
    pub(crate) prev_at_top: bool,
    pub(crate) joint: Option<((usize, usize), Joint)>,
    pub(crate) line_no: u32,
    pub(crate) para_end: Option<(usize, usize, f32)>,
    pub(crate) page_items_start: usize,
    pub(crate) block_marks: Vec<usize>,
    pub(crate) page_valign: PageVAlign,
    pub(crate) layers: Vec<layers::Layers>,
    pub(crate) max_y: f32,
    pub(crate) content_bottom: f32,
    /// Page index and cap on the balanced column's height.
    pub(crate) balance: Option<(usize, f32)>,
    pub(crate) relaxed: bool,
    pub(crate) early: &'a EarlyFloats,
    pub(crate) excl: Vec<WrapArea>,
    pub(crate) seeded: usize,
    pub(crate) framed: Vec<Rect>,
    pub(crate) float_tables: Vec<Rect>,
    pub(crate) settle: bool,
}

fn frame_style(style: BorderStyle) -> BorderStyle {
    use BorderStyle::*;
    [(ThinThickSmallGap, ThickThinSmallGap), (ThinThickMediumGap, ThickThinMediumGap), (ThinThickLargeGap, ThickThinLargeGap), (Inset, Outset)]
        .into_iter()
        .find_map(|(a, b)| {
            if style == a {
                Some(b)
            } else if style == b {
                Some(a)
            } else {
                Option::None
            }
        })
        .unwrap_or(style)
}

// An empty paragraph keeps an inherited header/footer blank and editable.
// Its caret line alone must not expand a text-relative page border.
fn has_band_content(items: &[Placed]) -> bool {
    match items {
        [] => false,
        [Placed::Lines { para, .. }] if para.text_len == 0 && para.label.is_none() => {
            // Imported templates may use an empty paragraph of fixed height
            // as a spacer. Only ignore an ordinary header/footer caret line.
            !matches!(para.rp.style.as_str(), "Header" | "Footer") || !matches!(para.rp.line_spacing, LineSpacing::Multiple(_))
        }
        _ => true,
    }
}

impl Page {
    /// Exclude the empty editing line left by a section that breaks inheritance.
    pub fn has_header_footer_content(&self, header: bool) -> bool {
        has_band_content(if header { &self.header } else { &self.footer })
    }
}

pub(crate) fn decorate_pages(pages: &mut [Page], sections: &[(usize, &SectionProps)], around_header: bool, around_footer: bool) {
    let mut prior = None;
    for page in pages {
        let first = prior.replace(page.section) != Some(page.section);
        let Some((_, sec)) = sections.get(page.section) else { continue };
        let Some(border) = sec.page_borders else { continue };
        let settings = sec.page_border_settings;
        if matches!((settings.pages, first), (PageBorderPages::First, false) | (PageBorderPages::AfterFirst, true)) {
            continue;
        }

        let edges = [border.outer[0], border.outer[2], border.outer[3], border.outer[1]];
        let [t, b, l, r] = edges.map(|edge| edge.map_or(0., |rule| rule.metrics.space));
        let (left, top, right, bottom) = if settings.from_page {
            (l, t, page.w - r, page.h - b)
        } else {
            let mut top = page.body.y;
            let mut bottom = page.body.bottom();
            if around_header && has_band_content(&page.header) {
                for placed in &page.header {
                    top = top.min(placed.vertical_span().0);
                }
            }
            if around_footer && has_band_content(&page.footer) {
                for placed in &page.footer {
                    bottom = bottom.max(placed.vertical_span().1);
                }
            }
            ((page.body.x - l).max(0.), (top - t).max(0.), (page.body.right() + r).min(page.w), (bottom + b).min(page.h))
        };
        if left >= right || top >= bottom || ![left, top, right, bottom].into_iter().all(f32::is_finite) {
            continue;
        }

        let mut decoration = Vec::with_capacity(6);
        let mut artwork = [None; 4];
        let styles: [_; 4] = std::array::from_fn(|i| {
            let mut edge = edges[i]?;
            let fx = settings.effects[[0, 2, 1, 3][i]];
            if let Some(art) = fx.art.filter(|art| art.ooxml().is_some() && edge.is_visible()) {
                artwork[[0, 2, 3, 1][i]] = Some(crate::page_art::Edge { art, width: edge.metrics.width.clamp(1., 31.), color: edge.color });
                return None;
            }
            if i == 1 || i == 3 {
                if fx.frame {
                    edge.style = frame_style(edge.style);
                }
                if fx.shadow && edge.is_visible() {
                    let (x, y) = if i == 1 { (left, bottom) } else { (right, top) };
                    let delta = crate::display::rule_width(&edge);
                    decoration.push(Placed::Rule {
                        x0: x + delta,
                        y0: y + delta,
                        x1: right + delta,
                        y1: bottom + delta,
                        border: Border { color: Some(Rgb(128, 128, 128)), ..Border::single(delta) },
                    });
                }
            }
            Some(edge)
        });
        let [top_edge, bottom_edge, left_edge, right_edge] = styles;
        crate::page_border::place(&mut decoration, [left, top, right, bottom], [top_edge, right_edge, bottom_edge, left_edge]);
        if artwork.iter().any(Option::is_some) {
            // A small page inset must still leave room for the entire outer half of each motif.
            let [t, r, b, l] = artwork.map(|edge| edge.map_or(0., |e| e.width / 2.));
            let (x, y) = (left.max(l), top.max(t));
            let rect = Rect::new(x, y, right.min(page.w - r) - x, bottom.min(page.h - b) - y);
            decoration.push(Placed::PageArt { rect, sides: Box::new(artwork) });
        }
        if settings.behind {
            if !page.reading.is_empty() {
                let inserted = decoration.len();
                page.reading.iter_mut().for_each(|index| *index += inserted);
                page.reading.splice(..0, 0..inserted);
            }
            page.items.splice(..0, decoration);
        } else {
            page.items.extend(decoration);
        }
    }
}

impl PageBuilder<'_> {
    pub(crate) fn notes_h(&self) -> f32 {
        self.stack_h(&self.notes)
    }

    fn stack_h(&self, notes: &[NoteBox]) -> f32 {
        let Some(first) = notes.first() else { return 0. };
        let height: f32 = notes.iter().map(|note| note.h).sum();
        self.seps.sep_h(first.cont) + height
    }

    pub(crate) fn body_floor(&self) -> f32 {
        self.pages.last().map_or(self.top, |page| {
            page.items.iter().skip(self.page_items_start).fold(self.top, |bottom, item| match item {
                Placed::Lines { story: StoryRef::Body, .. } | Placed::Cell { story: StoryRef::Body, .. } => bottom.max(v_span(item).1),
                _ => bottom,
            })
        })
    }

    fn flush_notes(&mut self) {
        let fixed = self.mark_floor.take();
        let Some(first) = self.notes.first() else { return };
        let continuation = first.cont;
        let reserved = self.notes_h();
        let text_floor = fixed.unwrap_or_else(|| self.body_floor());
        let available = text_floor.max(self.bottom);
        let fits = reserved <= self.orig_bottom - available + EPSILON;
        let mut separator_y = if fits {
            let first_line = self.orig_bottom - reserved;
            if self.beneath { first_line.min(text_floor) } else { first_line }
        } else {
            available
        };

        let mut queue = std::mem::take(&mut self.notes).into_iter();
        let mut pen = separator_y + self.seps.sep_h(continuation);
        let mut visible = Vec::new();
        let mut notice = None;
        while let Some(note) = queue.next() {
            let space = self.orig_bottom - pen;
            if fits || note.h <= space + EPSILON {
                let start = pen;
                pen += note.h;
                visible.push((note, start));
                continue;
            }

            let must_draw = visible.is_empty();
            let room = space - self.seps.notice_h() + EPSILON;
            let last_fit = |cuts: &[f32]| cuts.partition_point(|&y| y <= room).checked_sub(1).and_then(|i| cuts.get(i)).copied();
            let split = last_fit(&note.kept_cuts()).or_else(|| {
                if !must_draw {
                    return None;
                }
                let options = note.cuts();
                last_fit(&options).or_else(|| options.first().copied())
            });
            if let Some(cut) = split {
                let (head, tail) = note.split(cut);
                notice = Some(pen + head.h);
                let start = pen;
                pen += head.h + self.seps.notice_h();
                visible.push((head, start));
                self.carry.push(tail);
            } else if must_draw {
                let start = pen;
                pen += note.h;
                visible.push((note, start));
            } else {
                self.carry.push(note);
            }
            self.carry.extend(queue);
            break;
        }

        let shift = if !fits && !self.beneath { (self.orig_bottom - pen).max(0.) } else { 0. };
        separator_y += shift;
        let Some(page) = self.pages.last_mut() else { return };
        let x = self.sect.margin_left + self.sect.gutter;
        let template = self.seps.rule(continuation);
        let moved = |mut placed: Placed, y| {
            placed.translate(x, y);
            placed
        };
        if let Some(items) = template {
            page.items.extend(items.iter().cloned().map(|item| moved(item, separator_y)));
        } else {
            let width = if continuation { self.sect.text_width() } else { NOTE_SEP_W };
            let y = separator_y + NOTE_SEP * 0.5;
            page.items.push(Placed::Rule { x0: x, x1: x + width, y0: y, y1: y, border: Border::single(0.5) });
        }
        for (note, start) in visible {
            page.items.extend(note.into_items().into_iter().map(|item| moved(item, start + shift)));
        }
        if let Some((start, items)) = notice.zip(self.seps.notice()) {
            page.items.extend(items.iter().cloned().map(|item| moved(item, start + shift)));
        }
    }

    fn block_marker(&self) -> Option<usize> {
        let behind = self.underlay_len();
        self.pages.last().map(|p| p.items.len().saturating_sub(behind))
    }

    pub(crate) fn mark_block(&mut self) {
        self.block_marks.extend(self.block_marker());
    }

    pub(crate) fn unmark_block(&mut self) {
        if self.block_marker() == self.block_marks.last().copied() {
            self.block_marks.pop();
        }
    }

    fn apply_valign(&mut self) {
        let alignment = std::mem::replace(&mut self.page_valign, PageVAlign::Top);
        if self.web || alignment == PageVAlign::Top {
            return;
        }
        let time_to_justify = alignment == PageVAlign::Justify && self.column_count() <= 1;
        let behind = self.underlay_len();
        let free = (self.orig_bottom - self.notes_h() - self.y).max(0.);
        let first = self.page_items_start;
        let Some(sheet) = self.pages.last_mut() else { return };
        if time_to_justify {
            if free == 0.0 {
                return;
            }
            let boundary = sheet.items.len().saturating_sub(behind);
            let cuts = &mut self.block_marks;
            // This list belongs to the closed page. Reuse the allocation the
            // pass made while placing blocks instead of collecting another.
            cuts.retain(|&mark| first < mark && mark < boundary);
            cuts.sort_unstable();
            cuts.dedup();
            let extra = free / cuts.len().max(1) as f32;
            for (rank, &cut) in cuts.iter().enumerate() {
                let start = cut.saturating_add(behind);
                let stop = cuts.get(rank + 1).map_or(sheet.items.len(), |&next| next.saturating_add(behind));
                for placed in &mut sheet.items[start..stop] {
                    placed.translate(0., extra * (rank + 1) as f32);
                }
            }
        } else {
            let shift = match alignment {
                PageVAlign::Bottom => free,
                PageVAlign::Center => free * 0.5,
                _ => return,
            };
            sheet.items.iter_mut().skip(first).for_each(|item| item.translate(0., shift));
        }
    }

    pub(crate) fn take_back_break_page(&mut self) -> bool {
        if !self.breaks.after_break_marker() || self.pages.len() <= 1 || !self.notes.is_empty() || !self.at_top() {
            return false;
        }
        if self.pages.last().is_none_or(|page| page.items.len() != self.page_items_start) {
            return false;
        }
        self.pages.pop();
        self.layers.pop();
        self.breaks.take_page_marker();
        self.number = self.number.saturating_sub(1);
        self.page_items_start = self.pages.last().map_or(0, |page| page.items.len());
        true
    }

    pub(crate) fn finish_page(&mut self) {
        self.close_column_lines();
        self.apply_valign();
        self.flush_notes();
    }

    pub(crate) fn new_page(&mut self, first_block: usize, body_top: f32) {
        self.finish_page();
        let section = self.sect;
        self.beneath = self.sect_beneath;
        self.excl.clear();
        if let Some(objects) = self.early.get(&self.pages.len()) {
            self.excl.extend(objects.iter().map(|(_, _, area)| area.clone()));
        }
        self.seeded = self.excl.len();
        self.framed.clear();
        self.float_tables.clear();
        if section.line_numbers.as_ref().is_some_and(|cfg| cfg.restart == LineNumberRestart::Page) {
            self.line_no = 0;
        }
        self.number = self.restart_at.take().unwrap_or_else(|| self.number.saturating_add(1));
        let bottom = self.body_bottom(body_top);
        self.leading_floor = self.foot_top.min(section.page_h - section.margin_bottom.abs());
        let body = Rect::new(section.margin_left + section.gutter, body_top, section.text_width(), (bottom - body_top).max(36.));
        let physical_h = if self.web { CONTINUOUS_H } else { section.page_h };
        self.pages.push(Page {
            w: section.page_w,
            h: physical_h,
            number: self.number,
            section: self.sect_idx,
            body,
            first_block,
            sect_frames: vec![(self.sect_idx, Arc::new(section.clone()))],
            ..Page::default()
        });
        self.layers.push(layers::Layers::default());
        self.page_items_start = 0;
        self.block_marks.clear();
        self.page_valign = section.valign;
        self.top = body_top;
        self.page_top = body_top;
        self.prev_at_top = false;
        self.y = body_top;
        self.max_y = body_top;
        self.content_bottom = body_top;
        self.orig_bottom = if self.web { CONTINUOUS_BOTTOM } else { bottom };
        if !self.web && !self.carry.is_empty() {
            self.notes = std::mem::take(&mut self.carry);
        }
        self.cap_columns();
        self.columns.start(section, self.pages.len(), first_block, body_top, self.web);
    }

    pub(crate) fn cap_columns(&mut self) {
        let limit = self.balance.filter(|(index, _)| index.saturating_add(1) == self.pages.len());
        self.bottom = limit.map_or_else(|| self.uncapped_bottom(), |(_, height)| self.uncapped_bottom().min(self.top + height));
    }

    pub(crate) fn at_margin(&self) -> bool {
        self.leading_floor - EPSILON <= self.bottom
    }

    fn body_bottom(&self, top: f32) -> f32 {
        let section = self.sect;
        if section.margin_bottom < 0. {
            section.page_h + section.margin_bottom
        } else {
            let declared = section.page_h - section.margin_bottom;
            declared.min((self.foot_top - gap(section.footer_gap)).max(top + 36.))
        }
    }

    pub(crate) fn next_room(&self, body_top: f32) -> f32 {
        match (self.columns.next().is_some(), self.web) {
            (true, _) => self.uncapped_bottom() - self.top,
            (_, true) => CONTINUOUS_BOTTOM - body_top,
            _ => self.body_bottom(body_top) - self.stack_h(&self.carry) - body_top,
        }
    }

    pub(crate) fn uncapped_bottom(&self) -> f32 {
        self.orig_bottom - self.notes_h()
    }

    pub(crate) fn text_bottom(&self) -> f32 {
        let Self { y, max_y, .. } = *self;
        f32::max(y, max_y)
    }

    pub(crate) fn page(&mut self) -> Option<&mut Page> {
        self.pages.last_mut()
    }
}

fn gap(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0., 1584.) } else { 0. }
}

pub(crate) fn item_bottom(y: f32, para: &ParaLayout, l0: usize, l1: usize) -> Option<f32> {
    let lines = para.lines.get(l0..l1)?;
    let last = lines.last()?;
    Some(y + last.top + last.height - lines.first()?.top)
}

pub(crate) fn body_top_for(ctx: &mut Ctx, section: &SectionProps, header: Option<u32>) -> f32 {
    let margin = section.margin_top;
    if margin < 0. {
        return -margin;
    }
    let Some((id, stories)) = header.and_then(|id| ctx.doc.parts.get(&id).map(|p| (id, &p.blocks))) else { return margin };
    let frame = PageFrame::new(section, 1, ctx.mirror).at(section.margin_left + section.gutter, section.header);
    let saved = std::mem::replace(&mut ctx.track_totals, false);
    let (layout, ..) = with_pin(ctx, id, section, 1, None, |ctx| {
        layout_box(ctx, BoxInput::other(StoryRef::part(id), stories, section.text_width(), 0, Some(frame)))
    });
    ctx.track_totals = saved;
    if !has_band_content(&layout.items) {
        return margin;
    }
    margin.max(section.header + layout.height + gap(section.header_gap))
}

pub(crate) fn foot_top_for(ctx: &mut Ctx, section: &SectionProps, footer: Option<u32>) -> f32 {
    let Some((id, part)) = footer.and_then(|id| ctx.doc.parts.get(&id).map(|p| (id, p))) else { return f32::MAX };
    let story = StoryRef::part(id);
    let saved = std::mem::replace(&mut ctx.track_totals, false);
    let (layout, ..) =
        with_pin(ctx, id, section, 1, None, |ctx| layout_box(ctx, BoxInput::other(story, &part.blocks, section.text_width(), 0, None)));
    ctx.track_totals = saved;
    if !has_band_content(&layout.items) {
        return f32::MAX;
    }
    let reference = section.page_h - section.footer - layout.height;
    let mut cells = Vec::new();
    for item in &layout.items {
        if let Placed::Cell { story: cell_story, table, rect, .. } = item
            && *cell_story == story
            && let [index] = table.0.as_slice()
            && rect.y.is_finite()
            && part.blocks.get(*index as usize).is_some_and(|block| matches!(block.as_ref(), Block::Grid(t) if t.props.float.is_none()))
        {
            cells.push(rect);
        }
    }
    if cells.is_empty() {
        return reference;
    }
    // Only the flowing table at a horizontal rule's height can extend the
    // footer's occupied height. Search by row before testing horizontal fit.
    cells.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
    layout
        .items
        .iter()
        .filter_map(|item| {
            let Placed::Rule { x0, x1, y0, y1, border } = item else { return None };
            if !border.is_visible() || (y0 - y1).abs() >= EPSILON || !y0.is_finite() {
                return None;
            }
            let start = cells.partition_point(|rect| rect.y < y0 - EPSILON);
            let row = cells[start..].iter().take_while(|rect| rect.y <= y0 + EPSILON);
            row.filter(|rect| (rect.y - y0).abs() < EPSILON)
                .any(|rect| *x0 <= rect.x + EPSILON && *x1 >= rect.right() - EPSILON)
                .then(|| reference + y0 - border.metrics.width * 0.5)
        })
        .fold(reference, f32::min)
}

#[derive(Clone, Copy)]
enum SheetSide {
    Odd,
    Even,
    MirroredEven,
}

#[derive(Clone, Copy)]
pub(crate) struct PageFrame<'a> {
    pub(crate) sect: &'a SectionProps,
    /// Rendered body bounds for floating objects anchored to margins.
    pub(crate) margin_area: Option<(f32, f32)>,
    pub(crate) origin: (f32, f32),
    side: SheetSide,
}

impl<'a> PageFrame<'a> {
    pub(crate) fn new(sect: &'a SectionProps, number: u32, mirror: bool) -> Self {
        let side = match (number.is_multiple_of(2), mirror) {
            (false, _) => SheetSide::Odd,
            (true, false) => SheetSide::Even,
            (true, true) => SheetSide::MirroredEven,
        };
        Self { sect, origin: (0.0, 0.0), margin_area: None, side }
    }

    pub(crate) fn at(mut self, x: f32, y: f32) -> Self {
        self.origin = (x, y);
        self
    }

    pub(crate) fn with_margins(mut self, area: Option<(f32, f32)>) -> Self {
        self.margin_area = area;
        self
    }

    pub(crate) fn even(&self) -> bool {
        !matches!(self.side, SheetSide::Odd)
    }

    pub(crate) fn sides(&self) -> (f32, f32, f32) {
        let inner = self.sect.margin_left + self.sect.gutter;
        let outer = self.sect.margin_right;
        let delta = outer - inner;
        match self.side {
            SheetSide::MirroredEven if delta.is_finite() => (outer, inner, delta),
            _ => (inner, outer, 0.),
        }
    }

    pub(crate) fn h_align(frame: Option<&Self>, requested: Option<FloatAlign>) -> Option<FloatAlign> {
        if !frame.is_some_and(Self::even) {
            return requested;
        }
        requested.map(|side| match side {
            FloatAlign::Inside => FloatAlign::End,
            FloatAlign::Outside => FloatAlign::Start,
            side => side,
        })
    }
}

pub(crate) fn margin_y(frame: &PageFrame) -> (f32, f32) {
    if let Some((top, end)) = frame.margin_area {
        return (top, (end - top).max(18.));
    }
    let section = frame.sect;
    (section.margin_top.abs(), section.text_height())
}

pub(crate) fn page_frame<'a>(builder: &PageBuilder<'a>, mirror: bool) -> PageFrame<'a> {
    PageFrame::new(builder.sect, builder.number, mirror)
}

#[cfg(test)]
#[test]
fn page_border_respects_layer_edge_offset_and_section_page() {
    use document::{props::Borders, section::PageBorderSettings};
    let ink = {
        let (value_space, value_color, mut stroke) = (14., Some(Rgb(24, 73, 116)), Border::single(1.));
        stroke.metrics.space = value_space;
        stroke.color = value_color;
        stroke
    };
    let body = Rect::new(92., 68., 220., 300.);
    let make_page =
        |index| Page { section: index, w: 420., h: 576., body, items: vec![Placed::Fill { rect: body, color: Rgb::WHITE }], ..Page::default() };
    for (selection, background, expected) in
        [(PageBorderPages::First, true, [true, false, true]), (PageBorderPages::AfterFirst, false, [false, true, false])]
    {
        let section = SectionProps {
            page_borders: Some(Borders::box_(ink)),
            page_border_settings: PageBorderSettings { pages: selection, from_page: background, behind: background, ..PageBorderSettings::default() },
            ..SectionProps::default()
        };
        let mut view = [make_page(0), make_page(0), make_page(1)];
        decorate_pages(&mut view, &[(0, &section), (2, &section)], true, true);
        for (page, decorated) in view.iter().zip(expected) {
            assert_eq!(page.items.len() > 1, decorated);
            if decorated {
                let index = usize::from(!background);
                let y = if background { 14. } else { 54. };
                assert!(matches!(page.items[index], Placed::Rule { y0, y1, .. } if y0 == y && y1 == y));
            }
            assert!(matches!(page.items[if decorated && background { page.items.len() - 1 } else { 0 }], Placed::Fill { .. }));
        }
    }
}
