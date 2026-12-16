//! Places [`crate::apply`] leaves as they are that may still hold the removed text (#2448
//! review): bookmark titles, attachments, the comments that remain, and XMP on objects other than
//! the catalog and the pages. Removing them is Remove hidden information's job (its bookmarks,
//! attachments, comments and metadata categories); applying redactions only counts them, so the
//! user can be told. Nothing here changes the document.
//!
//! The text is matched as the metadata check matches it ([`crate::metadata::Search`]), with a
//! work limit of its own. Every walk is bounded: outline items and name-tree nodes are each read
//! once (a seen-set for indirect ones) up to a cap, and the XMP walk is Remove hidden
//! information's own.

use std::collections::HashSet;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::metadata::Search;

/// Places that may still hold the removed text after [`crate::apply`], which it doesn't change.
/// Remove hidden information removes them. Each count is of places, not of occurrences.
///
/// When the removed text couldn't be searched for (`unsearched`: the text of a removed glyph
/// isn't known, a form was removed unread, or there was too much removed text to collect or
/// search for, as for the metadata check), every place holding any text is counted, since any
/// of them may hold it. A count may also include places that couldn't be read or that lie past
/// a walk's cap (one for each walk cut short), which count as holding it, and, once the search's
/// work limit runs out, every place not yet checked that holds any text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Elsewhere {
    /// Bookmarks (outline items) whose title holds it.
    pub bookmarks: usize,
    /// Embedded files whose name in the document's list of attachments (`/EmbeddedFiles`),
    /// file name (`/F`, `/UF`) or description (`/Desc`) holds it, and file attachment
    /// annotations whose file's name or description does.
    pub attachments: usize,
    /// Annotations left on the pages (not form field widgets or pop-ups) whose text
    /// (`/Contents`, rich text `/RC`, subject `/Subj`) or author (`/T`) holds it.
    pub comments: usize,
    /// XMP streams on objects other than the catalog and the pages (images, fonts, form
    /// XObjects, annotations…) whose text holds it, or that can't be read.
    pub xmp: usize,
    /// The removed text couldn't be searched for, so the counts are of every place that holds
    /// any text.
    pub unsearched: bool,
}

impl Elsewhere {
    /// All the places counted.
    pub fn total(&self) -> usize {
        self.bookmarks.saturating_add(self.attachments).saturating_add(self.comments).saturating_add(self.xmp)
    }
}

/// The most outline items read.
const MAX_OUTLINE_ITEMS: usize = 100_000;
/// The most name-tree nodes read, and how deep the tree is followed.
const MAX_NAME_TREE_NODES: usize = 100_000;
const MAX_NAME_TREE_DEPTH: usize = 32;

/// Count the places that hold the `removed` text (see [`Elsewhere`]). `complete` is false when
/// the collection of removed text was cut short.
pub(crate) fn find(doc: &Document, removed: &[String], complete: bool) -> Elsewhere {
    let search = Search::of(removed, complete);
    if search.is_nothing() {
        return Elsewhere::default();
    }
    let check = Check { doc, search };
    let pages = baya_pdf_model::pages(doc);
    let owners = doc.root().into_iter().chain(pages.iter().map(|page| page.obj)).collect();
    Elsewhere {
        bookmarks: check.bookmarks(),
        attachments: check.attachments(&pages),
        comments: check.comments(&pages),
        xmp: check.xmp(&owners),
        unsearched: check.search.is_everything(),
    }
}

struct Check<'a> {
    doc: &'a Document,
    search: Search,
}

impl Check<'_> {
    fn hit(&self, value: Option<&Object>) -> bool {
        value.is_some_and(|value| {
            crate::read_value(self.doc, value, |value| {
                value.as_string().is_some_and(|string| {
                    let text = crate::metadata::text_string(string);
                    !text.trim().is_empty() && self.search.text(&text)
                })
            })
        })
    }

    fn catalog_entry(&self, key: &[u8]) -> Option<Object> {
        self.doc.root().and_then(|root| self.doc.get(root).as_dict()?.get(key).cloned())
    }

    fn bookmarks(&self) -> usize {
        let Some(outline) = self.catalog_entry(b"Outlines") else { return 0 };
        let first = crate::read_value(self.doc, &outline, |outline| outline.as_dict()?.get(b"First").cloned());
        self.count_tree(first, MAX_OUTLINE_ITEMS, usize::MAX, |entry, depth, children| {
            for key in [b"Next".as_slice(), b"First"] {
                children.extend(entry.get(key).cloned().map(|value| (value, depth + 1)));
            }
            usize::from(self.hit(entry.get(b"Title")))
        })
    }

    fn file(&self, specification: Option<&Object>) -> bool {
        specification.is_some_and(|value| {
            crate::read_value(self.doc, value, |value| {
                value.as_dict().is_some_and(|dict| [b"F".as_slice(), b"UF", b"Desc"].into_iter().any(|key| self.hit(dict.get(key))))
            })
        })
    }

    fn attachments(&self, pages: &[baya_pdf_model::Page]) -> usize {
        let tree = self
            .catalog_entry(b"Names")
            .and_then(|names| crate::read_value(self.doc, &names, |names| names.as_dict()?.get(b"EmbeddedFiles").cloned()));
        let counted = self.count_tree(tree, MAX_NAME_TREE_NODES, MAX_NAME_TREE_DEPTH, |node, depth, children| {
            if let Some(kids) = node.get(b"Kids") {
                crate::read_value(self.doc, kids, |kids| {
                    children.extend(kids.as_array().into_iter().flatten().cloned().map(|child| (child, depth + 1)))
                });
            }
            node.get(b"Names").map_or(0, |names| {
                crate::read_value(self.doc, names, |names| {
                    names.as_array().map_or(0, |items| items.chunks(2).filter(|pair| self.hit(pair.first()) || self.file(pair.get(1))).count())
                })
            })
        });
        counted.saturating_add(
            pages
                .iter()
                .flat_map(|page| crate::annots_of(self.doc, &page.dict))
                .filter(|value| {
                    crate::read_value(self.doc, value, |value| {
                        value
                            .as_dict()
                            .is_some_and(|annotation| annotation.name(b"Subtype") == Some(b"FileAttachment") && self.file(annotation.get(b"FS")))
                    })
                })
                .count(),
        )
    }

    fn count_tree(
        &self,
        first: Option<Object>,
        limit: usize,
        depth_limit: usize,
        mut inspect: impl FnMut(&Dict, usize, &mut Vec<(Object, usize)>) -> usize,
    ) -> usize {
        let mut pending: Vec<_> = first.into_iter().map(|node| (node, 0)).collect();
        let mut seen = HashSet::new();
        let mut budget = limit;
        let mut count = 0usize;
        while let Some((node, depth)) = pending.pop() {
            if node.as_ref().is_some_and(|reference| !seen.insert(reference)) {
                continue;
            }
            let result = crate::read_value(self.doc, &node, |node| {
                let Some(dict) = node.as_dict() else { return Some(0) };
                budget = budget.checked_sub(1)?;
                (depth <= depth_limit).then(|| inspect(dict, depth, &mut pending))
            });
            let Some(add) = result else { return count.saturating_add(1) };
            count += add;
        }
        count
    }

    fn comments(&self, pages: &[baya_pdf_model::Page]) -> usize {
        let mut visited = HashSet::new();
        pages
            .iter()
            .flat_map(|page| crate::annots_of(self.doc, &page.dict))
            .filter(|annotation| annotation.as_ref().is_none_or(|reference| visited.insert(reference)))
            .filter(|annotation| {
                crate::read_value(self.doc, annotation, |value| {
                    let Some(dict) = value.as_dict() else { return false };
                    if matches!(dict.name(b"Subtype"), Some(b"Widget" | b"Popup")) {
                        return false;
                    }
                    dict.get(b"RC")
                        .is_some_and(|value| rich_text(self.doc, value).is_none_or(|text| !text.trim().is_empty() && self.search.text(&text)))
                        || [b"Contents".as_slice(), b"T", b"Subj"].into_iter().any(|key| self.hit(dict.get(key)))
                })
            })
            .count()
    }

    fn xmp(&self, scrubbed: &HashSet<ObjRef>) -> usize {
        let Ok(values) = crate::sanitize::owned_values(self.doc, b"Metadata") else { return 1 };
        let mut visited = HashSet::new();
        values
            .into_iter()
            .filter(|(holder, own, _)| !own || !scrubbed.contains(holder))
            .filter(|(_, _, value)| value.as_ref().is_none_or(|reference| visited.insert(reference)))
            .filter(|(_, _, value)| {
                crate::read_value(self.doc, value, |value| matches!(value, Object::Stream(_))) && self.search.xmp(self.doc, value)
            })
            .count()
    }
}

fn rich_text(doc: &Document, value: &Object) -> Option<String> {
    crate::read_value(doc, value, |value| {
        let xml = match value {
            Object::String(string) => crate::metadata::text_string(string),
            Object::Stream(stream) if stream.filters().len() <= 1 => {
                let data = doc.with_direct_parms(stream).decoded_first_filter_strict(crate::metadata::MAX_XMP_BYTES).ok()?;
                String::from_utf8(data).ok()?
            }
            Object::Stream(_) => return None,
            _ => return Some(String::new()),
        };
        Some(crate::metadata::xml_values(&xml).join(" "))
    })
}
