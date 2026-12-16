//! Match page-local content to structure claims and produce a page at a time.
use craft_pdf::cos::content::Pieces;
use std::collections::HashMap;
use std::collections::HashSet;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::alt::{DecodedStream, Read, decode_page_streams, tree_root, write_streams};
use crate::untagged_wraps::{Planner, Wraps};

/// Structure-tree nodes read before giving up.
const MAX_NODES: usize = 1_000_000;

/// The reason a page without tags is skipped, so a caller can tell it from a damaged page.
pub const NO_TAGS: &str = "the page has no tags";

/// Why nothing was marked.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum UntaggedError {
    #[error("the document has no tags")]
    Untagged,
    #[error("page {0} is out of range")]
    PageOutOfRange(usize),
    #[error("the structure tree is too large to read")]
    TooLarge,
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
}

/// A page whose untagged content became artifacts.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkedPage {
    /// 0-based.
    pub page: usize,
    /// `/Artifact` sequences added.
    pub sequences: usize,
    /// Content items they hold.
    pub items: usize,
}

/// A page left as it is, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct SkippedPage {
    /// 0-based.
    pub page: usize,
    pub reason: String,
}

/// What marking untagged content as artifacts did, or would do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UntaggedArtifacts {
    pub marked: Vec<MarkedPage>,
    pub sequences: usize,
    pub items: usize,
    pub skipped: Vec<SkippedPage>,
    /// What was left untouched on the pages that were read, and what the change means.
    pub notes: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Claims(HashMap<Option<ObjRef>, HashSet<i64>>);

impl Claims {
    pub(crate) fn claims(&self, page: ObjRef, mcid: i64) -> bool {
        [Some(page), None].iter().any(|k| self.0.get(k).is_some_and(|ids| ids.contains(&mcid)))
    }
    fn scan(doc: &Document, root: &Dict) -> Result<Self, UntaggedError> {
        let mut claims = Self::default();
        let Some(k) = root.get(b"K") else { return Ok(claims) };
        let mut work = vec![(k.clone(), None)];
        let mut seen = HashSet::new();
        let mut remaining = MAX_NODES;
        while let Some((obj, inherited)) = work.pop() {
            remaining = remaining.checked_sub(1).ok_or(UntaggedError::TooLarge)?;
            let (page, id) = match obj {
                Object::Array(kids) => {
                    if kids.len() > remaining.saturating_sub(work.len()) {
                        return Err(UntaggedError::TooLarge);
                    }
                    work.extend(kids.into_iter().map(|v| (v, inherited)));
                    continue;
                }
                Object::Ref(r) => {
                    if seen.insert(r) {
                        work.push(((*doc.get(r)).clone(), inherited));
                    }
                    continue;
                }
                Object::Int(n) => (inherited, n),
                Object::Dict(mut d) => {
                    let pg = d.reference(b"Pg").or(inherited);
                    if d.name(b"Type") != Some(b"MCR") {
                        if d.contains(b"S")
                            && let Some(child) = d.remove(b"K")
                        {
                            work.push((child, pg));
                        }
                        continue;
                    }
                    if d.contains(b"Stm") {
                        continue;
                    }
                    let Some(n) = d.get(b"MCID").and_then(|v| doc.resolve(v).as_int()) else { continue };
                    (pg, n)
                }
                _ => continue,
            };
            claims.0.entry(page).or_default().insert(id);
        }
        Ok(claims)
    }
}
const DAMAGED: &str = "a content stream is missing, damaged or can't be read";

struct Patch {
    streams: Vec<DecodedStream>,
    data: Pieces,
    changes: Wraps,
}
fn inspect(doc: &Document, page: &baya_pdf_model::Page, claims: &Claims) -> Result<Option<Patch>, String> {
    let d = &page.dict;
    if !claims.0.contains_key(&Some(page.obj)) && d.get(b"StructParents").and_then(|v| doc.resolve(v).as_int()).is_none() {
        return Err(NO_TAGS.into());
    }
    if let Some(v) = d.get(b"Contents") {
        match doc.resolve(v).as_ref() {
            Object::Null => return Ok(None),
            Object::Stream(_) | Object::Array(_) => (),
            _ => return Err(DAMAGED.into()),
        }
    } else {
        return Ok(None);
    }
    let streams = decode_page_streams(doc, d).ok_or("the page has more content than can be edited")?;
    if streams.is_empty() {
        return Ok(None);
    }
    let mut blocks = Vec::with_capacity(streams.len());
    for (_, state) in &streams {
        let Some((_, bytes, Read::Whole)) = state else { return Err(DAMAGED.into()) };
        blocks.push(bytes.as_slice());
    }
    let data = Pieces::join(&blocks);
    let scan = data.parse();
    if (scan.skipped, scan.ambiguous_images) != (0, 0) {
        return Err("its content has bytes or inline images that can't be read reliably".into());
    }
    let changes = Planner::new(doc, page.obj, d, claims).plan(&data, &scan.ops)?;
    Ok(Some(Patch { streams, data, changes }))
}

struct Selection {
    all: Vec<baya_pdf_model::Page>,
    todo: std::vec::IntoIter<usize>,
    claims: Claims,
    report: UntaggedArtifacts,
    mixed: HashSet<ObjRef>,
    unread: HashSet<ObjRef>,
    totals: [usize; 3],
}
impl Selection {
    fn new(doc: &Document, pages: &[usize]) -> Result<Self, UntaggedError> {
        let tree = tree_root(doc).ok_or(UntaggedError::Untagged)?;
        let all = baya_pdf_model::pages(doc);
        let mut seen = vec![false; all.len()];
        let mut todo = Vec::with_capacity(all.len().min(pages.len()));
        if pages.is_empty() {
            todo.extend(0..all.len());
        }
        for &i in pages {
            let flag = seen.get_mut(i).ok_or(UntaggedError::PageOutOfRange(i))?;
            if !std::mem::replace(flag, true) {
                todo.push(i);
            }
        }
        Ok(Self {
            todo: todo.into_iter(),
            all,
            claims: Claims::scan(doc, &tree)?,
            report: Default::default(),
            mixed: HashSet::new(),
            unread: HashSet::new(),
            totals: [0; 3],
        })
    }
    fn next(&mut self, doc: &Document) -> Option<(ObjRef, Patch)> {
        for page in self.todo.by_ref() {
            let p = &self.all[page];
            let patch = match inspect(doc, p, &self.claims) {
                Err(reason) => {
                    self.report.skipped.push(SkippedPage { page, reason });
                    continue;
                }
                Ok(None) => continue,
                Ok(Some(patch)) => patch,
            };
            let w = &patch.changes;
            self.mixed.extend(&w.mixed_forms);
            self.unread.extend(&w.unread_forms);
            for (sum, n) in self.totals.iter_mut().zip([w.orphans, w.split_items, w.split_paths]) {
                *sum = sum.saturating_add(n);
            }
            if w.sequences > 0 {
                let (items, sequences) = (w.items, w.sequences);
                self.report.items = self.report.items.saturating_add(items);
                self.report.sequences = self.report.sequences.saturating_add(sequences);
                self.report.marked.push(MarkedPage { page, items, sequences });
                return Some((p.obj, patch));
            }
        }
        None
    }
    fn finish(self) -> UntaggedArtifacts {
        let mut out = self.report;
        let [orphans, split, paths] = self.totals;
        let counts = [out.items, orphans, self.mixed.len(), self.unread.len(), split, paths];
        for (key, n) in counts.into_iter().enumerate().filter(|(_, n)| *n != 0) {
            out.notes.push(match key{
0=>format!("Treated {n} untagged content item(s) as decorative and marked them as artifacts; assistive technology will skip them. Tag any that carry meaning."),
1=>format!("Left {n} marked-content sequence(s) whose MCID the structure tree doesn't claim; tag them or mark them as artifacts."),
2=>format!("Left {n} form(s) that hold content marked with an MCID beside unmarked content; their unmarked content is still untagged."),
3=>format!("Left {n} form(s) that could not be read in full."),
4=>format!("Left {n} untagged item(s) whose operator is split across two content streams."),
5=>format!("Left {n} path(s) built in one content stream and ended in the next; marking them would split the path."),
            _=>continue,
            });
        }
        out
    }
}
pub fn plan_untagged_artifacts(doc: &Document, pages: &[usize]) -> Result<UntaggedArtifacts, UntaggedError> {
    let mut selection = Selection::new(doc, pages)?;
    while selection.next(doc).is_some() {}
    Ok(selection.finish())
}
pub fn mark_untagged_artifacts(doc: &mut Document, pages: &[usize]) -> Result<UntaggedArtifacts, UntaggedError> {
    let mut selection = Selection::new(doc, pages)?;
    while let Some((page, patch)) = selection.next(doc) {
        let bytes = patch.data.splice(patch.changes.edits);
        write_streams(doc, page, patch.streams, bytes)?;
    }
    Ok(selection.finish())
}
