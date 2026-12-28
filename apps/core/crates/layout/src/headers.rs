//! Select page headers and footers, resolve inherited parts, and place page references.

use std::{borrow::Cow, collections::HashMap, collections::HashSet, sync::Arc};

use document::{
    Blocks, Document, InlineObject, PartKind, Path, SectionProps, StoryRef,
    section::{HeaderSet, SectionStart},
};

use super::{
    Page, Rect, ViewMode,
    boxes::{BoxInput, BoxLayout, layout_box},
    cache::{Totals, hash_of},
    ctx::{Ctx, with_pct_base, with_pin},
    fields::{self, BookmarkPages},
    flow::again,
    page::{PageBuilder, PageFrame},
    para::{LineEnd, ParaLayout},
    placed::{HfSlot, Placed},
    styleref, work,
};

pub(crate) fn section_side(start: SectionStart, restart: Option<u32>, last: u32, pages: usize, even_odd: bool, mirror: bool) -> (bool, Option<u32>) {
    let expected = match start {
        SectionStart::OddPage => Some(false),
        SectionStart::EvenPage => Some(true),
        _ => None,
    };
    let even = |number: u32| number.is_multiple_of(2);
    match expected {
        Some(parity) => {
            let gap = even(last.saturating_add(1)) != parity;
            let blank = pages != 0 && gap && (restart.is_none() || even_odd || mirror);
            let start_at = restart.map(|n| n.saturating_add(u32::from(even(n) != parity)));
            (blank, start_at)
        }
        None => (start == SectionStart::NextPage && even_odd && pages != 0 && restart.is_some_and(|n| even(n) == even(last)), restart),
    }
}

pub(crate) fn begins_section(sections: &[(usize, &SectionProps)], previous: Option<&Page>, page: &Page) -> bool {
    if previous.is_some_and(|prev| prev.section == page.section) {
        return false;
    }
    let boundary = page.section.checked_sub(1).and_then(|i| sections.get(i).map(|(block, _)| block.saturating_add(1))).unwrap_or(0);
    if page.first_block > boundary {
        return false;
    }
    previous.is_none_or(|prev| {
        !prev.items.iter().any(|entry| match entry {
            Placed::Lines { story: StoryRef::Body, path, .. } => path.0.first().is_some_and(|block| *block as usize >= boundary),
            _ => false,
        })
    })
}

pub(crate) struct HfLinks<'a> {
    pub(crate) sections: Box<[(usize, &'a SectionProps)]>,
    binding: Option<Box<[Cow<'a, SectionProps>]>>,
    pub(crate) heads: Linked,
    pub(crate) feet: Linked,
}

impl<'a> HfLinks<'a> {
    pub(crate) fn new(doc: &'a Document, printed: bool) -> Self {
        let sections = doc.sections();
        let heads = Linked::new(sections.iter().map(|&(_, section)| section.headers));
        let feet = Linked::new(sections.iter().map(|&(_, section)| section.footers));
        let binding = (printed && doc.settings.gutter_at_top && !doc.settings.mirror_margins)
            .then(|| sections.iter().map(|&(_, section)| section.binding_geometry(&doc.settings)).collect());
        Self { sections: sections.into_boxed_slice(), binding, heads, feet }
    }

    pub(crate) fn section(&self, index: usize) -> Option<&SectionProps> {
        if let Some(binding) = &self.binding {
            return binding.get(index).map(AsRef::as_ref);
        }
        self.sections.get(index).map(|&(_, section)| section)
    }

    pub(crate) fn page_sections(&self) -> Cow<'_, [(usize, &SectionProps)]> {
        match &self.binding {
            Some(binding) => Cow::Owned(self.sections.iter().zip(binding).map(|(&(end, _), section)| (end, section.as_ref())).collect()),
            None => Cow::Borrowed(&self.sections),
        }
    }

    pub(crate) fn defining_width(&self, footer: bool, section: usize, part: Option<u32>) -> Option<f32> {
        work::steps(1);
        let dest = self.section(section)?;
        let linked = if footer { &self.feet } else { &self.heads };
        let definitions = linked.definitions.get(&part?)?;
        let count = definitions.partition_point(|&index| index <= section);
        let id = *definitions.get(count.checked_sub(1)?)?;
        if id == section {
            return None;
        }
        let width = self.section(id)?.text_width();
        ((width - dest.text_width()).abs() > 0.01).then_some(width)
    }
}

pub(crate) struct Linked {
    active: Vec<HeaderSet>,
    definitions: HashMap<u32, Vec<usize>>,
}

impl Linked {
    fn new(stories: impl ExactSizeIterator<Item = HeaderSet>) -> Self {
        let mut out = Self { active: Vec::with_capacity(stories.len()), definitions: HashMap::new() };
        let mut previous = HeaderSet::default();
        for (index, set) in stories.enumerate() {
            work::steps(1);
            for part in [set.first, set.default, set.even].into_iter().flatten() {
                let positions = out.definitions.entry(part).or_default();
                if positions.last() != Some(&index) {
                    positions.push(index);
                }
            }
            previous = HeaderSet { first: set.first.or(previous.first), default: set.default.or(previous.default), even: set.even.or(previous.even) };
            out.active.push(previous);
        }
        out
    }

    pub(crate) fn set(&self, section: usize) -> HeaderSet {
        match self.active.get(section) {
            Some(&set) => set,
            None => HeaderSet::default(),
        }
    }
}

pub(crate) const MAX_HEADER_ITEMS: usize = 500_000;

#[cfg(test)]
thread_local! {
    pub(crate) static HEADER_ITEMS_CAP: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_HEADER_ITEMS) };
}

pub(crate) fn header_items_cap() -> usize {
    #[cfg(test)]
    {
        HEADER_ITEMS_CAP.get()
    }
    #[cfg(not(test))]
    {
        MAX_HEADER_ITEMS
    }
}

pub(crate) fn placed_cost(root: &Placed, limit: usize) -> usize {
    match root {
        Placed::Clip { items, .. } if !items.is_empty() => placed_cost_by(root, limit, |_| 1),
        _ => 1,
    }
}

pub(crate) fn placed_cost_by(root: &Placed, limit: usize, weight: impl Fn(&Placed) -> usize) -> usize {
    // Each stack entry retains the remaining children of one clip group.
    let mut total = weight(root);
    let Placed::Clip { items, .. } = root else { return total };
    if total > limit || items.is_empty() {
        return total;
    }
    let mut todo = vec![items.as_slice()];
    while let Some(siblings) = todo.last_mut() {
        let Some((item, rest)) = siblings.split_first() else {
            todo.pop();
            continue;
        };
        *siblings = rest;
        total = total.saturating_add(weight(item));
        if total > limit {
            return total;
        }
        if let Placed::Clip { items, .. } = item
            && !items.is_empty()
        {
            todo.push(items);
        }
    }
    total
}

fn slot(section: &SectionProps, first: bool, alternate: bool, page: u32) -> HfSlot {
    HfSlot::for_page(first && section.title_page, alternate && page.is_multiple_of(2))
}

fn story(set: HeaderSet, slot: HfSlot) -> Option<u32> {
    slot.select(set.default, set.first, set.even.map(Some))
}

fn header_can_move_body(section: &SectionProps, set: HeaderSet, slot: HfSlot, part: u32) -> bool {
    section.margin_top >= 0. && !section.text_direction.is_turned() && slot.select(set.default, set.first, None) == Some(part)
}

fn fit_header<T>(ctx: &mut Ctx, frame: PageFrame<'_>, body_top: f32, retry: bool, mut draw: impl FnMut(&mut Ctx, PageFrame<'_>) -> (f32, T)) -> T {
    if !retry {
        return draw(ctx, frame).1;
    }
    let (counter, equation) = (ctx.counters.clone(), ctx.eq_count);
    let (height, original) = draw(ctx, frame);
    if frame.origin.1 + height <= body_top + 0.01 {
        return original;
    }
    let saved = (std::mem::replace(&mut ctx.counters, counter), std::mem::replace(&mut ctx.eq_count, equation));
    let (adjusted_height, adjusted) = draw(ctx, frame.with_margins(None));
    if adjusted_height < height - 0.01 {
        adjusted
    } else {
        (ctx.counters, ctx.eq_count) = saved;
        original
    }
}

fn frame<'a>(section: &'a SectionProps, page: &Page, y: f32, margin: bool, mirror: bool) -> PageFrame<'a> {
    PageFrame::new(section, page.number, mirror)
        .at(section.margin_left + section.gutter, y)
        .with_margins(margin.then_some((page.body.y, page.body.bottom())))
}

fn layout_part(ctx: &mut Ctx, id: u32, blocks: &Blocks, width: f32, inherited: Option<f32>, frame: Option<PageFrame<'_>>) -> BoxLayout {
    with_pct_base(ctx, inherited, |ctx| layout_box(ctx, BoxInput::other(StoryRef::part(id), blocks, width, 0, frame)))
}

pub(crate) fn header_table_areas(ctx: &mut Ctx, pb: &PageBuilder) -> Vec<Rect> {
    if pb.web || ctx.opts.view == ViewMode::Read {
        return vec![];
    }
    let Some(page) = pb.pages.last() else {
        return vec![];
    };
    let links = Arc::clone(&ctx.hf);
    let first = begins_section(&links.sections, pb.pages.iter().rev().nth(1), page);
    let key = (page.section, page.number, first);
    if let Some(occupied) = ctx.header_tables.get(&key) {
        return occupied.clone();
    }
    let Some(section) = links.section(page.section) else {
        return vec![];
    };
    if section.text_direction.is_turned() {
        return vec![];
    }
    let heads = links.heads.set(page.section);
    let kind = slot(section, first, ctx.doc.settings.even_odd_headers, page.number);
    let Some(id) = story(heads, kind) else {
        return vec![];
    };
    let Some(blocks) = ctx.doc.parts.get(&id).map(|part| &part.blocks) else {
        return vec![];
    };
    if !blocks.iter().any(|block| matches!(block.as_ref(), document::Block::Grid(_))) {
        ctx.header_tables.insert(key, vec![]);
        return vec![];
    }
    let saved = (
        std::mem::take(&mut ctx.counters),
        std::mem::take(&mut ctx.boxes),
        std::mem::take(&mut ctx.chains),
        std::mem::take(&mut ctx.grid),
        ctx.fields.clone(),
        std::mem::replace(&mut ctx.track_totals, false),
    );
    let width = section.text_width();
    let inherited = links.defining_width(false, page.section, Some(id));
    let area = frame(section, page, section.header, true, ctx.mirror);
    ctx.fields.page = page.number;
    ctx.fields.page_format = section.page_num_format;
    let retry = header_can_move_body(section, heads, kind, id);
    let mut occupied = fit_header(ctx, area, page.body.y, retry, |ctx, area| {
        let map = again(ctx, 0, |ctx| layout_part(ctx, id, blocks, width, inherited, Some(area)));
        (map.height, map.table_areas)
    });
    (ctx.counters, ctx.boxes, ctx.chains, ctx.grid, ctx.fields, ctx.track_totals) = saved;
    for rect in &mut occupied {
        rect.x += area.origin.0;
        rect.y += area.origin.1;
    }
    ctx.header_tables.insert(key, occupied.clone());
    occupied
}

fn has_page_field(blocks: &Blocks, include_locked: bool) -> bool {
    let mut found = false;
    for block in blocks {
        document::walk::each_para(block, 0, &mut |p| {
            found = found || p.objects.iter().any(|object| {
                matches!(object, InlineObject::Field { instr, locked, .. } if (include_locked || !locked) && fields::keyword(instr).eq_ignore_ascii_case("PAGEREF"))
            });
        });
        if found {
            break;
        }
    }
    found
}

pub(crate) fn headers_footers_refer_to_pages(doc: &Document) -> bool {
    doc.parts.values().any(|part| matches!(part.kind, PartKind::Header | PartKind::Footer | PartKind::TextBox) && has_page_field(&part.blocks, true))
}

pub(crate) fn flow_refers_to_pages(doc: &Document) -> bool {
    has_page_field(&doc.body, false)
        || doc
            .parts
            .values()
            .any(|part| matches!(part.kind, PartKind::Footnote | PartKind::Endnote | PartKind::TextBox) && has_page_field(&part.blocks, false))
}

pub(crate) fn bookmark_names(doc: &Document) -> HashSet<String> {
    let mut names = HashSet::new();
    for block in std::iter::once(&doc.body).chain(doc.parts.values().map(|p| &p.blocks)).flatten() {
        document::walk::each_para(block, 0, &mut |p| {
            for object in &p.objects {
                if let InlineObject::BookmarkStart { name } = object
                    && !names.contains(name.as_str())
                {
                    names.insert(name.clone());
                }
            }
        });
    }
    names
}

#[derive(Default)]
struct Marks<'doc> {
    // Keep offsets to resolve again when a continuation has a different shape.
    offsets: Vec<(usize, Option<&'doc str>)>,
    lines: Vec<(usize, usize)>,
    layout: Option<usize>,
    remaining: usize,
}

impl<'doc> Marks<'doc> {
    fn add(&mut self, offset: usize, name: &'doc str) {
        self.offsets.push((offset, Some(name)));
        self.remaining += 1;
    }

    fn locate(&mut self, layout: &Arc<ParaLayout>) {
        // Layout pointers remain alive in the page array during this lookup.
        let source = Arc::as_ptr(layout).addr();
        if self.layout == Some(source) {
            return;
        }
        self.layout = Some(source);
        self.lines.clear();
        // Map offsets to the first line whose trailing boundary is after it.
        // Prefix maxima preserve that rule even if a manual break overlaps
        // the next line's leading boundary.
        let mut upper = 0;
        let endings = layout
            .lines
            .windows(2)
            .map(|pair| {
                let hard = matches!(pair[0].end, LineEnd::LineBreak | LineEnd::PageBreak | LineEnd::ColumnBreak);
                let end = pair[1].start.max(if hard { pair[0].stop } else { 0 });
                upper = upper.max(end);
                upper
            })
            .collect::<Vec<_>>();
        for (position, &(offset, name)) in self.offsets.iter().enumerate() {
            if name.is_some() {
                let line = endings.partition_point(|&end| end <= offset);
                self.lines.push((line, position));
            }
        }
        self.lines.sort_unstable();
    }

    fn collect(&mut self, range: std::ops::Range<usize>, mut f: impl FnMut(&'doc str)) {
        let start = self.lines.partition_point(|(line, _)| *line < range.start);
        let end = self.lines.partition_point(|(line, _)| *line < range.end);
        let mut found = 0;
        for &(_, marker) in self.lines.get(start..end).unwrap_or(&[]) {
            if let Some(name) = self.offsets[marker].1.take() {
                found += 1;
                f(name);
            }
        }
        self.remaining -= found;
    }
}

type StoryMarks<'doc> = HashMap<Path, Marks<'doc>>;

#[derive(Default)]
struct DocumentMarks<'doc> {
    names: HashSet<&'doc str>,
    visited: HashSet<u32>,
    stories: HashMap<StoryRef, StoryMarks<'doc>>,
}

impl<'doc> DocumentMarks<'doc> {
    fn add(&mut self, at: (StoryRef, &Path, usize), text: &'doc str) {
        if !self.names.insert(text) {
            return;
        }
        let (story, path, offset) = at;
        let paragraphs = self.stories.entry(story).or_default();
        if let Some(existing) = paragraphs.get_mut(path) {
            existing.add(offset, text);
        } else {
            let mut markers = Marks::default();
            markers.add(offset, text);
            paragraphs.insert(path.clone(), markers);
        }
    }

    fn drawing(&mut self, doc: &'doc Document, id: u32, anchor: (StoryRef, &Path, usize), budget: &mut document::BoxBudget) {
        if self.visited.contains(&id) || !budget.enter(id) {
            return;
        }
        self.visited.insert(id);
        let story = StoryRef::part(id);
        for path in doc.para_paths(story) {
            if let Some(p) = doc.para(story, &path) {
                for object in &p.objects {
                    if let InlineObject::BookmarkStart { name } = object {
                        self.add(anchor, name);
                    }
                    for child in object.text_boxes() {
                        self.drawing(doc, child, anchor, budget);
                    }
                }
            }
        }
        budget.leave();
    }

    fn new(doc: &'doc Document) -> Self {
        let mut result = Self::default();
        let mut notes =
            doc.parts.iter().filter_map(|(&id, part)| matches!(part.kind, PartKind::Footnote | PartKind::Endnote).then_some(id)).collect::<Vec<_>>();
        notes.sort_unstable();
        let sources = || std::iter::once(StoryRef::Body).chain(notes.iter().copied().map(StoryRef::part));
        // Bookmarks in the body and note text take priority over duplicate
        // names in text boxes, including boxes anchored earlier in the story.
        for story in sources() {
            for path in doc.para_paths(story) {
                let Some(p) = doc.para(story, &path) else {
                    continue;
                };
                if p.objects.iter().any(|object| matches!(object, InlineObject::BookmarkStart { .. })) {
                    for (offset, item) in p.object_offsets().into_iter().zip(&p.objects) {
                        if let InlineObject::BookmarkStart { name } = item {
                            result.add((story, &path, offset), name);
                        }
                    }
                }
            }
        }
        if doc.parts.values().any(|part| part.kind == PartKind::TextBox) {
            for story in sources() {
                for path in doc.para_paths(story) {
                    let Some(p) = doc.para(story, &path) else {
                        continue;
                    };
                    for (offset, item) in p.object_offsets().into_iter().zip(&p.objects) {
                        for id in item.text_boxes() {
                            result.drawing(doc, id, (story, &path, offset), &mut document::BoxBudget::default());
                        }
                    }
                }
            }
        }
        result
    }
}

pub(crate) fn bookmark_pages(doc: &Document, pages: &[Page], sections: &[(usize, &SectionProps)]) -> BookmarkPages {
    let mut bookmarks = DocumentMarks::new(doc).stories;
    let mut positions = HashMap::new();
    for page in pages {
        if bookmarks.is_empty() {
            break;
        }
        let format = sections.get(page.section).map_or_else(Default::default, |(_, section)| section.page_num_format);
        for item in &page.items {
            let Placed::Lines { story, path, para, l0, l1, .. } = item else {
                continue;
            };
            let Some(paragraphs) = bookmarks.get_mut(story) else {
                continue;
            };
            let Some(marks) = paragraphs.get_mut(path) else {
                continue;
            };
            marks.locate(para);
            marks.collect(*l0..*l1, |text| {
                positions.insert(text.into(), (page.number, format));
            });
            if marks.remaining == 0 {
                paragraphs.remove(path);
                if paragraphs.is_empty() {
                    bookmarks.remove(story);
                }
            }
        }
    }
    positions
}

pub(crate) fn marks_key(marks: Option<&BookmarkPages>) -> u64 {
    match marks {
        Some(bookmarks) => {
            let mut sorted = bookmarks.iter().collect::<Vec<_>>();
            sorted.sort_unstable_by_key(|(name, _)| *name);
            hash_of(&sorted).max(1)
        }
        None => 0,
    }
}

#[derive(Clone, Copy)]
struct DecorationInput<'a> {
    id: u32,
    blocks: &'a Blocks,
    width: f32,
    inherited_width: Option<f32>,
}

fn draw_pinned(ctx: &mut Ctx, input: DecorationInput<'_>, area: PageFrame<'_>, number: u32) -> (f32, Vec<Placed>) {
    let (BoxLayout { height, items, .. }, mut back, front) = with_pin(ctx, input.id, area.sect, number, area.margin_area, |ctx| {
        layout_part(ctx, input.id, input.blocks, input.width, input.inherited_width, Some(area))
    });
    back.extend(items.into_iter().map(|mut placed| {
        placed.translate(area.origin.0, area.origin.1);
        placed
    }));
    back.extend(front);
    (height, back)
}

pub(crate) fn headers_footers(ctx: &mut Ctx, pages: &mut [Page], sections: &[(usize, &SectionProps)], totals: &Totals) {
    let links = Arc::clone(&ctx.hf);
    let alternating = ctx.doc.settings.even_odd_headers;
    let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let sty = styleref::headers_use_styleref(ctx.doc).then(|| ctx.cache.style_index(ctx.doc));
    let mut prior = None;
    let starts = pages
        .iter()
        .map(|page| {
            let first = begins_section(sections, prior, page);
            prior = Some(page);
            first
        })
        .collect::<Vec<_>>();
    for (page, first) in pages.iter_mut().zip(starts) {
        let Some((_, section)) = sections.get(page.section).copied() else {
            continue;
        };
        let choice = slot(section, first, alternating, page.number);
        page.hf_slot = choice;
        let heads = links.heads.set(page.section);
        let feet = links.feet.set(page.section);
        let width = section.text_width();
        let stories = [story(heads, choice), story(feet, choice)];
        ctx.fields.page = page.number;
        ctx.fields.page_format = section.page_num_format;
        ctx.fields.pages = count;
        ctx.fields.section_pages = totals.section(page.section);
        ctx.fields.section = u32::try_from(page.section).unwrap_or(u32::MAX).saturating_add(1);
        ctx.fields.styleref = sty.as_ref().map(|styles| {
            let paths = page.items.iter().filter_map(|entry| match entry {
                Placed::Lines { story: StoryRef::Body, path, .. } => Some(path),
                _ => None,
            });
            (Arc::clone(styles), styles.page_at(paths, page.first_block))
        });
        for (index, id) in stories.into_iter().enumerate() {
            let Some(id) = id else { continue };
            let Some(part) = ctx.doc.parts.get(&id) else {
                continue;
            };
            let footer = index == 1;
            let input = DecorationInput { id, blocks: &part.blocks, width, inherited_width: links.defining_width(footer, page.section, Some(id)) };
            if footer {
                // Measure before resolving page-relative objects. This
                // preserves numbering during footer height calculations.
                let (height, ..) = with_pin(ctx, id, section, page.number, None, |ctx| {
                    layout_part(ctx, id, input.blocks, width, input.inherited_width, None).height
                });
                let area = frame(section, page, section.page_h - section.footer - height, false, ctx.mirror);
                page.footer = draw_pinned(ctx, input, area, page.number).1;
                page.footer_story = Some(id);
            } else {
                let area = frame(section, page, section.header, true, ctx.mirror);
                let retry = header_can_move_body(section, heads, choice, id);
                page.header = fit_header(ctx, area, page.body.y, retry, |ctx, area| draw_pinned(ctx, input, area, page.number));
                page.header_story = Some(id);
            }
        }
    }
    ctx.fields.styleref = None;
}

pub(crate) fn mirror_even_pages(pages: &mut [Page], sections: &[(usize, &SectionProps)]) {
    for page in pages {
        if !page.number.is_multiple_of(2) {
            continue;
        }
        let Some((_, section)) = sections.get(page.section) else {
            continue;
        };
        let offset = section.margin_right - section.margin_left - section.gutter;
        if !offset.is_finite() || offset.abs() < 0.001 {
            continue;
        }
        page.body.x += offset;
        for objects in [&mut page.items, &mut page.header, &mut page.footer] {
            objects.iter_mut().for_each(|placed| placed.translate(offset, 0.));
        }
    }
}
