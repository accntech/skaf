//! Numbering and page placement of footnotes and endnotes.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use document::{
    Block, Blocks, Document, InlineObject, Paragraph, PartKind, StoryRef,
    para::NoteKind,
    section::{NoteOptions, NoteRestart},
};

use super::{
    Border, HideDeleted, Page, ParaLayout, Rect, TextDirection,
    boxes::{BoxInput, layout_box},
    ctx::Ctx,
    fields::{NoteLocation, NoteNum},
    floats::left_out_objects,
    page::PageBuilder,
    para::ClKind,
    placed::Placed,
};

#[derive(Default)]
enum NumberState {
    #[default]
    BeforeFirst,
    Numbered {
        section: usize,
        page: Option<usize>,
        number: u32,
        ordinal: u32,
    },
}

impl NumberState {
    fn visit(&mut self, options: &NoteOptions, section: usize, page: Option<usize>) -> NoteNum {
        let (number, ordinal) = match *self {
            Self::BeforeFirst => (options.num_start, 1),
            Self::Numbered { section: prior_section, page: prior_page, number, ordinal } => {
                let same_scope = match options.num_restart {
                    NoteRestart::Continuous => true,
                    NoteRestart::EachSect => section == prior_section,
                    NoteRestart::EachPage => page.is_none() || page == prior_page,
                };
                let next = if same_scope { number.saturating_add(1) } else { options.num_start };
                (next, ordinal.saturating_add(1))
            }
        };
        *self = Self::Numbered { section, page, number, ordinal };
        NoteNum { label: (number, options.num_fmt), location: NoteLocation { section, ordinal } }
    }
}

pub(crate) fn note_info(doc: &Document, hide_deleted: HideDeleted, pages: &HashMap<u32, usize>) -> HashMap<u32, NoteNum> {
    let sections = doc.sections();
    let mut section_index = 0usize;
    let mut settings = None;
    let mut numbers = HashMap::new();
    let mut foot = NumberState::default();
    let mut end = NumberState::default();
    let mut current = None;
    let mut missing = Vec::new();
    doc.objects_in_reading_order_by_block(&mut |block, paragraph, object| {
        let key = std::ptr::from_ref(paragraph).addr();
        if current != Some(key) {
            let omitted = left_out_objects(doc, paragraph, None, true, hide_deleted);
            missing.clear();
            missing.extend((0..paragraph.objects.len()).map(omitted));
            current = Some(key);
        }
        if missing.get(object).copied().unwrap_or(false) {
            return false;
        }
        if let Some(InlineObject::NoteRef { kind, id, .. }) = paragraph.objects.get(object) {
            let advance = sections[section_index..].partition_point(|(last, _)| *last < block);
            let index = (section_index + advance).min(sections.len().saturating_sub(1));
            let Some((_, section)) = sections.get(index) else {
                return true;
            };
            if index != section_index {
                section_index = index;
                settings = None;
            }
            let (foot_opts, end_opts) = settings.get_or_insert_with(|| (doc.note_options(section, false), doc.note_options(section, true)));
            let label =
                if *kind == NoteKind::Endnote { end.visit(end_opts, index, None) } else { foot.visit(foot_opts, index, pages.get(id).copied()) };
            numbers.insert(*id, label);
        }
        true
    });
    numbers
}

pub(crate) fn footnote_pages(doc: &Document, pages: &[Page]) -> HashMap<u32, usize> {
    let mut index = HashMap::new();
    for (number, page) in pages.iter().enumerate() {
        for item in &page.items {
            let (Placed::Cell { story, .. } | Placed::Lines { story, .. }) = item else {
                continue;
            };
            let StoryRef(Some(id)) = story else { continue };
            if !index.contains_key(id) && doc.parts.get(id).is_some_and(|part| part.kind == PartKind::Footnote) {
                index.insert(*id, number);
            }
        }
    }
    index
}

pub(crate) const NOTE_SEP: f32 = 12.;
pub(crate) const NOTE_SEP_W: f32 = 144.;
pub const DECOR_STORY: StoryRef = StoryRef::part(u32::MAX);

pub(crate) type SepBox = (Vec<Placed>, f32);

#[derive(Clone, Default)]
pub(crate) struct NoteSeps {
    rules: [Option<Arc<SepBox>>; 2],
    notice: Option<Arc<SepBox>>,
}

impl NoteSeps {
    pub(crate) fn new(ctx: &mut Ctx, source: &document::NoteSeparators, width: f32) -> Self {
        // Balancing takes snapshots of the page builder. Keep the immutable
        // separator artwork shared until it is translated onto an output page.
        let [first, continued, notice] = [&source.separator, &source.continuation_separator, &source.continuation_notice]
            .map(|source| source.as_ref().map(|blocks| Arc::new(sep_box(ctx, blocks, width))));
        Self { rules: [first, continued], notice }
    }

    fn separator(&self, continuation: bool) -> Option<&SepBox> {
        self.rules[usize::from(continuation)].as_deref()
    }

    pub(crate) fn rule(&self, continuation: bool) -> Option<&[Placed]> {
        self.separator(continuation).map(|rule| rule.0.as_slice())
    }

    pub(crate) fn notice(&self) -> Option<&[Placed]> {
        self.notice.as_ref().map(|notice| notice.0.as_slice())
    }

    pub(crate) fn sep_h(&self, cont: bool) -> f32 {
        self.separator(cont).map_or(NOTE_SEP, |rule| rule.1)
    }

    pub(crate) fn notice_h(&self) -> f32 {
        match self.notice.as_deref() {
            None => 0.,
            Some(entry) => entry.1,
        }
    }
}

fn sep_box(ctx: &mut Ctx, blocks: &Blocks, width: f32) -> SepBox {
    let mut placed = layout_box(ctx, BoxInput::other(DECOR_STORY, blocks, width, 0, None));
    let mut rules = Vec::new();
    for item in &placed.items {
        let Placed::Lines { path, para, l0, l1, x, y, turn: TextDirection::Horizontal, .. } = item else {
            continue;
        };
        let [block] = path.0.as_slice() else { continue };
        let Some(Block::Text(source)) = blocks.get(*block as usize).map(std::sync::Arc::as_ref) else {
            continue;
        };
        let Some(lines) = para.lines.get(*l0..*l1).filter(|lines| !lines.is_empty()) else {
            continue;
        };
        for line in lines {
            let middle = y + line.top - lines[0].top + line.height * 0.5;
            for i in line.c0..line.c1 {
                let Some(ClKind::Object(id)) = para.clusters.get(i).map(|cluster| cluster.kind) else {
                    continue;
                };
                if let Some(object) = source.objects.get(id)
                    && object.as_note_separator().is_some()
                    && let Some(a) = line.cl_left(i)
                    && let Some(b) = line.cl_right(i)
                {
                    rules.push(Placed::Rule { x0: x + a.min(b), y0: middle, x1: x + a.max(b), y1: middle, border: Border::single(0.5) });
                }
            }
        }
    }
    placed.items.append(&mut rules);
    (placed.items, placed.height)
}

pub(crate) const MAX_NOTE_PAGES: usize = 10_000;
const TOLERANCE: f32 = 0.01;

#[derive(Clone)]
pub(crate) struct NoteBox {
    pub(crate) id: u32,
    items: Arc<Vec<Placed>>,
    pub(crate) h: f32,
    pub(crate) cont: bool,
}

pub(crate) fn v_span(item: &Placed) -> (f32, f32) {
    item.vertical_span()
}

impl NoteBox {
    pub(crate) fn new(id: u32, items: Vec<Placed>, h: f32) -> Self {
        Self { id, items: Arc::new(items), h, cont: false }
    }

    pub(crate) fn into_items(self) -> Vec<Placed> {
        Arc::unwrap_or_clone(self.items)
    }

    fn splittable(&self, item: &Placed) -> bool {
        match item {
            Placed::Lines { story: StoryRef(Some(id)), path, turn: TextDirection::Horizontal, .. } => *id == self.id && path.0.len() == 1,
            _ => false,
        }
    }

    fn legal_cuts(&self, keep_widows: bool, first_only: bool) -> Vec<f32> {
        let mut blocked = Vec::new();
        let mut vetoed = Vec::new();
        let mut candidates = Vec::new();
        let mut final_start = f32::NEG_INFINITY;
        for item in self.items.iter() {
            if !self.splittable(item) {
                if !matches!(item, Placed::Fill { .. } | Placed::Rule { .. }) {
                    let (top, bottom) = v_span(item);
                    if !top.is_nan() && !bottom.is_nan() {
                        blocked.push((top, bottom));
                    }
                }
                continue;
            }
            let Placed::Lines { para, l0, l1, y, .. } = item else {
                continue;
            };
            let Some(lines) = para.lines.get(*l0..*l1).filter(|lines| !lines.is_empty()) else {
                continue;
            };
            let origin = lines[0].top;
            for line in lines {
                let top = y + line.top - origin;
                final_start = final_start.max(top);
                candidates.push(top + line.height);
            }
            if keep_widows && para.rp.widow_control && para.lines.len() >= 2 {
                let mut veto = |n| {
                    if let Some(line) = para.lines.get(n) {
                        let line: &crate::para::Line = line;
                        let end = y + line.top - origin + line.height;
                        if end.is_finite() {
                            vetoed.push(end);
                        }
                    }
                };
                if *l0 == 0 && *l1 >= 2 {
                    veto(0);
                }
                if *l1 == para.lines.len() {
                    veto(l1 - 2);
                }
            }
        }
        candidates.retain(|&edge| edge.is_finite() && edge > TOLERANCE && edge <= final_start + TOLERANCE);
        // A plain footnote has no obstacles. Its first legal split is just
        // the smallest eligible bottom, regardless of line order.
        if first_only && blocked.is_empty() && vetoed.is_empty() {
            if let Some(&lowest) = candidates.iter().min_by(|a, b| a.total_cmp(b)) {
                candidates[0] = lowest;
                candidates.truncate(1);
            }
            return candidates;
        }
        candidates.sort_unstable_by(f32::total_cmp);
        blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut active = blocked.into_iter().peekable();
        let mut furthest = f32::NEG_INFINITY;
        candidates.retain(|&edge| {
            while let Some((_, bottom)) = active.next_if(|&(top, _)| top < edge - TOLERANCE) {
                furthest = furthest.max(bottom);
            }
            furthest <= edge + TOLERANCE
        });
        candidates.dedup_by(|a, b| (*a - *b).abs() < TOLERANCE);

        vetoed.sort_unstable_by(f32::total_cmp);
        let mut bad = vetoed.into_iter().peekable();
        candidates.retain(|&edge| {
            while bad.peek().is_some_and(|&veto| veto < edge && (veto - edge).abs() >= TOLERANCE) {
                bad.next();
            }
            bad.peek().is_none_or(|&veto| (veto - edge).abs() >= TOLERANCE)
        });
        candidates
    }

    pub(crate) fn cuts(&self) -> Vec<f32> {
        self.legal_cuts(false, false)
    }

    pub(crate) fn kept_cuts(&self) -> Vec<f32> {
        self.legal_cuts(true, false)
    }

    pub(crate) fn first_piece(&self) -> f32 {
        if self.items.is_empty() {
            return self.h;
        }
        self.legal_cuts(true, true).into_iter().next().map_or(self.h, |edge| self.h.min(edge))
    }

    pub(crate) fn split(mut self, cut: f32) -> (Self, Self) {
        let mut head = Vec::new();
        let mut continuation = Vec::new();
        for item in Arc::unwrap_or_clone(self.items) {
            let (top, bottom) = v_span(&item);
            if bottom <= cut + TOLERANCE {
                head.push(item);
            } else if top >= cut - TOLERANCE {
                continuation.push(item);
            } else {
                split_item(item, cut, &mut head, &mut continuation);
            }
        }

        let start = continuation
            .iter()
            .filter(|item| matches!(item, Placed::Lines { .. }))
            .map(|item| v_span(item).0)
            .reduce(f32::min)
            .map_or(cut, |first| first.max(cut));
        for item in &mut continuation {
            item.translate(0., -start);
            if let Placed::Fill { rect, .. } = item
                && rect.y < 0.
            {
                rect.h = (rect.h + rect.y).max(0.);
                rect.y = 0.;
            }
        }
        let second = Self { id: self.id, items: Arc::new(continuation), h: (self.h - start).max(0.), cont: true };
        self.items = Arc::new(head);
        self.h = cut;
        (self, second)
    }
}

fn split_item(item: Placed, cut: f32, head: &mut Vec<Placed>, tail: &mut Vec<Placed>) {
    match item {
        Placed::Lines { story, path, para, l0, l1, x, y, turn } => {
            let Some(lines) = para.lines.get(l0..l1).filter(|lines| !lines.is_empty()) else {
                return;
            };
            let origin = lines[0].top;
            let first_below = lines.iter().position(|line| y + line.top - origin + line.height > cut + TOLERANCE);
            let Some(offset) = first_below else {
                head.push(Placed::Lines { story, path, para, l0, l1, x, y, turn });
                return;
            };
            let boundary = l0 + offset;
            let next_y = y + lines[offset].top - origin;
            if offset != 0 {
                head.push(Placed::Lines { story, path: path.clone(), para: Arc::clone(&para), l0, l1: boundary, x, y, turn });
            }
            tail.push(Placed::Lines { story, path, para, l0: boundary, l1, x, y: next_y, turn });
        }
        Placed::Fill { rect, color } => {
            let band = |top, bottom| Placed::Fill { rect: Rect { y: top, h: bottom - top, ..rect }, color };
            head.push(band(rect.y, cut));
            tail.push(band(cut, rect.y + rect.h));
        }
        Placed::Rule { x0, y0, x1, y1, border } => {
            // Clip at one common point, including when a rule runs upwards.
            let split_x = if x0 == x1 { x0 } else { x0 + (x1 - x0) * ((cut - y0) / (y1 - y0)) };
            let first = Placed::Rule { x0, y0, x1: split_x, y1: cut, border };
            let last = Placed::Rule { x0: split_x, y0: cut, x1, y1, border };
            let (above, below) = if y0 < y1 { (first, last) } else { (last, first) };
            head.push(above);
            tail.push(below);
        }
        other => head.push(other),
    }
}

pub(crate) const MAX_NOTE_PASSES: usize = 3;

fn add_items(pb: &mut PageBuilder, items: Vec<Placed>, height: f32) {
    let (left, top) = (pb.col_x(), pb.y);
    if let Some(page) = pb.page() {
        page.items.extend(items.into_iter().map(|mut item| {
            item.translate(left, top);
            item
        }));
    }
    pb.y += height;
}

fn assemble_note(ctx: &mut Ctx, id: u32, width: f32, kind: Option<PartKind>) -> Option<NoteBox> {
    let part = ctx.doc.parts.get(&id)?;
    if kind.is_some_and(|expect| expect != part.kind) {
        return None;
    }
    let layout = layout_box(ctx, BoxInput::other(StoryRef::part(id), &part.blocks, width, 0, None));
    Some(NoteBox::new(id, layout.items, layout.height))
}

pub(crate) fn place_endnotes(ctx: &mut Ctx, pb: &mut PageBuilder, ids: Vec<u32>, block: usize) {
    if pb.web || ids.is_empty() {
        return;
    }
    if let Some(story) = &ctx.doc.endnote_separators.separator {
        let (decoration, height) = sep_box(ctx, story, pb.col_w());
        add_items(pb, decoration, height);
    } else {
        pb.y += NOTE_SEP;
        let (x, y) = (pb.col_x(), pb.y);
        if let Some(page) = pb.page() {
            page.items.push(Placed::Rule { x0: x, y0: y, x1: x + NOTE_SEP_W, y1: y, border: Border::single(0.5) });
        }
        pb.y += 8.;
    }

    let mut continuations = 0;
    for id in ids {
        let Some(mut note) = assemble_note(ctx, id, pb.col_w(), None) else {
            continue;
        };
        loop {
            let available = pb.bottom - pb.y + TOLERANCE;
            if note.h <= available || continuations >= MAX_NOTE_PAGES {
                let height = note.h;
                add_items(pb, note.into_items(), height);
                break;
            }
            let cuts = note.cuts();
            let last_fit = cuts.partition_point(|&cut| cut <= available).checked_sub(1).and_then(|i| cuts.get(i)).copied();
            if let Some(cut) = last_fit.or_else(|| pb.at_top().then(|| cuts.first().copied()).flatten()) {
                let (first, rest) = note.split(cut);
                let height = first.h;
                add_items(pb, first.into_items(), height);
                note = rest;
            } else if pb.at_top() {
                let height = note.h;
                add_items(pb, note.into_items(), height);
                break;
            }
            pb.advance(block, pb.top);
            continuations += 1;
        }
    }
}

pub(crate) fn para_notes(doc: &Document, paragraph: &Paragraph, layout: &ParaLayout) -> Vec<(usize, u32)> {
    let mut refs = layout.notes.clone();
    for (cluster, item) in layout.clusters.iter().enumerate() {
        let ClKind::Object(i) = item.kind else {
            continue;
        };
        let Some(object) = paragraph.objects.get(i) else {
            continue;
        };
        if object.frame().is_some_and(|(_, _, position)| position.hidden) {
            continue;
        }
        for part in object.text_boxes() {
            refs.extend(doc.notes_in_text_box(part).into_iter().map(|id| (cluster, id)));
        }
    }
    refs
}

pub(crate) fn table_notes(ctx: &mut Ctx, pb: &mut PageBuilder, items: &[Placed]) {
    if pb.web {
        return;
    }
    let mut scheduled = pb.notes.iter().map(|n| n.id).collect::<HashSet<_>>();
    let before = pb.notes_h();
    for item in items {
        let Placed::Lines { story: StoryRef::Body, para, l0, l1, .. } = item else {
            continue;
        };
        let Some(first) = para.lines.get(*l0) else {
            continue;
        };
        let Some(last) = para.lines.get(l1.saturating_sub(1)) else {
            continue;
        };
        for &(cluster, id) in &para.notes {
            if cluster >= first.c0
                && cluster < last.c1
                && scheduled.insert(id)
                && let Some(note) = assemble_note(ctx, id, pb.sect.text_width(), Some(PartKind::Footnote))
            {
                pb.notes.push(note);
            }
        }
    }
    pb.bottom -= pb.notes_h() - before;
}

#[cfg(test)]
mod clipping_tests {
    use super::*;

    #[test]
    fn crossing_rules_share_a_single_point_in_either_direction() {
        for (x0, y0, x1, y1) in [(2., 0., 10., 4.), (10., 4., 2., 0.)] {
            let rule = Placed::Rule { x0, y0, x1, y1, border: Border::single(1.) };
            let (mut top, mut bottom) = (Vec::new(), Vec::new());
            split_item(rule, 1., &mut top, &mut bottom);
            for (items, min, max) in [(top, 0., 1.), (bottom, 1., 4.)] {
                let [Placed::Rule { x0, y0, x1, y1, .. }] = items.as_slice() else { panic!("missing rule") };
                assert_eq!((y0.min(*y1), y0.max(*y1)), (min, max));
                assert!([(*x0, *y0), (*x1, *y1)].contains(&(4., 1.)));
            }
        }
    }
}
