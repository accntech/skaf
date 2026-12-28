use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::{explain, member, name};

#[derive(Default)]
pub(super) struct Removed {
    pub external_links: usize,
    pub external_bookmarks: usize,
    pub invalid_links: usize,
    pub invalid_bookmarks: usize,
    pub unreferenced_dests: usize,
}

pub(super) fn clean(
    pdf: &mut Document,
    external: bool,
    invalid: bool,
    unreferenced: bool,
) -> Result<Removed, String> {
    let mut count = Removed::default();
    if !external && !invalid && !unreferenced {
        return Ok(count);
    }
    let root = pdf.catalog().map_err(explain)?;
    let mut legacy = member(pdf, root, b"Dests")
        .map(Object::as_dict)
        .transpose()
        .map_err(explain)?
        .cloned();
    let mut trees = member(pdf, root, b"Names")
        .map(Object::as_dict)
        .transpose()
        .map_err(explain)?
        .cloned();
    let mut entries = trees
        .as_ref()
        .and_then(|dict| dict.get(b"Dests").ok())
        .map(|root| tree_entries(pdf, root))
        .transpose()?;
    let pages = pdf.get_pages().into_values().collect::<BTreeSet<_>>();
    let named = |key: &[u8]| {
        legacy
            .as_ref()
            .and_then(|map| map.get(key).ok())
            .or_else(|| {
                entries
                    .as_ref()
                    .and_then(|map| map.get(key).map(|(_, v)| v))
            })
    };
    let destination_valid = |pdf: &Document, value: &Object| {
        let Some(value) = resolved(pdf, value) else {
            return false;
        };
        let value = destination_name(value).and_then(named).unwrap_or(value);
        let Some(value) = resolved(pdf, value) else {
            return false;
        };
        let value = match value {
            Object::Dictionary(dict) => member(pdf, dict, b"D").unwrap_or(value),
            _ => value,
        };
        value.as_array().is_ok_and(|items| {
            matches!(items.as_slice(), [Object::Reference(page), Object::Name(_), ..] if pages.contains(page))
        })
    };

    let mut bookmark_ids = Vec::new();
    if let Some(root) = member(pdf, root, b"Outlines").and_then(|o| o.as_dict().ok()) {
        let mut stack = root
            .get(b"First")
            .ok()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        while let Some(node) = stack.pop() {
            let id = node.as_reference().map_err(explain)?;
            if !visited.insert(id) || visited.len() > 200_000 {
                return Err("invalid bookmark tree".into());
            }
            let dictionary = pdf.get_dictionary(id).map_err(explain)?;
            bookmark_ids.push(id);
            stack.extend(
                [b"Next".as_slice(), b"First"]
                    .into_iter()
                    .filter_map(|k| dictionary.get(k).ok().cloned()),
            );
        }
    }

    for page in &pages {
        let dict = pdf.get_dictionary(*page).map_err(explain)?;
        let Some(annots) = member(pdf, dict, b"Annots").and_then(|o| o.as_array().ok()) else {
            continue;
        };
        let mut kept = Vec::with_capacity(annots.len());
        for annotation in annots {
            let Some(dict) = resolved(pdf, annotation)
                .and_then(|o| o.as_dict().ok())
                .filter(|d| name(d, b"Subtype") == b"Link")
            else {
                kept.push(annotation.clone());
                continue;
            };
            match unwanted(pdf, dict, external, invalid, &destination_valid) {
                None => kept.push(annotation.clone()),
                Some(Removal::External) => count.external_links += 1,
                Some(Removal::Invalid) => count.invalid_links += 1,
            }
        }
        if kept.len() != annots.len() {
            pdf.get_dictionary_mut(*page)
                .map_err(explain)?
                .set("Annots", kept);
        }
    }

    for id in bookmark_ids {
        let bookmark = pdf.get_dictionary(id).map_err(explain)?;
        let Some(reason) = unwanted(pdf, bookmark, external, invalid, &destination_valid) else {
            continue;
        };
        match reason {
            Removal::External => count.external_bookmarks += 1,
            Removal::Invalid => count.invalid_bookmarks += 1,
        }
        let bookmark = pdf.get_dictionary_mut(id).map_err(explain)?;
        bookmark.remove(b"A");
        bookmark.remove(b"Dest");
    }

    if unreferenced {
        // Traverse reachable content only. Old page annotations may still exist
        // in the object map after the corresponding page references were removed.
        let used = used_destinations(pdf)?;
        let root = pdf.catalog_mut().map_err(explain)?;
        if let Some(map) = legacy.take() {
            let before = map.len();
            let mut kept = Dictionary::new();
            for (key, value) in map.iter() {
                if used.contains(key.as_slice()) {
                    kept.set(key.clone(), value.clone());
                }
            }
            count.unreferenced_dests += before - kept.len();
            if kept.is_empty() {
                root.remove(b"Dests");
            } else if before != kept.len() {
                root.set("Dests", kept);
            }
        }
        if let (Some(map), Some(trees)) = (entries.as_mut(), trees.as_mut()) {
            let before = map.len();
            map.retain(|key, _| used.contains(key.as_slice()));
            if let Some(removed) = (before > map.len()).then(|| before - map.len()) {
                count.unreferenced_dests += removed;
                if map.is_empty() {
                    trees.remove(b"Dests");
                } else {
                    trees.set("Dests", dictionary! {"Names" => map.values().flat_map(|(key,value)| [key.clone(),value.clone()]).collect::<Vec<_>>() });
                }
                if trees.is_empty() {
                    root.remove(b"Names");
                } else {
                    root.set("Names", trees.clone());
                }
            }
        }
    }
    Ok(count)
}

enum Removal {
    External,
    Invalid,
}

fn unwanted(
    pdf: &Document,
    dict: &Dictionary,
    external: bool,
    invalid: bool,
    valid: &impl Fn(&Document, &Object) -> bool,
) -> Option<Removal> {
    if let Some(action) = member(pdf, dict, b"A").and_then(|o| o.as_dict().ok()) {
        match name(action, b"S") {
            b"GoToR" | b"GoToE" | b"Launch" | b"ImportData" if external => {
                return Some(Removal::External);
            }
            b"Thread" if external && action.has(b"F") => return Some(Removal::External),
            b"GoTo" if invalid && !action.get(b"D").is_ok_and(|v| valid(pdf, v)) => {
                return Some(Removal::Invalid);
            }
            _ => return None,
        }
    }
    if invalid
        && let Ok(destination) = dict.get(b"Dest")
        && !valid(pdf, destination)
    {
        return Some(Removal::Invalid);
    }
    None
}

fn destination_name(value: &Object) -> Option<&[u8]> {
    match value {
        Object::Name(name) | Object::String(name, _) => Some(name.as_slice()),
        _ => None,
    }
}

fn resolved<'a>(pdf: &'a Document, value: &'a Object) -> Option<&'a Object> {
    pdf.dereference(value).ok().map(|(_, object)| object)
}

type NameEntries = BTreeMap<Vec<u8>, (Object, Object)>;

fn tree_entries(pdf: &Document, root: &Object) -> Result<NameEntries, String> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![(root, 0)];
    let mut seen = BTreeSet::new();
    while let Some((node, depth)) = pending.pop() {
        if depth > 64
            || entries.len() > 200_000
            || (node.as_reference().is_ok_and(|id| !seen.insert(id)))
        {
            return Err("invalid destination name tree".into());
        }
        let dict = resolved(pdf, node)
            .and_then(|v| v.as_dict().ok())
            .ok_or("invalid destination name tree")?;
        if let Some(values) = member(pdf, dict, b"Names") {
            let values = values.as_array().map_err(explain)?;
            let (pairs, leftover) = values.as_chunks::<2>();
            if !leftover.is_empty() {
                return Err("incomplete destination name pair".into());
            }
            for [key, value] in pairs {
                let bytes = key.as_str().map_err(explain)?;
                if entries
                    .insert(bytes.to_vec(), (key.clone(), value.clone()))
                    .is_some()
                {
                    return Err("duplicate destination name".into());
                }
            }
        }
        if let Some(kids) = member(pdf, dict, b"Kids") {
            pending.extend(
                kids.as_array()
                    .map_err(explain)?
                    .iter()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    Ok(entries)
}

fn used_destinations(pdf: &Document) -> Result<BTreeSet<Vec<u8>>, String> {
    let root = pdf.catalog().map_err(explain)?;
    let mut stack = root
        .iter()
        .filter_map(|(key, value)| (key != b"Dests" && key != b"Names").then_some((value, 0)))
        .collect::<Vec<_>>();
    // Name tables other than destinations can carry page actions.
    if let Some(names) = member(pdf, root, b"Names").and_then(|o| o.as_dict().ok()) {
        stack.extend(
            names
                .iter()
                .filter_map(|(key, value)| (key != b"Dests").then_some((value, 0))),
        );
    }
    let mut seen = BTreeSet::<ObjectId>::new();
    let mut used = BTreeSet::new();
    let mut visits = 0usize;
    while let Some((value, depth)) = stack.pop() {
        visits += 1;
        if visits > 2_000_000 || depth > 128 {
            return Err("destination reference scan exceeds bounds".into());
        }
        match value {
            Object::Reference(id) if seen.insert(*id) => {
                if let Ok(value) = pdf.get_object(*id) {
                    stack.push((value, depth + 1));
                }
                // Traverse references once to bound cycles and sharing.
            }
            Object::Array(values) => stack.extend(values.iter().map(|v| (v, depth + 1))),
            Object::Dictionary(dict) => {
                let destination = dict.get(b"Dest").ok().or_else(|| {
                    (name(dict, b"S") == b"GoTo")
                        .then(|| dict.get(b"D").ok())
                        .flatten()
                });
                if let Some(key) = destination
                    .and_then(|v| resolved(pdf, v))
                    .and_then(destination_name)
                {
                    used.insert(key.to_vec());
                }
                stack.extend(dict.iter().map(|(_, v)| (v, depth + 1)));
            }
            Object::Stream(stream) => stack.extend(stream.dict.iter().map(|(_, v)| (v, depth + 1))),
            _ => {}
        }
    }
    // OpenAction may contain the name directly.
    if let Some(key) = member(pdf, root, b"OpenAction").and_then(destination_name) {
        used.insert(key.to_vec());
    }
    Ok(used)
}
