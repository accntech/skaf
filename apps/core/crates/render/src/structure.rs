//! Read-only Skaf inspection. Resolve only reachable objects, preserving
//! generations. Page walks allocate one iterator per tree level.
use craft_pdf::cos::{Document, Object as CosObject};
use lopdf::{Dictionary, Error, Object, ObjectId, Result};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
pub(crate) trait Structure {
    fn trailer(&self) -> &Dictionary;
    fn get_object(&self, id: ObjectId) -> Result<&Object>;
    fn encrypted(&self) -> bool;
    fn dereference<'a>(&'a self, mut object: &'a Object) -> Result<(Option<ObjectId>, &'a Object)> {
        let mut last = None;
        let mut left = 128usize;
        while let Object::Reference(r) = object {
            if last == Some(*r) {
                return Err(Error::ReferenceCycle(*r));
            }
            left = left.checked_sub(1).ok_or(Error::ReferenceLimit)?;
            object = self.get_object(*r)?;
            last = Some(*r);
        }
        Ok((last, object))
    }
    fn get_dictionary(&self, id: ObjectId) -> Result<&Dictionary> {
        self.dereference(self.get_object(id)?)?.1.as_dict()
    }
    fn catalog(&self) -> Result<&Dictionary> {
        self.get_dictionary(self.trailer().get(b"Root")?.as_reference()?)
    }
    fn page_ids(&self) -> Vec<ObjectId> {
        let mut out = Vec::new();
        let Ok(node) = self.catalog().and_then(|root| root.get(b"Pages")) else { return out };
        let mut stack = vec![std::slice::from_ref(node).iter()];
        let mut visited = HashSet::new();
        while let Some(items) = stack.last_mut() {
            let Some(child) = items.next() else {
                stack.pop();
                continue;
            };
            let Ok(id) = child.as_reference() else { continue };
            if !visited.insert(id) {
                continue;
            }
            let Ok(dict) = self.get_dictionary(id) else { continue };
            match dict.get_type() {
                Ok(b"Page") => out.push(id),
                Ok(b"Pages") if stack.len() <= 256 => {
                    if let Ok(k) = dict.get(b"Kids")
                        && let Ok((_, Object::Array(children))) = self.dereference(k)
                    {
                        stack.push(children.iter());
                    }
                }
                _ => (),
            }
        }
        out
    }
    fn get_page_fonts(&self, page: ObjectId) -> Result<BTreeMap<Vec<u8>, &Dictionary>> {
        let mut next = page;
        let mut fonts = BTreeMap::new();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(next) {
                return Err(Error::ReferenceCycle(next));
            }
            if seen.len() > 100 {
                return Err(Error::RecursionLimit);
            }
            let d = self.get_dictionary(next)?;
            if let Ok(resources) = d.get(b"Resources")
                && let Ok((_, res)) = self.dereference(resources)
                && let Ok(faces) = res.as_dict().and_then(|d| d.get(b"Font"))
                && let Ok((_, Object::Dictionary(list))) = self.dereference(faces)
            {
                for (name, ref_or_dict) in list.iter() {
                    if !fonts.contains_key(name)
                        && let Ok((_, Object::Dictionary(font))) = self.dereference(ref_or_dict)
                    {
                        fonts.insert(name.to_owned(), font);
                    }
                }
            }
            let Ok(parent) = d.get(b"Parent").and_then(Object::as_reference) else { return Ok(fonts) };
            next = parent;
        }
    }
}
impl Structure for lopdf::Document {
    fn trailer(&self) -> &Dictionary {
        &self.trailer
    }
    fn get_object(&self, id: ObjectId) -> Result<&Object> {
        Self::get_object(self, id)
    }
    fn dereference<'a>(&'a self, object: &'a Object) -> Result<(Option<ObjectId>, &'a Object)> {
        Self::dereference(self, object)
    }
    fn encrypted(&self) -> bool {
        self.trailer.has(b"Encrypt") || self.was_encrypted() || self.is_encrypted()
    }
    fn get_page_fonts(&self, page: ObjectId) -> Result<BTreeMap<Vec<u8>, &Dictionary>> {
        Self::get_page_fonts(self, page)
    }
}
enum ObjectResolution {
    Found(Box<Object>),
    Failed,
}

pub(crate) struct LazyStructure<'a> {
    source: Cow<'a, Document>,
    trailer: Dictionary,
    objects: HashMap<u32, OnceLock<ObjectResolution>>,
    failed: AtomicBool,
}
impl<'a> LazyStructure<'a> {
    pub(crate) fn new(bytes: Arc<Vec<u8>>, password: Option<&str>) -> std::result::Result<Self, String> {
        let source = Document::open_with_stream_limit(bytes, password, 1 << 28).map_err(|err| err.to_string())?;
        let ids = source.object_numbers();
        Self::from_source(Cow::Owned(source), ids)
    }

    /// The editing reader permits larger object streams. Reuse its index only
    /// when every object is directly addressable, so a lazy lookup cannot
    /// expand a stream past the inspection budget.
    pub(crate) fn for_opened(source: &'a Document, password: Option<&str>) -> std::result::Result<Self, String> {
        let ids = source.object_numbers();
        if !source.modified_objects().is_empty()
            || ids.iter().any(|&n| matches!(source.xref_entry(n), Some(craft_pdf::cos::XrefEntry::InStream { .. })))
        {
            return Self::new(source.bytes().clone(), password);
        }
        Self::from_source(Cow::Borrowed(source), ids)
    }

    fn from_source(source: Cow<'a, Document>, ids: Vec<u32>) -> std::result::Result<Self, String> {
        if !(source.rebuilt_unlinked_update() || source.repair_log().is_empty()) {
            return Err("the structure requires compatibility repair".to_owned());
        }
        let trailer = to_dictionary(source.trailer(), 128).map_err(|err| err.to_string())?;
        let mut objects = HashMap::new();
        objects.try_reserve(ids.len()).map_err(|e| e.to_string())?;
        for n in ids {
            objects.insert(n, OnceLock::new());
        }
        Ok(Self { objects, source, failed: AtomicBool::default(), trailer })
    }
    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    fn fetch(&self, n: u32) -> ObjectResolution {
        match self.source.try_get(n).ok().and_then(|source| to_object(&source, 128).ok()) {
            Some(object) => ObjectResolution::Found(Box::new(object)),
            None => ObjectResolution::Failed,
        }
    }
}
impl Structure for LazyStructure<'_> {
    fn trailer(&self) -> &Dictionary {
        &self.trailer
    }
    fn encrypted(&self) -> bool {
        self.trailer.has(b"Encrypt") || self.source.security().is_some()
    }
    fn get_object(&self, id: ObjectId) -> Result<&Object> {
        let (n, generation) = id;
        let missing = Error::ObjectNotFound(id);
        let Some(cell) = self.objects.get(&n) else { return Err(missing) };
        if self.source.generation(n) != generation {
            return Err(missing);
        }
        match cell.get_or_init(|| self.fetch(n)) {
            ObjectResolution::Found(object) => Ok(object),
            ObjectResolution::Failed => {
                self.failed.store(true, Ordering::Release);
                Err(missing)
            }
        }
    }
}
fn to_dictionary(src: &craft_pdf::cos::Dict, remaining: usize) -> Result<Dictionary> {
    let mut out = Dictionary::new();
    for (name, raw) in src.iter() {
        if name != b"PieceInfo" {
            out.set(name.clone(), to_object(raw, remaining.checked_sub(1).ok_or(Error::RecursionLimit)?)?);
        }
    }
    Ok(out)
}
fn to_object(item: &CosObject, remaining: usize) -> Result<Object> {
    use CosObject as Source;
    let v = match item {
        Source::Array(a) => {
            let mut list = Vec::with_capacity(a.len());
            for child in a {
                list.push(to_object(child, remaining.checked_sub(1).ok_or(Error::RecursionLimit)?)?);
            }
            Object::Array(list)
        }
        Source::Dict(d) => to_dictionary(d, remaining)?.into(),
        Source::Stream(s) => lopdf::Stream::new(to_dictionary(&s.dict, remaining)?, s.raw.to_vec()).into(),
        Source::Ref(id) => Object::Reference((id.num, id.generation)),
        Source::String(s) => {
            if s.hex {
                Object::String(s.bytes.clone(), lopdf::StringFormat::Hexadecimal)
            } else {
                Object::string_literal(s.bytes.clone())
            }
        }
        Source::Name(n) => Object::Name(n.to_owned()),
        Source::Int(n) => (*n).into(),
        Source::Real(n) => (*n as f32).into(),
        Source::Bool(b) => (*b).into(),
        Source::Null => Object::Null,
    };
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A hostile page-tree /Count must not abort the process: lopdf's own `get_pages`
    /// pre-allocates by it (fuzz finding: /Count 4294967295 -> a 48 GiB allocation),
    /// the bounded default walk counts the real pages instead.
    #[test]
    fn a_hostile_page_count_does_not_abort_inspection() {
        let pdf = b"%PDF-1.7
1 0 obj
<< /Type /Catalog /Pages 2 0 R >>
endobj
2 0 obj
<< /Type /Pages /Kids [3 0 R] /Count 4294967295 >>
endobj
3 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>
endobj
trailer
<< /Size 4 /Root 1 0 R >>
%%EOF";
        let doc = lopdf::Document::load_mem(&pdf[..]).unwrap();
        let pages = Structure::page_ids(&doc);
        assert_eq!(pages, [(3, 0)], "the walk counts the one real page, not /Count");
    }

    fn nested_sparse_page_tree(repeated_and_cyclic: bool) -> lopdf::Document {
        let mut doc = lopdf::Document::with_version("1.7");
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", Object::Reference((5, 0)));
        doc.objects.insert((17, 0), Object::Dictionary(catalog));

        let mut pages = Dictionary::new();
        pages.set("Type", Object::Name(b"Pages".to_vec()));
        pages.set("Kids", vec![Object::Reference((31, 0)), Object::Reference((88, 0))]);
        pages.set("Count", Object::Integer(if repeated_and_cyclic { 5 } else { 3 }));
        doc.objects.insert((5, 0), Object::Dictionary(pages));

        let mut nested = Dictionary::new();
        nested.set("Type", Object::Name(b"Pages".to_vec()));
        nested.set("Parent", Object::Reference((5, 0)));
        let kids = if repeated_and_cyclic {
            vec![Object::Reference((12, 0)), Object::Reference((5, 0)), Object::Reference((31, 0)), Object::Reference((42, 0))]
        } else {
            vec![Object::Reference((12, 0)), Object::Reference((42, 0))]
        };
        nested.set("Kids", kids);
        nested.set("Count", Object::Integer(if repeated_and_cyclic { 4 } else { 2 }));
        doc.objects.insert((88, 0), Object::Dictionary(nested));

        for (id, parent) in [(31, 5), (12, 88), (42, 88)] {
            let mut page = Dictionary::new();
            page.set("Type", Object::Name(b"Page".to_vec()));
            page.set("Parent", Object::Reference((parent, 0)));
            doc.objects.insert((id, 0), Object::Dictionary(page));
        }
        doc.max_id = 88;
        doc.trailer.set("Root", Object::Reference((17, 0)));
        doc
    }

    #[test]
    fn page_walk_keeps_nested_sparse_order_and_first_visit_semantics() {
        let doc = nested_sparse_page_tree(true);
        assert_eq!(Structure::page_ids(&doc), [(31, 0), (12, 0), (42, 0)]);
    }

    #[test]
    fn lazy_and_compatibility_walks_keep_nested_sparse_order() {
        let mut source = nested_sparse_page_tree(false);
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let expected = [(31, 0), (12, 0), (42, 0)];
        let eager = lopdf::Document::load_mem(&bytes).unwrap();
        let document = Document::open(Arc::new(bytes)).unwrap();
        let lazy = LazyStructure::for_opened(&document, None).unwrap();
        assert!(matches!(&lazy.source, std::borrow::Cow::Borrowed(_)));
        assert_eq!(Structure::page_ids(&eager), expected);
        assert_eq!(Structure::page_ids(&lazy), expected);
    }

    #[test]
    fn inspection_loads_only_requested_objects_in_a_compressed_document() {
        let mut source = lopdf::Document::with_version("1.7");
        let catalog = source.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => (2, 0) });
        source.add_object(lopdf::dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference((3, 0))], "Count" => 1 });
        source
            .add_object(lopdf::dictionary! { "Type" => "Page", "Parent" => (2, 0), "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()] });
        source.trailer.set("Root", catalog);
        let unused: Vec<_> = (0..300).map(|i| Object::Reference(source.add_object(lopdf::dictionary! { "Unused" => i }))).collect();
        // Keep these objects reachable when the full writer removes orphan objects,
        // through a catalog extension that the panel inspector has no reason to read.
        source.get_dictionary_mut(catalog).unwrap().set("Uninspected", unused);
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let cos = Document::open(Arc::new(bytes)).unwrap();
        let compressed = craft_pdf::cos::write_full(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap();
        let eager = lopdf::Document::load_mem(&compressed).unwrap();
        let expected = Structure::page_ids(&eager);
        let document = Document::open(Arc::new(compressed)).unwrap();
        let view = LazyStructure::for_opened(&document, None).unwrap();
        if document.object_numbers().into_iter().any(|n| matches!(document.xref_entry(n), Some(craft_pdf::cos::XrefEntry::InStream { .. }))) {
            assert!(matches!(&view.source, std::borrow::Cow::Owned(_)));
        }
        assert_eq!(view.page_ids().len(), 1);
        assert_eq!(view.page_ids(), expected);
        assert!(!view.failed());
        assert!(
            view.objects.iter().filter(|(_, slot)| slot.get().is_some()).count() <= 3,
            "unused objects must not be materialized to inspect a page tree"
        );
        let unused = view.catalog().unwrap().get(b"Uninspected").unwrap().as_array().unwrap();
        let last = unused.last().unwrap().as_reference().unwrap();
        assert!(matches!(view.get_dictionary(last).unwrap().get(b"Unused"), Ok(Object::Integer(299))));
    }
}
