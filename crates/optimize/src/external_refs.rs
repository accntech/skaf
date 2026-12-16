//! Remove document-opening actions from link annotations and bookmarks.

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::OptimizeError;

const MAX_DEPTH: usize = 512;
const MAX_STEPS: usize = 100_000;
const MAX_OUTLINE: usize = 100_000;

struct Limit {
    remaining: usize,
    owner: ObjRef,
}

impl Limit {
    fn for_owner(owner: ObjRef) -> Self {
        Self { owner, remaining: MAX_STEPS }
    }

    fn consume(&mut self) -> Result<(), OptimizeError> {
        self.remaining = self.remaining.checked_sub(1).ok_or(OptimizeError::ExternalRefLimit(self.owner))?;
        Ok(())
    }
}

fn opens_document(doc: &Document, action: &Dict) -> bool {
    let subtype = action.get(b"S").map(|v| doc.resolve(v));
    match subtype.as_deref().and_then(Object::as_name) {
        Some(b"GoToR" | b"GoToE" | b"Launch" | b"ImportData") => true,
        Some(b"Thread") => action.get(b"F").is_some_and(|f| !matches!(*doc.resolve(f), Object::Null)),
        _ => false,
    }
}

fn scan_chain(doc: &Document, first: &Object, budget: &mut Limit, mut reference: impl FnMut(ObjRef)) -> Result<bool, OptimizeError> {
    let mut stack = vec![first];
    let mut opens = false;
    while let Some(value) = stack.pop() {
        budget.consume()?;
        match value {
            Object::Ref(id) => reference(*id),
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => {
                opens |= opens_document(doc, dict);
                stack.extend(dict.get(b"Next"));
            }
            _ => {}
        }
    }
    Ok(opens)
}

struct Reachability {
    affected: HashSet<ObjRef>,
    direct: bool,
}

impl Reachability {
    fn read(doc: &Document, action: &Object, budget: &mut Limit) -> Result<Self, OptimizeError> {
        let mut agenda = Vec::new();
        let mut seen = HashSet::new();
        let direct = scan_chain(doc, action, budget, |id| {
            if seen.insert(id) {
                agenda.push(id);
            }
        })?;
        let mut callers: HashMap<ObjRef, Vec<ObjRef>> = HashMap::new();
        let mut opening = Vec::new();
        while let Some(id) = agenda.pop() {
            if scan_chain(doc, &doc.get(id), budget, |callee| {
                callers.entry(callee).or_default().push(id);
                if seen.insert(callee) {
                    agenda.push(callee);
                }
            })? {
                opening.push(id);
            }
        }
        let mut affected = HashSet::new();
        while let Some(id) = opening.pop() {
            if affected.insert(id)
                && let Some(incoming) = callers.remove(&id)
            {
                opening.extend(incoming);
            }
        }
        Ok(Self { affected, direct })
    }
}

struct Rewrite {
    reach: Reachability,
    budget: Limit,
    ancestors: HashSet<ObjRef>,
}

impl Rewrite {
    /// Append replacement actions to `result`. Return false if the input itself is unchanged.
    fn replace(&mut self, doc: &mut Document, value: &Object, depth: usize, result: &mut Vec<Object>) -> Result<bool, OptimizeError> {
        self.budget.consume()?;
        if depth > MAX_DEPTH {
            let mut affected = false;
            let opens = scan_chain(doc, value, &mut self.budget, |id| affected |= self.reach.affected.contains(&id))?;
            return Ok(opens || affected);
        }
        match value {
            Object::Ref(id) if self.reach.affected.contains(id) => {
                if !self.ancestors.insert(*id) {
                    return Ok(true);
                }
                let at = result.len();
                let changed = self.replace(doc, &doc.get(*id), depth + 1, result)?;
                self.ancestors.remove(id);
                if changed && result.len() == at + 1 && matches!(result[at], Object::Dict(_)) {
                    let isolated = std::mem::replace(&mut result[at], Object::Null);
                    result[at] = Object::Ref(doc.add(isolated));
                }
                Ok(changed)
            }
            Object::Array(items) => {
                let at = result.len();
                let mut first_change = None;
                for (i, item) in items.iter().enumerate() {
                    if self.replace(doc, item, depth + 1, result)? {
                        if first_change.is_none() {
                            first_change = Some(i);
                        }
                    } else if first_change.is_some() {
                        result.push(item.clone());
                    }
                }
                if let Some(i) = first_change {
                    result.splice(at..at, items[..i].iter().cloned());
                }
                Ok(first_change.is_some())
            }
            Object::Dict(dict) => {
                let before = result.len();
                let next = dict.get(b"Next");
                let changed = if let Some(next) = next { self.replace(doc, next, depth + 1, result)? } else { false };
                if opens_document(doc, dict) {
                    if !changed && let Some(next) = next {
                        append_next(doc, next, result);
                    }
                    return Ok(true);
                }
                if changed {
                    let mut updated = dict.clone();
                    write_next(doc, &mut updated, result.split_off(before));
                    result.push(Object::Dict(updated));
                }
                Ok(changed)
            }
            _ => Ok(false),
        }
    }
}

fn append_next(doc: &Document, value: &Object, actions: &mut Vec<Object>) {
    match doc.resolve(value).as_ref() {
        Object::Array(items) => actions.extend(items.iter().cloned()),
        Object::Dict(_) => actions.push(value.clone()),
        _ => {}
    }
}

fn write_next(doc: &mut Document, action: &mut Dict, mut actions: Vec<Object>) {
    let value = match actions.len() {
        0 | 1 => match actions.pop() {
            Some(only) => only,
            None => {
                action.remove(b"Next");
                return;
            }
        },
        _ => Object::Array(
            actions
                .into_iter()
                .map(|item| match item {
                    Object::Array(_) | Object::Dict(_) => Object::Ref(doc.add(item)),
                    other => other,
                })
                .collect(),
        ),
    };
    action.set(b"Next".to_vec(), value);
}

enum ActionEdit {
    Keep,
    Remove,
    Replace(Object),
}

fn edit_action(doc: &mut Document, action: &Object, owner: ObjRef) -> Result<ActionEdit, OptimizeError> {
    let reach = Reachability::read(doc, action, &mut Limit::for_owner(owner))?;
    if !reach.direct && reach.affected.is_empty() {
        return Ok(ActionEdit::Keep);
    }
    let mut rewrite = Rewrite { reach, budget: Limit::for_owner(owner), ancestors: HashSet::new() };
    let mut actions = Vec::new();
    if !rewrite.replace(doc, action, 0, &mut actions)? {
        return Ok(ActionEdit::Keep);
    }
    let mut actions = actions.into_iter().skip_while(|o| doc.resolve(o).as_dict().is_none());
    let Some(head) = actions.next() else { return Ok(ActionEdit::Remove) };
    let rest: Vec<_> = actions.collect();
    if rest.is_empty() {
        return Ok(ActionEdit::Replace(head));
    }
    let mut carrier = doc.resolve(&head).as_dict().cloned().unwrap_or_default();
    let mut next = Vec::new();
    if let Some(existing) = carrier.get(b"Next") {
        append_next(doc, existing, &mut next);
    }
    next.extend(rest);
    write_next(doc, &mut carrier, next);
    Ok(ActionEdit::Replace(Object::Ref(doc.add(Object::Dict(carrier)))))
}

fn update_action(dict: &mut Dict, action: ActionEdit) -> bool {
    match action {
        ActionEdit::Keep => false,
        ActionEdit::Remove => {
            dict.remove(b"A");
            true
        }
        ActionEdit::Replace(value) => {
            dict.set(b"A".to_vec(), value);
            true
        }
    }
}

fn edit_dictionary(doc: &mut Document, dict: &Dict, owner: ObjRef) -> Result<ActionEdit, OptimizeError> {
    match dict.get(b"A") {
        Some(action) => edit_action(doc, action, owner),
        None => Ok(ActionEdit::Keep),
    }
}

fn terminal(doc: &Document, value: &Object) -> Option<ObjRef> {
    let mut id = value.as_ref()?;
    for _ in 0..=32 {
        if let Object::Ref(next) = *doc.get(id) {
            id = next;
        } else {
            return Some(id);
        }
    }
    None
}

struct Bookmarks {
    pending: Vec<ObjRef>,
    remaining: usize,
    edits: usize,
}

impl Bookmarks {
    fn revise(&mut self, doc: &mut Document, dict: &Dict, owner: ObjRef, depth: usize, is_root: bool) -> Result<Option<Dict>, OptimizeError> {
        let mut output = None;
        if !is_root {
            self.remaining = self.remaining.checked_sub(1).ok_or(OptimizeError::ExternalRefLimit(owner))?;
            let action = edit_dictionary(doc, dict, owner)?;
            if !matches!(&action, ActionEdit::Keep) {
                update_action(output.insert(dict.clone()), action);
                self.edits += 1;
            }
        }
        for key in if is_root { [None, Some(b"First".as_slice())] } else { [Some(b"Next".as_slice()), Some(b"First")] }.into_iter().flatten() {
            match dict.get(key) {
                Some(Object::Ref(id)) => self.pending.push(*id),
                Some(Object::Dict(child)) if depth < MAX_DEPTH => {
                    if let Some(output_child) = self.revise(doc, child, owner, depth + 1, false)? {
                        output.get_or_insert_with(|| dict.clone()).set(key.to_vec(), Object::Dict(output_child));
                    }
                }
                Some(Object::Dict(_)) => return Err(OptimizeError::ExternalRefLimit(owner)),
                _ => {}
            }
        }
        Ok(output)
    }
}

fn discard_bookmarks(doc: &mut Document) -> Result<usize, OptimizeError> {
    let Some(root) = doc.root().and_then(|id| terminal(doc, &Object::Ref(id))) else { return Ok(0) };
    let catalog = doc.get(root);
    let mut walk = Bookmarks { pending: Vec::new(), remaining: MAX_OUTLINE, edits: 0 };
    let mut seen = HashSet::new();
    match catalog.as_dict().and_then(|d| d.get(b"Outlines")) {
        Some(Object::Dict(outline)) => {
            if let Some(replacement) = walk.revise(doc, outline, root, 0, true)? {
                doc.update_dict(root, |d| d.set(b"Outlines".to_vec(), Object::Dict(replacement)))?;
            }
        }
        Some(value @ Object::Ref(_)) => {
            if let Some(id) = terminal(doc, value) {
                seen.insert(id);
                if let Some(outline) = doc.get(id).as_dict()
                    && let Some(replacement) = walk.revise(doc, outline, id, 0, true)?
                {
                    doc.set(id, Object::Dict(replacement));
                }
            }
        }
        _ => {}
    }
    while let Some(queued) = walk.pending.pop() {
        if let Some(id) = terminal(doc, &Object::Ref(queued))
            && seen.insert(id)
            && let Some(dict) = doc.get(id).as_dict()
            && let Some(replacement) = walk.revise(doc, dict, id, 0, false)?
        {
            doc.set(id, Object::Dict(replacement));
        }
    }
    Ok(walk.edits)
}

pub(crate) fn discard(doc: &mut Document, pages: &[ObjRef]) -> Result<(usize, usize), OptimizeError> {
    let mut removed = HashSet::new();
    let mut links = 0;
    for &page in pages {
        let Some(id) = terminal(doc, &Object::Ref(page)) else { continue };
        let existing = doc.get(id);
        let Some(list) = existing.as_dict().and_then(|d| d.get(b"Annots")).map(|value| doc.resolve(value)) else { continue };
        let Some(items) = list.as_array() else { continue };
        let mut result = Vec::with_capacity(items.len());
        let mut changed = false;
        for item in items {
            let owner = terminal(doc, item);
            if owner.is_some_and(|r| removed.contains(&r)) {
                changed = true;
                continue;
            }
            let resolved = doc.resolve(item);
            let Some(dict) = resolved.as_dict() else {
                result.push(item.clone());
                continue;
            };
            let is_link = dict.get(b"Subtype").is_some_and(|subtype| doc.resolve(subtype).as_name() == Some(b"Link"));
            let edit = if is_link { edit_dictionary(doc, dict, owner.unwrap_or(id))? } else { ActionEdit::Keep };
            if matches!(edit, ActionEdit::Keep) {
                result.push(item.clone());
                continue;
            }
            links += 1;
            let mut update = dict.clone();
            update_action(&mut update, edit);
            let omit = !update.contains(b"Dest") && !update.contains(b"A");
            if let Some(owner) = owner {
                doc.set(owner, Object::Dict(update));
                if omit {
                    changed = true;
                    removed.insert(owner);
                } else {
                    result.push(item.clone());
                }
            } else {
                changed = true;
                if !omit {
                    result.push(Object::Dict(update));
                }
            }
        }
        if changed {
            doc.update_dict(id, |d| d.set(b"Annots".to_vec(), Object::Array(result)))?;
        }
    }
    Ok((links, discard_bookmarks(doc)?))
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{Dict, Document, Object};

    use super::discard;

    #[test]
    fn discard_resolves_chained_indirect_references_for_bookmarks_and_page_annots() -> Result<(), Box<dyn std::error::Error>> {
        let mut doc = Document::new_empty();
        let root_ref = doc.root().ok_or("empty document has no Root")?;

        let mut ext_action = Dict::new();
        ext_action.set(b"S".to_vec(), Object::name("GoToR"));

        let mut link_dict = Dict::new();
        link_dict.set(b"Subtype".to_vec(), Object::name("Link"));
        link_dict.set(b"A".to_vec(), Object::Dict(ext_action.clone()));
        let link_obj = doc.add(Object::Dict(link_dict));
        let link_alias_1 = doc.add(Object::Ref(link_obj));
        let link_alias_2 = doc.add(Object::Ref(link_alias_1));

        let mut page_dict = Dict::new();
        page_dict.set(b"Type".to_vec(), Object::name("Page"));
        page_dict.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(link_alias_1), Object::Ref(link_alias_2)]));
        let page_obj = doc.add(Object::Dict(page_dict));
        let page_alias = doc.add(Object::Ref(page_obj));

        let mut bm_next = Dict::new();
        bm_next.set(b"A".to_vec(), Object::Dict(ext_action.clone()));
        let bm_next_obj = doc.add(Object::Dict(bm_next));
        let bm_next_alias = doc.add(Object::Ref(bm_next_obj));

        let mut bm_first = Dict::new();
        bm_first.set(b"A".to_vec(), Object::Dict(ext_action));
        bm_first.set(b"Next".to_vec(), Object::Ref(bm_next_alias));
        let bm_first_obj = doc.add(Object::Dict(bm_first));
        let bm_first_alias = doc.add(Object::Ref(bm_first_obj));

        let mut outlines = Dict::new();
        outlines.set(b"First".to_vec(), Object::Ref(bm_first_alias));
        let outlines_obj = doc.add(Object::Dict(outlines));
        let outlines_alias = doc.add(Object::Ref(outlines_obj));

        let mut catalog = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        catalog.set(b"Outlines".to_vec(), Object::Ref(outlines_alias));
        let real_catalog = doc.add(Object::Dict(catalog));
        doc.set(root_ref, Object::Ref(real_catalog));

        let (links, bookmarks) = discard(&mut doc, &[page_alias])?;
        assert_eq!((links, bookmarks), (1, 2));
        assert_eq!(doc.get(link_obj).as_dict().and_then(|d| d.get(b"A")), None);
        assert_eq!(doc.get(page_obj).as_dict().and_then(|d| d.get(b"Annots")), Some(&Object::Array(Vec::new())));
        assert_eq!(doc.get(bm_first_obj).as_dict().and_then(|d| d.get(b"A")), None);
        assert_eq!(doc.get(bm_next_obj).as_dict().and_then(|d| d.get(b"A")), None);
        Ok(())
    }
}
