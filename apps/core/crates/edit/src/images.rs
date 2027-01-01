//! Edit a PDF ▸ edit existing images and grouped artwork (Image/Form XObjects painted by `Do`
//! in its own content streams), and changing one: move/resize/rotate/flip (the `Do` is wrapped in
//! `q … cm … Q` with the extra transform), replace (it draws another XObject in the same place),
//! delete, or ungroup grouped artwork (its content drawn in place, see `ungroup`). Only the stream that draws it is rewritten, as a new object.

use craft_pdf::cos::content::{Matrix, Op, Pieces, parse};
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use kurbo::{BezPath, Point, Shape};
use std::collections::HashSet;
use std::sync::Arc;

use crate::EditError;
use crate::text::{ContentStream, content_streams, joined};

/// The identity of a soft mask (`/SMask`) in the PDF graphics state.
#[derive(Clone, Debug)]
pub(crate) struct MaskIdentity {
    // Share the owning ExtGState instead of copying an arbitrarily large inline mask on q/Q.
    // Its complete SMask value retains S, TR, BC and every other mask parameter, not just G.
    definition: Arc<Object>,
    ctm: Matrix,
}

impl PartialEq for MaskIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.ctm == other.ctm && self.definition.as_dict().and_then(|d| d.get(b"SMask")) == other.definition.as_dict().and_then(|d| d.get(b"SMask"))
    }
}

/// An image drawn on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageImage {
    /// Its box in user space.
    pub rect: [f64; 4],
    /// Visible frame after page and analytic path bounds. Hit testing also respects curve
    /// interiors, winding rules and holes, rather than intercepting their empty areas.
    pub visible_rect: Option<[f64; 4]>,
    /// Current page/path clip in user space. A private crop transforms with its image.
    pub clip_rect: Option<[f64; 4]>,
    /// The placement: image unit square or Form coordinates → user space.
    pub matrix: [f64; 6],
    /// The XObject resource name and object.
    pub name: String,
    pub object: Option<ObjRef>,
    /// Whether this is grouped Form artwork, edited as a whole (including its nested content).
    pub is_form: bool,
    /// Pixel size; zero for vector/grouped Form artwork.
    pub width: u32,
    pub height: u32,
    /// The content stream its `Do` (its first token) is in, and the `Do`'s index among the
    /// operators of the page's streams joined ([`craft_pdf::cos::content::Pieces`]).
    pub stream: usize,
    pub(crate) op: usize,
    /// CTM before `Do`, excluding a Form's own Matrix.
    draw_matrix: [f64; 6],
    clips: Arc<Vec<ClipPath>>,
}

impl PageImage {
    /// Index of the drawing operator in the page's joined content streams.
    pub fn paint_order(&self) -> usize {
        self.op
    }

    /// Whether an active clip was written by Skaf's image crop tool.
    pub fn has_editor_crop(&self) -> bool {
        self.clips.iter().any(|clip| clip.app_crop)
    }

    /// The editing frame, respecting explicit PDF/editor crops but not the page boundary.
    /// Selected handles remain reachable outside the page; body hits still use `contains`.
    pub fn frame_rect(&self) -> Option<[f64; 4]> {
        self.clips.iter().try_fold(self.rect, |rect, clip| {
            let b = clip.path.bounding_box();
            intersection(rect, [b.x0, b.y0, b.x1, b.y1])
        })
    }

    /// Whether a user-space point belongs to the placed artwork and every active clip.
    pub fn contains(&self, [x, y]: [f64; 2]) -> bool {
        let Some([left, bottom, right, top]) = self.visible_rect else { return false };
        if !(left..=right).contains(&x) || !(bottom..=top).contains(&y) {
            return false;
        }
        if !self.is_form {
            let Some(inverse) = Matrix(self.matrix).invert() else { return false };
            let (u, v) = inverse.apply(x, y);
            if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                return false;
            }
        }
        let point = Point::new(x, y);
        self.clips.iter().all(|clip| {
            let winding = clip.path.winding(point);
            if clip.even_odd { winding & 1 == 1 } else { winding != 0 }
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ClipPath {
    path: Arc<BezPath>,
    even_odd: bool,
    app_crop: bool,
}

/// Image draws one page's inventory lists at most: a form drawn many times from other forms
/// would otherwise multiply a few hundred bytes into millions of records.
pub(crate) const MAX_PAGE_IMAGES: usize = 100_000;

fn too_many_images() -> EditError {
    EditError::Invalid(format!("the page draws more than {MAX_PAGE_IMAGES} images"))
}

pub(crate) fn page_of(doc: &Document, page: usize) -> Result<model::Page, EditError> {
    model::pages(doc).into_iter().nth(page).ok_or(EditError::NoSuchPage(page))
}

const IMAGE_CENSUS_MAX_OBJECTS: usize = 100_000;
const IMAGE_CENSUS_MAX_BYTES: usize = 128 * 1024 * 1024;
const IMAGE_CENSUS_MAX_OPERATORS: usize = 5_000_000;
const IMAGE_CENSUS_MAX_VISITS: usize = 50_000;
const IMAGE_CENSUS_MAX_DEPTH: usize = 64;
const IMAGE_CENSUS_MAX_ALIASES: usize = 255;
const IMAGE_REWRITE_MAX_ENTRIES: usize = 500_000;
const IMAGE_REWRITE_MAX_CONTAINER_ENTRIES: usize = 100_000;
const IMAGE_REWRITE_MAX_KEY_BYTES: usize = 16 * 1024 * 1024;
const IMAGE_REWRITE_MAX_STAGED_OBJECTS: usize = IMAGE_CENSUS_MAX_ALIASES;

/// Separate budget for the conservative cleanup rewrite walk. It counts every array item and
/// dictionary entry inspected, including primitive values, without recursively visiting scalar
/// leaves. This work is distinct from the executable-content census budget above.
#[derive(Default)]
struct ImageRewriteBudget {
    entries: usize,
    key_bytes: usize,
}

impl ImageRewriteBudget {
    fn charge_entries(&mut self, count: usize) -> Result<(), ()> {
        if count > IMAGE_REWRITE_MAX_CONTAINER_ENTRIES {
            return Err(());
        }
        self.entries = self.entries.saturating_add(count);
        if self.entries > IMAGE_REWRITE_MAX_ENTRIES { Err(()) } else { Ok(()) }
    }

    fn charge_dict(&mut self, dict: &Dict) -> Result<(), ()> {
        self.charge_entries(dict.len())
    }

    fn charge_key_bytes(&mut self, count: usize) -> Result<(), ()> {
        self.key_bytes = self.key_bytes.saturating_add(count);
        if self.key_bytes > IMAGE_REWRITE_MAX_KEY_BYTES { Err(()) } else { Ok(()) }
    }
}

/// A full-document, bounded census of executable resource consumers. `incomplete` means a
/// conservative cleanup cannot prove that an image is unused, so callers must leave its bytes.
struct ImageUseCensus<'a> {
    doc: &'a Document,
    target: ObjRef,
    used: bool,
    incomplete: bool,
    bytes: usize,
    operators: usize,
    visits: usize,
    read_images: HashSet<ObjRef>,
}

impl ImageUseCensus<'_> {
    fn complete(&self) -> bool {
        !self.used && !self.incomplete
    }

    fn charge_visit(&mut self, depth: usize) -> bool {
        if !self.complete() {
            return false;
        }
        if depth > IMAGE_CENSUS_MAX_DEPTH || self.visits == IMAGE_CENSUS_MAX_VISITS {
            self.incomplete = true;
            return false;
        }
        self.visits += 1;
        true
    }

    fn charge_stream(&mut self, stream: &craft_pdf::cos::Stream, depth: usize) -> Option<Vec<u8>> {
        if !self.charge_visit(depth) {
            return None;
        }
        let remaining = IMAGE_CENSUS_MAX_BYTES - self.bytes;
        if stream.dict.contains(b"F") {
            self.incomplete = true;
            return None;
        }
        match self.doc.with_direct_parms(stream).decoded_strict_within(remaining) {
            Ok(bytes) if bytes.len() <= remaining => {
                self.bytes += bytes.len();
                Some(bytes)
            }
            _ => {
                self.incomplete = true;
                None
            }
        }
    }

    fn walk_stream(&mut self, object: &Object, inherited: &Dict, depth: usize, path: &mut HashSet<ObjRef>) {
        self.visit_stream(object, inherited, depth, path, false);
    }

    fn visit_stream(&mut self, object: &Object, inherited: &Dict, depth: usize, path: &mut HashSet<ObjRef>, glyph: bool) {
        if !self.charge_visit(depth) {
            return;
        }
        let reference = object.as_ref();
        if reference == Some(self.target) {
            self.used = true;
            return;
        }

        let resolved = self.doc.resolve(object);
        let Object::Stream(stream) = resolved.as_ref() else {
            self.incomplete = true;
            return;
        };
        let local = resolved_dictionary(self.doc, &stream.dict, b"Resources");
        let image = !glyph && stream.dict.name(b"Subtype") == Some(b"Image");
        // An image's masks and alternates are independent of the page using this image.
        let independent_image = image && [b"Mask".as_slice(), b"SMask", b"Alternates"].iter().all(|key| !stream.dict.contains(key));
        let complete_image = reference.filter(|_| independent_image);
        if complete_image.is_some_and(|r| self.read_images.contains(&r)) {
            return;
        }
        if reference.is_some_and(|r| !path.insert(r)) {
            self.incomplete = true;
            return;
        }

        if image {
            self.image_links(&stream.dict, inherited, depth, path);
        } else if glyph || stream.dict.name(b"Subtype") == Some(b"Form") || self.pattern_kind(&stream.dict) == Some(1) {
            if let Some(data) = self.charge_stream(stream, depth) {
                let resources = local.as_deref().and_then(Object::as_dict).unwrap_or(inherited);
                self.walk_parsed(parse(&data), resources, depth + 1, path);
            }
        } else {
            self.incomplete = true;
        }
        if let Some(reference) = reference {
            path.remove(&reference);
        }
        if let Some(reference) = complete_image.filter(|_| self.complete()) {
            self.read_images.insert(reference);
        }
    }

    fn image_links(&mut self, image: &Dict, inherited: &Dict, depth: usize, path: &mut HashSet<ObjRef>) {
        for key in [b"SMask".as_slice(), b"Mask"] {
            match image.get(key) {
                None | Some(Object::Null) => {}
                Some(reference @ Object::Ref(_)) => self.walk_stream(reference, inherited, depth + 1, path),
                Some(Object::Name(name)) if key == b"SMask" && name == b"None" => {}
                Some(Object::Array(values)) if key == b"Mask" && values.iter().all(|v| v.as_ref().is_none()) => {}
                _ => self.incomplete = true,
            }
            if !self.complete() {
                return;
            }
        }
        let Some(alternates) = image.get(b"Alternates").map(|entry| self.doc.resolve(entry)) else { return };
        let Some(alternates) = alternates.as_array() else {
            self.incomplete = true;
            return;
        };
        for entry in alternates {
            let resolved = self.doc.resolve(entry);
            let Some(nested) = resolved.as_dict().and_then(|dict| dict.get(b"Image")) else {
                self.incomplete = true;
                return;
            };
            self.walk_stream(nested, inherited, depth + 1, path);
            if !self.complete() {
                return;
            }
        }
    }

    fn pattern_kind(&self, pattern: &Dict) -> Option<i64> {
        self.doc.resolve(pattern.get(b"PatternType")?).as_int()
    }

    fn walk_type3(&mut self, value: &Object, depth: usize, path: &mut HashSet<ObjRef>) {
        if !self.charge_visit(depth) {
            return;
        }
        let font = self.doc.resolve(value);
        let Some(font) = font.as_dict() else {
            self.incomplete = true;
            return;
        };
        let subtype = font.get(b"Subtype").map(|entry| self.doc.resolve(entry));
        if subtype.as_deref().and_then(Object::as_name) != Some(b"Type3") {
            return;
        }
        let resources = resolved_dictionary(self.doc, font, b"Resources");
        let glyphs = resolved_dictionary(self.doc, font, b"CharProcs");
        let (Some(resources), Some(glyphs)) = (resources.as_deref().and_then(Object::as_dict), glyphs.as_deref().and_then(Object::as_dict)) else {
            // The active font can survive a Form call, whose own resource mapping would apply.
            self.incomplete = true;
            return;
        };
        for (_, proc) in glyphs.iter() {
            self.visit_stream(proc, resources, depth + 1, path, true);
            if !self.complete() {
                break;
            }
        }
    }

    fn graphics_resource(&mut self, state: &Dict, resources: &Dict, depth: usize, path: &mut HashSet<ObjRef>) {
        if let Some(font) = state.get(b"Font") {
            let font = self.doc.resolve(font);
            match font.as_array().map(Vec::as_slice) {
                Some([font, _]) => self.walk_type3(font, depth + 1, path),
                _ => self.incomplete = true,
            }
        }
        if !self.complete() {
            return;
        }
        if let Some(mask) = state.get(b"SMask").map(|entry| self.doc.resolve(entry)) {
            match mask.as_ref() {
                Object::Name(name) if name == b"None" => {}
                Object::Dict(dict) => {
                    let Some(group) = dict.get(b"G") else {
                        self.incomplete = true;
                        return;
                    };
                    if matches!(self.doc.resolve(group).as_ref(), Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Form")) {
                        self.walk_stream(group, resources, depth + 1, path);
                    } else {
                        self.incomplete = true;
                    }
                }
                _ => self.incomplete = true,
            }
        }
    }

    fn walk_parsed(&mut self, parsed: craft_pdf::cos::content::Parsed, resources: &Dict, depth: usize, path: &mut HashSet<ObjRef>) {
        if !self.complete() {
            return;
        }
        let remaining = IMAGE_CENSUS_MAX_OPERATORS - self.operators;
        if depth > IMAGE_CENSUS_MAX_DEPTH || parsed.skipped != 0 || parsed.ops.len() > remaining {
            self.incomplete = true;
            return;
        }
        self.operators += parsed.ops.len();
        let doc = self.doc;
        let resolve = |key| resolved_dictionary(doc, resources, key);
        let xobjects = std::cell::OnceCell::new();
        let fonts = std::cell::OnceCell::new();
        let states = std::cell::OnceCell::new();
        let patterns = std::cell::OnceCell::new();
        for op in &parsed.ops {
            let (category, slot) = match op.op.as_slice() {
                b"Do" => (b"XObject".as_slice(), &xobjects),
                b"Tf" => (b"Font".as_slice(), &fonts),
                b"gs" => (b"ExtGState".as_slice(), &states),
                b"scn" | b"SCN" => (b"Pattern".as_slice(), &patterns),
                _ => continue,
            };
            let name = match crate::ungroup::resource_operand(op) {
                Ok(Some((_, offset))) => op.name(offset),
                Ok(None) if category == b"Pattern" => continue,
                _ => None,
            };
            let Some(name) = name else {
                self.incomplete = true;
                break;
            };
            let entry = slot.get_or_init(|| resolve(category)).as_deref().and_then(Object::as_dict).and_then(|map| map.get(name));
            match (category, entry) {
                (b"XObject", Some(entry)) => self.walk_stream(entry, resources, depth + 1, path),
                (b"Font", Some(entry)) => self.walk_type3(entry, depth + 1, path),
                (b"ExtGState", Some(entry)) => {
                    let state = self.doc.resolve(entry);
                    if let Some(dict) = state.as_dict() {
                        self.graphics_resource(dict, resources, depth, path);
                    } else {
                        self.incomplete = true;
                    }
                }
                (b"Pattern", Some(entry)) => {
                    let pattern = self.doc.resolve(entry);
                    match pattern.as_dict().and_then(|pattern| self.pattern_kind(pattern).map(|kind| (kind, pattern))) {
                        Some((1, _)) => self.walk_stream(entry, resources, depth + 1, path),
                        Some((2, pattern)) if !pattern.contains(b"ExtGState") => {}
                        _ => self.incomplete = true,
                    }
                }
                (b"XObject" | b"ExtGState", None) => self.incomplete = true,
                _ => {}
            }
            if !self.complete() {
                break;
            }
        }
    }

    fn walk_annotation(&mut self, annotation: &Dict, resources: &Dict, path: &mut HashSet<ObjRef>) {
        if let Some(appearances) = annotation.get(b"AP") {
            self.walk_appearances(appearances, resources, 0, path);
        }
        if !self.complete() {
            return;
        }
        let Some(mark) = annotation.get(b"MK").map(|entry| self.doc.resolve(entry)) else { return };
        if let Some(dict) = mark.as_dict() {
            for icon in [b"I".as_slice(), b"RI", b"IX"].into_iter().filter_map(|key| dict.get(key)) {
                self.walk_stream(icon, resources, 0, path);
            }
        } else if !matches!(mark.as_ref(), Object::Null) {
            self.incomplete = true;
        }
    }

    fn walk_appearances(&mut self, object: &Object, resources: &Dict, depth: usize, path: &mut HashSet<ObjRef>) {
        if !self.charge_visit(depth) {
            return;
        }
        let resolved = self.doc.resolve(object);
        let children: Box<dyn Iterator<Item = &Object>> = match resolved.as_ref() {
            Object::Stream(_) => return self.walk_stream(object, resources, depth + 1, path),
            Object::Array(entries) => Box::new(entries.iter()),
            Object::Dict(dict) if !dict.contains(b"Resources") => Box::new(dict.iter().map(|(_, entry)| entry)),
            Object::Dict(_) => {
                self.incomplete = true;
                return;
            }
            _ => return,
        };
        let reference = object.as_ref();
        if reference.is_some_and(|r| !path.insert(r)) {
            self.incomplete = true;
            return;
        }
        for child in children {
            self.walk_appearances(child, resources, depth + 1, path);
            if !self.complete() {
                break;
            }
        }
        if let Some(reference) = reference {
            path.remove(&reference);
        }
    }
}

fn resolved_dictionary(doc: &Document, parent: &Dict, category: &[u8]) -> Option<Arc<Object>> {
    let object = doc.resolve(parent.get(category)?);
    object.as_dict()?;
    Some(object)
}

/// Remove a deleted/replaced image from every resource dictionary only after a bounded census
/// proves no page, Form, Type3 glyph, soft mask, tiling pattern, or annotation appearance uses it.
/// Any unsupported or malformed consumer preserves the image and still lets the edit succeed.
fn prune_unused_image(doc: &mut Document, target: ObjRef) {
    if doc.scan_objects_checked().take(IMAGE_CENSUS_MAX_OBJECTS + 1).count() > IMAGE_CENSUS_MAX_OBJECTS {
        return;
    }
    let mut census = ImageUseCensus { doc, target, used: false, incomplete: false, bytes: 0, operators: 0, visits: 0, read_images: HashSet::new() };
    let tree = model::pages(doc);
    if tree.len() > IMAGE_CENSUS_MAX_OBJECTS {
        return;
    }

    let empty = Dict::new();
    let mut path = HashSet::new();
    for page in &tree {
        let owned = resolved_dictionary(doc, &page.dict, b"Resources");
        let resources = match owned.as_deref().and_then(Object::as_dict) {
            Some(resources) => resources,
            None if page.dict.contains(b"Resources") => return,
            None => &empty,
        };
        if let Some(raw) = page.dict.get(b"Contents") {
            let contents = doc.resolve(raw);
            let contents = contents.as_array().map_or(std::slice::from_ref(raw), Vec::as_slice);
            if contents.len() > IMAGE_CENSUS_MAX_VISITS {
                return;
            }
            let mut parts = Vec::with_capacity(contents.len());
            for content in contents {
                let stream = doc.resolve(content);
                let Object::Stream(stream) = stream.as_ref() else { return };
                let Some(decoded) = census.charge_stream(stream, 0) else { return };
                parts.push(decoded);
            }
            census.walk_parsed(Pieces::join(&parts).parse(), resources, 0, &mut path);
            if !census.complete() {
                return;
            }
        }
        if let Some(raw) = page.dict.get(b"Annots") {
            let annots = doc.resolve(raw);
            let Some(annots) = annots.as_array() else { return };
            if annots.len() > IMAGE_CENSUS_MAX_OBJECTS {
                return;
            }
            for raw in annots {
                if !census.charge_visit(0) {
                    return;
                }
                let object = doc.resolve(raw);
                if let Some(annotation) = object.as_dict() {
                    census.walk_annotation(annotation, resources, &mut path);
                }
                if !census.complete() {
                    return;
                }
            }
        }
    }

    // Unknown resource consumers and malformed indirect dictionaries invalidate the plan.
    let mut plan = ImageCleanup {
        doc,
        target,
        reference_tables: HashSet::new(),
        alternate_tables: HashSet::new(),
        aliases_left: IMAGE_CENSUS_MAX_ALIASES,
        budget: ImageRewriteBudget::default(),
    };
    if let Ok(staged) = plan.stage() {
        for (reference, object) in staged {
            doc.set(reference, object);
        }
    }
}

struct ImageCleanup<'a> {
    doc: &'a Document,
    target: ObjRef,
    reference_tables: HashSet<ObjRef>,
    alternate_tables: HashSet<ObjRef>,
    aliases_left: usize,
    budget: ImageRewriteBudget,
}

impl ImageCleanup<'_> {
    fn stage(&mut self) -> Result<std::collections::HashMap<ObjRef, Object>, ()> {
        let mut changed = std::collections::HashMap::new();
        let mut scanned = self.doc.scan_objects_checked();
        for (reference, object) in scanned.by_ref().take(IMAGE_CENSUS_MAX_OBJECTS) {
            let object = object.map_err(|_| ())?;
            if matches!(
                object.as_ref(),
                Object::Stream(stream)
                    if stream.dict.contains(b"Resources") && stream.dict.name(b"Subtype") != Some(b"Form") && stream.dict.int(b"PatternType") != Some(1)
            ) {
                return Err(());
            }
            if let Some(edited) = self.walk(&object, 0)? {
                Self::stage_object(&mut changed, reference, edited)?;
            }
        }
        if scanned.next().is_some() {
            return Err(());
        }

        for reference in std::mem::take(&mut self.reference_tables) {
            let source = self.doc.get(reference);
            let original = changed.get(&reference).unwrap_or(&source);
            let Some(table) = original.as_dict() else { continue };
            if let Some(edited) = self.remove_aliases(table)? {
                let mut replacement = original.clone();
                *replacement.as_dict_mut().ok_or(())? = edited;
                Self::stage_object(&mut changed, reference, replacement)?;
            }
        }
        for reference in std::mem::take(&mut self.alternate_tables) {
            let source = self.doc.get(reference);
            let original = changed.get(&reference).unwrap_or(&source);
            let entries = original.as_array().ok_or(())?;
            if let Some(replacement) = self.edit_alternates(entries)? {
                Self::stage_object(&mut changed, reference, Object::Array(replacement))?;
            }
        }
        Ok(changed)
    }

    fn stage_object(staged: &mut std::collections::HashMap<ObjRef, Object>, reference: ObjRef, object: Object) -> Result<(), ()> {
        if staged.len() == IMAGE_REWRITE_MAX_STAGED_OBJECTS && !staged.contains_key(&reference) {
            return Err(());
        }
        staged.insert(reference, object);
        Ok(())
    }

    fn remove_alias(&mut self) -> Result<(), ()> {
        self.aliases_left = self.aliases_left.checked_sub(1).ok_or(())?;
        Ok(())
    }

    fn remove_aliases(&mut self, table: &Dict) -> Result<Option<Dict>, ()> {
        self.budget.charge_dict(table)?;
        let mut removed = false;
        for (name, value) in table.iter() {
            self.budget.charge_key_bytes(name.len())?;
            if value.as_ref() == Some(self.target) {
                self.remove_alias()?;
                removed = true;
            }
        }
        Ok(removed.then(|| table.iter().filter(|(_, value)| value.as_ref() != Some(self.target)).map(|(k, v)| (k.clone(), v.clone())).collect()))
    }

    fn edit_alternates(&mut self, entries: &[Object]) -> Result<Option<Vec<Object>>, ()> {
        self.budget.charge_entries(entries.len())?;
        let mut removed = Vec::new();
        for (slot, entry) in entries.iter().enumerate() {
            let object = self.doc.resolve(entry);
            if object.as_dict().and_then(|dict| dict.reference(b"Image")) == Some(self.target) {
                self.remove_alias()?;
                removed.push(slot);
            }
        }
        if removed.is_empty() {
            return Ok(None);
        }
        let mut excluded = removed.into_iter().peekable();
        Ok(Some(entries.iter().enumerate().filter(|(i, _)| excluded.next_if_eq(i).is_none()).map(|(_, entry)| entry.clone()).collect()))
    }

    fn mask_refers(&mut self, object: &Object, depth: usize) -> Result<bool, ()> {
        if depth > IMAGE_CENSUS_MAX_DEPTH {
            return Err(());
        }
        if let Some(entries) = object.as_array() {
            self.budget.charge_entries(entries.len())?;
            for value in entries {
                if value.as_ref() == Some(self.target) || value.as_array().is_some() && self.mask_refers(value, depth + 1)? {
                    return Ok(true);
                }
            }
            Ok(false)
        } else {
            Ok(object.as_ref() == Some(self.target))
        }
    }

    fn walk(&mut self, source: &Object, depth: usize) -> Result<Option<Object>, ()> {
        if depth > IMAGE_CENSUS_MAX_DEPTH {
            return Err(());
        }
        if let Object::Array(entries) = source {
            self.budget.charge_entries(entries.len())?;
            let mut change = None;
            for (slot, entry) in entries.iter().enumerate().filter(|(_, item)| is_container(item)) {
                if let Some(edited) = self.walk(entry, depth + 1)? {
                    change.get_or_insert_with(|| entries.clone())[slot] = edited;
                }
            }
            Ok(change.map(Object::Array))
        } else if let Some(dict) = source.as_dict() {
            let Some(edited) = self.edit_dictionary(dict, depth)? else { return Ok(None) };
            Ok(Some(match source {
                Object::Stream(stream) => Object::Stream(craft_pdf::cos::Stream { dict: edited, raw: stream.raw.clone() }),
                _ => Object::Dict(edited),
            }))
        } else {
            Ok(None)
        }
    }

    fn edit_dictionary(&mut self, dict: &Dict, depth: usize) -> Result<Option<Dict>, ()> {
        self.budget.charge_dict(dict)?;
        let image = dict.name(b"Subtype") == Some(b"Image");
        let mut changed = None;
        for (key, value) in dict.iter() {
            self.budget.charge_key_bytes(key.len())?;
            if image && matches!(key.as_slice(), b"SMask" | b"Mask") && self.mask_refers(value, depth + 1)? {
                self.remove_alias()?;
                changed.get_or_insert_with(|| dict.clone()).remove(key);
                continue;
            }
            let preprocessed = match (key.as_slice(), value) {
                (b"XObject", Object::Ref(reference)) => {
                    self.reference_tables.insert(*reference);
                    None
                }
                (b"XObject", Object::Dict(table)) => self.remove_aliases(table)?.map(Object::Dict),
                (b"Alternates", Object::Ref(reference)) if image => {
                    self.alternate_tables.insert(*reference);
                    None
                }
                (b"Alternates", Object::Array(entries)) if image => self.edit_alternates(entries)?.map(Object::Array),
                _ => None,
            };
            if is_container(value) {
                let edited = self.walk(preprocessed.as_ref().unwrap_or(value), depth + 1)?;
                if let Some(replacement) = edited.or(preprocessed) {
                    changed.get_or_insert_with(|| dict.clone()).set(key.clone(), replacement);
                }
            }
        }
        Ok(changed)
    }
}

fn is_container(object: &Object) -> bool {
    matches!(object, Object::Array(_) | Object::Dict(_) | Object::Stream(_))
}

fn intersection(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r.iter().all(|v| v.is_finite()) && r[2] > r[0] && r[3] > r[1]).then_some(r)
}

#[derive(Clone)]
struct Placement {
    matrix: Matrix,
    clip: [f64; 4],
    clips: Arc<Vec<ClipPath>>,
}

/// Path coordinates are transformed when constructed; q/Q save clips, not the current path.
struct ImageState {
    placement: Placement,
    stack: Vec<Placement>,
    path: BezPath,
    subpath: Option<Subpath>,
    path_use: PathUse,
}

struct Subpath {
    origin: Point,
    current: Point,
}

#[derive(Clone, Copy)]
enum ClipSource {
    Document,
    EditorCrop,
}

#[derive(Clone, Copy)]
enum FillRule {
    NonZero,
    EvenOdd,
}

enum PathUse {
    Paint(ClipSource),
    Clip { rule: FillRule, source: ClipSource },
}

impl PathUse {
    fn source(&self) -> ClipSource {
        match *self {
            Self::Paint(source) | Self::Clip { source, .. } => source,
        }
    }

    fn mark_crop(&mut self) {
        match self {
            Self::Paint(source) | Self::Clip { source, .. } => *source = ClipSource::EditorCrop,
        }
    }
}

impl ImageState {
    const MAX_CLIP_ELEMENTS: usize = 16_384;

    fn new(matrix: Matrix, clip: [f64; 4], clips: Arc<Vec<ClipPath>>) -> Self {
        Self {
            placement: Placement { matrix, clip, clips },
            stack: Vec::new(),
            path: BezPath::new(),
            subpath: None,
            path_use: PathUse::Paint(ClipSource::Document),
        }
    }

    fn points<const N: usize>(matrix: Matrix, values: [(f64, f64); N]) -> Option<[Point; N]> {
        let mut out = [Point::ORIGIN; N];
        for (point, (x, y)) in out.iter_mut().zip(values) {
            let (x, y) = matrix.apply(x, y);
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            *point = Point::new(x, y);
        }
        Some(out)
    }

    fn end_path(&mut self) {
        if let PathUse::Clip { rule, source } = std::mem::replace(&mut self.path_use, PathUse::Paint(ClipSource::Document)) {
            let path = std::mem::take(&mut self.path);
            let bounds = path.bounding_box();
            let bbox = [bounds.x0, bounds.y0, bounds.x1, bounds.y1];
            self.placement.clip = intersection(self.placement.clip, bbox).unwrap_or([0.0; 4]);
            Arc::make_mut(&mut self.placement.clips).push(ClipPath {
                path: Arc::new(path),
                even_odd: matches!(rule, FillRule::EvenOdd),
                app_crop: matches!(source, ClipSource::EditorCrop),
            });
        } else {
            self.path.truncate(0);
        }
        self.subpath = None;
    }

    fn apply(&mut self, op: &Op) -> Result<(), EditError> {
        let name = op.op.as_slice();
        // Only clipping paths affect later images. Stop accumulating oversized artwork
        // until it is painted or discarded, but never use a partial path as a clip.
        let oversized = self.path.elements().len() > Self::MAX_CLIP_ELEMENTS;
        let clipping = matches!(self.path_use, PathUse::Clip { .. }) || matches!(name, b"W" | b"W*");
        if (oversized && clipping) || self.stack.len() > 4096 || self.placement.clips.len() > 256 {
            return Err(EditError::Invalid("the image clip or graphics state exceeds its complexity budget".into()));
        }
        if matches!(name, b"cm" | b"m" | b"l" | b"c" | b"v" | b"y" | b"re")
            && op.operands.iter().filter_map(Object::as_f64).any(|v| !v.is_finite() || v.abs() > 1e12)
        {
            return Err(EditError::Invalid("the image path contains invalid coordinates".into()));
        }
        match name {
            b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" if oversized => {}
            b"q" => self.stack.push(self.placement.clone()),
            b"Q" => {
                if let Some(saved) = self.stack.pop() {
                    self.placement = saved;
                }
            }
            b"cm" => {
                if let Some(next) = op.nums::<6>().map(|m| Matrix(m).then(&self.placement.matrix)).filter(|m| m.0.iter().all(|v| v.is_finite())) {
                    self.placement.matrix = next;
                }
            }
            b"MP" if op.name(0) == Some(CROP_MARKER) => self.path_use.mark_crop(),
            b"W" | b"W*" => {
                let rule = if name == b"W*" { FillRule::EvenOdd } else { FillRule::NonZero };
                self.path_use = PathUse::Clip { rule, source: self.path_use.source() };
            }
            b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => self.end_path(),
            b"m" | b"l" => {
                if let Some([point]) = op.nums::<2>().and_then(|[x, y]| Self::points(self.placement.matrix, [(x, y)])) {
                    if name == b"m" {
                        self.path.move_to(point);
                        self.subpath = Some(Subpath { origin: point, current: point });
                    } else if let Some(subpath) = &mut self.subpath {
                        self.path.line_to(point);
                        subpath.current = point;
                    }
                }
            }
            b"c" | b"v" | b"y" => {
                if let Some(subpath) = &mut self.subpath
                    && let Some([first, second, end]) = Self::bezier(self.placement.matrix, op, subpath.current)
                {
                    self.path.curve_to(first, second, end);
                    subpath.current = end;
                }
            }
            b"re" => {
                if let Some([x, y, w, h]) = op.nums::<4>()
                    && let Some([origin, right, opposite, left]) =
                        Self::points(self.placement.matrix, [(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
                {
                    self.path.move_to(origin);
                    for vertex in [right, opposite, left] {
                        self.path.line_to(vertex);
                    }
                    self.path.close_path();
                    self.subpath = Some(Subpath { origin, current: origin });
                }
            }
            b"h" => {
                if let Some(subpath) = &mut self.subpath {
                    self.path.close_path();
                    subpath.current = subpath.origin;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn bezier(matrix: Matrix, op: &Op, current: Point) -> Option<[Point; 3]> {
        if op.is("c") {
            let [x1, y1, x2, y2, x3, y3] = op.nums()?;
            Self::points(matrix, [(x1, y1), (x2, y2), (x3, y3)])
        } else {
            let [x1, y1, x2, y2] = op.nums()?;
            let [control, end] = Self::points(matrix, [(x1, y1), (x2, y2)])?;
            Some(if op.is("v") { [current, control, end] } else { [control, end, end] })
        }
    }
}

/// The images and Form artwork page `page` (0-based) draws, in drawing order.
/// Forms stay intact: no traversal or rewriting of their internal objects is needed.
pub fn page_images(doc: &Document, page: usize) -> Result<Vec<PageImage>, EditError> {
    let input = ImagePage::load(doc, page)?;
    input.images(doc)
}

struct ImagePage {
    page: model::Page,
    streams: Vec<ContentStream>,
    pieces: Pieces,
    ops: Vec<Op>,
}

impl ImagePage {
    fn load(doc: &Document, index: usize) -> Result<Self, EditError> {
        let page = page_of(doc, index)?;
        let streams = content_streams(doc, &page.dict)?;
        let pieces = joined(&streams);
        let ops = pieces.parse().ops;
        Ok(Self { page, streams, pieces, ops })
    }

    fn images(&self, doc: &Document) -> Result<Vec<PageImage>, EditError> {
        inventory(doc, &self.page, &self.pieces, &self.ops)
    }

    fn write(&self, doc: &mut Document, changed: Vec<Vec<u8>>, resources: Option<Dict>) -> Result<(), EditError> {
        let contents = crate::text::rewritten_contents(doc, &self.streams, changed)?;
        doc.update_dict(self.page.obj, |page| {
            page.set(b"Contents".to_vec(), contents);
            if let Some(resources) = resources {
                page.set(b"Resources".to_vec(), Object::Dict(resources));
            }
        })?;
        Ok(())
    }

    fn first_damage(&self) -> usize {
        crate::text::first_op_after_damage(&self.streams, &self.pieces, &self.ops)
    }
}

fn inventory(doc: &Document, page: &model::Page, content: &Pieces, operators: &[Op]) -> Result<Vec<PageImage>, EditError> {
    let resources = resolved_dictionary(doc, &page.dict, b"Resources");
    let objects = resources.as_deref().and_then(Object::as_dict).and_then(|resources| resolved_dictionary(doc, resources, b"XObject"));
    let empty = Dict::new();
    let objects = objects.as_deref().and_then(Object::as_dict).unwrap_or(&empty);
    let mut state = ImageState::new(Matrix::IDENTITY, page.crop(doc), Arc::default());
    let mut catalogue = std::collections::HashMap::new();
    let mut images = Vec::new();
    for (index, operator) in operators.iter().enumerate() {
        state.apply(operator)?;
        if !operator.is("Do") {
            continue;
        }
        let Some(key) = operator.name(0) else { continue };
        let load = || objects.get(key).and_then(|raw| Artwork::read(doc, raw));
        let artwork = if catalogue.len() < MAX_PAGE_IMAGES {
            *catalogue.entry(key).or_insert_with(load)
        } else {
            catalogue.get(key).copied().unwrap_or_else(load)
        };
        let Some(artwork) = artwork else { continue };
        let drawing = if artwork.form { artwork.transform.then(&state.placement.matrix) } else { state.placement.matrix };
        let rect = drawing.bbox(artwork.box_);
        if !valid_image_geometry(drawing, artwork.box_, rect) {
            continue;
        }
        if images.len() == MAX_PAGE_IMAGES {
            return Err(too_many_images());
        }
        images.push(image_record(
            key,
            artwork.reference,
            artwork.form,
            artwork.pixels,
            &state,
            drawing,
            rect,
            content.piece_of(operator.span.start),
            index,
        ));
    }
    Ok(images)
}

#[derive(Clone, Copy)]
struct Artwork {
    transform: Matrix,
    box_: [f64; 4],
    pixels: [u32; 2],
    reference: Option<ObjRef>,
    form: bool,
}

impl Artwork {
    fn read(doc: &Document, raw: &Object) -> Option<Self> {
        let resolved = raw.as_ref().map(|_| doc.resolve(raw));
        let Object::Stream(stream) = resolved.as_deref().unwrap_or(raw) else { return None };
        let dict = &stream.dict;
        let (transform, box_, pixels, form) = match dict.name(b"Subtype")? {
            b"Image" => {
                let pixels = [b"Width".as_slice(), b"Height"].map(|key| dict.int(key).unwrap_or_default().clamp(0, i64::from(u32::MAX)) as u32);
                (Matrix::IDENTITY, UNIT_BOX, pixels, false)
            }
            b"Form" => {
                let [x0, y0, x1, y1] = form_box(doc, dict)?;
                let box_ = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
                let transform =
                    if let Some(raw) = dict.get(b"Matrix") { Matrix::from_operands(doc.resolve(raw).as_array()?)? } else { Matrix::IDENTITY };
                (transform, box_, [0; 2], true)
            }
            _ => return None,
        };
        Some(Self { transform, box_, pixels, reference: raw.as_ref(), form })
    }
}

const UNIT_BOX: [f64; 4] = [0.0, 0.0, 1.0, 1.0];

fn form_box(doc: &Document, form: &Dict) -> Option<[f64; 4]> {
    let stored = doc.resolve(form.get(b"BBox")?);
    let [a, b, c, d] = stored.as_array()?.as_slice() else { return None };
    Some([a.as_f64()?, b.as_f64()?, c.as_f64()?, d.as_f64()?])
}

fn valid_image_geometry(matrix: Matrix, source: [f64; 4], visible: [f64; 4]) -> bool {
    matrix.0.into_iter().all(f64::is_finite)
        && [source, visible].into_iter().all(|box_| box_.into_iter().all(f64::is_finite) && box_[0] < box_[2] && box_[1] < box_[3])
}

#[allow(clippy::too_many_arguments)]
fn image_record(
    name: &[u8],
    object: Option<ObjRef>,
    is_form: bool,
    [width, height]: [u32; 2],
    state: &ImageState,
    drawing: Matrix,
    rect: [f64; 4],
    stream: usize,
    op: usize,
) -> PageImage {
    let placement = &state.placement;
    PageImage {
        rect,
        visible_rect: intersection(rect, placement.clip),
        clip_rect: Some(placement.clip),
        matrix: drawing.0,
        name: String::from_utf8_lossy(name).into_owned(),
        object,
        is_form,
        width,
        height,
        stream,
        op,
        draw_matrix: placement.matrix.0,
        clips: placement.clips.clone(),
    }
}

/// Include images inside nested forms for export. These indexes are read-only.
pub fn reading_images(doc: &Document, page: usize) -> Result<Vec<PageImage>, EditError> {
    let page = page_of(doc, page)?;
    let resources = crate::place::copied_dict(doc, &page.dict, b"Resources");
    let mut budget = craft_pdf::cos::DecodeBudget::page();
    let content = joined(&crate::text::content_streams_within(doc, &page.dict, &mut budget)?);
    let mut reader = ReadingImages { document: doc, forms: Vec::new(), budget: crate::text::FormBudget::new(budget), images: Vec::new() };
    let state = ImageState::new(Matrix::IDENTITY, page.crop(doc), Arc::default());
    reader.read(&content.parse().ops, &resources, state, OriginStream::Page(&content))?;
    Ok(reader.images)
}

#[derive(Clone, Copy)]
enum OriginStream<'a> {
    Page(&'a Pieces),
    Form(usize),
}

impl OriginStream<'_> {
    fn of(self, operator: &Op) -> usize {
        match self {
            Self::Page(pieces) => pieces.piece_of(operator.span.start),
            Self::Form(number) => number,
        }
    }
}

struct ReadingImages<'a> {
    document: &'a Document,
    forms: Vec<ObjRef>,
    budget: crate::text::FormBudget,
    images: Vec<PageImage>,
}

impl ReadingImages<'_> {
    fn read(&mut self, ops: &[Op], resources: &Dict, mut state: ImageState, origin: OriginStream<'_>) -> Result<(), EditError> {
        let doc = self.document;
        let mut held = None;
        let objects = crate::text::resource_dict(doc, resources, b"XObject", &mut held);
        for (index, operator) in ops.iter().enumerate() {
            state.apply(operator)?;
            if !operator.is("Do") {
                continue;
            }
            let Some(name) = operator.name(0) else { continue };
            let raw = objects.and_then(|objects| objects.get(name));
            let matrix = state.placement.matrix;
            if let Some(form) = crate::text::form_call(doc, resources, name, matrix, &self.forms, &mut self.budget) {
                self.forms.extend(form.obj);
                let clip = raw
                    .and_then(|raw| {
                        let object = doc.resolve(raw);
                        let bounds = form_box(doc, object.as_dict()?)?;
                        Some(intersection(state.placement.clip, form.ctm.bbox(bounds)).unwrap_or([0.0; 4]))
                    })
                    .unwrap_or(state.placement.clip);
                let local = ImageState::new(form.ctm, clip, state.placement.clips.clone());
                let operators = parse(&form.data).ops;
                self.read(&operators, form.resources(resources), local, OriginStream::Form(origin.of(operator)))?;
                if form.obj.is_some() {
                    self.forms.pop();
                }
            } else if let Some(reference) = raw.and_then(Object::as_ref) {
                let object = doc.get(reference);
                let Object::Stream(image) = object.as_ref() else { continue };
                if image.dict.name(b"Subtype") != Some(b"Image") {
                    continue;
                }
                if self.images.len() == MAX_PAGE_IMAGES {
                    return Err(too_many_images());
                }
                let pixels = [b"Width".as_slice(), b"Height"].map(|key| image.dict.int(key).unwrap_or_default().max(0) as u32);
                self.images.push(image_record(
                    name,
                    Some(reference),
                    false,
                    pixels,
                    &state,
                    matrix,
                    matrix.bbox(UNIT_BOX),
                    origin.of(operator),
                    index,
                ));
            }
        }
        Ok(())
    }
}

/// The four stacking order arrangements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrangeOrder {
    BringToFront,
    SendToBack,
    BringForward,
    SendBackward,
}

/// What to do with an image.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageChange {
    /// Apply a user-space transform after its placement (move, resize, rotate, flip).
    Transform([f64; 6]),
    /// Show only this part of it (a box in user space): a clipping path around the drawing,
    /// inside its own scope so a later move or resize carries it along. The pixels stay where
    /// they are; nothing is scaled.
    Crop([f64; 4]),
    /// Draw this image XObject instead, in the same place.
    Replace(ObjRef),
    Delete,
    /// Change the stacking order.
    Arrange(ArrangeOrder),
    /// Remove any private crop on the image.
    RemoveCrop,
    /// Grouped Form artwork only: draw the form's content in place of its `Do`, so its text and
    /// pictures become the page's own and can be edited one by one (#2964).
    Ungroup,
    /// Draw it at this opacity, 0 (transparent) to 1 (opaque), see [`crate::image_opacities`].
    Opacity(f64),
}

/// The user-space transform that maps box `from` onto box `to` (move and resize).
pub fn rect_to_rect(from: [f64; 4], to: [f64; 4]) -> [f64; 6] {
    let axis = |i: usize| {
        let source = (from[i + 2] - from[i]).max(1e-6);
        let scale = (to[i + 2] - to[i]) / source;
        (scale, to[i] - from[i] * scale)
    };
    let (horizontal, tx) = axis(0);
    let (vertical, ty) = axis(1);
    [horizontal, 0.0, 0.0, vertical, tx, ty]
}

/// Turn the image a quarter turn clockwise (`quarters` = 1, 2, 3) about its centre, or flip it.
pub fn turn_about_centre(rect: [f64; 4], quarters: i32, flip_h: bool, flip_v: bool) -> [f64; 6] {
    const QUARTERS: [(f64, f64); 4] = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)];
    let (sin, cos) = QUARTERS[quarters.rem_euclid(4) as usize];
    let x = if flip_h { -1.0 } else { 1.0 };
    let y = if flip_v { -1.0 } else { 1.0 };
    about_centre(rect, [cos * x, -sin * y, sin * x, cos * y])
}

/// Turn an image clockwise about its centre.
pub fn turn_by_degrees(rect: [f64; 4], degrees: f64) -> Option<[f64; 6]> {
    if !degrees.is_finite() {
        return None;
    }
    let (sin, cos) = (degrees % 360.0).to_radians().sin_cos();
    Some(about_centre(rect, [cos, -sin, sin, cos]))
}

fn about_centre([x0, y0, x1, y1]: [f64; 4], [a, b, c, d]: [f64; 4]) -> [f64; 6] {
    let x = (x0 + x1) / 2.0;
    let y = (y0 + y1) / 2.0;
    [a, b, c, d, x - a * x - c * y, y - b * x - d * y]
}

/// For a `Do` at `op` that sits alone in `q re W n cm Do Q`: the index of the `re` and the `cm` matrix.
/// That clip belongs to this image only, so it may move with it. A `cm` this move put before the
/// `re` earlier (`q cm re W n cm Do Q`) keeps the pattern, so the image can be moved again.
fn exclusive_clip(ops: &[Op], draw: usize) -> Option<(usize, Matrix)> {
    let at = draw.checked_sub(4)?;
    let prefix = ops.get(..at)?;
    let open = prefix.iter().rfind(|op| !op.is("cm"))?;
    let [rect, clip, finish, transform, _, close] = ops.get(at..draw.checked_add(2)?)? else { return None };
    if open.is("q") && rect.is("re") && matches!(clip.op.as_slice(), b"W" | b"W*") && finish.is("n") && transform.is("cm") && close.is("Q") {
        Some((at, Matrix(transform.nums::<6>()?)))
    } else {
        None
    }
}

/// The `q cm … Q` whose only content after its `cm` is `start..=end` (a `Do`, or a balanced
/// `q … Q` scope), with the index and value of that `cm`. Another transform of the same
/// placement is folded into it, so repeated moves and resizes don't nest one more `q` each.
/// None when its `Q` is at or past `hidden` ([`crate::text::first_op_after_damage`]): a stream
/// between that wasn't read may draw in that `cm` too.
fn enclosing_transform(ops: &[Op], start: usize, end: usize, hidden: usize) -> Option<(usize, Matrix)> {
    let open = start.checked_sub(2)?;
    let close = end.checked_add(1)?;
    if close >= hidden || !ops.get(close)?.is("Q") {
        return None;
    }
    let [q, cm] = ops.get(open..start)? else { return None };
    if !q.is("q") || !cm.is("cm") || cm.operands.len() != 6 {
        return None;
    }
    let values = cm.nums::<6>()?;
    values.into_iter().all(f64::is_finite).then_some((open + 1, Matrix(values)))
}

/// The `cm` to put before the clip so that user-space transform `t` also moves the clip:
/// the clip is drawn in the CTM before the image's own `cm` (`cm` · that = `draw`).
fn clip_matrix(draw: Matrix, cm: Matrix, t: Matrix) -> Option<Matrix> {
    let outer = cm.invert()?.then(&draw);
    Some(outer.then(&t).then(&outer.invert()?))
}

pub(crate) fn is_entire_page_wrapped(ops: &[Op]) -> bool {
    let [open, body @ .., close] = ops else { return false };
    if !open.is("q") || !close.is("Q") {
        return false;
    }
    let mut nested = 0usize;
    for op in body {
        match op.op.as_slice() {
            b"q" => nested += 1,
            b"Q" if nested != 0 => nested -= 1,
            b"Q" => return false,
            _ => {}
        }
    }
    nested == 0
}

fn paint_op(op: &Op) -> bool {
    matches!(op.op.as_slice(), b"Do" | b"sh" | b"BI" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"Tj" | b"TJ" | b"'" | b"\"")
}

fn path_end(name: &[u8]) -> bool {
    matches!(name, b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*")
}

fn path_segment(name: &[u8]) -> bool {
    matches!(name, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re")
}

fn group_end(ops: &[Op], first: usize, limit: usize, nested: impl Fn(&[u8]) -> bool, close: &[u8]) -> usize {
    let mut opens = 1;
    for index in first + 1..limit {
        let Some(operator) = ops.get(index) else { break };
        let name = operator.op.as_slice();
        if nested(name) {
            opens += 1;
        } else if name == close {
            opens -= 1;
            if opens == 0 {
                return index + 1;
            }
        }
    }
    limit
}

/// The stacking units in the scan, in painting order. Graphics, text and marked-content blocks
/// stay together so their boundaries are never borrowed by an unrelated unit.
pub(crate) fn content_units(ops: &[Op], scan_start: usize, scan_end: usize) -> Vec<std::ops::Range<usize>> {
    let mut units = Vec::new();
    let mut start = scan_start;
    while start < scan_end {
        let Some(op) = ops.get(start) else { break };
        let end = match op.op.as_slice() {
            b"BDC" | b"BMC" => group_end(ops, start, scan_end, |name| matches!(name, b"BDC" | b"BMC"), b"EMC"),
            b"q" => group_end(ops, start, scan_end, |name| name == b"q", b"Q"),
            b"BT" => group_end(ops, start, scan_end, |_| false, b"ET"),
            b"Do" | b"sh" | b"BI" => start + 1,
            _ => {
                let mut cursor = start;
                while cursor < scan_end {
                    let Some(op) = ops.get(cursor) else {
                        cursor = scan_end;
                        break;
                    };
                    let name = op.op.as_slice();
                    if path_end(name) {
                        cursor += 1;
                        break;
                    }
                    if cursor > start
                        && matches!(name, b"q" | b"Q" | b"BT" | b"BI" | b"Do" | b"sh" | b"BDC" | b"BMC" | b"EMC" | b"Tj" | b"TJ" | b"'" | b"\"")
                    {
                        break;
                    }
                    cursor += 1;
                }
                cursor
            }
        };
        if ops.get(start..end).is_some_and(|unit| unit.iter().any(paint_op)) {
            units.push(start..end);
        }
        start = end;
    }
    units
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExtractedScopeState {
    pub clip_ops: Vec<Op>,
    pub state_ops: Vec<Op>,
    pub do_op: Op,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EffectiveGState {
    pub(crate) ca: Option<f64>,
    pub(crate) ca_stroke: Option<f64>,
    pub(crate) bm: Option<Vec<u8>>,
    pub(crate) smask: Option<MaskIdentity>,
    // Printing parameters cannot generally be reset by a content-stream operator. Retain their
    // exact values so Arrange refuses a destination whose state it cannot reconstruct.
    print_params: std::collections::BTreeMap<&'static [u8], PrintSetting>,
    rendering_intent: Option<Vec<u8>>,
}

const PRINT_PARAMETERS: [&[u8]; 10] = [b"TR", b"TR2", b"OP", b"op", b"OPM", b"BG", b"BG2", b"UCR", b"UCR2", b"HT"];

#[derive(Clone, Debug)]
struct PrintSetting {
    key: &'static [u8],
    owner: Arc<Object>,
}

impl PartialEq for PrintSetting {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && (Arc::ptr_eq(&self.owner, &other.owner)
                || self.owner.as_dict().and_then(|dict| dict.get(self.key)) == other.owner.as_dict().and_then(|dict| dict.get(self.key)))
    }
}

impl EffectiveGState {
    pub(crate) fn visually_differs(&self, other: &EffectiveGState) -> bool {
        let alpha = [(self.ca, other.ca), (self.ca_stroke, other.ca_stroke)];
        if alpha.into_iter().any(|(a, b)| (a.unwrap_or(1.0) - b.unwrap_or(1.0)).abs() > 1e-4) {
            return true;
        }
        let default_mode = b"Normal".as_slice();
        self.bm.as_deref().unwrap_or(default_mode) != other.bm.as_deref().unwrap_or(default_mode)
            || self.smask != other.smask
            || self.print_params != other.print_params
    }

    #[cfg(test)]
    pub(crate) fn merge_dict(&mut self, dict: &Dict, doc: &Document, ctm: Matrix) {
        self.merge_shared(&Arc::new(Object::Dict(dict.clone())), doc, ctm);
    }

    fn merge_shared(&mut self, definition: &Arc<Object>, doc: &Document, ctm: Matrix) {
        let Some(dict) = definition.as_dict() else { return };
        for key in PRINT_PARAMETERS {
            if dict.contains(key) {
                self.print_params.insert(key, PrintSetting { key, owner: Arc::clone(definition) });
            }
        }
        let name = |key| dict.get(key).map(|entry| doc.resolve(entry));
        if let Some(intent) = name(b"RI").as_deref().and_then(Object::as_name) {
            self.rendering_intent = Some(intent.to_vec());
        }
        for (key, alpha) in [(b"ca".as_slice(), &mut self.ca), (b"CA", &mut self.ca_stroke)] {
            if let Some(value) = name(key).as_deref().and_then(Object::as_f64) {
                *alpha = Some(value);
            }
        }
        if let Some(blend) = name(b"BM") {
            let first = blend.as_array().and_then(|values| values.first()).map(|value| doc.resolve(value));
            if let Some(value) = first.as_deref().unwrap_or(&blend).as_name() {
                self.bm = Some(value.to_vec());
            }
        }
        if let Some(raw_smask) = dict.get(b"SMask") {
            let disabled = raw_smask.as_name() == Some(b"None") || raw_smask.as_ref().is_some_and(|r| doc.get(r).as_name() == Some(b"None"));
            self.smask = (!disabled).then(|| MaskIdentity { definition: Arc::clone(definition), ctm });
        }
    }
}

const MAX_ACTIVE_GS_OPS: usize = 128;

type ActiveGsOp = (Vec<u8>, Op, Matrix);
type ActiveGsOps = std::rc::Rc<Vec<ActiveGsOp>>;

#[derive(Clone, Default)]
struct ExtendedGStateTracker {
    stack: Vec<(EffectiveGState, ActiveGsOps)>,
    current_state: EffectiveGState,
    active_gs_ops: ActiveGsOps,
    definitions: std::collections::HashMap<Vec<u8>, Arc<Object>>,
}

impl ExtendedGStateTracker {
    fn step(&mut self, op: &Op, ext_gstates: &Dict, doc: &Document, ctm: Matrix) -> Result<(), EditError> {
        match op.op.as_slice() {
            b"ri" => self.current_state.rendering_intent = op.name(0).map(Vec::from),
            b"q" => {
                if self.stack.len() == 4096 {
                    return Err(EditError::Invalid("the image graphics state is too deeply nested".into()));
                }
                self.stack.push((self.current_state.clone(), self.active_gs_ops.clone()));
            }
            b"Q" => {
                if let Some(frame) = self.stack.pop() {
                    (self.current_state, self.active_gs_ops) = frame;
                }
            }
            b"gs" => {
                let Some(name) = op.name(0) else { return Ok(()) };
                let definition = if let Some(definition) = self.definitions.get(name) {
                    Arc::clone(definition)
                } else {
                    let Some(raw) = ext_gstates.get(name) else { return Ok(()) };
                    let definition = doc.resolve(raw);
                    if definition.as_dict().is_none() {
                        return Ok(());
                    }
                    self.definitions.insert(name.to_vec(), Arc::clone(&definition));
                    definition
                };
                self.current_state.merge_shared(&definition, doc, ctm);
                let active = std::rc::Rc::make_mut(&mut self.active_gs_ops);
                if let Some(slot) = active.iter().position(|(key, _, _)| key == name) {
                    active.remove(slot);
                }
                if active.len() < MAX_ACTIVE_GS_OPS {
                    active.push((name.to_vec(), op.clone(), ctm));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// The drawing-state operators besides colour that a moved unit restores, in the order it writes them.
const DRAWING_PARAMS: [&str; 14] = ["w", "J", "j", "M", "d", "ri", "i", "Tc", "Tw", "Tz", "TL", "Tr", "Ts", "Tf"];

#[derive(Clone, Default, Debug, PartialEq)]
struct DrawingState {
    non_stroking_color: Option<SharedColorOps>,
    stroking_color: Option<SharedColorOps>,
    /// The last operator of each of [`DRAWING_PARAMS`].
    params: [Option<std::rc::Rc<Op>>; DRAWING_PARAMS.len()],
}

// Save/restore shares operand storage, including when only the current colour changes under q.
type SharedColorOps = std::rc::Rc<Vec<std::rc::Rc<Op>>>;

/// Keep the explicit or implicit colour-space selector before `sc`/`scn` (or `SC`/`SCN`).
fn replace_color(slot: &mut Option<SharedColorOps>, operator: &Op, inherits_space: bool) {
    let next = std::rc::Rc::new(operator.clone());
    if inherits_space && let Some(ops) = slot {
        let defines_space = ops.first().is_some_and(|selector| {
            let name = selector.op.as_slice();
            matches!(name, b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" | b"cs" | b"CS")
        });
        if defines_space {
            let ops = std::rc::Rc::make_mut(ops);
            ops.truncate(1);
            ops.push(next);
            return;
        }
    }
    *slot = Some(std::rc::Rc::new(vec![next]));
}

#[derive(Clone, Default, Debug)]
struct DrawingStateTracker {
    stack: Vec<DrawingState>,
    current: DrawingState,
}

impl DrawingStateTracker {
    fn step(&mut self, operator: &Op) -> Result<(), EditError> {
        let name = operator.op.as_slice();
        let color = match name {
            b"g" | b"rg" | b"k" | b"cs" | b"sc" | b"scn" => Some(&mut self.current.non_stroking_color),
            b"G" | b"RG" | b"K" | b"CS" | b"SC" | b"SCN" => Some(&mut self.current.stroking_color),
            _ => None,
        };
        if let Some(color) = color {
            replace_color(color, operator, matches!(name, b"sc" | b"scn" | b"SC" | b"SCN"));
        } else {
            match name {
                b"q" if self.stack.len() == 4096 => return Err(EditError::Invalid("the image graphics state is too deeply nested".into())),
                b"q" => self.stack.push(self.current.clone()),
                b"Q" => {
                    if let Some(saved) = self.stack.pop() {
                        self.current = saved;
                    }
                }
                _ => {
                    if let Some(index) = DRAWING_PARAMS.iter().position(|param| operator.is(param)) {
                        self.current.params[index] = Some(std::rc::Rc::new(operator.clone()));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Initial line style, rendering intent and text-state parameters.
fn initial_param(name: &str) -> Option<Op> {
    use craft_pdf::cos::content::num;
    let operands = match name {
        "w" => vec![num(1.0)],
        "J" | "j" => vec![num(0.0)],
        "M" => vec![num(10.0)],
        "d" => vec![Object::Array(vec![]), num(0.0)],
        "ri" => vec![Object::name("RelativeColorimetric")],
        "Tc" | "Tw" | "TL" | "Tr" | "Ts" => vec![num(0.0)],
        "Tz" => vec![num(100.0)],
        _ => return None,
    };
    Some(Op::new(name, operands))
}

/// The drawing state the image had at `source` that differs at `dest`, unless the moved unit's own
/// state operators (`extracted_state_ops`) set it.
fn compute_inherited_drawing_ops(source: &DrawingState, dest: &DrawingState, recorded: &[Op]) -> Vec<Op> {
    let written: HashSet<_> = recorded.iter().map(|operator| operator.op.as_slice()).collect();
    let mut out = Vec::new();
    for (groups, source, dest, initial) in [
        ([b"g".as_slice(), b"rg", b"k", b"cs"], &source.non_stroking_color, &dest.non_stroking_color, "g"),
        ([b"G".as_slice(), b"RG", b"K", b"CS"], &source.stroking_color, &dest.stroking_color, "G"),
    ] {
        if groups.iter().any(|group| written.contains(group)) {
            continue;
        }
        if let Some(colour) = source {
            out.extend(colour.iter().map(|op| op.as_ref().clone()));
        } else if dest.is_some() {
            out.push(Op::new(initial, vec![craft_pdf::cos::content::num(0.0)]));
        }
    }
    let mut text = Vec::new();
    for (index, ((name, old), next)) in DRAWING_PARAMS.into_iter().zip(&source.params).zip(&dest.params).enumerate() {
        if written.contains(name.as_bytes()) {
            continue;
        }
        let value = old.as_deref().cloned().or_else(|| next.as_ref().and_then(|_| initial_param(name)));
        if let Some(operator) = value {
            if index < 7 {
                out.push(operator);
            } else {
                text.push(operator);
            }
        }
    }
    if !text.is_empty() {
        out.push(Op::new("BT", Vec::new()));
        out.extend(text);
        out.push(Op::new("ET", Vec::new()));
    }
    out
}

/// The operators that set `clip` again, in user space. [`ImageState`] builds clips only from
/// finite points with `m`, `l`, `c` and `h`, so `None` (a quadratic segment) does not happen.
fn clip_path_to_ops(clip: &ClipPath) -> Option<Vec<Op>> {
    use kurbo::PathEl;
    fn path_op<const N: usize>(command: &str, points: [Point; N]) -> Op {
        let coords = points.into_iter().flat_map(|point| [point.x, point.y]).map(craft_pdf::cos::content::num);
        Op::new(command, coords.collect())
    }
    let path = clip.path.elements();
    let mut ops = Vec::with_capacity(path.len() + 3);
    if clip.app_crop {
        ops.push(crop_marker());
    }
    for segment in path {
        ops.push(match *segment {
            PathEl::MoveTo(point) => path_op("m", [point]),
            PathEl::LineTo(point) => path_op("l", [point]),
            PathEl::CurveTo(a, b, c) => path_op("c", [a, b, c]),
            PathEl::ClosePath => path_op("h", []),
            PathEl::QuadTo(..) => return None,
        });
    }
    if !ops.is_empty() {
        ops.extend([path_op(if clip.even_odd { "W*" } else { "W" }, []), path_op("n", [])]);
    }
    Some(ops)
}

enum ScopePath {
    Empty,
    Building,
    ClipRequested,
}

pub(crate) fn extract_scope_state(ops: &[Op], start: usize, target: usize, mut ctm: Matrix) -> Result<Option<ExtractedScopeState>, EditError> {
    let (Some(prefix), Some(draw)) = (ops.get(start..target), ops.get(target)) else { return Ok(None) };
    let prefix = match prefix {
        [first, rest @ ..] if first.is("q") => rest,
        _ => prefix,
    };
    let mut state = ExtractedScopeState { clip_ops: Vec::new(), state_ops: Vec::new(), do_op: draw.clone() };
    let mut path = Vec::new();
    let mut path_state = ScopePath::Empty;
    let mut clip_ctm = None;
    let mut saved = 0;
    for operator in prefix {
        let name = operator.op.as_slice();
        match name {
            b"q" => {
                if saved == 4096 {
                    return Err(EditError::Invalid("the image graphics state is too deeply nested".into()));
                }
                saved += 1;
            }
            b"Q" => {
                if saved == 0 {
                    return Ok(None);
                }
                saved -= 1;
            }
            _ if saved != 0 => {}
            b"cm" if matches!(path_state, ScopePath::Empty) => {
                if let Some(matrix) = operator.nums::<6>() {
                    ctm = Matrix(matrix).then(&ctm);
                }
            }
            b"cm" | b"BT" => return Ok(None),
            b"W" | b"W*" if matches!(path_state, ScopePath::Empty) => return Ok(None),
            b"W" | b"W*" => {
                path_state = ScopePath::ClipRequested;
                path.push(operator);
            }
            b"n" if matches!(path_state, ScopePath::ClipRequested) => {
                if clip_ctm.replace(ctm).is_some_and(|before| before != ctm) {
                    return Ok(None);
                }
                path.push(operator);
                state.clip_ops.extend(path.drain(..).cloned());
                path_state = ScopePath::Empty;
            }
            name if path_segment(name) => {
                path.push(operator);
                if matches!(path_state, ScopePath::Empty) {
                    path_state = ScopePath::Building;
                }
            }
            name if path_end(name) => {
                if matches!(path_state, ScopePath::ClipRequested) {
                    return Ok(None);
                }
                path.clear();
                path_state = ScopePath::Empty;
            }
            b"gs" | b"CS" | b"cs" | b"SC" | b"sc" | b"SCN" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"ri" | b"i" => {
                state.state_ops.push(operator.clone());
            }
            _ => {}
        }
    }
    Ok((saved == 0 && matches!(path_state, ScopePath::Empty) && clip_ctm.is_none_or(|ctm| ctm == Matrix::IDENTITY)).then_some(state))
}

/// The unit `order` puts the image's unit `target_idx` next to, and whether after it. An image that
/// shares its unit with other paint at the limit moves within that unit, past or behind the paint,
/// but only when that paint is on the side the move crosses: paint after it for a forward move,
/// paint before it for a backward move. Otherwise the move would leave paint order unchanged and
/// is refused, including when that is the only unit.
fn target_destination_unit<'a>(
    units: &'a [std::ops::Range<usize>],
    index: usize,
    current: &'a std::ops::Range<usize>,
    order: ArrangeOrder,
    before: bool,
    after: bool,
) -> Result<(&'a std::ops::Range<usize>, bool), EditError> {
    let adjacent = match order {
        ArrangeOrder::BringForward | ArrangeOrder::BringToFront => units.get(index + 1),
        _ => index.checked_sub(1).and_then(|previous| units.get(previous)),
    };
    let forward = matches!(order, ArrangeOrder::BringForward | ArrangeOrder::BringToFront);
    match (adjacent, order) {
        (Some(_), ArrangeOrder::BringToFront) => Ok((units.last().unwrap_or(current), true)),
        (Some(_), ArrangeOrder::SendToBack) => Ok((units.first().unwrap_or(current), false)),
        (Some(next), _) => Ok((next, forward)),
        (None, _) if if forward { after } else { before } => Ok((current, forward)),
        _ => Err(EditError::Invalid(if forward { "the image is already in front" } else { "the image is already at the back" }.into())),
    }
}

/// A moved unit must not borrow a graphics or marked-content boundary from its neighbours.
fn balanced_arrange_span(ops: &[Op], range: std::ops::Range<usize>) -> bool {
    let Some(unit) = ops.get(range) else { return false };
    let mut delta = [0i64, 0];
    for operator in unit {
        match operator.op.as_slice() {
            b"q" => delta[0] += 1,
            b"Q" => delta[0] -= 1,
            b"BDC" | b"BMC" => delta[1] += 1,
            b"EMC" => delta[1] -= 1,
            _ => continue,
        }
        if delta[0] < 0 || delta[1] < 0 {
            return false;
        }
    }
    delta == [0, 0]
}

/// What Arrange takes out: the byte span, the op where the image's own scope state starts, and the
/// ops `start..end` removed. That is the image's own `q … Q` scope inside its unit, else the `Do`
/// alone when the unit paints something else too, else the whole unit.
fn determine_arrange_spans(
    ops: &[Op],
    target: usize,
    unit: &std::ops::Range<usize>,
    shared: bool,
    marked: bool,
) -> Result<(std::ops::Range<usize>, usize, usize, usize), EditError> {
    let owned = image_scopes(ops, target, "arranged", ops.len())
        .ok()
        .and_then(|scopes| scopes.isolated)
        .filter(|(open, close, _)| unit.contains(open) && unit.contains(close));
    let (removed, state_start) = if let Some((open, close, _)) = owned.filter(|_| shared || !marked) {
        (open..close + 1, open)
    } else if shared {
        (target..target + 1, target)
    } else {
        let state_start = if marked { (unit.start + 1).min(target) } else { unit.start };
        (unit.clone(), state_start)
    };
    if !balanced_arrange_span(ops, removed.clone()) {
        return Err(EditError::Invalid("cannot arrange an image across graphics or marked-content boundaries".into()));
    }
    let missing = || EditError::Invalid("the image content unit could not be located".into());
    let removed_ops = ops.get(removed.clone()).ok_or_else(missing)?;
    let start = removed_ops.first().ok_or_else(missing)?.span.start;
    let end = removed_ops.last().ok_or_else(missing)?.span.end;
    Ok((start..end, state_start, removed.start, removed.end))
}

enum LeakingClip {
    Absent,
    Retained,
}

fn scan_leaking_ops(ops: &[Op], rem_start: usize, rem_end: usize) -> (Vec<Op>, LeakingClip) {
    let mut outside = Vec::new();
    let mut path = Vec::new();
    let mut saves = 0usize;
    let mut path_state = ScopePath::Empty;
    let mut clip = LeakingClip::Absent;
    for op in ops.get(rem_start..rem_end).into_iter().flatten() {
        match op.op.as_slice() {
            b"q" => saves += 1,
            b"Q" => saves = saves.saturating_sub(1),
            _ if saves != 0 => {}
            name if path_segment(name) => {
                path.push(op);
                if matches!(path_state, ScopePath::Empty) {
                    path_state = ScopePath::Building;
                }
            }
            b"W" | b"W*" => {
                if !matches!(path_state, ScopePath::Empty) {
                    path.push(op);
                    path_state = ScopePath::ClipRequested;
                }
            }
            b"n" => {
                if matches!(path_state, ScopePath::ClipRequested) {
                    outside.extend(path.drain(..).cloned());
                    outside.push(op.clone());
                    clip = LeakingClip::Retained;
                } else {
                    path.clear();
                }
                path_state = ScopePath::Empty;
            }
            name if name == b"cm" || name == b"gs" || drawing_state_operator(op) => outside.push(op.clone()),
            b"BDC" | b"BMC" | b"EMC" => {}
            _ => {
                if !matches!(path_state, ScopePath::ClipRequested) {
                    path.clear();
                    path_state = ScopePath::Empty;
                }
            }
        }
    }
    (outside, clip)
}

fn drawing_state_operator(op: &Op) -> bool {
    matches!(op.op.as_slice(), b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" | b"cs" | b"CS" | b"sc" | b"SC" | b"scn" | b"SCN")
        || DRAWING_PARAMS.iter().any(|name| op.is(name))
}

fn build_relocated_unit_ops(
    marked_open: Option<&Op>,
    source_gs_ops: &[(Op, Matrix)],
    inherited_drawing_ops: &[Op],
    extracted: ExtractedScopeState,
    dest_ctm: Matrix,
    draw_matrix: [f64; 6],
    has_closing_emc: bool,
) -> Result<Vec<Op>, EditError> {
    let mut unit = Vec::new();
    unit.extend(marked_open.cloned());
    unit.push(Op::new("q", Vec::new()));
    let mut current = dest_ctm;
    for (gs, desired) in source_gs_ops {
        if adjust_ctm(&mut unit, current, *desired)? {
            current = *desired;
        }
        unit.push(gs.clone());
    }
    unit.extend_from_slice(inherited_drawing_ops);
    unit.extend(extracted.state_ops.into_iter().filter(|op| !op.is("gs")));
    if extracted.clip_ops.is_empty() {
        adjust_ctm(&mut unit, current, Matrix(draw_matrix))?;
    } else {
        if current != Matrix::IDENTITY {
            unit.push(as_transform(inverse_ctm(current)?));
        }
        unit.extend(extracted.clip_ops);
        if Matrix(draw_matrix) != Matrix::IDENTITY {
            unit.push(as_transform(Matrix(draw_matrix)));
        }
    }
    unit.extend([extracted.do_op, Op::new("Q", Vec::new())]);
    if has_closing_emc {
        unit.push(Op::new("EMC", Vec::new()));
    }
    Ok(unit)
}

fn inverse_ctm(ctm: Matrix) -> Result<Matrix, EditError> {
    ctm.invert().ok_or_else(|| EditError::Invalid("unsupported graphics state: non-invertible CTM".into()))
}

fn adjust_ctm(operators: &mut Vec<Op>, current: Matrix, target: Matrix) -> Result<bool, EditError> {
    if current == target {
        return Ok(false);
    }
    let transform = target.then(&inverse_ctm(current)?);
    if transform == Matrix::IDENTITY {
        return Ok(false);
    }
    if !transform.0.into_iter().all(f64::is_finite) {
        return Err(EditError::Invalid("unsupported graphics state: invalid transform coordinates".into()));
    }
    operators.push(as_transform(transform));
    Ok(true)
}

fn as_transform(matrix: Matrix) -> Op {
    Op::new("cm", matrix.0.into_iter().map(craft_pdf::cos::content::num).collect())
}

/// Paint inside `target_unit` other than the image at `target`, as `(any, before, after)`: whether
/// there is any, and whether some of it comes before the image or after it.
fn arrange_paint_flags(ops: &[Op], target: usize, unit: &std::ops::Range<usize>) -> (bool, bool, bool) {
    let before = ops.get(unit.start..target).is_some_and(|ops| ops.iter().any(paint_op));
    let after = ops.get(target.saturating_add(1)..unit.end).is_some_and(|ops| ops.iter().any(paint_op));
    (before || after, before, after)
}

/// Change the stacking order of `img`, drawn on page `p` by its content streams `all`.
fn arrange_image(doc: &mut Document, input: &ImagePage, image: &PageImage, order: ArrangeOrder) -> Result<(), EditError> {
    let ops = &input.ops;
    let draw = image.op;
    let target = ops.get(draw).filter(|op| op.is("Do")).ok_or_else(|| EditError::Invalid("the image operation could not be located".into()))?;
    let wrapper = usize::from(is_entire_page_wrapped(ops));
    let units = content_units(ops, wrapper, ops.len().saturating_sub(wrapper));
    let unit_index = units.partition_point(|unit| unit.end <= draw);
    let unit = units
        .get(unit_index)
        .filter(|unit| unit.contains(&draw))
        .ok_or_else(|| EditError::Invalid("the image content unit could not be located".into()))?;
    let (shared, before, after) = arrange_paint_flags(ops, draw, unit);
    let (destination, insert_after) = target_destination_unit(&units, unit_index, unit, order, before, after)?;
    if [unit, destination].into_iter().any(|range| !balanced_arrange_span(ops, range.clone())) {
        return Err(EditError::Invalid("cannot arrange an image across graphics or marked-content boundaries".into()));
    }

    let tag = ops.get(unit.start).filter(|op| matches!(op.op.as_slice(), b"BDC" | b"BMC"));
    let mut depth = 0usize;
    for op in ops.iter().take(draw) {
        match op.op.as_slice() {
            b"BDC" | b"BMC" => depth += 1,
            b"EMC" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if depth > usize::from(tag.is_some()) {
        return Err(EditError::Invalid("cannot rearrange an image out of a nested marked-content sequence".into()));
    }
    if shared && tag.is_some() {
        return Err(EditError::Invalid("cannot rearrange an image that shares a marked-content sequence with other content".into()));
    }

    let (mut remove, scope_start, first, end) = determine_arrange_spans(ops, draw, unit, shared, tag.is_some())?;
    let spot = ArrangeDestination::new(doc, input, image, destination, insert_after)?;
    let state = RelocationState::read(doc, input, [first, end, scope_start, draw, spot.operator])?;
    if state.destination.placement.matrix.invert().is_none() {
        return Err(EditError::Invalid("unsupported graphics state: non-invertible CTM".into()));
    }

    let build_error = || EditError::Invalid("unsupported graphics state: unable to cleanly extract image scope state".into());
    let extract = |from| extract_scope_state(ops, from, draw, state.scope.matrix);
    let within = ops.get(scope_start..draw).unwrap_or_default();
    let mut extracted =
        match (!within.iter().any(|op| op.is("MP") && op.name(0) == Some(CROP_MARKER))).then(|| extract(scope_start)).transpose()?.flatten() {
            Some(extracted) => extracted,
            None if scope_start != draw => {
                if tag.is_none() || shared {
                    remove = target.span.clone();
                }
                ExtractedScopeState { clip_ops: Vec::new(), state_ops: Vec::new(), do_op: target.clone() }
            }
            None => return Err(build_error()),
        };
    replay_clips(image, &state.scope, &state.destination.placement, &mut extracted)?;
    let mut restored = state.destination.effective.clone();
    let mut active = Vec::with_capacity(state.source.active.len());
    for (name, operator, matrix) in state.source.active.iter() {
        if let Some(definition) = state.definitions.get(name) {
            restored.merge_shared(definition, doc, *matrix);
        }
        active.push((operator.clone(), *matrix));
    }
    if restored.visually_differs(&state.source.effective) {
        return Err(EditError::Invalid(
            "unsupported graphics state: moving the image would alter opacity, blend mode, soft mask, or printing parameters".into(),
        ));
    }
    let inherits = compute_inherited_drawing_ops(&state.source.drawing, &state.destination.drawing, &extracted.state_ops);
    let close_tag = tag.is_some() && unit.end.checked_sub(1).and_then(|i| ops.get(i)).is_some_and(|op| op.is("EMC"));
    let relocated = build_relocated_unit_ops(tag, &active, &inherits, extracted, state.destination.placement.matrix, image.draw_matrix, close_tag)?;
    let (mut retained, clip) = scan_leaking_ops(ops, first, end);
    let delta = state.before.invert().map_or(Matrix::IDENTITY, |inverse| state.after.then(&inverse));
    if delta != Matrix::IDENTITY {
        if matches!(clip, LeakingClip::Retained) {
            return Err(EditError::Invalid("unsupported graphics state: moving the image would alter clipping path transform".into()));
        }
        if !retained.iter().any(|op| op.is("cm")) {
            retained.insert(0, as_transform(delta));
        }
    }
    spot.commit(doc, input, remove, bounded_operators(&retained), bounded_operators(&relocated))
}

fn bounded_operators(ops: &[Op]) -> Vec<u8> {
    if ops.is_empty() {
        return Vec::new();
    }
    let mut data = vec![b'\n'];
    for op in ops {
        craft_pdf::cos::content::write_op(op, &mut data);
    }
    data.push(b'\n');
    data
}

struct ArrangeDestination {
    byte: usize,
    operator: usize,
    separate: Option<usize>,
}

impl ArrangeDestination {
    fn new(doc: &Document, input: &ImagePage, image: &PageImage, unit: &std::ops::Range<usize>, after: bool) -> Result<Self, EditError> {
        let edge = if after { unit.end.saturating_sub(1) } else { unit.start };
        let operator = input.ops.get(edge).ok_or_else(|| EditError::Invalid("the destination content unit could not be located".into()))?;
        let byte = if after { operator.span.end } else { operator.span.start };
        let piece = input.pieces.piece_of(byte.saturating_sub(usize::from(after)));
        let is_owned =
            input.streams.get(piece).is_some_and(|stream| doc.resolve(&stream.entry).as_dict().is_some_and(|dict| dict.contains(b"PCAdded")));
        if is_owned {
            let exclusive = image.stream != piece
                && input.ops.iter().enumerate().all(|(i, op)| {
                    let (start, end) = input.pieces.pieces_of(op);
                    if unit.contains(&i) { start == piece && end == piece } else { start > piece || end < piece }
                });
            if !exclusive {
                return Err(EditError::Invalid("cannot arrange an image inside an added item's content stream".into()));
            }
        }
        Ok(Self { byte, operator: edge + usize::from(after), separate: is_owned.then(|| piece.saturating_add(usize::from(after))) })
    }

    fn commit(
        self,
        doc: &mut Document,
        input: &ImagePage,
        removed: std::ops::Range<usize>,
        preserved: Vec<u8>,
        relocated: Vec<u8>,
    ) -> Result<(), EditError> {
        if let Some(slot) = self.separate {
            crate::text::drawn_before_damage(&input.streams, slot)?;
            let parts = input.pieces.splice([(removed, preserved)]);
            let updated = crate::text::rewritten_contents(doc, &input.streams, parts)?;
            let mut contents = match updated {
                Object::Array(entries) => entries,
                single => vec![single],
            };
            if slot > contents.len() {
                return Err(EditError::Invalid("the destination content stream is missing".into()));
            }
            let stream = craft_pdf::cos::Stream::flate(Dict::new(), &relocated);
            contents.insert(slot, Object::Ref(doc.add(Object::Stream(stream))));
            doc.update_dict(input.page.obj, |page| page.set(b"Contents".to_vec(), Object::Array(contents)))?;
            return Ok(());
        }

        let edge = self.byte;
        let move_ops = (edge..edge, relocated);
        let delete_ops = (removed.clone(), preserved);
        let edits = match (edge >= removed.end, edge <= removed.start) {
            (true, _) => [delete_ops, move_ops],
            (_, true) => [move_ops, delete_ops],
            _ => return Err(EditError::Invalid("cannot arrange image into overlapping content range".into())),
        };
        input.write(doc, input.pieces.splice(edits), None)
    }
}

struct PaintSnapshot {
    placement: Placement,
    effective: EffectiveGState,
    drawing: DrawingState,
    active: ActiveGsOps,
}

struct RelocationState {
    before: Matrix,
    after: Matrix,
    scope: Placement,
    source: PaintSnapshot,
    destination: PaintSnapshot,
    definitions: std::collections::HashMap<Vec<u8>, Arc<Object>>,
}

impl RelocationState {
    fn read(doc: &Document, input: &ImagePage, [first, end, scope_start, draw, insert]: [usize; 5]) -> Result<Self, EditError> {
        let resources = resolved_dictionary(doc, &input.page.dict, b"Resources");
        let ext = resources.as_deref().and_then(Object::as_dict).and_then(|dict| resolved_dictionary(doc, dict, b"ExtGState"));
        let empty = Dict::new();
        let ext = ext.as_deref().and_then(Object::as_dict).unwrap_or(&empty);
        let mut image = ImageState::new(Matrix::IDENTITY, input.page.crop(doc), Arc::default());
        let mut ext_track = ExtendedGStateTracker::default();
        let mut drawing_track = DrawingStateTracker::default();
        let mut before = image.placement.matrix;
        let mut after = before;
        let mut scope = image.placement.clone();
        let (mut source, mut destination) = (None, None);
        let last = [end, scope_start, draw + 1, insert].into_iter().max().unwrap_or_default().min(input.ops.len());
        for index in 0..=last {
            if index == first {
                before = image.placement.matrix;
            }
            if index == end {
                after = image.placement.matrix;
            }
            if index == scope_start {
                scope = image.placement.clone();
            }
            if index == draw || index == insert {
                let snapshot = PaintSnapshot {
                    placement: image.placement.clone(),
                    effective: ext_track.current_state.clone(),
                    drawing: drawing_track.current.clone(),
                    active: ext_track.active_gs_ops.clone(),
                };
                if index == draw {
                    source = Some(snapshot);
                } else {
                    destination = Some(snapshot);
                }
            }
            let Some(op) = input.ops.get(index).filter(|_| index < last) else { break };
            image.apply(op)?;
            ext_track.step(op, ext, doc, image.placement.matrix)?;
            drawing_track.step(op)?;
            if !op.is("gs") {
                continue;
            }
            let changes_font = op
                .name(0)
                .and_then(|name| ext_track.definitions.get(name))
                .and_then(|state| state.as_dict())
                .is_some_and(|dict| dict.contains(b"Font"));
            if changes_font && let Some(index) = DRAWING_PARAMS.iter().position(|name| *name == "Tf") {
                drawing_track.current.params[index] = None;
            }
            if let Some(intent) = &ext_track.current_state.rendering_intent {
                drawing_track.step(&Op::new("ri", vec![Object::Name(intent.clone())]))?;
            }
        }
        let missing = || EditError::Invalid("the destination content unit could not be located".into());
        let source = source.ok_or_else(missing)?;
        let destination = if insert == draw {
            PaintSnapshot {
                placement: source.placement.clone(),
                effective: source.effective.clone(),
                drawing: source.drawing.clone(),
                active: source.active.clone(),
            }
        } else {
            destination.ok_or_else(missing)?
        };
        Ok(Self { before, after, scope, source, destination, definitions: ext_track.definitions })
    }
}

fn replay_clips(image: &PageImage, outer: &Placement, destination: &Placement, extracted: &mut ExtractedScopeState) -> Result<(), EditError> {
    let cannot_replay = || EditError::Invalid("unsupported graphics state: the image clipping path cannot be cleanly preserved".into());
    let rebuild = extracted.clip_ops.is_empty();
    let replay = if rebuild { image.clips.as_slice() } else { image.clips.strip_prefix(outer.clips.as_slice()).ok_or_else(cannot_replay)? };
    let different = destination.clips.iter().any(|clip| !image.clips.contains(clip))
        || image.clips.iter().any(|clip| !destination.clips.contains(clip) && !replay.contains(clip));
    if different {
        return Err(EditError::Invalid(
            "unsupported graphics state: moving the image past a clipping path would change what part of it shows".into(),
        ));
    }
    if rebuild {
        for path in replay {
            extracted.clip_ops.extend(clip_path_to_ops(path).ok_or_else(cannot_replay)?);
        }
    }
    if extracted.clip_ops.is_empty() && !image.clips.is_empty() {
        return Err(EditError::Invalid("unsupported graphics state: inherited clipping path cannot be cleanly preserved".into()));
    }
    Ok(())
}

/// The saved graphics-state scopes (`q … Q`) around the `Do` at `target` that paint nothing else,
/// each as `(q, Q, CTM before the q)`.
struct ImageScopes {
    /// The innermost one inside which every clip on the image is set.
    isolated: Option<(usize, usize, Matrix)>,
    /// The outermost one. It holds all of the image's private clips, but not a clip set outside it.
    outermost: Option<(usize, usize, Matrix)>,
    /// The CTM at the `Do`, and whether a clip applies there.
    placement: Matrix,
    clipped: bool,
}

impl ImageScopes {
    /// The saved graphics-state scope containing just this image and its crop, or the `Do` alone
    /// when nothing clips it. Applying a transform before that scope moves the actual clipping path
    /// as well as the pixels. A shared clip must never be moved along with unrelated artwork or text.
    ///
    /// Under a clip set outside every scope that holds only this image (a report or table drawing
    /// each picture as `q re W n cm Do Q` inside a section's clip), no scope contains every active
    /// clip. The outermost scope holding only the image is used then: it contains all of the
    /// image's private clips, which move with it, while the outer clip is shared and stays.
    fn transform_scope(&self, target: usize) -> Option<(usize, usize, Matrix)> {
        if !self.clipped {
            return Some((target, target, self.placement));
        }
        self.isolated.or(self.outermost)
    }
}

/// [`ImageScopes`] of the `Do` at `target`. An image inside a text object cannot be `done`. A scope
/// still open at op `hidden` ([`crate::text::first_op_after_damage`]) holds a stream that wasn't
/// read, which may paint there: it counts as painting something else.
fn image_scopes(ops: &[Op], target: usize, action: &str, hidden: usize) -> Result<ImageScopes, EditError> {
    scan_image_scopes(ops, |index| index == target, action, hidden)?
        .remove(&target)
        .ok_or_else(|| EditError::Invalid("the image operation is missing".into()))
}

fn scan_image_scopes(
    ops: &[Op],
    selected: impl Fn(usize) -> bool,
    action: &str,
    hidden: usize,
) -> Result<std::collections::HashMap<usize, ImageScopes>, EditError> {
    #[derive(Clone, Copy)]
    enum PathGeometry {
        Empty,
        Open,
    }

    enum PathState {
        Drawing(PathGeometry),
        AwaitingClip(PathGeometry),
    }

    impl PathState {
        fn geometry(&self) -> PathGeometry {
            match *self {
                Self::Drawing(geometry) | Self::AwaitingClip(geometry) => geometry,
            }
        }
    }

    enum PaintEvent {
        Start,
        Selected(usize),
        Other,
    }

    struct Saved {
        at: usize,
        epoch: usize,
        ctm: Matrix,
        clip: bool,
        path: PathGeometry,
    }
    let mut stack: Vec<Saved> = Vec::new();
    let mut out = std::collections::HashMap::<usize, ImageScopes>::new();
    let mut ctm = Matrix::IDENTITY;
    let mut clipped = false;
    let mut path = PathState::Drawing(PathGeometry::Empty);
    let mut text = false;
    let mut epoch = 0usize;
    let mut paint = PaintEvent::Start;
    for (index, operator) in ops.iter().enumerate() {
        if index == hidden {
            epoch += 1;
            paint = PaintEvent::Other;
        }
        match operator.op.as_slice() {
            b"q" => {
                if stack.len() == 256 {
                    return Err(EditError::Invalid("the image graphics state is too deeply nested".into()));
                }
                stack.push(Saved { at: index, epoch, ctm, clip: clipped, path: path.geometry() });
            }
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    if epoch == saved.epoch + 1
                        && matches!(saved.path, PathGeometry::Empty)
                        && let PaintEvent::Selected(target) = paint
                        && let Some(solo) = out.get_mut(&target)
                    {
                        let span = (saved.at, index, saved.ctm);
                        solo.outermost = Some(span);
                        if !saved.clip {
                            solo.isolated.get_or_insert(span);
                        }
                    }
                    (ctm, clipped, path) = (saved.ctm, saved.clip, PathState::Drawing(saved.path));
                }
            }
            b"cm" => {
                if let Some(matrix) = operator.nums() {
                    ctm = Matrix(matrix).then(&ctm);
                }
            }
            b"BT" => text = true,
            b"ET" => text = false,
            b"W" | b"W*" => path = PathState::AwaitingClip(path.geometry()),
            name if path_segment(name) => match &mut path {
                PathState::Drawing(geometry) | PathState::AwaitingClip(geometry) => *geometry = PathGeometry::Open,
            },
            _ => {}
        }

        let selected = selected(index);
        if selected {
            if text {
                return Err(EditError::Invalid(format!("an image inside a text object cannot be {action}")));
            }
            out.insert(index, ImageScopes { isolated: None, outermost: None, placement: ctm, clipped });
        }
        if selected || paint_op(operator) {
            epoch += 1;
            paint = if selected { PaintEvent::Selected(index) } else { PaintEvent::Other };
        }
        if path_end(&operator.op) {
            clipped |= matches!(path, PathState::AwaitingClip(_));
            path = PathState::Drawing(PathGeometry::Empty);
        }
    }
    Ok(out)
}

const CROP_MARKER: &[u8] = b"SkafImageCrop";

/// A marked-content point identifies only the clipping path written by this editor.
/// It does not open a marked-content sequence or change the document's structure tags.
fn crop_marker() -> Op {
    Op::new("MP", vec![Object::Name(CROP_MARKER.to_vec())])
}

fn app_crop_ranges(ops: &[Op], start: usize, target: usize) -> Vec<std::ops::Range<usize>> {
    let mut crops = Vec::new();
    let mut index = start;
    while index < target {
        let Some(marker) = ops.get(index) else { break };
        if marker.is("MP") && marker.name(0) == Some(CROP_MARKER) {
            let end = (index + 1..target).find(|&i| !ops.get(i).is_some_and(|op| path_segment(&op.op))).unwrap_or(target);
            if end != index + 1
                && matches!(ops.get(end).map(|op| op.op.as_slice()), Some(b"W" | b"W*"))
                && ops.get(end + 1).is_some_and(|op| op.is("n"))
            {
                crops.push(index..end + 2);
                index = end + 2;
                continue;
            }
        }
        index += 1;
    }
    crops
}

/// Remove only crops written by Skaf, preserving the document author's clipping paths.
fn remove_image_crop(doc: &mut Document, input: &ImagePage, img: &PageImage) -> Result<(), EditError> {
    let ImagePage { pieces, ops, .. } = input;
    let target = img.op;
    let crops = |hidden| -> Result<Vec<std::ops::Range<usize>>, EditError> {
        let scope = image_scopes(ops, target, "cropped", hidden)?;
        Ok(scope.transform_scope(target).map(|(start, _, _)| app_crop_ranges(ops, start, target)).unwrap_or_default())
    };
    let crops_there = crops(input.first_damage())?;
    if crops_there.is_empty() {
        // A crop in a scope that closes past a stream not read whole may clip what that stream draws.
        // Enumeration can also see a Skaf crop marker whose path (`W q Q n`, for example)
        // scope detection does not treat as a removable crop; say it cannot be removed rather
        // than that no crop exists.
        return Err(EditError::Invalid(if !crops(ops.len())?.is_empty() {
            "the image's crop may also clip what a content stream that is damaged or can't be decoded draws, so it isn't removed".into()
        } else if img.has_editor_crop() {
            "the image's Skaf crop cannot be safely removed from its current scope".into()
        } else {
            "the image has no Skaf crop to remove".into()
        }));
    }
    let crops = crops_there;
    let changed = crate::text::splice(pieces, ops, |index| (Vec::new(), !crops.iter().any(|r| r.contains(&index))));
    input.write(doc, changed, None)
}

/// Change image `index` (from [`page_images`]) on `page`.
pub fn change_image(doc: &mut Document, page: usize, index: usize, change: &ImageChange) -> Result<(), EditError> {
    let input = ImagePage::load(doc, page)?;
    let image = input
        .images(doc)?
        .into_iter()
        .nth(index)
        .ok_or_else(|| EditError::Invalid(format!("page {} has no image {}", page.saturating_add(1), index.saturating_add(1))))?;
    if !input.ops.get(image.op).is_some_and(|op| op.is("Do")) {
        return Err(EditError::Invalid("the image operation is missing".into()));
    }

    let (replacement, resources, prune) = match *change {
        ImageChange::Transform(matrix) => return transform_image(doc, &input, &image, matrix),
        ImageChange::Arrange(order) => return arrange_image(doc, &input, &image, order),
        ImageChange::RemoveCrop => return remove_image_crop(doc, &input, &image),
        ImageChange::Crop(clip) => return crop_image_impl(doc, &input, &image, clip),
        ImageChange::Opacity(alpha) => return crate::image_opacity::set_image_opacity(doc, page, &image, alpha),
        ImageChange::Ungroup => {
            let (operators, resources) = inline_form(doc, &input, &image)?;
            (operators, Some(resources), None)
        }
        ImageChange::Replace(reference) => {
            if image.is_form {
                return Err(EditError::Invalid(
                    "grouped Form artwork can be moved, resized, rotated, flipped or deleted; replacing it with a bitmap is not supported".into(),
                ));
            }
            let mut resources = crate::place::copied_dict(doc, &input.page.dict, b"Resources");
            let mut xobjects = crate::place::copied_dict(doc, &resources, b"XObject");
            let stem = format!("PCImg{}", reference.num);
            let mut name = stem.clone();
            let mut suffix = 0usize;
            while xobjects.get(name.as_bytes()).is_some_and(|entry| entry.as_ref() != Some(reference)) {
                suffix += 1;
                name = format!("{stem}_{suffix}");
            }
            xobjects.set(name.as_bytes().to_vec(), Object::Ref(reference));
            resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
            (vec![Op::new("Do", vec![Object::name(&name)])], Some(resources), image.object)
        }
        ImageChange::Delete => (Vec::new(), None, image.object),
    };

    let mut replacement = Some(replacement);
    let changed = crate::text::splice(&input.pieces, &input.ops, |index| {
        if index == image.op { (replacement.take().unwrap_or_default(), false) } else { (Vec::new(), true) }
    });
    input.write(doc, changed, resources)?;
    if let Some(reference) = prune {
        prune_unused_image(doc, reference);
    }
    Ok(())
}

fn inline_form(doc: &mut Document, input: &ImagePage, image: &PageImage) -> Result<(Vec<Op>, Dict), EditError> {
    if !image.is_form {
        return Err(EditError::Invalid("only grouped Form artwork can be ungrouped".into()));
    }
    let resources = crate::place::copied_dict(doc, &input.page.dict, b"Resources");
    let space = crate::ungroup::page_blend_space(doc, &input.page.dict);
    let mut budget = craft_pdf::cos::DecodeBudget::new(crate::ungroup::MAX_FORM_BYTES, 0);
    let result = crate::ungroup::ungroup_ops(doc, &resources, &input.ops, image.op, space.as_ref(), Matrix(image.matrix), &mut budget)
        .map_err(|refusal| refusal.error)?;
    let crate::ungroup::Ungrouped { ops, mut resources, patterns, .. } = result;
    if !patterns.is_empty() {
        let mut table = crate::place::copied_dict(doc, &resources, b"Pattern");
        for (name, copy) in patterns {
            table.set(name, Object::Ref(doc.add(copy)));
        }
        resources.set(b"Pattern".to_vec(), Object::Dict(table));
    }
    Ok((ops, resources))
}

/// Inventory indexes exclude the streams that belong to added content.
pub(crate) fn selectable_images(
    doc: &Document,
    page: usize,
    excluded: &std::collections::BTreeSet<ObjRef>,
) -> Result<Vec<(usize, PageImage)>, EditError> {
    let input = ImagePage::load(doc, page)?;
    let visible = input.images(doc)?.into_iter().enumerate().filter(|(_, image)| {
        input.streams.get(image.stream).and_then(|stream| stream.entry.as_ref()).is_none_or(|reference| !excluded.contains(&reference))
    });
    Ok(visible.collect())
}

/// Whether an XObject drawn at or after operator `from` of the page's joined operators shows
/// inside `rect` (user space).
pub(crate) fn painted_over(doc: &Document, page: usize, rect: [f64; 4], from: usize) -> Result<bool, EditError> {
    Ok(page_images(doc, page)?.iter().any(|i| i.op >= from && i.visible_rect.and_then(|v| intersection(v, rect)).is_some()))
}

fn transform_image(doc: &mut Document, input: &ImagePage, image: &PageImage, transform: [f64; 6]) -> Result<(), EditError> {
    if !transform.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
        return Err(EditError::Invalid("the image transform must be finite and no larger than 1e12".into()));
    }
    let ImagePage { pieces, ops, .. } = input;
    let target = image.op;
    if !ops.get(target).is_some_and(|op| op.is("Do")) {
        return Err(EditError::Invalid("the image operation could not be located".into()));
    }
    // A private path crop moves with its image regardless of intervening state operators.
    // Shared crops retain the existing fixed-clip behavior, preserving neighbouring paint.
    let hidden = input.first_damage();
    let (start, end, placement) =
        image_scopes(ops, target, "transformed", hidden)?.transform_scope(target).unwrap_or((target, target, Matrix(image.draw_matrix)));
    let inverse = placement.invert().ok_or_else(|| EditError::Invalid("the image has no area".into()))?;
    let local = placement.then(&Matrix(transform)).then(&inverse);
    if !local.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
        return Err(EditError::Invalid("the image transform is too large".into()));
    }

    // Already alone in a `q cm … Q` (its own placement, or the wrapper an earlier edit added):
    // change that `cm` in place. The CTM inside is `local · cm · outer` either way.
    if let Some((at, cm)) = enclosing_transform(ops, start, end, hidden) {
        let folded = local.then(&cm);
        if !folded.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
            return Err(EditError::Invalid("the image transform is too large".into()));
        }
        let changed = crate::text::splice(pieces, ops, |index| {
            if index == at { (vec![Op::new("cm", folded.0.map(Object::Real).to_vec())], false) } else { (Vec::new(), true) }
        });
        return input.write(doc, changed, None);
    }
    let changed = crate::text::splice(pieces, ops, |index| {
        if index == start {
            let mut out = vec![Op::new("q", vec![]), Op::new("cm", local.0.map(Object::Real).to_vec())];
            if start == end {
                out.extend(ops.get(index).cloned());
                out.push(Op::new("Q", vec![]));
                return (out, false);
            }
            (out, true)
        } else if index == end {
            let mut out: Vec<_> = ops.get(index).cloned().into_iter().collect();
            out.push(Op::new("Q", vec![]));
            (out, false)
        } else {
            (Vec::new(), true)
        }
    });
    input.write(doc, changed, None)
}

/// Crop: clip the image's drawing to `keep` (user space). The clip goes just inside the scope
/// that holds the image and its private crop (or a new `q … Q` around the `Do`), written in
/// that scope's coordinates as the box's four corners, so a turned image crops to an upright
/// box too and a later transform of the scope moves the crop with the pixels.
fn crop_image_impl(doc: &mut Document, input: &ImagePage, image: &PageImage, keep: [f64; 4]) -> Result<(), EditError> {
    if image.is_form {
        return Err(EditError::Invalid("cropping grouped Form artwork is not supported".into()));
    }
    let [x, y, xx, yy] = keep;
    if !keep.into_iter().all(bounded_coordinate) {
        return Err(EditError::Invalid("the crop box must be finite and no larger than 1e12".into()));
    }
    let boundary = [x.min(xx), y.min(yy), x.max(xx), y.max(yy)];
    let [left, bottom, right, top] = boundary;
    if right - left < 1e-6 || top - bottom < 1e-6 {
        return Err(EditError::Invalid("the crop box has no area".into()));
    }
    if intersection(image.rect, boundary).is_none() {
        return Err(EditError::Invalid("the crop box does not intersect the image".into()));
    }

    let draw = image.op;
    let ops = &input.ops;
    let target = ops.get(draw).filter(|op| op.is("Do")).ok_or_else(|| EditError::Invalid("the image operation could not be located".into()))?;
    let scope = image_scopes(ops, draw, "cropped", input.first_damage())?;
    let (open, close, matrix) = scope.transform_scope(draw).unwrap_or((draw, draw, Matrix(image.draw_matrix)));
    let to_local = matrix.invert().ok_or_else(|| EditError::Invalid("the image has no area".into()))?;
    let corners = [(left, bottom), (right, bottom), (right, top), (left, top)].map(|(x, y)| to_local.apply(x, y));
    let mut clip = Some(crop_path(corners)?);
    let updated = if open == close {
        crate::text::splice(&input.pieces, ops, |index| {
            let Some(path) = clip.take_if(|_| index == draw) else { return (Vec::new(), true) };
            let mut output = Vec::with_capacity(path.len() + 3);
            output.push(Op::new("q", Vec::new()));
            output.extend(path);
            output.extend([target.clone(), Op::new("Q", Vec::new())]);
            (output, false)
        })
    } else {
        let mut previous = app_crop_ranges(ops, open, draw).into_iter().peekable();
        crate::text::splice(&input.pieces, ops, |index| {
            while previous.peek().is_some_and(|crop| crop.end <= index) {
                previous.next();
            }
            let keep = !previous.peek().is_some_and(|crop| crop.contains(&index));
            let emitted = clip.take_if(|_| index == open + 1).unwrap_or_default();
            (emitted, keep)
        })
    };
    input.write(doc, updated, None)
}

fn bounded_coordinate(value: f64) -> bool {
    value.is_finite() && value.abs() <= 1e12
}

fn crop_path(corners: [(f64, f64); 4]) -> Result<Vec<Op>, EditError> {
    let mut bounds = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for (x, y) in corners {
        if !bounded_coordinate(x) || !bounded_coordinate(y) {
            return Err(EditError::Invalid("the crop box is too large for the image's placement".into()));
        }
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
    }
    let axes_match = |first_horizontal: bool| {
        (0..4).all(|edge| {
            let a = corners[edge];
            let b = corners[(edge + 1) % 4];
            let delta = if (edge % 2 == 0) == first_horizontal { a.1 - b.1 } else { a.0 - b.0 };
            delta.abs() < 1e-4
        })
    };
    let mut path = vec![crop_marker()];
    if axes_match(true) || axes_match(false) {
        let [left, bottom, right, top] = bounds;
        let operands = [left, bottom, right - left, top - bottom].into_iter().map(Object::Real).collect();
        path.push(Op::new("re", operands));
    } else {
        path.extend(
            corners
                .into_iter()
                .enumerate()
                .map(|(corner, (x, y))| Op::new(if corner == 0 { "m" } else { "l" }, vec![Object::Real(x), Object::Real(y)])),
        );
        path.push(Op::new("h", Vec::new()));
    }
    path.extend([Op::new("W", Vec::new()), Op::new("n", Vec::new())]);
    Ok(path)
}

/// The `Do` of each image `indexes` (from [`page_images`]) on `page`, as an index among the
/// page's joined operators: what Copy takes of them.
pub(crate) fn image_ops(doc: &Document, page: usize, indexes: &[usize]) -> Result<Vec<usize>, EditError> {
    let Some(highest) = indexes.iter().copied().max() else { return Ok(Vec::new()) };
    let inventory = page_images(doc, page)?;
    if highest >= inventory.len() {
        return Err(EditError::Invalid("a selected image no longer exists; select the objects again".into()));
    }
    Ok(indexes.iter().map(|&index| inventory[index].op).collect())
}

/// For the `Do` at `index` clipped by a path inside a scope that holds only that image: the
/// scope's range and the `cm` that moves it by `offset`. None when the clip is shared or absent.
fn own_clip_scope(scopes: &ImageScopes, [x, y]: [f64; 2]) -> Result<Option<(usize, usize, Matrix)>, EditError> {
    if !scopes.clipped {
        return Ok(None);
    }
    scopes
        .isolated
        .map(|(open, close, ctm)| {
            let inverse = ctm.invert().ok_or_else(|| EditError::Invalid("a selected image has no area".into()))?;
            let effect = ctm.then(&Matrix::translate(x, y)).then(&inverse);
            effect
                .0
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1e12)
                .then_some((open, close, effect))
                .ok_or_else(|| EditError::Invalid("the image move is too large".into()))
        })
        .transpose()
}

/// Plan all transforms before changing a stream; indexes refer to the original inventory.
/// Splice only the chosen Do operators and preserve all other bytes and stream dictionaries.
pub(crate) fn translate_images(doc: &mut Document, page: usize, indexes: &[usize], offset: [f64; 2]) -> Result<(), EditError> {
    if indexes.is_empty() {
        return Ok(());
    }
    let input = ImagePage::load(doc, page)?;
    let images = input.images(doc)?;
    let ImagePage { pieces, ops, .. } = &input;
    let mut plans = std::collections::BTreeMap::new();
    for index in indexes {
        let image = images.get(*index).ok_or_else(|| EditError::Invalid("a selected image no longer exists".into()))?;
        let placement = Matrix(image.draw_matrix);
        let inverse = placement.invert().ok_or_else(|| EditError::Invalid("a selected image has no area".into()))?;
        let [a, b, c, d, _, _] = inverse.0;
        let movement = Matrix([1.0, 0.0, 0.0, 1.0, a * offset[0] + c * offset[1], b * offset[0] + d * offset[1]]);
        if !movement.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
            return Err(EditError::Invalid("the image move is too large".into()));
        }
        plans.insert(image.op, (movement, placement, offset));
    }
    let hidden = input.first_damage();
    let mut inside_text = false;
    for (index, op) in ops.iter().enumerate() {
        if op.is("BT") {
            inside_text = true;
        } else if op.is("ET") {
            inside_text = false;
        } else if inside_text && plans.contains_key(&index) {
            return Err(EditError::Invalid("an image inside a text object cannot be moved in a group".into()));
        }
    }
    let scope_index = scan_image_scopes(ops, |index| plans.contains_key(&index), "moved", hidden);
    // Images alone in their own `q re W n cm Do Q` take the clip with them.
    let mut clips = std::collections::BTreeMap::new();
    let mut crop_starts = std::collections::BTreeMap::new();
    let mut crop_ends = std::collections::BTreeSet::new();
    let mut folds = std::collections::BTreeMap::new();
    for image in images.iter().filter(|image| image.has_editor_crop()) {
        let Some(&(_, _, offset)) = plans.get(&image.op) else { continue };
        let scope = match &scope_index {
            Ok(index) => index.get(&image.op),
            Err(_) => return image_scopes(ops, image.op, "moved", hidden).map(|_| ()),
        };
        let Some((start, end, placement)) = scope.and_then(|scope| scope.transform_scope(image.op)) else {
            return Err(EditError::Invalid("the image crop cannot be moved independently".into()));
        };
        let inverse = placement.invert().ok_or_else(|| EditError::Invalid("a selected image has no area".into()))?;
        let local = placement.then(&Matrix::translate(offset[0], offset[1])).then(&inverse);
        if !local.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
            return Err(EditError::Invalid("the image move is too large".into()));
        }
        let leading_transform = || {
            let at = start.checked_add(1)?;
            if start >= end || !ops.get(start)?.is("q") || !ops.get(at)?.is("cm") {
                return None;
            }
            ops.get(at)?.nums::<6>().map(|m| (at, Matrix(m)))
        };
        // An enclosing cm is before the captured placement; an inside-scope cm is after it.
        // Their multiplication orders differ when that cm scales or shears a translation.
        let folded = enclosing_transform(ops, start, end, hidden)
            .map(|(at, cm)| (at, local.then(&cm)))
            .or_else(|| leading_transform().map(|(at, cm)| (at, cm.then(&local))));
        if let Some((at, folded)) = folded {
            if !folded.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
                return Err(EditError::Invalid("the image move is too large".into()));
            }
            folds.insert(at, folded);
        } else {
            crop_starts.insert(start, local);
            crop_ends.insert(end);
        }
        plans.remove(&image.op);
    }
    for index in 0..ops.len() {
        let Some(&(_, placement, offset)) = plans.get(&index) else { continue };
        let Some((at, cm)) = exclusive_clip(ops, index) else { continue };
        let translation = Matrix([1.0, 0.0, 0.0, 1.0, offset[0], offset[1]]);
        let Some(c) = clip_matrix(placement, cm, translation).filter(|c| c.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12)) else {
            return Err(EditError::Invalid("the image move is too large".into()));
        };
        plans.remove(&index);
        // A `cm` an earlier move put before the clip takes this move too: `c · prev` is the
        // same CTM as `prev` followed by another `cm c`, without one more operator per move.
        let folded = at
            .checked_sub(1)
            .and_then(|i| Some((i, c.then(&Matrix(ops.get(i).filter(|op| op.is("cm"))?.nums::<6>()?)))))
            .filter(|(_, m)| m.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12));
        match folded {
            Some((i, m)) => clips.insert(i, (m, false)),
            None => clips.insert(at, (c, true)),
        };
    }
    // A clip drawn inside a scope that holds only this image (`q re W n cm q gs Do Q Q`) belongs
    // to it too: the scope moves, not the `Do` alone.
    for index in plans.keys().copied().collect::<Vec<_>>() {
        let Some(&(_, _, offset)) = plans.get(&index) else { continue };
        let Some(scope) = scope_index.as_ref().ok().and_then(|scopes| scopes.get(&index)) else { continue };
        let Some((start, end, local)) = own_clip_scope(scope, offset)? else { continue };
        crop_starts.insert(start, local);
        crop_ends.insert(end);
        plans.remove(&index);
    }
    // An image already alone in `q cm Do Q` moves by changing that `cm`, not by nesting another.
    for index in 0..ops.len() {
        let Some(&(movement, _, _)) = plans.get(&index) else { continue };
        let Some((at, cm)) = enclosing_transform(ops, index, index, hidden) else { continue };
        let folded = movement.then(&cm);
        if !folded.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12) {
            return Err(EditError::Invalid("the image move is too large".into()));
        }
        plans.remove(&index);
        folds.insert(at, folded);
    }
    if plans.keys().any(|index| !ops.get(*index).is_some_and(|op| op.is("Do"))) {
        return Err(EditError::Invalid("a selected image operation is missing".into()));
    }
    let data = crate::text::splice(pieces, ops, |index| {
        if let Some(matrix) = crop_starts.remove(&index) {
            return (vec![Op::new("q", vec![]), Op::new("cm", matrix.0.map(Object::Real).to_vec())], true);
        }
        if crop_ends.remove(&index) {
            let mut out: Vec<_> = ops.get(index).cloned().into_iter().collect();
            out.push(Op::new("Q", vec![]));
            return (out, false);
        }
        if let Some((c, keep)) = clips.remove(&index) {
            return (vec![Op::new("cm", c.0.map(Object::Real).to_vec())], keep);
        }
        if let Some(m) = folds.remove(&index) {
            return (vec![Op::new("cm", m.0.map(Object::Real).to_vec())], false);
        }
        let Some((matrix, _, _)) = plans.remove(&index) else { return (Vec::new(), true) };
        let original = ops.get(index).cloned().into_iter();
        // Local translations can be tiny under a large CTM. Preserve their precision
        // rather than rounding them to zero or amplifying an error on the page.
        let mut out = vec![Op::new("q", vec![]), Op::new("cm", matrix.0.map(Object::Real).to_vec())];
        out.extend(original);
        out.push(Op::new("Q", vec![]));
        (out, false)
    });
    input.write(doc, data, None)
}

#[cfg(test)]
mod allocation_tests {
    use super::*;

    #[test]
    fn saved_drawing_states_share_large_operand_storage() {
        let mut tracker = DrawingStateTracker::default();
        let parsed = parse(b"[1 2 3 4 5 6 7 8] 0 d /Pattern cs 1 2 3 4 5 6 /P scn q q q");
        for op in &parsed.ops {
            tracker.step(op).unwrap();
        }
        for state in &tracker.stack {
            let dash = state.params[4].as_ref().unwrap();
            let current_dash = tracker.current.params[4].as_ref().unwrap();
            assert!(std::ptr::eq(dash.operands.as_ptr(), current_dash.operands.as_ptr()), "q must share the dash operands instead of cloning them");
            let color = state.non_stroking_color.as_ref().unwrap().last().unwrap();
            let current_color = tracker.current.non_stroking_color.as_ref().unwrap().last().unwrap();
            assert!(std::ptr::eq(color.operands.as_ptr(), current_color.operands.as_ptr()), "q must share scn operands instead of cloning them");
        }
        let saved = tracker.current.clone();
        for op in &parse(b"[9 10] 0 d 4 5 6 /Other scn Q").ops {
            tracker.step(op).unwrap();
        }
        assert_eq!(tracker.current, saved, "changing shared operands must preserve the saved state");
    }

    #[test]
    fn review_soft_mask_identity_includes_establishment_matrix() {
        let doc = Document::new_empty();
        let mask = Dict::from_iter([(b"S".to_vec(), Object::name("Alpha")), (b"G".to_vec(), Object::Ref(ObjRef::new(8, 0)))]);
        let definition = Dict::from_iter([(b"SMask".to_vec(), Object::Dict(mask))]);
        let states = Dict::from_iter([(b"A".to_vec(), Object::Dict(definition))]);
        let mut tracker = ExtendedGStateTracker::default();
        let op = Op::new("gs", vec![Object::name("A")]);
        tracker.step(&op, &states, &doc, Matrix::IDENTITY).unwrap();
        let before = tracker.current_state.clone();
        tracker.step(&op, &states, &doc, Matrix::translate(50.0, 0.0)).unwrap();
        assert!(before.visually_differs(&tracker.current_state), "the same mask established under a different CTM is a different effective mask");
    }

    #[test]
    fn arrange_paint_flags_counts_a_form_drawn_in_invisible_text_mode() {
        // `Tr 3` hides text, not the paths and images a Form draws.
        let ops =
            vec![Op::new("Do", vec![Object::name("Target")]), Op::new("Tr", vec![Object::Real(3.0)]), Op::new("Do", vec![Object::name("Form")])];
        assert_eq!(arrange_paint_flags(&ops, 0, &(0..ops.len())), (true, false, true));
    }
}
