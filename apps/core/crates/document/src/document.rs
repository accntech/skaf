use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::RandomState},
    sync::{Arc, Weak},
};

mod addressing;
mod sections;
mod traversal;

mod projection;

use crate::{
    Document,
    block::{Block, Blocks, BoxBudget, para_block},
    edit,
    error::{DocError, Result},
    para,
    para::{InlineObject, Paragraph},
    parts::{MAX_LINKED_BOXES, NoteSeparators, Part, PartKind, PermRange, PermissionSpan, TextBody, free_id},
    position::{Path, Pos, StoryRef},
    props::CharProps,
    section,
    section::SectionProps,
    settings::{CoreProps, CustomProp, Settings},
    styles::StyleSheet,
    table::Table,
};

// Keep byte ownership in the document map. The lookup index stores only
// digests and keys, so old package bytes can be dropped even when a caller
// replaces a media value directly.
#[derive(Clone, Default)]
pub(crate) struct MediaIndex {
    // Undo snapshots share the lookup until a new entry or owner changes it.
    by_digest: Arc<HashMap<u64, MediaKeys>>,
    hash: RandomState,
    generated: Arc<HashMap<String, Weak<Vec<u8>>>>,
    len: usize,
    next: usize,
}

#[derive(Clone)]
struct MediaKeys {
    first: String,
    others: Vec<String>,
}

impl MediaKeys {
    fn new(first: String) -> Self {
        Self { first, others: Vec::new() }
    }

    fn names(&self) -> impl Iterator<Item = &str> + '_ {
        std::iter::once(self.first.as_str()).chain(self.others.iter().map(String::as_str))
    }

    fn remove(&mut self, key: &str) -> bool {
        if self.first == key {
            if self.others.is_empty() {
                return true;
            }
            self.first = self.others.remove(0);
        } else if let Some(index) = self.others.iter().position(|name| name == key) {
            self.others.remove(index);
        }
        false
    }
}

impl MediaIndex {
    fn digest(&self, data: &[u8]) -> u64 {
        use std::hash::BuildHasher;
        self.hash.hash_one(data)
    }

    fn rebuild(&mut self, media: &BTreeMap<String, Arc<Vec<u8>>>) {
        use std::hash::BuildHasher;

        // Reuse exclusive storage. A shared map can be replaced in one pass.
        if Arc::get_mut(&mut self.by_digest).is_none() {
            self.by_digest = Arc::default();
        }
        let map = Arc::make_mut(&mut self.by_digest);
        map.clear();
        map.reserve(media.len());
        for (key, data) in media {
            let digest = self.hash.hash_one(data.as_slice());
            map.entry(digest).and_modify(|entry| entry.others.push(key.clone())).or_insert_with(|| MediaKeys::new(key.clone()));
        }
        self.len = media.len();
        let current = |key: &String, reference: &Weak<Vec<u8>>| media.get(key).is_some_and(|data| reference.as_ptr() == Arc::as_ptr(data));
        if !self.generated.iter().all(|(key, reference)| current(key, reference)) {
            Arc::make_mut(&mut self.generated).retain(|key, reference| current(key, reference));
        }
    }

    fn match_key(&self, media: &BTreeMap<String, Arc<Vec<u8>>>, key: &str, bytes: &[u8]) -> bool {
        media.get(key).is_some_and(|data| data.as_slice() == bytes)
    }
}

/// Suspend a story only while visiting a nested table. The stack grows with
/// table depth, even for documents with millions of sibling paragraphs.
fn story_uses_media(story: &Blocks, key: &str) -> bool {
    let mut parents = Vec::new();
    let mut remaining = story.iter();
    loop {
        match remaining.next().map(Arc::as_ref) {
            Some(Block::Text(para)) => {
                if para.objects.iter().any(|item| object_references_media(item, key)) {
                    return true;
                }
                continue;
            }
            Some(Block::Grid(table)) => parents.push((remaining, table.rows.iter().flat_map(|row| &row.cells))),
            None => {}
        }
        let Some((siblings, cells)) = parents.last_mut() else { return false };
        if let Some(cell) = cells.next() {
            let revisions = std::iter::successors(Some(&cell.props), |props| props.fmt_change.as_ref().map(|change| &change.edit.previous));
            if revisions.filter_map(|props| props.picture.as_ref()).any(|picture| picture.media == key) {
                return true;
            }
            remaining = cell.blocks.iter();
        } else {
            remaining = siblings.clone();
            parents.pop();
        }
    }
}

fn object_references_media(object: &InlineObject, key: &str) -> bool {
    let mut current = Some(object);
    let mut children = Vec::new();
    while let Some(object) = current {
        match object {
            InlineObject::Image { media, .. } if media == key => return true,
            InlineObject::Graphic { graphic, .. }
                if graphic.items.iter().any(|item| matches!(item, crate::graphic::GraphicItem::Image { media, .. } if media == key)) =>
            {
                return true;
            }
            InlineObject::Group { children: members, .. } => children.extend(members.iter().rev().map(|child| &child.obj)),
            _ => {}
        }
        current = children.pop();
    }
    false
}

impl std::fmt::Debug for MediaIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MediaIndex")
    }
}

// Restrict each table, row and cell to the requested side of the starting
// address. Without a boundary, walk the entire level in the chosen direction.
fn route_indices<'a>(len: usize, route: &[u32], reverse: bool, bound: Option<&'a [u32]>) -> (impl Iterator<Item = usize> + use<>, Option<&'a [u32]>) {
    let bound = bound.filter(|path| path.starts_with(route));
    let next = bound.and_then(|path| path.get(route.len())).map(|&index| index as usize);
    let (left, right) = if reverse {
        (0, next.map_or(if bound.is_some() { 0 } else { len }, |index| index.saturating_add(1).min(len)))
    } else {
        (next.unwrap_or(0).min(len), len)
    };
    ((0..right - left).map(move |offset| if reverse { right - 1 - offset } else { left + offset }), bound)
}

fn visit_blocks<'doc, R>(
    blocks: &'doc Blocks,
    route: &mut Vec<u32>,
    depth: usize,
    reverse: bool,
    bound: Option<&[u32]>,
    visit: &mut impl FnMut(&[u32], &'doc Paragraph) -> Option<R>,
) -> Option<R> {
    if depth > crate::PARA_WALK_DEPTH {
        return None;
    }
    let (indices, bound) = route_indices(blocks.len(), route, reverse, bound);
    for index in indices {
        crate::work::steps(1);
        route.push(index as u32);
        let found = match blocks[index].as_ref() {
            Block::Text(paragraph) => visit(route, paragraph),
            Block::Grid(table) if depth < crate::PARA_WALK_DEPTH => visit_table(table, route, depth, reverse, bound, visit),
            Block::Grid(_) => None,
        };
        route.pop();
        if found.is_some() {
            return found;
        }
    }
    None
}

fn visit_table<'doc, R>(
    table: &'doc Table,
    route: &mut Vec<u32>,
    depth: usize,
    reverse: bool,
    bound: Option<&[u32]>,
    visit: &mut impl FnMut(&[u32], &'doc Paragraph) -> Option<R>,
) -> Option<R> {
    let (rows, bound) = route_indices(table.rows.len(), route, reverse, bound);
    for row in rows {
        route.push(row as u32);
        let cells = &table.rows[row].cells;
        let (columns, bound) = route_indices(cells.len(), route, reverse, bound);
        let mut found = None;
        for col in columns {
            route.push(col as u32);
            found = visit_blocks(&cells[col].blocks, route, depth + 1, reverse, bound, visit);
            route.pop();
            if found.is_some() {
                break;
            }
        }
        route.pop();
        if found.is_some() {
            return found;
        }
    }
    None
}

fn needs_paragraph(blocks: &Blocks) -> bool {
    blocks.last().and_then(|block| block.as_para()).is_none()
}

// Each box can have at most one successor and one predecessor. Claim
// incoming edges in document part order so the smallest source ID wins.
#[derive(Default)]
struct BoxRoutes {
    next: HashMap<u32, u32>,
    previous: HashMap<u32, u32>,
}

impl BoxRoutes {
    fn index(doc: &Document) -> Self {
        let mut routes = Self::default();
        for (&source, part) in &doc.parts {
            let Some(target) = part.body.next else { continue };
            if target == source || part.kind != PartKind::TextBox || doc.box_part_id(StoryRef::part(target)).is_none() {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = routes.previous.entry(target) {
                slot.insert(source);
                routes.next.insert(source, target);
            }
        }
        routes
    }

    fn starts<'a>(&'a self, doc: &'a Document) -> impl Iterator<Item = u32> + 'a {
        doc.parts.keys().copied().filter(|id| self.next.contains_key(id) && !self.previous.contains_key(id))
    }

    fn walk(&self, first: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(Some(first), |id| self.next.get(id).copied()).take(MAX_LINKED_BOXES)
    }

    fn containing(&self, mut id: u32) -> Option<Vec<u32>> {
        // An orphaned cycle and a link beyond the traversal budget have
        // no visible head. Neither case requires a visited-set allocation.
        for _ in 0..MAX_LINKED_BOXES {
            match self.previous.get(&id) {
                Some(&parent) => id = parent,
                None => return self.next.contains_key(&id).then(|| self.walk(id).collect()),
            }
        }
        None
    }
}

#[derive(Default)]
struct StoryQueue {
    seen: HashSet<StoryRef>,
    order: Vec<StoryRef>,
    cursor: usize,
}

impl StoryQueue {
    fn push(&mut self, story: StoryRef) {
        if self.seen.insert(story) {
            self.order.push(story);
        }
    }

    fn next(&mut self) -> Option<StoryRef> {
        let next = self.order.get(self.cursor).copied()?;
        self.cursor += 1;
        Some(next)
    }
}

fn box_edge(id: u32) -> (u32, &'static [PartKind]) {
    (id, &[PartKind::TextBox])
}

fn visit_objects(blocks: &Blocks, accepted: bool, mut visit: impl FnMut(&InlineObject)) {
    for block in blocks {
        edit::each_para(block, 0, &mut |paragraph| {
            if accepted {
                paragraph.live_objects().into_iter().for_each(&mut visit);
            } else {
                paragraph.objects.iter().for_each(&mut visit);
            }
        });
    }
}

fn block_has_object(block: &Block, wants: &dyn Fn(&InlineObject) -> bool) -> bool {
    let mut found = false;
    edit::each_para(block, 0, &mut |paragraph| found = found || paragraph.objects.iter().any(wants));
    found
}

fn change_objects(block: &mut Arc<Block>, wants: &dyn Fn(&InlineObject) -> bool, apply: &mut dyn FnMut(&mut InlineObject)) {
    edit::each_para_mut(Arc::make_mut(block), 0, &mut |paragraph| {
        let mut matched = paragraph.objects.iter_mut().filter(|object| wants(object));
        if let Some(first) = matched.next() {
            apply(first);
            matched.for_each(&mut *apply);
            paragraph.touch();
        }
    });
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Self::from_body(vec![para_block(Paragraph::default())])
    }

    pub fn from_text(text: &str) -> Self {
        // Splitting on LF retains an empty paragraph after a final newline.
        let lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
        let paragraphs = lines.map(|line| Paragraph::with_text(line, CharProps::default()));
        Self::from_body(paragraphs.map(para_block).collect())
    }

    pub(crate) fn from_body(body: Blocks) -> Self {
        Self {
            body,
            last_section: SectionProps::default(),
            styles: Arc::new(StyleSheet::builtin()),
            numbering: Arc::default(),
            settings: Settings::default(),
            core: CoreProps::default(),
            custom_props: Vec::new(),
            sources: Vec::new(),
            media: BTreeMap::new(),
            media_index: MediaIndex::default(),
            passthrough: BTreeMap::new(),
            revisions: Vec::new(),
            comments: BTreeMap::new(),
            glossary: Vec::new(),
            parts: BTreeMap::new(),
            footnote_separators: NoteSeparators::default(),
            endnote_separators: NoteSeparators::default(),
            embedded_fonts: Default::default(),
            missing_pictures: Default::default(),
            skipped_parts: Vec::new(),
            fit_state: None,
            kept: Default::default(),
        }
    }

    pub fn ensure_nonempty(&mut self) {
        if needs_paragraph(&self.body) {
            self.body.push(para_block(Paragraph::default()));
        }
        for block in &mut self.body {
            let requires_repair =
                block.as_table().is_some_and(|table| table.rows.iter().flat_map(|row| &row.cells).any(|cell| needs_paragraph(&cell.blocks)));
            if requires_repair && let Block::Grid(table) = Arc::make_mut(block) {
                for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                    if needs_paragraph(&cell.blocks) {
                        cell.blocks.push(para_block(Paragraph::default()));
                    }
                }
            }
        }
        for part in self.parts.values_mut().filter(|part| part.blocks.is_empty()) {
            part.blocks.push(para_block(Paragraph::default()));
        }
    }

    pub fn story(&self, address: StoryRef) -> Option<&Blocks> {
        let Some(id) = address.0 else { return Some(&self.body) };
        Some(&self.parts.get(&id)?.blocks)
    }

    pub fn story_is_empty(&self, address: StoryRef) -> bool {
        let Some(content) = self.story(address) else { return false };
        content.iter().all(|block| {
            let Some(para) = block.as_para() else { return false };
            para.objects.iter().all(InlineObject::is_marker)
                && para.text.chars().all(|c| match c {
                    para::LINE_BREAK | para::COLUMN_BREAK | para::PAGE_BREAK => false,
                    para::OBJ => true,
                    c => c.is_whitespace(),
                })
        })
    }

    pub fn story_mut(&mut self, address: StoryRef) -> Result<&mut Blocks> {
        let Some(id) = address.0 else { return Ok(&mut self.body) };
        let part = self.parts.get_mut(&id).ok_or(DocError::BadStory(address))?;
        Ok(&mut part.blocks)
    }

    pub fn add_part(&mut self, kind: PartKind, blocks: Blocks) -> u32 {
        match self.try_add_part(kind, blocks) {
            Ok(id) => id,
            Err(problem) => {
                log::error!("add_part: {problem}");
                0
            }
        }
    }

    pub fn try_add_part(&mut self, kind: PartKind, mut blocks: Blocks) -> Result<u32> {
        let next = match self.parts.last_key_value() {
            None => Some(1),
            Some((&latest, _)) if latest < u32::MAX => Some(latest + 1),
            // A file can reserve the last identity. Only this case needs a
            // search through the occupied keys for a gap.
            Some(_) => {
                let mut gap = Some(1u32);
                for &occupied in self.parts.range(1..).map(|(key, _)| key) {
                    if gap != Some(occupied) {
                        break;
                    }
                    gap = occupied.checked_add(1);
                }
                gap
            }
        };
        let id = next.ok_or_else(|| DocError::Invalid("no free part id".into()))?;
        if blocks.is_empty() {
            blocks = vec![para_block(Paragraph::default())];
        }
        self.parts.insert(id, Part::new(kind, blocks, TextBody::default()));
        Ok(id)
    }

    fn box_reachability_roots(&self) -> StoryQueue {
        let mut roots = StoryQueue::default();
        roots.push(StoryRef::Body);
        for (&id, part) in &self.parts {
            if part.kind != PartKind::TextBox {
                roots.push(StoryRef::part(id));
            }
        }
        roots
    }

    fn shown_text_boxes_in(&self, accepted: bool) -> BTreeSet<u32> {
        let mut walks = self.box_reachability_roots();
        self.follow_stories(&mut walks, accepted, |object| object.text_boxes().into_iter().map(box_edge).collect());
        walks.order.into_iter().filter_map(|story| self.box_part_id(story)).collect()
    }

    fn box_part_id(&self, story: StoryRef) -> Option<u32> {
        let StoryRef(Some(id)) = story else { return None };
        self.parts.get(&id).filter(|part| part.kind == PartKind::TextBox).map(|_| id)
    }

    /// Reclaim text box parts with no anchor or live incoming link.
    pub fn prune_text_boxes(&mut self) -> usize {
        if self.parts.values().all(|part| part.kind != PartKind::TextBox) {
            return 0;
        }
        let mut walks = self.box_reachability_roots();
        for blocks in self.note_separator_blocks() {
            visit_objects(blocks, false, |object| {
                for id in object.text_boxes() {
                    let story = StoryRef::part(id);
                    if self.box_part_id(story).is_some() {
                        walks.push(story);
                    }
                }
            });
        }

        while let Some(story) = walks.next() {
            let mut follow = |id| {
                let target = StoryRef::part(id);
                if self.box_part_id(target).is_some() {
                    walks.push(target);
                }
            };
            if let Some(blocks) = self.story(story) {
                visit_objects(blocks, false, |object| object.text_boxes().into_iter().for_each(&mut follow));
            }
            if let Some(next) = self.box_part_id(story).and_then(|id| self.parts.get(&id)).and_then(|part| part.body.next) {
                follow(next);
            }
        }

        let before = self.parts.len();
        self.parts.retain(|id, part| part.kind != PartKind::TextBox || walks.seen.contains(&StoryRef::part(*id)));
        let removed = before - self.parts.len();
        if removed != 0 {
            let surviving: HashSet<_> = self.parts.keys().copied().collect();
            for part in self.parts.values_mut() {
                part.body.next = part.body.next.filter(|id| surviving.contains(id));
            }
        }
        removed
    }

    /// Return each chain headed by an unlinked box. The lowest source id wins a
    /// collision and links without a head are ignored.
    pub fn text_box_chains(&self) -> Vec<Vec<u32>> {
        let routes = BoxRoutes::index(self);
        routes.starts(self).map(|first| routes.walk(first).collect()).collect()
    }

    pub fn text_box_chain(&self, part: u32) -> Option<Vec<u32>> {
        self.box_part_id(StoryRef::part(part))?;
        BoxRoutes::index(self).containing(part)
    }

    pub fn text_box_sizes(&self, ids: &BTreeSet<u32>) -> BTreeMap<u32, (f32, f32)> {
        let mut sizes = BTreeMap::new();
        if ids.is_empty() {
            return sizes;
        }
        for blocks in self.story_blocks() {
            visit_objects(blocks, false, |object| match object {
                InlineObject::Shape { story: Some(id), w, h, .. } if ids.contains(id) => {
                    sizes.entry(*id).or_insert((*w, *h));
                }
                InlineObject::Group { w, h, .. } => {
                    for (rect, child) in object.group_rects(0.0, 0.0, *w, *h) {
                        if let Some(id) = child.text_box().filter(|id| ids.contains(id)) {
                            sizes.entry(id).or_insert((rect[2], rect[3]));
                        }
                    }
                }
                _ => {}
            });
            if sizes.len() == ids.len() {
                break;
            }
        }
        sizes
    }

    /// Visit anchored text box objects in place, without visiting header or note stories.
    pub fn objects_in_reading_order(&self, f: &mut dyn FnMut(&InlineObject)) {
        self.objects_in_reading_order_at(&mut |paragraph, index| {
            f(&paragraph.objects[index]);
            true
        });
    }

    pub fn objects_in_reading_order_at(&self, f: &mut dyn FnMut(&Paragraph, usize) -> bool) {
        self.read_objects(&self.body, &mut BoxBudget::default(), &mut |_, paragraph, index| f(paragraph, index));
    }

    pub fn objects_in_reading_order_by_block(&self, f: &mut dyn FnMut(usize, &Paragraph, usize) -> bool) {
        self.read_objects(&self.body, &mut BoxBudget::default(), f);
    }

    pub fn notes_in_text_box(&self, part: u32) -> Vec<u32> {
        let mut budget = BoxBudget::default();
        let mut notes = Vec::new();
        self.read_box(part, 0, &mut budget, &mut |_, p, index| {
            if let InlineObject::NoteRef { id, .. } = &p.objects[index] {
                notes.push(*id);
            }
            true
        });
        notes
    }

    fn read_box(&self, id: u32, anchor: usize, budget: &mut BoxBudget, visit: &mut dyn FnMut(usize, &Paragraph, usize) -> bool) {
        let Some(part) = self.parts.get(&id).filter(|part| part.kind == PartKind::TextBox) else { return };
        budget.visit(id, |budget| {
            for block in &part.blocks {
                self.read_block_objects(block, anchor, budget, visit);
            }
        });
    }

    fn read_objects(&self, blocks: &Blocks, budget: &mut BoxBudget, visit: &mut dyn FnMut(usize, &Paragraph, usize) -> bool) {
        for (anchor, block) in blocks.iter().enumerate() {
            self.read_block_objects(block, anchor, budget, visit);
        }
    }

    fn read_block_objects(&self, block: &Block, anchor: usize, budget: &mut BoxBudget, visit: &mut dyn FnMut(usize, &Paragraph, usize) -> bool) {
        edit::each_para(block, 0, &mut |paragraph| {
            for (index, obj) in paragraph.objects.iter().enumerate() {
                if visit(anchor, paragraph, index) {
                    for id in obj.text_boxes() {
                        self.read_box(id, anchor, budget, visit);
                    }
                }
            }
        });
    }

    fn follow_stories(&self, walks: &mut StoryQueue, accepted: bool, mut edges: impl FnMut(&InlineObject) -> Vec<(u32, &'static [PartKind])>) {
        while let Some(story) = walks.next() {
            let Some(blocks) = self.story(story) else { continue };
            visit_objects(blocks, accepted, |object| {
                for (id, kinds) in edges(object) {
                    if self.parts.get(&id).is_some_and(|part| kinds.contains(&part.kind)) {
                        walks.push(StoryRef::part(id));
                    }
                }
            });
        }
    }

    fn story_blocks(&self) -> impl Iterator<Item = &Blocks> {
        std::iter::once(&self.body).chain(self.parts.values().map(|part| &part.blocks))
    }

    fn note_separator_blocks(&self) -> impl Iterator<Item = &Blocks> {
        [&self.footnote_separators, &self.endnote_separators].into_iter().flat_map(NoteSeparators::stories)
    }

    /// Allocate after the largest drawing id, or find the first hole if the
    /// largest representable id is in use.
    pub fn next_shape_id(&self) -> u32 {
        let mut max = 0;
        self.visit_shape_ids(|id| max = max.max(id));
        if let Some(next) = max.checked_add(1) {
            return next;
        }
        let mut used = Vec::new();
        self.visit_shape_ids(|id| used.push(id));
        free_id(Some(max), used.into_iter(), 1).unwrap_or(0)
    }

    fn visit_shape_ids(&self, mut visit: impl FnMut(u32)) {
        for blocks in self.story_blocks().chain(self.note_separator_blocks()) {
            visit_objects(blocks, false, |root| {
                let mut object = Some(root);
                let mut levels = Vec::new();
                while let Some(current) = object.take() {
                    match current {
                        InlineObject::Shape { extra, .. } if extra.id != 0 => visit(extra.id),
                        InlineObject::Group { children, .. } => levels.push(children.iter()),
                        _ => {}
                    }
                    while let Some(level) = levels.last_mut() {
                        if let Some(child) = level.next() {
                            object = Some(&child.obj);
                            break;
                        }
                        levels.pop();
                    }
                }
            });
        }
    }

    pub fn has_inline_object(&self, matches: impl Fn(&InlineObject) -> bool) -> bool {
        self.story_blocks().flatten().any(|block| block_has_object(block, &matches))
    }

    pub fn objects_mut(&mut self, wants: &dyn Fn(&InlineObject) -> bool, f: &mut dyn FnMut(&mut InlineObject)) {
        for block in self.story_blocks_mut().flatten() {
            if block_has_object(block, wants) {
                change_objects(block, wants, f);
            }
        }
    }

    /// Refresh a drawing while preserving a reader's original markup.
    pub fn fill_objects(&mut self, wants: &dyn Fn(&InlineObject) -> bool, f: &mut dyn FnMut(&mut InlineObject)) {
        let mut preserve_story = Vec::new();
        if let Some(kept) = self.kept.get()
            && !kept.story_fps.is_empty()
            && self.parts.values().flat_map(|part| &part.blocks).any(|block| block_has_object(block, wants))
        {
            preserve_story.extend(kept.story_fps.iter().filter_map(|(&id, &fingerprint)| {
                let matches = fingerprint == crate::kept::story_fingerprint(self, id);
                matches.then_some(id)
            }));
        }
        let preserve_markup = self.kept.get().is_some_and(crate::kept::KeptXml::has_block_references);
        let mut changed = Vec::new();
        for block in self.story_blocks_mut().flatten() {
            if !block_has_object(block, wants) {
                continue;
            }
            let previous = preserve_markup.then(|| crate::kept::identities(block));
            change_objects(block, wants, f);
            if let Some(previous) = previous {
                changed.push((previous, crate::kept::identities(block)));
            }
        }

        let fingerprints: Vec<_> = preserve_story.into_iter().map(|id| (id, crate::kept::story_fingerprint(self, id))).collect();
        self.kept.refresh_references(&changed, &fingerprints);
    }

    /// Repair runs and inline object slots throughout a loaded document.
    pub fn normalize_runs(&mut self) {
        let notes = [&mut self.footnote_separators, &mut self.endnote_separators];
        let separators = notes.into_iter().flat_map(NoteSeparators::stories_mut);
        let blocks = std::iter::once(&mut self.body)
            .chain(self.parts.values_mut().map(|part| &mut part.blocks))
            .chain(separators)
            .chain(self.glossary.iter_mut().map(|entry| &mut entry.blocks))
            .flatten();
        for block in blocks.map(Arc::make_mut) {
            edit::each_para_mut(block, 0, &mut |p| {
                p.normalize();
                p.reconcile_objects();
            });
        }
    }

    fn story_blocks_mut(&mut self) -> impl Iterator<Item = &mut Blocks> {
        std::iter::once(&mut self.body).chain(self.parts.values_mut().map(|part| &mut part.blocks))
    }

    pub fn paragraph_count(&self) -> usize {
        let mut count = 0usize;
        self.scan_story(StoryRef::Body, false, None, |_, _| {
            count += 1;
            None::<()>
        });
        count
    }

    pub fn add_media(&mut self, bytes: Vec<u8>, extension: &str) -> String {
        let index = &mut self.media_index;
        if index.len != self.media.len() {
            index.rebuild(&self.media);
        }
        let digest = index.digest(&bytes);
        if let Some(keys) = index.by_digest.get(&digest) {
            if let Some(key) = keys.names().find(|key| index.match_key(&self.media, key, &bytes)) {
                return key.to_owned();
            }
            // A stale direct edit can leave old keys in a bucket.
            if keys.names().any(|key| self.media.get(key).is_none_or(|value| index.digest(value) != digest)) {
                index.rebuild(&self.media);
                if let Some(key) = index.by_digest.get(&digest).and_then(|keys| keys.names().find(|key| index.match_key(&self.media, key, &bytes))) {
                    return key.to_owned();
                }
            }
        }

        let mut next = self.media.len().saturating_add(1).max(index.next);
        let key = loop {
            let name = format!("image{next}.{extension}");
            if !self.media.contains_key(&name) {
                break name;
            }
            next = next.saturating_add(1);
        };
        self.media.insert(key.clone(), Arc::new(bytes));
        Arc::make_mut(&mut index.by_digest)
            .entry(digest)
            .and_modify(|entry| entry.others.push(key.clone()))
            .or_insert_with(|| MediaKeys::new(key.clone()));
        index.len = self.media.len();
        index.next = next.saturating_add(1);
        key
    }

    /// Add a derived bitmap suitable for reclamation after its last use. An existing entry of the
    /// same content keeps its ownership, since it may have been read from the original package.
    pub fn add_generated_media(&mut self, bytes: Vec<u8>, ext: &str) -> String {
        let count = self.media.len();
        let key = self.add_media(bytes, ext);
        if self.media.len() != count {
            Arc::make_mut(&mut self.media_index.generated).insert(key.clone(), Arc::downgrade(&self.media[&key]));
        }
        key
    }

    /// Release a locally generated bitmap once the document no longer uses its key. Undo and redo
    /// keep their own document snapshots. Sources from the original package stay intact.
    pub fn discard_unused_generated_media(&mut self, key: &str) {
        let Some(bytes) = self.media.get(key) else { return };
        if !self.media_index.generated.get(key).is_some_and(|data| Weak::ptr_eq(data, &Arc::downgrade(bytes))) || self.references_media(key) {
            return;
        }
        let index_matches = self.media_index.len == self.media.len();
        let Some(bytes) = self.media.remove(key) else { return };
        let index = &mut self.media_index;
        Arc::make_mut(&mut index.generated).remove(key);
        let digest = index.digest(&bytes);
        if index_matches {
            let map = Arc::make_mut(&mut index.by_digest);
            if map.get_mut(&digest).is_some_and(|names| names.remove(key)) {
                map.remove(&digest);
            }
            index.len = self.media.len();
        } else {
            index.rebuild(&self.media);
        }
    }

    fn references_media(&self, key: &str) -> bool {
        if self.settings.page_picture.as_ref().is_some_and(|p| p.image.media == key) {
            return true;
        }
        let glossary = self.glossary.iter().map(|entry| &entry.blocks);
        self.story_blocks().chain(self.note_separator_blocks()).chain(glossary).any(|story| story_uses_media(story, key))
    }

    fn custom_prop_index(&self, name: &str) -> Option<usize> {
        self.custom_props.iter().position(|property| property.name.eq_ignore_ascii_case(name))
    }

    pub fn custom_prop(&self, name: &str) -> Option<&str> {
        self.custom_prop_index(name).map(|index| self.custom_props[index].value.as_str())
    }

    pub fn set_custom_prop(&mut self, name: &str, value: &str) {
        if let Some(index) = self.custom_prop_index(name) {
            let item = &mut self.custom_props[index];
            "lpwstr".clone_into(&mut item.kind);
            value.clone_into(&mut item.value);
            return;
        }
        self.custom_props.push(CustomProp { name: name.into(), value: value.into(), kind: "lpwstr".into(), ..CustomProp::default() });
    }

    pub fn remove_custom_prop(&mut self, name: &str) -> bool {
        let mut removed = false;
        self.custom_props.retain(|property| {
            let keep = !property.name.eq_ignore_ascii_case(name);
            removed |= !keep;
            keep
        });
        removed
    }

    /// Resolve edit-permission markers over all stories. Open ranges extend to
    /// the last caret position of their containing story.
    pub fn perm_ranges(&self) -> Vec<PermRange> {
        self.collect_permissions(str::to_owned)
    }

    pub fn borrowed_perm_ranges(&self) -> Vec<PermissionSpan<&str>> {
        self.collect_permissions(std::convert::identity)
    }

    fn collect_permissions<'doc, Name>(&'doc self, mut project: impl FnMut(&'doc str) -> Name) -> Vec<PermissionSpan<Name>> {
        let mut ranges = Vec::new();
        for story in std::iter::once(StoryRef::Body).chain(self.parts.keys().copied().map(StoryRef::part)) {
            let mut opened: HashMap<u32, Vec<usize>> = HashMap::new();
            self.scan_story(story, false, None, |route, paragraph| {
                for (offset, object) in paragraph.objects_with_offsets() {
                    match object {
                        InlineObject::PermStart { id, group, editor } => {
                            let start = Pos::new(story, Path(route.to_vec()), offset + para::OBJ.len_utf8());
                            opened.entry(*id).or_default().push(ranges.len());
                            ranges.push(PermissionSpan::new(*id, project(group.as_str()), project(editor.as_str()), start.clone(), start));
                        }
                        InlineObject::PermEnd { id } => {
                            if let Some(pending) = opened.get_mut(id)
                                && let Some(index) = pending.pop()
                            {
                                ranges[index].markers.end = Pos::new(story, Path(route.to_vec()), offset);
                                if pending.is_empty() {
                                    opened.remove(id);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                None::<()>
            });
            if !opened.is_empty() {
                let end = self.end_of(story);
                for index in opened.into_values().flatten() {
                    ranges[index].markers.end = end.clone();
                }
            }
        }
        ranges
    }

    pub fn bookmarks(&self) -> Vec<(String, Pos)> {
        let story = StoryRef::Body;
        let mut marks = Vec::new();
        self.scan_story(story, false, None, |route, paragraph| {
            marks.extend(paragraph.objects_with_offsets().filter_map(|(off, object)| match object {
                InlineObject::BookmarkStart { name } => Some((name.clone(), Pos::new(story, Path(route.to_vec()), off))),
                _ => None,
            }));
            None::<()>
        });
        marks
    }
}

#[test]
fn document_font_registrations_are_shared_and_never_saved() {
    let mut doc = Document::new();
    let before = doc.clone();
    let token = Arc::new(());
    let witness = Arc::downgrade(&token);
    doc.retain_embedded_fonts(token);
    assert!(doc.same_content(&before));
    assert_eq!(doc, before);
    assert_eq!(serde_json::to_vec(&doc).unwrap(), serde_json::to_vec(&before).unwrap());
    let undo = doc.clone();
    drop(doc);
    assert!(witness.upgrade().is_some());
    drop(undo);
    assert!(witness.upgrade().is_none());
}

#[cfg(test)]
mod document_navigation_tests {
    use super::*;

    #[test]
    fn nested_cell_edges_follow_visible_document_order() {
        let mut inner = Table::new(1, 1, 144.);
        inner.rows[0].cells[0].blocks =
            vec![para_block(Paragraph::with_text("a", CharProps::default())), para_block(Paragraph::with_text("é", CharProps::default()))];
        let mut outer = Table::new(1, 2, 288.);
        outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(inner))];
        let doc = Document {
            body: vec![Arc::new(Block::Grid(outer)), para_block(Paragraph::with_text("tail", CharProps::default()))],
            ..Document::default()
        };
        let story = StoryRef::Body;
        let table = Path::top(0);
        let deep = Path(vec![0, 0, 0, 0, 0, 0, 1]);
        let first = Path(vec![0, 0, 0, 0, 0, 0, 0]);
        let sibling = Path(vec![0, 0, 1, 0]);
        assert_eq!(doc.last_in_cell(story, &table, 0, 0), Some(Pos::new(story, deep.clone(), 2)));
        assert_eq!(doc.last_in_cell(story, &table, 0, 1), Some(Pos::new(story, sibling.clone(), 0)));
        assert!(doc.last_in_cell(story, &table, 0, 2).is_none());
        assert_eq!(doc.start_of(story).path, first);
        assert_eq!(doc.end_of(story), Pos::body(1, 4));
        assert_eq!(doc.prev_para(story, &sibling), Some(deep.clone()));
        assert_eq!(doc.next_para(story, &deep), Some(sibling));
        assert_eq!(doc.clamp(&Pos::new(story, deep.clone(), 1)), Pos::new(story, deep.clone(), 0));
        assert_eq!(doc.clamp(&Pos::new(story, Path(vec![0, 0, 0, 1, 0, 0, 0]), 9)), Pos::new(story, deep, 2));
    }

    #[test]
    fn replacing_a_media_value_can_release_the_old_buffer() {
        let mut doc = Document::default();
        let key = doc.add_media(vec![17; 4096], "png");
        let observe = Arc::downgrade(&doc.media[&key]);
        doc.media.insert(key, Arc::new(vec![18; 4096]));
        assert!(observe.upgrade().is_none());
    }
}
