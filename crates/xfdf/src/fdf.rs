//! Read and write FDF interchange without importing the source document's pages.

use std::{collections::VecDeque, sync::Arc};

use craft_pdf::cos::{CosError, Stream, serialize};

use super::common::{MAX_DEPTH, rect_strict, text_of};
use super::xfdf::{add_popup, apply_values, find_by_name, place};
use super::*;

pub(crate) const MAX_FDF_OBJECTS: usize = 100_000;
pub(crate) const MAX_FDF_BYTES: usize = 64 << 20;
const MAX_IMPORT_OBJECTS: usize = 1_000_000;
const MAX_IMPORT_DEPTH: usize = 256;

// ISO 32000-2 §12.7.8.3.4 annotation dictionary transfer omits page and
// relationship pointers. Application-owned appearance data is kept for stamps.
fn fdf_annot_skip_key(key: &[u8], is_stamp: bool) -> bool {
    match key {
        b"P" | b"Popup" | b"IRT" | b"Parent" | b"FS" | b"Sound" => true,
        b"AP" => !is_stamp,
        _ => false,
    }
}

fn known(subtype: &[u8]) -> bool {
    SUBTYPES.iter().any(|(pdf, _)| pdf.as_bytes() == subtype)
}

/// Keep direct arrays and dictionaries borrowed; own only the parser's indirect handles.
enum View<'a> {
    Direct(&'a Object),
    Parsed(Arc<Object>),
}

impl<'a> View<'a> {
    fn open(document: &Document, value: &'a Object) -> Self {
        if matches!(value, Object::Ref(_)) { Self::Parsed(document.resolve(value)) } else { Self::Direct(value) }
    }

    fn get(&self) -> &Object {
        match self {
            Self::Direct(value) => value,
            Self::Parsed(value) => value.as_ref(),
        }
    }
}

struct Export<'a> {
    source: &'a Document,
    page_ids: HashSet<ObjRef>,
    remapped: HashMap<ObjRef, ObjRef>,
    queue: VecDeque<(ObjRef, ObjRef)>,
    indirect: Vec<Option<Object>>,
    nodes: usize,
    bytes: usize,
}

impl<'a> Export<'a> {
    fn new(source: &'a Document) -> Self {
        Self {
            source,
            page_ids: HashSet::new(),
            remapped: HashMap::new(),
            queue: VecDeque::new(),
            indirect: Vec::new(),
            nodes: MAX_FDF_OBJECTS,
            bytes: MAX_FDF_BYTES,
        }
    }

    fn reserve(&mut self, nodes: usize, bytes: usize) -> Result<(), DataError> {
        self.nodes = self.nodes.checked_sub(nodes).ok_or(DataError::ExportLimit("100,000 values"))?;
        self.bytes = self.bytes.checked_sub(bytes).ok_or(DataError::ExportLimit("64 MiB data"))?;
        Ok(())
    }

    fn number(&mut self) -> Result<ObjRef, DataError> {
        if self.indirect.len() == MAX_FDF_OBJECTS {
            return Err(DataError::ExportLimit("100,000 objects"));
        }
        self.reserve(0, 100)?;
        let id = ObjRef::new(self.indirect.len() as u32 + 2, 0);
        self.indirect.push(None);
        Ok(id)
    }

    fn save(&mut self, id: ObjRef, value: Object) -> Result<(), DataError> {
        let slot = self.indirect.get_mut(id.num as usize - 2).ok_or_else(|| DataError::Malformed("FDF object was not reserved".into()))?;
        *slot = Some(value);
        Ok(())
    }

    fn register(&mut self, source: ObjRef) -> Result<ObjRef, DataError> {
        if let Some(id) = self.remapped.get(&source) {
            return Ok(*id);
        }
        let id = self.number()?;
        self.remapped.insert(source, id);
        self.queue.push_back((source, id));
        Ok(id)
    }

    fn page_type(&self, object: &Dict) -> Result<bool, DataError> {
        let Some(mut kind) = object.get(b"Type").map(View::Direct) else { return Ok(false) };
        let mut visited = HashSet::new();
        loop {
            match kind.get() {
                Object::Name(name) => return Ok(matches!(name.as_slice(), b"Page" | b"Pages")),
                Object::Ref(id) if self.source.generation(id.num) == id.generation && visited.insert(*id) => {
                    if visited.len() > MAX_DEPTH {
                        return Err(DataError::ExportLimit("64 Type reference levels"));
                    }
                    kind = View::Parsed(self.source.get(*id));
                }
                _ => return Ok(false),
            }
        }
    }

    fn copy(&mut self, value: &Object, depth: usize) -> Result<Object, DataError> {
        if depth > MAX_DEPTH {
            return Err(DataError::ExportLimit("64 direct nesting levels"));
        }
        self.reserve(1, 330)?;
        let rewritten = match value {
            Object::Ref(id) => Object::Ref(self.register(*id)?),
            Object::Array(items) => {
                if items.len() > self.nodes {
                    return Err(DataError::ExportLimit("100,000 values"));
                }
                Object::Array(items.iter().map(|item| self.copy(item, depth + 1)).collect::<Result<_, _>>()?)
            }
            Object::Dict(dict) if self.page_type(dict)? => Object::Null,
            Object::Dict(dict) => Object::Dict(self.dictionary(dict, depth, |_| true)?),
            Object::Stream(_) => return Err(DataError::Malformed("FDF export encountered a direct stream".into())),
            leaf => {
                let bytes = match leaf {
                    Object::String(text) => text.bytes.len().saturating_mul(4),
                    Object::Name(name) => name.len().saturating_mul(3),
                    _ => 0,
                };
                self.reserve(0, bytes)?;
                leaf.clone()
            }
        };
        Ok(rewritten)
    }

    fn dictionary(&mut self, dict: &Dict, depth: usize, mut include: impl FnMut(&[u8]) -> bool) -> Result<Dict, DataError> {
        let mut result = Dict::new();
        for (key, value) in dict.iter().filter(|(key, _)| include(key)) {
            self.reserve(0, key.len().saturating_mul(3).saturating_add(2))?;
            result.set(key.clone(), self.copy(value, depth + 1)?);
        }
        Ok(result)
    }

    fn load_objects(&mut self) -> Result<(), DataError> {
        while let Some((old, new)) = self.queue.pop_front() {
            let parsed = if self.page_ids.contains(&old) || self.source.generation(old.num) != old.generation {
                None
            } else {
                match self.source.try_get(old.num) {
                    Ok(value) => Some(value),
                    Err(CosError::MissingObject(_)) => None,
                    Err(error) => return Err(error.into()),
                }
            };
            let value = match parsed.as_deref() {
                Some(Object::Stream(stream)) => {
                    self.reserve(0, stream.raw.len())?;
                    Object::Stream(Stream { dict: self.dictionary(&stream.dict, 0, |_| true)?, raw: stream.raw.clone() })
                }
                Some(value) => self.copy(value, 0)?,
                None => Object::Null,
            };
            self.save(new, value)?;
        }
        Ok(())
    }

    fn fields(&mut self) -> Result<Object, DataError> {
        let mut records = Vec::new();
        for field in skaf_forms::fields(self.source) {
            if matches!(field.kind, FieldKind::PushButton | FieldKind::Signature) {
                continue;
            }
            let values = &field.value;
            let count = if field.kind == FieldKind::List && values.len() > 1 { values.len() + 3 } else { 3 };
            self.reserve(count, field.name.len().saturating_mul(8).saturating_add(100))?;
            for value in values {
                self.reserve(0, value.len().saturating_mul(8).saturating_add(100))?;
            }
            let mut record = Dict::new();
            record.set(b"T".to_vec(), PdfString::text(&field.name));
            let value = match field.kind {
                FieldKind::CheckBox | FieldKind::Radio => {
                    let name = field.export_values();
                    Object::Name(skaf_forms::name_bytes(name.first().map_or("Off", String::as_str)))
                }
                FieldKind::List if values.len() > 1 => Object::Array(values.iter().map(|value| PdfString::text(value).into()).collect()),
                _ => PdfString::text(values.first().map_or("", String::as_str)).into(),
            };
            record.set(b"V".to_vec(), value);
            records.push(Object::Dict(record));
        }
        Ok(Object::Array(records))
    }

    fn annotations(&mut self) -> Result<Object, DataError> {
        let pages = skaf_model::pages(self.source);
        self.page_ids = pages.iter().map(|page| page.obj).collect();
        let mut arrays = Vec::new();
        let mut reserved = Vec::new();
        let mut supported = HashMap::new();
        for (page, model) in pages.iter().enumerate() {
            let array = model.dict.get(b"Annots").map(|list| View::open(self.source, list));
            if let Some(items) = array.as_ref().and_then(|view| view.get().as_array()) {
                for (index, item) in items.iter().enumerate() {
                    let check = || View::open(self.source, item).get().as_dict().and_then(|d| d.name(b"Subtype")).is_some_and(known);
                    let supported = if let Some(reference) = item.as_ref() { *supported.entry(reference).or_insert_with(check) } else { check() };
                    if supported {
                        if reserved.len() == MAX_FDF_OBJECTS {
                            return Err(DataError::ExportLimit("100,000 comments"));
                        }
                        let id = self.number()?;
                        reserved.push((page, index, id));
                        if let Some(original) = item.as_ref() {
                            self.remapped.insert(original, id);
                        }
                    }
                }
            }
            arrays.push(array);
        }

        // Snapshot the map of selected annotation ids, separate from references the
        // object copier learns as it visits a comment's appearance and metadata.
        let comment_ids = self.remapped.clone();
        let mut index = Vec::with_capacity(reserved.len());
        for (page, slot, id) in reserved {
            let value = arrays
                .get(page)
                .and_then(Option::as_ref)
                .and_then(|view| view.get().as_array())
                .and_then(|array| array.get(slot))
                .ok_or_else(|| DataError::Malformed("FDF annotation was not reserved".into()))?;
            let view = View::open(self.source, value);
            let original = view.get().as_dict().ok_or_else(|| DataError::Malformed("FDF annotation is not a dictionary".into()))?;
            self.reserve(1, 330)?;
            let stamp = original.name(b"Subtype") == Some(b"Stamp");
            let mut copied = self.dictionary(original, 0, |key| !fdf_annot_skip_key(key, stamp))?;
            if let Some(parent) = original.reference(b"IRT").and_then(|id| comment_ids.get(&id)) {
                copied.set(b"IRT".to_vec(), Object::Ref(*parent));
            }
            copied.set(b"Page".to_vec(), Object::Int(page as i64));
            self.save(id, Object::Dict(copied))?;
            index.push(Object::Ref(id));
        }
        Ok(Object::Array(index))
    }
}

pub fn export_fdf(doc: &Document, comments: bool, fields: bool, file: &str) -> Result<Vec<u8>, DataError> {
    let mut data = Export::new(doc);
    data.reserve(0, file.len().saturating_mul(8))?;
    let mut fdf = Dict::new();
    if fields {
        fdf.set(b"Fields".to_vec(), data.fields()?);
    }
    if comments {
        fdf.set(b"Annots".to_vec(), data.annotations()?);
    }
    fdf.set(b"F".to_vec(), PdfString::text(file));
    data.load_objects()?;

    let mut bytes = b"%FDF-1.2\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(data.indirect.len() + 1);
    let root = Object::Dict([(b"FDF".to_vec(), Object::Dict(fdf))].into_iter().collect());
    for (offset, value) in std::iter::once(Some(root)).chain(data.indirect).enumerate() {
        offsets.push(bytes.len());
        let _ = writeln!(bytes, "{} 0 obj", offset + 1);
        let object = value.ok_or_else(|| DataError::Malformed("FDF object was never assigned".into()))?;
        serialize(&object, &mut bytes);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let table = bytes.len();
    let _ = write!(bytes, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for start in offsets {
        let _ = writeln!(bytes, "{start:010} 00000 n ");
    }
    let _ = write!(bytes, "trailer\n<< /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
    Ok(bytes)
}

pub(crate) struct ImportBudget {
    nodes: usize,
    bytes: usize,
}

impl ImportBudget {
    pub(crate) fn new() -> Self {
        Self { nodes: MAX_IMPORT_OBJECTS, bytes: MAX_FDF_BYTES }
    }

    fn spend(&mut self, nodes: usize, bytes: usize) -> Result<(), DataError> {
        if nodes > self.nodes || bytes > self.bytes {
            return Err(DataError::Malformed(format!("the file expands past {MAX_IMPORT_OBJECTS} values or {} MiB", MAX_FDF_BYTES >> 20)));
        }
        self.nodes -= nodes;
        self.bytes -= bytes;
        Ok(())
    }
}

pub(crate) fn fdf_body(source: &Document) -> Result<Dict, DataError> {
    let root = source.root().ok_or_else(|| DataError::Malformed("FDF has no root".into()))?;
    let root = source.get(root);
    let entry = root.as_dict().and_then(|dict| dict.get(b"FDF")).ok_or(DataError::UnknownFormat)?;
    let value = View::open(source, entry);
    value.get().as_dict().cloned().ok_or(DataError::UnknownFormat)
}

pub(crate) fn walk_fdf(
    fdf: &Document,
    list: &[Object],
    prefix: &str,
    out: &mut Values,
    depth: usize,
    ancestors: &mut Vec<ObjRef>,
    budget: &mut ImportBudget,
) -> Result<(), DataError> {
    if depth > 32 {
        return Ok(());
    }
    for entry in list {
        budget.spend(1, 0)?;
        let original = entry.as_ref();
        if original.is_some_and(|id| ancestors.contains(&id)) {
            continue;
        }
        let field = View::open(fdf, entry);
        let Some(dict) = field.get().as_dict() else { continue };
        let Some(segment) = dict.get(b"T").and_then(|value| fdf.resolve(value).as_string().map(PdfString::to_text)) else { continue };
        let length = prefix.len().saturating_add(usize::from(!prefix.is_empty())).saturating_add(segment.len());
        budget.spend(0, length)?;
        let full = if prefix.is_empty() { segment } else { format!("{prefix}.{segment}") };
        if let Some(entry) = dict.get(b"V") {
            let resolved = View::open(fdf, entry);
            let mut values = Vec::new();
            let mut push = |text: String| {
                budget.spend(1, text.len())?;
                values.push(text);
                Ok::<_, DataError>(())
            };
            match resolved.get() {
                Object::String(text) => push(text.to_text())?,
                Object::Name(name) => push(skaf_forms::name_text(name))?,
                Object::Array(items) => {
                    for item in items {
                        budget.spend(1, 0)?;
                        if let Some(text) = View::open(fdf, item).get().as_string() {
                            let text = text.to_text();
                            budget.spend(1, text.len())?;
                            values.push(text);
                        }
                    }
                }
                _ => {}
            }
            out.push((full.clone(), values));
        }
        if let Some(kids) = dict.get(b"Kids").map(|item| View::open(fdf, item))
            && let Some(kids) = kids.get().as_array()
        {
            ancestors.extend(original);
            let walked = walk_fdf(fdf, kids, &full, out, depth + 1, ancestors, budget);
            if original.is_some() {
                ancestors.pop();
            }
            walked?;
        }
    }
    Ok(())
}

struct Import<'a> {
    source: &'a Document,
    target: &'a mut Document,
    budget: ImportBudget,
    stack: HashSet<ObjRef>,
    streams: HashMap<ObjRef, ObjRef>,
}

impl Import<'_> {
    fn dictionary(&mut self, input: &Dict, level: usize, keep: impl Fn(&[u8]) -> bool) -> Result<Dict, DataError> {
        let mut result = Dict::new();
        for (key, value) in input.iter() {
            if keep(key) {
                self.budget.spend(0, key.len())?;
                result.set(key.clone(), self.value(value, level + 1)?);
            }
        }
        Ok(result)
    }

    fn value(&mut self, value: &Object, level: usize) -> Result<Object, DataError> {
        if level > MAX_IMPORT_DEPTH {
            return Err(DataError::Malformed(format!("a comment's objects nest more than {MAX_IMPORT_DEPTH} levels deep")));
        }
        self.budget.spend(1, 0)?;
        match value {
            Object::Ref(id) => {
                if let Some(mapped) = self.streams.get(id) {
                    return Ok(Object::Ref(*mapped));
                }
                if !self.stack.insert(*id) {
                    return Ok(Object::Null);
                }
                let value = self.source.get(*id);
                let result = if let Object::Stream(stream) = value.as_ref() {
                    self.budget.spend(0, stream.raw.len())?;
                    let dict = self.dictionary(&stream.dict, level + 1, |key| key != b"Length")?;
                    let mapped = self.target.add(Stream { dict, raw: stream.raw.clone() });
                    self.streams.insert(*id, mapped);
                    Ok(Object::Ref(mapped))
                } else {
                    self.value(&value, level + 1)
                };
                self.stack.remove(id);
                result
            }
            Object::Array(items) => items.iter().map(|child| self.value(child, level + 1)).collect::<Result<_, _>>().map(Object::Array),
            Object::Dict(dict) => {
                if dict.get(b"Type").is_some_and(|kind| matches!(self.source.resolve(kind).as_name(), Some(b"Page" | b"Pages"))) {
                    Ok(Object::Null)
                } else {
                    self.dictionary(dict, level, |_| true).map(Object::Dict)
                }
            }
            Object::Stream(_) => Ok(Object::Null),
            leaf => {
                self.budget.spend(
                    0,
                    match leaf {
                        Object::String(text) => text.bytes.len(),
                        Object::Name(name) => name.len(),
                        _ => 0,
                    },
                )?;
                Ok(leaf.clone())
            }
        }
    }
}

pub(crate) fn import_fdf(target: &mut Document, bytes: &[u8]) -> Result<Report, DataError> {
    if bytes.len() > MAX_FDF_BYTES {
        return Err(DataError::Malformed("FDF exceeds 64 MiB".into()));
    }
    let source = pdf_document(bytes)?;
    let body = fdf_body(&source)?;
    let mut copy = Import { source: &source, target, budget: ImportBudget::new(), stack: HashSet::new(), streams: HashMap::new() };
    let mut values = Vec::new();
    if let Some(fields) = body.get(b"Fields").map(|entry| View::open(&source, entry))
        && let Some(entries) = fields.get().as_array()
    {
        walk_fdf(&source, entries, "", &mut values, 0, &mut Vec::new(), &mut copy.budget)?;
    }

    let pages = skaf_model::pages(copy.target);
    let mut placed = HashMap::new();
    let mut pending = HashMap::new();
    let mut report = Report::default();
    if let Some(array) = body.get(b"Annots").map(|entry| View::open(&source, entry))
        && let Some(items) = array.get().as_array()
    {
        for entry in items {
            copy.budget.spend(1, 0)?;
            let object = View::open(&source, entry);
            let Some(annot) = object.get().as_dict() else { continue };
            let page = annot
                .get(b"Page")
                .and_then(|item| source.resolve(item).as_int())
                .and_then(|number| usize::try_from(number).ok())
                .and_then(|index| pages.get(index))
                .map(|p| p.obj);
            let Some(page) = page else { continue };
            let kind = annot.get(b"Subtype").map(|item| source.resolve(item));
            let Some(kind) = kind.as_ref().and_then(|item| item.as_name()).filter(|sub| known(sub)) else { continue };
            if annot.contains(b"A") || annot.contains(b"AA") {
                report.actions_dropped.push(text_of(&source, annot, b"NM").unwrap_or_else(|| "comment".into()));
            }
            copy.stack.extend(entry.as_ref());
            let keep = |key: &[u8]| !matches!(key, b"AA" | b"A" | b"P" | b"Popup" | b"IRT" | b"Page") && !(kind == b"Redact" && key == b"AP");
            let mut dict = copy.dictionary(annot, 0, keep)?;
            dict.set(b"P".to_vec(), Object::Ref(page));
            copy.stack.clear();
            let new = place(copy.target, page, dict)?;
            pending.remove(&new);
            if let Some(old) = entry.as_ref() {
                placed.insert(old, new);
            }
            if let Some(parent) = annot.get(b"IRT") {
                let name = source.resolve(parent).as_dict().and_then(|d| text_of(&source, d, b"NM"));
                pending.insert(new, (parent.as_ref(), name));
            }
            if let Some(popup) = annot.get(b"Popup").map(|item| source.resolve(item))
                && let Some(popup) = popup.as_dict()
                && let Some(rect) = rect_strict(&source, popup.get(b"Rect"))
            {
                let open = popup.get(b"Open").is_some_and(|obj| matches!(source.resolve(obj).as_ref(), Object::Bool(true)));
                add_popup(copy.target, page, new, &rect, open)?;
            }
            report.comments += 1;
        }
    }

    for (child, (original, name)) in pending {
        let parent = original.and_then(|id| placed.get(&id).copied()).or_else(|| name.as_deref().and_then(|key| find_by_name(copy.target, key)));
        if let Some(parent) = parent.filter(|&id| id != child) {
            copy.target.update_dict(child, |dict| dict.set(b"IRT".to_vec(), Object::Ref(parent)))?;
        }
    }
    apply_values(copy.target, &values, &mut report);
    Ok(report)
}
