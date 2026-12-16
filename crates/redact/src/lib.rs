//! Redaction (architecture §11.2, execution plan M8.5–M8.7). Layer L4.
//!
//! Content is marked for redaction with Redact annotations (§12.5.6.23); `baya-pdf-annot`
//! creates them. [`apply`] then removes everything under the marks, for good:
//! - text glyphs (the rest of each line keeps its position), inline images, and paths that the
//!   marks cover; images and vectors partly under a mark lose the covered part;
//! - content inside form XObjects (rewritten as new objects, so pages sharing them keep theirs);
//! - comments, links and form fields whose rectangle overlaps a mark;
//! - the marks themselves, replaced by boxes in their fill colour (with their overlay text)
//!   drawn into the page.
//!
//! A verification pass then re-reads every redacted page; if any glyph or inline image is still
//! under a region the whole operation fails (callers keep the previous document: fail-closed).
//! Finally, document metadata (`/Info` entries, XMP) that repeats the removed text is removed.
//! Places it leaves as they are (bookmark titles, attachments, remaining comments, other XMP)
//! are only counted when they still hold that text ([`Report::still_holding`]). Last, a shared
//! JBIG2 symbol dictionary (`/JBIG2Globals`) that anything gone by then used leaves the file too:
//! what still names it is stored again without it, or the redaction is refused.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::{HashMap, HashSet, VecDeque};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

pub mod codes;
mod elsewhere;
mod globals;
mod identification;
mod image;
mod interp;
mod metadata;
mod overlay;
mod pattern_guard;
pub mod patterns;
pub mod sanitize;
mod tags;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_verify;
pub(crate) mod type3;
pub(crate) mod type3_tables;
pub mod user_regex;
pub mod verify;

pub use elsewhere::Elsewhere;
pub use identification::{Claim, Identification};
use interp::{Mode, Scope, process};
pub use pattern_guard::PatternProblem;
pub use verify::{Proof, ProofOptions, Snapshot};

pub type Rgb = [f64; 3];

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum RedactError {
    #[error("there are no redaction marks to apply")]
    NothingToApply,
    #[error("page {0} has content that can't be read, so it can't be redacted safely")]
    Unreadable(usize),
    /// The form's fields nest deeper than the action walk goes, so an `/A` below could be left in
    /// the file while the removal reported success. The document may be partially modified.
    #[error("the form's fields are nested too deeply to remove their actions; discard the partially modified document")]
    FieldDepth,
    /// The page tree and the renderer count a different number of pages (a page repeated in
    /// `/Kids`, say), so a mark's page can't be matched to the page the renderer drew.
    #[error(
        "the document's page tree and its rendered pages disagree on how many pages there are, so the redaction could not be verified; nothing was changed"
    )]
    AmbiguousPages,
    /// Redact annotations with no readable area (neither usable `/QuadPoints` nor a usable `/Rect`).
    /// Skipping them would leave the text under them in the file while the others report success.
    #[error(
        "{0} redaction mark(s) have no readable area (neither usable QuadPoints nor a usable Rect), so the text under them can't be known; nothing was redacted. Remove those marks or mark the text again, then apply again"
    )]
    UnreadableMark(usize),
    /// An annotation's position cannot be judged. Keeping it could leave its text or appearance
    /// in a supposedly redacted file, so the caller must repair or remove it before applying.
    #[error(
        "annotation {annotation} on page {page} has no readable Rect of four finite numbers, so its overlap with the redaction marks can't be checked; repair or remove that annotation, then apply again (nothing was changed)"
    )]
    UnreadableAnnotation { page: usize, annotation: usize },
    #[error("redaction could not be verified: {0} item(s) were still found under the marks, so nothing was changed")]
    Residue(usize),
    /// A mark's overlay text has a character Helvetica can't draw; nothing was redacted.
    #[error("page {page} cannot be redacted safely: {reason}; nothing was changed")]
    Pattern { page: usize, reason: PatternProblem },
    #[error("{0}")]
    Undrawable(String),
    #[error(
        "page {0} has vertical-writing text, and Baya PDF cannot tell whether that text lies under a redaction mark or off the page yet, so the operation was refused"
    )]
    VerticalText(usize),
    #[error(
        "page {0} shows text in a font whose CMap has codespace ranges Baya PDF could not read, so it cannot tell which text a string holds while a redaction mark is pending; nothing was changed"
    )]
    DroppedCodespace(usize),
    #[error(
        "redaction appearance has invalid geometry or exceeds the 8 MiB budget; reduce the marked area, turn off repeated text or apply fewer pages at once (nothing was redacted)"
    )]
    OverlayLimit,
    /// A stream the redaction created to draw the marks' boxes and labels can't be read back, so
    /// the proof can't tell it apart from content that was there before and nothing can be
    /// exempted from the sweep.
    #[error("a stream the redaction created can't be read back, so the result can't be proven")]
    OverlayUnreadable,
    /// The structure tree couldn't be cleaned completely (#3302): an element written in place that
    /// would need changing, an element whose inherited page can't be found, or a tree too large to
    /// walk. Tags that kept the removed text or annotation would undo the redaction.
    #[error(
        "the document's tags can't be cleaned completely (an element written in place, or a structure tree too large or too deep to follow); the operation was refused"
    )]
    Tags,
    /// Objects written in place nest deeper than hidden information is followed, so its removal
    /// could not be shown complete.
    #[error("the document's objects nest too deeply to remove hidden information completely; the operation was refused")]
    TooDeep,
    /// Past what one redaction may decode an image can't be cleared, and removing it whole would
    /// take what no mark covers with it, unreported.
    #[error("the images under these marks are more than one redaction can decode, so nothing was changed; redact fewer pages at a time")]
    ImagesPastAllowance,
    /// `/JBIG2Globals` used by something removed would stay: something that names them can't be
    /// stored again without them, or something else refers to them. Either way the shapes they
    /// hold, those of marks under the area included, would stay. Counts what can't be stored without
    /// them: 0 when only something else keeps them.
    #[error("{}", shared_jbig2_text(*.0))]
    SharedJbig2Globals(usize),
    /// Finding what shares JBIG2 symbol data with what is being removed would read more of the file
    /// than one run allows (`globals::RUN_BUDGET`): its images and parameters refer to the same
    /// objects in more ways than are checked, or hold more than is decoded. Removing hidden
    /// information says so too when the dictionaries it reads to know copies, or the images it
    /// stores again, would decode more than its image allowance, which no choice of pages makes
    /// smaller.
    #[error(
        "finding and storing again what shares JBIG2 symbol data with something being removed would read more of this file than one run allows, so it can't be shown that the data leaves with it; this was refused"
    )]
    SharedJbig2Budget,
    /// What cleaning a page needs to read whole, or to find, isn't there to read: content with
    /// bytes the parser can't read, or past what one page may read or is followed, forms nesting
    /// past what is followed, a form whose placement can't be told. What it holds can't be shown
    /// gone.
    #[error("page {page} can't be redacted safely: {reason}; the operation was refused")]
    PageRefused { page: usize, reason: String },
    /// [`RedactError::PageRefused`] where no one page is the cause: a Type 3 font's own entries,
    /// glyphs or forms, forms and resources shared across the document, or a page the page tree
    /// doesn't list.
    #[error("the document can't be redacted safely: {0}; the operation was refused")]
    Refused(String),
    #[error(transparent)]
    Edit(#[from] baya_pdf_edit::EditError),
    #[error(transparent)]
    Form(#[from] baya_pdf_forms::FormError),
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
}

/// What a `DecodeBudget` said when it refused: a filter's message as it stands, another error as
/// it displays.
fn budget_detail(error: craft_pdf::cos::CosError) -> String {
    match error {
        craft_pdf::cos::CosError::Filter(detail) => detail,
        other => other.to_string(),
    }
}

impl RedactError {
    /// The refusal of content and forms that go past what one page may read, from what the page's
    /// `DecodeBudget` said.
    pub(crate) fn past_allowance(error: craft_pdf::cos::CosError) -> Self {
        RedactError::Refused(format!("content and forms go past what one page may read ({})", budget_detail(error)))
    }

    /// The refusal of the glyph programs the document's Type 3 fonts keep, which the cleanup
    /// reads under one allowance the size of a page's, when together they go past it.
    pub(crate) fn past_glyph_allowance(error: craft_pdf::cos::CosError) -> Self {
        RedactError::Refused(format!(
            "the glyph programs the document's Type 3 fonts keep go, together, past what one page may read ({})",
            budget_detail(error)
        ))
    }

    /// This error as met while cleaning page `page` (1-based): a refusal names the page.
    pub(crate) fn on_page(self, page: usize) -> Self {
        match self {
            RedactError::Refused(reason) => RedactError::PageRefused { page, reason },
            other => other,
        }
    }
}

/// [`RedactError::SharedJbig2Globals`]'s text, which says what keeps the data.
fn shared_jbig2_text(stuck: usize) -> String {
    let why = match stuck {
        0 => "something else in the file refers to JBIG2 symbol data shared with something being removed".to_string(),
        n => format!("{n} item(s) share JBIG2 symbol data with something being removed and can't be stored without it"),
    };
    format!("{why}, so that data, which can show what was removed, would stay in the file; this was refused")
}

/// A redaction mark on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// 0-based page index.
    pub page: usize,
    pub obj: ObjRef,
    /// The marked areas in user space (one per quadrilateral).
    pub rects: Vec<[f64; 4]>,
    /// The box colour once applied (`/IC`; none = no box).
    pub fill: Option<Rgb>,
    pub overlay: String,
    /// How the overlay text is drawn (`/DA`, `/Q`, `/Repeat`).
    pub look: baya_pdf_annot::OverlayLook,
}

/// The overlay look of a Redact annotation: font, size and colour from `/DA`, alignment from
/// `/Q`, repetition from `/Repeat`.
fn overlay_look(doc: &Document, d: &Dict) -> baya_pdf_annot::OverlayLook {
    let mut look = baya_pdf_annot::OverlayLook {
        align: d.int(b"Q").unwrap_or(1).clamp(0, 2) as u8,
        repeat: matches!(d.get(b"Repeat"), Some(Object::Bool(true))),
        ..baya_pdf_annot::OverlayLook::default()
    };
    if let Some(da) = d.get(b"DA") {
        read_value(doc, da, |value| {
            let Some(string) = value.as_string() else { return };
            let source = String::from_utf8_lossy(&string.bytes);
            let mut operands = [None; 3];
            for token in source.split_whitespace() {
                match (token, operands) {
                    ("rg", [Some(red), Some(green), Some(blue)]) => {
                        if let [Ok(red), Ok(green), Ok(blue)] = [red, green, blue].map(str::parse::<f64>) {
                            look.color = [red, green, blue];
                        }
                    }
                    ("g", [_, _, Some(gray)]) => {
                        if let Ok(gray) = gray.parse() {
                            look.color = [gray; 3];
                        }
                    }
                    ("Tf", [_, Some(font), Some(size)]) => {
                        look.font = baya_pdf_annot::OverlayFont::from_resource(font.trim_start_matches('/'));
                        look.size = size.parse::<f64>().unwrap_or(0.0).max(0.0);
                    }
                    _ => {}
                }
                operands = [operands[1], operands[2], Some(token)];
            }
        });
    }
    look
}

/// What [`apply`] removed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Patterns dropped from a page's resources because nothing painted with them any more.
    pub patterns_removed: usize,
    pub marks: usize,
    pub pages: usize,
    pub glyphs: usize,
    pub images_removed: usize,
    pub images_cleared: usize,
    /// JBIG2 images, anywhere in the document, stored again (as a cleared copy is) without the
    /// `/JBIG2Globals` they shared with something this removed, so those globals leave the file.
    pub images_restored: usize,
    pub paths_removed: usize,
    pub paths_clipped: usize,
    pub forms_rewritten: usize,
    pub forms_removed: usize,
    pub annotations: usize,
    pub fields: usize,
    pub replacement_text: usize,
    /// Structure elements that lost alternate/actual text or emptied marked content, and
    /// structure references to removed annotations.
    pub tags: usize,
    /// The form was an AcroForm+XFA form and its `/XFA` packets (which still held redacted field
    /// values, and from which a relayout could rebuild them) were removed.
    pub xfa_removed: bool,
    /// The content streams this apply added to draw the marks' boxes and labels. They are the
    /// only streams a check for text left under the marks may skip: an input stream labelled
    /// like an overlay (`/PCMark /Redaction`) is checked like any other.
    pub overlays: Vec<ObjRef>,
    /// Document information entries and XMP streams removed because they held redacted text.
    pub metadata: usize,
    /// What became of the PDF/A and PDF/UA identification when the catalog's XMP packet was
    /// removed: written back in a packet of its own, or lost (see [`Identification`]).
    pub identification: Identification,
    /// Places this apply leaves as they are that still hold the removed text (bookmark titles,
    /// attachments, the comments that remain, XMP on other objects), counted so the user can be
    /// told; Remove hidden information removes them. See [`Elsewhere`] for when the counts are
    /// of every place holding any text.
    pub still_holding: Elsewhere,
}

pub(crate) fn rect_of(doc: &Document, o: Option<&Object>) -> Option<[f64; 4]> {
    read_value(doc, o?, |value| {
        let [x0, y0, x1, y1] = value.as_array()?.as_slice() else { return None };
        let [Some(x0), Some(y0), Some(x1), Some(y1)] =
            [x0, y0, x1, y1].map(|value| read_value(doc, value, Object::as_f64).filter(|number| number.is_finite()))
        else {
            return None;
        };
        Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
    })
}

/// A mark's usable quad points are the same quads displayed by annotation outlines.
fn quad_points(doc: &Document, d: &Dict) -> Vec<[f64; 8]> {
    d.get(b"QuadPoints").map_or_else(Vec::new, |value| {
        read_value(doc, value, |value| {
            let Some(array) = value.as_array() else { return Vec::new() };
            baya_pdf_geom::quad_points::usable_quads(array.iter().map(|number| read_value(doc, number, Object::as_f64)))
        })
    })
}

fn color(doc: &Document, d: &Dict, key: &[u8]) -> Option<Rgb> {
    read_value(doc, d.get(key)?, |value| {
        let mut channels = value.as_array()?.iter().filter_map(Object::as_f64);
        let first = channels.next()?;
        let Some(second) = channels.next() else { return Some([first; 3]) };
        let third = channels.next()?;
        if let Some(black) = channels.next() {
            if channels.next().is_some() {
                return None;
            }
            Some([first, second, third].map(|channel| (1.0 - channel) * (1.0 - black)))
        } else {
            Some([first, second, third])
        }
    })
}

pub(crate) fn annots_of(doc: &Document, page: &Dict) -> Vec<Object> {
    with_annots(doc, page, <[Object]>::to_vec)
}

fn with_annots<T>(doc: &Document, page: &Dict, read: impl FnOnce(&[Object]) -> T) -> T {
    match page.get(b"Annots") {
        Some(annots) => read_value(doc, annots, |value| read(value.as_array().map_or(&[], Vec::as_slice))),
        None => read(&[]),
    }
}

fn read_value<T>(doc: &Document, value: &Object, read: impl FnOnce(&Object) -> T) -> T {
    if value.as_ref().is_some() { read(&doc.resolve(value)) } else { read(value) }
}

/// An annotation's `/Subtype`, resolved: it may be an indirect reference (ISO 32000-2 §7.3.10),
/// and the audit reads it that way, so a mark it reports must not be one [`apply`] passes over.
pub(crate) fn subtype(doc: &Document, d: &Dict) -> Option<Vec<u8>> {
    d.get(b"Subtype").and_then(|s| doc.resolve(s).as_name().map(<[u8]>::to_vec))
}

fn annotation_is(doc: &Document, annotation: &Dict, expected: &[u8]) -> bool {
    annotation.get(b"Subtype").is_some_and(|subtype| read_value(doc, subtype, |value| value.as_name() == Some(expected)))
}

/// The annotation types (ISO 32000-2 Table 171).
const ANNOTATION_SUBTYPES: [&[u8]; 28] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Caret",
    b"Stamp",
    b"Ink",
    b"Popup",
    b"FileAttachment",
    b"Sound",
    b"Movie",
    b"Screen",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
    b"Watermark",
    b"3D",
    b"Redact",
    b"Projection",
    b"RichMedia",
];

/// Whether `d`, an entry of `/Annots` with `/Subtype` `kind`, says it is something other than an
/// annotation: its `/Type` is a name that isn't `/Annot` (an annotation's, "if present, shall be
/// Annot": ISO 32000-2 Table 166) and `kind` is no annotation type. A dictionary with an
/// annotation type is an annotation whatever its `/Type` says, since a viewer may still show it.
fn names_another_type(doc: &Document, d: &Dict, kind: &[u8]) -> bool {
    let other = d.get(b"Type").is_some_and(|t| doc.resolve(t).as_name().is_some_and(|n| n != b"Annot".as_slice()));
    other && !ANNOTATION_SUBTYPES.contains(&kind)
}

/// The pop-up `d` names (`/Popup`), when it is one: it goes with `d`. Anything else it might name
/// (a mark on another page, say) is left alone.
fn named_popup(doc: &Document, d: &Dict) -> Option<ObjRef> {
    let r = d.reference(b"Popup")?;
    doc.get(r).as_dict().is_some_and(|p| subtype(doc, p).as_deref() == Some(b"Popup")).then_some(r)
}

/// Every annotation the pages list. Compared before and after a removal, what is no longer listed
/// leaves the structure tree too ([`tags::drop_object_refs`]).
pub(crate) fn listed_annotations(doc: &Document) -> HashSet<ObjRef> {
    baya_pdf_model::pages(doc).iter().flat_map(|p| annots_of(doc, &p.dict)).filter_map(|a| a.as_ref()).collect()
}

/// Every redaction mark in the document, page by page.
pub fn marks(doc: &Document) -> Vec<Mark> {
    marks_checked(doc).0
}

/// [`marks`], and the 0-based page of each Redact annotation that has no readable area, which
/// [`apply`] refuses rather than skipping.
pub(crate) fn marks_checked(doc: &Document) -> (Vec<Mark>, Vec<usize>) {
    collect_marks(doc, &baya_pdf_model::pages(doc))
}

fn collect_marks(doc: &Document, pages: &[baya_pdf_model::Page]) -> (Vec<Mark>, Vec<usize>) {
    let mut marks = Vec::new();
    let mut unreadable = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        with_annots(doc, &page.dict, |entries| {
            for entry in entries {
                read_value(doc, entry, |object| {
                    let Some(dict) = object.as_dict().filter(|dict| annotation_is(doc, dict, b"Redact")) else { return };
                    if let Some(reference) = entry.as_ref()
                        && let Some(mark) = read_mark(doc, index, reference, dict)
                    {
                        marks.push(mark);
                    } else {
                        unreadable.push(index);
                    }
                });
            }
        });
    }
    (marks, unreadable)
}

fn read_mark(doc: &Document, page: usize, obj: ObjRef, dict: &Dict) -> Option<Mark> {
    let mut rects = quad_points(doc, dict)
        .into_iter()
        .map(|quad| {
            let [x0, y0, ..] = quad;
            quad.as_chunks::<2>().0[1..]
                .iter()
                .fold([x0, y0, x0, y0], |[left, bottom, right, top], &[x, y]| [left.min(x), bottom.min(y), right.max(x), top.max(y)])
        })
        .collect::<Vec<_>>();
    if rects.is_empty() {
        rects.push(rect_of(doc, dict.get(b"Rect"))?);
    }
    let overlay = dict
        .get(b"OverlayText")
        .and_then(|value| read_value(doc, value, |value| value.as_string().map(|string| string.to_text())))
        .unwrap_or_default();
    Some(Mark { page, obj, rects, fill: color(doc, dict, b"IC"), overlay, look: overlay_look(doc, dict) })
}

/// A page's content streams: (the references or inline objects as listed, their decoded data),
/// decoded within one page's [`craft_pdf::cos::DecodeBudget`].
pub(crate) fn page_streams(doc: &Document, page: &Dict, index: usize) -> Result<(Vec<Object>, Vec<Vec<u8>>), RedactError> {
    page_streams_within(doc, page, index, &mut craft_pdf::cos::DecodeBudget::page())
}

/// [`page_streams`], decoded against `budget`, which the walk of the page's forms then goes on
/// spending.
pub(crate) fn page_streams_within(
    doc: &Document,
    page: &Dict,
    index: usize,
    budget: &mut craft_pdf::cos::DecodeBudget,
) -> Result<(Vec<Object>, Vec<Vec<u8>>), RedactError> {
    let Some(entry) = page.get(b"Contents") else { return Ok((Vec::new(), Vec::new())) };
    read_value(doc, entry, |value| {
        let list: &[Object] = value.as_array().map_or_else(|| std::slice::from_ref(entry), Vec::as_slice);
        let mut content = Vec::with_capacity(list.len());
        for stream in list {
            let decoded = read_value(doc, stream, |value| match value {
                Object::Stream(stream) => budget.decode_strict(doc, stream).map_err(|_| RedactError::Unreadable(index + 1)),
                Object::Null => Ok(Vec::new()),
                _ => Err(RedactError::Unreadable(index + 1)),
            })?;
            content.push(decoded);
        }
        Ok((list.to_vec(), content))
    })
}

/// The nearest resource owner, caching common ancestry after a page's path has been read.
#[derive(Default)]
struct ResourceOrigins {
    known: HashMap<ObjRef, (Option<ObjRef>, usize)>,
}

impl ResourceOrigins {
    fn nearest(&mut self, doc: &Document, leaf: &Dict) -> Option<Option<ObjRef>> {
        const MAX_PARENTS: usize = 4096;
        let mut pending = leaf.reference(b"Parent");
        let mut path = Vec::new();
        let mut seen = HashSet::new();
        let (owner, distance) = loop {
            let Some(reference) = pending else { break (None, 0) };
            if let Some(&origin) = self.known.get(&reference) {
                break origin;
            }
            if path.len() >= MAX_PARENTS || !seen.insert(reference) {
                return None;
            }
            let value = doc.get(reference);
            let parent = value.as_dict()?;
            if parent.contains(b"Resources") {
                self.known.insert(reference, (Some(reference), 1));
                break (Some(reference), 1);
            }
            path.push(reference);
            pending = parent.reference(b"Parent");
        };
        let mut distance = distance;
        for reference in path.into_iter().rev() {
            distance += 1;
            self.known.insert(reference, (owner, distance));
        }
        (distance <= MAX_PARENTS).then_some(owner)
    }
}

struct ResourcePin {
    reference: ObjRef,
    new: bool,
}

fn localize_resources(doc: &mut Document, selected: &[usize]) -> Result<(), craft_pdf::cos::CosError> {
    let pages = baya_pdf_model::pages(doc);
    let selected: HashSet<_> = selected.iter().copied().collect();
    let mut pins = HashMap::<ObjRef, ResourcePin>::new();
    let mut pending = Vec::new();
    let mut other_sources = HashSet::new();
    let mut ambiguous = false;
    let mut origin = ResourceOrigins::default();
    for (index, page) in pages.iter().enumerate() {
        let Some(effective) = page.dict.get(b"Resources") else { continue };
        let current = doc.get(page.obj);
        let Some(leaf) = current.as_dict().filter(|dict| !dict.contains(b"Resources")) else { continue };
        let source = origin
            .nearest(doc, leaf)
            .flatten()
            .filter(|&reference| doc.get(reference).as_dict().and_then(|dict| dict.get(b"Resources")) == Some(effective));
        if !selected.contains(&index) {
            if let Some(owner) = source {
                other_sources.insert(owner);
            } else {
                ambiguous = true;
            }
            continue;
        }
        let reference = if let Some(source) = source {
            let pin = pins.entry(source).or_insert_with(|| match effective.as_ref() {
                Some(reference) => ResourcePin { reference, new: false },
                None => ResourcePin { reference: doc.add(effective.clone()), new: true },
            });
            pin.reference
        } else {
            effective.as_ref().unwrap_or_else(|| doc.add(effective.clone()))
        };
        pending.push((page.obj, reference));
    }
    for (page, reference) in pending {
        doc.update_dict(page, |dict| dict.set(b"Resources".to_vec(), Object::Ref(reference)))?;
    }
    let mut pins: Vec<_> = pins.into_iter().collect();
    pins.sort_unstable_by_key(|(reference, _)| (reference.num, reference.generation));
    for (owner, pin) in pins {
        match (ambiguous || other_sources.contains(&owner), pin.new) {
            (true, true) => doc.update_dict(owner, |dict| dict.set(b"Resources".to_vec(), Object::Ref(pin.reference)))?,
            (true, false) => {}
            (false, _) => doc.update_dict(owner, |dict| {
                dict.remove(b"Resources");
            })?,
        }
    }
    Ok(())
}

/// Apply every redaction mark (or only those on `pages`, 0-based). Irreversible for the saved
/// file; callers keep the previous document for undo.
///
/// # Errors
///
/// On any error `doc` is left as it was: the redaction runs on a copy (cheap: unchanged objects
/// are shared) that replaces `doc` only on success.
pub fn apply(doc: &mut Document, pages: Option<&[usize]>) -> Result<Report, RedactError> {
    let mut work = doc.clone();
    let report = apply_to(&mut work, pages)?;
    *doc = work;
    Ok(report)
}

// Shared appearance stream references can keep a removed annotation's pattern cell reachable
// from an unselected page. Collect only the appearance map and its state streams, not unrelated
// annotation data such as fonts or metadata.
fn appearance_refs(doc: &Document, annotation: &Dict) -> Option<HashSet<ObjRef>> {
    const MAX_REFERENCES: usize = 16_384;
    let mut references = HashSet::new();
    if let Some(appearance) = annotation.get(b"AP") {
        references.extend(appearance.as_ref());
        read_value(doc, appearance, |appearance| {
            let Some(appearance) = appearance.as_dict() else { return Some(()) };
            for key in [b"N", b"R", b"D"] {
                let Some(value) = appearance.get(key) else { continue };
                references.extend(value.as_ref());
                read_value(doc, value, |value| {
                    if let Object::Dict(states) = value {
                        for reference in states.iter().filter_map(|(_, stream)| stream.as_ref()) {
                            references.insert(reference);
                            if references.len() > MAX_REFERENCES {
                                return None;
                            }
                        }
                    }
                    Some(())
                })?;
            }
            Some(())
        })?;
    }
    Some(references)
}

/// [`apply`] without the copy: an error can leave `doc` part redacted.
fn apply_to(doc: &mut Document, pages: Option<&[usize]>) -> Result<Report, RedactError> {
    let images = craft_pdf::cos::ImageBudget::new(doc);
    apply_within(doc, pages, images)
}

/// [`apply_to`], its images decoded within `images`.
fn apply_within(doc: &mut Document, pages: Option<&[usize]>, images: craft_pdf::cos::ImageBudget) -> Result<Report, RedactError> {
    let source_pages = baya_pdf_model::pages(doc);
    let (marks, unreadable) = collect_marks(doc, &source_pages);
    let requested = pages.map(|pages| pages.iter().copied().collect::<HashSet<_>>());
    let selected = |page: usize| requested.as_ref().is_none_or(|pages| pages.contains(&page));
    let unreadable = unreadable.into_iter().filter(|&page| selected(page)).count();
    if unreadable != 0 {
        return Err(RedactError::UnreadableMark(unreadable));
    }
    let chosen: Vec<_> = marks.iter().filter(|mark| selected(mark.page)).collect();
    if chosen.is_empty() {
        return Err(RedactError::NothingToApply);
    }
    for mark in &chosen {
        if let Some(character) = baya_pdf_fonts::first_undrawable(&mark.overlay) {
            let target = format!("the overlay text of a redaction mark on page {}", mark.page + 1);
            let reason = baya_pdf_fonts::undrawable_message(&target, character);
            return Err(RedactError::Undrawable(format!(
                "{reason}; change or clear that mark's overlay text, then apply again (nothing was redacted)"
            )));
        }
    }

    let kept_before = globals::kept(doc)?;
    let mut remaining = overlay::MAX_BYTES;
    let plans: Vec<_> = chosen.chunk_by(|a, b| a.page == b.page).map(|marks| PagePlan::prepare(marks, &mut remaining)).collect::<Result<_, _>>()?;
    let selected_pages: Vec<_> = plans.iter().map(|plan| plan.page).collect();
    let shared_patterns = plans.iter().any(|plan| {
        source_pages
            .get(plan.page)
            .and_then(|page| page.dict.get(b"Resources"))
            .is_some_and(|value| read_value(doc, value, |resources| resources.as_dict().is_some_and(|dict| dict.contains(b"Pattern"))))
    });
    drop(source_pages);

    localize_resources(doc, &selected_pages)?;
    let pages = baya_pdf_model::pages(doc);
    let widget_owner = field_widgets(doc);
    let listed_before = listed_annotations(doc);
    let mut run = Applying {
        report: Report { marks: chosen.len(), pages: selected_pages.len(), ..Report::default() },
        doomed_fields: Vec::new(),
        doomed_xobjects: Vec::new(),
        retired_properties: Vec::new(),
        widget_owner,
        removed_text: Vec::new(),
        removed_cut: false,
        removed_room: interp::MAX_REMOVED_BYTES,
        removed_everywhere: HashSet::new(),
        images,
        removed_appearances: HashSet::new(),
        appearance_scan_limit: false,
        pruned_patterns: Vec::new(),
    };
    for plan in &plans {
        let page = pages.get(plan.page).ok_or(RedactError::AmbiguousPages)?;
        redact_page_content(doc, &mut run, plan.page, page, &plan.rects).map_err(|error| error.on_page(plan.page + 1))?;
        remove_page_annotations(doc, &mut run, plan.page, page, &plan.rects, plan.marks)?;
    }
    if run.images.refused() != 0 {
        return Err(RedactError::ImagesPastAllowance);
    }

    remove_related_elsewhere(doc, &mut run)?;
    remove_field_copies(doc, &mut run)?;
    let after = listed_annotations(doc);
    let gone = listed_before.difference(&after).copied().collect();
    run.report.tags += tags::drop_object_refs(doc, &gone)?;
    if baya_pdf_xfa::xfa_shape(doc).is_some() {
        let stripped = baya_pdf_xfa::strip(doc).map_err(|error| baya_pdf_edit::EditError::Invalid(error.to_string()))?;
        run.report.xfa_removed = !stripped.packets.is_empty();
    }

    let mut verify = Vec::with_capacity(plans.len());
    for plan in plans {
        if !plan.overlay.is_empty() {
            run.report.overlays.push(baya_pdf_edit::stamp_redaction(doc, plan.page, "Redaction", plan.overlay)?);
        }
        verify.push((plan.page, plan.rects));
    }
    interp::unlink_doomed(doc, &run.doomed_xobjects, &run.retired_properties)?;
    interp::unlink_pruned_patterns(doc, &run.pruned_patterns)?;
    verify_applied_pages(doc, &verify, &selected_pages, &run, shared_patterns)?;

    let scrubbed = metadata::scrub(doc, &run.removed_text, !run.removed_cut)?;
    run.report.metadata = scrubbed.removed;
    run.report.identification = scrubbed.identification;
    run.report.images_restored = globals::unshare(doc, &kept_before, &mut run.images)?;
    run.report.still_holding = elsewhere::find(doc, &run.removed_text, !run.removed_cut);
    doc.require_full_save_with_new_id();
    Ok(run.report)
}

struct PagePlan<'a> {
    page: usize,
    marks: &'a [&'a Mark],
    rects: Vec<[f64; 4]>,
    overlay: Vec<u8>,
}

impl<'a> PagePlan<'a> {
    fn prepare(marks: &'a [&'a Mark], remaining: &mut usize) -> Result<Self, RedactError> {
        let page = marks.first().ok_or(RedactError::NothingToApply)?.page;
        let rects = marks.iter().flat_map(|mark| mark.rects.iter().copied()).collect();
        let overlay = overlay::content(marks, remaining)?;
        Ok(Self { page, marks, rects, overlay })
    }
}

fn field_widgets(doc: &Document) -> HashMap<ObjRef, ObjRef> {
    let mut owner = HashMap::new();
    for field in baya_pdf_forms::fields(doc) {
        for widget in field.widgets {
            owner.entry(widget.obj).or_insert(field.obj);
        }
    }
    owner
}

fn remove_related_elsewhere(doc: &mut Document, run: &mut Applying) -> Result<(), RedactError> {
    if run.removed_everywhere.is_empty() {
        return Ok(());
    }

    /// Each entry is captured once. An edge from its parent or an already removed object
    /// to this slot is enough to remove it.
    struct Slot {
        page: usize,
        entry: usize,
        object: Option<ObjRef>,
        reply: Option<ObjRef>,
    }

    let pages = baya_pdf_model::pages(doc);
    let mut annotations = Vec::with_capacity(pages.len());
    let mut slots = Vec::new();
    let mut followers: HashMap<ObjRef, Vec<usize>> = HashMap::new();
    let mut listed: HashMap<ObjRef, Vec<usize>> = HashMap::new();
    for (page_index, page) in pages.iter().enumerate() {
        let entries = annots_of(doc, &page.dict);
        for (index, object) in entries.iter().enumerate() {
            read_value(doc, object, |value| {
                let Some(dict) = value.as_dict() else { return };
                let object = object.as_ref();
                let parent = dict.reference(b"Parent");
                let reply = if annotation_is(doc, dict, b"Widget") { None } else { dict.reference(b"IRT") };
                let slot = slots.len();
                for cause in parent.into_iter().chain(reply) {
                    followers.entry(cause).or_default().push(slot);
                }
                if let Some(reference) = object {
                    listed.entry(reference).or_default().push(slot);
                }
                slots.push(Slot { page: page_index, entry: index, object, reply });
            });
        }
        annotations.push(entries);
    }

    let mut roots: Vec<_> = run.removed_everywhere.iter().copied().collect();
    roots.sort_unstable_by_key(|reference| (reference.num, reference.generation));
    let mut queue: VecDeque<_> = roots.into();
    let mut removed: Vec<Vec<bool>> = annotations.iter().map(|entries| vec![false; entries.len()]).collect();
    while let Some(reference) = queue.pop_front() {
        let links = followers.get(&reference).into_iter().flatten().chain(listed.get(&reference).into_iter().flatten());
        for &index in links {
            let slot = &slots[index];
            if std::mem::replace(&mut removed[slot.page][slot.entry], true) {
                continue;
            }
            let object = &annotations[slot.page][slot.entry];
            read_value(doc, object, |value| {
                let Some(dict) = value.as_dict() else { return };
                run.record_appearance(doc, dict);
                let is_reply = slot.reply.is_some_and(|parent| run.removed_everywhere.contains(&parent));
                if let Some(child) = slot.object {
                    if run.removed_everywhere.insert(child) {
                        queue.push_back(child);
                        run.report.annotations += usize::from(is_reply);
                    }
                } else {
                    run.report.annotations += usize::from(is_reply);
                    if let Some(popup) = named_popup(doc, dict)
                        && run.removed_everywhere.insert(popup)
                    {
                        queue.push_back(popup);
                    }
                }
            });
        }
    }

    for ((page, entries), removed) in pages.iter().zip(annotations).zip(removed) {
        if removed.iter().any(|&flag| flag) {
            let kept = entries.into_iter().zip(removed).filter_map(|(entry, removed)| (!removed).then_some(entry)).collect();
            write_annotations(doc, page.obj, kept)?;
        }
    }
    Ok(())
}

fn remove_field_copies(doc: &mut Document, run: &mut Applying) -> Result<(), RedactError> {
    if run.doomed_fields.is_empty() {
        return Ok(());
    }
    let doomed: HashSet<_> = run.doomed_fields.iter().copied().collect();
    for &reference in &run.doomed_fields {
        match baya_pdf_forms::delete_field_object(doc, reference) {
            Ok(()) => run.report.fields += 1,
            Err(baya_pdf_forms::FormError::NoSuchField(_)) => {}
            Err(error) => return Err(error.into()),
        }
    }
    for page in baya_pdf_model::pages(doc) {
        let mut annotations = annots_of(doc, &page.dict);
        let before = annotations.len();
        annotations.retain(|entry| !matches!(entry, Object::Dict(dict) if dict.reference(b"Parent").is_some_and(|owner| doomed.contains(&owner))));
        if before != annotations.len() {
            run.report.annotations += before - annotations.len();
            write_annotations(doc, page.obj, annotations)?;
        }
    }
    Ok(())
}

fn verify_applied_pages(
    doc: &mut Document,
    selected: &[(usize, Vec<[f64; 4]>)],
    selected_pages: &[usize],
    run: &Applying,
    shared_patterns: bool,
) -> Result<(), RedactError> {
    let finished = baya_pdf_model::pages(doc);
    let overlays: HashSet<_> = run.report.overlays.iter().copied().collect();
    let mut residue = 0usize;
    for (index, rects) in selected {
        let page = finished.get(*index).ok_or(RedactError::AmbiguousPages)?;
        let mut budget = craft_pdf::cos::DecodeBudget::page();
        let (references, streams) = page_streams_within(doc, &page.dict, *index, &mut budget)?;
        let stream_data = references
            .into_iter()
            .zip(streams)
            .filter_map(|(object, data)| (!object.as_ref().is_some_and(|r| overlays.contains(&r))).then_some(data))
            .collect::<Vec<_>>();
        let mut scratch = Report::default();
        let mut images = craft_pdf::cos::ImageBudget::with_work(0);
        let mut scope = Scope::new(rects, Mode::Verify, &mut scratch, budget, &mut images);
        let resources = with_resources(doc, &page.dict, Clone::clone);
        residue = residue.saturating_add(process(doc, &mut scope, &stream_data, &resources, craft_pdf::cos::content::Matrix::IDENTITY).residue);
    }
    if residue != 0 {
        return Err(RedactError::Residue(residue));
    }
    let shared_appearances = run.appearance_scan_limit
        || (!run.removed_appearances.is_empty()
            && finished.iter().enumerate().any(|(index, page)| {
                selected_pages.binary_search(&index).is_err()
                    && with_annots(doc, &page.dict, |annotations| {
                        annotations.iter().any(|annotation| {
                            read_value(doc, annotation, |object| {
                                object
                                    .as_dict()
                                    .is_some_and(|dict| appearance_refs(doc, dict).is_none_or(|refs| !refs.is_disjoint(&run.removed_appearances)))
                            })
                        })
                    })
            }));
    let pages = if shared_patterns || shared_appearances { (0..finished.len()).collect::<Vec<_>>() } else { selected_pages.to_vec() };
    pattern_guard::check(doc, &pages, shared_patterns || !run.pruned_patterns.is_empty())?;
    let first_page = selected_pages.first().map_or(1, |page| page + 1);
    pattern_guard::check_pruned_unreachable(doc, &run.pruned_patterns, first_page)
}

fn write_annotations(doc: &mut Document, page: ObjRef, annotations: Vec<Object>) -> Result<(), RedactError> {
    doc.update_dict(page, |dict| {
        if annotations.is_empty() {
            dict.remove(b"Annots");
        } else {
            dict.set(b"Annots".to_vec(), Object::Array(annotations));
        }
    })?;
    Ok(())
}

fn with_resources<T>(doc: &Document, page: &Dict, read: impl FnOnce(&Dict) -> T) -> T {
    match page.get(b"Resources") {
        Some(resources) => read_value(doc, resources, |value| match value.as_dict() {
            Some(dict) => read(dict),
            None => read(&Dict::new()),
        }),
        None => read(&Dict::new()),
    }
}

/// What applying the marks collects across pages.
struct Applying {
    report: Report,
    doomed_fields: Vec<ObjRef>,
    /// The original image and form XObjects the rewrite drops or replaces, on any page.
    doomed_xobjects: Vec<ObjRef>,
    retired_properties: Vec<Object>,
    widget_owner: HashMap<ObjRef, ObjRef>,
    removed_everywhere: HashSet<ObjRef>,
    /// The text of the removed glyphs, for the metadata check at the end.
    removed_text: Vec<String>,
    /// Some removed text was too long to keep whole for that check.
    removed_cut: bool,
    /// Bytes of removed text later pages may still keep (`interp::MAX_REMOVED_BYTES` for the
    /// document).
    removed_room: usize,
    /// What clearing images may spend, across the run's pages.
    images: craft_pdf::cos::ImageBudget,
    /// Appearance streams of the annotations removed, on any page: one shared with a kept
    /// annotation keeps a pruned pattern's cell reachable (see `pattern_guard`).
    removed_appearances: HashSet<ObjRef>,
    /// Too many appearance references to track: the pattern guard inspects every page.
    appearance_scan_limit: bool,
    /// Pattern objects pruned from a page's resources, which page-tree nodes may still name.
    pruned_patterns: Vec<ObjRef>,
}

impl Applying {
    fn record_appearance(&mut self, doc: &Document, annotation: &Dict) {
        if self.appearance_scan_limit {
            return;
        }
        if let Some(references) = appearance_refs(doc, annotation) {
            self.removed_appearances.extend(references);
            if self.removed_appearances.len() <= 16_384 {
                return;
            }
        }
        self.appearance_scan_limit = true;
        self.removed_appearances.clear();
    }
}

/// Whether a stream's `/PCHeaderFooter` entry `v` records the same header and footer as one of
/// the entries taken off redacted streams (`raw`, and those of them that decode, `decoded`).
fn same_settings(doc: &Document, raw: &[Object], decoded: &[baya_pdf_edit::HeaderFooter], v: &Object) -> bool {
    let value = doc.resolve(v);
    raw.iter().any(|r| *doc.resolve(r) == *value) || baya_pdf_edit::recorded_header_footer(doc, v).is_some_and(|hf| decoded.contains(&hf))
}

/// Step 1 for one page: rewrites its content so nothing readable stays under a mark, and cleans the tags it no longer shows.
fn redact_page_content(
    doc: &mut Document,
    applying: &mut Applying,
    pi: usize,
    page: &baya_pdf_model::Page,
    rects: &[[f64; 4]],
) -> Result<(), RedactError> {
    let Applying { report, doomed_xobjects, retired_properties, removed_text, removed_cut, removed_room, images, pruned_patterns, .. } = applying;
    use craft_pdf::cos::content::{Matrix, Pieces};
    let mut budget = craft_pdf::cos::DecodeBudget::page();
    let (mut refs, mut content) = page_streams_within(doc, &page.dict, pi, &mut budget)?;
    let original_resources = with_resources(doc, &page.dict, Clone::clone);
    let outcome = {
        let mut scope = Scope::new(rects, Mode::Apply, report, budget, images).with_removed_room(*removed_room);
        let outcome = process(doc, &mut scope, &content, &original_resources, Matrix::IDENTITY);
        scope.flush();
        removed_text.append(&mut scope.removed_text);
        *removed_cut |= scope.removed_cut;
        *removed_room = scope.removed_room;
        budget = scope.into_budget();
        outcome
    };
    if let Some(error) = outcome.error {
        return Err(error);
    }
    if outcome.vertical {
        return Err(RedactError::VerticalText(pi + 1));
    }
    if outcome.dropped_codes {
        return Err(RedactError::DroppedCodespace(pi + 1));
    }
    if outcome.ambiguous || outcome.unparsed || outcome.streams.len() > refs.len() {
        return Err(RedactError::Unreadable(pi + 1));
    }
    doomed_xobjects.extend(outcome.doomed);
    retired_properties.extend(outcome.retired_properties);

    let replace_objects = !outcome.xobjects.is_empty() || !outcome.replaced.is_empty();
    let rewrite = replace_objects || outcome.streams.iter().any(Option::is_some);
    if rewrite {
        let original = Pieces::join(&content);
        let mut removed_headers = Vec::new();
        for ((reference, stored), change) in refs.iter_mut().zip(&mut content).zip(outcome.streams) {
            let Some(replacement) = change else { continue };
            let mut dict = read_value(doc, reference, |value| match value {
                Object::Stream(stream) => stream.dict.clone(),
                _ => Dict::new(),
            });
            for key in [b"Length".as_slice(), b"PCAdded"] {
                dict.remove(key);
            }
            removed_headers.extend(dict.remove(b"PCHeaderFooter"));
            *reference = Object::Ref(doc.add(Object::Stream(Stream::flate(dict, &replacement))));
            *stored = replacement;
        }
        strip_matching_headers(doc, &mut refs, &removed_headers);
        let mut resources = original_resources.clone();
        if replace_objects {
            let mut objects =
                resources.get(b"XObject").and_then(|value| read_value(doc, value, |value| value.as_dict().cloned())).unwrap_or_default();
            for (name, reference) in outcome.xobjects {
                objects.set(name, Object::Ref(reference));
            }
            interp::prune(doc, &mut budget, &mut objects, &outcome.replaced, &content)?;
            resources.set(b"XObject".to_vec(), Object::Dict(objects));
        }

        let painted = if outcome.keeps_all_patterns { &outcome.patterns_seen } else { &outcome.patterns_painted };
        report.patterns_removed += interp::prune_patterns(doc, &mut resources, &outcome.patterns_seen, painted, pruned_patterns);
        retired_properties.extend(interp::prune_properties(doc, &mut budget, &mut resources, &content)?);
        type3::prune_type3_from_resources(doc, &mut budget, &mut resources, &content, Some(&page.dict))?;
        doc.update_dict(page.obj, |dict| {
            dict.set(b"Contents".to_vec(), Object::Array(refs));
            dict.set(b"Resources".to_vec(), Object::Dict(resources));
        })?;
        let updated = Pieces::join(&content);
        let (changed, empty) = tags::touched(doc, &original_resources, original.data(), updated.data());
        report.tags += tags::clean(doc, page.obj, None, &changed, &empty)?;
    }
    for (old, new, changed, empty) in outcome.tag_changes {
        report.tags += tags::clean(doc, page.obj, Some((old, new)), &changed, &empty)?;
    }
    Ok(())
}

fn strip_matching_headers(doc: &mut Document, streams: &mut [Object], removed: &[Object]) {
    if removed.is_empty() {
        return;
    }
    let decoded = removed.iter().filter_map(|value| baya_pdf_edit::recorded_header_footer(doc, value)).collect::<Vec<_>>();
    for reference in streams {
        let Some(mut copy) = read_value(doc, reference, |value| match value {
            Object::Stream(stream) if stream.dict.get(b"PCHeaderFooter").is_some_and(|value| same_settings(doc, removed, &decoded, value)) => {
                Some(stream.clone())
            }
            _ => None,
        }) else {
            continue;
        };
        copy.dict.remove(b"PCHeaderFooter");
        *reference = Object::Ref(doc.add(Object::Stream(copy)));
    }
}

/// Step 2 for one page: the marks, and whatever lies under them (with their pop-ups).
fn remove_page_annotations(
    doc: &mut Document,
    applying: &mut Applying,
    pi: usize,
    page: &baya_pdf_model::Page,
    rects: &[[f64; 4]],
    page_marks: &[&Mark],
) -> Result<(), RedactError> {
    struct Relationship {
        reference: Option<ObjRef>,
        parent: Option<ObjRef>,
        popup: Option<ObjRef>,
    }
    let object = doc.get(page.obj);
    let annotations = object.as_dict().map_or_else(Vec::new, |dict| annots_of(doc, dict));
    let marks: HashSet<_> = page_marks.iter().map(|mark| mark.obj).collect();
    let mut relationships = Vec::with_capacity(annotations.len());
    let mut replies: HashMap<ObjRef, Vec<usize>> = HashMap::new();
    let mut remove = HashSet::new();
    let mut queue = VecDeque::new();
    let mut inline = vec![false; annotations.len()];
    let mut fields: HashSet<_> = applying.doomed_fields.iter().copied().collect();
    for (index, entry) in annotations.iter().enumerate() {
        let reference = entry.as_ref();
        let relationship = read_value(doc, entry, |value| -> Result<Option<Relationship>, RedactError> {
            let Some(dict) = value.as_dict() else { return Ok(None) };
            let kind = subtype(doc, dict).unwrap_or_default();
            if kind != b"Widget"
                && let Some(parent) = dict.reference(b"IRT")
            {
                replies.entry(parent).or_default().push(index);
            }
            let relationship = Relationship { reference, parent: dict.reference(b"Parent"), popup: named_popup(doc, dict) };
            let under_mark = match kind.as_slice() {
                b"Redact" => reference.is_some_and(|reference| marks.contains(&reference)),
                b"Popup" => false,
                _ if names_another_type(doc, dict, &kind) => false,
                _ => {
                    let bounds = rect_of(doc, dict.get(b"Rect")).ok_or(RedactError::UnreadableAnnotation { page: pi + 1, annotation: index + 1 })?;
                    rects.iter().any(|&mark| craft_pdf::cos::content::overlaps(mark, bounds, 0.0))
                }
            };
            if under_mark {
                if let Some(reference) = reference {
                    if remove.insert(reference) {
                        queue.push_back(reference);
                    }
                } else {
                    inline[index] = true;
                }
                if kind == b"Widget" {
                    let owner = reference.and_then(|r| applying.widget_owner.get(&r).copied()).or(relationship.parent);
                    if let Some(owner) = owner
                        && fields.insert(owner)
                    {
                        applying.doomed_fields.push(owner);
                    }
                } else if kind != b"Redact" {
                    applying.report.annotations += 1;
                }
            }
            Ok(Some(relationship))
        })?;
        relationships.push(relationship);
    }
    while let Some(removed) = queue.pop_front() {
        for &index in replies.get(&removed).into_iter().flatten() {
            let Some(related) = &relationships[index] else { continue };
            let added = if let Some(reference) = related.reference {
                if remove.insert(reference) {
                    queue.push_back(reference);
                    true
                } else {
                    false
                }
            } else {
                !std::mem::replace(&mut inline[index], true)
            };
            applying.report.annotations += usize::from(added);
        }
    }
    let mut going = remove.clone();
    for (index, relation) in relationships.iter().enumerate() {
        let Some(relation) = relation else { continue };
        if relation.reference.map_or(inline[index], |reference| remove.contains(&reference)) {
            going.extend(relation.popup);
        }
        if relation.parent.is_some_and(|parent| remove.contains(&parent)) {
            if let Some(reference) = relation.reference {
                going.insert(reference);
            } else {
                inline[index] = true;
            }
        }
    }
    applying.removed_everywhere.extend(going.iter().copied());
    let mut kept = Vec::with_capacity(annotations.len());
    for (index, entry) in annotations.into_iter().enumerate() {
        if entry.as_ref().map_or(inline[index], |reference| going.contains(&reference)) {
            read_value(doc, &entry, |object| {
                if let Some(dict) = object.as_dict() {
                    applying.record_appearance(doc, dict);
                }
            });
        } else {
            kept.push(entry);
        }
    }
    write_annotations(doc, page.obj, kept)
}

/// Remove redaction marks without applying them (`None` = all), with their replies and pop-ups as
/// deleting a comment does: a reply left behind would keep its mark in the file through `/IRT`.
/// Returns how many marks went.
pub fn clear_marks(doc: &mut Document, pages: Option<&[usize]>) -> Result<usize, RedactError> {
    let selected = pages.map(|pages| pages.iter().copied().collect::<HashSet<_>>());
    let targets: HashSet<_> =
        marks(doc).into_iter().filter(|mark| selected.as_ref().is_none_or(|pages| pages.contains(&mark.page))).map(|mark| mark.obj).collect();
    if targets.is_empty() {
        return Err(RedactError::NothingToApply);
    }
    let pages = baya_pdf_model::pages(doc);
    let listed: Vec<_> = pages.iter().flat_map(|page| annots_of(doc, &page.dict)).collect();
    let doomed = baya_pdf_annot::with_replies_and_popups(doc, &listed, targets.iter().copied());
    for page in pages {
        // Shared indirect annotation arrays can change as an earlier page is cleaned.
        let entries = annots_of(doc, &page.dict);
        let kept = entries.iter().filter(|entry| !baya_pdf_annot::goes_with(doc, entry, &doomed)).cloned().collect();
        let kept = baya_pdf_annot::release_members(doc, kept, &doomed)?;
        if kept != entries {
            baya_pdf_annot::set_annots(doc, page.obj, kept)?;
        }
    }
    Ok(targets.len())
}

/// `o` with a chain of references followed, as a viewer follows it, to at most 16 links (so a
/// reference cycle ends): hidden-layer state must not escape classification through one.
pub(crate) fn resolve_chain(doc: &craft_pdf::cos::Document, o: &craft_pdf::cos::Object) -> std::sync::Arc<craft_pdf::cos::Object> {
    let mut o = doc.resolve(o);
    for _ in 0..16 {
        if !matches!(*o, craft_pdf::cos::Object::Ref(_)) {
            break;
        }
        o = doc.resolve(&o);
    }
    o
}

/// The name to save a document under after [`apply`]: `_Redacted` before the extension, as
/// Acrobat appends it ("contract.pdf" gives "contract_Redacted.pdf"). The `.pdf` extension is
/// matched in any letter case. A name that already ends in `_Redacted` keeps it once.
pub fn redacted_file_name(name: &str) -> String {
    let base = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("pdf") => stem,
        _ => name,
    };
    let mut destination = String::with_capacity(base.len() + "_Redacted.pdf".len());
    destination.push_str(base);
    if !base.ends_with("_Redacted") {
        destination.push_str("_Redacted");
    }
    destination.push_str(".pdf");
    destination
}
