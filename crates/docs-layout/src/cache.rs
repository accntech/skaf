//! Per-document layout state. Keys own small values and share label text.
//! Allocation identities are weak, so closing a document releases its contents.
use super::{Document, Hash, Hasher, HideDeleted, LayoutOptions, Page, ParaLayout, ViewMode, ctx::Outlines, fields, math, placed::Placed, styleref};
use skaf_docs_model::{Block, InlineObject, Paragraph, SectionProps, StoryRef, numbering::Numbering, styles::StyleSheet};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    hash::DefaultHasher,
    sync::{Arc, Weak},
};

pub(crate) const MAX_TOTAL_PASSES: usize = 3;
pub(crate) const MAX_PAGE_REF_PASSES: usize = 3;

#[derive(Hash, Debug, Clone, Eq, PartialEq)]
pub(crate) struct Key {
    pub rev: u64,
    pub width: u32,
    // The live map and the pass's set of visited keys carry the same label.
    pub label: Option<Arc<str>>,
    pub page: Option<fields::PageState>,
    pub sref: u64,
    pub notes: u64,
    pub eq: u32,
    pub table: u64,
    pub fitted: u64,
    pub excl: u64,
    pub grid: (u32, u32, u32, bool),
    pub read_spacing: Option<u32>,
    pub space_before: u32,
    pub joined: Option<std::num::NonZeroU64>,
    pub typing: Option<(usize, usize)>,
    pub fit: bool,
    pub section_end: bool,
    pub hide_deleted: HideDeleted,
}

#[derive(Default)]
pub struct LayoutCache {
    pub hits: u64,
    pub misses: u64,
    pub(crate) env: u64,
    schema: Option<Schema>,
    pub(crate) styleref: Option<(Vec<Weak<Block>>, u64, Arc<styleref::StyleIndex>)>,
    pub(crate) outlines: Outlines,
    pub(crate) used: HashSet<Key>,
    pub(crate) measures: HashMap<Key, (f32, f32)>,
    pub(crate) paras: HashMap<Key, Arc<ParaLayout>>,
}

impl LayoutCache {
    pub fn new() -> Self {
        Default::default()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn len(&self) -> usize {
        self.paras.len()
    }

    /// Keep lifetime counters but return all backing storage.
    pub fn clear(&mut self) {
        let (hits, misses, env) = (self.hits, self.misses, self.env);
        *self = Self { hits, misses, env, ..Self::new() };
    }

    pub(crate) fn style_index(&mut self, doc: &Document) -> Arc<styleref::StyleIndex> {
        let body = &doc.body;
        if let Some((saved, scope, index)) = self.styleref.as_ref() {
            let same = *scope == self.env && saved.len() == body.len() && saved.iter().map(Weak::as_ptr).eq(body.iter().map(Arc::as_ptr));
            if same {
                return index.clone();
            }
        }
        // Release the stale index before constructing a second one. Reuse the
        // array of weak references for an edit within the same large document.
        let mut ids = self.styleref.take().map(|(v, _, _)| v).unwrap_or_default();
        ids.clear();
        if ids.capacity() > body.len().max(256).saturating_mul(4) {
            ids = Vec::new();
        }
        ids.extend(body.iter().map(Arc::downgrade));
        let result = Arc::new(styleref::StyleIndex::build(doc));
        self.styleref = Some((ids, self.env, result.clone()));
        result
    }

    fn schema_hash(&mut self, doc: &Document) -> u64 {
        if let Some(schema) = &self.schema
            && schema.matches(doc)
        {
            return schema.digest;
        }
        let mut sink = Digest::default();
        // Stream the two large structures directly. No intermediate JSON buffer.
        let result = serde_json::to_writer(&mut sink, &(&doc.styles, &doc.numbering));
        let picture_assets = picture_bullet_media(doc)
            .map(|bytes| {
                bytes.map(|bytes| {
                    Arc::as_ptr(bytes).hash(&mut sink.0);
                    Arc::downgrade(bytes)
                })
            })
            .collect();
        let digest = sink.0.finish();
        self.schema =
            result.ok().map(|()| Schema { rules: Arc::downgrade(&doc.styles), lists: Arc::downgrade(&doc.numbering), picture_assets, digest });
        digest
    }
}

fn picture_bullet_media(doc: &Document) -> impl Iterator<Item = Option<&Arc<Vec<u8>>>> {
    doc.numbering.bullets.values().map(|bullet| bullet.media.as_ref().and_then(|name| doc.media.get(name)))
}

struct Schema {
    picture_assets: Vec<Option<Weak<Vec<u8>>>>,
    rules: Weak<StyleSheet>,
    lists: Weak<Numbering>,
    digest: u64,
}
impl Schema {
    fn matches(&self, doc: &Document) -> bool {
        // A matching live Arc and a retained Weak cannot refer to different allocations.
        self.rules.as_ptr() == Arc::as_ptr(&doc.styles)
            && self.lists.as_ptr() == Arc::as_ptr(&doc.numbering)
            && self
                .picture_assets
                .iter()
                .map(|asset| asset.as_ref().map(Weak::as_ptr))
                .eq(picture_bullet_media(doc).map(|asset| asset.map(Arc::as_ptr)))
    }
}

#[derive(Default)]
struct Digest(DefaultHasher);
impl std::io::Write for Digest {
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.write(bytes);
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.write_all(bytes).map(|()| bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl fmt::Write for Digest {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}
/// Feed computed formatting directly to the hasher, including large contours.
pub(crate) fn format_hash(value: &(impl fmt::Debug + ?Sized)) -> u64 {
    use std::fmt::Write;
    let mut sink = Digest::default();
    let _ = write!(&mut sink, "{value:?}");
    sink.0.finish()
}

pub(crate) fn hash_of(value: &impl Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
}

pub(crate) fn env_hash(doc: &Document, cache: &mut LayoutCache, opts: &LayoutOptions) -> u64 {
    let s = &doc.settings;
    let metrics =
        (cache.schema_hash(doc), s.default_tab.to_bits(), &s.footnote_format, s.effective_compat_mode(), s.odf.as_ref().map(|o| o.tabs_from_indent));
    let typography = (
        skaf_docs_fonts::FontDb::global_generation(),
        &s.major_font,
        &s.minor_font,
        &s.theme_ea_script,
        doc.passthrough.get(skaf_docs_model::interop::THEME_FONTS),
    );
    let language = (
        s.auto_hyphenation,
        s.hyphenation_zone.to_bits(),
        s.consecutive_hyphen_limit,
        s.hyphenate_caps,
        opts.proofing,
        &opts.proof,
        skaf_docs_proof::dictionary_generation(),
    );
    let outline = (opts.view == ViewMode::Outline).then(|| opts.outline.as_ref().is_some_and(crate::outline::OutlineView::plain));
    let visibility = (outline, opts.show_hidden, opts.hide_marked, opts.hide_deleted, opts.deletions_in_balloons, opts.numeral);
    let references = (&opts.filename, &opts.filepath, opts.output_page_refs, &opts.bookmark_error, opts.field_codes);
    hash_of(&(metrics, typography, language, visibility, references))
}

#[derive(Default)]
pub(super) struct Dependencies {
    pub pagination: bool,
    pub totals: bool,
    pub styleref: bool,
    pub notes: bool,
    pub equations: u32,
}

impl Dependencies {
    /// Collect dependencies in one pass even when the paragraph has many inline objects.
    pub fn of(para: &Paragraph) -> Self {
        let mut result = Self::default();
        for item in &para.objects {
            match item {
                InlineObject::Equation { math, display, .. } => {
                    result.equations = result.equations.saturating_add(math::auto_numbers(math, *display))
                }
                InlineObject::NoteRef { .. } => result.notes = true,
                InlineObject::Field { instr, .. } => {
                    let code = fields::keyword(instr);
                    result.styleref |= code.eq_ignore_ascii_case("STYLEREF");
                    if !result.totals {
                        result.totals = ["SECTIONPAGES", "NUMPAGES"].iter().any(|field| code.eq_ignore_ascii_case(field));
                        result.pagination |= result.totals || ["PAGE", "PAGEREF", "SECTION"].iter().any(|field| code.eq_ignore_ascii_case(field));
                    }
                }
                _ => {}
            }
        }
        result
    }
}
#[derive(PartialEq, Clone, Debug)]
pub(crate) struct Totals {
    pub(crate) pages: u32,
    sections: Box<[u32]>,
}

fn body_block(item: &Placed) -> Option<usize> {
    let path = match item {
        Placed::Cell { story: StoryRef::Body, table, .. } => table,
        Placed::Graphic { story: StoryRef::Body, path, .. }
        | Placed::Object { story: StoryRef::Body, path, .. }
        | Placed::Image { story: StoryRef::Body, path, .. }
        | Placed::Lines { story: StoryRef::Body, path, .. } => path,
        _ => return None,
    };
    path.0.first().map(|n| *n as usize)
}

impl Totals {
    pub(crate) fn first_guess(count: usize) -> Self {
        let sections = match count {
            0 => Box::<[u32]>::default(),
            1 => Box::new([1]),
            n => vec![1; n].into(),
        };
        Self { pages: 1, sections }
    }
    pub(crate) fn section(&self, index: usize) -> u32 {
        match self.sections.get(index) {
            Some(&pages) => pages,
            None => 1,
        }
    }

    pub(crate) fn of(pages: &[Page], bounds: &[(usize, &SectionProps)]) -> Self {
        let total = u32::try_from(pages.len()).unwrap_or(u32::MAX).max(1);
        if bounds.len() == 1 && pages.iter().all(|p| p.section == 0) {
            return Self { pages: total, sections: Box::new([total]) };
        }
        // Continuous sections may share a sheet. Count each section once on
        // that sheet including the owner when it has no body runs.
        let mut seen = vec![usize::MAX; bounds.len()];
        let mut counts = vec![0u32; bounds.len()];
        for (number, page) in pages.iter().enumerate() {
            let mut touch = |id: usize| {
                if let Some(slot) = seen.get_mut(id)
                    && *slot != number
                {
                    counts[id] = counts[id].saturating_add(1);
                    *slot = number;
                }
            };
            touch(page.section);
            let mut interval = 0..0;
            for block in page.items.iter().filter_map(body_block) {
                if interval.contains(&block) {
                    continue;
                }
                let index = bounds.partition_point(|b| b.0 < block);
                if let Some((end, _)) = bounds.get(index) {
                    let start = index.checked_sub(1).map_or(0, |n| bounds[n].0.saturating_add(1));
                    interval = start..end.saturating_add(1);
                    touch(index);
                }
            }
        }
        counts.iter_mut().for_each(|n| *n = (*n).max(1));
        Self { pages: total, sections: counts.into_boxed_slice() }
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    #[test]
    fn style_index_reuses_live_blocks_without_owning_the_document() {
        let mut cache = LayoutCache::default();
        let first = Document::from_text("A\nB");
        let monitor = Arc::downgrade(&first.body[1]);
        let original = cache.style_index(&first);
        let hit = cache.style_index(&first);
        assert!(Arc::ptr_eq(&original, &hit));
        drop(first);
        assert_eq!(monitor.strong_count(), 0);
        let new = cache.style_index(&Document::from_text("C\nD"));
        assert!(!Arc::ptr_eq(&original, &new));
        cache.hits = 10;
        cache.clear();
        assert_eq!(cache.hits, 10);
        assert!(cache.styleref.is_none() && cache.schema.is_none());
    }

    #[test]
    fn changed_tabs_reuse_schema_but_invalidate_layout() {
        let mut doc = Document::from_text("one\ttwo");
        let mut cache = LayoutCache::new();
        let opts = LayoutOptions::default();
        let before = env_hash(&doc, &mut cache, &opts);
        doc.settings.default_tab += 5.;
        assert_ne!(before, env_hash(&doc, &mut cache, &opts));
        assert!(cache.schema.as_ref().unwrap().matches(&doc));
        let guard = Arc::downgrade(&doc.styles);
        drop(doc);
        assert_eq!(guard.strong_count(), 0);
    }
}
