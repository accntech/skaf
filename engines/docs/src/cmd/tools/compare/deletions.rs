//! Normalize the comparison input without accepting insertions, formatting,
//! or other history. Keep the original revision table for the diff.
use super::*;
use skaf_docs_model::{Blocks, PartKind, Row, SectionProps, Table};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    slice,
};

#[derive(Clone, Copy)]
enum Link {
    Note(u32),
    Box(u32),
}

impl Link {
    fn target(self, doc: &Document) -> Option<u32> {
        let (id, note) = match self {
            Self::Note(id) => (id, true),
            Self::Box(id) => (id, false),
        };
        let part = doc.parts.get(&id)?;
        let valid = if note { matches!(part.kind, PartKind::Footnote | PartKind::Endnote) } else { part.kind == PartKind::TextBox };
        valid.then_some(id)
    }
}

fn anchors(root: &InlineObject, own: Option<u32>, mut emit: impl FnMut(Link)) {
    let mut next = Some(root);
    let mut siblings = Vec::new();
    loop {
        match next.take() {
            Some(InlineObject::NoteRef { id, .. }) if own != Some(*id) => emit(Link::Note(*id)),
            Some(InlineObject::Shape { story: Some(id), .. }) if own != Some(*id) => emit(Link::Box(*id)),
            Some(InlineObject::Group { children, .. }) if !children.is_empty() => siblings.push(children.iter()),
            _ => {}
        }
        while let Some(level) = siblings.last_mut() {
            if let Some(child) = level.next() {
                next = Some(&child.obj);
                break;
            }
            siblings.pop();
        }
        if next.is_none() {
            break;
        }
    }
}

pub(super) fn collect_object_story_refs(root: &InlineObject, own_part: Option<u32>, notes: &mut HashSet<u32>, boxes: &mut HashSet<u32>) {
    anchors(root, own_part, |link| match link {
        Link::Note(id) => {
            notes.insert(id);
        }
        Link::Box(id) => {
            boxes.insert(id);
        }
    });
}

struct Children<'a> {
    rows: slice::Iter<'a, Row>,
    cells: slice::Iter<'a, skaf_docs_model::Cell>,
    blocks: slice::Iter<'a, Arc<Block>>,
}

impl<'a> Children<'a> {
    fn new(table: &'a Table) -> Self {
        Self { rows: table.rows.iter(), cells: [].iter(), blocks: [].iter() }
    }
}

impl<'a> Iterator for Children<'a> {
    type Item = &'a Block;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(block) = self.blocks.next() {
                return Some(block.as_ref());
            }
            if let Some(cell) = self.cells.next() {
                self.blocks = cell.blocks.iter();
            } else {
                self.cells = self.rows.next()?.cells.iter();
            }
        }
    }
}

pub(super) fn for_each_para(blocks: &[Arc<Block>], mut visit: impl FnMut(&Paragraph)) {
    let mut parents = Vec::<Children<'_>>::new();
    for root in blocks {
        let mut next = Some(root.as_ref());
        while let Some(block) = next.take() {
            match block {
                Block::Text(para) => visit(para),
                Block::Grid(table) => parents.push(Children::new(table)),
            }
            while let Some(parent) = parents.last_mut() {
                if let Some(child) = parent.next() {
                    next = Some(child);
                    break;
                }
                parents.pop();
            }
        }
    }
}

struct RemovalCursor<'a> {
    spans: &'a [Range<usize>],
}

impl<'a> RemovalCursor<'a> {
    fn new(spans: &'a [Range<usize>]) -> Self {
        Self { spans }
    }

    fn covers(&mut self, byte: usize) -> bool {
        while let Some((first, next)) = self.spans.split_first() {
            if first.end > byte {
                return first.start <= byte;
            }
            self.spans = next;
        }
        false
    }
}

fn delete_bytes(para: &mut Paragraph, own: Option<u32>, emit: &mut impl FnMut(Link)) {
    let extent = para.text.len();
    let first = para.runs.iter().position(|run| run.len != 0);
    let mut rejected = Vec::<Range<usize>>::new();
    let mut cursor = 0usize;
    for run in &mut para.runs {
        let end = para.text.ceil_char_boundary(cursor.saturating_add(run.len).min(extent));
        run.len = end - cursor;
        if run.len != 0 && run.props.del.is_some() {
            if let Some(previous) = rejected.last_mut().filter(|previous| previous.end == cursor) {
                previous.end = end;
            } else {
                rejected.push(cursor..end);
            }
            run.len = 0;
        }
        cursor = end;
    }

    if extent > 0 && rejected.first().is_some_and(|range| range.start == 0 && range.end == extent) {
        let mut inherited = first.map_or_else(|| para.mark.clone(), |i| para.runs[i].props.clone());
        inherited.ins = para.mark.ins;
        inherited.del = para.mark.del;
        inherited.fmt_change = para.mark.fmt_change.take();
        para.mark = inherited;
    }

    if !rejected.is_empty() {
        if !para.objects.is_empty() {
            let mut skip = RemovalCursor::new(&rejected);
            let mut markers = para.text.match_indices(OBJ);
            para.objects.retain(|object| {
                if markers.next().is_some_and(|(offset, _)| skip.covers(offset)) {
                    anchors(object, own, &mut *emit);
                    false
                } else {
                    true
                }
            });
        }
        if let [only] = rejected.as_slice() {
            para.text.replace_range(only.clone(), "");
        } else {
            let mut select = RemovalCursor::new(&rejected);
            let mut at = 0;
            para.text.retain(|character| {
                let first = at;
                at += character.len_utf8();
                !select.covers(first)
            });
        }
    }
    para.normalize();
    para.touch();
}

fn paragraph_deletions(p: &Paragraph) -> bool {
    p.mark.del.is_some() || p.runs.iter().any(|run| run.props.del.is_some())
}

fn edit_top(para: &mut Paragraph, owner: Option<u32>, remove_mark: bool, emit: &mut impl FnMut(Link)) -> bool {
    if para.runs.iter().any(|run| run.props.del.is_some()) {
        delete_bytes(para, owner, emit);
    }
    if remove_mark && para.mark.del.take().is_some() {
        para.touch();
    }
    para.mark.del.is_some()
}

fn restore_successor_section(block: &mut Arc<Block>, previous: &SectionProps) -> bool {
    if block.as_para().is_some_and(|para| para.section.is_some())
        && let Block::Text(para) = Arc::make_mut(block)
        && let Some(section) = para.section.as_deref_mut()
    {
        section.absorb(previous);
        true
    } else {
        false
    }
}

fn extract_para(block: Arc<Block>) -> Paragraph {
    match Arc::unwrap_or_clone(block) {
        Block::Text(para) => para,
        Block::Grid(_) => Paragraph::new(),
    }
}

fn resolve_marks(blocks: &mut Blocks, mut final_section: Option<&mut SectionProps>) {
    let mut input = std::mem::take(blocks);
    let mut left_paragraphs = input.iter().filter(|block| block.as_para().is_some()).count();
    let mut reverse = Vec::<Arc<Block>>::with_capacity(input.len());
    let mut later_section = None;
    while let Some(mut survivor) = input.pop() {
        let Some(tail) = survivor.as_para() else {
            reverse.push(survivor);
            continue;
        };
        if tail.mark.del.is_some() {
            let before_table = input.last().is_some_and(|block| block.as_table().is_some());
            let after_table = reverse.last().is_some_and(|block| block.as_table().is_some());
            if tail.is_empty() && tail.section.is_none() && left_paragraphs > 1 && !(before_table && after_table) {
                left_paragraphs -= 1;
                if reverse.first().is_some_and(|block| block.as_table().is_some()) || reverse.is_empty() && before_table {
                    reverse.insert(0, para_block(Paragraph::new()));
                    left_paragraphs += 1;
                    later_section = later_section.map(|index: usize| index + 1);
                }
                continue;
            }
            if let Block::Text(para) = Arc::make_mut(&mut survivor) {
                para.mark.del = None;
                para.touch();
            }
        }
        let mut start = input.len();
        while start > 0 && input[start - 1].as_para().is_some_and(|para| para.mark.del.is_some()) {
            start -= 1;
        }
        left_paragraphs -= input.len() - start;
        let prefix = &input[start..];
        if let Some(final_section) = final_section.as_deref_mut() {
            for prior in prefix.iter().rev().filter_map(|block| block.as_para()?.section.as_deref()) {
                if !restore_successor_section(&mut survivor, prior)
                    && !later_section.and_then(|i| reverse.get_mut(i)).is_some_and(|next| restore_successor_section(next, prior))
                {
                    final_section.absorb(prior);
                }
            }
        }
        if let Some(first) = prefix.iter().position(|block| block.as_para().is_some_and(|para| !para.is_empty())) {
            let mut remaining = input.drain(start + first..);
            if let Some(base) = remaining.next() {
                let tail = extract_para(survivor);
                let mut joined = extract_para(base);
                for p in remaining.map(extract_para).chain([tail]) {
                    joined.text.push_str(&p.text);
                    joined.runs.extend(p.runs);
                    joined.objects.extend(p.objects);
                    joined.section = p.section;
                    joined.mark = p.mark;
                }
                joined.normalize();
                joined.touch();
                survivor = para_block(joined);
            }
        }
        input.truncate(start);
        if final_section.is_some() && survivor.as_para().is_some_and(|para| para.section.is_some()) {
            later_section = Some(reverse.len());
        }
        reverse.push(survivor);
    }
    reverse.reverse();
    *blocks = reverse;
}

fn dirty_tables(root: &Blocks) -> HashMap<*const Block, bool> {
    struct Scan<'a> {
        address: *const Block,
        children: Children<'a>,
        dirty: bool,
    }
    let mut outcome = HashMap::new();
    let mut stack = Vec::<Scan<'_>>::new();
    for root in root {
        let Some(table) = root.as_table() else { continue };
        if outcome.contains_key(&Arc::as_ptr(root)) {
            continue;
        }
        stack.push(Scan { address: Arc::as_ptr(root), children: Children::new(table), dirty: false });
        while let Some(parent) = stack.last_mut() {
            match parent.children.next() {
                Some(Block::Text(para)) => parent.dirty |= paragraph_deletions(para),
                Some(block @ Block::Grid(table)) => {
                    let key = std::ptr::from_ref(block);
                    if let Some(&has) = outcome.get(&key) {
                        parent.dirty |= has;
                    } else {
                        stack.push(Scan { address: key, children: Children::new(table), dirty: false });
                    }
                }
                None => {
                    let Some(result) = stack.pop() else { break };
                    outcome.insert(result.address, result.dirty);
                    if let Some(next) = stack.last_mut() {
                        next.dirty |= result.dirty;
                    }
                }
            }
        }
    }
    outcome
}

fn normalize_story(root: &mut Blocks, owner: Option<u32>, last: Option<&mut SectionProps>, loose: bool, emit: &mut impl FnMut(Link)) {
    enum Branch<'a> {
        Container(&'a mut Blocks, Option<&'a mut SectionProps>),
        Blocks(slice::IterMut<'a, Arc<Block>>),
        Rows(slice::IterMut<'a, Row>),
        Cells(slice::IterMut<'a, skaf_docs_model::Cell>),
    }
    let dirty = dirty_tables(root);
    let mut pending = vec![Branch::Container(root, last)];
    while let Some(branch) = pending.pop() {
        match branch {
            Branch::Container(blocks, last) => {
                let mut deleted_mark = false;
                for block in blocks.iter_mut() {
                    if block.as_para().is_some_and(paragraph_deletions)
                        && let Block::Text(para) = Arc::make_mut(block)
                    {
                        deleted_mark |= edit_top(para, owner, loose, emit);
                    }
                }
                if deleted_mark && !loose {
                    resolve_marks(blocks, last);
                }
                pending.push(Branch::Blocks(blocks.iter_mut()));
            }
            Branch::Blocks(mut iter) => {
                if let Some(block) = iter.find(|block| dirty.get(&Arc::as_ptr(block)) == Some(&true)) {
                    pending.push(Branch::Blocks(iter));
                    if let Block::Grid(table) = Arc::make_mut(block) {
                        pending.push(Branch::Rows(table.rows.iter_mut()));
                    }
                }
            }
            Branch::Rows(mut iter) => {
                if let Some(row) = iter.next() {
                    pending.extend([Branch::Rows(iter), Branch::Cells(row.cells.iter_mut())]);
                }
            }
            Branch::Cells(mut iter) => {
                if let Some(cell) = iter.next() {
                    pending.extend([Branch::Cells(iter), Branch::Container(&mut cell.blocks, None)]);
                }
            }
        }
    }
}

fn outgoing(doc: &Document, story: StoryRef, mut visit: impl FnMut(Link)) {
    let owner = match story {
        StoryRef::Body => None,
        StoryRef(Some(id)) => Some(id),
    };
    if let Some(blocks) = doc.story(story) {
        for_each_para(blocks, |para| {
            for object in &para.objects {
                anchors(object, owner, &mut visit);
            }
        });
    }
    if let Some(id) = owner.and_then(|id| doc.parts.get(&id)?.body.next).filter(|&id| Some(id) != owner) {
        visit(Link::Box(id));
    }
}

fn append(unseen: &mut HashSet<u32>, todo: &mut Vec<u32>, id: u32) {
    if unseen.insert(id) {
        todo.push(id);
    }
}

/// Traverse only once per reached story. A shared note or box stays alive
/// if any root still references it. Previously unreferenced notes are roots
/// unless a deletion made them candidates to remove.
fn prune(doc: &mut Document, removed: HashSet<u32>) {
    if removed.is_empty() {
        return;
    }
    let mut candidates = removed;
    let mut todo: Vec<u32> = candidates.iter().copied().collect();
    while let Some(id) = todo.pop() {
        outgoing(doc, StoryRef::part(id), |link| {
            if let Some(id) = link.target(doc) {
                append(&mut candidates, &mut todo, id);
            }
        });
    }

    let mut keep = HashSet::new();
    for (&id, part) in &doc.parts {
        if match part.kind {
            PartKind::Header | PartKind::Footer | PartKind::Comment => true,
            PartKind::Footnote | PartKind::Endnote => !candidates.contains(&id),
            PartKind::TextBox => false,
        } {
            append(&mut keep, &mut todo, id);
        }
    }
    let mut visit = |link: Link| {
        if let Some(id) = link.target(doc) {
            append(&mut keep, &mut todo, id);
        }
    };
    outgoing(doc, StoryRef::Body, &mut visit);
    for separator in [&doc.footnote_separators, &doc.endnote_separators] {
        for blocks in [&separator.separator, &separator.continuation_separator, &separator.continuation_notice].into_iter().flatten() {
            for_each_para(blocks, |para| {
                for object in &para.objects {
                    anchors(object, None, &mut visit);
                }
            });
        }
    }
    while let Some(id) = todo.pop() {
        outgoing(doc, StoryRef::part(id), |link| {
            if let Some(other) = link.target(doc) {
                append(&mut keep, &mut todo, other);
            }
        });
    }
    let mut dropped_box = false;
    doc.parts.retain(|id, part| {
        let keep = keep.contains(id) || !candidates.contains(id);
        dropped_box |= !keep && part.kind == PartKind::TextBox;
        keep
    });
    if dropped_box {
        let present: HashSet<_> = doc.parts.keys().copied().collect();
        for part in doc.parts.values_mut() {
            if part.body.next.is_some_and(|next| !present.contains(&next)) {
                part.body.next = None;
            }
        }
    }
}

pub(super) fn accept_tracked_deletions(doc: &mut Document) {
    // The paragraph walk cannot borrow both the parts table and the live
    // document. Record the kind along with the id for later validation.
    let mut notes = HashSet::new();
    let mut boxes = HashSet::new();
    let mut deleted = |link| match link {
        Link::Note(id) => {
            notes.insert(id);
        }
        Link::Box(id) => {
            boxes.insert(id);
        }
    };
    normalize_story(&mut doc.body, None, Some(&mut doc.last_section), false, &mut deleted);
    for (&id, part) in &mut doc.parts {
        normalize_story(&mut part.blocks, Some(id), None, false, &mut deleted);
    }
    for separator in [&mut doc.footnote_separators, &mut doc.endnote_separators] {
        for blocks in [&mut separator.separator, &mut separator.continuation_separator, &mut separator.continuation_notice].into_iter().flatten() {
            normalize_story(blocks, None, None, true, &mut deleted);
        }
    }
    let candidates = notes.into_iter().map(Link::Note).chain(boxes.into_iter().map(Link::Box)).filter_map(|link| link.target(doc)).collect();
    prune(doc, candidates);
    doc.prune_text_boxes();
    doc.ensure_nonempty();
}
