//! Merging duplicate resources after pages are copied (execution plan M4.5).
//!
//! Combining a document with itself, or inserting pages from a file that uses the same fonts,
//! would otherwise store every font, image and colour profile once per source. Here, objects
//! that are byte-for-byte the same resource after copying are merged into one, and references
//! are rewritten to it.
//!
//! - Only **resource-like** objects are merged: streams (font files, images, form XObjects, ICC
//!   profiles, functions…), font, font-descriptor, graphics-state, pattern, shading, function and
//!   encoding dictionaries, and colour-space arrays. Objects whose *identity* matters (pages,
//!   annotations, form fields, layers, outline items, structure elements) are never merged.
//! - Two objects are equal when they are structurally identical with references compared after
//!   merging, so a font dictionary merges once its font file has. This runs to a fixpoint. A
//!   reference to a plain value (a name, number, boolean or string, such as ImageMagick's
//!   `/ColorSpace 10 0 R` → `/DeviceRGB`) compares as that value; the value objects themselves
//!   are never merged.
//! - Only `candidates` (objects created by the operation) are ever replaced or rewritten. Existing
//!   objects can serve as the merge target but are not changed, so an incremental save stays
//!   small.
//! - Merged objects may now be shared by several pages. Editing code must copy on write (cos
//!   objects are immutable values, so a changed resource is always a new object).

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash, Hasher, RandomState};

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

const RESOURCE_TYPES: &[&[u8]] = &[b"Font", b"FontDescriptor", b"ExtGState", b"Pattern", b"Encoding", b"CMap", b"Halftone"];
const COLOR_SPACE_FAMILIES: &[&[u8]] = &[b"ICCBased", b"Indexed", b"Separation", b"DeviceN", b"CalRGB", b"CalGray", b"Lab", b"Pattern"];

fn is_resource(o: &Object) -> bool {
    match o {
        Object::Stream(stream) => !matches!(stream.dict.name(b"Type"), Some(b"XRef" | b"ObjStm")),
        Object::Dict(dict) => {
            dict.name(b"Type").is_some_and(|kind| RESOURCE_TYPES.contains(&kind))
                || [b"ShadingType".as_slice(), b"FunctionType"].iter().any(|key| dict.contains(key))
        }
        Object::Array(array) => resources_color_space(array),
        _ => false,
    }
}

fn resources_color_space(items: &[Object]) -> bool {
    items.first().and_then(Object::as_name).is_some_and(|kind| COLOR_SPACE_FAMILIES.contains(&kind))
}

/// Resource dictionary categories whose entries are shareable resources. `/Properties` is left
/// out on purpose: it names optional content groups, whose identity matters.
const RESOURCE_CATEGORIES: &[&[u8]] = &[b"ExtGState", b"ColorSpace", b"Pattern", b"Shading", b"XObject", b"Font"];

/// Whether `d` carries annotation, page, field, or structure identity rather than resource data.
/// Annotations often omit `/Type /Annot` (ISO 32000-2 Table 166 requires `/Subtype` and `/Rect`),
/// whereas resource dictionaries and category maps never carry `/Rect`, `/Popup`, `/IRT`, or `/FT`.
fn is_identity_dict(doc: &Document, dict: &Dict) -> bool {
    const IDENTITY_KEYS: &[&[u8]] = &[b"Rect", b"Popup", b"IRT", b"FT", b"Parent"];
    if IDENTITY_KEYS.iter().any(|key| dict.contains(key)) {
        return true;
    }
    let resource_type = dict.get(b"Type").map(|value| doc.resolve(value));
    resource_type.as_deref().and_then(Object::as_name).is_some_and(|name| !RESOURCE_TYPES.contains(&name))
}

/// Whether a category member has the expected resource shape and is not an identity-bearing
/// dictionary such as an annotation or form field.
fn category_entry(doc: &Document, category: &[u8], value: &Object) -> bool {
    let value = doc.resolve(value);
    if category == b"ColorSpace" {
        return match value.as_ref() {
            Object::Name(name) => matches!(name.as_slice(), b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"),
            Object::Array(items) => resources_color_space(items),
            _ => false,
        };
    }
    let candidate = match (category, value.as_ref()) {
        (b"Font" | b"ExtGState" | b"Pattern" | b"Shading", Object::Dict(dict)) => Some(dict),
        (b"XObject" | b"Pattern" | b"Shading", Object::Stream(stream)) => Some(&stream.dict),
        _ => None,
    };
    candidate.is_some_and(|dict| !is_identity_dict(doc, dict))
}

/// References listed in any `/Resources` dictionary reachable inside `o` (pages, forms, Type 3
/// fonts, annotation appearances), including the `/Resources` dictionary itself when indirect.
fn collect_resource_refs(doc: &Document, o: &Object, out: &mut HashSet<ObjRef>) {
    let mut pending = vec![o];
    while let Some(object) = pending.pop() {
        let dictionary = match object {
            Object::Dict(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            Object::Array(items) => {
                pending.extend(items);
                continue;
            }
            _ => continue,
        };
        for (key, value) in dictionary.iter() {
            if key != b"Resources" {
                if matches!(value, Object::Dict(_) | Object::Array(_)) {
                    pending.push(value);
                }
                continue;
            }
            out.extend(value.as_ref());
            let resources = doc.resolve(value);
            let Some(resources) = resources.as_dict() else { continue };
            for &category in RESOURCE_CATEGORIES {
                let Some(stored) = resources.get(category) else { continue };
                let members = doc.resolve(stored);
                let Some(members) = members.as_dict() else { continue };
                if is_identity_dict(doc, members) || !members.iter().all(|(_, value)| category_entry(doc, category, value)) {
                    continue;
                }
                out.extend(stored.as_ref());
                out.extend(members.iter().filter_map(|(_, value)| value.as_ref()));
            }
        }
    }
}

/// Union-find style lookup of the object a reference now stands for.
fn canon(map: &HashMap<ObjRef, ObjRef>, mut r: ObjRef) -> ObjRef {
    while let Some(n) = map.get(&r) {
        r = *n;
    }
    r
}

struct Comparison<'a> {
    doc: &'a Document,
    hasher: RandomState,
    stream_hashes: HashMap<(*const u8, usize), u64>,
    primitive_refs: HashMap<ObjRef, Option<std::sync::Arc<Object>>>,
}

impl Comparison<'_> {
    fn primitive(&mut self, r: ObjRef) -> Option<std::sync::Arc<Object>> {
        self.primitive_refs
            .entry(r)
            .or_insert_with(|| {
                let value = self.doc.get(r);
                match value.as_ref() {
                    Object::Bool(_) | Object::Int(_) | Object::Real(_) | Object::Name(_) | Object::String(_) => Some(value),
                    _ => None,
                }
            })
            .clone()
    }

    fn dictionary_hash(&mut self, dict: &Dict, aliases: &HashMap<ObjRef, ObjRef>) -> u64 {
        let mut combined = 0u64;
        for (key, value) in dict.iter() {
            let value = self.fingerprint(value, aliases);
            combined = combined.wrapping_add(self.hasher.hash_one((key, value)));
        }
        self.hasher.hash_one((7u8, dict.len(), combined))
    }

    fn fingerprint(&mut self, object: &Object, aliases: &HashMap<ObjRef, ObjRef>) -> u64 {
        match object {
            Object::Null => self.hasher.hash_one(0u8),
            Object::Bool(value) => self.hasher.hash_one((1u8, value)),
            Object::Int(value) => self.hasher.hash_one((2u8, value)),
            Object::Real(value) => self.hasher.hash_one((3u8, value.to_bits())),
            Object::String(value) => self.hasher.hash_one((4u8, &value.bytes)),
            Object::Name(value) => self.hasher.hash_one((5u8, value)),
            Object::Array(values) => {
                let mut ordered = self.hasher.build_hasher();
                (6u8, values.len()).hash(&mut ordered);
                for value in values {
                    self.fingerprint(value, aliases).hash(&mut ordered);
                }
                ordered.finish()
            }
            Object::Dict(dict) => self.dictionary_hash(dict, aliases),
            Object::Stream(stream) => {
                // Every input object is retained by the caller until comparisons finish.
                // Stream storage addresses are therefore stable for the lifetime of this cache.
                let key = (stream.raw.as_ptr(), stream.raw.len());
                let body = *self.stream_hashes.entry(key).or_insert_with(|| self.hasher.hash_one(&stream.raw[..]));
                let dictionary = self.dictionary_hash(&stream.dict, aliases);
                self.hasher.hash_one((8u8, dictionary, body))
            }
            Object::Ref(reference) => {
                let canonical = canon(aliases, *reference);
                if let Some(value) = self.primitive(canonical) { self.fingerprint(&value, aliases) } else { self.hasher.hash_one((9u8, canonical)) }
            }
        }
    }

    fn equivalent(&mut self, input: &Object, candidate: &Object, aliases: &HashMap<ObjRef, ObjRef>) -> bool {
        let mut pending = vec![(input, candidate)];
        while let Some((a, b)) = pending.pop() {
            let left = a.as_ref().map(|r| canon(aliases, r));
            let right = b.as_ref().map(|r| canon(aliases, r));
            if left.is_some() && left == right {
                continue;
            }
            let left = left.and_then(|r| self.primitive(r));
            let right = right.and_then(|r| self.primitive(r));
            if left.is_some() || right.is_some() {
                let equal = match (left.as_deref().unwrap_or(a), right.as_deref().unwrap_or(b)) {
                    (Object::Real(a), Object::Real(b)) => a.to_bits() == b.to_bits(),
                    (Object::String(a), Object::String(b)) => a.bytes == b.bytes,
                    (a, b) => a == b,
                };
                if !equal {
                    return false;
                }
                continue;
            }
            let dictionaries = match (a, b) {
                (Object::Dict(a), Object::Dict(b)) => Some((a, b)),
                (Object::Stream(a), Object::Stream(b)) if a.raw == b.raw => Some((&a.dict, &b.dict)),
                (Object::Array(a), Object::Array(b)) if a.len() == b.len() => {
                    pending.extend(a.iter().zip(b));
                    None
                }
                (Object::Real(a), Object::Real(b)) if a.to_bits() == b.to_bits() => None,
                (Object::String(a), Object::String(b)) if a.bytes == b.bytes => None,
                (Object::Real(_), _) | (Object::String(_), _) | (Object::Stream(_), _) | (Object::Array(_), _) => return false,
                (a, b) if a == b => None,
                _ => return false,
            };
            if let Some((a, b)) = dictionaries {
                if a.len() != b.len() {
                    return false;
                }
                for (key, value) in a.iter() {
                    let Some(other) = b.get(key) else { return false };
                    pending.push((value, other));
                }
            }
        }
        true
    }
}

/// Clone a container only when one of its descendants actually changed.
fn rewrite(object: &Object, aliases: &HashMap<ObjRef, ObjRef>) -> Option<Object> {
    let dictionary = |dict: &Dict| {
        let mut output = None;
        for (key, value) in dict.iter() {
            if let Some(replacement) = rewrite(value, aliases) {
                output.get_or_insert_with(|| dict.clone()).set(key.clone(), replacement);
            }
        }
        output
    };
    match object {
        Object::Ref(r) => aliases.contains_key(r).then(|| Object::Ref(canon(aliases, *r))),
        Object::Array(values) => {
            let mut output = None;
            for (index, value) in values.iter().enumerate() {
                if let Some(replacement) = rewrite(value, aliases) {
                    output.get_or_insert_with(|| values.clone())[index] = replacement;
                }
            }
            output.map(Object::Array)
        }
        Object::Dict(dict) => dictionary(dict).map(Object::Dict),
        Object::Stream(stream) => dictionary(&stream.dict).map(|dict| {
            let mut copy = stream.clone();
            copy.dict = dict;
            Object::Stream(copy)
        }),
        _ => None,
    }
}

/// Merge duplicate resources among `candidates` (into each other or into equal objects already
/// in `doc`), rewrite references inside `candidates`, and free the merged-away objects.
/// When `index_existing` is false, only candidates are compared (a brand-new document).
/// Repeated candidates are processed once, by complete object reference.
/// Returns how many objects were removed.
pub fn dedupe_resources(doc: &mut Document, candidates: &[ObjRef], index_existing: bool) -> usize {
    if candidates.is_empty() {
        return 0;
    }
    // Keep the complete reference as the identity, even for multiple generations.
    let mut sorted = candidates.to_owned();
    sorted.sort_unstable_by_key(|id| (id.num, id.generation));
    sorted.dedup();
    if !index_existing && sorted.len() < 2 {
        return 0;
    }

    // Existing records go first and can only be merge targets. Mark candidates
    // once so repeated comparisons never need to search the input list.
    let mut universe = Vec::with_capacity(sorted.len());
    let mut listed = HashSet::new();
    let mut include = |id, incoming| {
        let value = doc.get(id);
        collect_resource_refs(doc, &value, &mut listed);
        universe.push((id, value, incoming));
    };
    if index_existing {
        let incoming: HashSet<_> = sorted.iter().copied().collect();
        for number in doc.object_numbers() {
            let id = ObjRef::new(number, doc.generation(number));
            if !incoming.contains(&id) {
                include(id, false);
            }
        }
    }
    for &id in &sorted {
        include(id, true);
    }
    universe.retain(|(id, value, _)| is_resource(value) || (listed.contains(id) && !matches!(**value, Object::Null)));
    if !matches!(universe.last(), Some((_, _, true))) {
        return 0;
    }

    let mut map: HashMap<ObjRef, ObjRef> = HashMap::new();
    let mut comparison = Comparison { doc, hasher: RandomState::new(), stream_hashes: HashMap::new(), primitive_refs: HashMap::new() };
    // A fixpoint: each round can make referring objects equal. Depth is small in practice.
    for _round in 0..16 {
        let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
        let mut merged = 0;
        for (i, (r, o, incoming)) in universe.iter().enumerate() {
            if map.contains_key(r) {
                continue;
            }
            let fingerprint = comparison.fingerprint(o, &map);
            let bucket = buckets.entry(fingerprint).or_default();
            if !incoming {
                bucket.push(i);
                continue;
            }
            let target = bucket.iter().map(|j| &universe[*j]).find(|(_, other, _)| comparison.equivalent(o, other, &map)).map(|(t, _, _)| *t);
            match target {
                Some(t) => {
                    map.insert(*r, t);
                    merged += 1;
                }
                _ => bucket.push(i),
            }
        }
        if merged == 0 {
            break;
        }
    }
    if map.is_empty() {
        return 0;
    }
    for r in &sorted {
        if map.contains_key(r) {
            continue;
        }
        let o = doc.get(*r);
        if let Some(new) = rewrite(&o, &map) {
            doc.set(*r, new);
        }
    }
    for r in map.keys() {
        doc.free(*r);
    }
    map.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_pdf::cos::{Dict, Stream};

    fn stream(data: &[u8]) -> Object {
        Object::Stream(Stream { dict: Dict::new(), raw: data.to_vec().into() })
    }

    fn font(doc: &mut Document, file: ObjRef, name: &str) -> ObjRef {
        let mut d = Dict::new();
        d.set(b"Type".to_vec(), Object::name("Font"));
        d.set(b"BaseFont".to_vec(), Object::name(name));
        d.set(b"FontFile".to_vec(), Object::Ref(file));
        doc.add(Object::Dict(d))
    }

    #[test]
    fn repeated_candidate_keeps_the_canonical_object() {
        for index_existing in [false, true] {
            let mut doc = Document::new_empty();
            let r = doc.add(stream(b"glyphs"));
            assert_eq!(dedupe_resources(&mut doc, &[r, r], index_existing), 0);
            assert_eq!(*doc.get(r), stream(b"glyphs"));
        }
    }

    #[test]
    fn repeated_candidate_with_referrer_terminates_and_keeps_generations() {
        for index_existing in [false, true] {
            let mut doc = Document::new_empty();
            let r = ObjRef::new(20, 7);
            doc.set(r, stream(b"glyphs"));
            let s = font(&mut doc, r, "A");
            assert_eq!(dedupe_resources(&mut doc, &[r, r, s], index_existing), 0);
            assert_eq!(*doc.get(r), stream(b"glyphs"));
            assert_eq!(doc.generation(r.num), 7);
            assert_eq!(doc.get(s).as_dict().unwrap().get(b"FontFile"), Some(&Object::Ref(r)));

            let duplicate = ObjRef::new(30, 9);
            doc.set(duplicate, stream(b"glyphs"));
            let t = font(&mut doc, duplicate, "B");
            assert_eq!(dedupe_resources(&mut doc, &[r, r, s, duplicate, duplicate, t], index_existing), 1);
            assert_eq!(*doc.get(r), stream(b"glyphs"));
            assert_eq!(doc.get(t).as_dict().unwrap().get(b"FontFile"), Some(&Object::Ref(r)));
        }
    }

    #[test]
    fn merges_bottom_up_and_keeps_identity_objects() {
        let mut doc = Document::new_empty();
        let f1 = doc.add(stream(b"glyphs"));
        let f2 = doc.add(stream(b"glyphs"));
        let f3 = doc.add(stream(b"other"));
        let a = font(&mut doc, f1, "A");
        let b = font(&mut doc, f2, "A"); // equal to `a` once f2 merges into f1
        let c = font(&mut doc, f3, "A");
        let mut annot = Dict::new();
        annot.set(b"Type".to_vec(), Object::name("Annot"));
        let n1 = doc.add(Object::Dict(annot.clone()));
        let n2 = doc.add(Object::Dict(annot));
        let mut page = Dict::new();
        page.set(b"Fonts".to_vec(), Object::Array(vec![Object::Ref(a), Object::Ref(b), Object::Ref(c)]));
        let p = doc.add(Object::Dict(page));
        let removed = dedupe_resources(&mut doc, &[f1, f2, f3, a, b, c, n1, n2, p], false);
        assert_eq!(removed, 2);
        let page = doc.get(p);
        let fonts = page.as_dict().unwrap().get(b"Fonts").unwrap().as_array().unwrap().clone();
        assert_eq!(fonts, vec![Object::Ref(a), Object::Ref(a), Object::Ref(c)]);
        assert!(!doc.object_numbers().contains(&f2.num) && !doc.object_numbers().contains(&b.num));
        assert!(doc.object_numbers().contains(&n2.num), "annotations are never merged");
    }

    #[test]
    fn untyped_resources_are_found_through_resource_dictionaries() {
        let mut doc = Document::new_empty();
        let mut gs = Dict::new();
        gs.set(b"CA".to_vec(), Object::Real(0.5));
        let g1 = doc.add(Object::Dict(gs.clone()));
        let g2 = doc.add(Object::Dict(gs.clone()));
        let g3 = doc.add(Object::Dict(gs)); // not listed as a resource: left alone
        let page = |doc: &mut Document, g: ObjRef| {
            let mut ext = Dict::new();
            ext.set(b"G0".to_vec(), Object::Ref(g));
            let mut res = Dict::new();
            res.set(b"ExtGState".to_vec(), Object::Dict(ext));
            let mut p = Dict::new();
            p.set(b"Type".to_vec(), Object::name("Page"));
            p.set(b"Resources".to_vec(), Object::Dict(res));
            doc.add(Object::Dict(p))
        };
        let p1 = page(&mut doc, g1);
        let p2 = page(&mut doc, g2);
        assert_eq!(dedupe_resources(&mut doc, &[g1, g2, g3, p1, p2], false), 1);
        assert!(doc.object_numbers().contains(&g3.num));
        let nums = doc.object_numbers();
        assert!(nums.contains(&p1.num) && nums.contains(&p2.num), "pages are never merged");
        assert_eq!(doc.get(p1), doc.get(p2), "both pages now use the one graphics state");
    }

    fn image(doc: &mut Document, colour_space: Object) -> ObjRef {
        let mut d = Dict::new();
        d.set(b"Subtype".to_vec(), Object::name("Image"));
        d.set(b"ColorSpace".to_vec(), colour_space);
        doc.add(Object::Stream(Stream { dict: d, raw: b"pixels".to_vec().into() }))
    }

    #[test]
    fn references_to_plain_values_compare_as_the_values() {
        // ImageMagick writes `/ColorSpace 10 0 R` with `10 0 obj /DeviceRGB`, one per file (#878).
        let mut doc = Document::new_empty();
        let rgb1 = doc.add(Object::name("DeviceRGB"));
        let rgb2 = doc.add(Object::name("DeviceRGB"));
        let grey = doc.add(Object::name("DeviceGray"));
        let a = image(&mut doc, Object::Ref(rgb1));
        let b = image(&mut doc, Object::Ref(rgb2));
        let c = image(&mut doc, Object::name("DeviceRGB")); // written directly: the same image
        let d = image(&mut doc, Object::Ref(grey)); // same pixels, another colour space
        let mut page = Dict::new();
        page.set(b"Images".to_vec(), Object::Array([a, b, c, d].map(Object::Ref).to_vec()));
        let p = doc.add(Object::Dict(page));
        assert_eq!(dedupe_resources(&mut doc, &[rgb1, rgb2, grey, a, b, c, d, p], false), 2);
        let page = doc.get(p);
        let images = page.as_dict().unwrap().get(b"Images").unwrap().as_array().unwrap().clone();
        assert_eq!(images, [a, a, a, d].map(Object::Ref).to_vec());
        let nums = doc.object_numbers();
        assert!(nums.contains(&rgb1.num) && nums.contains(&rgb2.num), "the values themselves are never merged");
    }

    #[test]
    fn existing_objects_are_targets_but_never_changed() {
        let mut doc = Document::new_empty();
        let old = doc.add(stream(b"icc"));
        let new = doc.add(stream(b"icc"));
        let mut holder = Dict::new();
        holder.set(b"CS".to_vec(), Object::Array(vec![Object::name("ICCBased"), Object::Ref(new)]));
        let h = doc.add(Object::Dict(holder));
        assert_eq!(dedupe_resources(&mut doc, &[new, h], true), 1);
        assert!(doc.object_numbers().contains(&old.num));
        let cs = doc.get(h).as_dict().unwrap().get(b"CS").unwrap().clone();
        assert_eq!(cs, Object::Array(vec![Object::name("ICCBased"), Object::Ref(old)]));
    }

    #[test]
    fn indirect_resource_category_and_resources_dictionaries_merge() {
        let mut doc = Document::new_empty();
        let mut gs = Dict::new();
        gs.set(b"CA".to_vec(), Object::Real(0.5));
        let g1 = doc.add(Object::Dict(gs.clone()));
        let g2 = doc.add(Object::Dict(gs));

        let page_with_indirect_res = |doc: &mut Document, g: ObjRef| {
            let mut ext = Dict::new();
            ext.set(b"G0".to_vec(), Object::Ref(g));
            let ext_ref = doc.add(Object::Dict(ext));
            let mut res = Dict::new();
            res.set(b"ExtGState".to_vec(), Object::Ref(ext_ref));
            let res_ref = doc.add(Object::Dict(res));
            let mut p = Dict::new();
            p.set(b"Type".to_vec(), Object::name("Page"));
            p.set(b"Resources".to_vec(), Object::Ref(res_ref));
            let p_ref = doc.add(Object::Dict(p));
            (ext_ref, res_ref, p_ref)
        };
        let (ext1, res1, p1) = page_with_indirect_res(&mut doc, g1);
        let (ext2, res2, p2) = page_with_indirect_res(&mut doc, g2);
        assert_eq!(dedupe_resources(&mut doc, &[g1, g2, ext1, res1, p1, ext2, res2, p2], false), 3);
        assert_eq!(doc.get(p1).as_dict().unwrap().get(b"Resources"), Some(&Object::Ref(res1)));
        assert_eq!(doc.get(p2).as_dict().unwrap().get(b"Resources"), Some(&Object::Ref(res1)));
        assert_eq!(doc.get(res1).as_dict().unwrap().get(b"ExtGState"), Some(&Object::Ref(ext1)));

        // Distinct font maps (`F1` and `F10` with different fonts on one page vs the same on another)
        // deduplicate identical fonts while preserving distinct `F1`/`F10` entries.
        let ff1 = doc.add(stream(b"font-f1"));
        let ff10 = doc.add(stream(b"font-f10"));
        let f1_a = font(&mut doc, ff1, "Helvetica");
        let f10_a = font(&mut doc, ff10, "Courier");
        let f1_b = font(&mut doc, ff1, "Helvetica");
        let f10_b = font(&mut doc, ff10, "Times-Roman");
        let mut fmap_a = Dict::new();
        fmap_a.set(b"F1".to_vec(), Object::Ref(f1_a));
        fmap_a.set(b"F10".to_vec(), Object::Ref(f10_a));
        let fmap_a_ref = doc.add(Object::Dict(fmap_a));
        let mut fmap_b = Dict::new();
        fmap_b.set(b"F1".to_vec(), Object::Ref(f1_b));
        fmap_b.set(b"F10".to_vec(), Object::Ref(f10_b));
        let fmap_b_ref = doc.add(Object::Dict(fmap_b));
        assert_eq!(dedupe_resources(&mut doc, &[f1_a, f10_a, f1_b, f10_b, fmap_a_ref, fmap_b_ref], false), 1);
        assert_eq!(doc.get(fmap_b_ref).as_dict().unwrap().get(b"F1"), Some(&Object::Ref(f1_a)));
        assert_eq!(doc.get(fmap_b_ref).as_dict().unwrap().get(b"F10"), Some(&Object::Ref(f10_b)));
    }
}
