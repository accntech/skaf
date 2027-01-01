//! A page's own backdrop: an opaque white fill (or a picture) covering the whole visible page
//! before anything else is drawn. Many writers paint one (browsers' Save as PDF, print drivers;
//! scans are a page-sized picture), and it hides anything placed behind the content, so a
//! background added behind such a page never shows.
//!
//! A white fill can be replaced: the one fill operator becomes `n` (end the path without
//! painting), which looks the same on white paper. The page then gets a copy of the content
//! stream that held it, tagged `/PCBackdrop << /Index n /Op (f) /Before <SHA-256> /Was [num gen] >>`:
//! how many of the copy's operators come before the `n`, the operator it stands in for, a hash of
//! those operators (their values, not their spacing: redaction writes a stream out again with
//! other whitespace), and the number of the stream it was copied from. The stream itself is left
//! alone (other pages may share it). [`restore`] turns the fill back on when the background is
//! removed, even after the page was edited or redacted, as long as the operators before the fill
//! are unchanged and the fill would again be the first thing painted, covering the page.
//! Otherwise the fill stays off, and [`backdrops_left_off`] names those pages. A picture can't be
//! replaced without losing it, so it is only reported.
//!
//! The tag holds no page content and no reference that keeps another object alive (`/Was` is two
//! numbers, not a reference): a reference to the original stream would keep text in the file
//! that a redaction, Remove Hidden Information or Edit Text removed from the copy.
//!
//! Detection is deliberately strict: only one rectangle (`re`), in DeviceGray, DeviceRGB or
//! DeviceCMYK, opaque, unmasked, normally blended and with the identity transfer function as the
//! graphics state stands after every `gs` so far (each sets only its own keys), with an
//! axis-aligned transform, filled before any other painting, and covering the crop box.
//! Anything else is real content and stays.

use std::borrow::Cow;
use std::collections::HashMap;

use craft_pdf::cos::content::{Matrix, Op, Pieces};
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, PdfString, Stream};
use sha2::{Digest, Sha256};

use crate::{EditError, MarkKind};

/// The dictionary key of a backdrop copy's tag.
const TAG: &[u8] = b"PCBackdrop";
/// The fill operators a backdrop can be painted with, and so the only ones a tag may restore.
const FILLS: [&[u8]; 3] = [b"f", b"F", b"f*"];

/// How much of a page's content is read looking for a backdrop: it has to come first.
const SCAN_BYTES: usize = 64 * 1024;
/// How many operators are walked before giving up.
const SCAN_OPS: usize = 4096;
/// How far (in points) a backdrop may fall short of the crop box and still count as covering it.
const COVER_EPS: f64 = 1.0;
/// Components at least this close to white (per channel) count as white: a near-white fill
/// (`0.99 g`) is a backdrop too, and replacing it changes the page by at most 2%.
const WHITE: f64 = 0.98;

/// What paints a page's backdrop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// An opaque white fill: replaceable.
    Fill,
    /// A picture covering the page (a scan): a background behind it stays hidden.
    Image,
}

/// Where a replaceable fill is: the content streams (references in `/Contents` order, untagged
/// ones only), their joined bytes, where each starts in them, and the fill operator's joined
/// byte range.
struct Found {
    refs: Vec<(usize, ObjRef)>,
    pieces: Pieces,
    starts: Vec<usize>,
    op: std::ops::Range<usize>,
}

impl Found {
    /// The piece holding the fill operator, and the operator's offset in it.
    fn place(&self) -> Option<(usize, usize)> {
        let piece = self.pieces.piece_of(self.op.start);
        Some((piece, self.op.start.checked_sub(*self.starts.get(piece)?)?))
    }
}

#[derive(Clone, Copy)]
enum FillSpace {
    Gray,
    Rgb,
    Cmyk,
    Unsupported,
}

impl FillSpace {
    fn components(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Unsupported => 0,
        }
    }
}

#[derive(Clone, Copy)]
struct State {
    ctm: Matrix,
    /// Clip in default user space, when it is a known rectangle; `None` = unknown shape.
    clip: Option<[f64; 4]>,
    /// The fill colour is white.
    white: bool,
    space: FillSpace,
    paint: Paint,
}

/// The graphics-state parameters (ExtGState, ISO 32000-2 §8.4.5) that decide whether a fill
/// paints its colour as given. A `gs` sets only the keys its dictionary has, so each is kept on
/// its own: a later dictionary that leaves one out keeps the earlier value.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Paint {
    /// Non-stroking alpha (`ca`) is 1.
    full_alpha: bool,
    /// No soft mask (`SMask` is `/None`).
    no_soft_mask: bool,
    /// The blend mode (`BM`) is Normal or Compatible.
    normal_blend: bool,
    /// The transfer function (`TR`, or `TR2`, which takes precedence) is the identity: a
    /// function could turn white into any colour.
    identity_transfer: bool,
}

impl Paint {
    const INITIAL: Paint = Paint { full_alpha: true, no_soft_mask: true, normal_blend: true, identity_transfer: true };

    /// A fill paints its colour exactly, opaque.
    fn plain(self) -> bool {
        self.full_alpha && self.no_soft_mask && self.normal_blend && self.identity_transfer
    }
}

/// The backdrop `page` (0-based) paints, if any. Finding the page walks the page tree, so to
/// check many pages use [`page_backdrops`], which walks it once.
pub fn page_backdrop(doc: &Document, page: usize) -> Result<Option<Backdrop>, EditError> {
    let all = model::pages(doc);
    let p = all.get(page).ok_or(EditError::NoSuchPage(page))?;
    Ok(scan(doc, p, None).map(|(b, _)| b))
}

/// The backdrop each of `pages` (0-based) paints, in the same order, walking the page tree once.
/// A page past the end has none, and doesn't hide what the others paint: a page count taken
/// elsewhere (the viewer's) can disagree with the page tree's on a malformed document.
pub fn page_backdrops(doc: &Document, pages: &[usize]) -> Vec<Option<Backdrop>> {
    let all = model::pages(doc);
    pages.iter().map(|&p| all.get(p).and_then(|page| scan(doc, page, None)).map(|(b, _)| b)).collect()
}

/// Pages (0-based, ascending) whose own white backdrop [`replace`] turned off and [`restore`]
/// couldn't turn back on: a tagged copy is still in their content, with no background over it.
/// They look the same on white paper.
pub fn backdrops_left_off(doc: &Document) -> Vec<usize> {
    model::pages(doc)
        .iter()
        .enumerate()
        .filter_map(|(number, page)| {
            let contents = page.dict.get(b"Contents")?;
            let object = doc.resolve(contents);
            let entries = object.as_array().map_or(std::slice::from_ref(contents), Vec::as_slice);
            let mut found_copy = false;
            for entry in entries {
                if crate::place::stream_tag(doc, entry).as_deref() == Some(MarkKind::Background.tag()) {
                    return None;
                }
                found_copy |= doc.resolve(entry).as_dict().is_some_and(|d| d.contains(TAG));
            }
            found_copy.then_some(number)
        })
        .collect()
}

/// Replace `page`'s white backdrop fill, if it has one (see the module doc). Returns whether it
/// did; when it did, `page` no longer matches the document. A picture backdrop is left alone.
pub(crate) fn replace(doc: &mut Document, page: &model::Page) -> Result<bool, EditError> {
    let Some((Backdrop::Fill, Some(found))) = scan(doc, page, None) else { return Ok(false) };
    let Some((piece, offset)) = found.place() else { return Ok(false) };
    let Some(&(slot, original)) = found.refs.get(piece) else { return Ok(false) };
    let mut entries = crate::place::contents(doc, page)?;
    let Some(entry @ Object::Ref(_)) = entries.get_mut(slot) else { return Ok(false) };
    if *entry != Object::Ref(original) {
        return Ok(false);
    }

    let source = doc.get(original);
    let Object::Stream(source) = source.as_ref() else { return Ok(false) };
    let output = found.pieces.splice([(found.op.clone(), Vec::from(&b"n"[..]))]);
    let Some(bytes) = output.get(piece) else { return Ok(false) };
    let parsed = craft_pdf::cos::content::parse(head(bytes));
    let Some(index) = parsed.ops.iter().position(|op| op.span.start == offset && op.op == b"n") else { return Ok(false) };
    let Some(before) = parsed.ops.get(..index) else { return Ok(false) };
    let Some(op) = found.pieces.data().get(found.op) else { return Ok(false) };
    let mut dict = copied_stream_dict(&source.dict);
    let note = [
        (b"Index".to_vec(), Object::Int(i64::try_from(index).unwrap_or(i64::MAX))),
        (b"Op".to_vec(), Object::String(PdfString::literal(op.to_vec()))),
        (b"Before".to_vec(), Object::String(PdfString { bytes: ops_hash(before), hex: true })),
        (b"Was".to_vec(), Object::Array(vec![Object::Int(original.num.into()), Object::Int(original.generation.into())])),
    ];
    dict.set(TAG.to_vec(), Object::Dict(note.into_iter().collect()));
    *entry = Object::Ref(doc.add(Object::Stream(Stream::flate(dict, bytes))));
    doc.update_dict(page.obj, |d| d.set(b"Contents".to_vec(), Object::Array(entries)))?;
    Ok(true)
}

fn copied_stream_dict(source: &Dict) -> Dict {
    let mut dict = source.clone();
    for key in [b"Length".as_slice(), b"DL", TAG] {
        dict.remove(key);
    }
    dict
}

/// Turn the fills [`replace`] turned off on `page` back on, where [`restored_copy`] finds that
/// safe; a copy listed in several slots is restored in each. Returns how many slots it restored.
/// A copy it can't restore stays as it is, tag and all, so [`backdrops_left_off`] names its page.
pub(crate) fn restore(doc: &mut Document, page: &model::Page) -> Result<usize, EditError> {
    let mut entries = crate::place::contents(doc, page)?;
    let mut substitutions = HashMap::new();
    let mut restored = 0;
    for entry in &mut entries {
        let Object::Ref(reference) = entry else { continue };
        let replacement = substitutions.entry(*reference).or_insert_with(|| {
            let (bytes, dict, original) = restored_copy(doc, page, *reference)?;
            if let Some(original) = original.filter(|&r| reusable_backdrop(doc, r, &bytes)) {
                return Some(original);
            }
            Some(doc.add(Object::Stream(Stream::flate(dict, &bytes))))
        });
        if let Some(replacement) = *replacement {
            *reference = replacement;
            restored += 1;
        }
    }
    if restored != 0 {
        doc.update_dict(page.obj, |d| d.set(b"Contents".to_vec(), Object::Array(entries)))?;
    }
    Ok(restored)
}

fn reusable_backdrop(doc: &Document, reference: ObjRef, bytes: &[u8]) -> bool {
    let object = doc.get(reference);
    let Object::Stream(stream) = object.as_ref() else { return false };
    ![TAG, b"PCMark", b"Subtype"].iter().any(|key| stream.dict.contains(key))
        && DecodeBudget::new(SCAN_BYTES, 0).decode_strict(doc, stream).is_ok_and(|decoded| decoded == bytes)
}

/// `copy` (a stream [`replace`] wrote for `page`) with its fill turned back on: the bytes, its
/// dictionary without the tag, and the stream it was copied from. `None` when it isn't such a
/// copy, or when turning the fill on could paint over something: the operators before the fill
/// changed since (their hash no longer matches), or the page would no longer paint the fill
/// first, covering it. What comes after the fill (an edit, a redaction) is kept as it is.
fn restored_copy(doc: &Document, page: &model::Page, copy: ObjRef) -> Option<(Vec<u8>, Dict, Option<ObjRef>)> {
    let object = doc.get(copy);
    let Object::Stream(stream) = object.as_ref() else { return None };
    let fields = doc.resolve(stream.dict.get(TAG)?);
    let fields = fields.as_dict()?;
    let operator = fields.get(b"Op")?.as_string()?.bytes.as_slice();
    let position = usize::try_from(fields.int(b"Index")?).ok()?;
    let expected = &fields.get(b"Before")?.as_string()?.bytes;
    if !FILLS.contains(&operator) {
        return None;
    }
    let mut output = DecodeBudget::new(SCAN_BYTES, 0).decode_strict(doc, stream).ok()?;
    let parsed = craft_pdf::cos::content::parse(head(&output));
    let (prefix, rest) = parsed.ops.split_at_checked(position)?;
    let old = rest.first()?;
    if old.op != b"n" || !old.operands.is_empty() || ops_hash(prefix).as_slice() != expected.as_slice() {
        return None;
    }
    output.splice(old.span.clone(), operator.iter().copied());
    let (_, found) = scan(doc, page, Some((copy, &output)))?;
    let found = found?;
    let (stream_index, offset) = found.place()?;
    let &(_, reference) = found.refs.get(stream_index)?;
    if reference != copy || offset != old.span.start || found.op.len() != operator.len() {
        return None;
    }
    let saved = if let Some([num, generation]) = fields.get(b"Was").and_then(Object::as_array).map(Vec::as_slice) {
        Some(ObjRef::new(u32::try_from(num.as_int()?).ok()?, u16::try_from(generation.as_int()?).ok()?))
    } else {
        None
    };
    Some((output, copied_stream_dict(&stream.dict), saved))
}

/// As much of a content stream as a backdrop could be in: it has to come first.
fn head(bytes: &[u8]) -> &[u8] {
    bytes.get(..bytes.len().min(SCAN_BYTES)).unwrap_or_default()
}

/// A SHA-256 of what `ops` are, not how they are written: keywords and operand values, with
/// numbers in one form (`1`, `1.0` and `1.00000` are the same), so a stream written out again
/// with other spacing or number formatting still matches.
fn ops_hash(ops: &[Op]) -> Vec<u8> {
    let mut h = Sha256::new();
    for op in ops {
        op.operands.iter().for_each(|operand| canonical(operand, &mut h, 0));
        if let Some((dict, data)) = &op.inline {
            canonical_dict(dict, &mut h, 0);
            bytes(b'i', data, &mut h);
        }
        bytes(b'k', &op.op, &mut h);
    }
    h.finalize().to_vec()
}

/// How deep [`canonical`] follows nested arrays and dictionaries; deeper ones count as equal.
const CANONICAL_DEPTH: usize = 32;

fn canonical(value: &Object, hash: &mut Sha256, depth: usize) {
    enum Item<'a> {
        Value(&'a Object, usize),
        Name(&'a [u8]),
        End(u8),
    }
    let mut pending = vec![Item::Value(value, depth)];
    while let Some(item) = pending.pop() {
        let (value, level) = match item {
            Item::Value(value, level) if level <= CANONICAL_DEPTH => (value, level),
            Item::Value(..) => {
                hash.update(b"~");
                continue;
            }
            Item::Name(name) => {
                bytes(b'/', name, hash);
                continue;
            }
            Item::End(token) => {
                hash.update([token]);
                continue;
            }
        };
        match value {
            Object::Null => hash.update(b"z"),
            Object::Bool(true) => hash.update(b"T"),
            Object::Bool(false) => hash.update(b"F"),
            Object::Int(n) => number(&n.to_string(), hash),
            Object::Real(n) if *n == 0.0 => number("0", hash),
            Object::Real(n) => number(&format!("{n:.5}"), hash),
            Object::String(s) => bytes(b's', &s.bytes, hash),
            Object::Name(name) => bytes(b'/', name, hash),
            Object::Array(array) => {
                hash.update(b"[");
                pending.push(Item::End(b']'));
                pending.extend(array.iter().rev().map(|entry| Item::Value(entry, level + 1)));
            }
            Object::Dict(dict) => {
                hash.update(b"<");
                pending.push(Item::End(b'>'));
                // Reversing only the new tasks preserves dictionary order and consumes each value once.
                let tail = pending.len();
                for (name, value) in dict.iter() {
                    pending.push(Item::Name(name));
                    pending.push(Item::Value(value, level + 1));
                }
                pending[tail..].reverse();
            }
            Object::Stream(_) | Object::Ref(_) => hash.update(b"?"),
        }
    }
}

fn canonical_dict(dict: &Dict, hash: &mut Sha256, depth: usize) {
    hash.update(b"<");
    for (name, value) in dict.iter() {
        bytes(b'/', name, hash);
        canonical(value, hash, depth + 1);
    }
    hash.update(b">");
}

/// A number written with up to five decimals, without trailing zeros.
fn number(text: &str, h: &mut Sha256) {
    let t = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { text };
    bytes(b'#', t.as_bytes(), h);
}

/// A typed, length-prefixed value, so no two different sequences hash the same way.
fn bytes(kind: u8, b: &[u8], h: &mut Sha256) {
    h.update([kind]);
    h.update(u64::try_from(b.len()).unwrap_or(u64::MAX).to_le_bytes());
    h.update(b);
}

/// Find the backdrop, and for a fill, where it is. With `swap`, that stream reads as those bytes
/// instead of its own (to check a change before making it).
fn scan(doc: &Document, page: &model::Page, swap: Option<(ObjRef, &[u8])>) -> Option<(Backdrop, Option<Found>)> {
    let contents = page.dict.get(b"Contents")?;
    let object = doc.resolve(contents);
    let entries = object.as_array().map_or(std::slice::from_ref(contents), Vec::as_slice);
    if entries.len() > SCAN_OPS {
        return None;
    }

    let mut input = Vec::new();
    let mut refs = Vec::new();
    let mut starts = Vec::new();
    let mut total = 0usize;
    let mut budget = DecodeBudget::new(SCAN_BYTES, 0);
    for (slot, entry) in entries.iter().enumerate() {
        if total >= SCAN_BYTES {
            break;
        }
        let Object::Ref(reference) = *entry else { return None };
        let source = doc.get(reference);
        let Object::Stream(stream) = source.as_ref() else { continue };
        if stream.dict.contains(b"PCMark") {
            continue;
        }
        if stream.dict.contains(b"F") {
            return None;
        }
        let data = match swap {
            Some((with, data)) if reference == with => Cow::Borrowed(data),
            _ => Cow::Owned(budget.decode_strict(doc, stream).ok()?),
        };
        let end = total.checked_add(data.len())?.checked_add(1)?;
        if end > SCAN_BYTES {
            return None;
        }
        refs.push((slot, reference));
        starts.push(total);
        total = end;
        input.push(data);
    }

    let pieces = Pieces::join(&input);
    let parsed = craft_pdf::cos::content::parse(head(pieces.data()));
    let resources = page.dict.get(b"Resources").map(|entry| doc.resolve(entry));
    let empty = Dict::new();
    let resources = resources.as_deref().and_then(Object::as_dict).unwrap_or(&empty);
    let (backdrop, candidate) = walk(doc, resources, page.crop(doc), &parsed.ops)?;
    let found = if let Some(op) = candidate {
        let &(slot, reference) = refs.get(pieces.piece_of(op.start))?;
        if entries.iter().enumerate().any(|(index, entry)| index != slot && *entry == Object::Ref(reference)) {
            return None;
        }
        Some(Found { refs, pieces, starts, op })
    } else {
        None
    };
    Some((backdrop, found))
}

fn sub(doc: &Document, resources: &Dict, category: &[u8], name: &[u8]) -> Option<std::sync::Arc<Object>> {
    let category = doc.resolve(resources.get(category)?);
    Some(doc.resolve(category.as_dict()?.get(name)?))
}

/// Walk the operators until the first one that paints; a backdrop is that one, or nothing.
fn walk(doc: &Document, res: &Dict, crop: [f64; 4], ops: &[Op]) -> Option<(Backdrop, Option<std::ops::Range<usize>>)> {
    let mut st = State {
        ctm: Matrix::IDENTITY,
        clip: Some([f64::MIN, f64::MIN, f64::MAX, f64::MAX]),
        white: false,
        space: FillSpace::Gray,
        paint: Paint::INITIAL,
    };
    let mut saved: Vec<State> = Vec::new();
    enum CandidatePath {
        Empty,
        Rectangle([f64; 4]),
        Complex,
    }
    enum PathUse {
        Fill(CandidatePath),
        Clip(CandidatePath),
    }

    impl PathUse {
        fn geometry(&mut self) -> &mut CandidatePath {
            match self {
                Self::Fill(path) | Self::Clip(path) => path,
            }
        }
    }

    let mut path = PathUse::Fill(CandidatePath::Empty);
    for op in ops.iter().take(SCAN_OPS) {
        match op.op.as_slice() {
            b"q" => {
                if saved.len() >= 64 {
                    return None;
                }
                saved.push(st);
            }
            b"Q" => st = saved.pop()?,
            b"cm" => {
                let m = Matrix::from_operands(op.operands.get(op.operands.len().checked_sub(6)?..)?)?;
                if !m.0.iter().all(|v| v.is_finite()) {
                    return None;
                }
                st.ctm = m.then(&st.ctm);
            }
            b"gs" => apply_state(doc, res, op.name(0)?, &mut st.paint)?,
            b"g" => set_colour(&mut st, FillSpace::Gray, op),
            b"rg" => set_colour(&mut st, FillSpace::Rgb, op),
            b"k" => set_colour(&mut st, FillSpace::Cmyk, op),
            b"cs" => {
                st.space = match op.name(0)? {
                    b"DeviceGray" => FillSpace::Gray,
                    b"DeviceRGB" => FillSpace::Rgb,
                    b"DeviceCMYK" => FillSpace::Cmyk,
                    _ => FillSpace::Unsupported,
                };
                // The initial colour of these spaces is black.
                st.white = false;
            }
            b"sc" | b"scn" => {
                let n = st.space;
                set_colour(&mut st, n, op)
            }
            b"re" => {
                let [x, y, w, h] = op.nums::<4>()?;
                let finite = [x, y, w, h].iter().all(|v| v.is_finite());
                *path.geometry() = if matches!(path.geometry(), CandidatePath::Empty) && finite && axis_aligned(&st.ctm) {
                    let x1 = x + w;
                    let y1 = y + h;
                    CandidatePath::Rectangle(st.ctm.bbox([x.min(x1), y.min(y1), x.max(x1), y.max(y1)]))
                } else {
                    CandidatePath::Complex
                };
            }
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" => *path.geometry() = CandidatePath::Complex,
            b"W" | b"W*" => path = PathUse::Clip(std::mem::replace(path.geometry(), CandidatePath::Empty)),
            b"n" => {
                if let PathUse::Clip(geometry) = std::mem::replace(&mut path, PathUse::Fill(CandidatePath::Empty)) {
                    st.clip = match (st.clip, geometry) {
                        (Some(clip), CandidatePath::Rectangle(rect)) => Some(intersect(clip, rect).unwrap_or([0.0; 4])),
                        _ => None,
                    };
                }
            }
            b"f" | b"F" | b"f*" => {
                // One rectangle: with two, a fill rule can cut a hole where content shows.
                let covers = match path {
                    PathUse::Fill(CandidatePath::Rectangle(rect)) => covers_crop(st.clip, rect, crop),
                    _ => false,
                };
                return (covers && st.white && st.paint.plain()).then(|| (Backdrop::Fill, Some(op.span.clone())));
            }
            b"Do" => {
                let xo = sub(doc, res, b"XObject", op.name(0)?)?;
                let Object::Stream(s) = &*xo else { return None };
                // A stencil or masked picture lets what is behind it show.
                let masked = [&b"SMask"[..], b"Mask"].iter().any(|k| s.dict.get(k).is_some())
                    || s.dict.get(b"ImageMask").is_some_and(|m| matches!(*doc.resolve(m), Object::Bool(true)));
                let image = s.dict.name(b"Subtype") == Some(b"Image") && !masked;
                return covers_unit_square(&st, crop, image).then_some((Backdrop::Image, None));
            }
            b"BI" => {
                let masked = op
                    .inline
                    .as_ref()
                    .is_some_and(|(d, _)| [&b"IM"[..], b"ImageMask"].iter().any(|k| d.get(k).is_some_and(|m| matches!(m, Object::Bool(true)))));
                return covers_unit_square(&st, crop, !masked).then_some((Backdrop::Image, None));
            }
            // Anything else that paints comes first: no backdrop.
            b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" | b"sh" | b"Tj" | b"TJ" | b"'" | b"\"" | b"EI" | b"d0" | b"d1" => return None,
            _ => {}
        }
    }
    None
}

/// A picture placed by the CTM (onto the unit square) covering the crop box, opaque, unclipped.
fn covers_unit_square(st: &State, crop: [f64; 4], image: bool) -> bool {
    image && st.paint.plain() && axis_aligned(&st.ctm) && covers_crop(st.clip, st.ctm.bbox([0.0, 0.0, 1.0, 1.0]), crop)
}

fn covers_crop(clip: Option<[f64; 4]>, rect: [f64; 4], crop: [f64; 4]) -> bool {
    clip.and_then(|clip| intersect(rect, clip)).is_some_and(|covered| craft_pdf::cos::content::contains(covered, crop, COVER_EPS))
}

fn set_colour(st: &mut State, space: FillSpace, op: &Op) {
    st.space = space;
    let components = space.components();
    st.white = !matches!(space, FillSpace::Unsupported);
    if !st.white {
        return;
    }
    let mut values = 0;
    for value in op.operands.iter().filter_map(Object::as_f64) {
        let near_white = if components == 4 { value <= 1.0 - WHITE } else { value >= WHITE };
        if !near_white {
            st.white = false;
            return;
        }
        values += 1;
    }
    st.white = values == components;
}

/// Apply the named ExtGState's keys that [`Paint`] tracks; the keys it doesn't have leave
/// `paint` as it was. `None` when the dictionary or one of those values can't be read.
fn apply_state(doc: &Document, resources: &Dict, name: &[u8], paint: &mut Paint) -> Option<()> {
    let resource = sub(doc, resources, b"ExtGState", name)?;
    let dict = resource.as_dict()?;
    let read = |key| dict.get(key).map(|value| doc.resolve(value));
    if let Some(alpha) = read(b"ca") {
        paint.full_alpha = alpha.as_f64()? >= 0.999;
    }
    if let Some(value) = read(b"SMask") {
        paint.no_soft_mask = value.as_name() == Some(b"None");
    }
    if let Some(value) = read(b"BM") {
        paint.normal_blend = matches!(value.as_name(), Some(b"Normal" | b"Compatible"));
    }
    if let Some((value, tr2)) = read(b"TR2").map(|value| (value, true)).or_else(|| read(b"TR").map(|value| (value, false))) {
        paint.identity_transfer = match value.as_name() {
            Some(b"Identity") => true,
            Some(b"Default") => tr2,
            _ => false,
        };
    }
    Some(())
}

/// Rotations by multiples of 90° and scales only: rectangles stay rectangles.
fn axis_aligned(m: &Matrix) -> bool {
    let [a, b, c, d, ..] = m.0;
    (b.abs() < 1e-9 && c.abs() < 1e-9) || (a.abs() < 1e-9 && d.abs() < 1e-9)
}

fn intersect(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r.iter().all(|v| v.is_finite()) && r[2] > r[0] && r[3] > r[1]).then_some(r)
}

#[cfg(test)]
#[path = "backdrop_tests.rs"]
mod tests;
