use std::cell::OnceCell;
use std::rc::Rc;

use super::{DestinationNames, Dict, Document, HashMap, HashSet, ObjRef, Object, OrganizeError};

/// Keys that must not be followed when copying: they point back up or across the source
/// document, and following them would drag in unrelated objects.
pub(super) const SKIP_ON_PAGE: &[&[u8]] = &[b"Parent", b"B", b"StructParents", b"Thumb", b"PieceInfo"];

const SKIP_ON_ANNOT: &[&[u8]] = &[b"StructParent", b"P"];

/// How deep a copy follows references and nested arrays and dictionaries, counted together.
/// Real documents stay well under this (a page's resources, fonts and descriptors, nested
/// form XObjects and field trees are a few levels each); a chain of thousands of indirect
/// objects, each shallow enough for the parser, would otherwise exhaust the stack (#1800).
pub(super) const MAX_COPY_DEPTH: usize = 256;

/// Keys that stay on the widget when a combined field/widget is split (#1810): the annotation's
/// appearance, placement and page. Field state (name, value, flags, default appearance) moves to
/// the new parent field, where the widgets inherit it.
pub(super) const WIDGET_KEYS: &[&[u8]] = &[
    b"Type",
    b"Subtype",
    b"Rect",
    b"P",
    b"AP",
    b"AS",
    b"MK",
    b"BS",
    b"Border",
    b"C",
    b"CA",
    b"F",
    b"H",
    b"R",
    b"NM",
    b"M",
    b"StructParent",
    b"StructParents",
    b"OC",
    b"Tabs",
    b"A",
    b"Contents",
    b"BM",
    b"Lang",
    b"AF",
];

pub(crate) struct Copier<'a> {
    pub(super) src: &'a Document,
    pub(crate) map: HashMap<ObjRef, ObjRef>,
    /// Source page → destination page, for rewriting `/P` and destinations.
    pub(super) pages: Rc<HashMap<ObjRef, ObjRef>>,
    pub(super) names: Rc<OnceCell<DestinationNames>>,
    /// Destination objects that are annotation dictionaries (fixed up after copying).
    pub(super) annots: Vec<ObjRef>,
    /// Top-level form fields reached through widgets.
    pub(super) fields: Vec<ObjRef>,
    /// Optional content groups copied: (source, destination).
    pub(crate) ocgs: Vec<(ObjRef, ObjRef)>,
    /// When only some pages are copied: the annotations on them and the fields above each, the
    /// only kids a copied field keeps (see `fields_on`). `None` keeps every kid. Shared, so the
    /// copiers made for a repeated page or an action don't each copy it.
    pub(super) kept: Option<Rc<HashSet<ObjRef>>>,
}

impl<'a> Copier<'a> {
    pub(crate) fn new(src: &'a Document, map: HashMap<ObjRef, ObjRef>, pages: HashMap<ObjRef, ObjRef>) -> Self {
        Copier { src, map, pages: Rc::new(pages), names: Rc::default(), annots: Vec::new(), fields: Vec::new(), ocgs: Vec::new(), kept: None }
    }

    /// Copy an indirect object (once), returning its destination reference.
    pub(super) fn copy_ref(&mut self, dst: &mut Document, r: ObjRef) -> Result<ObjRef, OrganizeError> {
        self.reference(dst, r, MAX_COPY_DEPTH)
    }

    fn reference(&mut self, dst: &mut Document, reference: ObjRef, budget: usize) -> Result<ObjRef, OrganizeError> {
        let target = match self.map.entry(reference) {
            std::collections::hash_map::Entry::Occupied(existing) => return Ok(*existing.get()),
            std::collections::hash_map::Entry::Vacant(slot) => *slot.insert(dst.add(Object::Null)),
        };
        let object = self.src.get(reference);
        if object.as_dict().is_some_and(|d| d.name(b"Type") == Some(b"OCG")) {
            self.ocgs.push((reference, target));
        }
        let copy = self.value(dst, &object, Some(target), budget)?;
        dst.set(target, copy);
        Ok(target)
    }

    pub(crate) fn copy_value(&mut self, dst: &mut Document, object: &Object, this: Option<ObjRef>) -> Result<Object, OrganizeError> {
        self.value(dst, object, this, MAX_COPY_DEPTH)
    }

    fn value(&mut self, dst: &mut Document, object: &Object, this: Option<ObjRef>, budget: usize) -> Result<Object, OrganizeError> {
        if !matches!(object, Object::Ref(_) | Object::Array(_) | Object::Dict(_) | Object::Stream(_)) {
            return Ok(object.clone());
        }
        if self.acts_on_none(object) {
            return Ok(Object::Null);
        }
        let next = budget
            .checked_sub(1)
            .ok_or_else(|| OrganizeError::Invalid(format!("the pages refer to objects nested more than {MAX_COPY_DEPTH} levels deep")))?;
        let copy = match object {
            Object::Ref(reference) => Object::Ref(self.reference(dst, *reference, next)?),
            Object::Array(values) => {
                let mut copies = Vec::with_capacity(values.len());
                for value in values {
                    copies.push(self.value(dst, value, None, next)?);
                }
                Object::Array(copies)
            }
            Object::Dict(dict) => Object::Dict(self.copy_dict(dst, dict, this, next)?),
            Object::Stream(stream) => {
                if self.src.reads_as_stored(stream) {
                    return Err(OrganizeError::Invalid(
                        "an attached file is encrypted and the document was opened without its password: open it with the password to copy it".into(),
                    ));
                }
                let mut copy = stream.clone();
                copy.dict = self.copy_dict(dst, &stream.dict, None, next)?;
                Object::Stream(copy)
            }
            leaf => leaf.clone(),
        };
        Ok(copy)
    }

    fn copy_dict(&mut self, dst: &mut Document, d: &Dict, this: Option<ObjRef>, budget: usize) -> Result<Dict, OrganizeError> {
        let annotation = d.name(b"Type") == Some(b"Annot") || (!d.contains(b"Type") && d.contains(b"Subtype") && d.contains(b"Rect"));
        let field = d.contains(b"FT") || (d.contains(b"T") && d.contains(b"Kids"));
        let action = matches!(d.name(b"S"), Some(b"SubmitForm" | b"ResetForm" | b"Hide"));
        let mut output = Dict::new();
        for (key, value) in d.iter() {
            let key_bytes = key.as_slice();
            if annotation && SKIP_ON_ANNOT.contains(&key_bytes) {
                continue;
            }
            let entry = if annotation && matches!(key_bytes, b"Dest" | b"A") {
                value.clone()
            } else if let Some(kept) = &self.kept
                && ((field && key_bytes == b"Kids") || (action && matches!(key_bytes, b"Fields" | b"T")))
            {
                let resolved = self.src.resolve(value);
                let entries: &[Object] = match resolved.as_array() {
                    Some(list) => list,
                    None if field && key_bytes == b"Kids" => &[],
                    None => std::slice::from_ref(value),
                };
                let filtered = entries.iter().filter(|object| object.as_ref().is_none_or(|r| kept.contains(&r))).cloned().collect();
                self.value(dst, &Object::Array(filtered), None, budget)?
            } else {
                self.value(dst, value, None, budget)?
            };
            output.set(key.clone(), entry);
        }
        if let Some(reference) = this {
            if annotation {
                self.annots.push(reference);
            }
            if field && !d.contains(b"Parent") {
                self.fields.push(reference);
            }
        }
        Ok(output)
    }

    /// Whether `o` is a reset or submit action that names only fields left behind (see `kept`).
    /// Its copy would list none, and readers (ours too) may take an empty list for every field,
    /// which is what an omitted one means (ISO 32000-2 §12.7.6). So it is not copied, nor are the
    /// actions after it, as with a link to a page left behind. A list of fields to leave out
    /// (Include/Exclude flag set) loses nothing.
    fn acts_on_none(&self, o: &Object) -> bool {
        let Some(allowed) = self.kept.as_deref() else { return false };
        let held;
        let action = match o {
            Object::Dict(dict) => Some(dict),
            Object::Ref(reference) if !self.map.contains_key(reference) => {
                held = self.src.resolve(o);
                held.as_dict()
            }
            _ => None,
        };
        let Some(action) = action else { return false };
        let is_filtering = matches!(action.name(b"S"), Some(b"ResetForm" | b"SubmitForm"));
        let excludes_fields = action.get(b"Flags").and_then(|flag| self.src.resolve(flag).as_int()).is_some_and(|flag| flag & 1 == 1);
        let Some(list) = action.get(b"Fields").filter(|_| is_filtering && !excludes_fields) else { return false };
        let resolved = self.src.resolve(list);
        let mut entries = resolved.as_array().map_or(std::slice::from_ref(list), Vec::as_slice).iter();
        let omitted = |entry: &Object| entry.as_ref().is_some_and(|reference| !allowed.contains(&reference));
        entries.next().is_some_and(omitted) && entries.all(omitted)
    }

    /// Map a source destination (explicit array or reference to one) to the destination
    /// document; `None` if it targets a page that was not copied.
    pub(super) fn map_dest(&self, dest: &Object) -> Option<Object> {
        self.resolve_target(dest, 5)
    }

    fn resolve_target(&self, value: &Object, steps: usize) -> Option<Object> {
        let steps = steps.checked_sub(1)?;
        match value {
            Object::Array(list) => {
                let (page, view) = list.split_first()?;
                let target = *self.pages.get(&page.as_ref()?)?;
                let result = std::iter::once(Object::Ref(target)).chain(view.iter().cloned()).collect();
                Some(Object::Array(result))
            }
            Object::Dict(dict) => self.resolve_target(dict.get(b"D")?, steps),
            Object::Name(key) | Object::String(craft_pdf::cos::PdfString { bytes: key, .. }) => {
                let names = self.names.get_or_init(|| DestinationNames::read(self.src));
                self.resolve_target(names.lookup(self.src, key)?.as_ref(), steps)
            }
            Object::Ref(_) => self.resolve_target(&self.src.resolve(value), steps),
            _ => None,
        }
    }

    /// Rewrite `/P`, `/Dest` and GoTo actions on copied annotations.
    pub(crate) fn fix_annotations(&mut self, dst: &mut Document, annot_pages: &HashMap<ObjRef, ObjRef>) -> Result<(), OrganizeError> {
        let annotations = std::mem::take(&mut self.annots);
        for reference in annotations {
            let object = dst.get(reference);
            let Some(mut annotation) = object.as_dict().cloned() else { continue };
            if let Some(&page) = annot_pages.get(&reference) {
                annotation.set(b"P".to_vec(), Object::Ref(page));
            }
            if let Some(target) = annotation.get(b"Dest") {
                let mapped = self.map_dest(&self.src.resolve(target));
                if let Some(mapped) = mapped {
                    annotation.set(b"Dest".to_vec(), mapped);
                } else {
                    annotation.remove(b"Dest");
                }
            }
            if let Some(action) = annotation.get(b"A").map(|action| self.src.resolve(action))
                && let Some(dict) = action.as_dict()
            {
                match self.annotation_action(dst, &action, dict)? {
                    Some(next) => annotation.set(b"A".to_vec(), next),
                    None => {
                        annotation.remove(b"A");
                    }
                }
            }
            dst.set(reference, Object::Dict(annotation));
        }
        Ok(())
    }

    fn annotation_action(&mut self, dst: &mut Document, action: &Object, dict: &Dict) -> Result<Option<Object>, OrganizeError> {
        if dict.name(b"S") == Some(b"GoTo") {
            return Ok(dict.get(b"D").and_then(|target| self.map_dest(&self.src.resolve(target))).map(|mapped| {
                let mut next = Dict::new();
                next.set(b"S".to_vec(), Object::name("GoTo"));
                next.set(b"D".to_vec(), mapped);
                Object::Dict(next)
            }));
        }
        if self.acts_on_none(action) {
            return Ok(None);
        }
        // Keep action-only identities out of the annotation and field registration lists.
        let mut copier = Copier::new(self.src, std::mem::take(&mut self.map), HashMap::new());
        copier.kept.clone_from(&self.kept);
        let result = copier.copy_value(dst, &Object::Dict(dict.clone()), None);
        self.map = copier.map;
        result.map(Some)
    }
}

/// Copy `o` from `src` into `dst`, reusing the copies listed in `map` (source → destination), so
/// an object the copied pages already brought along (an ICC profile) is not stored twice.
pub(crate) fn copy_object(dst: &mut Document, src: &Document, o: &Object, map: HashMap<ObjRef, ObjRef>) -> Result<Object, OrganizeError> {
    Copier::new(src, map, HashMap::new()).copy_value(dst, o, None)
}
