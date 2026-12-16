//! Remove form actions and preserve the order of their remaining successors.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::OptimizeError;

const ENTRY_KEYS: [&[u8]; 3] = [b"A", b"OpenAction", b"Next"];
const MAX_DEPTH: usize = 64;
const MAX_STEPS: usize = 100_000;
const MAX_TOTAL_STEPS: usize = 1_000_000;
const MAX_REF_HOPS: usize = 32;

fn resolve_target(doc: &Document, mut id: ObjRef) -> Option<(ObjRef, Arc<Object>)> {
    for hops in 0..=MAX_REF_HOPS {
        let value = doc.get(id);
        match *value {
            Object::Ref(next) if hops < MAX_REF_HOPS => id = next,
            Object::Ref(_) => return None,
            _ => return Some((id, value)),
        }
    }
    None
}

fn target_ref(doc: &Document, value: &Object) -> Option<ObjRef> {
    resolve_target(doc, value.as_ref()?).map(|(id, _)| id)
}

fn is_form_action(doc: &Document, dict: &Dict) -> bool {
    let kind = dict.get(b"S").map(|value| doc.resolve(value));
    matches!(kind.as_deref().and_then(Object::as_name), Some(b"SubmitForm" | b"ImportData" | b"ResetForm"))
}

#[derive(Default)]
struct Inventory {
    direct: usize,
    actions: HashSet<ObjRef>,
    containers: HashSet<ObjRef>,
}

impl Inventory {
    fn inspect(&mut self, doc: &Document, root: &Object) {
        let mut values = vec![(0, root)];
        while let Some((depth, value)) = values.pop() {
            if depth > MAX_DEPTH {
                continue;
            }
            match value {
                Object::Array(items) => values.extend(items.iter().rev().map(|item| (depth + 1, item))),
                Object::Dict(dict) => {
                    for key in ENTRY_KEYS {
                        if let Some(item) = dict.get(key) {
                            self.count_entry(doc, item, depth);
                        }
                    }
                    if let Some(aa) = dict.get(b"AA") {
                        let resolved = doc.resolve(aa);
                        if let Some(triggers) = resolved.as_dict()
                            && (aa.as_ref().is_none() || target_ref(doc, aa).is_some_and(|id| self.containers.insert(id)))
                        {
                            for (_, entry) in triggers.iter() {
                                self.count_entry(doc, entry, depth);
                            }
                        }
                    }
                    values.extend(dict.iter().map(|(_, item)| (depth + 1, item)).collect::<Vec<_>>().into_iter().rev());
                }
                _ => {}
            }
        }
    }

    fn count_entry(&mut self, doc: &Document, input: &Object, depth: usize) {
        // Visit one alias-resolved array at most once, even if multiple triggers run it.
        let mut entries = vec![(depth, input)];
        while let Some((depth, entry)) = entries.pop() {
            if depth > MAX_DEPTH {
                continue;
            }
            match entry {
                Object::Dict(action) if is_form_action(doc, action) => self.direct += 1,
                Object::Array(items) => entries.extend(items.iter().rev().map(|item| (depth + 1, item))),
                Object::Ref(start) => {
                    if let Some((id, target)) = resolve_target(doc, *start) {
                        if target.as_dict().is_some_and(|action| is_form_action(doc, action)) {
                            self.actions.insert(id);
                        } else if let Some(items) = target.as_array()
                            && self.containers.insert(id)
                        {
                            for item in items {
                                self.count_entry(doc, item, depth + 1);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

pub(crate) fn discard(doc: &mut Document) -> Result<usize, OptimizeError> {
    let ids: Vec<_> = doc.object_numbers().into_iter().map(|num| ObjRef { num, generation: doc.generation(num) }).collect();
    let mut count = Inventory::default();
    for &id in &ids {
        count.inspect(doc, &doc.get(id));
    }
    let mut remaining = MAX_TOTAL_STEPS;
    for id in ids {
        let current = doc.get(id);
        let limit = remaining.min(MAX_STEPS);
        let mut operation = Cleanup { owner: id, steps: limit, writes: HashMap::new() };
        if let Some(cleaned) = operation.rebuild(doc, &current, 0)? {
            doc.set(id, cleaned);
        }
        remaining -= limit - operation.steps;
        for (target, replacement) in operation.writes {
            doc.set(target, replacement);
        }
    }
    Ok(count.direct + count.actions.len())
}

struct Cleanup {
    owner: ObjRef,
    steps: usize,
    writes: HashMap<ObjRef, Object>,
}

impl Cleanup {
    fn spend(&mut self, depth: usize) -> Result<(), OptimizeError> {
        if depth > MAX_DEPTH || self.steps == 0 {
            return Err(OptimizeError::ActionLimit(self.owner));
        }
        self.steps -= 1;
        Ok(())
    }

    fn rebuild(&mut self, doc: &Document, current: &Object, depth: usize) -> Result<Option<Object>, OptimizeError> {
        if depth > MAX_DEPTH {
            if deep_action_exists(doc, current) {
                return Err(OptimizeError::ActionLimit(self.owner));
            }
            return Ok(None);
        }
        match current {
            Object::Dict(dict) => self.rebuild_dict(doc, dict, depth).map(|changed| changed.map(Object::Dict)),
            Object::Array(items) => {
                let mut replaced = None;
                for (i, value) in items.iter().enumerate() {
                    if let Some(updated) = self.rebuild(doc, value, depth + 1)? {
                        replaced.get_or_insert_with(|| items.clone())[i] = updated;
                    }
                }
                Ok(replaced.map(Object::Array))
            }
            _ => Ok(None),
        }
    }

    fn rebuild_dict(&mut self, doc: &Document, original: &Dict, depth: usize) -> Result<Option<Dict>, OptimizeError> {
        let mut edited = None;
        for key in ENTRY_KEYS {
            let Some(value) = original.get(key) else { continue };
            let Some(mut remaining) = self.clean_entry(doc, value)? else { continue };
            let shared = target_ref(doc, value);
            let next = if key != b"Next" || shared.is_some_and(|id| doc.get(id).as_dict().is_some()) {
                head_action(doc, remaining)
            } else {
                match remaining.len() {
                    0 => None,
                    1 => remaining.pop(),
                    _ => Some(Object::Array(remaining)),
                }
            };
            self.store(doc, edited.get_or_insert_with(|| original.clone()), key, shared, next, depth)?;
        }
        if let Some(aa) = original.get(b"AA") {
            let resolved = doc.resolve(aa);
            if let Some(triggers) = resolved.as_dict() {
                let mut revised = None;
                for (key, value) in triggers.iter() {
                    if let Some(remaining) = self.clean_entry(doc, value)? {
                        let dict = revised.get_or_insert_with(|| triggers.clone());
                        if let Some(action) = head_action(doc, remaining) {
                            dict.set(key.clone(), action);
                        } else {
                            dict.remove(key);
                        }
                    }
                }
                if let Some(revised) = revised {
                    self.store(
                        doc,
                        edited.get_or_insert_with(|| original.clone()),
                        b"AA",
                        target_ref(doc, aa),
                        (!revised.is_empty()).then_some(Object::Dict(revised)),
                        depth,
                    )?;
                }
            }
        }
        let basis = edited.as_ref().unwrap_or(original);
        let mut children = Vec::new();
        for (key, value) in basis.iter() {
            if let Some(child) = self.rebuild(doc, value, depth + 1)? {
                children.push((key.clone(), child));
            }
        }
        if !children.is_empty() {
            let dict = edited.get_or_insert_with(|| original.clone());
            for (key, value) in children {
                dict.set(key, value);
            }
        }
        Ok(edited)
    }

    fn store(
        &mut self,
        doc: &Document,
        dict: &mut Dict,
        key: &[u8],
        target: Option<ObjRef>,
        new: Option<Object>,
        depth: usize,
    ) -> Result<(), OptimizeError> {
        let Some(value) = new else {
            dict.remove(key);
            return Ok(());
        };
        if let Some(id) = target {
            if self.writes.contains_key(&id) {
                return Ok(());
            }
            if id != self.owner && !matches!(value, Object::Ref(_)) {
                self.writes.insert(id, Object::Null);
                let updated = self.rebuild(doc, &value, depth + 1)?.unwrap_or(value);
                self.writes.insert(id, updated);
                return Ok(());
            }
        }
        dict.set(key.to_vec(), value);
        Ok(())
    }

    fn clean_entry(&mut self, doc: &Document, source: &Object) -> Result<Option<Vec<Object>>, OptimizeError> {
        let mut chain = Chain::default();
        let mut remaining = Vec::new();
        if !chain.filter(self, doc, source, 0, &mut remaining)? {
            return Ok(None);
        }
        if chain.array_loop && contains_listed_action(self, doc, &remaining)? {
            return Err(OptimizeError::ActionLimit(self.owner));
        }
        Ok(Some(remaining))
    }
}

#[derive(Default)]
struct Chain {
    path: HashSet<ObjRef>,
    array_loop: bool,
}

impl Chain {
    fn filter(
        &mut self,
        budget: &mut Cleanup,
        doc: &Document,
        original: &Object,
        depth: usize,
        remaining: &mut Vec<Object>,
    ) -> Result<bool, OptimizeError> {
        budget.spend(depth)?;
        let resolution = original.as_ref().and_then(|id| resolve_target(doc, id));
        let shared = resolution.as_ref().map(|(id, _)| *id);
        let value = resolution.as_ref().map_or(original, |(_, value)| value.as_ref());
        let discard = value.as_dict().is_some_and(|dict| is_form_action(doc, dict));
        let array = value.as_array();
        if !discard && array.is_none() {
            return Ok(false);
        }
        if let Some(id) = shared
            && !self.path.insert(id)
        {
            self.array_loop |= array.is_some();
            return Ok(discard);
        }
        let changed = if let Some(items) = array {
            let mut cut = None;
            let start = remaining.len();
            for (i, value) in items.iter().enumerate() {
                if self.filter(budget, doc, value, depth + 1, remaining)? {
                    if cut.is_none() {
                        cut = Some(i);
                    }
                } else if cut.is_some() {
                    remaining.push(value.clone());
                }
            }
            if let Some(i) = cut {
                remaining.splice(start..start, items[..i].iter().cloned());
            }
            cut.is_some()
        } else {
            if let Some(next) = value.as_dict().and_then(|dict| dict.get(b"Next"))
                && !self.filter(budget, doc, next, depth + 1, remaining)?
            {
                append_head_actions(doc, next, remaining);
            }
            true
        };
        if let Some(id) = shared {
            self.path.remove(&id);
        }
        Ok(changed)
    }
}

fn contains_listed_action(budget: &mut Cleanup, doc: &Document, items: &[Object]) -> Result<bool, OptimizeError> {
    let mut arrays = Vec::new();
    let mut seen = HashSet::new();
    if inspect_list(budget, doc, items, &mut arrays, &mut seen)? {
        return Ok(true);
    }
    while let Some(target) = arrays.pop() {
        if let Some(array) = target.as_array()
            && inspect_list(budget, doc, array, &mut arrays, &mut seen)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn inspect_list(
    budget: &mut Cleanup,
    doc: &Document,
    items: &[Object],
    arrays: &mut Vec<Arc<Object>>,
    seen: &mut HashSet<ObjRef>,
) -> Result<bool, OptimizeError> {
    let mut direct: Vec<_> = items.iter().collect();
    while let Some(entry) = direct.pop() {
        budget.spend(0)?;
        match entry {
            Object::Array(array) => direct.extend(array),
            Object::Dict(dict) if is_form_action(doc, dict) => return Ok(true),
            Object::Ref(id) => {
                if let Some((id, target)) = resolve_target(doc, *id) {
                    if target.as_dict().is_some_and(|dict| is_form_action(doc, dict)) {
                        return Ok(true);
                    }
                    if target.as_array().is_some() && seen.insert(id) {
                        arrays.push(target);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

fn deep_action_exists(doc: &Document, start: &Object) -> bool {
    let action = |value: &Object| doc.resolve(value).as_dict().is_some_and(|dict| is_form_action(doc, dict));
    let mut pending = vec![start];
    while let Some(value) = pending.pop() {
        match value {
            Object::Array(items) => pending.extend(items),
            Object::Dict(dict) => {
                if is_form_action(doc, dict) {
                    return true;
                }
                for key in ENTRY_KEYS {
                    let Some(entry) = dict.get(key) else { continue };
                    let direct = entry.as_array();
                    for candidate in direct.map_or(std::slice::from_ref(entry), Vec::as_slice) {
                        if let Some((_, target)) = candidate.as_ref().and_then(|id| resolve_target(doc, id))
                            && (target.as_dict().is_some_and(|dict| is_form_action(doc, dict))
                                || target.as_array().is_some_and(|entries| entries.iter().any(action)))
                        {
                            return true;
                        }
                    }
                }
                if let Some(aa) = dict.get(b"AA")
                    && let Some(triggers) = doc.resolve(aa).as_dict()
                    && triggers.iter().any(|(_, value)| action(value))
                {
                    return true;
                }
                pending.extend(dict.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    false
}

fn append_head_actions(doc: &Document, value: &Object, result: &mut Vec<Object>) {
    let resolved = doc.resolve(value);
    match resolved.as_array() {
        Some(items) => result.extend(items.iter().cloned()),
        None => result.push(value.clone()),
    }
}

fn head_action(doc: &Document, actions: Vec<Object>) -> Option<Object> {
    let mut pending = actions.into_iter();
    while let Some(action) = pending.next() {
        if pending.len() == 0 {
            return Some(action);
        }
        let resolved = doc.resolve(&action);
        if let Some(head) = resolved.as_dict() {
            let mut successor = Vec::new();
            if let Some(next) = head.get(b"Next") {
                append_head_actions(doc, next, &mut successor);
            }
            successor.extend(pending);
            let mut head = head.clone();
            head.set(b"Next".to_vec(), Object::Array(successor));
            return Some(Object::Dict(head));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj_ref(num: u32) -> ObjRef {
        ObjRef { num, generation: 0 }
    }

    fn dict(entries: &[(&[u8], Object)]) -> Object {
        let mut d = Dict::new();
        for (k, v) in entries {
            d.set(k.to_vec(), v.clone());
        }
        Object::Dict(d)
    }

    #[test]
    fn chained_indirect_refs_count_and_clean_actions() -> Result<(), Box<dyn std::error::Error>> {
        let mut doc = Document::new_empty();
        // 1 0 obj: widget whose /A points through 4 0 R -> 5 0 R to a /SubmitForm action,
        // and whose /AA points through 6 0 R -> 7 0 R to a trigger dictionary with 8 0 R -> 9 0 R (/ResetForm).
        doc.set(obj_ref(1), dict(&[(b"Type", Object::Name(b"Annot".to_vec())), (b"A", Object::Ref(obj_ref(4))), (b"AA", Object::Ref(obj_ref(6)))]));
        // 2 0 obj: second widget sharing 5 0 R directly via 1-hop ref; 5 0 R must still be counted once.
        doc.set(obj_ref(2), dict(&[(b"A", Object::Ref(obj_ref(5)))]));
        doc.set(obj_ref(4), Object::Ref(obj_ref(5)));
        doc.set(
            obj_ref(5),
            dict(&[
                (b"S", Object::Name(b"SubmitForm".to_vec())),
                (b"Next", dict(&[(b"S", Object::Name(b"URI".to_vec())), (b"URI", Object::Name(b"https://example.com".to_vec()))])),
            ]),
        );
        doc.set(obj_ref(6), Object::Ref(obj_ref(7)));
        doc.set(obj_ref(7), dict(&[(b"U", Object::Ref(obj_ref(8)))]));
        doc.set(obj_ref(8), Object::Ref(obj_ref(9)));
        doc.set(obj_ref(9), dict(&[(b"S", Object::Name(b"ResetForm".to_vec()))]));

        // Also test a standalone 2-hop /Next array 10 0 R -> 11 0 R -> [ << /S /ImportData >> ].
        doc.set(obj_ref(3), dict(&[(b"A", dict(&[(b"S", Object::Name(b"URI".to_vec())), (b"Next", Object::Ref(obj_ref(10)))]))]));
        doc.set(obj_ref(10), Object::Ref(obj_ref(11)));
        doc.set(obj_ref(11), Object::Array(vec![dict(&[(b"S", Object::Name(b"ImportData".to_vec()))])]));

        let removed = discard(&mut doc)?;
        assert_eq!(removed, 3);

        // 1 0 R's /A (via 4 0 R -> 5 0 R) now resolves to the surviving /URI action.
        let w1 = doc.get(obj_ref(1));
        let w1_dict = w1.as_dict().ok_or("widget 1 dict")?;
        let a_ref = w1_dict.get(b"A").ok_or("widget 1 /A should remain")?;
        let resolved_a = doc.resolve(a_ref);
        assert_eq!(resolved_a.as_dict().and_then(|d| d.name(b"S")), Some(b"URI".as_slice()));
        assert!(w1_dict.get(b"AA").is_none());

        // A 32-alias-hop chain (33 doc.get calls, matching Document::resolve) resolves and is counted.
        let mut hop_doc = Document::new_empty();
        let target = hop_doc.add(dict(&[(b"S", Object::Name(b"SubmitForm".to_vec()))]));
        let mut head = target;
        for _ in 0..MAX_REF_HOPS {
            head = hop_doc.add(Object::Ref(head));
        }
        assert_eq!(target_ref(&hop_doc, &Object::Ref(head)), Some(target));
        hop_doc.set(obj_ref(1), dict(&[(b"A", Object::Ref(head))]));
        assert_eq!(discard(&mut hop_doc)?, 1);
        Ok(())
    }

    #[test]
    fn chained_indirect_refs_enforce_depth_and_loop_limits() -> Result<(), Box<dyn std::error::Error>> {
        // 1. 2-hop reference to a form action past MAX_DEPTH must fail with ActionLimit.
        let mut deep_doc = Document::new_empty();
        let mut nested = dict(&[(b"A", Object::Ref(obj_ref(2)))]);
        for _ in 0..=MAX_DEPTH {
            nested = Object::Array(vec![nested]);
        }
        deep_doc.set(obj_ref(1), nested);
        deep_doc.set(obj_ref(2), Object::Ref(obj_ref(3)));
        deep_doc.set(obj_ref(3), dict(&[(b"S", Object::Name(b"SubmitForm".to_vec()))]));
        assert!(matches!(discard(&mut deep_doc), Err(OptimizeError::ActionLimit(r)) if r == obj_ref(1)));

        // 2. Self-referential /Next array looping via 2-hop reference while still reaching a form action.
        let mut loop_doc = Document::new_empty();
        loop_doc.set(obj_ref(1), dict(&[(b"A", dict(&[(b"S", Object::Name(b"URI".to_vec())), (b"Next", Object::Ref(obj_ref(5)))]))]));
        loop_doc.set(obj_ref(4), Object::Ref(obj_ref(5)));
        loop_doc.set(obj_ref(5), Object::Array(vec![dict(&[(b"S", Object::Name(b"SubmitForm".to_vec()))]), Object::Ref(obj_ref(4))]));
        assert!(matches!(discard(&mut loop_doc), Err(OptimizeError::ActionLimit(r)) if r == obj_ref(1)));

        // 3. Pure reference cycle 2 0 R -> 3 0 R -> 2 0 R terminates cleanly with 0 removed.
        let mut cycle_doc = Document::new_empty();
        cycle_doc.set(obj_ref(1), dict(&[(b"A", Object::Ref(obj_ref(2))), (b"AA", Object::Ref(obj_ref(2)))]));
        cycle_doc.set(obj_ref(2), Object::Ref(obj_ref(3)));
        cycle_doc.set(obj_ref(3), Object::Ref(obj_ref(2)));
        assert_eq!(discard(&mut cycle_doc)?, 0);
        Ok(())
    }
}
