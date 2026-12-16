//! A `/JBIG2Globals` stream is a dictionary of symbols that JBIG2 images can share, and scanners
//! and `jbig2enc -s` share one across a scan's pages. It holds the shape of every distinct mark of
//! those pages, including a mark found only under a redaction, so taking the image out isn't enough:
//! while something else uses the dictionary, a full save keeps it. [`unshare`] stores what uses it
//! again without it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use craft_pdf::cos::{CosError, DECODE_PARMS_KEYS, Dict, Document, ImageBudget, MAX_JBIG2_GLOBALS, Object, Stream, reachable_objects};

/// The references followed from `/JBIG2Globals` towards a stream, so that a ring of them ends.
const MAX_HOPS: usize = 32;

/// The objects a full save would keep, by number, as [`reachable_objects`] finds them: a reference
/// whose generation isn't its object's reads as null there (#1143), so it keeps nothing. Fails only
/// when a full save couldn't number them all.
pub(crate) fn kept(doc: &Document) -> Result<HashSet<u32>, CosError> {
    reachable_objects(doc)
}

/// `o`, or what references lead to from it. A ring of them ends as a reference, which is no dictionary.
pub(crate) fn followed(doc: &Document, o: &Object) -> Arc<Object> {
    let mut at = doc.resolve(o);
    for _ in 0..MAX_HOPS {
        let next = match &*at {
            Object::Ref(next) => *next,
            _ => break,
        };
        at = doc.get(next);
    }
    at
}

/// The most one run may spend finding what shares a dictionary with what left: objects fetched,
/// names remembered, and decoded data, a unit and one for each whole 4 KiB. Past it the run is refused
/// ([`RedactError::SharedJbig2Budget`](crate::RedactError::SharedJbig2Budget)). A scan reads a few
/// objects a page, and its pages stored again a unit for each 4 KiB of their samples and of the
/// dictionary they name, so a book of thousands of pages sharing a dictionary of a MiB or two stays
/// within it. The work of decoding, every filter stage's and the JBIG2 decoder's, is paid besides
/// from the run's image allowance (`ImageBudget`), which a unit of decoded data says nothing of.
pub(crate) const RUN_BUDGET: usize = 1 << 22;

/// What a parameters value names as `/JBIG2Globals`, and the key it is remembered by: a value the
/// file refers to, by the number of the object the references end at and whether it is read as a
/// list of entries.
pub(crate) type Listed = (Rc<[u32]>, Option<Key>);

/// A value the file refers to: the number of an object, and whether it is read as a list of entries.
pub(crate) type Key = (u32, bool);

/// How a value is read, and so what is kept of it: what a reference leads to is remembered for each.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum How {
    /// A size: a number, or null.
    Number,
    /// One filter: a name, or null.
    Name,
    /// `/Filter`: a name, or an array of names, or null for a chain longer than any decoder takes.
    Filter,
    /// `/DecodeParms` for so many filters.
    Parms(usize),
    /// One parameters entry: the numbers and flags decoders read, and `/JBIG2Globals` by reference.
    Entry,
    /// A number or a flag.
    Scalar,
    /// `/F`: whether it names anything (true) or is null.
    Present,
    /// `/ColorSpace`: whether it is known to have more than one component.
    Components,
    /// An ICC profile: its `/N`, or null.
    Profile,
}

/// What one redaction or Remove Hidden Information run reads, to find what shares a dictionary with
/// what left, against [`RUN_BUDGET`]. What a stream names is read by object number, whatever
/// generation a reference gives ([`Run::fetch_numbered`]); what one is stored again with is read as
/// cos reads it, by number and generation, so a reference of another generation reads its own way.
/// Each object is fetched at most once a run for each way it is read, and kept only as what is read
/// of it: a value many streams share, by reference, through a
/// chain of them or through an entry, costs it once however many there are. The exceptions are a
/// `/JBIG2Globals` chain named part way, which is followed again from there, and a ring of
/// references or a chain past the limit, read again (up to 33 fetches) wherever it is met; every
/// fetch counts.
pub(crate) struct Run {
    budget: usize,
    /// What was spent of the budget.
    pub(crate) spent: usize,
    /// What a reference leads to, as it is read, under every reference on the way, by number and
    /// generation: one whose generation isn't its object's reads as null (#1143), and must not give
    /// another reference to that number what it read, nor take what that one read.
    reduced: HashMap<(craft_pdf::cos::ObjRef, How), Rc<Object>>,
    /// What a reference leads to names, under every reference on the way, with the key of the one
    /// that names what it ends at: aliases and chains find it, and are counted as that one.
    names: HashMap<Key, (Rc<[u32]>, Key)>,
    /// What a `/JBIG2Globals` reference leads to: it and each reference after it, by its number.
    chains: HashMap<u32, Rc<[u32]>>,
    /// What each dictionary was found to decode to, or its limit when it couldn't be: an image
    /// naming it may undo its filters again, which costs as much.
    sizes: HashMap<u32, usize>,
    /// How many values were read for their names rather than remembered.
    pub(crate) read: usize,
    /// How many objects were fetched.
    pub(crate) fetched: usize,
}

impl Run {
    pub(crate) fn new(budget: usize) -> Self {
        Run { budget, spent: 0, reduced: HashMap::new(), names: HashMap::new(), chains: HashMap::new(), sizes: HashMap::new(), read: 0, fetched: 0 }
    }

    /// Counts `units` against the budget.
    fn spend(&mut self, units: usize) -> Result<(), crate::RedactError> {
        self.spent = self.spent.saturating_add(units);
        if self.spent > self.budget { Err(crate::RedactError::SharedJbig2Budget) } else { Ok(()) }
    }

    /// Fetches the object `r` names, counted.
    fn fetch(&mut self, doc: &Document, r: craft_pdf::cos::ObjRef) -> Result<Arc<Object>, crate::RedactError> {
        self.spend(1)?;
        self.fetched += 1;
        Ok(doc.get(r))
    }

    /// Fetches the object of `r`'s number, whatever generation `r` gives, counted. Cos reads a
    /// reference whose generation isn't its object's as null (#1143), but a reader that doesn't
    /// compare generations draws with the object: what an image that left names this way may hold
    /// its shapes, so it is named, as what names it this way is a user of it.
    fn fetch_numbered(&mut self, doc: &Document, r: craft_pdf::cos::ObjRef) -> Result<Arc<Object>, crate::RedactError> {
        self.fetch(doc, craft_pdf::cos::ObjRef::new(r.num, doc.generation(r.num)))
    }

    /// What `v` leads to through references, as `followed` goes, kept as `read` makes it. Each
    /// reference is looked up before it is fetched, and what it leads to is remembered under every
    /// one on the way, so one remembered costs nothing more, and a chain only the references before
    /// it. A reference of another generation is looked up as itself, and read as cos reads it. A
    /// ring, or a chain past the limit, is read as the reference it ends at.
    fn read(&mut self, doc: &Document, value: &Object, how: How) -> Result<Rc<Object>, crate::RedactError> {
        let mut aliases = [None; MAX_HOPS + 1];
        let mut held: Option<Arc<Object>> = None;
        let mut remembered = None;
        for entry in &mut aliases {
            let Some(reference) = held.as_deref().unwrap_or(value).as_ref() else { break };
            let key = (reference, how);
            if let Some(cached) = self.reduced.get(&key) {
                remembered = Some(cached.clone());
                break;
            }
            *entry = Some(key);
            held = Some(self.fetch(doc, reference)?);
        }
        let result = match remembered {
            Some(cached) => cached,
            None => Rc::new(how.project(self, doc, held.as_deref().unwrap_or(value))?),
        };
        for alias in aliases.into_iter().flatten() {
            self.reduced.insert(alias, result.clone());
        }
        Ok(result)
    }

    /// What `s` names as `/JBIG2Globals`, and each reference on the way to one: in any entry of its
    /// parameters, whichever filter that entry belongs to and however the filters are given, one
    /// list for each key that gives it parameters. A reader may use less of this, but leaving a
    /// dictionary behind is the failure that matters here.
    pub(crate) fn names_of(&mut self, doc: &Document, s: &Stream) -> Result<Vec<Listed>, crate::RedactError> {
        // `/FDecodeParms` too: those of data in another file, which a reader may draw instead.
        [b"DecodeParms".as_slice(), b"DP", b"FDecodeParms"]
            .into_iter()
            .filter_map(|key| s.dict.get(key))
            .map(|v| self.names_in(doc, v, true))
            .collect()
    }

    /// What `v` names: one entry, or (`list`) an array of them or one.
    fn names_in(&mut self, doc: &Document, v: &Object, list: bool) -> Result<Listed, crate::RedactError> {
        let mut keys = [None; MAX_HOPS + 1];
        let mut loaded: Option<Arc<Object>> = None;
        for slot in &mut keys {
            let Some(reference) = loaded.as_deref().unwrap_or(v).as_ref() else { break };
            let alias = (reference.num, list);
            if let Some((names, canonical)) = self.names.get(&alias).cloned() {
                for key in keys.into_iter().flatten() {
                    self.names.insert(key, (names.clone(), canonical));
                }
                return Ok((names, Some(canonical)));
            }
            *slot = Some(alias);
            loaded = Some(self.fetch_numbered(doc, reference)?);
        }
        self.read += 1;
        let entry = loaded.as_deref().unwrap_or(v);
        let names = if list && let Object::Array(entries) = entry {
            let mut unique = std::collections::BTreeSet::new();
            for entry in entries {
                unique.extend(self.names_in(doc, entry, false)?.0.iter().copied());
            }
            unique.into_iter().collect()
        } else if let Some(reference) = entry.as_dict().and_then(|dict| dict.reference(b"JBIG2Globals")) {
            self.chain(doc, reference)?
        } else {
            Rc::default()
        };
        let canonical = if entry.as_ref().is_none() { keys.iter().flatten().next_back().copied() } else { None };
        if let Some(canonical) = canonical {
            self.spend(names.len())?;
            for key in keys.into_iter().flatten() {
                self.names.insert(key, (names.clone(), canonical));
            }
        }
        Ok((names, canonical))
    }

    /// `start` and each reference after it, up to the limit, remembered under `start` for the run,
    /// so entries naming it, directly or not, fetch it once however many there are; a chain that
    /// reaches the start of one already remembered takes what is known from there.
    fn chain(&mut self, doc: &Document, start: craft_pdf::cos::ObjRef) -> Result<Rc<[u32]>, crate::RedactError> {
        let canonical = start.num;
        let mut cursor = Some(start);
        let mut numbers = Vec::new();
        while let Some(reference) = cursor.take() {
            if numbers.len() > MAX_HOPS {
                break;
            }
            if let Some(remaining) = self.chains.get(&reference.num) {
                if numbers.is_empty() {
                    return Ok(remaining.clone());
                }
                numbers.extend(remaining.iter().take(MAX_HOPS + 1 - numbers.len()).copied());
                break;
            }
            numbers.push(reference.num);
            cursor = self.fetch_numbered(doc, reference)?.as_ref().as_ref();
        }
        self.spend(numbers.len())?;
        let numbers: Rc<[u32]> = numbers.into();
        self.chains.insert(canonical, numbers.clone());
        Ok(numbers)
    }

    fn elsewhere(&mut self, doc: &Document, stream: &Stream) -> Result<bool, crate::RedactError> {
        let Some(file) = stream.dict.get(b"F") else { return Ok(false) };
        Ok(*self.read(doc, file, How::Present)? == Object::Bool(true))
    }

    fn several_components(&mut self, doc: &Document, stream: &Stream) -> Result<bool, crate::RedactError> {
        let Some(color_space) = stream.dict.get(b"ColorSpace") else { return Ok(false) };
        Ok(*self.read(doc, color_space, How::Components)? == Object::Bool(true))
    }

    /// Copy the stream with only the bounded fields the decoder reads projected into its dictionary.
    pub(crate) fn readable(&mut self, doc: &Document, stream: &Stream) -> Result<Stream, crate::RedactError> {
        let mut readable = stream.clone();
        for (key, kind) in [(b"Width".as_slice(), How::Number), (b"Height", How::Number), (b"Filter", How::Filter)] {
            if let Some(value) = stream.dict.get(key) {
                let value = self.read(doc, value, kind)?;
                readable.dict.set(key.to_vec(), (*value).clone());
            }
        }
        if let Some(parameters) = stream.dict.get(b"DecodeParms") {
            let count = match readable.dict.get(b"Filter") {
                Some(Object::Name(_)) => 1,
                Some(Object::Array(filters)) => filters.len(),
                _ => 0,
            };
            let parameters = self.read(doc, parameters, How::Parms(count))?;
            readable.dict.set(b"DecodeParms".to_vec(), (*parameters).clone());
        }
        Ok(readable)
    }

    /// Counts what was decoded: a unit, and one more for each whole 4 KiB.
    pub(crate) fn decoded(&mut self, bytes: usize) -> Result<(), crate::RedactError> {
        self.spend(bytes / 4096 + 1)
    }
}

impl How {
    fn project(self, run: &mut Run, doc: &Document, value: &Object) -> Result<Object, crate::RedactError> {
        match (self, value) {
            (Self::Number | Self::Scalar, Object::Int(_) | Object::Real(_)) | (Self::Scalar, Object::Bool(_)) => Ok(value.clone()),
            (Self::Present, _) => Ok(Object::Bool(!matches!(value, Object::Null))),
            (Self::Name | Self::Filter, Object::Name(name)) => {
                let accepted = name.len() <= 16 && !matches!(craft_pdf::filters::Filter::from_name(name), craft_pdf::filters::Filter::Unknown(_));
                Ok(if accepted { value.clone() } else { Object::Null })
            }
            (Self::Filter, Object::Array(names)) if names.len() <= craft_pdf::filters::MAX_CHAIN + 1 => {
                Self::read_array(run, doc, names.iter(), Self::Name)
            }
            (Self::Parms(filters), Object::Array(entries)) => Self::read_array(run, doc, entries.iter().take(filters), Self::Entry),
            (Self::Entry | Self::Parms(_), Object::Dict(parameters)) => {
                let mut projected = Dict::new();
                for key in DECODE_PARMS_KEYS {
                    if let Some(value) = parameters.get(key) {
                        let reduced = run.read(doc, value, Self::Scalar)?;
                        if !matches!(*reduced, Object::Null) {
                            projected.set(key.to_vec(), (*reduced).clone());
                        }
                    }
                }
                if let Some(reference) = parameters.reference(b"JBIG2Globals") {
                    projected.set(b"JBIG2Globals".to_vec(), Object::Ref(reference));
                }
                Ok(Object::Dict(projected))
            }
            (Self::Profile, Object::Stream(profile)) => {
                Ok(profile.dict.int(b"N").filter(|n| matches!(n, 1 | 3 | 4)).map_or(Object::Null, Object::Int))
            }
            (Self::Components, _) => {
                let name = value.as_name().or_else(|| value.as_array()?.first()?.as_name());
                let non_mono = match name {
                    Some(b"ICCBased") => {
                        if let Some(profile) = value.as_array().and_then(|definition| definition.get(1)) {
                            run.read(doc, profile, Self::Profile)?.as_int().is_some_and(|n| n > 1)
                        } else {
                            false
                        }
                    }
                    other => other.and_then(crate::image::base_components).is_some_and(|count| count > 1),
                };
                Ok(Object::Bool(non_mono))
            }
            _ => Ok(Object::Null),
        }
    }

    fn read_array<'a>(run: &mut Run, doc: &Document, values: impl Iterator<Item = &'a Object>, how: How) -> Result<Object, crate::RedactError> {
        let items = values.map(|value| run.read(doc, value, how).map(|value| (*value).clone())).collect::<Result<Vec<_>, _>>()?;
        Ok(Object::Array(items))
    }
}

/// What dictionary `num` holds, to know a copy of it by: a file put together from pages split apart
/// has one per page, each byte for byte the others.
///
/// Decoded within `images`, the run's image allowance, which pays for what every filter stage reads
/// and makes: what the last one makes says nothing of the work (a predictor over what three Flates
/// inflate, which hex then skips as white space, ends at nothing). Past it the run is refused
/// ([`RedactError::ImagesPastAllowance`](crate::RedactError::ImagesPastAllowance)).
pub(crate) fn content(run: &mut Run, doc: &Document, num: u32, images: &mut ImageBudget) -> Result<Option<[u8; 32]>, crate::RedactError> {
    let Ok(object) = doc.try_get(num) else { return Ok(None) };
    let Object::Stream(stream) = &*object else { return Ok(None) };
    let readable = run.readable(doc, stream)?;
    let refused = images.refused();
    let decoded = images.decode_filters(doc, &readable, MAX_JBIG2_GLOBALS);
    let (data, charged) = match &decoded {
        Ok(data) => (data.as_slice(), data.len()),
        Err(_) if images.refused() > refused => return Err(crate::RedactError::ImagesPastAllowance),
        Err(_) => (&stream.raw[..], MAX_JBIG2_GLOBALS),
    };
    run.decoded(charged)?;
    run.sizes.insert(num, charged);
    Ok(Some(Sha256::digest(data).into()))
}

/// JBIG2 stream `s` stored alone, as a cleared copy is: what it shows unchanged and no dictionary
/// referred to. `None` for a stream that isn't JBIG2, whose decoder took no dictionary and whose
/// samples another filter may give otherwise; for one past the size of an image redaction clears,
/// or known to have more than one component, which JBIG2 is drawn as one of whatever the dictionary
/// says; for one whose data is in another file (`/F`), which readers draw instead of what is here;
/// and for one that can't be decoded.
pub(crate) fn without_dictionary(
    run: &mut Run,
    doc: &Document,
    source: &Stream,
    images: &mut ImageBudget,
) -> Result<Option<Stream>, crate::RedactError> {
    if run.elsewhere(doc, source)? {
        return Ok(None);
    }
    let readable = run.readable(doc, source)?;
    if !DictionaryImage::has_filter(&readable) || run.several_components(doc, source)? {
        return Ok(None);
    }
    let Some(raster) = DictionaryImage::from_stream(&readable) else { return Ok(None) };
    let mut references = HashSet::new();
    for (names, _) in run.names_of(doc, source)? {
        references.extend(names.iter().copied());
    }
    let dictionary_bytes = references.iter().filter_map(|reference| run.sizes.get(reference)).fold(0usize, |total, size| total.saturating_add(*size));
    if dictionary_bytes != 0 {
        run.decoded(dictionary_bytes)?;
    }
    let refused = images.refused();
    let data = match images.decode(doc, &readable, raster.decode_bound) {
        Ok(decoded) => decoded,
        Err(_) if images.refused() != refused => return Err(crate::RedactError::ImagesPastAllowance),
        Err(_) => {
            run.decoded(raster.decode_bound)?;
            return Ok(None);
        }
    };
    run.decoded(data.len())?;
    let mut dict = readable.dict;
    for key in [b"Length".as_slice(), b"DecodeParms", b"DP", b"FFilter", b"FDecodeParms"] {
        dict.remove(key);
    }
    dict.set(b"BitsPerComponent".to_vec(), Object::Int(1));
    Ok(Some(crate::image::smallest(dict, &data, raster.width, raster.height, true, true)))
}

struct DictionaryImage {
    width: usize,
    height: usize,
    decode_bound: usize,
}

impl DictionaryImage {
    fn has_filter(stream: &Stream) -> bool {
        let has_jbig2 = |value: &Object| value.as_name() == Some(b"JBIG2Decode");
        stream.dict.get(b"Filter").is_some_and(|filter| filter.as_array().map_or_else(|| has_jbig2(filter), |chain| chain.iter().any(has_jbig2)))
    }

    fn from_stream(stream: &Stream) -> Option<Self> {
        let width = usize::try_from(stream.dict.int(b"Width")?).ok()?;
        let height = usize::try_from(stream.dict.int(b"Height")?).ok()?;
        if (width as u64).saturating_mul(height as u64) > crate::image::MAX_PIXELS {
            return None;
        }
        let decode_bound = width.div_ceil(8).checked_add(1)?.checked_mul(height)?.checked_mul(3)?.checked_add(4096)?;
        Some(Self { width, height, decode_bound })
    }
}

/// Takes the `/JBIG2Globals` dictionaries of what left the document since `before` ([`kept`]) out of
/// the file: everything a full save would keep that names one, or a copy of one, is stored again
/// without it, in place, so what refers to that stream stays as it is. Gives the number stored
/// again. A copy is found byte for byte; another dictionary that happens to hold the same shapes isn't.
///
/// What left, not what a run says it removed: an image goes with a stamp, a widget, a Type 3 glyph,
/// an `/Alternates` entry or a form that can't be read, none of which it was drawn through directly.
/// An image another page still draws hasn't left: it keeps its pixels, so its dictionary keeps nothing
/// more.
///
/// What it reads and decodes is counted against [`RUN_BUDGET`] for the whole run, and each
/// dictionary and image is decoded within `images`, the run's image allowance.
///
/// Errors: [`RedactError::SharedJbig2Globals`](crate::RedactError::SharedJbig2Globals) when a dictionary would
/// still be kept, as what names it can't be stored without it (counted) or something else refers to
/// it (0 when that is all); [`RedactError::SharedJbig2Budget`](crate::RedactError::SharedJbig2Budget) when
/// finding that would spend more than the budget; [`RedactError::ImagesPastAllowance`](crate::RedactError::ImagesPastAllowance)
/// when decoding the dictionaries and images would spend more than `images` has left. Such an image may still be drawn, on a page no mark
/// reached, so it isn't removed, and `doc` is part changed by then: a caller works on a copy it can drop.
pub(crate) fn unshare(doc: &mut Document, before: &HashSet<u32>, images: &mut ImageBudget) -> Result<usize, crate::RedactError> {
    let live = kept(doc)?;
    let mut run = Run::new(RUN_BUDGET);
    let mut left = HashSet::new();
    let mut inspected_lists = HashSet::new();
    for &num in before.difference(&live) {
        let Ok(object) = doc.try_get(num) else { continue };
        let Object::Stream(stream) = &*object else { continue };
        for (list, key) in run.names_of(doc, stream)? {
            if key.is_none_or(|key| inspected_lists.insert(key)) {
                left.extend(list.iter().copied());
            }
        }
    }
    if left.is_empty() {
        return Ok(0);
    }

    let mut associated = Associations::default();
    for &num in &left {
        associated.removed.extend(content(&mut run, doc, num, images)?);
    }
    let mut candidates: Vec<_> = live.into_iter().collect();
    candidates.sort_unstable();
    let mut users = Vec::new();
    for (reference, object) in doc.scan_objects_subset(candidates) {
        let Ok(object) = object else { continue };
        let Object::Stream(stream) = &*object else { continue };
        let mut uses_removed = false;
        for (list, key) in run.names_of(doc, stream)? {
            if let Some(&previous) = key.and_then(|key| associated.lists.get(&key)) {
                uses_removed |= previous;
                continue;
            }
            let mut count = 0;
            for &num in list.iter() {
                if left.contains(&num) || associated.contains_copy(&mut run, doc, num, images)? {
                    if !left.contains(&num) {
                        associated.copies.insert(num);
                    }
                    count += 1;
                }
            }
            let matched = count != 0;
            if let Some(key) = key {
                run.spend(count)?;
                associated.lists.insert(key, matched);
            }
            uses_removed |= matched;
        }
        if uses_removed {
            users.push(reference);
        }
    }

    let removed_dictionary = |num| left.contains(&num) || associated.copies.contains(&num);
    let (mut rewritten, mut stuck) = (0, 0);
    for reference in users {
        let object = doc.get(reference);
        let Object::Stream(stream) = &*object else { continue };
        if let Some(replacement) = without_dictionary(&mut run, doc, stream, images)? {
            // Use the existing slot even when the reference and its object header disagree
            // about generation. Readers retain both aliases in that situation.
            doc.set_existing(reference, Object::Stream(replacement))?;
            rewritten += 1;
        } else if !removed_dictionary(reference.num) {
            stuck += 1;
        }
    }
    if kept(doc)?.into_iter().any(removed_dictionary) {
        return Err(crate::RedactError::SharedJbig2Globals(stuck));
    }
    Ok(rewritten)
}

#[derive(Default)]
struct Associations {
    removed: HashSet<[u8; 32]>,
    copies: HashSet<u32>,
    fingerprints: HashMap<u32, Option<[u8; 32]>>,
    lists: HashMap<Key, bool>,
}

impl Associations {
    fn contains_copy(&mut self, run: &mut Run, doc: &Document, num: u32, images: &mut ImageBudget) -> Result<bool, crate::RedactError> {
        use std::collections::hash_map::Entry;
        let fingerprint = match self.fingerprints.entry(num) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => *entry.insert(content(run, doc, num, images)?),
        };
        Ok(fingerprint.is_some_and(|value| self.removed.contains(&value)))
    }
}
