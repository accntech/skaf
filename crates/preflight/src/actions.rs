//! Bounded inspection of PDF action dictionaries and their /Next links.

use std::collections::HashSet;
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use super::{FORBIDDEN_ACTIONS, NAMED_ACTIONS};

pub(super) const LIMIT: usize = 1024;

fn resolved<T>(doc: &Document, entry: &Object, f: impl FnOnce(&Object) -> T) -> T {
    if entry.as_ref().is_some() { f(&doc.resolve(entry)) } else { f(entry) }
}

fn forbidden_type(doc: &Document, action: &Dict) -> Option<String> {
    resolved(doc, action.get(b"S")?, |entry| {
        let kind = entry.as_name()?;
        if FORBIDDEN_ACTIONS.contains(&kind) {
            return Some(String::from_utf8_lossy(kind).into_owned());
        }
        if kind != b"Named" {
            return None;
        }
        match action.get(b"N") {
            Some(name) => resolved(doc, name, |name| match name.as_name() {
                Some(name) if NAMED_ACTIONS.contains(&name) => None,
                Some(name) => Some(format!("Named {}", String::from_utf8_lossy(name))),
                _ => Some("Named".into()),
            }),
            None => Some("Named".into()),
        }
    })
}

pub(super) fn is_action(dict: &Dict) -> bool {
    dict.name(b"Type").map_or_else(|| !dict.contains(b"P") || !dict.contains(b"K"), |ty| ty == b"Action")
}

struct Scan<'a> {
    doc: &'a Document,
    remaining: usize,
    scheduled: Vec<Arc<Object>>,
    indexed: HashSet<ObjRef>,
}

impl Scan<'_> {
    fn charge(&mut self, units: usize) -> Result<(), String> {
        self.remaining = self.remaining.checked_sub(units).ok_or("too deeply chained")?;
        Ok(())
    }

    fn schedule(&mut self, reference: ObjRef) {
        if self.indexed.insert(reference) {
            self.scheduled.push(self.doc.resolve(&Object::Ref(reference)));
        }
    }

    fn array<'a>(&mut self, entries: &'a [Object], actions: &mut Vec<&'a Dict>, indirect: bool) -> Result<(), String> {
        // Count the array itself only when it was a separate indirect object.
        self.charge(entries.len().min(LIMIT) + usize::from(indirect))?;
        for entry in entries {
            if let Some(reference) = entry.as_ref() {
                self.schedule(reference);
            } else if let Some(action) = entry.as_dict() {
                actions.push(action);
            }
        }
        if indirect {
            // Each indirect array item starts its own depth-first walk, in array order.
            actions.reverse();
        }
        Ok(())
    }

    fn scan(&mut self, start: Entry<'_>) -> Result<(), String> {
        {
            let mut actions = Vec::new();
            match start {
                Entry::Action(action) => actions.push(action),
                Entry::Array(entries) => self.array(entries, &mut actions, true)?,
            }
            while let Some(action) = actions.pop() {
                self.charge(1)?;
                if let Some(kind) = forbidden_type(self.doc, action) {
                    return Err(kind);
                }
                match action.get(b"Next") {
                    Some(Object::Array(entries)) => self.array(entries, &mut actions, false)?,
                    Some(Object::Dict(action)) => actions.push(action),
                    Some(Object::Ref(reference)) => self.schedule(*reference),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

enum Entry<'a> {
    Action(&'a Dict),
    Array(&'a [Object]),
}

pub(super) fn chain_forbidden(doc: &Document, action: &Dict) -> Option<String> {
    let mut scan = Scan { doc, remaining: LIMIT, scheduled: Vec::new(), indexed: HashSet::new() };
    if let Err(reason) = scan.scan(Entry::Action(action)) {
        return Some(reason);
    }
    while let Some(object) = scan.scheduled.pop() {
        let candidate = match &*object {
            Object::Dict(action) => Entry::Action(action),
            Object::Array(actions) => Entry::Array(actions),
            _ => continue,
        };
        if let Err(reason) = scan.scan(candidate) {
            return Some(reason);
        }
    }
    None
}

pub(super) fn invalid(doc: &Document, target: &Object) -> bool {
    resolved(doc, target, |target| match target {
        Object::Null => true,
        Object::Dict(action) => chain_forbidden(doc, action).is_some(),
        _ => false,
    })
}
