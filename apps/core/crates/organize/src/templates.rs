//! Page templates (#1429): the name dictionary's `/Templates` tree names pages kept out of the
//! page tree, and its `/Pages` tree names visible pages (ISO 32000-2 §7.7.4, Table 32). Forms
//! show more pages from them through JavaScript: `Template.spawn` adds a copy of a template's
//! page, and `Template.hidden = false` moves the template's own page into the document.

use std::collections::HashSet;

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::{INHERITABLE, OrganizeError, page_count, rebuild, walk};

/// At most this many names are read from one tree: a form has a handful of templates.
const MAX_NAMES: usize = 4096;

/// Field levels followed up from a widget to its top-level field.
const MAX_FIELD_DEPTH: usize = 32;

/// A named page a form can add or show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    /// Kept out of the page tree (`/Templates`); a visible named page (`/Pages`) is not hidden.
    pub hidden: bool,
}

/// The document's templates: the hidden ones (`/Templates`), then the named visible pages
/// (`/Pages`), each in its tree's order.
pub fn templates(doc: &Document) -> Vec<Template> {
    let mut output = Vec::new();
    for (key, hidden) in [(b"Templates".as_slice(), true), (b"Pages", false)] {
        read_entries(doc, key, MAX_NAMES, |name, value| {
            if value.as_ref().is_some() {
                output.push(Template { name: text(name), hidden });
            }
        });
    }
    output
}

/// Add a copy of template `name`'s page as page `at` (0-based, clamped to the end), as
/// JavaScript's `Template.spawn(at, rename, false)` does. With `rename`, the copy's fields are
/// put under `P<at>.<name>`, so they are fields of their own; without it, they are more widgets
/// of the template's fields and share their values. Returns where the page went.
pub fn spawn_template(doc: &mut Document, name: &str, at: usize, rename: bool) -> Result<usize, OrganizeError> {
    let page = template_page(doc, name)?;
    let at = at.min(page_count(doc)?);
    // The copy is made from a version of the document whose page tree ends with the template's
    // page, so the page importer copies it as any page: its content, resources and widgets,
    // with their fields registered in the form.
    let mut src = doc.clone();
    let mut order = walk(&src)?;
    let index = match order.iter().position(|(r, _)| *r == page) {
        Some(index) => index,
        None => {
            src.update_dict(page, |d| d.set(b"Type".to_vec(), Object::name("Page")))?;
            order.push((page, fallback_attributes(&order)));
            rebuild(&mut src, &order)?;
            order.len().saturating_sub(1)
        }
    };
    if rename {
        rename_fields(&mut src, page, &format!("P{at}"), name)?;
    }
    let before = (!rename).then(|| crate::import::listed_fields(doc));
    // Renamed copies are fields of their own: a second copy spawned at the same page, whose
    // `P<at>` is taken, gets the first free `P<at>-1`… rather than a name the form already has.
    let conflicts = if rename { crate::import::FieldConflicts::Rename } else { crate::import::FieldConflicts::Merge };
    let copied = crate::import::import_pages_with(doc, &src, &[index], at, conflicts)?.pages;
    if let (Some(before), Some(&copy)) = (before, copied.first()) {
        crate::import::share_fields_with_originals(doc, copy, &before)?;
    }
    Ok(at)
}

/// Show (`hidden` false) or hide template `name`, as JavaScript's `Template.hidden` does. A
/// shown template's page goes at the end of the document and is named in `/Pages`; a hidden
/// one leaves the page tree, page and all, and is named in `/Templates` again. Showing a
/// visible page, or hiding a hidden one, changes nothing.
pub fn set_template_hidden(doc: &mut Document, name: &str, hidden: bool) -> Result<(), OrganizeError> {
    let trees = [b"Templates".as_slice(), b"Pages"];
    let source_index = usize::from(hidden);
    let (from, to) = (trees[source_index], trees[1 - source_index]);
    let mut source = all_entries(doc, from);
    let Some(position) = source.iter().position(|(key, _)| text(key) == name) else {
        return if all_entries(doc, to).iter().any(|(key, _)| text(key) == name) {
            Ok(())
        } else {
            Err(OrganizeError::Invalid(format!("the document has no template named {name}")))
        };
    };
    let entry = source.remove(position);
    let page = entry.1.as_ref().ok_or_else(|| OrganizeError::Invalid(format!("template {name} is not a page")))?;
    let mut order = walk(doc)?;
    let position = order.iter().position(|(reference, _)| *reference == page);
    match (hidden, position) {
        (true, Some(_)) if order.len() == 1 => return Err(OrganizeError::WouldRemoveAllPages),
        (true, None) => return Err(OrganizeError::Invalid(format!("template {name} is not a page of the document"))),
        (false, Some(_)) => return Err(OrganizeError::Invalid(format!("template {name} is already a page of the document"))),
        _ => {}
    }
    let inherited = position.map(|position| order.remove(position).1);
    doc.update_dict(page, |dict| {
        let kind = if hidden {
            if let Some(inherited) = inherited {
                for key in INHERITABLE {
                    if !dict.contains(key)
                        && let Some(value) = inherited.get(key)
                    {
                        dict.set(key.to_vec(), value.clone());
                    }
                }
            }
            dict.remove(b"Parent");
            "Template"
        } else {
            "Page"
        };
        dict.set(b"Type".to_vec(), Object::name(kind));
    })?;
    if !hidden {
        order.push((page, fallback_attributes(&order)));
    }
    rebuild(doc, &order)?;
    let mut target = all_entries(doc, to);
    target.push(entry);
    write_tree(doc, from, source)?;
    write_tree(doc, to, target)
}

/// The page template `name` names, hidden or visible.
fn template_page(doc: &Document, name: &str) -> Result<ObjRef, OrganizeError> {
    for tree in [b"Templates".as_slice(), b"Pages"] {
        if let Some((_, value)) = entries(doc, tree).into_iter().find(|(key, _)| text(key) == name) {
            if let Some(reference) = value.as_ref().filter(|&reference| doc.get(reference).as_dict().is_some()) {
                return Ok(reference);
            }
            break;
        }
    }
    Err(OrganizeError::Invalid(format!("the document has no template named {name}")))
}

/// What a page added to the tree inherits when it has no attributes of its own: those of the
/// first page, so a template written without a media box still has one.
fn fallback_attributes(order: &[(ObjRef, Dict)]) -> Dict {
    order.first().map(|(_, inherited)| inherited.clone()).unwrap_or_default()
}

/// Put the fields of the widgets on `page` under a new field `outer`, holding one named
/// `inner`: JavaScript's renaming of a spawned page's fields (`P1.Name.Field`).
fn rename_fields(doc: &mut Document, page: ObjRef, outer: &str, inner: &str) -> Result<(), OrganizeError> {
    let page = doc.get(page);
    let annots = page.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| doc.resolve(value));
    let mut seen = HashSet::new();
    let tops: Vec<_> = annots
        .as_deref()
        .and_then(Object::as_array)
        .into_iter()
        .flatten()
        .filter_map(Object::as_ref)
        .filter(|&widget| doc.get(widget).as_dict().is_some_and(|dict| dict.name(b"Subtype") == Some(b"Widget")))
        .filter_map(|widget| top_field(doc, widget))
        .filter(|&field| seen.insert(field))
        .collect();
    if tops.is_empty() {
        return Ok(());
    }
    let named = |t: &str| {
        let mut d = Dict::new();
        d.set(b"T".to_vec(), Object::String(PdfString::text(t)));
        d
    };
    let mut middle = named(inner);
    middle.set(b"Kids".to_vec(), Object::Array(tops.iter().map(|r| Object::Ref(*r)).collect()));
    let middle = doc.add(middle);
    let mut top = named(outer);
    top.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(middle)]));
    let top = doc.add(top);
    doc.update_dict(middle, |d| d.set(b"Parent".to_vec(), Object::Ref(top)))?;
    for field in tops {
        doc.update_dict(field, |d| d.set(b"Parent".to_vec(), Object::Ref(middle)))?;
    }
    Ok(())
}

/// The top-level field `widget` belongs to (itself, when it is its own field), following
/// `/Parent` at most [`MAX_FIELD_DEPTH`] levels and never through a node twice.
fn top_field(doc: &Document, widget: ObjRef) -> Option<ObjRef> {
    let mut traversed = [widget; MAX_FIELD_DEPTH];
    let mut current = widget;
    for depth in 0..MAX_FIELD_DEPTH {
        if traversed[..depth].contains(&current) {
            return None;
        }
        traversed[depth] = current;
        let object = doc.get(current);
        if let Some(parent) = object.as_dict()?.reference(b"Parent") {
            current = parent;
        } else {
            return Some(current);
        }
    }
    None
}

/// The (key, value) pairs of the name dictionary's tree `key`, at most [`MAX_NAMES`] (for listing).
fn entries(doc: &Document, key: &[u8]) -> Vec<(Vec<u8>, Object)> {
    collect_entries(doc, key, MAX_NAMES)
}

fn all_entries(doc: &Document, key: &[u8]) -> Vec<(Vec<u8>, Object)> {
    collect_entries(doc, key, usize::MAX)
}

fn collect_entries(doc: &Document, key: &[u8], limit: usize) -> Vec<(Vec<u8>, Object)> {
    let mut output = Vec::new();
    read_entries(doc, key, limit, |key, value| output.push((key.to_vec(), value.clone())));
    output
}

fn read_entries(doc: &Document, key: &[u8], mut remaining: usize, mut visit: impl FnMut(&[u8], &Object)) {
    use std::ops::ControlFlow;
    if let Some(catalog) = doc.root().map(|root| doc.get(root))
        && let Some(names) = catalog.as_dict().and_then(|dict| dict.get(b"Names")).map(|value| doc.resolve(value))
        && let Some(tree) = names.as_dict().and_then(|dict| dict.get(key))
    {
        let _ = crate::import::visit_name_pairs(doc, tree, 0, &mut HashSet::new(), &mut |key, value| {
            if remaining == 0 {
                return ControlFlow::Break(());
            }
            visit(key, value);
            remaining -= 1;
            if remaining == 0 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
    }
}

/// A tree key as text (keys are PDF text strings).
fn text(key: &[u8]) -> String {
    PdfString::literal(key.to_vec()).to_text()
}

/// Write the name dictionary's tree `key` as one sorted leaf holding `entries`, or leave it out
/// when there are none. The dictionary's other trees stay where they are.
fn write_tree(doc: &mut Document, key: &[u8], entries: Vec<(Vec<u8>, Object)>) -> Result<(), OrganizeError> {
    crate::import::set_catalog_name_tree(doc, key, entries, false)
}

#[cfg(test)]
mod tests;
