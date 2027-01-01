//! Size, orient and split text displayed in drawing shapes.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use document::{
    Block, Blocks, Document, Path, SectionProps, StoryRef, TextBody,
    para::{Float, InlineObject, Wrap},
    props::{TextDirection, TextVert, VAlign},
    section::{HeaderSet, SectionStart},
};
use units::Rect;

use crate::{BoxInput, Ctx, HfSlot, Page, Placed, fit_box, layout_box, page::PageFrame};

#[derive(Default)]
pub(crate) struct Chains {
    built: bool,
    member: HashMap<u32, (usize, usize)>,
    chains: Vec<Arc<[u32]>>,
    flows: HashMap<usize, Vec<Vec<Placed>>>,
    dimensions: Option<BTreeMap<u32, (f32, f32)>>,
    pages: Arc<ChainPages>,
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct ChainPages {
    // Compared by value between passes. Only lookups affect layout order.
    even: HashSet<u32>,
    headers: HashMap<u32, (usize, bool)>,
}

impl Chains {
    pub(crate) fn with_pages(previous: Arc<ChainPages>) -> Self {
        Self { pages: previous, built: false, member: HashMap::new(), chains: Vec::new(), flows: HashMap::new(), dimensions: None }
    }

    fn build(&mut self, doc: &Document) {
        if !std::mem::replace(&mut self.built, true) && doc.parts.values().any(|part| part.body.next.is_some()) {
            for members in doc.text_box_chains() {
                let chain = self.chains.len();
                self.member.extend(members.iter().enumerate().map(|(position, &id)| (id, (chain, position))));
                self.chains.push(Arc::from(members));
            }
        }
    }
}

pub(crate) fn shown_story(ctx: &mut Ctx, id: u32) -> u32 {
    ctx.chains.build(ctx.doc);
    ctx.chains.member.get(&id).and_then(|&(group, _)| ctx.chains.chains.get(group)?.first()).copied().unwrap_or(id)
}

const STACK_WIDTH: f32 = 12.;

fn inner_size(body: TextBody, w: f32, h: f32) -> (f32, f32) {
    let [left, top, right, bottom] = body.insets_pt();
    let width = units::finite(w) - left - right;
    let height = units::finite(h) - top - bottom;
    let (line, depth) = if body.vert.turn() == TextDirection::Horizontal { (width, height) } else { (height, width) };
    (line.max(STACK_WIDTH), depth)
}

fn layout_text(ctx: &mut Ctx, id: u32, source: &Blocks, line: f32, vert: TextVert, depth: usize) -> Vec<Placed> {
    let story = StoryRef::part(id);
    if vert != TextVert::Stacked {
        return layout_box(ctx, BoxInput::other(story, source, line, depth + 1, None)).items;
    }
    let stacked = source
        .iter()
        .map(|block| {
            if let Block::Text(text) = block.as_ref() {
                let mut line = text.clone();
                line.props.word_wrap = Some(false);
                line.runs.iter_mut().for_each(|run| run.props.spacing = Some(STACK_WIDTH));
                line.touch();
                Arc::new(Block::Text(line))
            } else {
                Arc::clone(block)
            }
        })
        .collect();
    layout_box(ctx, BoxInput::other(story, &stacked, STACK_WIDTH, depth + 1, None)).items
}

pub(crate) fn box_items(ctx: &mut Ctx, id: u32, rect: Rect, depth: usize) -> Vec<Placed> {
    let part = ctx.doc.parts.get(&id);
    let body = part.map_or_else(TextBody::default, |part| part.body);
    let (line, available) = inner_size(body, rect.w, rect.h);
    let mut items = if let Some(flow) = chain_share(ctx, id, depth) {
        flow
    } else {
        if !ctx.boxes.enter(id) {
            return vec![];
        }
        let empty = Blocks::default();
        let blocks = part.map_or(&empty, |part| &part.blocks);
        let shaped = layout_text(ctx, id, blocks, line, body.vert, depth);
        ctx.boxes.leave();
        if body.auto_fit { shaped } else { fit_box(shaped, available) }
    };
    let [left, top, right, bottom] = body.insets_pt();
    let leftover = (available - depth_of(&items)).max(0.);
    let adjust = match body.anchor {
        VAlign::Top => 0.,
        VAlign::Center => leftover * 0.5,
        VAlign::Bottom => leftover,
    };
    let turn = body.vert.turn();
    let (x, y) = match turn {
        TextDirection::Horizontal => (rect.x + left, rect.y + top + adjust),
        TextDirection::Down | TextDirection::DownLeftToRight => (rect.right() - right - adjust, rect.y + top),
        TextDirection::Up => (rect.x + left + adjust, rect.bottom() - bottom),
    };
    items.iter_mut().for_each(|item| item.turn(turn, x, y));
    items
}

pub(crate) fn fitted_height(ctx: &mut Ctx, id: u32, width: f32) -> Option<f32> {
    let part = ctx.doc.parts.get(&id)?;
    let body = part.body;
    if !body.auto_fit || body.next.is_some() || body.vert.turn() != TextDirection::Horizontal {
        return None;
    }
    ctx.chains.build(ctx.doc);
    if ctx.chains.member.contains_key(&id) || !ctx.boxes.enter(id) {
        return None;
    }
    let state = (ctx.counters.clone(), ctx.eq_count);
    let (line, _) = inner_size(body, width, 0.);
    let items = layout_text(ctx, id, &part.blocks, line, body.vert, 0);
    (ctx.counters, ctx.eq_count) = state;
    ctx.boxes.leave();
    let [_, upper, _, lower] = body.insets_pt();
    let height = depth_of(&items) + upper + lower;
    height.is_finite().then_some(height)
}

fn depth_of(items: &[Placed]) -> f32 {
    items
        .iter()
        .filter_map(|item| {
            let end = if let Some(rect) = item.turned_bounds() { rect.bottom() } else { item.vertical_span().1 };
            end.is_finite().then_some(end)
        })
        .fold(0., f32::max)
}

#[derive(Clone, Copy)]
struct RelativeBox<'a> {
    id: u32,
    width: f32,
    height: f32,
    position: &'a Float,
}

fn relative_box<'a>(object: &'a InlineObject, included: &BTreeSet<u32>) -> Option<RelativeBox<'a>> {
    let InlineObject::Shape { story: Some(id), .. } = object else { return None };
    if !included.contains(id) {
        return None;
    }
    let (width, height, position) = object.frame()?;
    if position.wrap == Wrap::Inline || (position.rel_w.is_none() && position.rel_h.is_none()) {
        return None;
    }
    Some(RelativeBox { id: *id, width, height, position })
}

fn relative_boxes<'a>(blocks: &'a Blocks, linked: &'a BTreeSet<u32>) -> impl Iterator<Item = (usize, RelativeBox<'a>)> + 'a {
    blocks.iter().enumerate().flat_map(move |(index, block)| {
        block.as_para().into_iter().flat_map(move |p| p.objects.iter().filter_map(move |obj| relative_box(obj, linked).map(|shape| (index, shape))))
    })
}

fn shares_page(start: SectionStart) -> bool {
    matches!(start, SectionStart::Continuous | SectionStart::NextColumn)
}

fn section_heads(section: &SectionProps, footer: bool) -> HeaderSet {
    if footer { section.footers } else { section.headers }
}

fn enclosure(ctx: &Ctx, sect: &SectionProps, shape: RelativeBox<'_>, even: bool) -> (f32, f32) {
    let number = if even || ctx.chains.pages.even.contains(&shape.id) { 2 } else { 1 };
    let area = PageFrame::new(sect, number, ctx.mirror);
    crate::floats::relative_size(&area, shape.position, shape.width, shape.height)
}

fn resolve_dimensions(ctx: &Ctx, linked: &BTreeSet<u32>) -> BTreeMap<u32, (f32, f32)> {
    let doc = ctx.doc;
    let mut sizes = doc.text_box_sizes(linked);
    let sections = doc.sections();
    for (block, shape) in relative_boxes(&doc.body, linked) {
        let index = sections.partition_point(|&(last, _)| last < block);
        let section = sections.get(index).map_or(&doc.last_section, |entry| entry.1);
        sizes.insert(shape.id, enclosure(ctx, section, shape, false));
    }
    let mut visited = BTreeSet::new();
    let mut first_use = |part: Option<u32>, section: &SectionProps, parity| {
        let Some(part) = part.filter(|id| visited.insert(*id)).and_then(|id| doc.parts.get(&id)) else { return };
        for (_, shape) in relative_boxes(&part.blocks, linked) {
            let (actual, actual_even) = ctx
                .chains
                .pages
                .headers
                .get(&shape.id)
                .and_then(|&(index, even)| sections.get(index).map(|entry| (entry.1, even)))
                .unwrap_or((section, parity));
            sizes.insert(shape.id, enclosure(ctx, actual, shape, actual_even));
        }
    };
    // First-page stories use the first section with its own page. After a
    // pagination pass their dimensions can use the actual page holding them.
    for allow_shared in [false, true] {
        for footer in [false, true] {
            let mut inherited = None;
            for (index, &(_, section)) in sections.iter().enumerate() {
                let start = if index == 0 { SectionStart::NextPage } else { section.start };
                inherited = section_heads(section, footer).first.or(inherited);
                if section.title_page && (allow_shared || !shares_page(start)) {
                    let (_, restart) = crate::headers::section_side(start, section.page_num_start, 0, 0, false, false);
                    let even = restart.map_or(start == SectionStart::EvenPage, |num| num.is_multiple_of(2));
                    first_use(inherited, section, even);
                }
            }
        }
    }
    for &(_, section) in &sections {
        for footer in [false, true] {
            let set = section_heads(section, footer);
            first_use(set.first, section, false);
            first_use(set.default, section, false);
            first_use(set.even, section, true);
        }
    }
    sizes
}

pub(crate) const MAX_CHAIN_PASSES: usize = 2;

fn first_page_section(page: &Page, part: u32, sections: &[(usize, &SectionProps)], seen: &mut BTreeSet<u32>) -> bool {
    page.hf_slot == HfSlot::First && seen.insert(part) && page.section > 0 && sections.get(page.section).is_some_and(|(_, s)| shares_page(s.start))
}

#[cfg(test)]
#[test]
fn only_the_first_use_of_a_first_page_part_can_select_a_shared_start() {
    let layout = [SectionStart::NextPage, SectionStart::Continuous, SectionStart::NextColumn, SectionStart::NextPage]
        .map(|start| SectionProps { start, ..SectionProps::default() });
    let sections = layout.each_ref().map(|s| (0, s));
    let mut seen = BTreeSet::new();
    for (section, slot, id, allowed) in [
        (1, HfSlot::Default, 10, false),
        (1, HfSlot::Even, 10, false),
        (1, HfSlot::First, 10, true),
        (2, HfSlot::First, 11, true),
        (0, HfSlot::First, 12, false),
        (1, HfSlot::First, 12, false),
        (3, HfSlot::First, 13, false),
        (2, HfSlot::First, 13, false),
    ] {
        let page = Page { section, hf_slot: slot, ..Page::default() };
        assert_eq!(first_page_section(&page, id, &sections, &mut seen), allowed);
    }
}

fn object_at<'a>(doc: &'a Document, story: StoryRef, placed: &Placed) -> Option<(&'a InlineObject, usize)> {
    let Placed::Object { story: actual, path, off, .. } = placed else { return None };
    let [index] = path.0.as_slice() else { return None };
    if *actual != story {
        return None;
    }
    Some((doc.para(story, path)?.object_at(*off)?, *index as usize))
}

pub(crate) fn chain_pages(doc: &Document, pages: &[Page]) -> ChainPages {
    let linked = doc.text_box_chains().into_iter().flatten().collect::<BTreeSet<_>>();
    let mut result = ChainPages::default();
    if linked.is_empty() {
        return result;
    }
    let body = relative_boxes(&doc.body, &linked).map(|(block, shape)| (shape.id, block)).collect::<HashMap<_, _>>();
    let sections = doc.sections();
    let mut displayed = BTreeSet::new();
    for page in pages {
        let even = page.number.is_multiple_of(2);
        for (part, items) in [(page.header_story, &page.header), (page.footer_story, &page.footer)] {
            let Some(id) = part.filter(|&id| first_page_section(page, id, &sections, &mut displayed)) else { continue };
            let story = StoryRef::part(id);
            for placed in items {
                if let Some((object, _)) = object_at(doc, story, placed)
                    && let Some(shape) = relative_box(object, &linked)
                {
                    result.headers.insert(shape.id, (page.section, even));
                }
            }
        }
        if even && !body.is_empty() {
            for placed in &page.items {
                if let Some((InlineObject::Shape { story: Some(id), .. }, block)) = object_at(doc, StoryRef::Body, placed)
                    && body.get(id) == Some(&block)
                {
                    result.even.insert(*id);
                }
            }
        }
    }
    result
}

fn chain_share(ctx: &mut Ctx, id: u32, depth: usize) -> Option<Vec<Placed>> {
    ctx.chains.build(ctx.doc);
    let &(group, position) = ctx.chains.member.get(&id)?;
    if !ctx.chains.flows.contains_key(&group) {
        let chain = ctx.chains.chains.get(group)?.clone();
        if ctx.chains.dimensions.is_none() {
            let linked = ctx.chains.member.keys().copied().collect();
            ctx.chains.dimensions = Some(resolve_dimensions(ctx, &linked));
        }
        let drawn = distribute(ctx, &chain, depth);
        ctx.chains.flows.insert(group, drawn);
    }
    Some(ctx.chains.flows.get(&group).and_then(|boxes| boxes.get(position)).cloned().unwrap_or_default())
}

/// Work remaining for new line layouts of one linked story.
struct FlowBudget {
    left: usize,
    cost_of_source: usize,
}

impl FlowBudget {
    const DEFAULT_LIMIT: usize = 1_000_000;
    const BYTES_PER_UNIT: usize = 64;

    fn limit() -> usize {
        #[cfg(test)]
        return FLOW_PROBE.get().0;
        #[cfg(not(test))]
        return Self::DEFAULT_LIMIT;
    }

    fn new(blocks: &Blocks) -> Self {
        let mut bytes = 0usize;
        for block in blocks {
            document::walk::each_para(block, 0, &mut |p| bytes = bytes.saturating_add(p.text.len()));
        }
        Self { left: Self::limit(), cost_of_source: bytes / Self::BYTES_PER_UNIT }
    }

    fn exhausted(&self) -> bool {
        self.left == 0
    }

    fn charge(&mut self, items: &[Placed]) {
        self.left = self.left.saturating_sub(self.cost_of_source.max(flow_work(items)));
        #[cfg(test)]
        {
            let (cap, layouts) = FLOW_PROBE.get();
            FLOW_PROBE.set((cap, layouts.saturating_add(1)));
        }
    }
}

#[cfg(test)]
std::thread_local! {
    static FLOW_PROBE: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((FlowBudget::DEFAULT_LIMIT, 0)) };
}

#[cfg(test)]
pub(crate) fn measure_flow<T>(limit: usize, run: impl FnOnce() -> T) -> (T, usize) {
    struct Restore((usize, usize));
    impl Drop for Restore {
        fn drop(&mut self) {
            FLOW_PROBE.set(self.0);
        }
    }
    let _restore = Restore(FLOW_PROBE.replace((limit, 0)));
    (run(), FLOW_PROBE.get().1)
}

pub(crate) fn flow_work(items: &[Placed]) -> usize {
    let limit = FlowBudget::limit();
    items.iter().fold(0usize, |sum, item| {
        sum.saturating_add(crate::headers::placed_cost_by(item, limit, |part| {
            if let Placed::Lines { l0, l1, .. } = part { l1.saturating_sub(*l0).max(1) } else { 1 }
        }))
    })
}

#[derive(Clone, PartialEq, Eq)]
struct Cut {
    path: Path,
    byte: usize,
}

enum ChainStart {
    Beginning,
    Continuation(Cut),
}

struct ShapeLayout {
    width: i32,
    orientation: TextVert,
    items: Vec<Placed>,
}

fn distribute(ctx: &mut Ctx, chain: &[u32], depth: usize) -> Vec<Vec<Placed>> {
    let Some(&head) = chain.first() else { return vec![] };
    if !ctx.boxes.enter(head) {
        return vec![Vec::new(); chain.len()];
    }
    let empty = Blocks::default();
    let story = ctx.doc.parts.get(&head).map_or(&empty, |part| &part.blocks);
    let save = (ctx.counters.clone(), ctx.eq_count);
    let mut counted = None;
    let mut cache: Vec<ShapeLayout> = Vec::new();
    let mut budget = FlowBudget::new(story);
    let mut start = ChainStart::Beginning;
    let mut result = Vec::with_capacity(chain.len());
    for id in chain {
        let body = ctx.doc.parts.get(id).map_or_else(TextBody::default, |part| part.body);
        let (w, h) = ctx.chains.dimensions.as_ref().and_then(|values| values.get(id).copied()).unwrap_or_default();
        let (mut line, depth_available) = inner_size(body, w, h);
        if body.vert == TextVert::Stacked {
            line = STACK_WIDTH;
        }
        // Distinguish widths to the nearest twip. Beyond the work cap,
        // prefer a cached width that fits, falling back to the narrowest.
        let width = (line * 20.).round() as i32;
        let known = cache.iter().position(|m| m.width == width && m.orientation == body.vert);
        let reused = known.or_else(|| {
            budget
                .exhausted()
                .then(|| {
                    cache
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| m.orientation == body.vert)
                        .min_by_key(|(_, m)| (m.width > width, m.width.abs_diff(width)))
                        .map(|(index, _)| index)
                })
                .flatten()
        });
        let items = if let Some(index) = reused {
            &cache[index].items
        } else {
            (ctx.counters, ctx.eq_count) = (save.0.clone(), save.1);
            let items = layout_text(ctx, head, story, line, body.vert, depth);
            counted.get_or_insert_with(|| (ctx.counters.clone(), ctx.eq_count));
            budget.charge(&items);
            cache.push(ShapeLayout { width, orientation: body.vert, items });
            &cache[cache.len() - 1].items
        };
        let top = match &start {
            ChainStart::Beginning => None,
            ChainStart::Continuation(cut) => {
                let Some(y) = locate_cut(items, cut) else { break };
                Some(y)
            }
        };
        let (visible, remainder) = slice_flow(items, top, depth_available);
        result.push(visible);
        let Some(cut) = remainder else { break };
        start = ChainStart::Continuation(cut);
    }
    result.resize_with(chain.len(), Vec::new);
    if let Some(numbers) = counted {
        (ctx.counters, ctx.eq_count) = numbers;
    }
    ctx.boxes.leave();
    result
}

fn locate_cut(items: &[Placed], cut: &Cut) -> Option<f32> {
    for item in items {
        let Placed::Lines { path, para, l0, l1, y, .. } = item else { continue };
        if *path != cut.path {
            continue;
        }
        let Some(lines) = para.lines.get(*l0..*l1) else { continue };
        let Some(first) = lines.first() else { continue };
        let index = lines.partition_point(|line| line.stop <= cut.byte).min(lines.len() - 1);
        return Some(y + lines[index].top - first.top);
    }
    None
}

fn slice_flow(items: &[Placed], top: Option<f32>, depth: f32) -> (Vec<Placed>, Option<Cut>) {
    let y0 = top.unwrap_or(0.);
    let start = top.map_or(f32::NEG_INFINITY, |y| y - 0.5);
    let end = depth + 0.5;
    let mut visible = Vec::new();
    let mut any_line = false;
    let mut overflow: Option<(f32, &Path, usize)> = None;
    for item in items {
        if let Some(rect) = item.turned_bounds() {
            if rect.y >= start && rect.y - y0 < end {
                let mut placed = item.clone();
                placed.translate(0., -y0);
                visible.push(placed);
            }
            continue;
        }
        match item {
            Placed::Lines { story, path, para, l0, l1, x, y, turn } => {
                let Some(lines) = para.lines.get(*l0..*l1) else { continue };
                let Some(first) = lines.first() else { continue };
                let line_y = |top| y + top - first.top;
                let head = top.map_or(0, |_| lines.partition_point(|line| line_y(line.top) < start));
                let Some(first_fit) = lines.get(head) else { continue };
                let position = line_y(first_fit.top) - y0;
                let mut kept = 0;
                for line in &lines[head..] {
                    let relative = position + (line.top - first_fit.top);
                    if any_line && relative + line.height > end {
                        if overflow.is_none_or(|(next, _, _)| relative < next) {
                            overflow = Some((relative, path, line.start));
                        }
                        break;
                    }
                    any_line = true;
                    kept += 1;
                }
                if kept != 0 {
                    let l0 = l0 + head;
                    let l1 = l0 + kept;
                    visible.push(Placed::Lines {
                        story: *story,
                        path: path.clone(),
                        para: Arc::clone(para),
                        l0,
                        l1,
                        x: *x,
                        y: position,
                        turn: *turn,
                    });
                }
            }
            Placed::Fill { rect, color } => {
                let bottom = rect.bottom();
                if bottom > start {
                    let y = top.map_or(rect.y, |top| top.max(rect.y));
                    let room = end - (y - y0);
                    if room > 0. {
                        let fitted = Rect::new(rect.x, y - y0, rect.w, (bottom - y).min(room));
                        visible.push(Placed::Fill { rect: fitted, color: *color });
                    }
                }
            }
            Placed::Rule { x0, x1, y0: first, y1: second, border } => {
                if first.max(*second) >= start && first.min(*second) - y0 < end {
                    let (a, b) = (first - y0, second - y0);
                    let cross = || crate::table::border_x_at(*x0, a, *x1, b, end);
                    visible.push(Placed::Rule {
                        x0: if a > end { cross() } else { *x0 },
                        y0: a.min(end),
                        x1: if b > end { cross() } else { *x1 },
                        y1: b.min(end),
                        border: *border,
                    });
                }
            }
            other => {
                let (y, _) = other.vertical_span();
                if y >= start && y - y0 < end {
                    let mut placed = other.clone();
                    placed.translate(0., -y0);
                    visible.push(placed);
                }
            }
        }
    }
    (visible, overflow.map(|(_, path, byte)| Cut { path: path.clone(), byte }))
}
