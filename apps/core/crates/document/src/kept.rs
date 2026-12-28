//! Store source markup that represents unedited blocks. Readers stage records
//! by paragraph revision, then seal them under transient document fingerprints.
//! The editable state and native document format omit the retained markup.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::Paragraph;

pub const MAX_KEPT_BYTES: usize = 64 * 1024 * 1024;
const MAX_PENDING_GROUPS: usize = 100_000;

#[derive(Clone, Debug, Default)]
pub struct Kept {
    records: Option<Arc<KeptXml>>,
}

type Markup = Arc<str>;
type Wrapper = (Vec<Markup>, u32);

#[derive(Clone, Debug, Default)]
pub struct KeptXml {
    /// Reader and writer format name used to select compatible markup.
    pub format: String,
    pub bytes: usize,

    // Source package definitions and assets.
    pub defs: BTreeMap<String, Markup>,
    pub order: Vec<String>,
    pub files: BTreeMap<String, Arc<Vec<u8>>>,
    pub style_ids: BTreeMap<String, String>,
    pub style_prints: BTreeMap<String, u64>,
    pub section_masters: Vec<Option<String>>,

    // Staging keys refer to the positions and revisions observed by the reader.
    pub pending: HashMap<u64, Markup>,
    pub pending_tables: Vec<(usize, Markup)>,
    pub pending_wraps: HashMap<u64, Wrapper>,
    pub pending_table_wraps: Vec<(usize, Wrapper)>,
    pub pending_indexes: HashMap<u64, (usize, Markup)>,
    pub pending_groups: HashMap<u64, (u32, u32)>,

    // Saved markup and its wrappers, indexed by effective block content.
    pub paras: HashMap<u64, Markup>,
    pub tables: HashMap<u64, Markup>,
    pub wraps: HashMap<u64, Wrapper>,
    /// Match identical paragraph content by revision when a wrapper
    /// belongs to just one occurrence.
    pub twin_wraps: HashMap<(u64, u64), Wrapper>,
    pub table_wraps: HashMap<u64, Wrapper>,
    /// Block count, signature of the corresponding paragraphs, and markup.
    pub indexes: HashMap<u64, (usize, u64, Markup)>,
    pub groups: HashMap<u64, (u32, u32)>,

    // Content referenced by retained markup must also match its source.
    pub pages_fp: Option<u64>,
    pub styles_fp: Option<u64>,
    pub story_fps: HashMap<u32, u64>,
    pub comment_fps: HashMap<u32, u64>,
}

impl PartialEq for Kept {
    fn eq(&self, _: &Self) -> bool {
        // Preserved source records do not count as editable content.
        true
    }
}

impl From<KeptXml> for Kept {
    fn from(records: KeptXml) -> Self {
        Self { records: Some(Arc::new(records)) }
    }
}

impl Kept {
    pub fn new(records: KeptXml) -> Self {
        records.into()
    }

    pub fn get(&self) -> Option<&KeptXml> {
        self.records.as_deref()
    }

    pub fn of(&self, format: &str) -> Option<&KeptXml> {
        let records = self.get()?;
        (records.format == format).then_some(records)
    }

    pub fn get_mut(&mut self) -> Option<&mut KeptXml> {
        let shared = self.records.as_mut()?;
        Some(Arc::make_mut(shared))
    }

    pub(crate) fn refresh_references(&mut self, blocks: &[(Identities, Identities)], stories: &[(u32, u64)]) {
        let Some(records) = self.get() else { return };
        let first = blocks.iter().position(|(old, new)| records.needs_follow(old, new));
        if first.is_none() && !stories.iter().any(|(id, digest)| records.story_fps.get(id) != Some(digest)) {
            return;
        }
        if let Some(records) = self.get_mut() {
            if let Some(first) = first {
                // A move can create the source key for a later move in
                // this batch. Preserve the order starting at the first hit.
                for (old, new) in &blocks[first..] {
                    records.follow(old, new);
                }
            }
            records.story_fps.extend(stories.iter().copied());
        }
    }

    pub fn clear(&mut self) {
        self.records = None;
    }

    pub fn seal(&mut self, paragraphs: &mut dyn Iterator<Item = &Paragraph>) {
        if self.get().is_none_or(|records| records.pending.is_empty()) {
            return;
        }
        let Some(records) = self.get_mut() else { return };
        let mut staged = std::mem::take(&mut records.pending);
        for paragraph in paragraphs {
            if let Some(markup) = staged.remove(&paragraph.rev) {
                records.paras.entry(fingerprint(paragraph)).or_insert(markup);
                if staged.is_empty() {
                    break;
                }
            }
        }
    }
}

fn lookup<K: Eq + std::hash::Hash, T>(map: &HashMap<K, T>, digest: impl FnOnce() -> K) -> Option<&T> {
    if map.is_empty() { None } else { map.get(&digest()) }
}

fn measure_wrapper(wrapper: &(Vec<Arc<str>>, u32)) -> usize {
    wrapper.0.iter().fold(0, |size, entry| size.saturating_add(entry.len()))
}

impl KeptXml {
    pub fn para(&self, item: &Paragraph) -> Option<&Arc<str>> {
        lookup(&self.paras, || fingerprint(item))
    }

    pub fn table(&self, item: &crate::Table) -> Option<&Arc<str>> {
        lookup(&self.tables, || table_fingerprint(item))
    }

    pub fn comments_as_read(&self, doc: &crate::Document, paragraph: &Paragraph, markup: &str) -> bool {
        use crate::para::InlineObject;
        let mut annotations = 0usize;
        for object in &paragraph.objects {
            if let InlineObject::CommentStart { id } = object {
                let (observed, count) = comments_fingerprint(doc, *id);
                if self.comment_fps.get(id) != Some(&observed) {
                    return false;
                }
                annotations = annotations.saturating_add(count);
            }
        }
        let mut source_count = 0usize;
        for (offset, name) in markup.match_indices("<office:annotation") {
            if matches!(markup.as_bytes().get(offset + name.len()), Some(b' ' | b'>')) {
                source_count += 1;
            }
        }
        annotations == source_count
    }

    pub fn stories_as_read(&self, doc: &crate::Document, paragraph: &Paragraph) -> bool {
        use crate::para::InlineObject;
        let same_story = |id| self.story_fps.get(&id).is_some_and(|digest| story_fingerprint(doc, id) == *digest);
        paragraph.objects.iter().all(|object| match object {
            InlineObject::NoteRef { id, .. } => self.pages_as_read(doc) && same_story(*id),
            other => other.text_boxes().into_iter().all(same_story),
        })
    }

    pub fn table_wrap(&self, table: &crate::Table) -> Option<&(Vec<Arc<str>>, u32)> {
        lookup(&self.table_wraps, || table_fingerprint(table))
    }

    pub fn wrap(&self, paragraph: &Paragraph) -> Option<&(Vec<Arc<str>>, u32)> {
        let mut digest = None;
        if let Some(saved) = lookup(&self.wraps, || *digest.get_or_insert_with(|| fingerprint(paragraph))) {
            return Some(saved);
        }
        lookup(&self.twin_wraps, || (*digest.get_or_insert_with(|| fingerprint(paragraph)), paragraph.rev))
    }

    pub fn index(&self, paragraph: &Paragraph) -> Option<&(usize, u64, Arc<str>)> {
        lookup(&self.indexes, || fingerprint(paragraph))
    }

    pub fn group(&self, paragraph: &Paragraph) -> Option<(u32, u32)> {
        lookup(&self.groups, || fingerprint(paragraph)).copied()
    }

    fn reserve(&mut self, size: usize) -> bool {
        let Some(available) = MAX_KEPT_BYTES.checked_sub(self.bytes) else { return false };
        if size > available {
            return false;
        }
        self.bytes += size;
        true
    }

    pub fn keep_pending(&mut self, rev: u64, markup: Arc<str>) {
        if self.reserve(markup.len()) {
            self.pending.insert(rev, markup);
        }
    }

    pub fn keep_pending_index(&mut self, rev: u64, length: usize, markup: Arc<str>) {
        if self.reserve(markup.len()) {
            self.pending_indexes.insert(rev, (length, markup));
        }
    }

    pub fn keep_pending_group(&mut self, rev: u64, group: (u32, u32)) {
        if self.pending_groups.len() >= MAX_PENDING_GROUPS {
            return;
        }
        if let Some(value) = self.pending_groups.get_mut(&rev) {
            *value = group;
        } else if self.pending_groups.try_reserve(1).is_ok() {
            self.pending_groups.insert(rev, group);
        }
    }

    pub fn keep_pending_wrap(&mut self, rev: u64, wrapper: (Vec<Arc<str>>, u32)) {
        if self.reserve(measure_wrapper(&wrapper)) {
            self.pending_wraps.insert(rev, wrapper);
        }
    }

    pub fn keep_pending_table_wrap(&mut self, offset: usize, wrapper: (Vec<Arc<str>>, u32)) {
        if self.reserve(measure_wrapper(&wrapper)) {
            self.pending_table_wraps.push((offset, wrapper));
        }
    }

    pub fn keep_pending_table(&mut self, offset: usize, markup: Arc<str>) {
        if self.reserve(markup.len()) {
            self.pending_tables.push((offset, markup));
        }
    }

    pub fn keep_def(&mut self, key: String, markup: Arc<str>) {
        if !self.defs.contains_key(&key) && self.reserve(markup.len()) {
            self.order.push(key.clone());
            self.defs.insert(key, markup);
        }
    }

    pub fn keep_file(&mut self, path: String, contents: Vec<u8>) {
        if !self.files.contains_key(&path) && self.reserve(contents.len()) {
            self.files.insert(path, Arc::new(contents));
        }
    }

    pub fn pages_as_read(&self, doc: &crate::Document) -> bool {
        same_source(self.pages_fp, doc, pages_fingerprint)
    }

    pub fn styles_as_read(&self, doc: &crate::Document) -> bool {
        same_source(self.styles_fp, doc, styles_fingerprint)
    }
}

fn same_source(saved: Option<u64>, doc: &crate::Document, fingerprint: impl FnOnce(&crate::Document) -> u64) -> bool {
    let Some(saved) = saved else { return false };
    fingerprint(doc) == saved
}

// Fingerprints are only used with the transient retained source. Process
// serialized fields in fixed blocks, independent of the serializer's writes.
struct RecordHash {
    hash: std::collections::hash_map::DefaultHasher,
    block: [u8; 1024],
    used: usize,
}

impl std::io::Write for RecordHash {
    fn write(&mut self, mut bytes: &[u8]) -> std::io::Result<usize> {
        let len = bytes.len();
        while !bytes.is_empty() {
            let take = bytes.len().min(self.block.len() - self.used);
            self.block[self.used..self.used + take].copy_from_slice(&bytes[..take]);
            self.used += take;
            bytes = &bytes[take..];
            if self.used == self.block.len() {
                self.hash.write(&self.block);
                self.used = 0;
            }
        }
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn digest<T: serde::Serialize + ?Sized>(value: &T) -> u64 {
    let mut output = RecordHash { hash: Default::default(), block: [0; 1024], used: 0 };
    if serde_json::to_writer(&mut output, value).is_err() {
        return u64::MAX;
    }
    output.hash.write(&output.block[..output.used]);
    output.hash.finish()
}

pub fn styles_fingerprint(doc: &crate::Document) -> u64 {
    let compute = || digest(&(&doc.styles, &doc.numbering, doc.settings.default_tab));
    in_scope(doc, |scope| *scope.styles.get_or_insert_with(compute)).unwrap_or_else(compute)
}

/// A snapshot used to decide which imported paragraph and table XML can be reused.
pub struct Identities(BlockIdentity);

enum BlockIdentity {
    Paragraph((u64, u64)),
    Table { digest: u64, paragraphs: Vec<(u64, u64)> },
}

impl Identities {
    fn paragraphs(&self) -> &[(u64, u64)] {
        match &self.0 {
            BlockIdentity::Paragraph(key) => std::slice::from_ref(key),
            BlockIdentity::Table { paragraphs, .. } => paragraphs,
        }
    }
}

/// The source and destination keys for transferring retained XML after an edit.
pub type Moved = (Identities, Identities);

/// Collect the block key and the paragraph revision keys used for retained XML.
pub fn identities(block: &crate::Block) -> Identities {
    let identity = match block {
        crate::Block::Text(paragraph) => BlockIdentity::Paragraph((fingerprint(paragraph), paragraph.rev)),
        crate::Block::Grid(table) => {
            let mut paragraphs = Vec::new();
            let mut add = |paragraph: &Paragraph| paragraphs.push((fingerprint(paragraph), paragraph.rev));
            for cell in table.rows.iter().flat_map(|row| &row.cells) {
                each_paragraph(&cell.blocks, 1, &mut add);
            }
            BlockIdentity::Table { digest: table_fingerprint(table), paragraphs }
        }
    };
    Identities(identity)
}

fn migrate_key<K: Eq + Hash + Copy, V>(map: &mut HashMap<K, V>, source: K, target: K) {
    if source != target
        && let Some(value) = map.remove(&source)
    {
        map.entry(target).or_insert(value);
    }
}

impl KeptXml {
    pub(crate) fn has_block_references(&self) -> bool {
        !self.paras.is_empty()
            || !self.wraps.is_empty()
            || !self.groups.is_empty()
            || !self.twin_wraps.is_empty()
            || !self.tables.is_empty()
            || !self.table_wraps.is_empty()
    }

    fn needs_follow(&self, old: &Identities, new: &Identities) -> bool {
        for (&(before, from_rev), &(after, to_rev)) in old.paragraphs().iter().zip(new.paragraphs()) {
            if (before != after && (self.paras.contains_key(&before) || self.wraps.contains_key(&before) || self.groups.contains_key(&before)))
                || ((before, from_rev) != (after, to_rev) && self.twin_wraps.contains_key(&(before, from_rev)))
            {
                return true;
            }
        }
        match (&old.0, &new.0) {
            (BlockIdentity::Table { digest: before, .. }, BlockIdentity::Table { digest: after, .. }) => {
                before != after && (self.tables.contains_key(before) || self.table_wraps.contains_key(before))
            }
            _ => false,
        }
    }

    pub fn follow(&mut self, old: &Identities, new: &Identities) {
        for (&(before, from_rev), &(after, to_rev)) in old.paragraphs().iter().zip(new.paragraphs()) {
            migrate_key(&mut self.paras, before, after);
            migrate_key(&mut self.wraps, before, after);
            migrate_key(&mut self.groups, before, after);
            migrate_key(&mut self.twin_wraps, (before, from_rev), (after, to_rev));
        }
        if let (BlockIdentity::Table { digest: before, .. }, BlockIdentity::Table { digest: after, .. }) = (&old.0, &new.0) {
            migrate_key(&mut self.tables, *before, *after);
            migrate_key(&mut self.table_wraps, *before, *after);
        }
    }
}

// Bound the traversal of nested notes and text frames.
const MAX_STORY_DEPTH: usize = 8;

/// Compute the identity of a story, including reachable nested content.
pub fn story_fingerprint(doc: &crate::Document, id: u32) -> u64 {
    in_scope(doc, |scope| {
        if scope.stories.len() < MAX_STORY_CACHE {
            *scope.stories.entry(id).or_insert_with(|| compute_story(doc, id))
        } else {
            scope.stories.get(&id).copied().unwrap_or_else(|| compute_story(doc, id))
        }
    })
    .unwrap_or_else(|| compute_story(doc, id))
}

const MAX_STORY_CACHE: usize = 8192;

fn compute_story(doc: &crate::Document, id: u32) -> u64 {
    use crate::para::InlineObject;
    use std::collections::{HashSet, VecDeque};
    let mut result = std::collections::hash_map::DefaultHasher::new();
    let mut seen = HashSet::from([id]);
    let mut work = VecDeque::from([(id, 0)]);
    while let Some((part, depth)) = work.pop_front() {
        let blocks = doc.parts.get(&part).map(|story| &story.blocks);
        digest(&(part, blocks)).hash(&mut result);
        if let Some(blocks) = blocks
            && depth < MAX_STORY_DEPTH
        {
            let mut push = |part| {
                if seen.insert(part) {
                    work.push_back((part, depth + 1));
                }
            };
            each_paragraph(blocks, 0, &mut |paragraph| {
                for object in &paragraph.objects {
                    match object {
                        InlineObject::NoteRef { id, .. } => push(*id),
                        other => other.text_boxes().into_iter().for_each(&mut push),
                    }
                }
            });
        }
    }
    result.finish()
}

const REPLY_LIMIT: usize = 10_000;
type Replies = HashMap<u32, ReplyIds>;

enum ReplyIds {
    One(u32),
    Branch(Vec<u32>),
}

impl ReplyIds {
    fn push(&mut self, id: u32) {
        match self {
            Self::One(prior) => *self = Self::Branch(vec![*prior, id]),
            Self::Branch(ids) => ids.push(id),
        }
    }

    fn children(&self) -> &[u32] {
        match self {
            Self::One(id) => std::slice::from_ref(id),
            Self::Branch(ids) => ids.as_slice(),
        }
    }
}

pub fn comments_fingerprint(doc: &crate::Document, root: u32) -> (u64, usize) {
    if let Some(edges) = in_scope(doc, |cache| cache.replies.get_or_insert_with(|| std::rc::Rc::new(replies(doc))).clone()) {
        family_fingerprint(doc, root, &edges)
    } else {
        family_fingerprint(doc, root, &replies(doc))
    }
}

#[derive(Default)]
struct Scope {
    doc: usize,
    replies: Option<std::rc::Rc<Replies>>,
    pages: Option<u64>,
    styles: Option<u64>,
    stories: HashMap<u32, u64>,
}

thread_local! {
    static ACTIVE_WRITER: std::cell::RefCell<Option<Scope>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static REPLY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct WriterGuard(Option<Scope>);

impl Drop for WriterGuard {
    fn drop(&mut self) {
        ACTIVE_WRITER.with(|slot| slot.replace(self.0.take()));
    }
}

pub fn while_writing<R>(doc: &crate::Document, write: impl FnOnce() -> R) -> R {
    let current = Scope { doc: std::ptr::from_ref(doc) as usize, ..Scope::default() };
    let _guard = WriterGuard(ACTIVE_WRITER.with(|slot| slot.replace(Some(current))));
    write()
}

fn in_scope<R>(doc: &crate::Document, action: impl FnOnce(&mut Scope) -> R) -> Option<R> {
    let address = std::ptr::from_ref(doc) as usize;
    ACTIVE_WRITER.with(|slot| match slot.borrow_mut().as_mut() {
        Some(cache) if cache.doc == address => Some(action(cache)),
        _ => None,
    })
}

fn replies(doc: &crate::Document) -> Replies {
    #[cfg(test)]
    REPLY_BUILDS.with(|value| value.set(value.get() + 1));
    let mut indexed = Replies::new();
    // Store a single reply inline. A parent with several replies retains
    // document identifier order, which the fingerprint includes.
    for (id, parent) in doc.comments.iter().filter_map(|(&id, comment)| comment.parent.map(|parent| (id, parent))) {
        match indexed.entry(parent) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(ReplyIds::One(id));
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => slot.get_mut().push(id),
        }
    }
    indexed
}

fn family_fingerprint(doc: &crate::Document, root: u32, graph: &Replies) -> (u64, usize) {
    use std::collections::{HashSet, VecDeque};
    let mut visited = HashSet::from([root]);
    let mut pending = VecDeque::from([root]);
    let mut combined = std::collections::hash_map::DefaultHasher::new();
    while let Some(id) = pending.pop_front() {
        let comment = doc.comments.get(&id);
        let body = comment.and_then(|comment| doc.parts.get(&comment.part)).map(|story| &story.blocks);
        digest(&(comment, body)).hash(&mut combined);
        if visited.len() == REPLY_LIMIT {
            continue;
        }
        for &reply in graph.get(&id).map_or(&[][..], ReplyIds::children) {
            if visited.insert(reply) {
                pending.push_back(reply);
                if visited.len() == REPLY_LIMIT {
                    break;
                }
            }
        }
    }
    (combined.finish(), visited.len())
}

pub fn pages_fingerprint(doc: &crate::Document) -> u64 {
    in_scope(doc, |scope| *scope.pages.get_or_insert_with(|| compute_pages(doc))).unwrap_or_else(|| compute_pages(doc))
}

fn compute_pages(doc: &crate::Document) -> u64 {
    use crate::PartKind;
    let sections = doc.body.iter().filter_map(|block| block.as_para()?.section.as_deref()).chain(std::iter::once(&doc.last_section));
    let mut result = std::collections::hash_map::DefaultHasher::new();
    for section in sections {
        digest(section).hash(&mut result);
    }
    result.write_u8(0);
    for (id, part) in &doc.parts {
        if matches!(part.kind, PartKind::Header | PartKind::Footer) {
            digest(&(id, part)).hash(&mut result);
        }
    }
    let settings = &doc.settings;
    digest(&(
        settings.even_odd_headers,
        settings.page_color,
        &settings.page_picture,
        settings.watermark.as_ref().filter(|value| !value.typography.text.trim().is_empty()),
        (settings.footnote_format, settings.endnote_format, &settings.footnote_pr, &settings.endnote_pr),
        (&doc.footnote_separators, &doc.endnote_separators),
    ))
    .hash(&mut result);
    result.finish()
}

/// Preserve ordering and the existing digest layout without collecting the sequence.
pub fn run_fingerprint<'a>(paras: impl Iterator<Item = &'a Paragraph>) -> u64 {
    let mut sequence = std::collections::hash_map::DefaultHasher::new();
    paras.map(fingerprint).for_each(|id| id.hash(&mut sequence));
    sequence.finish()
}

/// Compute the content key used to check whether saved table XML can be reused.
pub fn table_fingerprint(table: &crate::Table) -> u64 {
    digest(table)
}

pub fn fingerprint(paragraph: &Paragraph) -> u64 {
    digest(paragraph)
}

const MAX_SEAL_DEPTH: usize = 16;

fn each_paragraph<'a>(story: &'a crate::Blocks, depth: usize, visit: &mut impl FnMut(&'a Paragraph)) {
    for block in story {
        match block.as_ref() {
            crate::Block::Text(paragraph) => visit(paragraph),
            crate::Block::Grid(table) if depth < MAX_SEAL_DEPTH => {
                for cell in table.rows.iter().flat_map(|row| &row.cells) {
                    each_paragraph(&cell.blocks, depth + 1, visit);
                }
            }
            crate::Block::Grid(_) => {}
        }
    }
}

fn prepare_body(records: &mut KeptXml, body: &crate::Blocks) {
    let staged_indexes = std::mem::take(&mut records.pending_indexes);
    if !staged_indexes.is_empty() {
        for (pos, paragraph) in body.iter().enumerate().filter_map(|(pos, b)| Some((pos, b.as_para()?))) {
            let Some((count, xml)) = staged_indexes.get(&paragraph.rev) else { continue };
            let Some(last) = pos.checked_add(*count) else { continue };
            let Some(blocks) = body.get(pos..last) else { continue };
            if blocks.iter().all(|block| block.as_para().is_some()) {
                let key = fingerprint(paragraph);
                let contents = run_fingerprint(blocks.iter().filter_map(|block| block.as_para()));
                records.indexes.entry(key).or_insert_with(|| (*count, contents, xml.clone()));
            }
        }
    }

    let staged_tables = std::mem::take(&mut records.pending_tables);
    let staged_wrappers = std::mem::take(&mut records.pending_table_wraps);
    if staged_tables.is_empty() && staged_wrappers.is_empty() {
        return;
    }

    let tables: Vec<_> = body.iter().filter_map(|b| b.as_table()).collect();
    if staged_wrappers.is_empty() {
        for (index, xml) in staged_tables {
            if let Some(table) = tables.get(index) {
                records.tables.entry(table_fingerprint(table)).or_insert(xml);
            }
        }
        return;
    }

    let mut by_digest: HashMap<u64, bool> = HashMap::new();
    let by_index: Vec<_> = tables
        .into_iter()
        .map(|table| {
            let value = table_fingerprint(table);
            by_digest.entry(value).and_modify(|single| *single = false).or_insert(true);
            value
        })
        .collect();
    for (index, xml) in staged_tables {
        if let Some(&value) = by_index.get(index) {
            records.tables.entry(value).or_insert(xml);
        }
    }
    for (index, wrapper) in staged_wrappers {
        if let Some(&value) = by_index.get(index)
            && by_digest.get(&value) == Some(&true)
        {
            records.table_wraps.insert(value, wrapper);
        }
    }
}

fn prepare_paragraphs(records: &mut KeptXml, doc: &crate::Document) {
    use std::collections::HashSet;
    let with_wrappers = !records.pending_wraps.is_empty();
    let with_groups = !records.pending_groups.is_empty();
    if records.pending.is_empty() && !with_wrappers && !with_groups {
        return;
    }
    let check_uniqueness = with_wrappers || with_groups;
    let staged_groups = std::mem::take(&mut records.pending_groups);
    let mut is_single = HashMap::<u64, bool>::new();
    let mut candidates = Vec::new();
    let mut visit = |paragraph: &Paragraph| {
        let rev = paragraph.rev;
        if check_uniqueness {
            let value = fingerprint(paragraph);
            is_single.entry(value).and_modify(|single| *single = false).or_insert(true);
            if records.pending.contains_key(&rev) || records.pending_wraps.contains_key(&rev) || staged_groups.contains_key(&rev) {
                candidates.push((rev, value));
            }
        } else if let Some(markup) = records.pending.remove(&rev) {
            records.paras.entry(fingerprint(paragraph)).or_insert(markup);
        }
    };

    each_paragraph(&doc.body, 0, &mut visit);
    for part in doc.parts.values() {
        each_paragraph(&part.blocks, 0, &mut visit);
    }
    let broken: HashSet<u32> =
        candidates.iter().filter_map(|(rev, fp)| (!is_single[fp]).then(|| staged_groups.get(rev).map(|&(id, _)| id)).flatten()).collect();
    for (revision, value) in candidates {
        let rejected = staged_groups.get(&revision).is_some_and(|group| broken.contains(&group.0));
        if let Some(group) = staged_groups.get(&revision)
            && !rejected
        {
            records.groups.insert(value, *group);
        }
        if let Some(wrapper) = records.pending_wraps.remove(&revision) {
            if is_single[&value] {
                records.wraps.insert(value, wrapper);
            } else {
                records.twin_wraps.insert((value, revision), wrapper);
            }
        }
        if let Some(markup) = records.pending.remove(&revision)
            && !rejected
        {
            records.paras.entry(value).or_insert(markup);
        }
    }
    records.pending_wraps.clear();
    records.pending.clear();
}

impl crate::Document {
    pub fn seal_kept(&mut self) {
        use crate::PartKind;
        let mut kept = std::mem::take(&mut self.kept);
        if let Some(records) = kept.get_mut() {
            prepare_body(records, &self.body);
            if !records.pending.is_empty() {
                records.story_fps = self
                    .parts
                    .iter()
                    .filter(|(_, part)| matches!(part.kind, PartKind::TextBox | PartKind::Footnote | PartKind::Endnote))
                    .map(|(&id, _)| (id, story_fingerprint(self, id)))
                    .collect();
                if !self.comments.is_empty() {
                    let children = replies(self);
                    records.comment_fps = self
                        .comments
                        .iter()
                        .filter(|(_, comment)| comment.parent.is_none())
                        .map(|(&id, _)| (id, family_fingerprint(self, id, &children).0))
                        .collect();
                }
            }
            prepare_paragraphs(records, self);
        }
        self.kept = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Comment, Document, PartKind, StoryRef, para::InlineObject, para_block};

    const ORIGINAL: &str = "<text:p>Saved XML</text:p>";

    fn preserved() -> KeptXml {
        KeptXml { format: "odt".into(), ..KeptXml::default() }
    }

    #[test]
    fn sealing_without_staged_paragraph_markup_does_not_copy_records() {
        let mut kept = Kept::new(preserved());
        let snapshot = kept.clone();
        kept.seal(&mut std::iter::empty());
        assert!(Arc::ptr_eq(kept.records.as_ref().unwrap(), snapshot.records.as_ref().unwrap()));
    }

    #[test]
    fn sealing_stops_after_matching_the_last_pending_record() {
        let paragraph = crate::tests::paragraph("saved");
        let mut records = preserved();
        records.keep_pending(paragraph.rev, ORIGINAL.into());
        let mut kept = Kept::new(records);
        let mut input = std::iter::once(&paragraph).chain(std::iter::from_fn(|| panic!("sealing scanned beyond the final candidate")));
        kept.seal(&mut input);
        assert!(kept.get().unwrap().pending.is_empty());
        assert_eq!(kept.get().unwrap().para(&paragraph).map(Arc::as_ref), Some(ORIGINAL));
    }

    #[test]
    fn sealing_processes_staged_groups_on_their_own() {
        let mut doc = Document::from_text("heading\nbody");
        let rev = doc.body[0].as_para().unwrap().rev;
        let mut records = preserved();
        records.keep_pending_group(rev, (3, 1));
        records.keep_pending_group(rev, (4, 2));
        doc.kept = Kept::new(records);
        doc.seal_kept();
        let records = doc.kept.get().unwrap();
        assert!(records.pending_groups.is_empty());
        assert_eq!(records.group(doc.body[0].as_para().unwrap()), Some((4, 2)));
        assert_eq!(records.group(doc.body[1].as_para().unwrap()), None);
    }

    #[test]
    fn sealing_uses_the_import_revision_and_later_reuse_uses_contents() {
        let mut from_file = Paragraph::with_text("hello", Default::default());
        let mut kept = Kept::new(preserved());
        let mut changed = Kept::new(preserved());
        for stage in [&mut kept, &mut changed] {
            stage.get_mut().unwrap().keep_pending(from_file.rev, ORIGINAL.into());
        }
        kept.seal(&mut std::iter::once(&from_file));
        from_file.touch();
        changed.seal(&mut std::iter::once(&from_file));
        assert!(changed.get().unwrap().paras.is_empty());
        assert!(kept.of("docx").is_none());
        let records = kept.of("odt").unwrap();
        assert!(records.pending.is_empty());
        assert_eq!(records.para(&from_file).map(Arc::as_ref), Some(ORIGINAL));
        from_file.text.push('!');
        assert!(records.para(&from_file).is_none());
    }

    #[test]
    fn markup_budget_and_index_offsets_are_bounded() {
        let mut records = preserved();
        let bytes: Arc<str> = "X".repeat(MAX_KEPT_BYTES / 2 + 1).into();
        records.keep_pending(1, bytes.clone());
        records.keep_pending(2, bytes);
        assert_eq!(records.pending.len(), 1);
        assert!(!records.pending.contains_key(&2));
        let mut doc = Document::from_text("first\nnext");
        let tail = doc.body.last().unwrap().as_para().unwrap();
        records.keep_pending_index(tail.rev, usize::MAX, "<bad-index/>".into());
        records.keep_pending(tail.rev, ORIGINAL.into());
        doc.kept = Kept::new(records);
        doc.seal_kept();
        let after = doc.kept.get().unwrap();
        assert!(after.indexes.is_empty());
        assert_eq!(after.para(doc.body.last().unwrap().as_para().unwrap()).map(Arc::as_ref), Some(ORIGINAL));
    }

    #[test]
    fn refreshing_a_field_moves_its_group_and_its_story_signature() {
        let mut doc = Document::from_text("body");
        let mut box_content = Paragraph::with_text("caption", Default::default());
        let pending =
            || InlineObject::Field { instr: "PAGE".to_owned(), result: String::new(), locked: false, dirty: false, code: false, form: String::new() };
        box_content.push_object(pending(), &Default::default());
        let part = doc.add_part(PartKind::TextBox, vec![para_block(box_content)]);
        doc.para_mut(StoryRef::Body, &crate::Path::top(0)).unwrap().push_object(pending(), &Default::default());
        let old = fingerprint(doc.body[0].as_para().unwrap());
        let mut kept = preserved();
        kept.paras.insert(old, ORIGINAL.into());
        kept.groups.insert(old, (1, 1));
        kept.story_fps.insert(part, story_fingerprint(&doc, part));
        doc.kept = Kept::new(kept);
        let stale = |object: &InlineObject| matches!(object, InlineObject::Field { result, .. } if result.is_empty());
        let mut refresh = |object: &mut InlineObject| {
            if let InlineObject::Field { result, .. } = object {
                "1".clone_into(result);
            }
        };
        doc.fill_objects(&stale, &mut refresh);
        let paragraph = doc.body[0].as_para().unwrap();
        assert_ne!(fingerprint(paragraph), old);
        let state = doc.kept.get().unwrap();
        assert_eq!(state.para(paragraph).map(Arc::as_ref), Some(ORIGINAL));
        assert_eq!(state.group(paragraph), Some((1, 1)));
        assert_eq!(state.story_fps.get(&part), Some(&story_fingerprint(&doc, part)));
    }

    #[test]
    fn refreshing_untracked_fields_reuses_preserved_markup_across_snapshots() {
        let mut doc = Document::from_text("with markup\nwith field");
        let mut records = preserved();
        let first = doc.body[0].as_para().unwrap();
        records.paras.insert(fingerprint(first), ORIGINAL.into());
        doc.kept = Kept::new(records);
        doc.insert_object(
            &crate::Pos::body(1, 0),
            InlineObject::Field { instr: "PAGE".into(), result: String::new(), locked: false, dirty: false, code: false, form: String::new() },
            &Default::default(),
        )
        .unwrap();
        let snapshot = doc.clone();

        doc.fill_objects(&|object| matches!(object, InlineObject::Field { .. }), &mut |object| {
            if let InlineObject::Field { result, .. } = object {
                result.push('1');
            }
        });

        assert!(std::ptr::eq(doc.kept.get().unwrap(), snapshot.kept.get().unwrap()));
        assert!(!std::ptr::eq(doc.body[1].as_ref(), snapshot.body[1].as_ref()));
        assert_eq!(doc.kept.get().unwrap().para(doc.body[0].as_para().unwrap()).map(Arc::as_ref), Some(ORIGINAL));
    }

    #[test]
    fn export_indexes_replies_once_and_releases_the_index_on_return() {
        let mut doc = Document::from_text(&(0..50).map(|n| n.to_string()).collect::<Vec<_>>().join("\n"));
        let mut records = preserved();
        for comment in 0..50 {
            let content = para_block(Paragraph::with_text("editor note", Default::default()));
            let part = doc.add_part(PartKind::Comment, vec![content]);
            doc.comments.insert(comment, Comment { part, ..Comment::default() });
            let para = doc.para_mut(StoryRef::Body, &crate::Path::top(comment as usize)).unwrap();
            para.push_object(InlineObject::CommentStart { id: comment }, &Default::default());
        }
        for id in 0..50 {
            records.comment_fps.insert(id, comments_fingerprint(&doc, id).0);
        }
        let before = REPLY_BUILDS.with(std::cell::Cell::get);
        let source = "<text:p><office:annotation>note</office:annotation></text:p>";
        while_writing(&doc, || {
            for block in &doc.body {
                assert!(records.comments_as_read(&doc, block.as_para().unwrap(), source));
            }
        });
        assert_eq!(REPLY_BUILDS.with(std::cell::Cell::get), before + 1);
        assert!(records.comments_as_read(&doc, doc.body[0].as_para().unwrap(), source));
        assert_eq!(REPLY_BUILDS.with(std::cell::Cell::get), before + 2);
    }
}
