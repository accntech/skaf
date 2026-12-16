//! Implementation limits checked by PDF/A, including numbers in content streams.

use std::collections::HashSet;
use std::sync::Arc;

use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream, content::ops};

const CONTAINER_DEPTH: usize = 128;
const PAGE_EDGES: &[&[u8]] = &[b"MediaBox", b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Exceeded {
    pub(crate) int: bool,
    pub(crate) real: bool,
    pub(crate) string: bool,
    pub(crate) name: bool,
}

impl Exceeded {
    fn complete(self) -> bool {
        self.int && self.real && self.string && self.name
    }

    fn observe(&mut self, visit: Visit<'_>) {
        match visit {
            Visit::Name(key) => self.name |= key.len() > 127,
            Visit::Value(Object::Name(name)) => self.name |= name.len() > 127,
            Visit::Value(Object::Int(number)) => self.int |= i32::try_from(*number).is_err(),
            Visit::Value(Object::Real(number)) => {
                let magnitude = number.abs();
                self.real |= !number.is_finite() || (magnitude != 0.0 && !(1.175e-38..=3.403e38).contains(&magnitude));
            }
            Visit::Value(Object::String(text)) => self.string |= text.bytes.len() > 32767,
            Visit::Value(_) | Visit::Dictionary(_) => {}
        }
    }

    fn inspect(&mut self, root: Visit<'_>) {
        walk(root, 0, &mut |value| {
            self.observe(value);
            !self.complete()
        });
    }

    fn operators(&mut self, source: &[u8]) {
        for operation in ops(source) {
            for operand in &operation.operands {
                self.inspect(Visit::Value(operand));
            }
            if let Some((image, _)) = &operation.inline {
                self.inspect(Visit::Dictionary(image));
            }
            if self.complete() {
                break;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Visit<'a> {
    Name(&'a [u8]),
    Value(&'a Object),
    Dictionary(&'a Dict),
}

fn walk<'a>(root: Visit<'a>, depth: usize, visit: &mut impl FnMut(Visit<'a>) -> bool) -> bool {
    if depth > CONTAINER_DEPTH {
        return true;
    }
    if !visit(root) {
        return false;
    }
    let members = match root {
        Visit::Value(Object::Array(items)) => return items.iter().all(|item| walk(Visit::Value(item), depth + 1, visit)),
        Visit::Dictionary(dict) | Visit::Value(Object::Dict(dict)) => dict,
        Visit::Value(Object::Stream(stream)) => &stream.dict,
        _ => return true,
    };
    members.iter().all(|(name, member)| visit(Visit::Name(name)) && walk(Visit::Value(member), depth + 1, visit))
}

fn resolve<T>(doc: &Document, object: &Object, read: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { read(&doc.resolve(object)) } else { read(object) }
}

#[cfg(test)]
fn exceeded(doc: &Document, objects: &[(ObjRef, Arc<Object>)], content: &HashSet<ObjRef>) -> Exceeded {
    exceeded_on_pages(doc, objects, content, &baya_pdf_model::pages(doc))
}

pub(crate) fn exceeded_on_pages(
    doc: &Document,
    objects: &[(ObjRef, Arc<Object>)],
    content: &HashSet<ObjRef>,
    pages: &[baya_pdf_model::Page],
) -> Exceeded {
    let mut found = Exceeded::default();
    found.inspect(Visit::Dictionary(doc.trailer()));
    for (_, object) in objects {
        if found.complete() {
            return found;
        }
        found.inspect(Visit::Value(object));
    }

    let mut budget = DecodeBudget::new(256 << 20, 0);
    let mut consumed = HashSet::new();
    let mut joined = Vec::new();
    for page in pages {
        if found.complete() || budget.remaining() == 0 {
            return found;
        }
        let Some(source) = page.dict.get(b"Contents") else { continue };
        joined.clear();
        let mut append = |entry: &Object| {
            if let Some((reference, value)) = follow(doc, entry) {
                consumed.insert(reference);
                if let Object::Stream(stream) = &*value
                    && let Ok(buffer) = budget.decode(stream)
                {
                    joined.extend_from_slice(&buffer);
                    joined.push(b' ');
                }
            }
        };
        resolve(doc, source, |resolved| match resolved {
            Object::Array(list) => list.iter().for_each(&mut append),
            _ => append(source),
        });
        found.operators(&joined);
    }
    for (reference, object) in objects {
        if found.complete() || budget.remaining() == 0 {
            break;
        }
        if let Object::Stream(stream) = &**object
            && !consumed.contains(reference)
            && (content.contains(reference) || super::is_content(&stream.dict))
            && let Ok(bytes) = budget.decode(stream)
        {
            found.operators(&bytes);
        }
    }
    found
}

fn follow(doc: &Document, object: &Object) -> Option<(ObjRef, Arc<Object>)> {
    let mut reference = object.as_ref()?;
    for _ in 0..33 {
        let target = doc.get(reference);
        match &*target {
            Object::Ref(next) => reference = *next,
            _ => return Some((reference, target)),
        }
    }
    None
}

pub(crate) fn page_box_out_of_range(doc: &Document, page: &Dict) -> bool {
    PAGE_EDGES.iter().filter_map(|key| page.get(key)).any(|entry| {
        resolve(doc, entry, |entry| {
            let Some(array) = entry.as_array() else { return false };
            let mut coordinates = array.iter().filter_map(|number| resolve(doc, number, Object::as_f64));
            let mut corners = [0.0; 4];
            for number in &mut corners {
                let Some(real) = coordinates.next() else { return false };
                *number = real;
            }
            if coordinates.next().is_some() {
                return false;
            }
            let [left, bottom, right, top] = corners;
            [(right - left).abs(), (top - bottom).abs()].into_iter().any(|side| !(3.0..=14400.0).contains(&side))
        })
    })
}

struct Cmaps<'a> {
    doc: &'a Document,
    examined: HashSet<ObjRef>,
    bytes: DecodeBudget,
}

impl Cmaps<'_> {
    fn check(&mut self, mut entry: Object) -> bool {
        for _ in 0..8 {
            if self.bytes.remaining() == 0 {
                return false;
            }
            let owned;
            let stream = match &entry {
                Object::Ref(_) => {
                    let Some((reference, resolved)) = follow(self.doc, &entry) else { return false };
                    if !self.examined.insert(reference) {
                        return false;
                    }
                    owned = resolved;
                    let Object::Stream(stream) = &*owned else { return false };
                    stream
                }
                Object::Stream(stream) => stream,
                _ => return false,
            };
            if self.exceeds(stream) {
                return true;
            }
            let Some(next) = stream.dict.get(b"UseCMap") else { return false };
            entry = next.clone();
        }
        false
    }

    fn exceeds(&mut self, stream: &Stream) -> bool {
        self.bytes.decode(stream).is_ok_and(|data| maps_past_limit(&data))
    }
}

fn maps_past_limit(data: &[u8]) -> bool {
    ops(data).any(|op| match op.op.as_slice() {
        b"endcidrange" | b"endnotdefrange" => {
            let sequential = op.op == b"endcidrange";
            op.operands.as_chunks::<3>().0.iter().any(|[first, last, start]| {
                let span = match (code(first), code(last)) {
                    (Some((a, size)), Some((b, length))) if size == length && b >= a => b - a,
                    _ => return false,
                };
                cid(start).is_some_and(|start| start.saturating_add(if sequential { span } else { 0 }) > 65535)
            })
        }
        b"endcidchar" | b"endnotdefchar" => {
            op.operands.as_chunks::<2>().0.iter().any(|[from, to]| code(from).is_some() && cid(to).is_some_and(|value| value > 65535))
        }
        _ => false,
    })
}

fn code(entry: &Object) -> Option<(u64, usize)> {
    let bytes = &entry.as_string()?.bytes;
    if !(1..=4).contains(&bytes.len()) {
        return None;
    }
    let mut word = [0; 4];
    word[4 - bytes.len()..].copy_from_slice(bytes);
    Some((u64::from(u32::from_be_bytes(word)), bytes.len()))
}

fn cid(entry: &Object) -> Option<u64> {
    match entry {
        Object::Int(number) => u64::try_from(*number).ok(),
        _ => code(entry).map(|(number, _)| number),
    }
}

pub(crate) fn cid_over_limit(doc: &Document, objects: &[(ObjRef, Arc<Object>)]) -> bool {
    let mut maps = Cmaps { doc, examined: HashSet::new(), bytes: DecodeBudget::new(16 << 20, 0) };
    for (_, object) in objects {
        if !walk(Visit::Value(object), 0, &mut |entry| {
            let Visit::Value(Object::Dict(font)) = entry else { return true };
            let type0 = font.get(b"Subtype").is_some_and(|entry| resolve(doc, entry, |entry| entry.as_name() == Some(b"Type0")));
            !type0 || !font.get(b"Encoding").is_some_and(|source| matches!(source, Object::Ref(_) | Object::Stream(_)) && maps.check(source.clone()))
        }) {
            return true;
        }
        if maps.bytes.remaining() == 0 {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use craft_pdf::cos::{Dict, Document, Object, Stream};

    use super::{Exceeded, cid_over_limit, exceeded, maps_past_limit};
    use crate::objects;

    #[test]
    fn cmap_limit_checks_notdef_mappings_and_chained_or_direct_cmaps() {
        assert!(maps_past_limit(b"<0000> 65536 endnotdefchar"));
        assert!(maps_past_limit(b"<0000> <0010> 65536 endnotdefrange"));
        // An inverted range (high < low) or mismatched byte lengths does not map any valid character code.
        assert!(!maps_past_limit(b"<0010> <0000> 65535 endcidrange"));
        assert!(!maps_past_limit(b"<0010> <0000> 65536 endnotdefrange"));
        assert!(!maps_past_limit(b"<00> <0010> 65535 endcidrange"));
        assert!(!maps_past_limit(b"<> 65536 endcidchar"));
        assert!(maps_past_limit(b"<0000> <0002> 65534 endcidrange"));
        assert!(!maps_past_limit(b"<0000> <0002> 65533 endcidrange"));

        let mut doc = Document::new_empty();
        let subtype_ref = doc.add(Object::name("Type0"));
        let base_cmap = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"<0000> 70000 endcidchar".to_vec())));
        let base_alias = doc.add(Object::Ref(base_cmap));
        let mut child_dict = Dict::new();
        child_dict.set(b"UseCMap".to_vec(), Object::Ref(base_alias));
        let child_cmap = doc.add(Object::Stream(Stream::from_raw(child_dict, b"<0000> 1 endcidchar".to_vec())));
        let child_alias = doc.add(Object::Ref(child_cmap));

        // Inline Type 0 font inside a resource dictionary with indirect /Subtype and chained /Encoding + /UseCMap.
        let mut font = Dict::new();
        font.set(b"Type".to_vec(), Object::name("Font"));
        font.set(b"Subtype".to_vec(), Object::Ref(subtype_ref));
        font.set(b"Encoding".to_vec(), Object::Ref(child_alias));
        let mut font_res = Dict::new();
        font_res.set(b"F1".to_vec(), Object::Dict(font));
        let mut res = Dict::new();
        res.set(b"Font".to_vec(), Object::Dict(font_res));
        doc.add(Object::Dict(res));
        assert!(cid_over_limit(&doc, &objects(&doc)));

        let mut direct_doc = Document::new_empty();
        let mut direct_font = Dict::new();
        direct_font.set(b"Subtype".to_vec(), Object::name("Type0"));
        direct_font.set(b"Encoding".to_vec(), Object::Stream(Stream::from_raw(Dict::new(), b"<0000> 70000 endcidchar".to_vec())));
        direct_doc.add(Object::Dict(direct_font));
        assert!(cid_over_limit(&direct_doc, &objects(&direct_doc)));

        // Reference cycles and UseCMap cycles terminate cleanly.
        let mut cycle_doc = Document::new_empty();
        let cycle_ref = cycle_doc.add(Object::Null);
        cycle_doc.set(cycle_ref, Object::Ref(cycle_ref));
        let mut cmap_a_dict = Dict::new();
        let cmap_a = cycle_doc.add(Object::Null);
        cmap_a_dict.set(b"UseCMap".to_vec(), Object::Ref(cmap_a));
        cycle_doc.set(cmap_a, Object::Stream(Stream::from_raw(cmap_a_dict, b"<0000> 1 endcidchar".to_vec())));
        for enc in [cycle_ref, cmap_a] {
            let mut f = Dict::new();
            f.set(b"Subtype".to_vec(), Object::name("Type0"));
            f.set(b"Encoding".to_vec(), Object::Ref(enc));
            cycle_doc.add(Object::Dict(f));
        }
        assert!(!cid_over_limit(&cycle_doc, &objects(&cycle_doc)));
    }

    #[test]
    fn exceeded_joins_chained_indirect_page_contents() {
        let mut doc = Document::new_empty();
        let s1 = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"3000000000 ".to_vec())));
        let mut s1_alias = s1;
        for _ in 0..32 {
            s1_alias = doc.add(Object::Ref(s1_alias));
        }
        let s2 = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"0 Td".to_vec())));
        let s2_alias = doc.add(Object::Ref(s2));
        let arr = doc.add(Object::Array(vec![Object::Ref(s1_alias), Object::Ref(s2_alias)]));
        let arr_alias = doc.add(Object::Ref(arr));

        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Contents".to_vec(), Object::Ref(arr_alias));
        let page_ref = doc.add(Object::Dict(page));

        let mut pages = Dict::new();
        pages.set(b"Type".to_vec(), Object::name("Pages"));
        pages.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page_ref)]));
        pages.set(b"Count".to_vec(), Object::Int(1));
        let pages_ref = doc.add(Object::Dict(pages));

        let mut catalog = Dict::new();
        catalog.set(b"Type".to_vec(), Object::name("Catalog"));
        catalog.set(b"Pages".to_vec(), Object::Ref(pages_ref));
        let cat_ref = doc.add(Object::Dict(catalog));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat_ref));

        assert_eq!(exceeded(&doc, &objects(&doc), &HashSet::new()), Exceeded { int: true, ..Exceeded::default() });
    }
}
