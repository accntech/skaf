use super::info::{is_comment_subtype, text_value};
use super::types::{FLAG_HIDDEN, FLAG_NO_ROTATE, FLAG_NO_VIEW, Shape};
use super::{AnnotError, Dict, Document, ObjRef, Object, appearance};
use std::{collections::HashSet, sync::Arc};

fn tree(doc: &Document) -> Result<PageWalk<'_>, AnnotError> {
    let root = doc.root().ok_or(AnnotError::NoPageTree)?;
    let top = doc.get(root).as_dict().and_then(|d| d.reference(b"Pages")).ok_or(AnnotError::NoPageTree)?;
    Ok(PageWalk::new(doc, top))
}

/// The page object of each leaf page, in order.
pub fn page_refs(doc: &Document) -> Result<Vec<ObjRef>, AnnotError> {
    Ok(tree(doc)?.collect())
}

pub(crate) enum Children {
    Inline(Arc<Object>),
    Separate(Arc<Object>),
}

impl Children {
    fn entries(&self) -> Option<&[Object]> {
        match self {
            Self::Inline(node) => node.as_dict()?.get(b"Kids")?.as_array().map(Vec::as_slice),
            Self::Separate(array) => array.as_array().map(Vec::as_slice),
        }
    }
}

/// Iterative preorder traversal. Retain the owning node for inline arrays so wide page
/// trees need neither a copied array nor a work item for each sibling.
pub(crate) struct PageWalk<'a> {
    doc: &'a Document,
    top: Option<ObjRef>,
    nodes: HashSet<ObjRef>,
    arrays: HashSet<ObjRef>,
    pub(crate) pending: Vec<(Children, usize)>,
    pub(crate) examined: usize,
}

impl<'a> PageWalk<'a> {
    pub(crate) fn new(doc: &'a Document, top: ObjRef) -> Self {
        Self { doc, top: Some(top), nodes: HashSet::new(), arrays: HashSet::new(), pending: Vec::new(), examined: 0 }
    }

    fn candidate(&mut self) -> Option<ObjRef> {
        if let Some(top) = self.top.take() {
            return Some(top);
        }
        while let Some((children, offset)) = self.pending.last_mut() {
            let Some(entry) = children.entries().and_then(|entries| entries.get(*offset)) else {
                self.pending.pop();
                continue;
            };
            if self.examined >= 4_000_000 {
                self.pending.clear();
                return None;
            }
            *offset += 1;
            self.examined += 1;
            if let Some(reference) = entry.as_ref() {
                return Some(reference);
            }
        }
        None
    }
}

impl Iterator for PageWalk<'_> {
    type Item = ObjRef;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(reference) = self.candidate() {
            if self.nodes.len() + self.arrays.len() >= 1_000_000 {
                self.pending.clear();
                break;
            }
            if !self.nodes.insert(reference) {
                continue;
            }
            let node = self.doc.get(reference);
            let Some(dict) = node.as_dict() else { continue };
            if dict.name(b"Type") == Some(b"Page") {
                return Some(reference);
            }
            let children = match dict.get(b"Kids") {
                None => return Some(reference),
                Some(Object::Array(_)) => Children::Inline(node),
                Some(Object::Ref(array)) if self.arrays.insert(*array) => Children::Separate(self.doc.resolve(&Object::Ref(*array))),
                _ => continue,
            };
            self.pending.push((children, 0));
        }
        None
    }
}

pub(crate) fn page_ref(doc: &Document, page: usize) -> Result<ObjRef, AnnotError> {
    tree(doc)?.nth(page).ok_or(AnnotError::NoSuchPage(page))
}

/// Read direct values in place, holding an indirect value only until the callback returns.
pub(crate) fn read_value<T>(doc: &Document, object: &Object, read: impl FnOnce(&Object) -> T) -> T {
    match object {
        Object::Ref(_) => read(&doc.resolve(object)),
        inline => read(inline),
    }
}

pub(crate) fn with_annots<T>(doc: &Document, page: ObjRef, read: impl FnOnce(&[Object]) -> T) -> T {
    let node = doc.get(page);
    if let Some(value) = node.as_dict().and_then(|dict| dict.get(b"Annots")) {
        return read_value(doc, value, |value| read(value.as_array().map_or(&[], Vec::as_slice)));
    }
    read(&[])
}

pub(crate) fn with_annotation<T>(doc: &Document, page: usize, index: usize, read: impl FnOnce(&Object) -> T) -> Result<T, AnnotError> {
    let p = page_ref(doc, page)?;
    with_annots(doc, p, |list| list.get(index).map(read).ok_or(AnnotError::NoSuchAnnotation { page, index }))
}

/// The entries of a page's `/Annots` (references or inline dictionaries).
pub(crate) fn annots(doc: &Document, page: ObjRef) -> Vec<Object> {
    let list = with_annots(doc, page, <[Object]>::to_vec);
    #[cfg(test)]
    ANNOTS_ENTRIES_COPIED.with(|n| n.set(n.get() + list.len()));
    list
}

#[cfg(test)]
thread_local! {
    /// Entries copied out of pages' `/Annots` arrays.
    pub(crate) static ANNOTS_ENTRIES_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Apple Markup's private copy of a page's markup: on the page and on each of its annotations.
const APPLE_PAGE_MARKUP: [&[u8]; 2] = [b"AAPL:PPK", b"AAPL:PPKHash"];
const APPLE_ANNOT_MARKUP: &[u8] = b"AAPL:AKExtras";

/// Drop Apple Markup's private copy of the page's markup once the annotation list changes. iOS
/// draws Markup annotations from that copy, which no longer matches `/Annots`: iOS 26 showed a
/// Markup signature in its own place and again over a signature added here. Without it, Apple
/// draws every annotation from its appearance, as other viewers do. The drop is recorded in the
/// document's repair log (iOS can no longer re-edit those strokes as live ink).
fn drop_apple_markup(doc: &mut Document, page: ObjRef, list: &mut [Object]) {
    let page_object = doc.get(page);
    let mut dropped = false;
    if let Some(dict) = page_object.as_dict()
        && APPLE_PAGE_MARKUP.iter().any(|key| dict.contains(key))
    {
        let mut dict = dict.clone();
        for key in APPLE_PAGE_MARKUP {
            dropped |= dict.remove(key).is_some();
        }
        doc.set(page, Object::Dict(dict));
    }
    for entry in list {
        match entry {
            Object::Dict(dict) => dropped |= dict.remove(APPLE_ANNOT_MARKUP).is_some(),
            Object::Ref(reference) => {
                let object = doc.get(*reference);
                if let Some(dict) = object.as_dict().filter(|d| d.contains(APPLE_ANNOT_MARKUP)) {
                    let mut dict = dict.clone();
                    dropped |= dict.remove(APPLE_ANNOT_MARKUP).is_some();
                    doc.set(*reference, Object::Dict(dict));
                }
            }
            _ => {}
        }
    }
    if dropped {
        doc.note_repair(
            "dropped Apple Markup's private copy of a page's annotations after the page changed; iOS draws them from their appearance instead of as editable ink"
                .into(),
        );
    }
}

/// Replace a page's `/Annots` after an annotation was added, removed or answered: the point at
/// which Apple Markup's private copy of the page goes stale (see [`drop_apple_markup`]).
pub(crate) fn change_annots(doc: &mut Document, page: ObjRef, mut list: Vec<Object>) -> Result<(), AnnotError> {
    drop_apple_markup(doc, page, &mut list);
    set_annots(doc, page, list).map_err(AnnotError::from)
}

/// Replace a page's `/Annots`, writing into the shared array object when it is indirect. An empty
/// list removes a direct `/Annots`.
pub fn set_annots(doc: &mut Document, page: ObjRef, list: Vec<Object>) -> Result<(), craft_pdf::cos::CosError> {
    let node = doc.get(page);
    if let Some(array) = node.as_dict().and_then(|d| d.reference(b"Annots"))
        && doc.get(array).as_array().is_some()
    {
        doc.set(array, Object::Array(list));
        return Ok(());
    }
    doc.update_dict(page, |d| match list.is_empty() {
        true => {
            d.remove(b"Annots");
        }
        false => d.set(b"Annots".to_vec(), Object::Array(list)),
    })
}

/// Whether the annotation dictionary `d` has a comment `/Subtype` ([`is_comment_subtype`]).
pub(crate) fn is_comment_dict(d: &Dict) -> bool {
    d.name(b"Subtype").is_some_and(|s| is_comment_subtype(&String::from_utf8_lossy(s)))
}

/// The comment annotation at `(page, index)` as an indirect object (inline dictionaries are promoted).
pub(crate) fn annot_ref(doc: &mut Document, page: usize, index: usize) -> Result<(ObjRef, ObjRef), AnnotError> {
    let p = page_ref(doc, page)?;
    let invalid = AnnotError::NoSuchAnnotation { page, index };
    let existing = with_annots(doc, p, |list| match list.get(index) {
        Some(Object::Ref(r)) if doc.get(*r).as_dict().is_some_and(is_comment_dict) => Ok(Some(*r)),
        Some(Object::Dict(d)) if is_comment_dict(d) => Ok(None),
        _ => Err(invalid),
    })?;
    if let Some(reference) = existing {
        return Ok((p, reference));
    }
    let mut list = annots(doc, p);
    let slot = list.get_mut(index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    let reference = doc.add(std::mem::replace(slot, Object::Null));
    *slot = Object::Ref(reference);
    set_annots(doc, p, list)?;
    Ok((p, reference))
}

pub(crate) fn annot_dict(doc: &Document, r: ObjRef) -> Dict {
    doc.get(r).as_dict().cloned().unwrap_or_default()
}

/// A Fill & Sign item: typed text, a check/cross/dot/line, or a typed, drawn or image signature.
///
/// New items carry `/PCFillSign`. Older files are recognised from the dictionaries Baya PDF
/// already writes (`/IT /FreeTextTypeWriter`, stamp `/Name`, drawn ink whose subject is
/// "Signature").
pub fn is_fill_sign(doc: &Document, d: &Dict) -> bool {
    let flag = |key: &[u8]| d.get(key).is_some_and(|value| read_value(doc, value, |value| matches!(value, Object::Bool(true))));
    if flag(b"PCFillSign") {
        return true;
    }
    d.get(b"Subtype").is_some_and(|subtype| {
        read_value(doc, subtype, |value| match value.as_name() {
            Some(b"FreeText") => d.get(b"IT").is_some_and(|intent| read_value(doc, intent, |value| value.as_name() == Some(b"FreeTextTypeWriter"))),
            Some(b"Stamp") => match d.name(b"Name") {
                Some(b"PCCheck" | b"PCCross" | b"PCDot" | b"PCLine" | b"PCTypedSignature") => true,
                Some(b"PCCustomSignature" | b"PCCustomInitials") => flag(b"PCPictureImage"),
                _ => false,
            },
            Some(b"Ink") => text_value(doc, d, b"Subj").as_deref() == Some("Signature"),
            _ => false,
        })
    })
}

pub(crate) fn annotation_flags(doc: &Document, d: &Dict) -> i64 {
    d.get(b"F").and_then(|value| read_value(doc, value, Object::as_int)).unwrap_or_default()
}

/// Whether the renderer keeps the annotation upright on a turned page.
pub(crate) fn drawn_upright(doc: &Document, d: &Dict) -> bool {
    d.get(b"F").is_some_and(|value| {
        read_value(doc, value, |value| {
            let flags = match value {
                Object::Int(n) => *n,
                Object::Real(n) => *n as i64,
                _ => 0,
            };
            u32::try_from(flags).is_ok() && flags & FLAG_NO_ROTATE != 0
        })
    })
}

/// Whether any page has a Fill & Sign annotation that flatten would bake in (not hidden).
pub fn has_visible_fill_sign(doc: &Document) -> bool {
    tree(doc).is_ok_and(|mut pages| {
        pages.any(|p| {
            with_annots(doc, p, |entries| {
                entries.iter().any(|entry| {
                    read_value(doc, entry, |value| {
                        value.as_dict().is_some_and(|dict| annotation_flags(doc, dict) & (FLAG_HIDDEN | FLAG_NO_VIEW) == 0 && is_fill_sign(doc, dict))
                    })
                })
            })
        })
    })
}

pub(crate) fn fill_sign_shape(shape: &Shape) -> bool {
    if let Shape::CustomStamp { image: true, name, .. } = shape {
        return matches!(name.as_str(), "Signature" | "Initials");
    }
    matches!(shape, Shape::Mark { .. } | Shape::Signature { .. } | Shape::Typewriter { .. } | Shape::TypedSignature { .. })
}

/// The embedded image of a Fill & Sign image signature or initials (0-based target).
/// Other stamps have appearances that can't be represented by this image alone.
pub fn signature_image(doc: &Document, page: usize, index: usize) -> Result<Option<ObjRef>, AnnotError> {
    with_annotation(doc, page, index, |entry| {
        read_value(doc, entry, |entry| {
            let d = entry.as_dict()?;
            match (d.name(b"Subtype"), d.name(b"Name"), d.get(b"PCPictureImage")) {
                (Some(b"Stamp"), Some(b"PCCustomSignature" | b"PCCustomInitials"), Some(Object::Bool(true))) => d.reference(b"PCPicture"),
                _ => None,
            }
        })
    })
}

/// The page `/Rotate` the picture of the image signature at `(page, index)` is drawn turned back
/// by, so it reads upright on a page shown that way: 0 for one added to an unturned page, or by
/// another app. The picture appears turned by the page's current rotation less this.
pub fn picture_rotation(doc: &Document, page: usize, index: usize) -> Result<i64, AnnotError> {
    with_annotation(doc, page, index, |entry| read_value(doc, entry, |value| value.as_dict().map_or(0, appearance::picture_turn)))
}

/// Leave page `page` of (a copy of) a document showing only its annotation at `index`, without
/// the page's content or other annotations, so a render draws that annotation alone: to lay it
/// over the page while it is dragged. `false`, with `doc` unchanged, when the annotation has no
/// normal appearance (`/AP /N`) for that render to draw.
pub fn isolate_annotation(doc: &mut Document, page: usize, index: usize) -> Result<bool, AnnotError> {
    isolate_annotations(doc, page, &[index])
}

/// [`isolate_annotation`] for several annotations of one page: those of them with a normal
/// appearance stay, in their order on the page. `false`, with `doc` unchanged, when none has one.
/// An index that isn't one of the page's annotations is an error even when the others are, and
/// leaves `doc` unchanged too.
pub fn isolate_annotations(doc: &mut Document, page: usize, indices: &[usize]) -> Result<bool, AnnotError> {
    let p = page_ref(doc, page)?;
    let kept = with_annots(doc, p, |list| {
        if let Some(&index) = indices.iter().find(|&&i| i >= list.len()) {
            return Err(AnnotError::NoSuchAnnotation { page, index });
        }
        let mut indices = indices.to_vec();
        indices.sort_unstable();
        indices.dedup();
        let kept = indices
            .into_iter()
            .filter_map(|index| {
                let entry = list.get(index)?;
                let normal = read_value(doc, entry, |value| {
                    value
                        .as_dict()
                        .and_then(|dict| dict.get(b"AP"))
                        .is_some_and(|value| read_value(doc, value, |ap| ap.as_dict().is_some_and(|dict| dict.contains(b"N"))))
                });
                normal.then(|| entry.clone())
            })
            .collect::<Vec<_>>();
        Ok(kept)
    })?;
    if kept.is_empty() {
        return Ok(false);
    }
    set_annots(doc, p, kept)?;
    doc.update_dict(p, |d| {
        d.remove(b"Contents");
    })?;
    Ok(true)
}
