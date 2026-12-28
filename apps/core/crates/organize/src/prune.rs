//! Keeps only the XObjects a part's pages actually draw (Split / Extract Pages, #204).
//!
//! In a real book all pages share one `/Resources` dictionary, so every split part carried all
//! ~2,900 image XObjects while its 1,500 pages drew ~300 of them, and the part saved out at the
//! source's size. This pass follows each part's content streams (`Do`, form XObjects included)
//! and drops the `/XObject` entries no page names; the garbage-collecting rewrite on save then
//! drops the objects themselves.

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{CosError, DecodeBudget, Dict, Document, ObjRef, Object};

use crate::OrganizeError;

/// Form XObjects nested deeper than this are a broken file, not a reason to hang.
const MAX_FORM_DEPTH: u8 = 8;
/// Count every resource object and direct child; a graph beyond this is left unpruned.
const MAX_GLYPH_RESOURCE_WORK: usize = 10_000;

/// The dictionary a set of drawn names belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum XKey {
    /// An indirect `/XObject` dictionary.
    XObject(ObjRef),
    /// An inline `/XObject` dictionary inside an indirect resources object.
    Resources(ObjRef),
    /// Everything inline on the page itself.
    Page(ObjRef),
}

/// Who owns the resources currently being walked, for the key drawn names are recorded under.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Owner {
    /// An indirect resources object (a page's, or a form XObject's own).
    Resources(ObjRef),
    /// Resources inline on the page.
    Page(ObjRef),
}

/// A resource dictionary borrowed from its input or held by an indirect COS object.
enum ResourceDictionary<'a> {
    Direct(&'a Dict),
    Indirect(std::sync::Arc<Object>),
}

impl ResourceDictionary<'_> {
    fn dict(&self) -> Option<&Dict> {
        match self {
            Self::Direct(dict) => Some(dict),
            Self::Indirect(object) => object.as_dict(),
        }
    }
}

struct Pruner<'a> {
    doc: &'a Document,
    used: HashMap<XKey, HashSet<Vec<u8>>>,
    /// Dictionaries whose drawn names can't be known for certain (undecodable content, Type 3
    /// glyphs drawing through them). They are left untouched: pruning must never drop an XObject
    /// something still draws.
    unsure: HashSet<XKey>,
    /// An overlarge glyph-resource graph is not safe to prune at all.
    glyph_budget_exhausted: bool,
    /// Nor is a file with forms nested past [`MAX_FORM_DEPTH`]: what the forms there draw isn't
    /// read, and they may draw it through resources shared with content that was.
    too_deep: bool,
    glyph_work_left: usize,
    glyph_seen: HashSet<ObjRef>,
    /// An indirect font's explicit resources have one owner regardless of which page uses it.
    glyph_fonts: HashSet<ObjRef>,
    examined_resources: HashSet<Owner>,
    /// Forms already analysed, with the owner of the resources they drew against: drawing one
    /// again records nothing new, and re-reading it on every `Do` is exponential in the nesting.
    forms_seen: HashSet<(ObjRef, Owner)>,
    /// Owners of resources that content not read whole drew against, whose every form was read
    /// as drawn ([`Pruner::unread`]): once is enough.
    partly_read: HashSet<Owner>,
}

impl Pruner<'_> {
    /// Mark the `/XObject` dictionary of `resources` as one not to prune.
    fn distrust(&mut self, resources: &Dict, owner: Owner) {
        if let Some((_, key)) = self.xobjects(resources, owner) {
            self.unsure.insert(key);
        }
    }

    fn glyph_work(&mut self, count: usize) -> bool {
        match self.glyph_work_left.checked_sub(count) {
            Some(remaining) if !self.glyph_budget_exhausted => {
                self.glyph_work_left = remaining;
                true
            }
            _ => {
                self.glyph_budget_exhausted = true;
                false
            }
        }
    }

    /// Walk one object's direct children without cloning them or recursing. Referenced objects
    /// go on a separate work list, so their borrowed dictionaries stay alive during this pass.
    fn protect_glyph_tree(&mut self, object: &Object, referenced: &mut Vec<ObjRef>) {
        let mut pending = vec![object];
        if !self.glyph_work(pending.len()) {
            return;
        }
        while let Some(child) = pending.pop() {
            if let Some(reference) = child.as_ref() {
                self.unsure.extend([XKey::XObject(reference), XKey::Resources(reference), XKey::Page(reference)]);
                if self.glyph_seen.insert(reference) {
                    referenced.push(reference);
                }
            } else if let Some(array) = child.as_array() {
                if !self.glyph_work(array.len()) {
                    return;
                }
                pending.extend(array);
            } else if let Some(dict) = child.as_dict() {
                if !self.glyph_work(dict.len()) {
                    return;
                }
                pending.extend(dict.iter().map(|(_, value)| value));
            }
        }
    }

    /// Glyph programs are not interpreted here. Keep every resource owner reachable from their
    /// resource graph, including nested forms, patterns and soft masks. Data bytes are never
    /// decoded; references are visited once and all direct children count against the budget.
    fn protect_glyph_object(&mut self, object: &Object) {
        let mut pending = Vec::new();
        self.protect_glyph_tree(object, &mut pending);
        let mut index = 0;
        while !self.glyph_budget_exhausted {
            let Some(&reference) = pending.get(index) else { return };
            index += 1;
            self.protect_glyph_tree(&self.doc.get(reference), &mut pending);
        }
    }

    fn protect_type3_resources(&mut self, resources: &Dict, owner: Owner) {
        if self.glyph_budget_exhausted || !self.examined_resources.insert(owner) {
            return;
        }
        let Some(fonts) = resources.get(b"Font").map(|f| self.doc.resolve(f)) else { return };
        let Some(fonts) = fonts.as_dict() else { return };
        // Bound discovery too, but don't spend the glyph-graph budget repeatedly examining an
        // ordinary shared font catalog on every page of a large document.
        if fonts.len() > MAX_GLYPH_RESOURCE_WORK {
            self.glyph_budget_exhausted = true;
            return;
        }
        for (_, font) in fonts.iter() {
            if self.glyph_budget_exhausted {
                return;
            }
            let font_ref = font.as_ref();
            let resolved = self.doc.resolve(font);
            let Some(font) = resolved.as_dict().filter(|f| f.name(b"Subtype") == Some(b"Type3")) else { continue };
            if let Some(glyph_resources) = font.get(b"Resources") {
                if let Some(r) = font_ref
                    && !self.glyph_fonts.insert(r)
                {
                    continue;
                }
                self.protect_glyph_object(glyph_resources);
            } else {
                self.distrust(resources, owner);
                // This root dictionary is already owned by the content caller. Only its
                // referenced descendants can share additional owners elsewhere in the file.
                for (_, value) in resources.iter() {
                    self.protect_glyph_object(value);
                    if self.glyph_budget_exhausted {
                        return;
                    }
                }
            }
        }
    }

    /// The `/XObject` dictionary of `resources`, with the key its drawn names belong to.
    fn xobjects<'a>(&self, resources: &'a Dict, owner: Owner) -> Option<(ResourceDictionary<'a>, XKey)> {
        let definition = resources.get(b"XObject")?;
        let pair = match definition {
            Object::Ref(reference) => (ResourceDictionary::Indirect(self.doc.resolve(definition)), XKey::XObject(*reference)),
            direct => {
                let key = match owner {
                    Owner::Resources(r) => XKey::Resources(r),
                    Owner::Page(p) => XKey::Page(p),
                };
                (ResourceDictionary::Direct(direct.as_dict()?), key)
            }
        };
        pair.0.dict()?;
        Some(pair)
    }

    /// Record every XObject name `data` draws with `Do`, descending into form XObjects.
    fn content(&mut self, data: &[u8], resources: &Dict, owner: Owner, depth: u8) {
        self.protect_type3_resources(resources, owner);
        let Some((xobjects, key)) = self.xobjects(resources, owner) else {
            return;
        };
        if depth > MAX_FORM_DEPTH {
            self.too_deep = true;
            return;
        }
        let Some(xobjects) = xobjects.dict() else { return };
        for op in craft_pdf::cos::content::parse(data).ops {
            if op.op.as_slice() != b"Do" {
                continue;
            }
            let Some(name) = op.name(0) else { continue };
            self.used.entry(key).or_default().insert(name.to_vec());
            self.form(xobjects, name, resources, owner, depth);
        }
    }

    /// For content that can't be read whole (damaged partway, or not decoding at all): what it
    /// draws is unknown, so its `/XObject` dictionary is kept whole, and every form there is read
    /// as drawn, which also reads every form the part before any damage draws. A form whose
    /// resources are shared keeps what it draws from them too.
    fn unread(&mut self, resources: &Dict, owner: Owner, depth: u8) {
        self.protect_type3_resources(resources, owner);
        let Some((xobjects, key)) = self.xobjects(resources, owner) else { return };
        self.unsure.insert(key);
        if depth > MAX_FORM_DEPTH {
            self.too_deep = true;
            return;
        }
        if !self.partly_read.insert(owner) {
            return;
        }
        let Some(xobjects) = xobjects.dict() else { return };
        for (name, _) in xobjects.iter() {
            self.form(xobjects, name, resources, owner, depth);
        }
    }

    /// Record what the XObject `name` of `xobjects` draws when it is a form, drawn from content
    /// with `resources`.
    fn form(&mut self, xobjects: &Dict, name: &[u8], resources: &Dict, owner: Owner, depth: u8) {
        let Some(r) = xobjects.get(name).and_then(Object::as_ref) else { return };
        let Object::Stream(s) = &*self.doc.get(r) else { return };
        // A `/Subtype` given by reference reads as no form here, as wherever the workspace tells
        // forms from images (redaction, edit and Optimize among them): resolving it is a change
        // across all of them.
        if s.dict.name(b"Subtype") != Some(b"Form") {
            return;
        }
        let indirect;
        let (inner, inner_owner) = match s.dict.get(b"Resources") {
            Some(Object::Ref(reference)) => {
                indirect = self.doc.get(*reference);
                let Some(dict) = indirect.as_dict() else { return };
                (dict, Owner::Resources(*reference))
            }
            Some(direct) => {
                let Some(dict) = direct.as_dict() else { return };
                (dict, Owner::Resources(r))
            }
            None => (resources, owner),
        };
        if !self.forms_seen.insert((r, inner_owner)) {
            return;
        }
        #[cfg(test)]
        crate::work(1);
        match DecodeBudget::new(usize::MAX, 0).decode_with_damage(self.doc, s, usize::MAX) {
            Ok((data, false)) => self.content(&data, inner, inner_owner, depth + 1),
            Ok((_, true)) | Err(_) => self.unread(inner, inner_owner, depth + 1),
        }
    }
}

/// The page's content, concatenated (`/Contents` may be one stream or an array) with a space
/// between pieces as the renderer joins them, decoded against one page's [`DecodeBudget`], and
/// whether a stream is damaged partway (its part is then what decoded before the damage). An
/// error when a stream can't be decoded or the budget runs out: the page may draw names that
/// can't be seen.
pub(crate) fn content_bytes(doc: &Document, contents: &Object) -> Result<(Vec<u8>, bool), CosError> {
    DecodeBudget::page().decode_contents_with_damage(doc, contents).into_iter().try_fold((Vec::new(), false), |(mut out, damaged), stream| {
        let (decoded, partial) = stream?;
        out.extend_from_slice(&decoded);
        out.push(b' ');
        Ok((out, damaged || partial))
    })
}

/// The resources of a page (as `walk` reports them) with their owner.
fn resolve_resources<'a>(doc: &Document, resources: &'a Object, page: ObjRef) -> Option<(ResourceDictionary<'a>, Owner)> {
    match resources {
        Object::Ref(r) => Some((ResourceDictionary::Indirect(doc.get(*r)), Owner::Resources(*r))),
        Object::Dict(dict) => Some((ResourceDictionary::Direct(dict), Owner::Page(page))),
        _ => None,
    }
}

/// Drop the entries `names` never draws. Returns how many were removed.
fn drop_unused(xobjects: &mut Dict, names: &HashSet<Vec<u8>>) -> usize {
    let mut retained = Dict::new();
    for (name, value) in xobjects.iter().filter(|(name, _)| names.contains(*name)) {
        retained.set(name.clone(), value.clone());
    }
    let removed = xobjects.len() - retained.len();
    if removed != 0 {
        *xobjects = retained;
    }
    removed
}

/// Filter the dictionary `key` names to `names`.
fn filter_at(doc: &mut Document, key: XKey, names: &HashSet<Vec<u8>>) -> Result<usize, OrganizeError> {
    let (object, path): (ObjRef, &[&[u8]]) = match key {
        XKey::XObject(owner) => (owner, &[]),
        XKey::Resources(owner) => (owner, &[b"XObject"]),
        XKey::Page(owner) => (owner, &[b"Resources", b"XObject"]),
    };
    let current = doc.get(object);
    let Some(dict) = current.as_dict() else {
        if path.is_empty() {
            doc.update_dict(object, |_| ())?;
        }
        return Ok(0);
    };
    let mut leaves = dict;
    for entry in path {
        let Some(next) = leaves.get(entry).filter(|value| value.as_ref().is_none()).and_then(Object::as_dict) else { return Ok(0) };
        leaves = next;
    }
    let mut retained = leaves.clone();
    let removed = drop_unused(&mut retained, names);
    if removed == 0 {
        return Ok(0);
    }
    match path {
        [] => doc.update_dict(object, |dict| *dict = retained)?,
        [key] => doc.update_dict(object, |dict| dict.set(key.to_vec(), Object::Dict(retained)))?,
        [resources, xobjects] => {
            let Some(mut expanded) = dict.get(resources).and_then(Object::as_dict).cloned() else { return Ok(0) };
            expanded.set(xobjects.to_vec(), Object::Dict(retained));
            doc.update_dict(object, |dict| dict.set(resources.to_vec(), Object::Dict(expanded)))?;
        }
        _ => {}
    }
    Ok(removed)
}

/// Drop the page-resource entries the document's pages never draw. Returns how many were removed.
pub(crate) fn prune_unused_xobjects(doc: &mut Document) -> Result<usize, OrganizeError> {
    let mut pruner = Pruner {
        doc,
        used: HashMap::new(),
        unsure: HashSet::new(),
        glyph_budget_exhausted: false,
        too_deep: false,
        glyph_work_left: MAX_GLYPH_RESOURCE_WORK,
        glyph_seen: HashSet::new(),
        glyph_fonts: HashSet::new(),
        examined_resources: HashSet::new(),
        forms_seen: HashSet::new(),
        partly_read: HashSet::new(),
    };
    crate::visit_pages::<()>(doc, |page, [resources, _, _, _]| {
        if let Some((resources, owner)) = resources.and_then(|value| resolve_resources(doc, value, page)) {
            let object = doc.get(page);
            if let (Some(dict), Some(contents)) = (resources.dict(), object.as_dict().and_then(|dict| dict.get(b"Contents"))) {
                match content_bytes(doc, contents) {
                    Ok((data, false)) if data.is_empty() => {}
                    Ok((data, false)) => pruner.content(&data, dict, owner, 0),
                    Ok((_, true)) | Err(_) => pruner.unread(dict, owner, 0),
                }
            }
        }
        if pruner.glyph_budget_exhausted || pruner.too_deep { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
    })?;
    let Pruner { used, unsure, glyph_budget_exhausted, too_deep, .. } = pruner;
    if glyph_budget_exhausted || too_deep {
        return Ok(0);
    }
    let mut removed = 0;
    for (key, names) in used {
        if !unsure.contains(&key) {
            removed += filter_at(doc, key, &names)?;
        }
    }
    Ok(removed)
}
