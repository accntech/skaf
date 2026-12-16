use super::create::{finite, num_array};
use super::lookup::{annot_dict, page_refs, read_value, with_annots};
use super::modify::refuse_foreign_text;
use super::types::NOTE_SIZE;
use super::{AnnotError, Dict, Document, ObjRef, Object, Stream, appearance};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

/// (Re)generate `/AP /N` for the annotation `r` from its dictionary, for an edit that keeps its
/// text (a restyle, a new size or colour).
///
/// A comment whose text the standard fonts can't draw, with an appearance another program drew
/// (with a font that has those characters), keeps that appearance: redrawing it would put `?` in
/// their place, so the edit is refused (`AnnotError::Undrawable`). One Baya PDF drew with `?`
/// (marked `baya_pdf_fonts::UNDRAWN_MARK`) is redrawn.
pub fn set_appearance(doc: &mut Document, r: ObjRef) -> Result<(), AnnotError> {
    let dict = annot_dict(doc, r);
    refuse_foreign_text(doc, &dict)?;
    replace_existing(doc, r, dict)
}

/// Restore the previous dictionary when a prepared edit cannot be drawn.
pub(crate) fn redraw_or_restore(doc: &mut Document, r: ObjRef, before: Dict) -> Result<(), AnnotError> {
    set_appearance(doc, r).inspect_err(|_| doc.set(r, Object::Dict(before)))
}

fn replace_existing(doc: &mut Document, r: ObjRef, dict: Dict) -> Result<(), AnnotError> {
    let crop = appearance::is_drawn_from_points(&dict).then(|| page_box_listing(doc, r)).flatten();
    let built = prepare(doc, &dict, crop)
        .ok_or_else(|| AnnotError::Unsupported(String::from_utf8_lossy(dict.name(b"Subtype").unwrap_or_default()).into_owned()))?;
    replace_built(doc, r, dict, built);
    Ok(())
}

fn prepare(doc: &Document, dict: &Dict, crop: Option<[f64; 4]>) -> Option<Built> {
    let inline = with_direct_values(doc, dict);
    let stream = build_appearance(doc, dict, &inline, crop)?;
    Some(Built::new(stream, &inline))
}

/// Whether [`set_appearance`] can draw the annotation `d`: read as the display reads it, with
/// references followed and the same fallback. Edits check this before changing anything.
pub(crate) fn can_draw(doc: &Document, d: &Dict) -> bool {
    build_appearance(doc, d, &with_direct_values(doc, d), None).is_some()
}

/// The appearance for `d`, an annotation that page `page` lists, built but not stored: with
/// [`add_built`], [`set_appearance`] in two halves, so an edit can refuse before it changes
/// anything. `None` when it can't be drawn.
pub(crate) fn build_listed_by(doc: &Document, d: &Dict, page: ObjRef) -> Option<Built> {
    if appearance::is_drawn_from_points(d) { prepare(doc, d, Some(page_with_inherited_boxes(doc, page).crop(doc))) } else { prepare(doc, d, None) }
}

/// Attach a prepared appearance to a new annotation before assigning its object reference.
pub(crate) fn add_built(doc: &mut Document, mut d: Dict, built: Built) -> ObjRef {
    put_appearance(doc, &mut d, built);
    doc.add(Object::Dict(d))
}

/// The visible region (`Page::crop`) of the page that lists `r` among its annotations: the page
/// its `/P` names when that page lists it, read up its own `/Parent` chain, else the first page
/// of the tree that lists it. An annotation is listed by one page only (ISO 32000-2 §12.5.2), so
/// both find the same page, and the first reads one page instead of walking the whole tree for
/// every comment redrawn.
fn page_box_listing(doc: &Document, r: ObjRef) -> Option<[f64; 4]> {
    let lists = |page| with_annots(doc, page, |entries| entries.iter().any(|entry| entry.as_ref() == Some(r)));
    if let Some(page) = doc.get(r).as_dict().and_then(|dict| dict.reference(b"P")).filter(|p| lists(*p)) {
        return Some(page_with_inherited_boxes(doc, page).crop(doc));
    }
    baya_pdf_model::pages(doc).into_iter().find(|p| lists(p.obj)).map(|p| p.crop(doc))
}

/// The page `page` with the `/MediaBox` and `/CropBox` it inherits from its ancestors filled in
/// (ISO 32000-2 §7.7.3.4), enough for [`baya_pdf_model::Page::crop`]. Follows at most 64
/// `/Parent` links and stops at a loop.
fn page_with_inherited_boxes(doc: &Document, page: ObjRef) -> baya_pdf_model::Page {
    let mut dict = Dict::new();
    let mut seen = HashSet::new();
    let mut up = Some(page);
    while let Some(node) = up {
        if seen.len() > 64 || !seen.insert(node) {
            break;
        }
        let obj = doc.get(node);
        let Some(d) = obj.as_dict() else { break };
        for key in [&b"MediaBox"[..], b"CropBox"] {
            if !dict.contains(key)
                && let Some(v) = d.get(key)
            {
                dict.set(key.to_vec(), v.clone());
            }
        }
        if dict.contains(b"MediaBox") && dict.contains(b"CropBox") {
            break;
        }
        up = d.reference(b"Parent");
    }
    baya_pdf_model::Page { obj: page, dict }
}

/// Draw the appearance for an annotation dictionary on a page whose visible region is `page`
/// (used by annotations drawn through points of their own, [`appearance::build_on_page`]): the
/// expensive half of [`set_appearance`]. `direct` is `d` with references followed
/// ([`with_direct_values`]). Pure from the dictionary, the objects it points at and the page, so
/// [`AppearanceCache`] can reuse it.
fn build_appearance(doc: &Document, d: &Dict, direct: &Dict, page: Option<[f64; 4]>) -> Option<Stream> {
    let mut rendered = appearance::build_on_page(doc, direct, page)
        .or_else(|| if std::ptr::eq(direct, d) { None } else { appearance::build_on_page(doc, d, page) })?;
    let saved_matrix =
        || {
            d.get(b"PCPicture")?;
            read_value(doc, d.get(b"AP")?, |ap| {
                read_value(doc, ap.as_dict()?.get(b"N")?, |normal| {
                    if let Object::Stream(stream) = normal { stream.dict.get(b"Matrix").cloned() } else { None }
                })
            })
        };
    if let Some(matrix) = saved_matrix() {
        rendered.dict.set(b"Matrix".to_vec(), matrix);
    }
    Some(rendered)
}

/// Entries that link the annotation to other objects rather than describe how it looks: left as
/// references by [`with_direct_values`].
const LINK_KEYS: [&[u8]; 5] = [b"P", b"Popup", b"IRT", b"Parent", b"AP"];

/// How deep inside an entry [`with_direct_values`] follows references: `/InkList` is an array of
/// arrays, `/Border` may end in a dash array.
const INLINE_DEPTH: usize = 4;

/// Values [`with_direct_values`] copies out of referenced arrays and dictionaries, or walks
/// before finding one too large to copy, for one annotation, so a file can't have a large object
/// copied or scanned for every entry that points at it.
pub(crate) const INLINE_BUDGET: usize = 1 << 16;

/// Values copied or walked for all the annotations one display pass draws
/// ([`with_missing_appearances_cached`]), so a large object that many annotations point at is
/// not copied, or scanned and found too large, for each of them without bound. Past it,
/// references are left as they are.
pub(crate) const PASS_BUDGET: usize = 1 << 22;

/// `d` with the references among the values [`appearance::build`] reads followed. Any value may be
/// given by reference (ISO 32000-2 §7.3.10): a border style dictionary (`/BS 5 0 R`, Table 168), a
/// colour, `/RD`, `/CL`, a `/W` inside `/BS`. The builder reads only direct values (apart from
/// `/QuadPoints`, which it resolves itself), so it draws from this copy. The entries in
/// [`LINK_KEYS`] and streams stay references; past [`INLINE_DEPTH`] levels or [`INLINE_BUDGET`]
/// copied values a reference is left as it is, which the builder treats as unreadable. `d` itself
/// when nothing is a reference.
pub(crate) fn with_direct_values<'d>(doc: &Document, d: &'d Dict) -> Cow<'d, Dict> {
    with_direct_values_within(doc, d, &mut INLINE_BUDGET.clone())
}

pub(crate) fn with_direct_values_within<'d>(doc: &Document, d: &'d Dict, pass: &mut usize) -> Cow<'d, Dict> {
    let allowed = INLINE_BUDGET.min(*pass);
    if allowed == 0 {
        return Cow::Borrowed(d);
    }
    let mut resolver = DirectValues { doc, remaining: allowed, denied: HashSet::new() };
    let mut out = Cow::Borrowed(d);
    for (key, value) in d.iter().filter(|(key, _)| !LINK_KEYS.contains(&key.as_slice())) {
        if let Some(local) = resolver.expand(value, INLINE_DEPTH) {
            out.to_mut().set(key.clone(), local);
        }
        if resolver.remaining == 0 {
            break;
        }
    }
    *pass -= allowed - resolver.remaining;
    out
}

/// Charge the object and its direct descendants against a shared credit balance.
/// Check a container's immediate size before descending and cap the nesting eligible
/// for a subsequent clone.
fn charge(value: &Object, remaining: &mut usize, depth: usize) -> bool {
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    match value {
        Object::Array(values) => depth != 0 && values.len() <= *remaining && values.iter().all(|value| charge(value, remaining, depth - 1)),
        Object::Dict(values) => depth != 0 && values.len() <= *remaining && values.iter().all(|(_, value)| charge(value, remaining, depth - 1)),
        _ => true,
    }
}

struct DirectValues<'a> {
    doc: &'a Document,
    remaining: usize,
    denied: HashSet<ObjRef>,
}

impl DirectValues<'_> {
    fn expand(&mut self, value: &Object, depth: usize) -> Option<Object> {
        if self.remaining == 0 {
            return None;
        }
        if let Some(reference) = value.as_ref() {
            if self.denied.contains(&reference) {
                return None;
            }
            let source = self.doc.resolve(value);
            if !charge(&source, &mut self.remaining, 64) || matches!(&*source, Object::Stream(_) | Object::Ref(_)) {
                self.denied.insert(reference);
                return None;
            }
            return Some(self.expand_children(&source, depth).unwrap_or_else(|| (*source).clone()));
        }
        self.expand_children(value, depth)
    }

    fn expand_children(&mut self, value: &Object, depth: usize) -> Option<Object> {
        let depth = depth.checked_sub(1)?;
        match value {
            Object::Array(values) => {
                let mut result = Cow::Borrowed(values);
                for (index, value) in values.iter().enumerate() {
                    if let Some(new) = self.expand(value, depth) {
                        result.to_mut()[index] = new;
                    }
                    if self.remaining == 0 {
                        break;
                    }
                }
                match result {
                    Cow::Owned(result) => Some(Object::Array(result)),
                    Cow::Borrowed(_) => None,
                }
            }
            Object::Dict(values) => {
                let mut result = Cow::Borrowed(values);
                for (key, value) in values.iter() {
                    if let Some(new) = self.expand(value, depth) {
                        result.to_mut().set(key.clone(), new);
                    }
                    if self.remaining == 0 {
                        break;
                    }
                }
                match result {
                    Cow::Owned(result) => Some(Object::Dict(result)),
                    Cow::Borrowed(_) => None,
                }
            }
            _ => None,
        }
    }
}

/// A built appearance and what storing it needs from the dictionary it was drawn from, read
/// with references followed, so a cached one is stored without following them again.
#[derive(Clone, Debug)]
pub(crate) struct Built {
    stream: Stream,
    /// The first character the standard fonts can't draw (it came out as `?`).
    missing: Option<char>,
    /// A note's or attachment's `/Rect`, as written.
    rect: Option<[f64; 4]>,
    /// Points (/QuadPoints, /L, /Vertices, /InkList) past /Rect: its appearance covers them, so
    /// /Rect does too.
    markup_rect: Option<[f64; 4]>,
}

impl Built {
    fn new(stream: Stream, direct: &Dict) -> Self {
        let subtype = direct.name(b"Subtype");
        let rect = match subtype {
            Some(b"Text" | b"FileAttachment") => appearance::numbers(direct, b"Rect"),
            _ => None,
        };
        let missing = appearance::undrawable_text(direct).map(|(_, glyph)| glyph);
        let markup_rect = appearance::widened_rect(direct, &stream);
        Self { stream, missing, rect, markup_rect }
    }
}

pub(crate) fn replace_built(doc: &mut Document, r: ObjRef, mut d: Dict, built: Built) {
    put_appearance(doc, &mut d, built);
    doc.set(r, Object::Dict(d));
}

fn put_appearance(doc: &mut Document, d: &mut Dict, built: Built) {
    let Built { mut stream, missing, rect, markup_rect } = built;
    // A text box's Thai glyphs are streams of their own.
    baya_pdf_fonts::shaped_text::store_streams(doc, &mut stream.dict);
    let ap = doc.add(Object::Stream(stream));
    // A copy (a shared /AP is left alone) that keeps unknown entries; the old down and rollover
    // appearances would show the previous look on press or hover, so they go with the old /N.
    let mut apd = d.get(b"AP").map(|a| doc.resolve(a)).and_then(|a| a.as_dict().cloned()).unwrap_or_default();
    apd.remove(b"D");
    apd.remove(b"R");
    apd.set(b"N".to_vec(), Object::Ref(ap));
    // A note icon has a fixed size (`NOTE_SIZE`); viewers draw it at the upper-left corner of `/Rect`.
    // The appearance's box is mapped onto `/Rect`, so any other `/Rect` (a large one, or one with
    // no width, as LaTeX `pdfcomment` writes) would stretch the icon or shrink it to nothing.
    let icon_rect = rect.filter(|q| finite(q)).map(|q| {
        let (x, top) = (q[0].min(q[2]), q[1].max(q[3]));
        [x, top - NOTE_SIZE, x + NOTE_SIZE, top]
    });
    d.set(b"AP".to_vec(), Object::Dict(apd));
    if let Some(rect) = icon_rect.or(markup_rect) {
        d.set(b"Rect".to_vec(), num_array(&rect));
    }
    d.remove(b"AS");
    baya_pdf_fonts::set_undrawn_mark(d, missing);
}

/// Display appearances built for annotations without any, reused while the annotation
/// dictionaries they were drawn from are unchanged.
///
/// A content edit (moving a paragraph, retyping text, …) leaves every annotation dictionary
/// alone, but the display copy is rebuilt from the edited document on every refresh: without
/// this cache each refresh redrew every appearance (27k on one CAD file, ~0.7 s per edit
/// commit). Entries are keyed by annotation reference; object numbers are never reused within
/// a document lineage, so an entry stays valid until an annotation edit runs. Callers clear
/// the cache on any refresh that may change annotations (comments, structural and full
/// refreshes) and keep it for content-only ones.
#[derive(Clone, Debug, Default)]
pub struct AppearanceCache {
    /// Each appearance with the page region it was drawn for (see [`appearance::build_on_page`]):
    /// a changed crop box draws it again.
    entries: HashMap<ObjRef, (Option<[f64; 4]>, Built)>,
    bytes: usize,
    source: Option<craft_pdf::cos::SourceIdentity>,
    hits: u64,
    builds: u64,
}

impl AppearanceCache {
    /// Cached appearance data restarts past this instead of growing without bound.
    const MAX_BYTES: usize = 64 << 20;

    /// Forget every entry (an annotation edit may have changed the dictionaries).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn get(&mut self, r: ObjRef, crop: Option<[f64; 4]>) -> Option<Built> {
        match self.entries.get(&r) {
            Some((drawn_for, built)) if *drawn_for == crop => {
                self.hits = self.hits.saturating_add(1);
                Some(built.clone())
            }
            _ => None,
        }
    }

    fn insert(&mut self, r: ObjRef, crop: Option<[f64; 4]>, built: &Built) {
        self.builds = self.builds.saturating_add(1);
        let previous = self.entries.get(&r).map_or(0, |(_, old)| old.stream.raw.len());
        let bytes = self.bytes - previous;
        if (previous > 0 || self.entries.len() < 1_000_000) && built.stream.raw.len() <= Self::MAX_BYTES - bytes {
            self.entries.insert(r, (crop, built.clone()));
            self.bytes = bytes + built.stream.raw.len();
        }
    }

    /// Cache hits so far (reused appearances); for tests.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Appearances built so far; for tests.
    pub fn builds(&self) -> u64 {
        self.builds
    }
}

/// A copy of `doc` in which every annotation without a normal appearance (`/AP /N`) has the one
/// [`appearance::build`] draws from its dictionary, for displaying the document (`None` when no
/// annotation needs one). Many files carry comments without appearances (FreeText, Ink, notes,
/// stamps, …) that viewers draw from the dictionary. `doc` is not changed: saving writes the file
/// as it was. Links, form fields and pop-ups keep their own handling.
pub fn with_missing_appearances(doc: &Document) -> Option<Document> {
    with_missing_appearances_cached(doc, &mut AppearanceCache::default())
}

/// A copy of `doc` with [`AppearanceCache`] reuse across refreshes: annotations whose
/// dictionary is unchanged since the cached build keep their stored appearance instead of
/// redrawing it. See [`AppearanceCache`] for when entries stay valid.
pub fn with_missing_appearances_cached(doc: &Document, cache: &mut AppearanceCache) -> Option<Document> {
    let source = doc.source_identity();
    if cache.source.as_ref() != Some(&source) {
        cache.clear();
        cache.source = Some(source);
    }
    let mut copy = None;
    let mut seen = HashSet::new();
    let mut budget = PASS_BUDGET;
    for page in page_refs(doc).ok()? {
        let mut crop = None;
        with_annots(doc, page, |entries| {
            for r in entries.iter().filter_map(Object::as_ref).filter(|r| seen.insert(*r)) {
                let object = doc.get(r);
                let Some(dict) = object.as_dict() else { continue };
                if matches!(dict.name(b"Subtype"), None | Some(b"Link" | b"Widget" | b"Popup")) {
                    continue;
                }
                if dict.get(b"AP").is_some_and(|ap| read_value(doc, ap, |value| value.as_dict().is_some_and(|ap| ap.contains(b"N")))) {
                    continue;
                }
                let box_ =
                    appearance::is_drawn_from_points(dict).then(|| *crop.get_or_insert_with(|| page_with_inherited_boxes(doc, page).crop(doc)));
                let built = match cache.get(r, box_) {
                    Some(built) => built,
                    None => {
                        let direct = with_direct_values_within(doc, dict, &mut budget);
                        let stream = build_appearance(doc, dict, &direct, box_).or_else(|| {
                            if dict.name(b"Subtype") != Some(b"Stamp") {
                                return None;
                            }
                            let mut bare = dict.clone();
                            bare.remove(b"AP");
                            appearance::display_stamp(&bare)
                        });
                        let Some(stream) = stream else { continue };
                        let built = Built::new(stream, &direct);
                        cache.insert(r, box_, &built);
                        built
                    }
                };
                let document = copy.get_or_insert_with(|| doc.clone());
                replace_built(document, r, dict.clone(), built);
            }
        });
    }
    copy
}
