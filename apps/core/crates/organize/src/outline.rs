//! Editing bookmarks (the document outline, ISO 32000-2 §12.3.3), execution plan M4.6.
//!
//! Bookmarks are addressed by their **path**: child indices from the top level, so `[0, 2]` is
//! the third child of the first top-level bookmark. Paths follow `/First`–`/Next` order, which
//! is also the order viewers (and our inspector) list them in.
//!
//! Edits are surgical: they relink only the affected siblings (`/Parent`, `/Prev`, `/Next`,
//! `/First`, `/Last`) and recompute `/Count` values, and an object is rewritten only when one of
//! its values changes. Everything else on an item (colour, style, actions, unknown keys) is kept.
//! Walks are cycle-safe and iterative, so a broken or deep outline is never followed forever and
//! never overflows the stack. Listing is lazy: [`bookmark_page`] visits only the bookmarks up to
//! the end of the page it returns.

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::OrganizeError;

/// Deepest level a listing enters (the top level is 0). Bookmarks deeper than this are not
/// listed; edits still reach them by path.
pub(crate) const LIST_DEPTH: usize = 32;

/// Deepest chain of indirect or named destinations followed for one bookmark.
const DEST_DEPTH: u8 = 8;

/// A bookmark in listing order, with where it sits and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub obj: ObjRef,
    /// Child indices from the top level (the paths the edit functions take).
    pub path: Vec<usize>,
    pub title: String,
    /// Shown expanded (a positive `/Count`) when it has children.
    pub open: bool,
    /// The 0-based page it goes to, when that page is in this document.
    pub page: Option<usize>,
    /// Where on that page it goes: the destination's type (`XYZ`, `Fit`, `FitH`…) and the numbers
    /// after it, in PDF user space (`None` for `null` or anything that isn't a number).
    pub view: Option<(Vec<u8>, Vec<Option<f64>>)>,
    /// The title's colour (`/C`, DeviceRGB, ISO 32000-2 §12.3.3 Table 151), each component kept
    /// within 0–1; `None` for the default black or a value that isn't three numbers. The
    /// inspector's `OutlineItem::color` reads it the same way.
    pub color: Option<[f32; 3]>,
    /// The title's style (`/F`, Table 152): bit 1 italic, bit 2 bold.
    pub italic: bool,
    pub bold: bool,
}

/// One page of the outline listing (see [`bookmark_page`]).
#[derive(Clone, Debug, PartialEq)]
pub struct BookmarkPage {
    pub bookmarks: Vec<Bookmark>,
    /// The offset where the next page starts, or `None` when this page is the last.
    pub next: Option<usize>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum OutlineError {
    #[error("there is no bookmark at {0:?}")]
    NoSuchBookmark(Vec<usize>),
    #[error("a bookmark cannot be moved inside itself")]
    IntoItself,
    #[error("the title must not be empty")]
    EmptyTitle,
    #[error("a bookmark's position must be a finite number")]
    BadPosition,
    #[error("a bookmark's colour must be three numbers from 0 to 1")]
    BadColor,
    #[error("this document has no tagged headings to make bookmarks from")]
    NoEntries,
    #[error("there are no bookmarks to add")]
    NothingToImport,
    #[error("the bookmark at {0:?} has a view that is not a known destination type with its values")]
    BadView(Vec<usize>),
    #[error("bookmarks may nest at most {0} levels deep")]
    TooDeep(usize),
    #[error("at most {0} bookmarks can be added at once")]
    TooManyBookmarks(usize),
    #[error("{0}")]
    Organize(#[from] OrganizeError),
    #[error("{0}")]
    Cos(#[from] craft_pdf::cos::CosError),
}

type Result<T> = std::result::Result<T, OutlineError>;

fn outline_root(doc: &Document) -> Option<ObjRef> {
    let root = doc.root()?;
    doc.get(root).as_dict()?.reference(b"Outlines")
}

/// Follow sibling links until the end or a link that was already seen.
fn sibling_refs<'a>(doc: &'a Document, parent: ObjRef, seen: &'a mut HashSet<ObjRef>) -> impl Iterator<Item = ObjRef> + 'a {
    let mut candidate = doc.get(parent).as_dict().and_then(|dict| dict.reference(b"First"));
    std::iter::from_fn(move || {
        let reference = candidate.take().filter(|reference| seen.insert(*reference))?;
        candidate = doc.get(reference).as_dict()?.reference(b"Next");
        Some(reference)
    })
}

fn children_of(doc: &Document, parent: ObjRef, seen: &mut HashSet<ObjRef>) -> Vec<ObjRef> {
    sibling_refs(doc, parent, seen).collect()
}

/// Iterates each parent with its owned siblings. When malformed links share
/// siblings, claim them only once and preserve the calling operation's traversal order.
struct Edges<'a> {
    doc: &'a Document,
    next: Vec<ObjRef>,
    seen: HashSet<ObjRef>,
    reverse_children: bool,
}

impl Edges<'_> {
    fn new(doc: &Document, reverse_children: bool) -> Edges<'_> {
        let root = outline_root(doc);
        let seen = if reverse_children { HashSet::new() } else { root.into_iter().collect() };
        Edges { doc, next: root.into_iter().collect(), seen, reverse_children }
    }
}

impl Iterator for Edges<'_> {
    type Item = (ObjRef, Vec<ObjRef>);

    fn next(&mut self) -> Option<Self::Item> {
        let parent = self.next.pop()?;
        let children = children_of(self.doc, parent, &mut self.seen);
        if self.reverse_children {
            self.next.extend(children.iter().copied());
        } else {
            self.next.extend(children.iter().rev().copied());
        }
        Some((parent, children))
    }
}

pub(crate) fn tree(doc: &Document) -> Vec<(ObjRef, Vec<ObjRef>)> {
    Edges::new(doc, false).collect()
}

pub(crate) fn items(doc: &Document) -> Vec<ObjRef> {
    Edges::new(doc, true).flat_map(|(_, children)| children).collect()
}

/// A depth-first listing's current sibling run and the ancestors' pending siblings.
struct Visit<'a> {
    doc: &'a Document,
    seen: HashSet<ObjRef>,
    backtrack: Vec<Option<ObjRef>>,
    indices: Vec<usize>,
    next: Option<ObjRef>,
    child: Option<ObjRef>,
    depth_limit: usize,
}

impl<'a> Visit<'a> {
    fn new(doc: &'a Document, depth_limit: usize) -> Option<Self> {
        let root = outline_root(doc)?;
        let next = doc.get(root).as_dict().and_then(|dict| dict.reference(b"First"));
        Some(Self { doc, seen: HashSet::from([root]), backtrack: Vec::new(), indices: Vec::new(), next, child: None, depth_limit })
    }

    fn step(&mut self) -> Option<ObjRef> {
        if self.indices.is_empty() {
            self.indices.push(0);
        } else if let Some(child) = self.child.take() {
            self.backtrack.push(self.next.replace(child));
            self.indices.push(0);
        } else if let Some(index) = self.indices.last_mut() {
            *index += 1;
        }
        loop {
            if let Some(reference) = self.next.take().filter(|reference| self.seen.insert(*reference))
                && let Some(dict) = self.doc.get(reference).as_dict()
            {
                self.next = dict.reference(b"Next");
                if self.backtrack.len() < self.depth_limit {
                    self.child = dict.reference(b"First");
                }
                return Some(reference);
            }
            self.next = self.backtrack.pop()?;
            self.indices.pop();
            if let Some(index) = self.indices.last_mut() {
                *index += 1;
            }
        }
    }

    fn path(&self) -> Vec<usize> {
        self.indices.clone()
    }
}

/// Page targets for a listing: the page index of each page object, and the named destinations
/// (read once, the first time one is needed).
struct Targets {
    pages: HashMap<ObjRef, usize>,
    names: DestinationNames,
}

impl Targets {
    fn new(doc: &Document) -> Self {
        let pages = crate::pages(doc).unwrap_or_default().into_iter().enumerate().map(|(index, page)| (page.obj, index)).collect();
        Self { pages, names: DestinationNames::default() }
    }
}

#[derive(Default)]
struct DestinationNames {
    tree: Option<HashMap<Vec<u8>, Object>>,
    legacy: std::cell::OnceCell<Option<std::sync::Arc<Object>>>,
}

impl DestinationNames {
    fn target(&mut self, doc: &Document, key: &[u8]) -> Option<std::sync::Arc<Object>> {
        if let Some(raw) = self.tree.get_or_insert_with(|| name_tree(doc)).get(key) {
            return Some(doc.resolve(raw));
        }
        let legacy = self
            .legacy
            .get_or_init(|| {
                let catalog = doc.get(doc.root()?);
                catalog.as_dict()?.get(b"Dests").map(|raw| doc.resolve(raw))
            })
            .as_deref()?;
        Some(doc.resolve(legacy.as_dict()?.get(key)?))
    }

    fn explicit(&mut self, doc: &Document, written: &Object) -> Option<Vec<Object>> {
        let mut target = doc.resolve(written);
        for _ in 0..=DEST_DEPTH {
            target = match target.as_ref() {
                Object::Array(items) => return Some(items.clone()),
                Object::Dict(dict) => doc.resolve(dict.get(b"D")?),
                Object::String(text) => self.target(doc, &text.bytes)?,
                Object::Name(name) => self.target(doc, name)?,
                _ => return None,
            };
        }
        None
    }
}

/// Every named destination in tree order, with the first entry winning when a name repeats.
fn name_tree(doc: &Document) -> HashMap<Vec<u8>, Object> {
    let mut destinations = HashMap::new();
    if let Some(root) = doc.root().map(|root| doc.get(root))
        && let Some(names) = root.as_dict().and_then(|catalog| catalog.get(b"Names")).map(|value| doc.resolve(value))
        && let Some(tree) = names.as_dict().and_then(|dict| dict.get(b"Dests"))
    {
        let _ = crate::import::visit_raw_name_pairs::<()>(doc, tree, 0, &mut HashSet::new(), &mut |key, target| {
            if let Object::Name(bytes) | Object::String(PdfString { bytes, .. }) = key {
                destinations.entry(bytes.clone()).or_insert_with(|| target.clone());
            }
            std::ops::ControlFlow::Continue(())
        });
    }
    destinations
}

/// The explicit destination array `dest` stands for: itself, a dictionary whose `/D` is one, or a
/// named destination (a name or string, ISO 32000-2 §12.3.2.4) looked up in the `/Names /Dests`
/// tree, then the catalog `/Dests`. `None` when a name names nothing.
pub(crate) fn resolve_dest(doc: &Document, dest: &Object) -> Option<Vec<Object>> {
    DestinationNames::default().explicit(doc, dest)
}

/// The page index an explicit destination array names.
fn page_of_explicit(targets: &Targets, dest: &[Object]) -> Option<usize> {
    let target = dest.first()?;
    target.as_ref().and_then(|reference| targets.pages.get(&reference).copied()).or_else(|| {
        let index = usize::try_from(target.as_int()?).ok()?;
        (index < targets.pages.len()).then_some(index)
    })
}

/// Decode at most the four coordinates an explicit destination can carry.
fn view_of_explicit(doc: &Document, dest: &[Object]) -> Option<(Vec<u8>, Vec<Option<f64>>)> {
    let (_, tail) = dest.split_first()?;
    let (kind, coordinates) = tail.split_first()?;
    let kind = doc.resolve(kind);
    let values = coordinates.iter().take(4).map(|raw| doc.resolve(raw).as_f64().filter(|coordinate| coordinate.is_finite())).collect();
    Some((kind.as_name()?.to_vec(), values))
}

/// The explicit destination an item goes to: its `/Dest` when that names a page here, else the
/// destination of its GoTo action `/A` (or of an action without a type). Another action's `/D` is
/// not a place here: a remote go-to's names a page or destination of the other file (ISO 32000-2
/// §12.6.4.3).
fn item_dest(doc: &Document, targets: &mut Targets, d: &Dict) -> Option<Vec<Object>> {
    if let Some(explicit) = d.get(b"Dest").and_then(|target| targets.names.explicit(doc, target))
        && page_of_explicit(targets, &explicit).is_some()
    {
        return Some(explicit);
    }
    let object = doc.resolve(d.get(b"A")?);
    let action = object.as_dict()?;
    match action.get(b"S").map(|raw| doc.resolve(raw)) {
        Some(kind) if kind.as_name() != Some(b"GoTo") => None,
        _ => targets.names.explicit(doc, action.get(b"D")?),
    }
}

fn title_of(doc: &Document, dict: &Dict) -> String {
    let value = dict.get(b"Title").map(|title| doc.resolve(title));
    let title = match value.as_deref() {
        Some(Object::String(text)) => std::borrow::Cow::Owned(text.to_text()),
        Some(Object::Name(bytes)) => String::from_utf8_lossy(bytes),
        _ => return String::new(),
    };
    let trimmed = title.trim_matches('\0').trim();
    if trimmed.len() == title.len() { title.into_owned() } else { trimmed.to_owned() }
}

fn describe(doc: &Document, targets: &mut Targets, obj: ObjRef, path: Vec<usize>) -> Bookmark {
    let item = doc.get(obj);
    let dict = item.as_dict();
    let title = dict.map_or_else(String::new, |dict| title_of(doc, dict));
    let open = dict.and_then(|dict| dict.int(b"Count")).is_some_and(|count| count > 0);
    let destination = dict.and_then(|dict| item_dest(doc, targets, dict));
    let (page, view) = if let Some(destination) = destination {
        let page = page_of_explicit(targets, &destination);
        let view = page.and_then(|_| view_of_explicit(doc, &destination));
        (page, view)
    } else {
        (None, None)
    };
    let lookup = |key: &[u8]| dict.and_then(|dict| dict.get(key)).map(|value| doc.resolve(value));
    let color = lookup(b"C").and_then(|value| title_color(doc, &value));
    let style = lookup(b"F").and_then(|value| value.as_int()).unwrap_or(0);
    Bookmark { obj, path, title, open, page, view, color, italic: style & 1 != 0, bold: style & 2 != 0 }
}

/// A bookmark title's `/C` as a colour: three numbers, each kept within 0–1 (ISO 32000-2
/// §12.3.3, Table 151: "An array of three numbers in the range 0.0 to 1.0"); a number past the
/// range, however large, is kept at its edge. Black, the default, and anything else give `None`.
fn title_color(doc: &Document, c: &Object) -> Option<[f32; 3]> {
    let [red, green, blue] = c.as_array()?.as_slice() else { return None };
    let [Some(red), Some(green), Some(blue)] = [red, green, blue].map(|channel| doc.resolve(channel).as_f64()) else { return None };
    let color = [red, green, blue].map(|channel| channel.clamp(0.0, 1.0) as f32);
    (color != [0.0; 3]).then_some(color)
}

/// Describe only bookmarks under the requested prefix without materializing other branches.
pub(crate) fn subtree_bookmarks(doc: &Document, prefix: &[usize]) -> Vec<Bookmark> {
    let Some(mut walk) = Visit::new(doc, LIST_DEPTH) else { return Vec::new() };
    let mut items = Vec::new();
    let mut targets = None;
    while let Some(object) = walk.step() {
        let path_matches = walk.indices.starts_with(prefix);
        if path_matches {
            items.push(describe(doc, targets.get_or_insert_with(|| Targets::new(doc)), object, walk.path()));
        } else if !items.is_empty() {
            break;
        }
    }
    items
}

/// Lists up to `limit` bookmarks from position `offset`, entering no level deeper than `max_depth`.
fn list(doc: &Document, max_depth: usize, offset: usize, limit: usize) -> BookmarkPage {
    let Some(mut cursor) = Visit::new(doc, max_depth) else {
        return BookmarkPage { bookmarks: Vec::new(), next: None };
    };
    let count = std::iter::from_fn(|| cursor.step()).take(offset).count();
    if count != offset {
        return BookmarkPage { bookmarks: Vec::new(), next: None };
    }
    let mut targets = None;
    let mut next = None;
    let entries = std::iter::from_fn(|| {
        let object = cursor.step()?;
        let targets = targets.get_or_insert_with(|| Targets::new(doc));
        Some(describe(doc, targets, object, cursor.path()))
    })
    .take(limit)
    .collect::<Vec<_>>();
    if entries.len() == limit && cursor.step().is_some() {
        next = Some(offset.saturating_add(entries.len()));
    }
    BookmarkPage { bookmarks: entries, next }
}

/// Every bookmark, in listing order (bookmarks deeper than the listing depth are left out).
pub fn bookmarks(doc: &Document) -> Vec<Bookmark> {
    list(doc, LIST_DEPTH, 0, usize::MAX).bookmarks
}

/// The top-level bookmarks, in order.
pub fn top_level_bookmarks(doc: &Document) -> Vec<Bookmark> {
    list(doc, 0, 0, usize::MAX).bookmarks
}

/// One page of the bookmarks in listing order: up to `limit` from position `offset`, and the offset
/// where the next page starts. Pages are contiguous, so following `next` lists every bookmark once.
/// Only the bookmarks up to the end of the page are visited, so the first page does not depend on
/// how many bookmarks come after it.
pub fn bookmark_page(doc: &Document, offset: usize, limit: usize) -> BookmarkPage {
    list(doc, LIST_DEPTH, offset, limit)
}

/// The object of the bookmark at `path`, and its parent object (the outline root for top-level).
fn resolve_path(doc: &Document, path: &[usize]) -> Result<(ObjRef, ObjRef)> {
    let missing = || OutlineError::NoSuchBookmark(path.to_vec());
    let mut parent = outline_root(doc).ok_or_else(missing)?;
    let mut pair = None;
    let mut seen = HashSet::from([parent]);
    for &index in path {
        let mut child = None;
        for (position, reference) in sibling_refs(doc, parent, &mut seen).enumerate() {
            if position == index {
                child = Some(reference);
            }
        }
        let child = child.ok_or_else(missing)?;
        pair = Some((child, parent));
        parent = child;
    }
    pair.ok_or_else(missing)
}

/// The object that holds children at `parent_path` (`[]` = the outline root, created if needed).
pub(crate) fn container(doc: &mut Document, parent_path: &[usize]) -> Result<ObjRef> {
    if !parent_path.is_empty() {
        return resolve_path(doc, parent_path).map(|(reference, _)| reference);
    }
    if let Some(reference) = outline_root(doc) {
        return Ok(reference);
    }
    let root = doc.root().ok_or(OrganizeError::NoPageTree)?;
    let mut outline = Dict::new();
    outline.set(b"Type".to_vec(), Object::name("Outlines"));
    let reference = doc.add(outline);
    doc.update_dict(root, |catalog| catalog.set(b"Outlines".to_vec(), Object::Ref(reference)))?;
    Ok(reference)
}

fn put(doc: &mut Document, item: ObjRef, key: &[u8], value: Option<Object>) -> Result<()> {
    put_entries(doc, item, [(key, value)])
}

/// Batch all changes to an outline item, keeping unchanged entries byte-for-byte intact.
fn put_entries<const N: usize>(doc: &mut Document, item: ObjRef, entries: [(&[u8], Option<Object>); N]) -> Result<()> {
    let object = doc.get(item);
    let changed = |(key, value): &(&[u8], Option<Object>)| object.as_dict().and_then(|dict| dict.get(key)) != value.as_ref();
    if entries.iter().any(changed) {
        doc.update_dict(item, |dict| {
            for (key, value) in entries.into_iter().filter(changed) {
                if let Some(value) = value {
                    dict.set(key.to_vec(), value);
                } else {
                    dict.remove(key);
                }
            }
        })?;
    }
    Ok(())
}

/// The children of `parent` (an item or the outline root), in order. Cycle-safe.
pub(crate) fn children(doc: &Document, parent: ObjRef) -> Vec<ObjRef> {
    children_of(doc, parent, &mut HashSet::from([parent]))
}

/// Take the `gone` items out of the outline: each parent's remaining children (as [`tree`] lists
/// them) are relinked around them, then every `/Count` is recomputed. A parent whose `/First` or
/// `/Last` leads to a gone item it does not own in the walk is relinked too, so no other link
/// still reaches it. Items not in the outline are ignored.
pub(crate) fn unlink_items(doc: &mut Document, gone: &HashSet<ObjRef>) -> Result<()> {
    if gone.is_empty() {
        return Ok(());
    }
    let mut changed = Vec::new();
    for (parent, mut children) in Edges::new(doc, false) {
        let object = doc.get(parent);
        let stale_end = object
            .as_dict()
            .is_some_and(|dict| [b"First".as_slice(), b"Last"].into_iter().filter_map(|entry| dict.reference(entry)).any(|end| gone.contains(&end)));
        let before = children.len();
        children.retain(|child| !gone.contains(child));
        if stale_end || children.len() != before {
            changed.push((parent, children));
        }
    }
    for (parent, children) in changed {
        relink(doc, parent, &children)?;
    }
    recount(doc)
}

/// [`relink`] `kids` under `parent`, then recompute every `/Count`.
pub(crate) fn relink_and_recount(doc: &mut Document, parent: ObjRef, kids: &[ObjRef]) -> Result<()> {
    relink(doc, parent, kids)?;
    recount(doc)
}

impl From<OutlineError> for OrganizeError {
    fn from(e: OutlineError) -> Self {
        match e {
            OutlineError::Organize(e) => e,
            OutlineError::Cos(e) => OrganizeError::Cos(e),
            other => OrganizeError::Invalid(other.to_string()),
        }
    }
}

/// Make `kids` the children of `parent`, in order: rewires `/Parent`, `/Prev`, `/Next`,
/// `/First` and `/Last`.
pub(crate) fn relink(doc: &mut Document, parent: ObjRef, kids: &[ObjRef]) -> Result<()> {
    let mut previous = None;
    for (index, &item) in kids.iter().enumerate() {
        let next = kids.get(index + 1).copied();
        set_links(doc, item, [(b"Parent".as_slice(), Some(parent)), (b"Prev", previous), (b"Next", next)])?;
        previous = Some(item);
    }
    set_links(doc, parent, [(b"First".as_slice(), kids.first().copied()), (b"Last", kids.last().copied())])
}

fn set_links<const N: usize>(doc: &mut Document, item: ObjRef, links: [(&[u8], Option<ObjRef>); N]) -> Result<()> {
    let object = doc.get(item);
    let changed = |(key, target): &(&[u8], Option<ObjRef>)| {
        object.as_dict().and_then(|dict| dict.get(key)).and_then(Object::as_ref) != *target
            || target.is_none() && object.as_dict().is_some_and(|dict| dict.contains(key))
    };
    if links.iter().any(changed) {
        doc.update_dict(item, |dict| {
            for (key, target) in links.into_iter().filter(changed) {
                if let Some(reference) = target {
                    dict.set(key.to_vec(), Object::Ref(reference));
                } else {
                    dict.remove(key);
                }
            }
        })?;
    }
    Ok(())
}

/// Recompute visible-descendant counts from the leaves up. Each child contributes one for
/// itself plus its open descendants. An outline root is always open.
pub(crate) fn recount(doc: &mut Document) -> Result<()> {
    let nodes = tree(doc);
    let root = nodes.first().map(|(root, _)| *root);
    let mut contributions = HashMap::<ObjRef, i64>::new();
    for (item, children) in nodes.into_iter().rev() {
        let total = children.iter().filter_map(|child| contributions.remove(child)).fold(0i64, i64::saturating_add);
        let open = root == Some(item) || doc.get(item).as_dict().and_then(|dict| dict.int(b"Count")).is_some_and(|count| count > 0);
        let count = (!children.is_empty()).then(|| Object::Int(if open { total } else { -total }));
        put(doc, item, b"Count", count)?;
        contributions.insert(item, if open { total.saturating_add(1) } else { 1 });
    }
    Ok(())
}

fn destination(doc: &Document, page: usize) -> Result<Object> {
    destination_at(doc, page, None, None)
}

/// A destination on `page` (0-based) at the user-space point (`left`, `top`), either of which
/// may be left out to keep the reader's position in that direction.
fn destination_at(doc: &Document, page: usize, left: Option<f64>, top: Option<f64>) -> Result<Object> {
    if ![left, top].iter().flatten().all(|v| v.is_finite()) {
        return Err(OutlineError::BadPosition);
    }
    let mut remaining = page;
    let target = crate::visit_pages(doc, |reference, _| {
        if remaining == 0 {
            std::ops::ControlFlow::Break(reference)
        } else {
            remaining -= 1;
            std::ops::ControlFlow::Continue(())
        }
    })?
    .ok_or(OrganizeError::NoSuchPage(page))?;
    Ok(go_to_at(target, left, top))
}

/// `/XYZ left top null`: the point (`left`, `top`) at the window's upper-left corner, at the
/// reader's zoom; a coordinate that is left out keeps the reader's position. With neither,
/// `/XYZ null null null` goes to the page, keeping the reader's zoom (what Acrobat writes for a
/// new bookmark when the view has no specific position).
fn go_to_at(page: ObjRef, left: Option<f64>, top: Option<f64>) -> Object {
    let coordinates = [left, top, None].map(|value| value.map_or(Object::Null, Object::Real));
    Object::Array([Object::Ref(page), Object::name("XYZ")].into_iter().chain(coordinates).collect())
}

/// Add a bookmark titled `title` that goes to `page` (0-based), as child `index` of
/// `parent_path` (`[]` = top level; an index past the end appends). Returns its path.
pub fn add_bookmark(doc: &mut Document, parent_path: &[usize], index: usize, title: &str, page: usize) -> Result<Vec<usize>> {
    add_bookmark_at(doc, parent_path, index, title, page, None, None)
}

/// [`add_bookmark`] going to the user-space point (`left`, `top`) of `page`, as `/XYZ left top null`
/// (zoom kept). Either coordinate may be left out to keep the reader's position in that
/// direction; one that is not finite is refused.
pub fn add_bookmark_at(
    doc: &mut Document,
    parent_path: &[usize],
    index: usize,
    title: &str,
    page: usize,
    left: Option<f64>,
    top: Option<f64>,
) -> Result<Vec<usize>> {
    let title = bookmark_title(title)?;
    let destination = destination_at(doc, page, left, top)?;
    let parent = container(doc, parent_path)?;
    let mut bookmark = Dict::new();
    bookmark.set(b"Title".to_vec(), title);
    bookmark.set(b"Dest".to_vec(), destination);
    let item = doc.add(bookmark);
    insert_siblings(doc, parent, parent_path, index, std::iter::once(item), false)
}

fn bookmark_title(title: &str) -> Result<PdfString> {
    if title.trim().is_empty() { Err(OutlineError::EmptyTitle) } else { Ok(PdfString::text(title)) }
}

pub(crate) fn insert_siblings(
    doc: &mut Document,
    parent: ObjRef,
    path: &[usize],
    index: usize,
    items: impl IntoIterator<Item = ObjRef>,
    replace: bool,
) -> Result<Vec<usize>> {
    let mut children = if replace { Vec::new() } else { children(doc, parent) };
    let index = index.min(children.len());
    children.splice(index..index, items);
    relink(doc, parent, &children)?;
    show_children(doc, parent, path)?;
    recount(doc)?;
    Ok(path.iter().copied().chain([index]).collect())
}

/// One bookmark of a generated tree (New Bookmarks from Structure, or from text styles).
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineEntry {
    /// 1 = directly under the new parent; deeper levels nest under the last shallower entry.
    pub level: u8,
    pub title: String,
    pub page: usize,
    /// The structure element it stands for (`/SE`).
    pub element: Option<ObjRef>,
    /// Where on the page it goes: this x (user space) at the left of the window, at the reader's
    /// zoom. `None` keeps the reader's horizontal position.
    pub left: Option<f64>,
    /// This height (user space) at the top of the window. `None` keeps the reader's vertical
    /// position. A bookmark to the top of what is displayed on a page turned a quarter gives
    /// `left`, not `top`.
    pub top: Option<f64>,
}

/// Add a new top-level bookmark `parent_title` (first in the list) holding `entries` nested by
/// level, as Acrobat does for bookmarks made from structure; everything starts expanded.
/// Returns the parent's path.
pub fn add_bookmark_tree(doc: &mut Document, parent_title: &str, entries: &[OutlineEntry]) -> Result<Vec<usize>> {
    if entries.is_empty() {
        return Err(OutlineError::NoEntries);
    }
    let pages = crate::pages(doc)?;
    let mut targets = Vec::with_capacity(entries.len());
    for entry in entries {
        let target = pages.get(entry.page).ok_or(OrganizeError::NoSuchPage(entry.page))?;
        targets.push(target.obj);
    }
    let mut heading = Dict::new();
    heading.set(b"Title".to_vec(), PdfString::text(parent_title));
    let heading = doc.add(heading);

    struct Branch {
        level: u8,
        item: ObjRef,
        children: Vec<ObjRef>,
    }
    impl Branch {
        fn finish(self, doc: &mut Document) -> Result<()> {
            if self.children.is_empty() {
                return Ok(());
            }
            relink(doc, self.item, &self.children)?;
            put(doc, self.item, b"Count", Some(Object::Int(1)))
        }
    }
    let mut branches = vec![Branch { level: 0, item: heading, children: Vec::new() }];
    for (entry, page) in entries.iter().zip(targets) {
        while branches.len() > 1 && branches.last().is_some_and(|branch| branch.level >= entry.level) {
            if let Some(done) = branches.pop() {
                done.finish(doc)?;
            }
        }
        let mut dict = Dict::new();
        dict.set(b"Title".to_vec(), PdfString::text(&entry.title));
        dict.set(b"Dest".to_vec(), go_to_at(page, entry.left, entry.top));
        if let Some(element) = entry.element {
            dict.set(b"SE".to_vec(), Object::Ref(element));
        }
        let item = doc.add(dict);
        if let Some(parent) = branches.last_mut() {
            parent.children.push(item);
        }
        branches.push(Branch { level: entry.level, item, children: Vec::new() });
    }
    for branch in branches.into_iter().rev() {
        branch.finish(doc)?;
    }
    let root = container(doc, &[])?;
    let all = std::iter::once(heading).chain(children(doc, root)).collect::<Vec<_>>();
    relink_and_recount(doc, root, &all)?;
    Ok(vec![0])
}

/// Change a bookmark's title.
pub fn rename_bookmark(doc: &mut Document, path: &[usize], title: &str) -> Result<()> {
    let title = bookmark_title(title)?;
    let (item, _) = resolve_path(doc, path)?;
    put(doc, item, b"Title", Some(Object::String(title)))
}

/// Set the colour of a bookmark's title (`/C`, ISO 32000-2 §12.3.3, Table 151: "An array of three
/// numbers in the range 0.0 to 1.0, representing the components in the DeviceRGB colour space").
/// Black, the default, and `None` remove `/C`; a component outside 0–1 is refused.
pub fn set_bookmark_color(doc: &mut Document, path: &[usize], color: Option<[f64; 3]>) -> Result<()> {
    let setting = match color {
        Some(channels) if !channels.into_iter().all(|channel| (0.0..=1.0).contains(&channel)) => return Err(OutlineError::BadColor),
        Some(channels) if channels != [0.0; 3] => Some(Object::Array(channels.into_iter().map(Object::Real).collect())),
        _ => None,
    };
    let (item, _) = resolve_path(doc, path)?;
    put(doc, item, b"C", setting)
}

/// Make a bookmark's title bold or italic or not (`/F`, ISO 32000-2 §12.3.3, Table 152: bit 1
/// italic, bit 2 bold); `None` keeps that one as it is, and so are the other bits. When no bit is
/// left, `/F` is removed, its default being 0.
pub fn set_bookmark_style(doc: &mut Document, path: &[usize], bold: Option<bool>, italic: Option<bool>) -> Result<()> {
    let (item, _) = resolve_path(doc, path)?;
    let old = doc.get(item).as_dict().and_then(|dict| dict.get(b"F").map(|value| doc.resolve(value))).and_then(|value| value.as_int()).unwrap_or(0);
    let mut mask = 0;
    let mut wanted = 0;
    for (change, bit) in [(italic, 1), (bold, 2)] {
        if let Some(on) = change {
            mask |= bit;
            if on {
                wanted |= bit;
            }
        }
    }
    let flags = (old & !mask) | wanted;
    put(doc, item, b"F", (flags != 0).then_some(Object::Int(flags)))
}

/// Point a bookmark at `page` (0-based), replacing its destination or GoTo action.
pub fn set_bookmark_page(doc: &mut Document, path: &[usize], page: usize) -> Result<()> {
    let dest = destination(doc, page)?;
    let (r, _) = resolve_path(doc, path)?;
    put_entries(doc, r, [(b"Dest".as_slice(), Some(dest)), (b"A", None)])
}

/// Remove a bookmark and everything under it. The removed items are unlinked (a full save drops
/// them; an incremental save leaves the old objects unreferenced).
pub fn delete_bookmark(doc: &mut Document, path: &[usize]) -> Result<()> {
    let (target, parent) = resolve_path(doc, path)?;
    let mut seen = HashSet::from([parent]);
    let retained: Vec<_> = sibling_refs(doc, parent, &mut seen).filter(|&reference| reference != target).collect();
    relink_and_recount(doc, parent, &retained)
}

/// Move the bookmark at `from` to child `index` of `to_parent` (counted after removing it from
/// its old place; past the end appends). Returns its new path.
pub fn move_bookmark(doc: &mut Document, from: &[usize], to_parent: &[usize], index: usize) -> Result<Vec<usize>> {
    if to_parent.starts_with(from) {
        return Err(OutlineError::IntoItself);
    }
    let (r, old_parent) = resolve_path(doc, from)?;
    // Validate the target before touching the old parent, so an error leaves the outline intact.
    let parent = container(doc, to_parent)?;
    let mut old = children_of(doc, old_parent, &mut HashSet::from([old_parent]));
    old.retain(|k| *k != r);
    if parent != old_parent {
        relink(doc, old_parent, &old)?;
    }
    // Removing `from` shifts later siblings: adjust a target path that runs through them.
    let mut to_parent = to_parent.to_vec();
    let depth = from.len() - 1;
    if to_parent.len() > depth && to_parent[..depth] == from[..depth] && to_parent[depth] > from[depth] {
        to_parent[depth] -= 1;
    }
    let mut kids = if parent == old_parent { old } else { children(doc, parent) };
    let at = index.min(kids.len());
    kids.insert(at, r);
    relink(doc, parent, &kids)?;
    if parent != old_parent {
        show_children(doc, parent, &to_parent)?;
    }
    recount(doc)?;
    to_parent.push(at);
    Ok(to_parent)
}

/// Open `parent` so a bookmark just added or moved into it shows (the root is always open).
/// Only the sign of `/Count` matters here: [`recount`] sets its value.
pub(crate) fn show_children(doc: &mut Document, parent: ObjRef, parent_path: &[usize]) -> Result<()> {
    if parent_path.is_empty() {
        return Ok(());
    }
    let object = doc.get(parent);
    let visible = matches!(object.as_dict().and_then(|dict| dict.int(b"Count")), Some(1..));
    if visible { Ok(()) } else { put(doc, parent, b"Count", Some(Object::Int(1))) }
}

/// Expand or collapse a bookmark that has children.
pub fn set_bookmark_open(doc: &mut Document, path: &[usize], open: bool) -> Result<()> {
    let (r, _) = resolve_path(doc, path)?;
    let count = doc.get(r).as_dict().and_then(|d| d.int(b"Count")).unwrap_or(0);
    if count != 0 && (count > 0) != open {
        put(doc, r, b"Count", Some(Object::Int(if open { 1 } else { -1 })))?;
        recount(doc)?;
    }
    Ok(())
}
