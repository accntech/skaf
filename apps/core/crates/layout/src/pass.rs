//! Drive pagination, including section transitions and retries for dependent fields.
#[path = "balance.rs"]
mod balance;

use super::{
    Arc, Block, DocLayout, Document, FieldCtx, HashMap, InlineObject, LayoutOptions, Page, Paragraph, Path, SectionProps, SectionStart, StoryRef,
    TextDirection, ViewMode, balloons, boxes,
    cache::{LayoutCache, Totals, env_hash, hash_of},
    ctx::{Ctx, Pass, Retry, with_pct_base},
    fields::{BOOKMARK_NOT_DEFINED, BookmarkPages},
    floats::{EarlyFloats, early_covered, left_out_objects, share_base},
    flow::{OutlinePass, place_outline_para, place_para},
    headers::{self, HfLinks},
    notes::{MAX_NOTE_PAGES, NoteSeps, note_info, place_endnotes},
    page::{PageBuilder, PageFrame, body_top_for, foot_top_for, item_bottom},
    para,
    placed::Placed,
    table_flow::place_table,
    textbox, vertical,
};

use document::{
    PartKind,
    para::{SizeFrom, Wrap},
    section::{LineNumberRestart, NotePos, NumFormat, PageVAlign},
};
use std::collections::VecDeque;

use crate::settings::SheetMode;

impl SheetMode {
    fn continuous(self) -> bool {
        self == Self::Continuous
    }

    fn reshape(self, source: &SectionProps, opts: &LayoutOptions) -> Option<SectionProps> {
        if self == Self::Print {
            return None;
        }
        let fit = |n: f32, fallback| if n.is_finite() { n.clamp(144., 20_000.) } else { fallback };
        let mut shape = SectionProps {
            page_w: fit(opts.web_width, 300.),
            columns: Default::default(),
            valign: PageVAlign::Top,
            margin_top: 18.,
            margin_right: 18.,
            margin_left: 18.,
            gutter: 0.,
            ..source.clone()
        };
        if self == Self::Read {
            shape.page_h = fit(opts.read_height, 500.);
            shape.margin_bottom = 18.;
            shape.page_borders = None;
            shape.line_numbers = None;
        }
        Some(shape)
    }
}

fn initialize<'a>(
    doc: &'a Document,
    cache: &'a mut LayoutCache,
    opts: &'a LayoutOptions,
    (where_notes, where_marks, totals): (&HashMap<u32, usize>, Option<&Arc<BookmarkPages>>, &Totals),
) -> Ctx<'a> {
    let notes = note_info(doc, opts.hides_deleted(StoryRef::Body), where_notes);
    let mut note_values: Vec<_> = notes.iter().map(|(&part, note)| (part, note.label.0, note.label.1)).collect();
    note_values.sort_unstable_by_key(|p| p.0);
    let inputs = FieldCtx {
        notes: Arc::new(notes),
        section: 1,
        section_pages: totals.section(0),
        page: 1,
        pages: totals.pages,
        author: doc.core.creator.as_str().into(),
        title: doc.core.title.as_str().into(),
        filename: opts.filename.clone().unwrap_or_default(),
        filepath: opts.filepath.clone().unwrap_or_default(),
        bookmark_pages: where_marks.cloned().unwrap_or_default(),
        bookmarks_key: headers::marks_key(where_marks.map(AsRef::as_ref)),
        bookmark_error: opts.bookmark_error.clone().unwrap_or_else(|| BOOKMARK_NOT_DEFINED.into()),
        bookmarks: if opts.output_page_refs { Arc::new(headers::bookmark_names(doc)) } else { Arc::default() },
        output: opts.output_page_refs && where_marks.is_some(),
        autofill_fields: opts.autofill_fields,
        ..FieldCtx::default()
    };
    Ctx::new(doc, cache, opts, inputs, hash_of(&note_values))
}

fn suppress_marks(ctx: &mut Ctx, sections: &[(usize, &SectionProps)]) {
    let doc = ctx.doc;
    let empty = |at| doc.body.get(at).and_then(|block: &Arc<Block>| block.as_para()).filter(|p| p.text.is_empty());
    for (left, right) in sections.iter().zip(sections.iter().skip(1)) {
        let index = left.0;
        if right.1.start != SectionStart::Continuous || empty(index).is_none() {
            continue;
        }
        let consecutive = index.checked_sub(1).and_then(empty).is_some_and(|previous| previous.section.is_some());
        if consecutive {
            ctx.stacked_marks.push(index);
        } else {
            ctx.quiet_marks.push(index);
        }
    }
    if !ctx.opts.show_hidden {
        for (index, p) in doc.body.iter().enumerate().filter_map(|(index, block)| block.as_para().map(|p| (index, p))) {
            if p.mark.hidden == Some(true) && p.plain_text().is_empty() && !has_content(doc, ctx.opts, p) {
                ctx.quiet_marks.push(index);
            }
        }
    }
    ctx.quiet_marks.sort_unstable();
    ctx.quiet_marks.dedup();
}

fn has_content(doc: &Document, opts: &LayoutOptions, p: &Paragraph) -> bool {
    if p.objects.is_empty() {
        return false;
    }
    let hidden = left_out_objects(doc, p, None, opts.show_hidden, opts.hides_deleted(StoryRef::Body));
    p.objects.iter().enumerate().filter(|(slot, _)| !hidden(*slot)).any(|(_, object)| {
        if matches!(object, InlineObject::NoteRef { .. }) || (object.frame().is_some() && !object.is_floating()) {
            return true;
        }
        if let InlineObject::Field { code, .. } = object {
            return *code != opts.field_codes
                || object
                    .legacy_form_view()
                    .is_some_and(|field| field.checkbox().is_some() || field.shown_text().is_some_and(|value| !value.is_empty()));
        }
        false
    })
}

/// Reference box for converting a floating object's relative size to points.
pub fn share_base_on(doc: &Document, page: &Page, si: Option<usize>, opts: &LayoutOptions, from: SizeFrom, across: bool) -> f32 {
    let sections;
    let sect = if let Some(index) = si {
        let frames = &page.sect_frames;
        frames.iter().rfind(|(section, _)| *section <= index).or(frames.first()).map(|(_, s)| s.as_ref())
    } else {
        sections = doc.sections();
        sections.get(page.section).map(|(_, s)| *s)
    };
    let Some(sect) = sect else { return 0. };
    let print = opts.view.sheets() == SheetMode::Print;
    let binding;
    let sect = if print && si.is_none() {
        binding = sect.binding_geometry(&doc.settings);
        binding.as_ref()
    } else {
        sect
    };
    let mirror = doc.settings.mirror_margins && print;
    share_base(&PageFrame::new(sect, page.number, mirror), from, across)
}

fn builder<'a>(geometry: &'a SectionProps, format: NumFormat, wrap: &'a EarlyFloats, mode: SheetMode, settle: bool) -> PageBuilder<'a> {
    PageBuilder {
        sect: geometry,
        sect_idx: 0,
        number: 0,
        restart_at: None,
        page_format: format,
        web: mode.continuous(),
        columns: Default::default(),
        frame_column: None,
        y: 0.,
        top: 0.,
        bottom: 0.,
        page_top: 0.,
        orig_bottom: 0.,
        leading_floor: 0.,
        foot_top: f32::MAX,
        notes: Vec::new(),
        carry: Vec::new(),
        sect_beneath: false,
        beneath: false,
        seps: NoteSeps::default(),
        mark_floor: None,
        prev: None,
        after_break_mark: false,
        prev_at_top: false,
        joint: None,
        next_starts_page: false,
        line_no: 0,
        para_end: None,
        col_break_page: None,
        page_items_start: 0,
        block_marks: Vec::new(),
        page_valign: PageVAlign::Top,
        layers: Vec::new(),
        max_y: 0.,
        content_bottom: 0.,
        balance: None,
        relaxed: false,
        early: wrap,
        excl: Vec::new(),
        seeded: 0,
        framed: Vec::new(),
        float_tables: Vec::new(),
        settle,
        pages: Vec::new(),
    }
}

#[cfg(test)]
pub(super) fn with_flow_page(doc: &Document, test: impl FnOnce(&mut Ctx<'_>, &mut PageBuilder<'_>)) {
    let mut cache = LayoutCache::new();
    let options = LayoutOptions::default();
    let early = EarlyFloats::new();
    let sect = &doc.last_section;
    let mut ctx = initialize(doc, &mut cache, &options, (&HashMap::new(), None, &Totals::first_guess(1)));
    let mut page = builder(sect, sect.page_num_format, &early, SheetMode::Print, false);
    page.new_page(0, sect.margin_top);
    test(&mut ctx, &mut page);
}

struct Architecture<'a> {
    index: usize,
    shape: &'a SectionProps,
    previous: Option<&'a SectionProps>,
    format: NumFormat,
    start: SectionStart,
    rotation: TextDirection,
    following: Option<SectionStart>,
}

#[derive(Clone, Copy)]
struct Margins {
    top: f32,
    foot: f32,
}

impl<'a> Architecture<'a> {
    fn set_fields(&self, ctx: &mut Ctx, totals: &Totals) {
        ctx.fields.section = (self.index.saturating_add(1)).min(u32::MAX as usize) as u32;
        ctx.fields.section_pages = totals.section(self.index);
        ctx.fields.page_format = self.format;
    }

    fn set_section(&self, page: &mut PageBuilder<'a>) {
        page.sect = self.shape;
        page.sect_idx = self.index;
        page.page_format = self.format;
    }

    fn measure_margins(&self, ctx: &mut Ctx, hf: &HfLinks, mode: SheetMode) -> (Margins, Margins) {
        let shape = self.shape;
        ctx.fields.page_format = shape.page_num_format;
        if mode != SheetMode::Print || self.rotation.is_turned() {
            let fixed = Margins { top: shape.margin_top.abs(), foot: f32::MAX };
            return (fixed, fixed);
        }
        let head = hf.heads.set(self.index);
        let foot = hf.feet.set(self.index);
        let mut top = |id| with_pct_base(ctx, hf.defining_width(false, self.index, id), |c| body_top_for(c, shape, id));
        let ordinary_top = top(head.default);
        let first_top = if shape.title_page { top(head.first) } else { ordinary_top };
        let mut bottom = |id| with_pct_base(ctx, hf.defining_width(true, self.index, id), |c| foot_top_for(c, shape, id));
        let ordinary_foot = bottom(foot.default);
        let first_foot = if shape.title_page { bottom(foot.first) } else { ordinary_foot };
        let ordinary = Margins { top: ordinary_top, foot: ordinary_foot };
        let first = Margins { top: first_top, foot: first_foot };
        (ordinary, first)
    }

    fn begins_page(&self, page: &PageBuilder, prior: TextDirection) -> bool {
        page.pages.is_empty() || self.start != SectionStart::Continuous || self.rotation != prior
    }

    fn can_balance(&self, page: &PageBuilder) -> bool {
        let allowed = match (self.shape.balance_columns, self.following) {
            (Some(false), _) => false,
            (Some(true), None) | (_, Some(SectionStart::Continuous)) => true,
            _ => false,
        };
        allowed && !page.web && page.column_count() > 1 && self.shape.valign == PageVAlign::Top
    }
}

fn blank_previous<'a>(ctx: &mut Ctx, page: &mut PageBuilder<'a>, hf: &HfLinks<'a>, upcoming: &Architecture<'a>, block: usize, totals: &Totals) {
    let Some(index) = upcoming.index.checked_sub(1) else { return };
    let Some(shape) = upcoming.previous else { return };
    page.sect = shape;
    page.sect_idx = index;
    (page.page_format, ctx.fields.page_format) = (shape.page_num_format, shape.page_num_format);
    let top = body_top_for(ctx, shape, hf.heads.set(index).default);
    page.foot_top = foot_top_for(ctx, shape, hf.feet.set(index).default);
    let doc = ctx.doc;
    let old_seps = if doc.footnote_separators.is_empty() {
        None
    } else {
        let saved = (ctx.fields.section, ctx.fields.section_pages);
        ctx.fields.section = (index.saturating_add(1)).min(u32::MAX as usize) as u32;
        ctx.fields.section_pages = totals.section(index);
        let separators = NoteSeps::new(ctx, &doc.footnote_separators, shape.text_width());
        (ctx.fields.section, ctx.fields.section_pages) = saved;
        Some(std::mem::replace(&mut page.seps, separators))
    };
    let previous = std::mem::replace(&mut page.sect_beneath, doc.note_options(shape, false).pos == NotePos::BeneathText);
    page.new_page(block, top);
    page.finish_page();
    page.sect_beneath = previous;
    if let Some(seps) = old_seps {
        page.seps = seps;
    }
    upcoming.set_section(page);
    ctx.fields.page_format = upcoming.format;
}

struct Traversal {
    block: usize,
    prev_rotation: TextDirection,
    after_endnotes: bool,
    thrown_boxes: usize,
    endnotes: VecDeque<(u32, usize)>,
}

impl Traversal {
    fn new(ctx: &Ctx) -> Self {
        let mut notes: Vec<_> = ctx
            .fields
            .notes
            .iter()
            .filter(|&(id, _)| ctx.doc.parts.get(id).is_some_and(|part| part.kind == PartKind::Endnote))
            .map(|(&id, note)| (note.location.ordinal, id, note.location.section))
            .collect();
        notes.sort_unstable();
        Self {
            block: 0,
            prev_rotation: TextDirection::Horizontal,
            after_endnotes: false,
            thrown_boxes: 0,
            endnotes: notes.into_iter().map(|(_, id, section)| (id, section)).collect(),
        }
    }

    fn open<'a>(&mut self, ctx: &mut Ctx<'a>, page: &mut PageBuilder<'a>, section: &Architecture<'a>, totals: &Totals, mode: SheetMode) -> Margins {
        let on_new_page = section.begins_page(page, self.prev_rotation);
        if !mode.continuous() && !page.pages.is_empty() && on_new_page {
            page.finish_page();
        }
        let doc = ctx.doc;
        ctx.grid = para::Grid::default();
        section.set_section(page);
        page.sect_beneath = doc.note_options(section.shape, false).pos == NotePos::BeneathText;
        ctx.fields.page_format = section.format;
        // Set the section fields after measuring the separator, which still
        // carries the incoming page's field context.
        if !mode.continuous() && !doc.footnote_separators.is_empty() {
            page.seps = NoteSeps::new(ctx, &doc.footnote_separators, section.shape.text_width());
        }
        section.set_fields(ctx, totals);
        let hf = Arc::clone(&ctx.hf);
        let (ordinary, first) = section.measure_margins(ctx, &hf, mode);
        ctx.fields.page_format = section.format;
        ctx.grid = para::Grid::of(doc, section.shape);
        if section.shape.line_numbers.as_ref().is_some_and(|numbering| numbering.restart == LineNumberRestart::Section) {
            page.line_no = 0;
        }

        match (mode.continuous(), section.index > 0, on_new_page) {
            (true, true, _) => {}
            (_, _, true) => {
                if !mode.continuous() {
                    page.take_back_break_page();
                }
                let settings = &doc.settings;
                let (blank, restart) = headers::section_side(
                    section.start,
                    section.shape.page_num_start,
                    page.number,
                    page.pages.len(),
                    settings.even_odd_headers,
                    settings.mirror_margins,
                );
                if blank && !mode.continuous() {
                    blank_previous(ctx, page, &hf, section, self.block, totals);
                }
                if let Some(restart) = restart {
                    page.restart_at = Some(restart);
                }
                page.foot_top = first.foot;
                page.new_page(self.block, first.top);
            }
            (_, _, false) => page.continue_section(self.block, self.after_endnotes),
        }
        self.prev_rotation = section.rotation;
        page.foot_top = ordinary.foot;
        page.col_break_page = None;
        page.next_starts_page = !mode.continuous() && section.following.is_some_and(|kind| kind != SectionStart::Continuous);
        ordinary
    }

    fn traverse<'a>(&mut self, ctx: &mut Ctx, page: &mut PageBuilder<'a>, outline: Option<&OutlinePass>, end: usize, top: f32, rebalance: bool) {
        let mut candidate = rebalance.then(|| (self.block, balance::Checkpoint::new(page, ctx)));
        for at in self.block..end {
            let before = candidate.as_ref().map(|_| balance::Checkpoint::new(page, ctx));
            page.mark_block();
            place(ctx, page, outline, at, top);
            if let Some(state) = before.filter(|state| state.page_count() != page.pages.len()) {
                candidate = Some((at, state));
            }
        }
        if end > self.block {
            self.block = end;
        }
        if let Some((first, state)) = candidate {
            self.thrown_boxes += balance::columns(ctx, page, first..self.block, &state, top);
        }
    }

    fn end_section(&mut self, ctx: &mut Ctx, page: &mut PageBuilder, sect: &Architecture) {
        self.after_endnotes = false;
        if page.pages.is_empty() || ctx.doc.note_options(sect.shape, true).pos != NotePos::SectEnd {
            return;
        }
        let mut ids = Vec::new();
        while let Some((id, _)) = self.endnotes.front().copied().filter(|&(_, section)| section <= sect.index) {
            self.endnotes.pop_front();
            ids.push(id);
        }
        self.after_endnotes = !ids.is_empty();
        place_endnotes(ctx, page, ids, self.block.saturating_sub(1));
    }
}

fn place(ctx: &mut Ctx, page: &mut PageBuilder, outline: Option<&OutlinePass>, index: usize, top: f32) {
    let Some(block) = ctx.doc.body.get(index).map(AsRef::as_ref) else { return };
    match block {
        Block::Text(p) => {
            if let Some(outline) = outline {
                place_outline_para(ctx, page, p, index, outline);
            } else {
                place_para(ctx, page, p, index, top);
            }
            if p.section.is_some() {
                ctx.counters.section_break(&ctx.doc.numbering);
            }
        }
        Block::Grid(table) => {
            if !outline.is_some_and(|state| state.hidden.get(index) == Some(&true)) {
                place_table(ctx, page, table, index, top);
            }
        }
    }
}

fn flush_pages(mut page: PageBuilder, doc: &Document, shape: &SectionProps, mode: SheetMode, sections: &[(usize, &SectionProps)]) -> Vec<Page> {
    if page.pages.is_empty() {
        page.new_page(0, shape.margin_top.abs());
    }
    page.finish_page();
    for _ in 0..MAX_NOTE_PAGES {
        if page.carry.is_empty() {
            break;
        }
        page.new_page(doc.body.len().saturating_sub(1), page.top);
        page.finish_page();
    }
    page.carry.clear();
    let mut sheets = page.into_paint_order();
    for sheet in &mut sheets {
        boxes::join_shading(&mut sheet.items, &mut sheet.reading);
        if !mode.continuous()
            && let Some(&(_, source)) = sections.get(sheet.section)
        {
            vertical::turn_page(sheet, source.text_direction, source);
        }
    }
    if mode.continuous()
        && let Some(sheet) = sheets.first_mut()
    {
        let height = sheet
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Lines { y, para, l0, l1, .. } => item_bottom(*y, para, *l0, *l1),
                _ => None,
            })
            .fold(0., f32::max);
        sheet.h = height + 36.;
    }
    sheets
}

fn rewrap(ctx: &mut Ctx, prior: &EarlyFloats, pages: &[Page], discover: bool) -> Option<EarlyFloats> {
    let mut by_object: Vec<_> = ctx.floats_above.drain().filter_map(|(key, found)| Some((key, found?))).collect();
    by_object.sort_unstable_by_key(|(key, _)| *key);
    let mut update = EarlyFloats::new();
    for ((block, object), (page, area)) in by_object {
        update.areas.entry(page).or_default().push((block, object, area));
    }
    let mut seeded: HashMap<usize, usize> = HashMap::new();
    for (&page, areas) in &prior.areas {
        for &(anchor, object, _) in areas {
            let through = ctx
                .doc
                .body
                .get(anchor)
                .and_then(|block| block.as_para())
                .and_then(|p| p.objects.get(object))
                .and_then(InlineObject::frame)
                .is_some_and(|(_, _, f)| f.wrap == Wrap::Through);
            if through {
                seeded.entry(anchor).and_modify(|existing| *existing = (*existing).min(page)).or_insert(page);
            }
        }
    }
    for (page, sheet) in pages.iter().enumerate() {
        if seeded.is_empty() {
            break;
        }
        for item in &sheet.items {
            let Placed::Lines { story: StoryRef::Body, path, l0: 0, .. } = item else { continue };
            let [block] = path.0.as_slice() else { continue };
            let index = *block as usize;
            if seeded.remove(&index).is_some_and(|old| page > old) {
                update.anchor_pages.insert(index, page);
            }
        }
    }
    if !update.anchor_pages.is_empty() || discover && !early_covered(&update, prior) { Some(update) } else { None }
}

fn headers_and_footers(ctx: &mut Ctx, sheets: &mut [Page], sections: &[(usize, &SectionProps)], found: &Totals) {
    ctx.track_totals = false;
    if headers::headers_footers_refer_to_pages(ctx.doc) {
        let bookmarks = headers::bookmark_pages(ctx.doc, sheets, sections);
        ctx.fields.bookmarks_key = headers::marks_key(Some(&bookmarks));
        ctx.fields.bookmark_pages = Arc::new(bookmarks);
        ctx.fields.output = ctx.opts.output_page_refs;
    }
    headers::headers_footers(ctx, sheets, sections, found);
    if ctx.doc.settings.mirror_margins {
        headers::mirror_even_pages(sheets, sections);
    }
    super::page::decorate_pages(sheets, sections, true, true);
}

fn maintain_cache(cache: &mut LayoutCache) {
    let retained = cache.used.len();
    if cache.paras.len().saturating_add(cache.measures.len()) <= retained.saturating_add(retained.clamp(512, 1024)) {
        return;
    }
    let LayoutCache { paras, measures, used, .. } = cache;
    paras.retain(|key, _| used.contains(key));
    measures.retain(|key, _| used.contains(key));
    for (len, capacity, floor, data) in
        [(paras.len(), paras.capacity(), 512, 0), (measures.len(), measures.capacity(), 256, 1), (used.len(), used.capacity(), 512, 2)]
    {
        if capacity > len.max(floor).saturating_mul(4) {
            match data {
                0 => paras.shrink_to(len.saturating_mul(2)),
                1 => measures.shrink_to(len.saturating_mul(2)),
                _ => used.shrink_to(len.saturating_mul(2)),
            }
        }
    }
}

fn index_pages(sheets: &[Page]) -> HashMap<(StoryRef, Path), Vec<(usize, usize)>> {
    let mut output = HashMap::<_, Vec<_>>::new();
    for (sheet, page) in sheets.iter().enumerate() {
        for (slot, placed) in page.items.iter().enumerate() {
            if let Placed::Lines { story, path, .. } = placed {
                output.entry((*story, path.clone())).or_default().push((sheet, slot));
            }
        }
    }
    output
}

pub(crate) fn layout_pass(
    doc: &Document,
    cache: &mut LayoutCache,
    opts: &LayoutOptions,
    (note_pages, marks, chain_pages): (&HashMap<u32, usize>, Option<&Arc<BookmarkPages>>, &Arc<textbox::ChainPages>),
    totals: &Totals,
    retry_totals: bool,
    (early, retry_wrap): (&EarlyFloats, bool),
) -> Pass {
    let environment = env_hash(doc, cache, opts);
    if cache.env != environment {
        cache.paras.clear();
        cache.measures.clear();
        cache.env = environment;
    }
    cache.used.clear();

    let mode = opts.view.sheets();
    let mut ctx = initialize(doc, cache, opts, (note_pages, marks, totals));
    ctx.chains = textbox::Chains::with_pages(Arc::clone(chain_pages));
    ctx.mirror = doc.settings.mirror_margins && mode == SheetMode::Print;
    let hf = Arc::clone(&ctx.hf);
    let section_geometry = hf.page_sections();
    let sections = section_geometry.as_ref();
    suppress_marks(&mut ctx, sections);
    let defaults = SectionProps::default();
    let original = sections.first().map_or(&defaults, |&(_, s)| s);
    let reflow = mode.reshape(original, opts);
    let initial = reflow.as_ref().unwrap_or(original);
    let mut turn_shapes = Vec::new();
    if !mode.continuous() {
        turn_shapes.extend(sections.iter().map(|&(_, source)| {
            source.text_direction.is_turned().then(|| {
                ctx.fields.page_format = source.page_num_format;
                let top = body_top_for(&mut ctx, source, source.headers.default);
                vertical::unturned_sect(source, top)
            })
        }));
    }
    let outline_default = crate::outline::OutlineView::default();
    let outline = (opts.view == ViewMode::Outline).then(|| OutlinePass::new(doc, opts.outline.as_ref().unwrap_or(&outline_default)));
    let mut page = builder(initial, original.page_num_format, early, mode, mode == SheetMode::Print && !retry_wrap);
    let mut walk = Traversal::new(&ctx);
    for (index, &(last, source)) in sections.iter().enumerate() {
        let shape = turn_shapes.get(index).and_then(Option::as_ref).or(reflow.as_ref()).unwrap_or(source);
        let section = Architecture {
            index,
            shape,
            previous: index.checked_sub(1).map(|prev| sections[prev].1),
            rotation: if reflow.is_some() { TextDirection::Horizontal } else { source.text_direction },
            format: source.page_num_format,
            start: if index == 0 { SectionStart::NextPage } else { shape.start },
            following: sections.get(index + 1).map(|&(_, s)| s.start),
        };
        let margin = walk.open(&mut ctx, &mut page, &section, totals, mode);
        let balance = section.can_balance(&page);
        walk.traverse(&mut ctx, &mut page, outline.as_ref(), last.saturating_add(1).min(doc.body.len()), margin.top, balance);
        walk.end_section(&mut ctx, &mut page, &section);
    }
    if page.pages.is_empty() {
        page.new_page(0, initial.margin_top.abs());
    }
    let final_notes = walk.endnotes.into_iter().map(|(id, _)| id).collect();
    place_endnotes(&mut ctx, &mut page, final_notes, walk.block);
    let mut sheets = flush_pages(page, doc, initial, mode, sections);
    ctx.grid = para::Grid::default();
    if mode == SheetMode::Print {
        if (retry_wrap || !early.areas.is_empty())
            && let Some(wrap) = rewrap(&mut ctx, early, &sheets, retry_wrap)
        {
            return Pass::Continue(Retry::FloatPositions(wrap));
        }
        let measured = Totals::of(&sheets, sections);
        if ctx.uses_totals && retry_totals && measured != *totals {
            return Pass::Continue(Retry::PageCounts(measured));
        }
        headers_and_footers(&mut ctx, &mut sheets, sections, &measured);
    }
    let mut empty = Vec::new();
    for page in &mut sheets {
        empty.clear();
        boxes::join_shading(&mut page.header, &mut empty);
        empty.clear();
        boxes::join_shading(&mut page.footer, &mut empty);
    }
    maintain_cache(ctx.cache);
    let mut result = DocLayout { index: index_pages(&sheets), pages: sheets, ms: 0., text_boxes: 0 };
    if opts.comment_balloons && !mode.continuous() {
        balloons::add(&mut ctx, &mut result);
    }
    result.text_boxes = ctx.boxes.total().saturating_sub(walk.thrown_boxes);
    Pass::Break(result)
}

fn refresh_eligible(doc: &Document, cache: &mut LayoutCache, opts: &LayoutOptions) -> Option<f32> {
    let page = doc.last_section.binding_geometry(&doc.settings);
    if opts.view != ViewMode::Print
        || opts.comment_balloons
        || page.text_direction.is_turned()
        || page.line_numbers.is_some()
        || !doc.parts.is_empty()
        || !doc.footnote_separators.is_empty()
        || !doc.endnote_separators.is_empty()
        || !doc.body.iter().all(|block| block.as_para().is_some_and(|p| p.section.is_none() && p.objects.is_empty()))
    {
        return None;
    }
    let columns = page.column_boxes();
    let [(_, width)] = columns.as_slice() else { return None };
    (env_hash(doc, cache, opts) == cache.env).then_some(*width)
}

fn simple_geometry(old: &para::ParaLayout, count: usize) -> bool {
    count == old.lines.len()
        && count != 0
        && old.label.is_none()
        && old.drop_cap.is_none()
        && old.rp.frame.is_none()
        && old.left_out.is_empty()
        && old.lines.iter().all(|line| !line.beside && !matches!(line.end, para::LineEnd::ColumnBreak | para::LineEnd::PageBreak))
}

pub fn refresh_body_paragraph(doc: &Document, cache: &mut LayoutCache, opts: &LayoutOptions, layout: &mut Arc<DocLayout>, block: usize) -> bool {
    let Some(width) = refresh_eligible(doc, cache, opts) else { return false };
    let Some(p) = doc.body.get(block).and_then(|block| block.as_para()) else { return false };
    if p.text.is_empty() || p.text.chars().any(char::is_control) {
        return false;
    }
    let Some(&[(sheet, at)]) = layout.index.get(&(StoryRef::Body, Path::top(block))).map(Vec::as_slice) else { return false };
    let Placed::Lines { para: old, l0: 0, l1, turn: TextDirection::Horizontal, .. } = &layout.pages[sheet].items[at] else { return false };
    if !simple_geometry(old, *l1) {
        return false;
    }
    let started = now_ms();
    let mut ctx = initialize(doc, cache, opts, (&HashMap::new(), None, &Totals::first_guess(1)));
    ctx.grid = para::Grid::of(doc, &doc.last_section);
    let previous = block.checked_sub(1).and_then(|prior| doc.body[prior].as_para());
    if ctx.mark_hidden(p, None) || ctx.has_label(p) || previous.is_some_and(|prior| ctx.mark_hidden(prior, None)) {
        return false;
    }
    let geometry = |line: &para::Line| (line.top, line.height, line.leading, line.end);
    let next = ctx.reflow_plain_paragraph(p, width);
    if next.rp != old.rp
        || next.drop_cap.is_some()
        || !next.left_out.is_empty()
        || next.height != old.height
        || next.lines.iter().map(geometry).ne(old.lines.iter().map(geometry))
    {
        return false;
    }
    let pages = Arc::make_mut(layout);
    let Placed::Lines { para, .. } = &mut pages.pages[sheet].items[at] else { return false };
    *para = Arc::new(next);
    pages.ms = now_ms() - started;
    true
}

/// Elapsed time in milliseconds for layout diagnostics.
pub fn now_ms() -> f64 {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let browser_time = js_sys::Date::now();
        return if browser_time.is_finite() { browser_time } else { 0. };
    }
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        use std::{sync::OnceLock, time::Instant};
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.
    }
}
