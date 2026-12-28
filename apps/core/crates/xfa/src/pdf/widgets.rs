//! Ordinary AcroForm widgets belong to the document, not to an XFA layout pass.
use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use super::{MAX_FIELD_DEPTH, MAX_FIELDS_SEARCHED, MAX_KIDS_READ, MAX_PAGES_SEARCHED, NODE_KEY, SOM_KEY};
use crate::XfaError;

// Bound cyclic/shared page trees and repeated long annotation arrays independently of field count.
const MAX_PAGE_NODES: usize = 20_000;
const MAX_ANNOTS_READ: usize = 1 << 20;

pub(super) struct Kept {
    widgets: Vec<(usize, ObjRef)>,
    truncated: bool,
}

/// Classify through /Fields and /Kids, not just the widget dictionary: generated radio and
/// signature widgets may carry their ownership marker only on an ancestor field.
fn ordinary_widgets(doc: &Document, catalog: &Dict) -> (HashSet<u32>, bool) {
    let field_list = catalog.get(b"AcroForm").map(|v| doc.resolve(v)).and_then(|form| form.as_dict()?.get(b"Fields").map(|f| doc.resolve(f)));
    let roots = field_list.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut truncated = roots.len() > MAX_FIELDS_SEARCHED;
    let mut pending = roots.iter().take(MAX_FIELDS_SEARCHED).filter_map(Object::as_ref).map(|r| (r, false, 0)).collect::<Vec<_>>();
    let mut remaining = MAX_KIDS_READ.saturating_sub(roots.len().min(MAX_FIELDS_SEARCHED));
    let mut seen = HashSet::new();
    let mut owned = HashMap::new();
    while let Some((id, generated, depth)) = pending.pop() {
        if !seen.insert((id.num, generated)) {
            continue;
        }
        if seen.len() > MAX_FIELDS_SEARCHED {
            truncated = true;
            break;
        }
        let object = doc.get(id);
        let Some(dict) = object.as_dict() else { continue };
        let generated = generated || dict.contains(SOM_KEY) || dict.contains(NODE_KEY);
        if dict.name(b"Subtype") == Some(b"Widget") {
            *owned.entry(id.num).or_insert(false) |= generated;
        }
        let children = dict.get(b"Kids").map(|v| doc.resolve(v));
        if let Some(kids) = children.as_deref().and_then(Object::as_array) {
            let allowed = if depth >= MAX_FIELD_DEPTH { 0 } else { remaining.min(MAX_FIELDS_SEARCHED.saturating_sub(pending.len())) };
            let read = kids.len().min(allowed);
            truncated |= read < kids.len();
            remaining -= read;
            pending.extend(kids[..read].iter().filter_map(Object::as_ref).map(|r| (r, generated, depth + 1)));
        }
    }
    (owned.into_iter().filter_map(|(id, generated)| (!generated).then_some(id)).collect(), truncated)
}

pub(super) fn capture(doc: &Document, catalog: &Dict, pages: ObjRef) -> Kept {
    let (mut missing, truncated) = ordinary_widgets(doc, catalog);
    let mut kept = Kept { widgets: Vec::new(), truncated };
    if missing.is_empty() {
        return kept;
    }
    let mut pending = vec![(pages, 0)];
    let mut seen = HashSet::new();
    let mut page_index = 0;
    let mut budget = MAX_ANNOTS_READ;
    while let Some((id, level)) = pending.pop() {
        if !seen.insert(id.num) {
            continue;
        }
        if seen.len() > MAX_PAGE_NODES || page_index >= MAX_PAGES_SEARCHED {
            kept.truncated = true;
            break;
        }
        let object = doc.get(id);
        let Some(dict) = object.as_dict() else { continue };
        let leaf = dict.name(b"Type") == Some(b"Page");
        let key = if leaf { b"Annots".as_slice() } else { b"Kids" };
        let entries = dict.get(key).map(|v| doc.resolve(v));
        let list = entries.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default();
        if leaf {
            let read = budget.min(list.len());
            budget -= read;
            kept.truncated |= read < list.len();
            kept.widgets.extend(list[..read].iter().filter_map(Object::as_ref).filter(|r| missing.remove(&r.num)).map(|r| (page_index, r)));
            page_index += 1;
        } else {
            let room = MAX_PAGE_NODES.saturating_sub(seen.len() + pending.len());
            if list.len() > room || level >= MAX_FIELD_DEPTH && !list.is_empty() {
                kept.truncated = true;
                break;
            }
            pending.extend(list.iter().rev().filter_map(Object::as_ref).map(|r| (r, level + 1)));
        }
    }
    kept
}

impl Kept {
    pub(super) fn restore(self, doc: &mut Document, pages: &[Object], warnings: &mut Vec<String>) -> Result<(), XfaError> {
        if self.truncated {
            warnings.push("The ordinary form widget scan reached its safety limit; some widgets may not have been carried to the new pages.".into());
        }
        if self.widgets.is_empty() {
            return Ok(());
        }
        let last = pages.len().checked_sub(1).ok_or_else(|| XfaError::Malformed("cannot carry form widgets to an empty layout".into()))?;
        let mut moved = 0usize;
        // capture yields widgets in page order. Consecutive widgets can share a
        // single annotation-array update, including those folded onto the final page.
        for group in self.widgets.chunk_by(|a, b| a.0.min(last) == b.0.min(last)) {
            moved += group.iter().filter(|(index, _)| *index > last).count();
            let Some(page) = pages[group[0].0.min(last)].as_ref() else { continue };
            let object = doc.get(page);
            let mut annotations =
                object.as_dict().and_then(|d| d.get(b"Annots")).and_then(|v| doc.resolve(v).as_array().cloned()).unwrap_or_default();
            annotations.reserve(group.len());
            for &(_, field) in group {
                doc.update_dict(field, |d| d.set(b"P".to_vec(), Object::Ref(page)))?;
                annotations.push(Object::Ref(field));
            }
            doc.update_dict(page, |d| d.set(b"Annots".to_vec(), Object::Array(annotations)))?;
        }
        if moved > 0 {
            warnings.push(format!("Moved {moved} ordinary form widget(s) from removed pages to the last page."));
        }
        Ok(())
    }
}
