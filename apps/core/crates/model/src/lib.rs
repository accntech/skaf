//! Page geometry and bounded traversal of a PDF document's page tree.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod mime;
pub mod time_picture;

use std::collections::HashSet;
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

pub use mime::mime_for_name;

/// Attributes supplied by the nearest enclosing page-tree node when absent on a leaf.
pub const INHERITABLE: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];
pub const MAX_USER_UNIT: f64 = 75_000.0;
pub const MAX_INHERITED_COPIES: usize = 1 << 30;

const LETTER: Rectangle = Rectangle([0.0, 0.0, 612.0, 792.0]);
const MIN_SIDE: f64 = 1.0 / 4096.0;
const MAX_NODES: usize = 1_000_000;
type Ancestors = [Option<usize>; INHERITABLE.len()];

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub obj: ObjRef,
    pub dict: Dict,
}

#[derive(Clone, Copy)]
struct Rectangle([f64; 4]);

impl Rectangle {
    fn from_pdf(doc: &Document, value: &Object) -> Option<Self> {
        examine(doc, value, |value| {
            let mut numbers = value.as_array()?.iter();
            let mut coords = [0.0; 4];
            for coordinate in &mut coords {
                *coordinate = examine(doc, numbers.next()?, Object::as_f64).filter(|n| n.is_finite())?;
            }
            let [left, bottom, right, top] = coords;
            Some(Self([left.min(right), bottom.min(top), right.max(left), top.max(bottom)]))
        })
    }

    fn spans(self) -> [f64; 2] {
        [self.0[2] - self.0[0], self.0[3] - self.0[1]]
    }

    fn restrict(self, region: Self) -> Self {
        let [a, b, c, d] = self.0;
        let [x, y, right, top] = region.0;
        Self([a.max(x), b.max(y), c.min(right), d.min(top)])
    }

    fn usable(self) -> bool {
        self.spans().into_iter().all(|span| span > MIN_SIDE && (span * MAX_USER_UNIT).is_finite())
    }
}

fn examine<T>(doc: &Document, value: &Object, read: impl FnOnce(&Object) -> T) -> T {
    // The COS resolver owns its result. Borrow direct values, including box arrays,
    // to avoid copying objects unrelated to the numeric data being inspected.
    if value.as_ref().is_some() { read(&doc.resolve(value)) } else { read(value) }
}

impl Page {
    fn box_value(&self, doc: &Document, name: &[u8]) -> Option<Rectangle> {
        Rectangle::from_pdf(doc, self.dict.get(name)?)
    }

    fn media_region(&self, doc: &Document) -> Rectangle {
        self.box_value(doc, b"MediaBox").filter(|r| r.usable()).unwrap_or(LETTER)
    }

    fn clipped_region(&self, doc: &Document, name: &[u8], media: Rectangle) -> Option<Rectangle> {
        let region = self.box_value(doc, name)?.restrict(media);
        region.usable().then_some(region)
    }

    /// Normalized media box in user space. Missing or unusable boxes use US Letter.
    pub fn media(&self, doc: &Document) -> [f64; 4] {
        self.media_region(doc).0
    }

    /// Visible crop region inside the media box, in user space.
    pub fn crop(&self, doc: &Document) -> [f64; 4] {
        let media = self.media_region(doc);
        self.clipped_region(doc, b"CropBox", media).unwrap_or(media).0
    }

    /// Read an optional boundary box and fall back to the visible crop region.
    pub fn boundary_box(&self, doc: &Document, key: &[u8]) -> [f64; 4] {
        let media = self.media_region(doc);
        self.clipped_region(doc, key, media).or_else(|| self.clipped_region(doc, b"CropBox", media)).unwrap_or(media).0
    }

    /// Effective clockwise rotation in quarter turns expressed as degrees.
    pub fn rotation(&self, doc: &Document) -> i64 {
        self.dict
            .get(b"Rotate")
            .and_then(|value| examine(doc, value, Object::as_int))
            .filter(|angle| angle % 90 == 0)
            .map_or(0, |angle| angle.rem_euclid(360))
    }

    /// Points per user-space unit. Only the leaf's value applies.
    pub fn user_unit(&self, doc: &Document) -> f64 {
        let unit = self.dict.get(b"UserUnit").and_then(|value| examine(doc, value, Object::as_f64)).unwrap_or(1.0);
        if unit >= 1.0 { unit.min(MAX_USER_UNIT) } else { 1.0 }
    }

    /// Width and height in displayed points.
    pub fn display_size(&self, doc: &Document) -> (f64, f64) {
        let unit = self.user_unit(doc);
        let mut size = Rectangle(self.crop(doc)).spans();
        if matches!(self.rotation(doc), 90 | 270) {
            size.swap(0, 1);
        }
        (size[0] * unit, size[1] * unit)
    }

    /// Transform displayed points (bottom-left origin) into PDF user space.
    pub fn view_matrix(&self, doc: &Document) -> [f64; 6] {
        let mut matrix = view_matrix_for(self.rotation(doc), self.crop(doc));
        let unit = self.user_unit(doc);
        if unit != 1.0 {
            for component in &mut matrix[..4] {
                *component /= unit;
            }
        }
        matrix
    }
}

/// Transform a rotated region from displayed space into the enclosing coordinate system.
pub fn view_matrix_for(rotation: i64, crop: [f64; 4]) -> [f64; 6] {
    let origin = match rotation {
        90 => [crop[2], crop[1]],
        180 => [crop[2], crop[3]],
        270 => [crop[0], crop[3]],
        _ => [crop[0], crop[1]],
    };
    let [a, b, c, d] = match rotation {
        90 => [0.0, 1.0, -1.0, 0.0],
        180 => [-1.0, 0.0, 0.0, -1.0],
        270 => [0.0, -1.0, 1.0, 0.0],
        _ => [1.0, 0.0, 0.0, 1.0],
    };
    [a, b, c, d, origin[0], origin[1]]
}

/// Materialize document-order leaves, cutting off cycles and bounded traversal.
pub fn pages(doc: &Document) -> Vec<Page> {
    PageTree::new(doc).collect()
}

/// Fetch one leaf without cloning dictionaries for the pages that precede it.
pub fn page_at(doc: &Document, index: usize) -> Option<Page> {
    PageTree::new(doc).nth(index)
}

fn weight(object: &Object, depth: usize) -> usize {
    if depth > 256 {
        return usize::MAX;
    }
    let mut cost = std::mem::size_of::<Object>();
    match object {
        Object::String(s) => cost = cost.saturating_add(s.bytes.len()),
        Object::Name(name) => cost = cost.saturating_add(name.len()),
        Object::Array(children) => {
            for value in children {
                cost = cost.saturating_add(weight(value, depth + 1));
            }
        }
        Object::Dict(dict) => cost = cost.saturating_add(dict_weight(dict, depth)),
        Object::Stream(stream) => cost = cost.saturating_add(dict_weight(&stream.dict, depth)),
        _ => {}
    }
    cost
}

fn dict_weight(dict: &Dict, depth: usize) -> usize {
    dict.iter().map(|(key, value)| key.len().saturating_add(weight(value, depth + 1))).fold(0, usize::saturating_add)
}

struct Branch {
    object: Arc<Object>,
    indirect_children: Option<Arc<Object>>,
    cursor: usize,
    prior: Ancestors,
    cost: [usize; INHERITABLE.len()],
}

impl Branch {
    fn next_child(&mut self) -> Option<Option<ObjRef>> {
        let list = if let Some(array) = &self.indirect_children { array.as_array() } else { self.object.as_dict()?.get(b"Kids")?.as_array() }?;
        let value = list.get(self.cursor)?;
        self.cursor += 1;
        Some(value.as_ref())
    }
}

// The stack owns one object per ancestor, with a separate owner only for an
// indirect /Kids array. Inherited attributes use stack indexes, so descending
// branches need no extra reference-count updates for inherited values.
struct PageTree<'a> {
    doc: &'a Document,
    root: Option<ObjRef>,
    pending: Vec<Branch>,
    active: Ancestors,
    visited: HashSet<ObjRef>,
    budget: usize,
}

impl<'a> PageTree<'a> {
    fn new(doc: &'a Document) -> Self {
        Self::with_budget(doc, MAX_INHERITED_COPIES)
    }

    fn with_budget(doc: &'a Document, budget: usize) -> Self {
        let root = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages"));
        Self { doc, root, pending: Vec::new(), active: [None; INHERITABLE.len()], visited: HashSet::new(), budget }
    }

    fn next_ref(&mut self) -> Option<ObjRef> {
        if self.root.is_some() {
            return self.root.take();
        }
        while let Some(branch) = self.pending.last_mut() {
            match branch.next_child() {
                Some(Some(child)) => return Some(child),
                Some(None) => {}
                None => {
                    self.active = branch.prior;
                    self.pending.pop();
                }
            }
        }
        None
    }

    fn enter(&mut self, object: Arc<Object>) {
        let Some(dict) = object.as_dict() else { return };
        let indirect_children = match dict.get(b"Kids") {
            Some(Object::Ref(reference)) => Some(self.doc.get(*reference)),
            Some(Object::Array(_)) => None,
            _ => return,
        };
        let previous = self.active;
        let mut costs = [0; INHERITABLE.len()];
        for (slot, key) in INHERITABLE.iter().enumerate() {
            if let Some(value) = dict.get(key) {
                costs[slot] = weight(value, 0);
                self.active[slot] = Some(self.pending.len());
            }
        }
        self.pending.push(Branch { object, indirect_children, cursor: 0, prior: previous, cost: costs });
    }

    fn leaf(&mut self) -> Option<(ObjRef, Arc<Object>)> {
        while let Some(reference) = self.next_ref() {
            if self.visited.len() >= MAX_NODES {
                self.pending.clear();
                return None;
            }
            if !self.visited.insert(reference) {
                continue;
            }
            let entry = self.doc.get(reference);
            let Some(dict) = entry.as_dict() else { continue };
            let kind = dict.name(b"Type");
            if kind == Some(b"Pages") || (kind != Some(b"Page") && dict.contains(b"Kids")) {
                self.enter(entry);
                continue;
            }
            let inherited = self.active.iter().enumerate().fold(0usize, |cost, (slot, &ancestor)| match ancestor {
                Some(index) if !dict.contains(INHERITABLE[slot]) => cost.saturating_add(self.pending[index].cost[slot]),
                _ => cost,
            });
            let Some(budget) = self.budget.checked_sub(inherited) else {
                self.pending.clear();
                return None;
            };
            self.budget = budget;
            return Some((reference, entry));
        }
        None
    }

    fn materialize(&self, obj: ObjRef, entry: Arc<Object>) -> Option<Page> {
        let mut dict = entry.as_dict()?.clone();
        for (slot, ancestor) in self.active.iter().enumerate() {
            let key = INHERITABLE[slot];
            if !dict.contains(key)
                && let Some(index) = ancestor
                && let Some(value) = self.pending[*index].object.as_dict().and_then(|node| node.get(key))
            {
                dict.set(key.to_vec(), value.clone());
            }
        }
        Some(Page { obj, dict })
    }
}

impl Iterator for PageTree<'_> {
    type Item = Page;

    fn next(&mut self) -> Option<Page> {
        self.nth(0)
    }

    fn nth(&mut self, index: usize) -> Option<Page> {
        // Count the skipped leaves against the same budget as a full scan.
        for _ in 0..index {
            self.leaf()?;
        }
        let (reference, entry) = self.leaf()?;
        self.materialize(reference, entry)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn doc(rotate: i64) -> Document {
        doc_with(rotate, "", "")
    }

    /// `pages` and `page` add entries to the page tree node and to the page.
    fn doc_with(rotate: i64, pages: &str, page: &str) -> Document {
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] /Rotate {rotate} /Resources << /Font << >> >> {pages} >>"),
            format!("<< /Type /Page /Parent 2 0 R /CropBox [10 20 210 320] {page} >>"),
        ];
        doc_from(&objs)
    }

    /// A document whose objects 1, 2, … are `objs`, object 1 its catalog.
    fn doc_from(objs: &[String]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offs = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let x = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).as_bytes());
        Document::open(Arc::new(out)).unwrap()
    }

    /// A page with no `/MediaBox`, its own or inherited, is US Letter, the size the renderer
    /// and the inspector use too (hayro-syntax patch 44; ISO 32000-2 Table 31 gives no default).
    #[test]
    fn a_page_without_a_media_box_is_letter() {
        let d = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R >>".to_string(),
        ]);
        let p = &pages(&d)[0];
        assert_eq!(p.crop(&d), [0.0, 0.0, 612.0, 792.0]);
        assert_eq!(p.display_size(&d), (612.0, 792.0));
    }

    /// A page without a `/MediaBox` of its own inherits its `/Pages` parent's (ISO 32000-2
    /// §7.7.3.4): only a box neither has falls back to US Letter.
    #[test]
    fn a_page_inherits_its_parents_media_box_before_falling_back_to_letter() {
        let d = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >>".to_string(),
            "<< /Type /Page /Parent 2 0 R >>".to_string(),
        ]);
        let p = &pages(&d)[0];
        assert_eq!(p.crop(&d), [0.0, 0.0, 300.0, 400.0]);
        assert_eq!(p.display_size(&d), (300.0, 400.0));
    }

    /// The box can come from further up: a grandparent `/Pages` node's `/MediaBox`, through a
    /// `/Pages` node without one, with its origin away from 0 0 kept in the crop and view matrix.
    #[test]
    fn a_page_inherits_a_grandparents_media_box_with_its_origin() {
        let d = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [100 200 400 600] >>".to_string(),
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 3 0 R >>".to_string(),
        ]);
        let p = &pages(&d)[0];
        assert_eq!(p.crop(&d), [100.0, 200.0, 400.0, 600.0]);
        assert_eq!(p.display_size(&d), (300.0, 400.0));
        assert_eq!(p.view_matrix(&d), view_matrix_for(0, [100.0, 200.0, 400.0, 600.0]));
        assert_ne!(p.view_matrix(&d), view_matrix_for(0, [0.0, 0.0, 300.0, 400.0]), "the origin is kept");
    }

    /// The nearest ancestor's `/MediaBox` wins over the root's, origin and all: the crop and the view matrix come from
    /// the intermediate `/Pages` node's box.
    #[test]
    fn a_page_takes_its_nearest_ancestors_media_box_and_origin() {
        let d = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_string(),
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 /MediaBox [100 200 400 600] >>".to_string(),
            "<< /Type /Page /Parent 3 0 R >>".to_string(),
        ]);
        let p = &pages(&d)[0];
        assert_eq!(p.crop(&d), [100.0, 200.0, 400.0, 600.0]);
        assert_eq!(p.view_matrix(&d), view_matrix_for(0, [100.0, 200.0, 400.0, 600.0]));
    }

    /// An intermediate `/Pages` node's `/MediaBox` without area is the inherited one, so the page is US Letter, not
    /// its grandparent's box.
    #[test]
    fn a_nearest_media_box_without_area_gives_letter_not_a_further_ancestors() {
        let d = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >>".to_string(),
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 /MediaBox [0 0 0 0] >>".to_string(),
            "<< /Type /Page /Parent 3 0 R >>".to_string(),
        ]);
        let p = &pages(&d)[0];
        assert_eq!(p.crop(&d), [0.0, 0.0, 612.0, 792.0]);
    }

    /// A `/MediaBox` without area (`[0 0 0 0]`) is US Letter too, as the renderer draws it.
    #[test]
    fn a_page_whose_media_box_has_no_area_is_letter() {
        let d = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 0 0] >>".to_string(),
        ]);
        let p = &pages(&d)[0];
        assert_eq!(p.crop(&d), [0.0, 0.0, 612.0, 792.0]);
        assert_eq!(p.display_size(&d), (612.0, 792.0));
    }

    #[test]
    fn leaf_values_override_inherited_values_even_without_copy_budget() {
        let doc = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Resources << /ParentResource true >> >>".into(),
            "<< /Type /Page /Parent 2 0 R /Resources << /LeafResource true >> >>".into(),
            "<< /Type /Page /Parent 2 0 R >>".into(),
        ]);
        let pages: Vec<_> = PageTree::with_budget(&doc, 0).collect();
        assert_eq!(pages.len(), 1);
        let resources = pages[0].dict.get(b"Resources").and_then(Object::as_dict).unwrap();
        assert!(resources.contains(b"LeafResource"));
    }

    #[test]
    fn inherited_copies_stop_at_a_budget() {
        let mut d = doc(0);
        let root = ObjRef { num: 2, generation: 0 };
        let leaf = d.get(ObjRef { num: 3, generation: 0 }).as_dict().unwrap().clone();
        let kids: Vec<_> = (0..200).map(|_| Object::Ref(d.add(leaf.clone()))).collect();
        let mut resources = Dict::new();
        resources.set(b"Payload".to_vec(), Object::Array(vec![Object::Int(42); 8192]));
        let resources = Object::Dict(resources);
        let each = weight(&resources, 0);
        d.update_dict(root, |dict| {
            dict.set(b"Kids".to_vec(), Object::Array(kids));
            dict.set(b"Resources".to_vec(), resources);
        })
        .unwrap();
        let budget = 1 << 20;
        let pages: Vec<Page> = PageTree::with_budget(&d, budget).collect();
        let copied: usize = pages.iter().filter_map(|p| p.dict.get(b"Resources")).map(|r| weight(r, 0)).sum();
        assert!(copied <= budget, "{copied} bytes of inherited values copied into {} pages", pages.len());
        assert_eq!(pages.len(), budget / each);
        assert_eq!(super::pages(&d).len(), 200);
    }

    #[test]
    fn repeated_children_do_not_queue_resource_copies() {
        let mut d = doc(0);
        let root = ObjRef { num: 2, generation: 0 };
        let leaf = ObjRef { num: 3, generation: 0 };
        d.update_dict(root, |dict| {
            // Modest fixture: the assertion measures retained work, not an OOM or timing.
            dict.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(leaf); 128]));
            let mut resources = Dict::new();
            resources.set(b"Payload".to_vec(), Object::Array(vec![Object::Int(42); 1024]));
            dict.set(b"Resources".to_vec(), Object::Dict(resources));
        })
        .unwrap();
        let mut walk = PageTree::new(&d);
        let p = walk.next().unwrap();
        assert_eq!(p.obj, leaf);
        assert_eq!(p.dict.get(b"Resources").unwrap().as_dict().unwrap().get(b"Payload").unwrap().as_array().unwrap().len(), 1024);
        assert!(walk.pending.len() <= 2, "duplicate edges retained {} pending entries", walk.pending.len());
        assert!(walk.next().is_none());
    }

    #[test]
    fn shared_children_keep_depth_first_order_and_nearest_attributes() {
        let mut d = doc(0);
        let root = ObjRef { num: 2, generation: 0 };
        let leaf = ObjRef { num: 3, generation: 0 };
        let mut second = d.get(leaf).as_dict().unwrap().clone();
        second.set(b"Rotate".to_vec(), Object::Int(180));
        let second = d.add(second);
        let mut branch = Dict::new();
        branch.set(b"Type".to_vec(), Object::name("Pages"));
        branch.set(b"Rotate".to_vec(), Object::Int(90));
        // A cycle, a shared child, an invalid entry, and an indirect Kids array.
        let kids = d.add(Object::Array(vec![Object::Ref(root), Object::Null, Object::Ref(leaf), Object::Ref(second)]));
        branch.set(b"Kids".to_vec(), Object::Ref(kids));
        let branch = d.add(branch);
        d.update_dict(root, |dict| {
            dict.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(branch), Object::Ref(leaf), Object::Ref(second)]));
        })
        .unwrap();
        let pages = pages(&d);
        assert_eq!(pages.iter().map(|p| p.obj).collect::<Vec<_>>(), vec![leaf, second]);
        assert_eq!(pages[0].rotation(&d), 90, "first depth-first occurrence supplies inheritance");
        assert_eq!(pages[1].rotation(&d), 180, "a leaf's own attribute wins");
        assert!(pages.iter().all(|p| p.dict.contains(b"Resources")));
    }

    #[test]
    fn wide_page_tree_retains_only_ancestor_cursors() {
        let mut d = doc(0);
        let root = ObjRef { num: 2, generation: 0 };
        let leaf = d.get(ObjRef { num: 3, generation: 0 }).as_dict().unwrap().clone();
        let kids: Vec<Object> = (0..64).map(|_| Object::Ref(d.add(leaf.clone()))).collect();
        d.update_dict(root, |dict| dict.set(b"Kids".to_vec(), Object::Array(kids.clone()))).unwrap();
        let mut walk = PageTree::new(&d);
        for kid in kids {
            assert_eq!(walk.next().unwrap().obj, kid.as_ref().unwrap());
            assert!(walk.pending.len() <= 2);
        }
        assert!(walk.next().is_none());
    }

    #[test]
    fn targeted_lookup_restores_ancestor_values_for_later_branches() {
        let doc = doc_from(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 5 0 R] /Rotate 180 >>".into(),
            "<< /Type /Pages /Kids [4 0 R] /Rotate 90 >>".into(),
            "<< /Type /Page /Parent 3 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R >>".into(),
        ]);
        let all = pages(&doc);
        assert_eq!(all[0].rotation(&doc), 90);
        assert_eq!(all[1].rotation(&doc), 180);
        for (index, page) in all.iter().enumerate() {
            assert_eq!(page_at(&doc, index).as_ref(), Some(page));
        }
        assert!(page_at(&doc, all.len()).is_none());
        let each = weight(&Object::Int(90), 0);
        assert!(PageTree::with_budget(&doc, each).nth(1).is_none());
    }

    fn apply(m: [f64; 6], x: f64, y: f64) -> [f64; 2] {
        [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
    }

    #[test]
    fn inherited_attributes_and_display_geometry() {
        for rotate in [0, 90, 180, 270, 450] {
            let d = doc(rotate);
            let p = &pages(&d)[0];
            assert!(p.dict.contains(b"Resources") && p.dict.contains(b"MediaBox"));
            assert_eq!(p.crop(&d), [10.0, 20.0, 210.0, 320.0]);
            let (w, h) = p.display_size(&d);
            let m = p.view_matrix(&d);
            // The displayed page's corners map onto the crop box's corners.
            let corners: Vec<[f64; 2]> = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].iter().map(|(x, y)| apply(m, *x, *y)).collect();
            for c in &corners {
                assert!([10.0, 210.0].contains(&c[0]) && [20.0, 320.0].contains(&c[1]), "{rotate}: {c:?}");
            }
            // The displayed top-left corner is where a reader sees it.
            let tl = apply(m, 0.0, h);
            let expect = match rotate % 360 {
                0 => [10.0, 320.0],
                90 => [10.0, 20.0],
                180 => [210.0, 20.0],
                _ => [210.0, 320.0],
            };
            assert_eq!(tl, expect, "rotation {rotate}");
        }
    }

    /// A `/Rotate` that isn't a quarter turn counts as 0, as the renderer draws the page
    /// upright, so display space matches what's on screen.
    #[test]
    fn rotate_off_a_quarter_turn_counts_as_upright() {
        for rotate in [135, 30, -45, 359] {
            let d = doc(rotate);
            let p = &pages(&d)[0];
            assert_eq!(p.rotation(&d), 0, "{rotate}");
            assert_eq!(p.display_size(&d), (200.0, 300.0), "{rotate}");
            assert_eq!(p.view_matrix(&d), [1.0, 0.0, 0.0, 1.0, 10.0, 20.0], "{rotate}");
        }
        let d = doc(-90);
        assert_eq!(pages(&d)[0].rotation(&d), 270);
    }

    /// Display space is in points: `/UserUnit 2` doubles it. As in Acrobat, the value isn't
    /// inherited, values below 1 or not numbers count as 1, and values over 75,000 as 75,000.
    #[test]
    fn user_unit_scales_display_space() {
        for rotate in [0, 90, 180, 270] {
            let d = doc_with(rotate, "", "/UserUnit 2");
            let p = &pages(&d)[0];
            let (w, h) = p.display_size(&d);
            assert_eq!((w, h), if rotate % 180 == 0 { (400.0, 600.0) } else { (600.0, 400.0) }, "{rotate}");
            let plain = doc(rotate);
            let unscaled = pages(&plain)[0].view_matrix(&plain);
            for (x, y) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h), (37.0, 81.0)] {
                assert_eq!(apply(p.view_matrix(&d), x, y), apply(unscaled, x / 2.0, y / 2.0), "{rotate}: ({x}, {y})");
            }
        }
        for (pages_attrs, page_attrs, unit) in [
            ("/UserUnit 2", "", 1.0),
            ("", "/UserUnit 1.5", 1.5),
            ("", "/UserUnit 0.5", 1.0),
            ("", "/UserUnit 0", 1.0),
            ("", "/UserUnit -2", 1.0),
            ("", "/UserUnit /Two", 1.0),
            ("", "/UserUnit 100000", MAX_USER_UNIT),
        ] {
            let d = doc_with(0, pages_attrs, page_attrs);
            assert_eq!(pages(&d)[0].user_unit(&d), unit, "{pages_attrs} {page_attrs}");
        }
    }

    #[test]
    fn degenerate_or_malformed_boxes_fall_back() {
        for bad_media in ["[0 0 0 792]", "[10 10 100 10]", "[10 10 10 10]", "[0 0 /Bad 400 500]"] {
            let d = doc_with(0, &format!("/MediaBox {bad_media}"), "/CropBox null");
            let p = &pages(&d)[0];
            assert_eq!(p.crop(&d), [0.0, 0.0, 612.0, 792.0], "{bad_media}");
            assert_eq!(p.display_size(&d), (612.0, 792.0), "{bad_media}");
        }
        // Rejected /CropBox falls back to /MediaBox ([0 0 600 800] from doc_with).
        for bad_crop in ["[0 0 0 800]", "[0 0 /Bad 400 500]"] {
            let d = doc_with(0, "", &format!("/CropBox {bad_crop}"));
            assert_eq!(pages(&d)[0].crop(&d), [0.0, 0.0, 600.0, 800.0], "{bad_crop}");
        }
        // Reversed coordinates are normalized, and four valid leading coordinates with trailing
        // entries match the renderer's crop bounds.
        let reversed = doc_with(0, "", "/CropBox [300 400 10 20]");
        assert_eq!(pages(&reversed)[0].crop(&reversed), [10.0, 20.0, 300.0, 400.0]);
        let trailing = doc_with(0, "", "/CropBox [0 0 300 792 /Extra]");
        assert_eq!(pages(&trailing)[0].crop(&trailing), [0.0, 0.0, 300.0, 792.0]);
        // An overflowing /CropBox still intersects a normal /MediaBox; the visible region is that
        // intersection, not the full media box (hidden-text cleanup uses this crop), unless the
        // clipped intersection is a sliver at or below MIN_BOX_SIDE, matching the renderer.
        let overflow = doc_with(0, "/MediaBox [0 0 600 800]", "/CropBox [-1e308 0 1e308 792]");
        assert_eq!(pages(&overflow)[0].crop(&overflow), [0.0, 0.0, 600.0, 792.0]);
        for sliver in ["/CropBox [-1e308 0 1e308 0.0001]", "/CropBox [-1e308 0 0.0001 800]"] {
            let d = doc_with(0, "/MediaBox [0 0 600 800]", sliver);
            assert_eq!(pages(&d)[0].crop(&d), [0.0, 0.0, 600.0, 800.0], "{sliver}");
        }

        let mut d = doc_with(0, "", "/CropBox null");
        let leaf = ObjRef { num: 3, generation: 0 };
        // Indirect box array and indirect coordinate numbers resolve cleanly.
        let w_ref = d.add(Object::Int(250));
        let h_ref = d.add(Object::Real(350.0));
        let box_ref = d.add(Object::Array(vec![Object::Int(0), Object::Int(0), Object::Ref(w_ref), Object::Ref(h_ref)]));
        d.update_dict(leaf, |dict| dict.set(b"CropBox".to_vec(), Object::Ref(box_ref))).unwrap();
        assert_eq!(pages(&d)[0].crop(&d), [0.0, 0.0, 250.0, 350.0]);
        d.update_dict(leaf, |dict| dict.set(b"CropBox".to_vec(), Object::Null)).unwrap();

        for extreme in [
            vec![Object::Real(-1e308), Object::Real(0.0), Object::Real(1e308), Object::Real(792.0)],
            vec![Object::Real(0.0), Object::Real(0.0), Object::Real(1e308), Object::Real(792.0)],
            vec![Object::Real(0.0), Object::Real(0.0), Object::Real(1e306), Object::Real(792.0)],
            vec![Object::Real(0.0), Object::Real(0.0), Object::Real(f64::NAN), Object::Real(792.0)],
        ] {
            d.update_dict(leaf, |dict| {
                dict.set(b"MediaBox".to_vec(), Object::Array(extreme.clone()));
                dict.set(b"UserUnit".to_vec(), Object::Real(1000.0));
            })
            .unwrap();
            let p = &pages(&d)[0];
            assert_eq!(p.crop(&d), [0.0, 0.0, 612.0, 792.0], "{extreme:?}");
            let (w, h) = p.display_size(&d);
            assert!(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0, "{extreme:?}: ({w}, {h})");
        }
    }
}
