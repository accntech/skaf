//! Edit a PDF ▸ Copy, Cut and Paste of objects selected together (#5989): paragraphs, images,
//! Form artwork and added content, pasted as page content that draws the same.
//!
//! A copy is a content stream of its own that draws the objects and nothing else, in the page's
//! user space, with the resources it names. It replays every state operator of the page up to
//! the last object (transformations, clips, colours, ExtGStates, text state), so each object is
//! drawn in the state it had, and leaves out what paints anything else: other text, images,
//! shadings and paths (a path that clips is kept, without its paint). Each copied text-showing
//! operator is placed by its own text matrix, which is where its glyphs start, so the text
//! positioning between operators is left out. Marked content is left out too: a paste is
//! untagged and in no layer.
//!
//! A paste draws that stream on top of the page through Ungroup's merge ([`ungroup_ops`]): the
//! copy is read as Form artwork whose resources join the page's under names that don't clash,
//! moved by the offset, with the patterns it paints moved along. Its resources must already be
//! the target document's: the engine copies them over first when the copy came from another
//! document.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use craft_pdf::cos::content::{Matrix, Op, serialize_ops};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use super::{EditableObject, MAX_COORDINATE, MAX_MOVE_OBJECTS, ObjectKind, ObjectTarget, editable_objects, valid_rect};
use crate::EditError;
use crate::ungroup::{CATEGORIES, DEFAULT_SPACES, MAX_FORM_BYTES, Ungrouped, page_blend_space, resource_operand, ungroup_ops};

/// How deep the copied graphics state may nest (`q`), as the page's own may.
const MAX_NESTING: usize = 1024;

/// Objects copied from one page: what [`paste_objects`] draws again.
#[derive(Clone, Debug, PartialEq)]
pub struct CopiedObjects {
    /// A content stream that draws the objects alone, in the source page's user space: its `q`
    /// and `Q` balance and its text objects close.
    pub content: Vec<u8>,
    /// The resources `content` names, as the source page has them: references are into the
    /// document the copy came from.
    pub resources: Dict,
    /// The union of the objects' boxes (user space of the source page).
    pub rect: [f64; 4],
    /// The objects as [`editable_objects`] listed them, in inventory order.
    pub objects: Vec<EditableObject>,
}

impl CopiedObjects {
    /// The text of the copied paragraphs and text boxes, one per line: what the system clipboard
    /// gets for other applications.
    pub fn text(&self) -> String {
        self.objects.iter().filter_map(|o| o.text.as_deref()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

/// Copy `targets` (references from one [`editable_objects`] inventory of `page`). The document
/// is not changed.
pub fn copy_objects(doc: &Document, page: usize, targets: &[ObjectTarget]) -> Result<CopiedObjects, EditError> {
    if targets.is_empty() || targets.len() > MAX_MOVE_OBJECTS {
        return Err(EditError::Invalid("select between 1 and 1000 objects to copy".into()));
    }
    let source = super::PageObjects::read(doc, page, super::ReadFor::Copy)?;
    let mut inventory: BTreeMap<_, _> = source.inventory(doc, page)?.into_iter().map(|o| (o.target, o)).collect();
    let mut objects = Vec::with_capacity(targets.len());
    for target in targets.iter().collect::<BTreeSet<_>>() {
        objects
            .push(inventory.remove(target).ok_or_else(|| EditError::Invalid("a selected object no longer exists; select the objects again".into()))?);
    }
    if objects.len() != targets.len() {
        return Err(EditError::Invalid("an object was selected more than once".into()));
    }
    let indexes = |kind| objects.iter().filter(|o| o.target.kind == kind).map(|o| o.target.index).collect::<Vec<_>>();
    let streams = &source.streams;
    let pieces = &source.content;
    let ops = &pieces.parse().ops;
    let mut keep = crate::text::paragraph_ops(doc, page, &indexes(ObjectKind::Text), false)?;
    keep.extend(crate::images::image_ops(doc, page, &indexes(ObjectKind::Image))?);
    // Added content owns its stream: everything that stream paints is the item.
    let added = &source.added;
    let owned = indexes(ObjectKind::Added)
        .into_iter()
        .map(|i| {
            added.get(i).map(|a| a.obj).ok_or_else(|| EditError::Invalid("a selected added item no longer exists; select the objects again".into()))
        })
        .collect::<Result<BTreeSet<ObjRef>, _>>()?;
    if !owned.is_empty() {
        for (i, op) in ops.iter().enumerate() {
            let stream = streams.get(pieces.pieces_of(op).0).and_then(|s| s.entry.as_ref());
            if paints(op) && stream.is_some_and(|r| owned.contains(&r)) {
                keep.insert(i);
            }
        }
    }
    let res = source.page.dict.get(b"Resources").map(|r| doc.resolve(r)).and_then(|r| r.as_dict().cloned()).unwrap_or_default();
    let shows = crate::text::show_starts(doc, ops, &res)?;
    let drawn = replay(ops, &keep, &shows)?;
    let rect = objects.iter().map(|o| o.rect).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]).unwrap_or_default();
    Ok(CopiedObjects { resources: used_resources(doc, &res, &drawn), content: serialize_ops(&drawn), rect, objects })
}

/// Split a preview snapshot into the paper and the selected image placements. The
/// images must come from this page and revision. Shared XObjects stay available to
/// other placements, even when two images use the same underlying pixel data.
pub fn image_drag_layers(mut paper: Document, page: usize, images: &[crate::PageImage]) -> Result<(Document, Document), EditError> {
    if images.is_empty() || images.len() > MAX_MOVE_OBJECTS {
        return Err(EditError::Invalid("select between 1 and 1000 images to move".into()));
    }
    let leaf = crate::images::page_of(&paper, page)?;
    let mut overlay = paper.clone();
    let entries = crate::contents(&mut paper, &leaf)?;
    let owned: BTreeSet<_> = crate::added::added_at(&paper, page, &leaf)
        .into_iter()
        .filter(|item| matches!(item.content, crate::Content::Image(_)))
        .map(|item| item.obj)
        .collect();
    let selected: BTreeSet<_> = images.iter().map(|image| image.stream).collect();
    let (background, foreground) =
        if selected.len() == images.len() && selected.iter().all(|&i| entries.get(i).and_then(Object::as_ref).is_some_and(|r| owned.contains(&r))) {
            // Each inserted image or QR owns a self-contained stream. Keep the rest of
            // the page compressed, especially on covers with thousands of vector paths.
            let mut kept = Vec::new();
            let mut lifted = Vec::new();
            for (i, entry) in entries.into_iter().enumerate() {
                if selected.contains(&i) {
                    lifted.push(entry);
                } else {
                    kept.push(entry);
                }
            }
            (Object::Array(kept), Object::Array(lifted))
        } else {
            // An existing PDF can put several placements and unrelated artwork in a
            // single stream. Remove just the chosen Do operators from the paper.
            let streams = crate::text::content_streams(&paper, &leaf.dict)?;
            let pieces = crate::text::joined(&streams);
            let ops = pieces.parse().ops;
            let keep: BTreeSet<_> = images.iter().map(crate::PageImage::paint_order).collect();
            if keep.len() != images.len() || keep.iter().any(|&i| !ops.get(i).is_some_and(|op| op.is("Do"))) {
                return Err(EditError::Invalid("the selected images have changed".into()));
            }
            let lifted = replay(&ops, &keep, &HashMap::new())?;
            let changed = pieces.splice(keep.iter().map(|&i| (ops[i].span.clone(), vec![b' '])));
            let background = crate::text::rewritten_contents(&mut paper, &streams, changed)?;
            let stream = Stream::flate(Dict::new(), &serialize_ops(&lifted));
            (background, Object::Ref(overlay.add(Object::Stream(stream))))
        };
    paper.update_dict(leaf.obj, |dict| {
        dict.set(b"Contents".to_vec(), background);
    })?;
    overlay.update_dict(leaf.obj, |dict| {
        dict.set(b"Contents".to_vec(), foreground);
        dict.remove(b"Annots");
    })?;
    Ok((paper, overlay))
}

/// Whether `op` paints (rather than sets state or builds a path).
fn paints(op: &Op) -> bool {
    matches!(op.op.as_slice(), b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"Tj" | b"TJ" | b"'" | b"\"" | b"Do" | b"sh" | b"BI")
}

/// The page's operators up to the last of `keep`, painting only `keep` (see the module docs).
/// `shows`: where each text-showing operator starts ([`crate::text::show_starts`]).
fn replay(ops: &[Op], keep: &BTreeSet<usize>, shows: &HashMap<usize, (Matrix, i64)>) -> Result<Vec<Op>, EditError> {
    let stop = *keep.last().ok_or_else(|| EditError::Invalid("the selected objects draw nothing to copy".into()))?;
    let mut state = CopyDrawing::default();
    let mut chosen = keep.iter().copied().peekable();
    for (index, operator) in ops.iter().enumerate().take(stop.saturating_add(1)) {
        let selected = chosen.next_if_eq(&index).is_some();
        state.push(index, operator, selected, shows)?;
    }
    Ok(state.finish())
}

#[derive(Default)]
struct CopyDrawing<'a> {
    output: Vec<Op>,
    pending_path: Vec<&'a Op>,
    clips: bool,
    saves: usize,
    text: bool,
}

impl<'a> CopyDrawing<'a> {
    fn push(&mut self, index: usize, operator: &'a Op, selected: bool, shows: &HashMap<usize, (Matrix, i64)>) -> Result<(), EditError> {
        match operator.op.as_slice() {
            b"q" => {
                if self.saves >= MAX_NESTING {
                    return Err(EditError::Invalid("the page graphics state is nested too deeply".into()));
                }
                self.saves += 1;
                self.output.push(operator.clone());
            }
            b"Q" => {
                if let Some(remaining) = self.saves.checked_sub(1) {
                    self.saves = remaining;
                    self.output.push(operator.clone());
                }
            }
            b"BT" | b"ET" => {
                let start = operator.is("BT");
                if self.text != start {
                    self.text = start;
                    self.output.push(operator.clone());
                }
            }
            b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" => self.pending_path.push(operator),
            b"W" | b"W*" => {
                self.clips = true;
                self.pending_path.push(operator);
            }
            b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                if selected || self.clips {
                    self.output.extend(self.pending_path.drain(..).cloned());
                    self.output.push(if selected { operator.clone() } else { Op::new("n", Vec::new()) });
                }
                self.pending_path.clear();
                self.clips = false;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => self.show(operator, selected, shows.get(&index))?,
            b"TD" => {
                if let Some([_, y]) = operator.nums::<2>() {
                    self.output.push(Op::new("TL", vec![Object::Real(-y)]));
                }
            }
            b"Td" | b"Tm" | b"T*" | b"BDC" | b"BMC" | b"EMC" | b"MP" | b"DP" => {}
            b"Do" | b"sh" | b"BI" if !selected => {}
            _ => self.output.push(operator.clone()),
        }
        Ok(())
    }

    fn show(&mut self, original: &Op, selected: bool, state: Option<&(Matrix, i64)>) -> Result<(), EditError> {
        if original.is("\"") {
            for (key, value) in ["Tw", "Tc"].into_iter().zip(&original.operands) {
                if value.as_f64().is_some() {
                    self.output.push(Op::new(key, vec![value.clone()]));
                }
            }
        }
        if let Some(&(matrix, render_mode)) = state {
            if selected {
                self.output.push(Op::new("Tm", matrix.0.map(Object::Real).to_vec()));
                let draw = if original.is("TJ") { original.clone() } else { Op::new("Tj", original.operands.last().cloned().into_iter().collect()) };
                self.output.push(draw);
            } else if render_mode >= 4 {
                return Err(EditError::Invalid("text used as a clipping path is drawn before the selected objects, so they can't be copied".into()));
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Vec<Op> {
        if self.text {
            self.output.push(Op::new("ET", Vec::new()));
        }
        self.output.extend((0..self.saves).map(|_| Op::new("Q", Vec::new())));
        self.output
    }
}

/// The entries of the page's resources `res` that `ops` name, and the default colour spaces,
/// which remap the device colours they paint (ISO 32000-2 §8.6.5.6).
fn used_resources(doc: &Document, resources: &Dict, ops: &[Op]) -> Dict {
    let mut names: HashMap<&[u8], std::collections::HashSet<&[u8]>> = HashMap::new();
    for operator in ops {
        if let Ok(Some((category, position))) = resource_operand(operator)
            && let Some(name) = operator.name(position)
        {
            names.entry(category).or_default().insert(name);
        }
    }
    names.entry(b"ColorSpace").or_default().extend(DEFAULT_SPACES.iter().copied());

    let mut filtered = Dict::new();
    for category in CATEGORIES {
        let Some(selected) = names.get(category) else { continue };
        let Some(raw) = resources.get(category) else { continue };
        let resolved = raw.as_ref().map(|_| doc.resolve(raw));
        let Some(original) = resolved.as_deref().unwrap_or(raw).as_dict() else { continue };
        let retained =
            original.iter().filter(|(key, _)| selected.contains(key.as_slice())).map(|(key, value)| (key.clone(), value.clone())).collect::<Dict>();
        if !retained.is_empty() {
            filtered.set(category.to_vec(), Object::Dict(retained));
        }
    }
    filtered
}

/// Paste `copied` on top of `page`, moved by `offset` (user space), as one change: its content
/// and the page's resources merged with its own. Its resources must be this document's.
pub fn paste_objects(doc: &mut Document, page: usize, copied: &CopiedObjects, offset: [f64; 2]) -> Result<(), EditError> {
    if offset.iter().any(|value| !(-MAX_COORDINATE..=MAX_COORDINATE).contains(value)) || !valid_rect(super::shift_rect(copied.rect, offset)) {
        return Err(EditError::Invalid("the paste position is out of range".into()));
    }
    let page_index = page;
    let page = baya_pdf_model::pages(doc).into_iter().nth(page_index).ok_or(EditError::NoSuchPage(page_index))?;
    crate::check_on_top(doc, &page)?;

    let mut resources = resolved_dict(doc, &page.dict, b"Resources");
    let mut xobjects = resolved_dict(doc, &resources, b"XObject");
    let name = (1..=xobjects.len().saturating_add(1))
        .map(|index| format!("PCPaste{index}").into_bytes())
        .find(|key| !xobjects.contains(key))
        .ok_or_else(|| EditError::Invalid("the page has too many resources".into()))?;
    let shift = Matrix::translate(offset[0], offset[1]);
    xobjects.set(name.clone(), inline_copy(copied, shift));
    resources.set(b"XObject".to_vec(), Object::Dict(xobjects));

    let blend = page_blend_space(doc, &page.dict);
    let operator = Op::new("Do", vec![Object::Name(name.clone())]);
    let mut budget = craft_pdf::cos::DecodeBudget::new(MAX_FORM_BYTES, 0);
    let Ungrouped { ops, resources: merged, patterns, .. } = ungroup_ops(doc, &resources, &[operator], 0, blend.as_ref(), shift, &mut budget)
        .map_err(|failure| match failure.error {
            EditError::Invalid(reason) => {
                EditError::Invalid(reason.replacen("this artwork can't be ungrouped", "the copied objects can't be pasted here", 1))
            }
            other => other,
        })?;

    let mut updated = doc.clone();
    let mut resources = merged;
    if let Some(group) = resources.get_mut(b"XObject")
        && let Object::Dict(group) = group
    {
        group.remove(&name);
    }
    if !patterns.is_empty() {
        let mut installed = resolved_dict(&updated, &resources, b"Pattern");
        for (key, value) in patterns {
            installed.set(key, Object::Ref(updated.add(value)));
        }
        resources.set(b"Pattern".to_vec(), Object::Dict(installed));
    }
    updated.update_dict(page.obj, |dict| dict.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    crate::place_tagged(&mut updated, &page, "Pasted", serialize_ops(&ops), false)?;
    editable_objects(&updated, page_index)?;
    *doc = updated;
    Ok(())
}

fn resolved_dict(doc: &Document, dict: &Dict, key: &[u8]) -> Dict {
    let Some(raw) = dict.get(key) else { return Dict::new() };
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    resolved.as_deref().unwrap_or(raw).as_dict().cloned().unwrap_or_default()
}

fn inline_copy(copied: &CopiedObjects, offset: Matrix) -> Object {
    // The broad form box keeps strokes and glyph overhangs from being cut at object edges.
    let mut form = Dict::new();
    form.set(b"Type".to_vec(), Object::name("XObject"));
    form.set(b"Subtype".to_vec(), Object::name("Form"));
    form.set(b"BBox".to_vec(), Object::Array([-MAX_COORDINATE, -MAX_COORDINATE, MAX_COORDINATE, MAX_COORDINATE].map(Object::Real).to_vec()));
    form.set(b"Matrix".to_vec(), Object::Array(offset.0.map(Object::Real).to_vec()));
    form.set(b"Resources".to_vec(), Object::Dict(copied.resources.clone()));
    Object::Stream(Stream::from_raw(form, copied.content.clone()))
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;
