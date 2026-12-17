//! Mixed-object inventory and atomic translation in Edit a PDF. Source indexes are resolved
//! together before mutation. Added content appears once, not again as a paragraph/image.

use craft_pdf::cos::content::{Matrix, Op, Pieces};
use craft_pdf::cos::{DecodeBudget, Dict, Document, Object};

use crate::text::ContentStream;
use crate::{Content, EditError};

mod clip;
pub use clip::{CopiedObjects, copy_objects, image_drag_layers, paste_objects};

/// Private marked-content point shared by paragraph writing and object placement.
pub const TEXT_FRAME_NAME: &str = "BayaPDFText";

pub const MAX_MOVE_OBJECTS: usize = 1_000;
const MAX_PAGE_OBJECTS: usize = 10_000;
const MAX_COORDINATE: f64 = 1e9;
const MAX_GROUP_OPERATORS: usize = 100_000;
// Placement edits scan operators one at a time and retain only the added items' matrix spans.
const MAX_PLACEMENT_OPERATORS: usize = 1_000_000;
const MAX_CONTENT_BYTES: usize = 128 * 1024 * 1024;

/// The source inventory of an editable item. Indexes are zero-based within that inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectKind {
    Added,
    Text,
    Image,
}

impl ObjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Text => "text",
            Self::Image => "image",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectTarget {
    pub kind: ObjectKind,
    pub index: usize,
}

/// An item recognised by Edit a PDF. Geometry is in the page's user space; a Form is one
/// grouped artwork item. Its nested content is kept intact, not selected again separately.
#[derive(Clone, Debug, PartialEq)]
pub struct EditableObject {
    pub target: ObjectTarget,
    pub rect: [f64; 4],
    pub content_type: &'static str,
    pub text: Option<String>,
}

fn valid_rect([left, bottom, right, top]: [f64; 4]) -> bool {
    left < right && bottom < top && [left, bottom, right, top].into_iter().all(|coordinate| (-MAX_COORDINATE..=MAX_COORDINATE).contains(&coordinate))
}

pub fn editable_objects(doc: &Document, page: usize) -> Result<Vec<EditableObject>, EditError> {
    let source = PageObjects::read(doc, page, ReadFor::Inventory)?;
    source.inventory(doc, page)
}

fn too_many_objects() -> EditError {
    EditError::Invalid("this page has too many objects to select together".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadFor {
    Inventory,
    Copy,
    MoveAdded,
}

struct PageObjects {
    page: baya_pdf_model::Page,
    streams: Vec<ContentStream>,
    added: Vec<crate::Added>,
    content: Pieces,
}

impl PageObjects {
    fn read(doc: &Document, index: usize, purpose: ReadFor) -> Result<Self, EditError> {
        let page = baya_pdf_model::pages(doc).into_iter().nth(index).ok_or(EditError::NoSuchPage(index))?;
        let limit = if purpose == ReadFor::MoveAdded { MAX_PLACEMENT_OPERATORS } else { MAX_GROUP_OPERATORS };
        let streams = read_streams(doc, &page, limit)?;
        let added = crate::added::added_at(doc, index, &page);
        if added.len() > MAX_PAGE_OBJECTS {
            return Err(too_many_objects());
        }
        let content = if purpose == ReadFor::Copy || !added.is_empty() { crate::text::joined(&streams) } else { Pieces::default() };
        Ok(Self { page, streams, added, content })
    }

    fn inventory(&self, doc: &Document, page: usize) -> Result<Vec<EditableObject>, EditError> {
        let geometry = self.placements(doc)?;
        let excluded = self.added.iter().map(|item| item.obj).collect();
        let mut inventory = Vec::new();
        for (index, (item, shape)) in self.added.iter().zip(geometry).enumerate() {
            let (content_type, text) = match &item.content {
                Content::Text(text) => ("text", Some(text.text.clone())),
                Content::Image(_) => ("image", None),
            };
            inventory.push(EditableObject { target: ObjectTarget { kind: ObjectKind::Added, index }, rect: shape.rect, content_type, text });
        }
        inventory.extend(crate::text::selectable_blocks(doc, page, &excluded)?.into_iter().map(|(index, block)| EditableObject {
            target: ObjectTarget { kind: ObjectKind::Text, index },
            rect: block.rect,
            content_type: "text",
            text: Some(block.text),
        }));
        inventory.extend(crate::images::selectable_images(doc, page, &excluded)?.into_iter().filter_map(|(index, image)| {
            Some(EditableObject {
                target: ObjectTarget { kind: ObjectKind::Image, index },
                rect: image.visible_rect?,
                content_type: if image.is_form { "form" } else { "image" },
                text: None,
            })
        }));
        if inventory.len() > MAX_PAGE_OBJECTS {
            return Err(too_many_objects());
        }
        if inventory.iter().any(|item| !valid_rect(item.rect)) {
            return Err(EditError::Invalid("an object has invalid geometry".into()));
        }
        Ok(inventory)
    }

    fn placements(&self, doc: &Document) -> Result<Vec<AddedGeometry>, EditError> {
        if self.added.is_empty() {
            return Ok(Vec::new());
        }
        let owned: std::collections::HashSet<_> = self.added.iter().map(|item| item.obj).collect();
        let mut opens = vec![None; self.streams.len()];
        let mut placements = Vec::with_capacity(self.added.len());
        let mut graphics = Matrix::IDENTITY;
        let mut stack = Vec::new();
        for (index, op) in craft_pdf::cos::content::ops(self.content.data()).enumerate() {
            if index >= MAX_PLACEMENT_OPERATORS {
                return Err(EditError::Invalid("this page has too many content operations to locate added items".into()));
            }
            let (stream, end) = self.content.pieces_of(&op);
            let tagged = self.streams.get(stream).and_then(|item| item.entry.as_ref()).filter(|object| owned.contains(object));
            if let Some(reference) = tagged {
                match opens[stream] {
                    None if stream == end && op.is("q") => opens[stream] = Some((index, graphics)),
                    None => return Err(EditError::Invalid("an added item has an unsupported placement".into())),
                    Some((first, outside))
                        if first + 1 == index && stream == end && op.is("DP") && op.name(0) == Some(TEXT_FRAME_NAME.as_bytes()) =>
                    {
                        opens[stream] = Some((index, outside));
                    }
                    Some((first, outside)) if first + 1 == index => {
                        if stream != end || !op.is("cm") {
                            return Err(EditError::Invalid("an added item has an unsupported placement".into()));
                        }
                        placements.push(AddedGeometry::read(doc, reference, stream, outside, &op)?);
                    }
                    Some(_) => {}
                }
            }
            match op.op.as_slice() {
                b"q" if stack.len() >= 1024 => return Err(EditError::Invalid("the page graphics state is nested too deeply".into())),
                b"q" => stack.push(graphics),
                b"Q" => graphics = stack.pop().unwrap_or(graphics),
                b"cm" => {
                    if let Some(transform) = op.nums::<6>() {
                        graphics = Matrix(transform).then(&graphics);
                    }
                }
                _ => {}
            }
        }
        if placements.len() != self.added.len() {
            return Err(EditError::Invalid("an added item has no placement".into()));
        }
        Ok(placements)
    }
}

/// Move selected mixed objects by a user-space vector as one atomic operation.
pub fn move_objects(doc: &mut Document, page: usize, targets: &[ObjectTarget], offset: [f64; 2]) -> Result<(), EditError> {
    if targets.is_empty() || targets.len() > MAX_MOVE_OBJECTS {
        return Err(EditError::Invalid("select between 1 and 1000 objects to move".into()));
    }
    if offset == [0.0; 2] || offset.iter().any(|coordinate| !(-MAX_COORDINATE..=MAX_COORDINATE).contains(coordinate)) {
        return Err(EditError::Invalid("the move must be finite and non-zero".into()));
    }

    let inventory: std::collections::HashMap<_, _> = editable_objects(doc, page)?.into_iter().map(|object| (object.target, object.rect)).collect();
    let mut selected = std::collections::HashSet::new();
    let [mut added, mut text, mut images] = std::array::from_fn(|_| Vec::new());
    for &target in targets {
        if !selected.insert(target) {
            return Err(EditError::Invalid("an object was selected more than once".into()));
        }
        let original =
            inventory.get(&target).ok_or_else(|| EditError::Invalid("a selected object no longer exists; select the objects again".into()))?;
        if !valid_rect(shift_rect(*original, offset)) {
            return Err(EditError::Invalid("the object move is too large".into()));
        }
        match target.kind {
            ObjectKind::Added => added.push(target.index),
            ObjectKind::Text => text.push(target.index),
            ObjectKind::Image => images.push(target.index),
        }
    }

    let mut updated = doc.clone();
    crate::text::translate_blocks(&mut updated, page, &text, offset)?;
    crate::images::translate_images(&mut updated, page, &images, offset)?;
    translate_added(&mut updated, page, &added, offset)?;
    editable_objects(&updated, page)?;
    *doc = updated;
    Ok(())
}

/// Translate items named by the text and image canvas inventories. The caller owns the working copy.
pub fn move_canvas_content(doc: &mut Document, page: usize, text: &[usize], images: &[usize], offset: [f64; 2]) -> Result<(), EditError> {
    if text.is_empty() && images.is_empty() {
        return Ok(());
    }
    let leaf = baya_pdf_model::page_at(doc, page).ok_or(EditError::NoSuchPage(page))?;
    let added = crate::added::added_at(doc, page, &leaf);
    if added.is_empty() {
        crate::text::translate_blocks(doc, page, text, offset)?;
        return crate::images::translate_images(doc, page, images, offset);
    }
    let streams = crate::text::content_streams(doc, &leaf.dict)?;
    let owner = |stream: usize| {
        let reference = streams.get(stream)?.entry.as_ref()?;
        added.iter().position(|item| item.obj == reference)
    };
    let mut added_targets = std::collections::BTreeSet::new();
    let mut native_text = Vec::new();
    let mut native_images = Vec::new();
    if !text.is_empty() {
        let blocks = crate::text_blocks(doc, page)?;
        let lines = crate::text_lines(doc, page)?;
        let owners: Vec<Vec<_>> = blocks
            .iter()
            .map(|block| block.lines.iter().filter_map(|&line| lines.get(line)).map(|line| owner(line.first_paint_pos().0)).collect())
            .collect();
        let unavailable = || EditError::Invalid("a selected paragraph no longer exists".into());
        let shared = || EditError::Invalid("Select the entire added text box to move it.".into());
        for &index in text {
            let source = owners.get(index).ok_or_else(unavailable)?;
            if let Some(&item) = source.iter().flatten().next() {
                if source.iter().any(|&other| other != Some(item)) {
                    return Err(shared());
                }
                added_targets.insert(item);
            } else {
                native_text.push(index);
            }
        }
        if owners.iter().enumerate().any(|(i, source)| !text.contains(&i) && source.iter().flatten().any(|item| added_targets.contains(item))) {
            return Err(shared());
        }
    }
    if !images.is_empty() {
        let page_images = crate::page_images(doc, page)?;
        for &index in images {
            let image = page_images.get(index).ok_or_else(|| EditError::Invalid("a selected image no longer exists".into()))?;
            if let Some(item) = owner(image.stream) {
                added_targets.insert(item);
            } else {
                native_images.push(index);
            }
        }
    }
    crate::text::translate_blocks(doc, page, &native_text, offset)?;
    crate::images::translate_images(doc, page, &native_images, offset)?;
    translate_added(doc, page, &added_targets.into_iter().collect::<Vec<_>>(), offset)
}

fn shift_rect([left, bottom, right, top]: [f64; 4], [dx, dy]: [f64; 2]) -> [f64; 4] {
    [left + dx, bottom + dy, right + dx, top + dy]
}

struct AddedGeometry {
    rect: [f64; 4],
    local_rect: [f64; 4],
    origin: Matrix,
    outside: Matrix,
    current: Matrix,
    stream: usize,
    span: std::ops::Range<usize>,
    params: Dict,
}

impl AddedGeometry {
    fn read(doc: &Document, reference: craft_pdf::cos::ObjRef, stream: usize, outside: Matrix, placement: &Op) -> Result<Self, EditError> {
        let invalid = || EditError::Invalid("an added item has invalid geometry".into());
        let current = placement.nums::<6>().map(Matrix).ok_or_else(invalid)?;
        let object = doc.get(reference);
        let stored = object.as_dict().and_then(|dict| dict.get(b"PCAdded")).map(|raw| doc.resolve(raw));
        let params =
            stored.as_deref().and_then(Object::as_dict).cloned().ok_or_else(|| EditError::Invalid("an added item has no parameters".into()))?;
        let origin = if let Some(origin) = params.get(b"MoveOrigin") {
            doc.resolve(origin).as_array().and_then(|array| Matrix::from_operands(array)).ok_or_else(invalid)?
        } else {
            current
        };
        let rect = params.get(b"Rect").map(|raw| doc.resolve(raw));
        let raw = rect.as_deref().and_then(Object::as_array).ok_or_else(|| EditError::Invalid("an added item has no rectangle".into()))?;
        let [a, b, c, d] = raw.as_slice() else { return Err(invalid()) };
        let [Some(x0), Some(y0), Some(x1), Some(y1)] = [a, b, c, d].map(Object::as_f64) else { return Err(invalid()) };
        let local_rect = [x0, y0, x1, y1];
        if ![current, origin, outside].into_iter().all(matrix_fits) || !valid_rect(local_rect) {
            return Err(invalid());
        }
        let rect = origin.then(&outside).bbox(local_rect);
        Ok(Self { rect, local_rect, origin, outside, current, stream, span: placement.span.clone(), params })
    }

    fn translated(&self, offset: [f64; 2]) -> Result<(Op, Dict), EditError> {
        let no_area = || EditError::Invalid("an added item has no area".into());
        let delta = inverse_vector(self.origin.then(&self.outside), offset).ok_or_else(no_area)?;
        let outer = inverse_vector(self.outside, offset).ok_or_else(no_area)?;
        let current = self.current.then(&Matrix([1.0, 0.0, 0.0, 1.0, outer[0], outer[1]]));
        let new_local = shift_rect(self.local_rect, delta);
        if !valid_rect(new_local) || !matrix_fits(current) {
            return Err(EditError::Invalid("the added item move is too large".into()));
        }
        let mut params = self.params.clone();
        params.set(b"MoveOrigin".to_vec(), Object::Array(self.origin.0.map(Object::Real).to_vec()));
        params.set(b"Rect".to_vec(), Object::Array(new_local.map(Object::Real).to_vec()));
        Ok((Op::new("cm", current.0.map(Object::Real).to_vec()), params))
    }
}

fn matrix_fits(matrix: Matrix) -> bool {
    matrix.0.into_iter().all(|coordinate| (-1e12..=1e12).contains(&coordinate))
}

fn inverse_vector(matrix: Matrix, [x, y]: [f64; 2]) -> Option<[f64; 2]> {
    let [a, b, c, d, _, _] = matrix.invert()?.0;
    Some([a * x + c * y, b * x + d * y])
}

fn translate_added(doc: &mut Document, page: usize, indexes: &[usize], offset: [f64; 2]) -> Result<(), EditError> {
    if indexes.is_empty() {
        return Ok(());
    }
    let source = PageObjects::read(doc, page, ReadFor::MoveAdded)?;
    let placements = source.placements(doc)?;
    let mut edits = Vec::with_capacity(indexes.len());
    let mut pending = Vec::with_capacity(indexes.len());
    for &index in indexes {
        let item = placements.get(index).ok_or_else(|| EditError::Invalid("a selected added item no longer exists".into()))?;
        let (operator, params) = item.translated(offset)?;
        let mut bytes = craft_pdf::cos::content::serialize_ops(&[operator]);
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        edits.push((item.span.clone(), bytes));
        pending.push((item.stream, params));
    }
    edits.sort_unstable_by_key(|(span, _)| span.start);
    let written = crate::text::rewritten_contents(doc, &source.streams, source.content.splice(edits))?;
    let references = written.as_array().map_or(std::slice::from_ref(&written), Vec::as_slice);
    for (index, params) in pending {
        let object = references.get(index).and_then(Object::as_ref).ok_or_else(|| EditError::Invalid("the added item stream is missing".into()))?;
        doc.update_dict(object, |dict| dict.set(b"PCAdded".to_vec(), Object::Dict(params)))?;
    }
    doc.update_dict(source.page.obj, |dict| dict.set(b"Contents".to_vec(), written))?;
    Ok(())
}

fn read_streams(doc: &Document, page: &baya_pdf_model::Page, limit: usize) -> Result<Vec<ContentStream>, EditError> {
    let Some(contents) = page.dict.get(b"Contents") else { return Ok(Vec::new()) };
    let resolved = contents.as_ref().map(|_| doc.resolve(contents));
    let entries = resolved.as_deref().unwrap_or(contents).as_array().map_or(std::slice::from_ref(contents), Vec::as_slice);
    if entries.len() > MAX_PAGE_OBJECTS {
        return Err(EditError::Invalid("this page has too many content streams to select objects together".into()));
    }
    let mut output = Vec::with_capacity(entries.len());
    let mut byte_count = MAX_CONTENT_BYTES;
    let mut operation_count = 0usize;
    let mut depth = 0usize;
    let mut decoder = DecodeBudget::new(usize::MAX, 0);
    for entry in entries {
        let resolved = entry.as_ref().map(|_| doc.resolve(entry));
        let Object::Stream(stream) = resolved.as_deref().unwrap_or(entry) else {
            return Err(EditError::Invalid("a page content stream is missing".into()));
        };
        let (decoded, damaged) = decoder
            .decode_with_damage(doc, stream, byte_count.min(64 * 1024 * 1024))
            .map_err(|_| EditError::Invalid("the page content cannot be decoded within its size limit".into()))?;
        if damaged {
            return Err(EditError::Invalid("a page content stream is damaged partway".into()));
        }
        byte_count =
            byte_count.checked_sub(decoded.len()).ok_or_else(|| EditError::Invalid("the page content is too large for group selection".into()))?;
        for op in craft_pdf::cos::content::ops(&decoded) {
            operation_count += 1;
            if operation_count > limit {
                return Err(EditError::Invalid("this page has too many content operations for group selection".into()));
            }
            match op.op.as_slice() {
                b"q" => depth += 1,
                b"Q" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth > 1024 {
                return Err(EditError::Invalid("the page graphics state is nested too deeply".into()));
            }
        }
        output.push(ContentStream { entry: entry.clone(), data: decoded, read: crate::text::Read::Whole });
    }
    Ok(output)
}
