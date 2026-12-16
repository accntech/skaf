//! PDF Optimizer ▸ Audit space usage: how many bytes each kind of content takes.
//!
//! Every standalone object is sized as it would be written (dictionary plus stream data), while
//! objects packed in compressed object streams share their object stream's compressed bytes in
//! proportion to their uncompressed size. Resources go by kind first, wherever they are used: a
//! font or image a form field or comment draws with is still a font or image. Every other object
//! goes to the first category that reaches it; what remains (the catalog, page tree, info,
//! metadata, cross-reference data and anything unreachable) is document overhead.

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{Dict, Document, MAX_DECODED, ObjRef, Object, XrefEntry};

/// The categories, in Acrobat's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SpaceCategory {
    Images,
    ContentStreams,
    Fonts,
    XObjectForms,
    StructureInfo,
    Bookmarks,
    Thumbnails,
    Comments,
    Forms,
    NamedDestinations,
    ColorSpaces,
    Shadings,
    Patterns,
    ExtendedGraphicsStates,
    EmbeddedFiles,
    DocumentOverhead,
}

impl SpaceCategory {
    pub const ALL: [SpaceCategory; 16] = [
        SpaceCategory::Images,
        SpaceCategory::ContentStreams,
        SpaceCategory::Fonts,
        SpaceCategory::XObjectForms,
        SpaceCategory::StructureInfo,
        SpaceCategory::Bookmarks,
        SpaceCategory::Thumbnails,
        SpaceCategory::Comments,
        SpaceCategory::Forms,
        SpaceCategory::NamedDestinations,
        SpaceCategory::ColorSpaces,
        SpaceCategory::Shadings,
        SpaceCategory::Patterns,
        SpaceCategory::ExtendedGraphicsStates,
        SpaceCategory::EmbeddedFiles,
        SpaceCategory::DocumentOverhead,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SpaceCategory::Images => "Images",
            SpaceCategory::ContentStreams => "Content Streams",
            SpaceCategory::Fonts => "Fonts",
            SpaceCategory::XObjectForms => "X Object Forms",
            SpaceCategory::StructureInfo => "Structure Info",
            SpaceCategory::Bookmarks => "Bookmarks",
            SpaceCategory::Thumbnails => "Thumbnails",
            SpaceCategory::Comments => "Comments",
            SpaceCategory::Forms => "Forms",
            SpaceCategory::NamedDestinations => "Named Destinations",
            SpaceCategory::ColorSpaces => "Color Spaces",
            SpaceCategory::Shadings => "Shadings",
            SpaceCategory::Patterns => "Patterns",
            SpaceCategory::ExtendedGraphicsStates => "Extended Graphics States",
            SpaceCategory::EmbeddedFiles => "Embedded Files",
            SpaceCategory::DocumentOverhead => "Document Overhead",
        }
    }
}

/// One row of the audit.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceUse {
    pub category: SpaceCategory,
    pub bytes: u64,
    /// Share of the file (0–100).
    pub percent: f64,
}

const FORM_DEPTH: usize = 64;
const DIRECT_DEPTH: usize = 128;
const CATEGORY_COUNT: usize = SpaceCategory::ALL.len();

fn read<T>(document: &Document, value: &Object, inspect: impl FnOnce(&Object) -> T) -> T {
    if value.as_ref().is_some() { inspect(&document.resolve(value)) } else { inspect(value) }
}

fn entry<T>(document: &Document, dictionary: &Dict, key: &[u8], inspect: impl FnOnce(&Object) -> T) -> Option<T> {
    dictionary.get(key).map(|value| read(document, value, inspect))
}

struct Classify<'a> {
    doc: &'a Document,
    categories: HashMap<u32, SpaceCategory>,
    resources_seen: HashSet<ObjRef>,
}

impl Classify<'_> {
    fn claim(&mut self, root: &Object, category: SpaceCategory) {
        let mut pending = Vec::new();
        Self::edges(root, 0, &mut pending);
        self.claim_reachable(pending, category);
    }

    fn claim_reachable(&mut self, mut pending: Vec<ObjRef>, category: SpaceCategory) {
        let mut pages_seen = HashSet::new();
        while let Some(reference) = pending.pop() {
            if self.categories.contains_key(&reference.num) || pages_seen.contains(&reference.num) {
                continue;
            }
            let object = self.doc.get(reference);
            if object.as_dict().is_some_and(|dict| matches!(dict.name(b"Type"), Some(b"Page" | b"Pages"))) {
                pages_seen.insert(reference.num);
                continue;
            }
            self.categories.insert(reference.num, category);
            Self::edges(&object, 0, &mut pending);
        }
    }

    fn edges(object: &Object, depth: usize, output: &mut Vec<ObjRef>) {
        if depth > DIRECT_DEPTH {
            return;
        }
        match object {
            Object::Ref(reference) => output.push(*reference),
            Object::Array(values) => {
                for value in values.iter().rev() {
                    Self::edges(value, depth + 1, output);
                }
            }
            Object::Stream(stream) => Self::fields(&stream.dict, depth, false, output),
            Object::Dict(dict) => Self::fields(dict, depth, true, output),
            _ => {}
        }
    }

    fn fields(dict: &Dict, depth: usize, ignore_page_pointer: bool, output: &mut Vec<ObjRef>) {
        for (key, value) in dict.iter() {
            if key == b"Parent" || ignore_page_pointer && key == b"P" {
                continue;
            }
            Self::edges(value, depth + 1, output);
        }
    }

    fn resources(&mut self, holder: &Dict, key: &[u8], depth: usize) {
        let Some(resource) = holder.get(key) else { return };
        if resource.as_ref().is_some_and(|reference| !self.resources_seen.insert(reference)) {
            return;
        }
        let doc = self.doc;
        read(doc, resource, |resource| {
            let Some(resources) = resource.as_dict() else { return };
            entry(doc, resources, b"XObject", |objects| {
                if let Some(dict) = objects.as_dict() {
                    for (_, object) in dict.iter() {
                        self.xobject(object, depth);
                    }
                }
            });
            for (key, category) in [
                (b"Font".as_slice(), SpaceCategory::Fonts),
                (b"ColorSpace", SpaceCategory::ColorSpaces),
                (b"Shading", SpaceCategory::Shadings),
                (b"Pattern", SpaceCategory::Patterns),
                (b"ExtGState", SpaceCategory::ExtendedGraphicsStates),
            ] {
                if let Some(value) = resources.get(key) {
                    self.claim(value, category);
                }
            }
        });
    }

    fn xobject(&mut self, value: &Object, depth: usize) {
        let Some(reference) = value.as_ref() else { return };
        if self.categories.contains_key(&reference.num) {
            return;
        }
        let object = self.doc.get(reference);
        let category = match &*object {
            Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Image") => SpaceCategory::Images,
            Object::Stream(stream) if depth < FORM_DEPTH => {
                self.categories.insert(reference.num, SpaceCategory::XObjectForms);
                self.resources(&stream.dict, b"Resources", depth + 1);
                let mut pending = Vec::new();
                Self::fields(&stream.dict, 0, true, &mut pending);
                self.claim_reachable(pending, SpaceCategory::XObjectForms);
                return;
            }
            _ => SpaceCategory::XObjectForms,
        };
        self.claim(value, category);
    }

    fn annotations(&mut self, page: &Dict, mut visit: impl FnMut(&mut Self, &Object)) {
        entry(self.doc, page, b"Annots", |annotations| {
            if let Some(array) = annotations.as_array() {
                for annotation in array {
                    visit(self, annotation);
                }
            }
        });
    }

    fn annotation_resources(&mut self, annotation: &Object) {
        let doc = self.doc;
        read(doc, annotation, |annotation| {
            let Some(dict) = annotation.as_dict() else { return };
            entry(doc, dict, b"AP", |appearances| {
                let Some(appearances) = appearances.as_dict() else { return };
                for (_, selected) in appearances.iter() {
                    read(doc, selected, |selection| match selection {
                        Object::Stream(stream) => self.resources(&stream.dict, b"Resources", 1),
                        Object::Dict(states) => {
                            for (_, state) in states.iter() {
                                read(doc, state, |state| {
                                    if let Object::Stream(stream) = state {
                                        self.resources(&stream.dict, b"Resources", 1);
                                    }
                                });
                            }
                        }
                        _ => {}
                    });
                }
            });
        });
    }

    fn claim_annotation(&mut self, annotation: &Object) {
        let widget =
            annotation.as_ref().is_some_and(|reference| self.doc.get(reference).as_dict().and_then(|dict| dict.name(b"Subtype")) == Some(b"Widget"));
        self.claim(annotation, if widget { SpaceCategory::Forms } else { SpaceCategory::Comments });
    }

    fn document(mut self) -> HashMap<u32, SpaceCategory> {
        let doc = self.doc;
        let root = doc.root().map(|root| doc.get(root));
        let empty_catalog = Dict::new();
        let catalog = root.as_deref().and_then(Object::as_dict).unwrap_or(&empty_catalog);
        let pages = baya_pdf_model::pages(doc);
        for page in &pages {
            self.resources(&page.dict, b"Resources", 0);
        }
        entry(doc, catalog, b"AcroForm", |form| {
            if let Some(form) = form.as_dict() {
                self.resources(form, b"DR", 0);
            }
        });
        for page in &pages {
            self.annotations(&page.dict, Self::annotation_resources);
        }
        if let Some(tree) = catalog.get(b"StructTreeRoot") {
            for page in &pages {
                self.annotations(&page.dict, Self::claim_annotation);
            }
            self.claim(tree, SpaceCategory::StructureInfo);
        }
        if let Some(form) = catalog.get(b"AcroForm") {
            self.claim(form, SpaceCategory::Forms);
        }
        for page in &pages {
            self.annotations(&page.dict, Self::claim_annotation);
            for (key, kind) in [(b"Contents".as_slice(), SpaceCategory::ContentStreams), (b"Thumb", SpaceCategory::Thumbnails)] {
                if let Some(value) = page.dict.get(key) {
                    self.claim(value, kind);
                }
            }
        }
        if let Some(outlines) = catalog.get(b"Outlines") {
            self.claim(outlines, SpaceCategory::Bookmarks);
        }
        entry(doc, catalog, b"Names", |names| {
            let Some(names) = names.as_dict() else { return };
            if let Some(destinations) = names.get(b"Dests") {
                self.claim(destinations, SpaceCategory::NamedDestinations);
            }
        });
        if let Some(destinations) = catalog.get(b"Dests") {
            self.claim(destinations, SpaceCategory::NamedDestinations);
        }
        entry(doc, catalog, b"Names", |names| {
            if let Some(files) = names.as_dict().and_then(|names| names.get(b"EmbeddedFiles")) {
                self.claim(files, SpaceCategory::EmbeddedFiles);
            }
        });
        self.categories
    }
}

struct Weight<'a> {
    doc: &'a Document,
    scratch: Vec<u8>,
}

impl Weight<'_> {
    fn bytes(&mut self, number: u32) -> Option<u64> {
        let value = self.doc.try_get(number).ok()?;
        self.scratch.clear();
        let extra = if let Object::Stream(stream) = &*value {
            // Account for the canonical stream dictionary separately. A raw image may be
            // hundreds of megabytes, so its payload never enters the serialization scratch.
            let mut dictionary = stream.dict.clone();
            dictionary.set(b"Length".to_vec(), Object::Int(stream.raw.len() as i64));
            craft_pdf::cos::serialize(&Object::Dict(dictionary), &mut self.scratch);
            stream.raw.len() as u64 + b"\nstream\n\nendstream".len() as u64
        } else {
            craft_pdf::cos::serialize(&value, &mut self.scratch);
            0
        };
        Some(self.scratch.len() as u64 + extra)
    }

    fn container(&self, number: u32) -> Option<u32> {
        match self.doc.xref_entry(number) {
            Some(XrefEntry::InStream { stream, .. }) if !self.doc.is_edited(number) && !self.doc.is_edited(stream) => Some(stream),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Packed {
    counts: [u64; CATEGORY_COUNT],
    decoded: u64,
    objects: usize,
}

impl Packed {
    fn record(&mut self, category: Option<SpaceCategory>, serialized: u64) {
        self.objects += 1;
        let weight = serialized + 1;
        self.decoded += weight;
        if let Some(category) = category {
            self.counts[category as usize] += weight;
        }
    }

    fn allocate(self, stream: &craft_pdf::cos::Stream, totals: &mut [u64; CATEGORY_COUNT]) {
        let mut denominator = self.decoded;
        let expected = stream.dict.int(b"N").and_then(|value| usize::try_from(value).ok()).unwrap_or_default();
        if self.objects < expected
            && let Ok(payload) = stream.decoded_within(MAX_DECODED)
        {
            let start = stream.dict.int(b"First").and_then(|value| usize::try_from(value).ok()).unwrap_or_default();
            denominator = denominator.max(payload.len().saturating_sub(start) as u64);
        }
        if denominator == 0 {
            return;
        }
        let denominator = u128::from(denominator);
        let numerator = stream.raw.len() as u128;
        let mut running = 0u128;
        let mut assigned = 0u128;
        for (target, uncompressed) in totals.iter_mut().zip(self.counts) {
            running += u128::from(uncompressed);
            let next = running * numerator / denominator;
            *target += (next - assigned) as u64;
            assigned = next;
        }
    }
}

pub fn audit_space(doc: &Document, file_len: u64) -> Vec<SpaceUse> {
    let classes = Classify { doc, categories: HashMap::new(), resources_seen: HashSet::new() }.document();
    let mut weigh = Weight { doc, scratch: Vec::new() };
    let mut totals = [0; CATEGORY_COUNT];

    // Register compressed containers once from classified members. Unclassified members in the
    // same container also contribute to its denominator, leaving their share as overhead.
    let mut packed = HashMap::<u32, Packed>::new();
    for &object in classes.keys() {
        if let Some(container) = weigh.container(object)
            && !packed.contains_key(&container)
            && matches!(doc.try_get(container).as_deref(), Ok(Object::Stream(_)))
        {
            packed.insert(container, Packed::default());
        }
    }
    for object in doc.object_numbers() {
        let category = classes.get(&object).copied();
        if let Some(container) = weigh.container(object).and_then(|container| packed.get_mut(&container)) {
            if let Some(bytes) = weigh.bytes(object) {
                container.record(category, bytes);
            }
        } else if let Some(category) = category
            && !packed.contains_key(&object)
        {
            totals[category as usize] += weigh.bytes(object).map_or(0, |bytes| bytes + 40);
        }
    }
    for (reference, container) in packed {
        if let Ok(stream) = doc.try_get(reference)
            && let Object::Stream(stream) = &*stream
        {
            container.allocate(stream, &mut totals);
        }
    }
    let accounted = totals.iter().sum::<u64>();
    let total = file_len.max(accounted).max(1);
    totals[SpaceCategory::DocumentOverhead as usize] = total - accounted;
    SpaceCategory::ALL
        .into_iter()
        .zip(totals)
        .map(|(category, bytes)| SpaceUse { category, bytes, percent: 100.0 * bytes as f64 / total as f64 })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, SaveOptions, Stream, write_full};

    use super::*;

    fn one_page_doc() -> (Document, ObjRef) {
        let mut doc = Document::new_empty();
        let pages = doc.root().and_then(|r| doc.get(r).as_dict().and_then(|d| d.reference(b"Pages"))).unwrap();
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), b"BT ET")));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Parent".to_vec(), Object::Ref(pages));
        page.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]));
        page.set(b"Contents".to_vec(), Object::Ref(content));
        let page = doc.add(Object::Dict(page));
        doc.update_dict(pages, |d| {
            d.set(b"Count".to_vec(), Object::Int(1));
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
        })
        .unwrap();
        (doc, page)
    }

    #[test]
    fn space_audit_sizes_objects_packed_in_compressed_object_streams_as_compressed() {
        let (mut doc, page) = one_page_doc();
        let outlines = doc.add(Object::Null);
        let mut items = Vec::new();
        for i in 0..80 {
            let mut item = Dict::new();
            item.set(b"Title".to_vec(), Object::String(PdfString::literal(format!("Chapter {i}: Section heading with repeated text").into_bytes())));
            item.set(b"Parent".to_vec(), Object::Ref(outlines));
            item.set(b"Dest".to_vec(), Object::Array(vec![Object::Ref(page), Object::name("Fit")]));
            items.push(doc.add(Object::Dict(item)));
        }
        let mut root_outlines = Dict::new();
        root_outlines.set(b"First".to_vec(), Object::Ref(items[0]));
        root_outlines.set(b"Last".to_vec(), Object::Ref(*items.last().unwrap()));
        root_outlines.set(b"Count".to_vec(), Object::Int(items.len() as i64));
        doc.set(outlines, Object::Dict(root_outlines));
        for pair in items.windows(2) {
            doc.update_dict(pair[0], |d| d.set(b"Next".to_vec(), Object::Ref(pair[1]))).unwrap();
            doc.update_dict(pair[1], |d| d.set(b"Prev".to_vec(), Object::Ref(pair[0]))).unwrap();
        }
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"Outlines".to_vec(), Object::Ref(outlines))).unwrap();

        let unpacked = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
        let packed = write_full(&doc, &SaveOptions::default()).unwrap();
        assert!(packed.len() * 3 < unpacked.len(), "{} vs {}", packed.len(), unpacked.len());

        let unpacked_doc = Document::open(Arc::new(unpacked.clone())).unwrap();
        let unpacked_bookmarks =
            audit_space(&unpacked_doc, unpacked.len() as u64).into_iter().find(|u| u.category == SpaceCategory::Bookmarks).unwrap().bytes;

        let reopened = Document::open(Arc::new(packed.clone())).unwrap();
        let audit = audit_space(&reopened, packed.len() as u64);
        let get = |c: SpaceCategory| audit.iter().find(|u| u.category == c).unwrap().clone();
        let bookmarks = get(SpaceCategory::Bookmarks);
        let overhead = get(SpaceCategory::DocumentOverhead);

        assert!(bookmarks.bytes > 0 && bookmarks.bytes < packed.len() as u64, "{audit:?}");
        assert!(bookmarks.bytes * 3 < unpacked_bookmarks, "{} vs {}", bookmarks.bytes, unpacked_bookmarks);
        assert!(overhead.bytes > 0, "packed bookmarks must not swallow the file's overhead: {audit:?}");
        assert_eq!(audit.iter().map(|u| u.bytes).sum::<u64>(), packed.len() as u64);
    }

    #[test]
    fn space_audit_shares_an_object_stream_across_categories_and_survives_freed_or_edited_members() {
        let (mut doc, page) = one_page_doc();
        // A small bookmark and a large structure tree packed into the same object stream.
        let mut item = Dict::new();
        item.set(b"Title".to_vec(), Object::String(PdfString::literal(b"Intro".to_vec())));
        item.set(b"Dest".to_vec(), Object::Array(vec![Object::Ref(page), Object::name("Fit")]));
        let item = doc.add(Object::Dict(item));
        let mut outlines = Dict::new();
        outlines.set(b"First".to_vec(), Object::Ref(item));
        outlines.set(b"Last".to_vec(), Object::Ref(item));
        outlines.set(b"Count".to_vec(), Object::Int(1));
        let outlines = doc.add(Object::Dict(outlines));
        doc.update_dict(item, |d| d.set(b"Parent".to_vec(), Object::Ref(outlines))).unwrap();

        let mut kids = Vec::new();
        for i in 0..40 {
            let mut elem = Dict::new();
            elem.set(b"Type".to_vec(), Object::name("StructElem"));
            elem.set(b"S".to_vec(), Object::name("P"));
            elem.set(b"Alt".to_vec(), Object::String(PdfString::literal(format!("Paragraph {i} with descriptive alternate text").into_bytes())));
            kids.push(Object::Ref(doc.add(Object::Dict(elem))));
        }
        let mut struct_root = Dict::new();
        struct_root.set(b"Type".to_vec(), Object::name("StructTreeRoot"));
        struct_root.set(b"K".to_vec(), Object::Array(kids.clone()));
        let struct_root = doc.add(Object::Dict(struct_root));

        let root = doc.root().unwrap();
        doc.update_dict(root, |c| {
            c.set(b"Outlines".to_vec(), Object::Ref(outlines));
            c.set(b"StructTreeRoot".to_vec(), Object::Ref(struct_root));
        })
        .unwrap();

        let packed = write_full(&doc, &SaveOptions::default()).unwrap();
        let reopened = Document::open(Arc::new(packed.clone())).unwrap();
        let before = audit_space(&reopened, packed.len() as u64);
        let bytes_of = |rows: &[SpaceUse], c: SpaceCategory| rows.iter().find(|u| u.category == c).unwrap().bytes;
        let bookmarks_before = bytes_of(&before, SpaceCategory::Bookmarks);
        let struct_before = bytes_of(&before, SpaceCategory::StructureInfo);
        assert!(bookmarks_before > 0 && struct_before > bookmarks_before * 5, "{before:?}");

        // Freeing the structure elements in memory leaves their dead bytes in the object stream on
        // disk as overhead; the surviving bookmark keeps its own small share.
        let mut freed_struct = reopened.clone();
        let cat_ref = freed_struct.root().unwrap();
        let sr = freed_struct.get(cat_ref).as_dict().unwrap().reference(b"StructTreeRoot").unwrap();
        let elem_refs: Vec<ObjRef> =
            freed_struct.get(sr).as_dict().unwrap().get(b"K").unwrap().as_array().unwrap().iter().filter_map(Object::as_ref).collect();
        freed_struct
            .update_dict(cat_ref, |c| {
                c.remove(b"StructTreeRoot");
            })
            .unwrap();
        freed_struct.free(sr);
        for r in elem_refs {
            freed_struct.free(r);
        }
        let after_free = audit_space(&freed_struct, packed.len() as u64);
        assert_eq!(bytes_of(&after_free, SpaceCategory::StructureInfo), 0);
        assert_eq!(bytes_of(&after_free, SpaceCategory::Bookmarks), bookmarks_before, "bookmark share stays unchanged after freeing other members");

        // Editing the bookmark in memory moves it out of the object stream and sizes its new value.
        let mut edited = reopened;
        let outlines_ref = edited.get(cat_ref).as_dict().unwrap().reference(b"Outlines").unwrap();
        let first_ref = edited.get(outlines_ref).as_dict().unwrap().reference(b"First").unwrap();
        edited
            .update_dict(first_ref, |d| {
                d.set(b"Title".to_vec(), Object::String(PdfString::literal(vec![b'X'; 400])));
            })
            .unwrap();
        let after_edit = audit_space(&edited, packed.len() as u64);
        assert!(bytes_of(&after_edit, SpaceCategory::Bookmarks) > bookmarks_before + 400);
        assert_eq!(bytes_of(&after_edit, SpaceCategory::StructureInfo), struct_before);

        // A malformed reference pointing directly at the object stream itself must not count the
        // stream a second time alongside its members.
        let Some(XrefEntry::InStream { stream: stm_num, .. }) = edited.xref_entry(outlines_ref.num) else {
            panic!("expected outlines in an object stream");
        };
        let mut self_ref = edited.clone();
        self_ref
            .update_dict(outlines_ref, |d| {
                d.set(b"Last".to_vec(), Object::Ref(ObjRef::new(stm_num, 0)));
            })
            .unwrap();
        let after_self_ref = audit_space(&self_ref, packed.len() as u64);
        assert_eq!(bytes_of(&after_self_ref, SpaceCategory::StructureInfo), struct_before);

        // Editing the object stream itself detaches its members from compressed stream sizing.
        // The edit leaves the stream readable: one that broke `/First` would leave no members.
        edited
            .update_dict(ObjRef::new(stm_num, 0), |d| {
                d.set(b"Edited".to_vec(), Object::Bool(true));
            })
            .unwrap();
        let after_stream_edit = audit_space(&edited, 0);
        assert!(bytes_of(&after_stream_edit, SpaceCategory::StructureInfo) > struct_before);
    }

    #[test]
    fn space_audit_skips_corrupted_object_streams() {
        let (mut doc, page) = one_page_doc();
        // Fill the first object stream (100 objects) with structure elements so the bookmark item
        // lands in the second object stream while the catalog stays readable in the first.
        let mut kids = Vec::new();
        for i in 0..105 {
            let mut elem = Dict::new();
            elem.set(b"Type".to_vec(), Object::name("StructElem"));
            elem.set(b"S".to_vec(), Object::name("P"));
            elem.set(b"Alt".to_vec(), Object::String(PdfString::literal(format!("Item {i}").into_bytes())));
            kids.push(Object::Ref(doc.add(Object::Dict(elem))));
        }
        let mut struct_root = Dict::new();
        struct_root.set(b"Type".to_vec(), Object::name("StructTreeRoot"));
        struct_root.set(b"K".to_vec(), Object::Array(kids));
        let struct_root = doc.add(Object::Dict(struct_root));

        let mut item = Dict::new();
        item.set(b"Title".to_vec(), Object::String(PdfString::literal(b"Broken".to_vec())));
        item.set(b"Dest".to_vec(), Object::Array(vec![Object::Ref(page), Object::name("Fit")]));
        let item = doc.add(Object::Dict(item));
        let mut outlines = Dict::new();
        outlines.set(b"First".to_vec(), Object::Ref(item));
        outlines.set(b"Last".to_vec(), Object::Ref(item));
        let outlines = doc.add(Object::Dict(outlines));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| {
            c.set(b"StructTreeRoot".to_vec(), Object::Ref(struct_root));
            c.set(b"Outlines".to_vec(), Object::Ref(outlines));
        })
        .unwrap();

        let mut packed = write_full(&doc, &SaveOptions::default()).unwrap();
        // Corrupt the last object stream's Flate payload while keeping the catalog's stream intact.
        let marker = b"/Type /ObjStm";
        let pos = packed.windows(marker.len()).rposition(|w| w == marker).unwrap();
        let stream_kw = packed[pos..].windows(8).position(|w| w == b"\nstream\n").unwrap() + pos + 8;
        for b in &mut packed[stream_kw..stream_kw + 8] {
            *b ^= 0xFF;
        }
        let corrupted = Document::open(Arc::new(packed.clone())).unwrap();
        let audit = audit_space(&corrupted, packed.len() as u64);
        assert_eq!(audit.iter().map(|u| u.bytes).sum::<u64>(), packed.len() as u64);
    }
}
