//! A page's content streams rewritten one at a time: each stream keeps its own dictionary
//! (and so its marks, such as `/PCMark`), and only the streams that changed are replaced.

use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use crate::EditError;

/// The decoded content streams of one page, in drawing order.
pub(crate) struct PageStreams {
    /// Each stream's object and dictionary.
    entries: Vec<(ObjRef, Dict)>,
    /// Each stream's decoded data, in the same order.
    pub(crate) data: Vec<Vec<u8>>,
}

impl PageStreams {
    /// The streams of `page_dict`'s `/Contents`. `None` when one of them is not a stream or
    /// cannot be decoded: rewriting the others would draw the page differently, so the page is
    /// left alone. A page without content has no streams.
    pub(crate) fn read(doc: &Document, page_dict: &Dict) -> Option<Self> {
        let mut streams = Self { entries: Vec::new(), data: Vec::new() };
        let Some(contents) = page_dict.get(b"Contents") else { return Some(streams) };
        let resolved = doc.resolve(contents);
        let source = resolved.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(contents));
        streams.entries.reserve(source.len());
        streams.data.reserve(source.len());
        for item in source {
            let id = item.as_ref()?;
            let stored = doc.get(id);
            let Object::Stream(stream) = stored.as_ref() else { return None };
            streams.data.push(stream.decoded().ok()?);
            streams.entries.push((id, stream.dict.clone()));
        }
        Some(streams)
    }

    /// Put `new` in place of the streams that changed (`None` keeps a stream as it is). Each
    /// replacement is a new object with the old dictionary (minus its encoding), so a stream
    /// another page shares is not touched. Returns whether anything changed.
    pub(crate) fn write(self, doc: &mut Document, page: ObjRef, new: Vec<Option<Vec<u8>>>) -> Result<bool, EditError> {
        if !new.iter().any(Option::is_some) {
            return Ok(false);
        }
        if doc.get(page).as_dict().is_none() {
            return Err(EditError::Invalid("page is not a dictionary".into()));
        }
        let mut entries = Vec::with_capacity(self.entries.len());
        let mut updates = new.into_iter();
        for (old, mut dictionary) in self.entries {
            let id = if let Some(bytes) = updates.next().flatten() {
                for key in [b"Filter".as_slice(), b"Length", b"DL", b"DecodeParms"] {
                    dictionary.remove(key);
                }
                doc.add(Object::Stream(Stream::flate(dictionary, &bytes)))
            } else {
                old
            };
            entries.push(Object::Ref(id));
        }
        let contents = if entries.len() == 1 { entries.swap_remove(0) } else { Object::Array(entries) };
        doc.update_dict(page, |dict| dict.set(b"Contents".to_vec(), contents))?;
        Ok(true)
    }
}

/// Find indirect drawing resources which must be preserved for other users during a page edit.
pub(super) fn shared_drawings(doc: &Document, pages: &[usize], include_glyphs_and_patterns: bool) -> std::collections::HashSet<ObjRef> {
    use std::collections::HashSet;
    let selected: HashSet<_> = pages.iter().copied().collect();
    let mut visited = HashSet::new();
    let mut queue = Vec::new();
    let enqueue_entries = |dict: &Dict, queue: &mut Vec<ObjRef>| queue.extend(dict.iter().filter_map(|(_, v)| v.as_ref()));
    let resources = |owner: &Dict, queue: &mut Vec<ObjRef>| {
        let Some(res) = owner.get(b"Resources").map(|v| doc.resolve(v)) else { return };
        let Some(res) = res.as_dict() else { return };
        for (key, value) in res.iter() {
            let name = key.as_slice();
            if name != b"XObject" && !(include_glyphs_and_patterns && matches!(name, b"Pattern" | b"Font")) {
                continue;
            }
            let category = doc.resolve(value);
            let Some(entries) = category.as_dict() else { continue };
            if name != b"Font" {
                enqueue_entries(entries, queue);
                continue;
            }
            for (_, font) in entries.iter() {
                let font = doc.resolve(font);
                if let Some(procs) = font.as_dict().and_then(|d| d.get(b"CharProcs")).map(|v| doc.resolve(v))
                    && let Some(dict) = procs.as_dict()
                {
                    enqueue_entries(dict, queue);
                }
            }
        }
    };
    for (index, page) in crate::page_list(doc).into_iter().enumerate() {
        if selected.contains(&index) {
            if !include_glyphs_and_patterns {
                continue;
            }
        } else {
            resources(&page.dict, &mut queue);
        }
        let Some(annotations) = page.dict.get(b"Annots").map(|v| doc.resolve(v)) else { continue };
        for annotation in annotations.as_array().into_iter().flatten() {
            let annotation = doc.resolve(annotation);
            let Some(ap) = annotation.as_dict().and_then(|d| d.get(b"AP")).map(|v| doc.resolve(v)) else { continue };
            for (_, value) in ap.as_dict().into_iter().flat_map(Dict::iter) {
                match &*doc.resolve(value) {
                    Object::Dict(states) => enqueue_entries(states, &mut queue),
                    _ => queue.extend(value.as_ref()),
                }
            }
        }
    }
    while let Some(id) = queue.pop() {
        if visited.insert(id)
            && let Object::Stream(stream) = &*doc.get(id)
        {
            resources(&stream.dict, &mut queue);
        }
    }
    visited
}
