//! Maintain local destinations when cleaning up document links and outlines.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use craft_pdf::cos::{CosError, Dict, Document, ObjRef, Object, PdfString};

const MAX_OUTLINES: usize = 100_000;
const MAX_NAME_TREE_DEPTH: usize = 64;

struct Destinations {
    pages: HashSet<ObjRef>,
    page_count: usize,
    names: HashSet<Vec<u8>>,
}

impl Destinations {
    fn read(doc: &Document, pages: &[ObjRef]) -> Self {
        let mut view = Self { pages: pages.iter().copied().collect(), page_count: pages.len(), names: HashSet::new() };
        let Some(root) = doc.root().map(|id| doc.get(id)) else { return view };
        let Some(catalogue) = root.as_dict() else { return view };
        if let Some(legacy) = catalogue.get(b"Dests").map(|value| doc.resolve(value))
            && let Some(entries) = legacy.as_dict()
        {
            for (key, value) in entries.iter() {
                if view.page_exists(doc, value) {
                    view.names.insert(key.to_vec());
                }
            }
        }
        if let Some(tree) = name_tree(doc, catalogue) {
            visit_tree(doc, tree, |key, value| {
                if view.page_exists(doc, value) && !view.names.contains(key) {
                    view.names.insert(key.to_vec());
                }
            });
        }
        view
    }

    fn page_exists(&self, doc: &Document, object: &Object) -> bool {
        let resolved = doc.resolve(object);
        let nested = resolved.as_dict().and_then(|dict| dict.get(b"D")).map(|value| doc.resolve(value));
        match nested.as_deref().unwrap_or(&resolved).as_array().and_then(|entries| entries.first()) {
            Some(Object::Ref(id)) => self.pages.contains(id),
            Some(Object::Int(n)) => *n >= 0 && (*n as u64) < self.page_count as u64,
            _ => false,
        }
    }

    fn valid(&self, doc: &Document, object: &Object) -> bool {
        let resolved = doc.resolve(object);
        if let Some(name) = name_bytes(&resolved) { self.names.contains(name) } else { self.page_exists(doc, &resolved) }
    }
}

fn name_tree(doc: &Document, catalogue: &Dict) -> Option<Arc<Object>> {
    let directory = doc.resolve(catalogue.get(b"Names")?);
    let tree = directory.as_dict()?.get(b"Dests")?;
    Some(Arc::new(tree.clone()))
}

fn visit_tree(doc: &Document, tree: Arc<Object>, mut entry: impl FnMut(&[u8], &Object)) {
    let mut queue = VecDeque::new();
    let mut seen = HashSet::new();
    queue.push_back((tree, 0));
    while let Some((value, depth)) = queue.pop_front() {
        if let Object::Ref(id) = *value
            && !seen.insert(id)
        {
            continue;
        }
        let object = doc.resolve(&value);
        let Some(node) = object.as_dict() else { continue };
        if let Some(list) = node.get(b"Names").map(|o| doc.resolve(o))
            && let Some(pairs) = list.as_array()
        {
            for [key, value] in pairs.as_chunks::<2>().0 {
                let key = doc.resolve(key);
                if let Some(key) = key.as_string() {
                    entry(&key.bytes, value);
                }
            }
        }
        if depth < MAX_NAME_TREE_DEPTH
            && let Some(value) = node.get(b"Kids")
            && !matches!(*value, Object::Ref(id) if !seen.insert(id))
            && let Some(kids) = doc.resolve(value).as_array()
        {
            queue
                .extend(kids.iter().filter(|obj| !matches!(obj, Object::Ref(id) if seen.contains(id))).map(|obj| (Arc::new(obj.clone()), depth + 1)));
        }
    }
}

fn name_bytes(value: &Object) -> Option<&[u8]> {
    value.as_name().or_else(|| value.as_string().map(|s| s.bytes.as_slice()))
}

fn target(doc: &Document, dict: &Dict) -> Option<Arc<Object>> {
    if let Some(value) = dict.get(b"Dest") {
        return Some(doc.resolve(value));
    }
    let action = doc.resolve(dict.get(b"A")?);
    let action = action.as_dict()?;
    if action.name(b"S") == Some(b"GoTo") {
        return Some(doc.resolve(action.get(b"D")?));
    }
    None
}

pub(crate) fn remove_invalid(doc: &mut Document, pages: &[ObjRef]) -> Result<(usize, usize), CosError> {
    let valid = Destinations::read(doc, pages);
    let mut links = 0;
    for &page in pages {
        let object = doc.get(page);
        let Some(value) = object.as_dict().and_then(|d| d.get(b"Annots")) else { continue };
        let array = doc.resolve(value);
        let Some(annots) = array.as_array() else { continue };
        let invalid = |annotation: &Object| {
            let resolved = doc.resolve(annotation);
            resolved
                .as_dict()
                .is_some_and(|d| d.name(b"Subtype") == Some(b"Link") && target(doc, d).is_some_and(|destination| !valid.valid(doc, &destination)))
        };
        let Some(first) = annots.iter().position(invalid) else { continue };
        let mut keep = annots[..first].to_vec();
        keep.extend(annots[first + 1..].iter().filter(|obj| !invalid(obj)).cloned());
        links += annots.len() - keep.len();
        doc.update_dict(page, |d| d.set(b"Annots".to_vec(), Object::Array(keep)))?;
    }

    let navigate = doc
        .root()
        .map(|id| doc.get(id))
        .and_then(|catalogue| catalogue.as_dict()?.get(b"Outlines").map(|value| doc.resolve(value)))
        .and_then(|outlines| outlines.as_dict()?.reference(b"First"));
    let mut stack: Vec<_> = navigate.into_iter().collect();
    let mut visited = HashSet::new();
    let mut bookmarks = 0;
    while let Some(id) = stack.pop() {
        if visited.len() >= MAX_OUTLINES {
            break;
        }
        if visited.insert(id) {
            let node = doc.get(id);
            let Some(dict) = node.as_dict() else { continue };
            stack.extend([dict.reference(b"Next"), dict.reference(b"First")].into_iter().flatten());
            if target(doc, dict).is_some_and(|dest| !valid.valid(doc, &dest)) {
                doc.update_dict(id, |item| {
                    item.remove(b"Dest");
                    item.remove(b"A");
                })?;
                bookmarks += 1;
            }
        }
    }
    Ok((links, bookmarks))
}

fn used_names(doc: &Document) -> HashSet<Vec<u8>> {
    let mut used = HashSet::new();
    let mut objects: Vec<_> = doc.root().into_iter().collect();
    let mut visited = HashSet::new();
    let mut named_refs = HashSet::new();
    let mut inspect = |dict: &Dict| {
        let goto = (dict.name(b"S") == Some(b"GoTo")).then(|| dict.get(b"D")).flatten();
        for value in [dict.get(b"Dest"), goto].into_iter().flatten() {
            if matches!(*value, Object::Ref(id) if !named_refs.insert(id)) {
                continue;
            }
            let resolved = doc.resolve(value);
            if let Some(bytes) = name_bytes(&resolved)
                && !used.contains(bytes)
            {
                used.insert(bytes.to_vec());
            }
        }
    };
    let trailer = Object::Dict(doc.trailer().clone());
    scan_inline(&trailer, &mut objects, &mut inspect);
    while let Some(id) = objects.pop() {
        if visited.insert(id) {
            scan_inline(&doc.get(id), &mut objects, &mut inspect);
        }
    }
    used
}

fn scan_inline<'a>(start: &'a Object, references: &mut Vec<ObjRef>, inspect: &mut impl FnMut(&Dict)) {
    let mut stack: Vec<&'a Object> = vec![start];
    while let Some(value) = stack.pop() {
        let dict = match value {
            Object::Ref(id) => {
                references.push(*id);
                continue;
            }
            Object::Array(items) => {
                stack.extend(items);
                continue;
            }
            Object::Stream(stream) => &stream.dict,
            Object::Dict(dict) => dict,
            _ => continue,
        };
        inspect(dict);
        stack.extend(dict.iter().map(|(_, value)| value));
    }
}

pub(crate) fn remove_unreferenced_dests(doc: &mut Document) -> Result<usize, CosError> {
    let Some(id) = doc.root() else { return Ok(0) };
    let object = doc.get(id);
    let Some(catalogue) = object.as_dict() else { return Ok(0) };
    let used = used_names(doc);
    let mut removed = 0;
    if let Some(tree) = name_tree(doc, catalogue) {
        let mut entries = Vec::new();
        visit_tree(doc, tree, |key, value| {
            if used.contains(key) {
                entries.push((key.to_vec(), value.clone()));
            } else {
                removed += 1;
            }
        });
        if removed != 0 {
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let pairs = entries.into_iter().flat_map(|(key, value)| [Object::String(PdfString::literal(key)), value]).collect();
            let mut names = Dict::new();
            names.set(b"Names".to_vec(), Object::Array(pairs));
            let reference = Object::Ref(doc.add(Object::Dict(names)));
            match catalogue.get(b"Names") {
                Some(Object::Ref(directory)) => doc.update_dict(*directory, |node| node.set(b"Dests".to_vec(), reference))?,
                _ => doc.update_dict(id, |root| {
                    if let Some(Object::Dict(directory)) = root.get_mut(b"Names") {
                        directory.set(b"Dests".to_vec(), reference);
                    }
                })?,
            }
        }
    }
    if let Some(value) = catalogue.get(b"Dests") {
        let object = doc.resolve(value);
        if let Some(dict) = object.as_dict() {
            let mut dropped = 0;
            let mut keep = Dict::new();
            for (name, target) in dict.iter() {
                if used.contains(name.as_slice()) {
                    keep.set(name.clone(), target.clone());
                } else {
                    dropped += 1;
                }
            }
            if dropped != 0 {
                removed += dropped;
                match value {
                    Object::Ref(entry) => doc.set(*entry, Object::Dict(keep)),
                    _ => doc.update_dict(id, |root| root.set(b"Dests".to_vec(), Object::Dict(keep)))?,
                }
            }
        }
    }
    Ok(removed)
}
