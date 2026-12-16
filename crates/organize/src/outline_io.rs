//! Moving a whole outline (or one bookmark's subtree) out of a document and into another
//! (ISO 32000-2 §12.3.3 outlines, §12.3.2.2 explicit destinations).
//!
//! [`outline_tree`] reads bookmarks as a portable tree of [`OutlineNode`]s: titles, nesting, open
//! state, colour, style and destinations as page index plus view in the file's own user space,
//! so writing a tree back with [`import_outline`] gives the same structure. A node whose page the
//! target lacks keeps its place in the tree without a destination, and [`unmapped`] names it, so
//! nothing is dropped silently. Not carried: actions other than a GoTo, named destinations (they
//! travel resolved to their page), and structure links (`/SE`).

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::outline::{LIST_DEPTH, container, insert_siblings, relink};
use crate::{OrganizeError, OutlineError, pages};

/// Most bookmarks one import writes.
pub const MAX_IMPORT_BOOKMARKS: usize = 100_000;

/// The destination types (Table 149) and how many numbers follow each.
const VIEWS: [(&[u8], usize); 8] = [(b"XYZ", 3), (b"Fit", 0), (b"FitH", 1), (b"FitV", 1), (b"FitR", 4), (b"FitB", 0), (b"FitBH", 1), (b"FitBV", 1)];

/// One bookmark and the bookmarks under it, independent of any document.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    pub title: String,
    /// The 0-based page it goes to; `None` for a bookmark that goes nowhere in its document.
    pub page: Option<usize>,
    /// Where on the page: a destination type from Table 149 and exactly as many values as that
    /// type takes, in PDF user space (`None` keeps the reader's value). `None` goes to the page at
    /// the reader's position and zoom.
    pub view: Option<(Vec<u8>, Vec<Option<f64>>)>,
    /// The title's colour (`/C`), each component from 0 to 1; `None` is the default black.
    pub color: Option<[f32; 3]>,
    pub italic: bool,
    pub bold: bool,
    /// Shown expanded, when it has children.
    pub open: bool,
    pub children: Vec<OutlineNode>,
}

/// The tree [`outline_tree`] read.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineTree {
    pub nodes: Vec<OutlineNode>,
    /// Bookmarks nested deeper than the listing reaches (32 levels) were left out.
    pub truncated: bool,
}

/// The bookmark at `path` with everything under it, or the whole outline for `[]`.
pub fn outline_tree(doc: &Document, path: &[usize]) -> Result<OutlineTree, OutlineError> {
    // A whole outline's top level sits at depth 0; a subtree's root is the bookmark at `path`.
    let base = path.len().max(1);
    let mut truncated = false;
    let mut lineage: Vec<(usize, OutlineNode)> = Vec::new();
    let mut roots = Vec::new();
    let subtree = crate::outline::subtree_bookmarks(doc, path);
    for bookmark in subtree {
        let depth = bookmark.path.len().saturating_sub(base);
        truncated |= bookmark.path.len() > LIST_DEPTH && has_children(doc, bookmark.obj);
        seal_nodes(&mut lineage, &mut roots, depth);
        let node = OutlineNode {
            title: bookmark.title,
            page: bookmark.page,
            view: bookmark.view.and_then(|(kind, values)| portable_view(kind, values)),
            color: bookmark.color,
            italic: bookmark.italic,
            bold: bookmark.bold,
            open: bookmark.open,
            children: Vec::new(),
        };
        lineage.push((depth, node));
    }
    seal_nodes(&mut lineage, &mut roots, 0);
    if !path.is_empty() && roots.is_empty() {
        return Err(OutlineError::NoSuchBookmark(path.to_vec()));
    }
    Ok(OutlineTree { nodes: roots, truncated })
}

fn seal_nodes(lineage: &mut Vec<(usize, OutlineNode)>, roots: &mut Vec<OutlineNode>, keep_above: usize) {
    let unfinished = lineage.partition_point(|(depth, _)| *depth < keep_above);
    while lineage.len() > unfinished {
        let Some((_, complete)) = lineage.pop() else { break };
        lineage.last_mut().map_or(&mut *roots, |(_, parent)| &mut parent.children).push(complete);
    }
}

fn has_children(doc: &Document, r: ObjRef) -> bool {
    doc.get(r).as_dict().is_some_and(|d| d.reference(b"First").is_some())
}

/// A destination's view as [`import_outline`] takes it: a known type with exactly its number of
/// values (extra ones dropped, missing ones `None`). An unknown type, or a FitR missing one of
/// its four values (the rectangle can't be kept), gives `None`.
fn portable_view(kind: Vec<u8>, mut values: Vec<Option<f64>>) -> Option<(Vec<u8>, Vec<Option<f64>>)> {
    let arity = view_arity(&kind)?;
    values.resize(arity, None);
    if kind.as_slice() == b"FitR" && values.iter().any(Option::is_none) {
        return None;
    }
    Some((kind, values))
}

/// The nodes of `nodes` whose page `page_count` pages don't have, as paths into `nodes`
/// (0-based child indices), in tree order. [`import_outline`] keeps these without a destination.
pub fn unmapped(nodes: &[OutlineNode], page_count: usize) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    let _ = visit::<()>(nodes, |path, node| {
        if node.page.is_some_and(|p| p >= page_count) {
            out.push(path.to_vec());
        }
        std::ops::ControlFlow::Continue(())
    });
    out
}

/// How many values a view of destination type `kind` takes (Table 149), or `None` for a type
/// that is not one of them.
pub fn view_arity(kind: &[u8]) -> Option<usize> {
    VIEWS.iter().find(|(k, _)| *k == kind).map(|(_, arity)| *arity)
}

/// Call `f` with each node's path and the node, parents first. Iterative.
fn visit<'a, T>(nodes: &'a [OutlineNode], mut f: impl FnMut(&[usize], &'a OutlineNode) -> std::ops::ControlFlow<T>) -> std::ops::ControlFlow<T> {
    let mut levels = vec![nodes.iter().enumerate()];
    let mut path = Vec::new();
    loop {
        let Some(level) = levels.last_mut() else { return std::ops::ControlFlow::Continue(()) };
        let Some((index, node)) = level.next() else {
            levels.pop();
            path.pop();
            continue;
        };
        path.push(index);
        f(&path, node)?;
        if node.children.is_empty() {
            path.pop();
        } else {
            levels.push(node.children.iter().enumerate());
        }
    }
}

/// Check depth, count, colour and view before writing any items.
fn check(nodes: &[OutlineNode], base: usize) -> Result<(), OutlineError> {
    let mut problem = None;
    let mut budget = MAX_IMPORT_BOOKMARKS;
    let outcome = visit(nodes, |path, node| {
        if budget == 0 {
            return std::ops::ControlFlow::Break(OutlineError::TooManyBookmarks(MAX_IMPORT_BOOKMARKS));
        }
        budget -= 1;
        if problem.is_none() {
            problem = if base.saturating_add(path.len()) > LIST_DEPTH + 1 {
                Some(OutlineError::TooDeep(LIST_DEPTH + 1))
            } else if node.color.is_some_and(|rgb| !rgb.into_iter().all(|c| (0.0..=1.0).contains(&c))) {
                Some(OutlineError::BadColor)
            } else if node.view.as_ref().is_some_and(|view| !view_is_valid(view)) {
                Some(OutlineError::BadView(path.to_vec()))
            } else {
                None
            };
        }
        std::ops::ControlFlow::Continue(())
    });
    match outcome {
        std::ops::ControlFlow::Break(error) => Err(error),
        std::ops::ControlFlow::Continue(()) => problem.map_or(Ok(()), Err),
    }
}

/// A known type with its number of values, each finite; `/FitR` needs all four.
fn view_is_valid((kind, values): &(Vec<u8>, Vec<Option<f64>>)) -> bool {
    if view_arity(kind).is_none_or(|count| count != values.len()) {
        return false;
    }
    let needs_coordinate = kind.as_slice() == b"FitR";
    values.iter().all(|value| value.map_or(!needs_coordinate, f64::is_finite))
}

/// Write `nodes` as children of the bookmark at `parent_path` (`[]` = top level), starting at
/// child `index` (past the end appends), or, with `replace`, in place of the outline's
/// top-level bookmarks (then `parent_path` must be `[]`). Nodes whose page this document lacks
/// are written without a destination (see [`unmapped`]). Everything is checked before anything
/// is written. Returns the path of the first node written.
pub fn import_outline(
    doc: &mut Document,
    parent_path: &[usize],
    index: usize,
    nodes: &[OutlineNode],
    replace: bool,
) -> Result<Vec<usize>, OutlineError> {
    if nodes.is_empty() {
        return Err(OutlineError::NothingToImport);
    }
    if replace && !parent_path.is_empty() {
        return Err(OrganizeError::Invalid("replace applies to the whole outline: leave the parent out".into()).into());
    }
    check(nodes, parent_path.len())?;
    let pages: Vec<ObjRef> = pages(doc)?.into_iter().map(|page| page.obj).collect();
    let parent = container(doc, parent_path)?;
    let top = write_nodes(doc, &pages, nodes)?;
    insert_siblings(doc, parent, parent_path, index, top, replace)
}

/// Add one item per node, linked under each other, and return the top-level items in order.
fn write_nodes(doc: &mut Document, pages: &[ObjRef], nodes: &[OutlineNode]) -> Result<Vec<ObjRef>, OutlineError> {
    // Validation has already bounded the depth. Write each level once, retaining only the
    // references required to link this item to its children and siblings.
    let mut siblings = Vec::with_capacity(nodes.len());
    for node in nodes {
        let item = doc.add(Object::Dict(item_dict(node, pages)));
        siblings.push(item);
        if !node.children.is_empty() {
            let children = write_nodes(doc, pages, &node.children)?;
            relink(doc, item, &children)?;
        }
    }
    Ok(siblings)
}

/// The item's own entries; the links and `/Count`'s value come from [`relink`] and [`recount`]
/// (only the sign of the `/Count` written here matters: it keeps the open state).
fn item_dict(node: &OutlineNode, pages: &[ObjRef]) -> Dict {
    let mut item = Dict::new();
    item.set(b"Title".to_vec(), PdfString::text(&node.title));
    if let Some(&page) = node.page.and_then(|index| pages.get(index)) {
        let xyz = [None; 3];
        let (kind, values) = node.view.as_ref().map_or((&b"XYZ"[..], xyz.as_slice()), |(kind, values)| (kind.as_slice(), values.as_slice()));
        let start = [Object::Ref(page), Object::Name(kind.to_vec())];
        let view = values.iter().map(|value| value.map_or(Object::Null, Object::Real));
        item.set(b"Dest".to_vec(), Object::Array(start.into_iter().chain(view).collect()));
    }
    let color = node
        .color
        .filter(|color| *color != [0.0; 3])
        .map(|color| Object::Array(color.into_iter().map(|value| Object::Real(f64::from(value))).collect()));
    let flags = i64::from(node.italic) + 2 * i64::from(node.bold);
    let count = if node.children.is_empty() { None } else { Some(Object::Int(if node.open { 1 } else { -1 })) };
    for (key, value) in [(b"C".as_slice(), color), (b"F", (flags != 0).then_some(Object::Int(flags))), (b"Count", count)] {
        if let Some(value) = value {
            item.set(key.to_vec(), value);
        }
    }
    item
}
