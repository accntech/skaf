//! Sweeping the serialized output for the removed strings, on every surface a reader could
//! recover them from.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use super::extract::extract_page;
use super::util::{Ctx, decode_text, image_codec, pdf_header, spellings, squash, survivor_encodings, xml_unescape};
use super::{SURFACES, Surface, SurfaceReport, Verdict};
use crate::verify::limits::{MAX_NESTING, MAX_WALK, MIN_NEEDLE, MIN_STRUCTURED_NEEDLE};

/// A string the sweep looks for.
pub(super) struct Needle {
    /// The code bytes as Latin-1 text (the "raw view" of a page) rather than decoded text.
    pub(super) raw_view: bool,
    /// As removed, whitespace included (for the byte encodings).
    pub(super) shown: String,
    /// `shown` without whitespace (for page text, which is compared whitespace-blind).
    pub(super) key: String,
    /// What the raw file may spell it as.
    pub(super) bytes: Vec<Vec<u8>>,
    pub(super) owners: BTreeSet<usize>,
    /// Occurrences that legitimately remain in content that was not redacted. The surfaces that
    /// hold page content (the page text, the raw file, decoded streams) count occurrences over
    /// the whole document and fail on a surplus; every other surface (strings, Info, XMP,
    /// attachments) is swept with no allowance.
    pub(super) allowance: usize,
    /// Names of the input that carry this needle (a redacted word that is also a `/Subtype`, a
    /// `/Filter`, a `/BaseFont`). Names are structure redaction never edits, so the name surface
    /// is swept against the input's own matches: the output may hold as many as the input did,
    /// and only a surplus is a survivor.
    pub(super) name_allowance: usize,
}

impl Needle {
    pub(super) fn short(&self) -> bool {
        self.key.chars().count() < MIN_NEEDLE
    }

    /// Long enough to be looked for in bytes (`min`: the shortest the haystack allows).
    pub(super) fn at_least(&self, min: usize) -> bool {
        self.key.chars().count() >= min
    }
}

#[cfg(test)]
pub(super) fn add_needle(set: &mut Vec<Needle>, raw_view: bool, shown: String, owner: Option<usize>) {
    let key = squash(&shown);
    if key.is_empty() {
        return;
    }
    if let Some(n) = set.iter_mut().find(|n| n.raw_view == raw_view && n.key == key) {
        n.owners.extend(owner);
        return;
    }
    set.push(capture_needle(raw_view, shown, key, owner));
}

pub(super) fn capture_needle(raw_view: bool, shown: String, key: String, owner: Option<usize>) -> Needle {
    let bytes = if raw_view {
        let raw = shown.chars().filter_map(|c| u8::try_from(u32::from(c)).ok()).collect();
        spellings([raw])
    } else {
        survivor_encodings(&shown)
    };
    Needle { raw_view, shown, key, bytes, owners: owner.into_iter().collect(), allowance: 0, name_allowance: 0 }
}

#[derive(Default)]
pub(super) struct NeedleSet {
    text: std::collections::HashMap<String, usize>,
    raw: std::collections::HashMap<String, usize>,
    values: Vec<Needle>,
}

impl NeedleSet {
    pub(super) fn add(&mut self, raw_view: bool, shown: String, owner: usize) {
        let key = squash(&shown);
        if key.is_empty() {
            return;
        }
        let index = if raw_view { &mut self.raw } else { &mut self.text };
        use std::collections::hash_map::Entry;
        match index.entry(key) {
            Entry::Occupied(entry) => {
                self.values[*entry.get()].owners.insert(owner);
            }
            Entry::Vacant(entry) => {
                let needle = capture_needle(raw_view, shown, entry.key().clone(), Some(owner));
                entry.insert(self.values.len());
                self.values.push(needle);
            }
        }
    }

    pub(super) fn into_vec(self) -> Vec<Needle> {
        self.values
    }
}

pub(super) struct Acc {
    pub(super) reps: BTreeMap<Surface, SurfaceReport>,
    pub(super) failed_needles: HashSet<usize>,
    pub(super) ctx: Ctx,
}

impl Acc {
    pub(super) fn new(ctx: Ctx) -> Self {
        let mut a = Acc { reps: BTreeMap::new(), failed_needles: HashSet::new(), ctx };
        for s in SURFACES {
            a.rep(s);
        }
        a
    }

    pub(super) fn rep(&mut self, surface: Surface) -> &mut SurfaceReport {
        self.reps.entry(surface).or_insert_with(|| SurfaceReport {
            surface,
            verdict: Verdict::Absent,
            scanned: 0,
            raw_only: 0,
            survivors: 0,
            locations: Vec::new(),
            problems: Vec::new(),
        })
    }

    pub(super) fn scanned(&mut self, s: Surface) {
        self.rep(s).scanned += 1;
    }

    pub(super) fn raw_only(&mut self, s: Surface) {
        self.rep(s).raw_only += 1;
    }

    pub(super) fn survivor(&mut self, s: Surface, loc: String, needle: Option<usize>) {
        self.survivors(s, loc, needle, 1);
    }

    /// `count` survivors at one place.
    pub(super) fn survivors(&mut self, s: Surface, loc: String, needle: Option<usize>, count: usize) {
        if count == 0 {
            return;
        }
        self.failed_needles.extend(needle);
        let report = self.rep(s);
        report.survivors = report.survivors.saturating_add(count);
        if report.locations.len() >= 64 || report.locations.iter().any(|reported| reported == &loc) {
            return;
        }
        report.locations.push(loc);
    }

    pub(super) fn problem(&mut self, s: Surface, msg: String) {
        let r = self.rep(s);
        if r.problems.len() < 64 {
            r.problems.push(msg);
        }
    }

    /// The needles (at least `min` long) found in `hay`; running out of search work is a
    /// problem of `surface`.
    pub(super) fn bytes(&mut self, surface: Surface, needles: &[Needle], hay: &[u8], min: usize) -> Vec<usize> {
        bytes_hits(needles, hay, min, &self.ctx).unwrap_or_else(|| {
            self.problem(surface, "the search work limit was reached".into());
            Vec::new()
        })
    }

    /// How often each needle (at least `min` long) occurs in `hay`, as `(needle, count)`.
    pub(super) fn counts(&mut self, surface: Surface, needles: &[Needle], hay: &[u8], min: usize) -> Vec<(usize, usize)> {
        bytes_counts(needles, hay, min, &self.ctx).unwrap_or_else(|| {
            self.problem(surface, "the search work limit was reached".into());
            Vec::new()
        })
    }

    /// Survivors and problems so far, over all surfaces.
    pub(super) fn totals(&self) -> (usize, usize) {
        (self.reps.values().map(|r| r.survivors).sum(), self.reps.values().map(|r| r.problems.len()).sum())
    }

    pub(super) fn finish(self) -> Vec<SurfaceReport> {
        self.reps
            .into_values()
            .map(|mut report| {
                report.verdict = match (report.survivors, report.problems.is_empty(), report.scanned != 0 || report.raw_only != 0) {
                    (1.., _, _) => Verdict::Survivor,
                    (0, false, _) => Verdict::Unswept,
                    (0, true, true) => Verdict::Clean,
                    (0, true, false) => Verdict::Absent,
                };
                report
            })
            .collect()
    }
}

/// Occurrences of needles on one surface, per place, so that what legitimately remains
/// (a needle's allowance) is taken off the document-wide total once, not once per place.
#[derive(Default)]
pub(super) struct Tally(BTreeMap<usize, Vec<(String, usize)>>);

impl Tally {
    pub(super) fn add(&mut self, needle: usize, loc: &str, count: usize) {
        if count > 0 {
            self.0.entry(needle).or_default().push((loc.to_string(), count));
        }
    }

    /// Report what is left of each needle's occurrences after its allowance (none inside an
    /// attachment, where nothing legitimately remains).
    pub(super) fn settle(self, surface: Surface, needles: &[Needle], depth: usize, acc: &mut Acc) {
        self.settle_with(surface, needles, depth, acc, |n| n.allowance)
    }

    /// The name surface: the input's own name matches are the allowance (redaction never edits
    /// names), so what is left is a surplus of matches over the input.
    pub(super) fn settle_names(self, surface: Surface, needles: &[Needle], depth: usize, acc: &mut Acc) {
        self.settle_with(surface, needles, depth, acc, |n| n.name_allowance)
    }

    fn settle_with(self, surface: Surface, needles: &[Needle], depth: usize, acc: &mut Acc, allow_of: impl Fn(&Needle) -> usize) {
        for (needle, places) in self.0 {
            let mut allowed = if depth == 0 { needles.get(needle).map_or(0, &allow_of) } else { 0 };
            let mut pending = places.into_iter();
            for (location, count) in pending.by_ref() {
                if let Some(remaining) = allowed.checked_sub(count) {
                    allowed = remaining;
                } else {
                    acc.survivors(surface, location, Some(needle), count - allowed);
                    break;
                }
            }
            for (location, count) in pending {
                acc.survivors(surface, location, Some(needle), count);
            }
        }
    }
}

/// Search all encodings in one bounded pass, including overlapping matches.
fn pattern_matches<'a>(
    patterns: impl IntoIterator<Item = (usize, &'a [u8])>,
    hay: &[u8],
    ctx: &Ctx,
    mut found: impl FnMut(usize, usize, usize) -> bool,
) -> Option<()> {
    const MAX_PATTERNS: usize = 100_000;
    const MAX_PATTERN_BYTES: usize = 16 << 20;
    const MAX_MATCHES: usize = 1 << 20;
    if !ctx.charge(hay.len()) {
        return None;
    }
    let mut map: BTreeMap<&[u8], Vec<usize>> = BTreeMap::new();
    let (mut bytes, mut links) = (0usize, 0usize);
    for (owner, pattern) in patterns {
        if pattern.is_empty() {
            continue;
        }
        if !ctx.charge(pattern.len().saturating_add(1)) {
            return None;
        }
        let owners = match map.entry(pattern) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                bytes = bytes.checked_add(pattern.len())?;
                if bytes > MAX_PATTERN_BYTES {
                    return None;
                }
                entry.insert(Vec::new())
            }
        };
        if owners.last() != Some(&owner) {
            links += 1;
            if links > MAX_PATTERNS {
                return None;
            }
            owners.push(owner);
        }
    }
    if map.is_empty() {
        return Some(());
    }
    let matcher = aho_corasick::AhoCorasick::new(map.keys()).ok()?;
    let owners: Vec<Vec<usize>> = map.into_values().collect();
    let mut matches = 0usize;
    for hit in matcher.find_overlapping_iter(hay) {
        for &owner in owners.get(hit.pattern().as_usize())? {
            matches = matches.checked_add(1)?;
            if matches > MAX_MATCHES || !ctx.charge(1) || !found(owner, hit.start(), hit.end()) {
                return None;
            }
        }
    }
    Some(())
}

/// Count normalized text keys in one pass, with the same non-overlap rule as `str::matches`.
pub(super) fn key_counts(needles: &[Needle], hay: &str, raw: bool, ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    key_counts_from(needles, hay, raw, ctx, 0)
}

/// [`key_counts`] of the needles at least `min` long, so a one-letter needle can't use up the match
/// limits of a search it takes no part in.
fn key_counts_from(needles: &[Needle], hay: &str, raw: bool, ctx: &Ctx, min: usize) -> Option<Vec<(usize, usize)>> {
    let patterns = needles.iter().enumerate().filter(|(_, n)| n.raw_view == raw && n.at_least(min)).map(|(i, n)| (i, n.key.as_bytes()));
    let mut occurrences = BTreeMap::<usize, (usize, usize, usize)>::new();
    pattern_matches(patterns, hay.as_bytes(), ctx, |index, start, end| {
        let (seen, count, previous_end) = occurrences.entry(index).or_default();
        *seen += 1;
        if start >= *previous_end {
            *count += 1;
            *previous_end = end;
        }
        *seen <= MAX_COUNTED
    })?;
    Some(occurrences.into_iter().map(|(index, (_, count, _))| (index, count)).collect())
}

pub(super) fn bytes_hits(needles: &[Needle], hay: &[u8], min: usize, ctx: &Ctx) -> Option<Vec<usize>> {
    let patterns = needles
        .iter()
        .enumerate()
        .filter(|(_, needle)| needle.at_least(min))
        .flat_map(|(index, needle)| needle.bytes.iter().map(move |bytes| (index, bytes.as_slice())));
    let mut hits = HashSet::new();
    pattern_matches(patterns, hay, ctx, |index, _, _| {
        hits.insert(index);
        true
    })?;
    let mut hits: Vec<_> = hits.into_iter().collect();
    hits.sort_unstable();
    Some(hits)
}

/// A larger count is incomplete evidence, never a silently truncated count.
pub(super) const MAX_COUNTED: usize = 1 << 16;

pub(super) fn bytes_counts(needles: &[Needle], hay: &[u8], min: usize, ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    let patterns = needles
        .iter()
        .enumerate()
        .filter(|(_, needle)| needle.at_least(min))
        .flat_map(|(index, needle)| needle.bytes.iter().map(move |bytes| (index, bytes.as_slice())));
    let mut occurrences = BTreeMap::<usize, ByteIntervals>::new();
    pattern_matches(patterns, hay, ctx, |index, start, end| occurrences.entry(index).or_default().include(start, end))?;
    Some(occurrences.into_iter().map(|(index, found)| (index, found.disjoint.len())).collect())
}

#[derive(Default)]
struct ByteIntervals {
    examined: usize,
    disjoint: Vec<std::ops::Range<usize>>,
}

impl ByteIntervals {
    fn include(&mut self, mut start: usize, end: usize) -> bool {
        self.examined += 1;
        if self.examined > MAX_COUNTED {
            return false;
        }
        // Overlapping Aho–Corasick matches arrive in end order. A longer encoding can bridge
        // earlier intervals, so fold the affected suffix into this occurrence.
        while let Some(range) = self.disjoint.pop_if(|range| range.end > start) {
            start = start.min(range.start);
        }
        self.disjoint.push(start..end);
        true
    }
}

pub(super) fn string_hits(needles: &[Needle], value: &PdfString, ctx: &Ctx) -> Option<Vec<usize>> {
    let decoded = value.to_text();
    let isolated = squash(&decoded);
    if !ctx.charge(value.bytes.len().saturating_add(isolated.len())) {
        return None;
    }
    let mut matched: HashSet<_> = bytes_hits(needles, &value.bytes, MIN_NEEDLE, ctx)?.into_iter().collect();
    let normalized =
        needles.iter().enumerate().filter(|(_, needle)| !needle.raw_view && !needle.short()).map(|(index, needle)| (index, needle.key.as_bytes()));
    pattern_matches(normalized, isolated.as_bytes(), ctx, |index, _, _| {
        matched.insert(index);
        true
    })?;
    let short = needles.iter().enumerate().filter(|(_, needle)| !needle.raw_view && needle.short() && needle.allowance == 0);
    let mut tokens = None;
    for (index, needle) in short {
        if !ctx.charge(needle.shown.len().saturating_add(1)) {
            return None;
        }
        let words =
            tokens.get_or_insert_with(|| decoded.split(|c: char| !c.is_alphanumeric()).filter(|token| !token.is_empty()).collect::<HashSet<_>>());
        if words.contains(needle.shown.as_str()) {
            matched.insert(index);
        }
    }
    let mut matched: Vec<_> = matched.into_iter().collect();
    matched.sort_unstable();
    Some(matched)
}

/// Streams whose data is binary rather than text: images, embedded font programs, colour
/// profiles, cross-reference and object streams (the objects in the latter are swept as
/// objects). Their decoded data is swept like any other stream's; the pixels of an image codec
/// stay undecoded (text that exists only as pixels is not text), and one that won't decode (or is
/// past the cap) is searched as stored bytes only. A short needle "found" in stored bytes is
/// chance.
#[derive(PartialEq, Eq)]
enum StreamKind {
    Structural,
    Binary,
    ImageCodec,
    Other,
}

impl StreamKind {
    fn infer(dict: &Dict) -> Self {
        let subtype = dict.name(b"Subtype");
        let structure = matches!(dict.name(b"Type"), Some(b"XRef" | b"ObjStm"));
        let binary = structure
            || matches!(subtype, Some(b"Image" | b"Type1C" | b"CIDFontType0C" | b"OpenType"))
            || [b"Length1".as_slice(), b"Length2", b"Length3"].into_iter().any(|name| dict.contains(name))
            || (subtype.is_none() && !dict.contains(b"Type") && dict.contains(b"N"));
        if !binary {
            Self::Other
        } else if image_codec(dict) {
            Self::ImageCodec
        } else if structure {
            Self::Structural
        } else {
            Self::Binary
        }
    }
}

/// What a file identifier (`/ID` of the trailer) is spelled as in the file.
pub(super) fn id_spellings(doc: &Document) -> Vec<Vec<u8>> {
    let Some(id) = doc.trailer().get(b"ID") else { return Vec::new() };
    crate::read_value(doc, id, |id| spellings(id.as_array().into_iter().flatten().filter_map(Object::as_string).map(|string| string.bytes.clone())))
}

/// Visit `o` and everything nested in it. False when something lay deeper than [`MAX_WALK`]
/// and was not visited: the caller reports that as unswept.
pub(super) fn walk_strings(object: &Object, depth: usize, visit: &mut impl FnMut(&Object)) -> bool {
    walk_value(object, depth, false, false, &mut |value, _| visit(value))
}

fn walk_value(object: &Object, depth: usize, skip_id: bool, excluded: bool, visit: &mut impl FnMut(&Object, bool)) -> bool {
    if depth > MAX_WALK {
        // An excluded file identifier cannot contain searchable text or names. Its dictionary
        // nodes still get visited for attachment discovery when within the structural bound.
        return excluded;
    }
    visit(object, excluded);
    let nested = depth + 1;
    if let Object::Array(items) = object {
        return items.iter().fold(true, |complete, item| walk_value(item, nested, false, excluded, visit) & complete);
    }
    object.as_dict().is_none_or(|dict| {
        dict.iter().fold(true, |complete, (key, item)| walk_value(item, nested, false, excluded || skip_id && key == b"ID", visit) & complete)
    })
}

/// Sweep a document (the output, or an attachment) on every surface.
pub(super) fn sweep_doc(needles: &[Needle], doc: &Document, bytes: &[u8], depth: usize, tag: &str, acc: &mut Acc) {
    let (attachments, overlays) = sweep_objects(needles, doc, depth, tag, acc);
    sweep_file(needles, doc, bytes, overlays, depth, tag, acc);
    sweep_pages(needles, doc, depth, tag, acc);
    sweep_info(needles, doc, tag, acc);
    sweep_xmp(needles, doc, tag, acc);
    let revisions = doc.revisions().len();
    let surface = Surface::Revisions;
    acc.scanned(surface);
    if revisions > 1 || doc.trailer().contains(b"Prev") {
        let location = format!("{tag}{revisions} revisions: earlier ones keep the original content");
        acc.survivor(surface, location, None);
    }
    sweep_attachments(needles, doc, &attachments, depth, tag, acc);
}

/// Every object: strings, names and stream data (orphans included). Returns the embedded file
/// streams found, and the raw bytes of the overlay streams (to leave out of the raw sweep).
fn sweep_objects(needles: &[Needle], doc: &Document, depth: usize, tag: &str, acc: &mut Acc) -> (BTreeSet<u32>, Vec<Vec<u8>>) {
    let mut sweep = ObjectSweep {
        needles,
        doc,
        lookup: lookup_streams(doc),
        embedded: BTreeSet::new(),
        overlays: Vec::new(),
        names: Tally::default(),
        decoded: Tally::default(),
    };
    for (reference, value) in doc.scan_objects_checked() {
        let loc = format!("{tag}object {}", reference.num);
        match value {
            Ok(object) => sweep.object(reference.num, &object, &loc, acc),
            Err(_) => acc.problem(Surface::ObjectStrings, format!("{loc} can't be read")),
        }
    }
    sweep.names.settle_names(Surface::ObjectStrings, needles, depth, acc);
    sweep.decoded.settle(Surface::DecodedStreams, needles, depth, acc);
    (sweep.embedded, sweep.overlays)
}

struct ObjectSweep<'a> {
    needles: &'a [Needle],
    doc: &'a Document,
    lookup: BTreeSet<u32>,
    embedded: BTreeSet<u32>,
    overlays: Vec<Vec<u8>>,
    names: Tally,
    decoded: Tally,
}

impl ObjectSweep<'_> {
    fn object(&mut self, num: u32, object: &Object, loc: &str, acc: &mut Acc) {
        let mut matches = BTreeSet::new();
        let mut searched = true;
        let mut inspect = |value: &Object, excluded: bool| match value {
            Object::String(string) if !excluded => match string_hits(self.needles, string, &acc.ctx) {
                Some(hits) => matches.extend(hits),
                None => searched = false,
            },
            Object::Name(name) if !excluded => match bytes_hits(self.needles, name, MIN_NEEDLE, &acc.ctx) {
                Some(hits) => {
                    for needle in hits {
                        self.names.add(needle, loc, 1);
                    }
                }
                None => searched = false,
            },
            Object::Dict(dict) => {
                if let Some(Object::Dict(files)) = dict.get(b"EF") {
                    self.embedded.extend(files.iter().filter_map(|(_, value)| value.as_ref()).map(|reference| reference.num));
                }
            }
            _ => {}
        };
        let xref = matches!(object, Object::Stream(stream) if stream.dict.name(b"Type") == Some(b"XRef"));
        let complete = walk_value(object, 0, xref, false, &mut inspect);
        let surface = Surface::ObjectStrings;
        if !complete {
            acc.problem(surface, format!("{loc} is nested too deeply to sweep in full"));
        }
        if !searched {
            acc.problem(surface, "the search work limit was reached".into());
        }
        acc.scanned(surface);
        for needle in matches {
            acc.survivor(surface, loc.to_owned(), Some(needle));
        }
        if let Object::Stream(stream) = object {
            self.stream(num, stream, loc, acc);
        }
    }

    fn stream(&mut self, num: u32, stream: &craft_pdf::cos::Stream, loc: &str, acc: &mut Acc) {
        let surface = Surface::DecodedStreams;
        let kind = stream.dict.name(b"Type");
        if kind == Some(b"EmbeddedFile") {
            self.embedded.insert(num);
        }
        acc.scanned(surface);
        let treatment = StreamKind::infer(&stream.dict);
        let binary = treatment != StreamKind::Other;
        if binary {
            if treatment == StreamKind::ImageCodec {
                acc.raw_only(surface);
                self.raw(stream, loc, acc);
                return;
            }
            self.raw(stream, loc, acc);
        }
        match acc.ctx.decode(self.doc, stream) {
            Ok(content) if !binary && acc.ctx.is_overlay(&content) => self.overlays.push(stream.raw.to_vec()),
            Ok(content) => {
                let loc = format!("{loc} (decoded)");
                for (needle, count) in acc.counts(surface, self.needles, &content, MIN_STRUCTURED_NEEDLE) {
                    self.decoded.add(needle, &loc, count);
                }
            }
            Err(()) => {
                let table = self.lookup.contains(&num) || stream.dict.contains(b"FunctionType");
                let structural = treatment == StreamKind::Structural;
                if acc.ctx.decode_spent() || structural || (!binary && !table) {
                    acc.problem(surface, format!("{loc} can't be decoded in full"));
                } else {
                    acc.raw_only(surface);
                    if !binary {
                        self.raw(stream, loc, acc);
                    }
                }
            }
        }
    }

    fn raw(&self, stream: &craft_pdf::cos::Stream, loc: &str, acc: &mut Acc) {
        let surface = Surface::DecodedStreams;
        for needle in acc.bytes(surface, self.needles, &stream.raw, MIN_STRUCTURED_NEEDLE) {
            acc.survivor(surface, format!("{loc} (raw)"), Some(needle));
        }
    }
}

/// The streams that hold the lookup table of an `/Indexed` colour space (object numbers).
fn lookup_streams(doc: &Document) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for (_, obj) in doc.scan_objects() {
        walk_strings(&obj, 0, &mut |o| {
            if let Object::Array(a) = o
                && matches!(a.first(), Some(Object::Name(n)) if n == b"Indexed" || n == b"I")
                && let Some(Object::Ref(r)) = a.get(3)
            {
                out.insert(r.num);
            }
        });
    }
    out
}

/// The raw bytes of the whole file, the overlay streams (stored as they are, or not at all) and
/// the file identifier (random bytes, regenerated on every write) aside.
fn sweep_file(needles: &[Needle], doc: &Document, bytes: &[u8], overlay_raw: Vec<Vec<u8>>, depth: usize, tag: &str, acc: &mut Acc) {
    let surface = Surface::RawBytes;
    acc.scanned(surface);
    let mut excluded = overlay_raw;
    excluded.extend(id_spellings(doc));
    let masked = mask_all(bytes, &excluded, &acc.ctx);
    let location = format!("{tag}file");
    let hits = acc.counts(surface, needles, masked.as_deref().unwrap_or(bytes), MIN_STRUCTURED_NEEDLE);
    let mut tally = Tally::default();
    for (index, count) in hits {
        tally.add(index, &location, count);
    }
    tally.settle(surface, needles, depth, acc);
    if masked.is_none() && excluded.iter().any(|encoding| !encoding.is_empty()) {
        acc.problem(surface, "the search work limit was reached".into());
    }
}

/// Embedded files, PDF attachments swept in full.
fn sweep_attachments(needles: &[Needle], doc: &Document, embedded: &BTreeSet<u32>, depth: usize, tag: &str, acc: &mut Acc) {
    let surface = Surface::EmbeddedFiles;
    for &num in embedded {
        acc.scanned(surface);
        let location = format!("{tag}attachment object {num}");
        let object = doc.get(ObjRef::new(num, doc.generation(num)));
        let payload = match &*object {
            Object::Stream(stream) => acc.ctx.decode(doc, stream).map_err(|()| "can't be decoded in full"),
            _ => Err("is not a stream"),
        };
        match payload {
            Ok(bytes) => sweep_payload(needles, &bytes, depth, &location, acc),
            Err(reason) => acc.problem(surface, format!("{location} {reason}")),
        }
    }
}

/// `bytes` with every occurrence of `pats` zeroed (`None` when the work limit ran out, or
/// there is nothing to mask).
pub(super) fn mask_all(bytes: &[u8], pats: &[Vec<u8>], ctx: &Ctx) -> Option<Vec<u8>> {
    let pats: Vec<_> = pats.iter().filter(|pattern| !pattern.is_empty()).collect();
    if pats.is_empty() || !ctx.charge(bytes.len().saturating_mul(pats.len())) {
        return None;
    }
    let matcher = aho_corasick::AhoCorasick::new(pats).ok()?;
    let mut previous_end = vec![0; matcher.patterns_len()];
    let mut masked = bytes.to_vec();
    for hit in matcher.find_overlapping_iter(bytes) {
        if !ctx.charge(1) {
            return None;
        }
        let end = &mut previous_end[hit.pattern().as_usize()];
        if hit.start() >= *end {
            masked[hit.start()..hit.end()].fill(0);
            *end = hit.end();
        }
    }
    Some(masked)
}

/// One attachment: a PDF is swept as a document, text is searched, containers are reported as
/// unswept (their content can't be seen), images are searched as raw bytes only.
pub(super) fn sweep_payload(needles: &[Needle], payload: &[u8], depth: usize, loc: &str, acc: &mut Acc) {
    const SURFACE: Surface = Surface::EmbeddedFiles;
    let kind = payload_kind(payload);
    let minimum = match kind {
        Payload::Pdf => {
            sweep_nested_pdf(needles, payload, depth, loc, acc);
            return;
        }
        Payload::Container => {
            acc.problem(SURFACE, format!("{loc} is an archive or container that can't be opened"));
            return;
        }
        Payload::Image => {
            acc.raw_only(SURFACE);
            MIN_STRUCTURED_NEEDLE
        }
        Payload::Text => MIN_NEEDLE,
    };
    for index in acc.bytes(SURFACE, needles, payload, minimum) {
        acc.survivor(SURFACE, loc.to_owned(), Some(index));
    }
    if !matches!(kind, Payload::Text) {
        return;
    }
    let normalized = squash(&decode_text(payload));
    let Some(hits) = key_counts_from(needles, &normalized, false, &acc.ctx, MIN_NEEDLE) else {
        acc.problem(SURFACE, format!("{loc} could not be searched in full"));
        return;
    };
    for (index, _) in hits.into_iter().filter(|(_, count)| *count != 0) {
        acc.survivor(SURFACE, loc.to_owned(), Some(index));
    }
}

#[derive(Clone, Copy)]
enum Payload {
    Pdf,
    Container,
    Image,
    Text,
}

fn payload_kind(payload: &[u8]) -> Payload {
    const MAGIC: &[(&[u8], Payload)] = &[
        (b"PK\x03\x04", Payload::Container),
        (b"PK\x05\x06", Payload::Container),
        (b"\x1f\x8b", Payload::Container),
        (b"BZh", Payload::Container),
        (b"\xfd7zXZ\0", Payload::Container),
        (b"7z\xbc\xaf\x27\x1c", Payload::Container),
        (b"Rar!", Payload::Container),
        (b"\xd0\xcf\x11\xe0", Payload::Container),
        (b"\x89PNG", Payload::Image),
        (b"\xff\xd8\xff", Payload::Image),
        (b"GIF8", Payload::Image),
    ];
    if pdf_header(&payload[..payload.len().min(1024)]) {
        return Payload::Pdf;
    }
    if payload.get(257..262) == Some(b"ustar") {
        return Payload::Container;
    }
    MAGIC.iter().find_map(|&(prefix, kind)| payload.starts_with(prefix).then_some(kind)).unwrap_or(Payload::Text)
}

fn sweep_nested_pdf(needles: &[Needle], bytes: &[u8], depth: usize, loc: &str, acc: &mut Acc) {
    const SURFACE: Surface = Surface::EmbeddedFiles;
    if depth >= MAX_NESTING {
        acc.problem(SURFACE, format!("{loc} is nested too deep to sweep"));
        return;
    }
    let Ok(document) = Document::open(Arc::new(bytes.to_vec())) else {
        acc.problem(SURFACE, format!("{loc} is a PDF that can't be opened"));
        return;
    };
    let (survivors, problems) = acc.totals();
    sweep_doc(needles, &document, bytes, depth + 1, &format!("{loc} > "), acc);
    let (new_survivors, new_problems) = acc.totals();
    if new_survivors > survivors {
        acc.survivor(SURFACE, loc.to_owned(), None);
    }
    if new_problems > problems {
        acc.problem(SURFACE, format!("{loc} could not be swept in full"));
    }
}

pub(super) fn sweep_pages(needles: &[Needle], doc: &Document, depth: usize, tag: &str, acc: &mut Acc) {
    let surface = Surface::ExtractedText;
    let mut tally = Tally::default();
    for (index, page) in baya_pdf_model::pages(doc).into_iter().enumerate() {
        acc.scanned(surface);
        let location = format!("{tag}page {}", index + 1);
        let Ok(extracted) = extract_page(doc, &page.dict, &acc.ctx, &[]) else {
            acc.problem(surface, format!("{location} can't be read"));
            continue;
        };
        let mut summarize = |view: &str, raw: bool| {
            let Some(counts) = key_counts(needles, view, raw, &acc.ctx) else { return false };
            for (needle, count) in counts {
                tally.add(needle, &location, count);
            }
            true
        };
        if !summarize(&extracted.text, false) || !summarize(&extracted.raw, true) {
            acc.problem(surface, "the search work limit was reached".into());
            break;
        }
    }
    tally.settle(surface, needles, depth, acc);
}

pub(super) fn sweep_info(needles: &[Needle], doc: &Document, tag: &str, acc: &mut Acc) {
    let Some(value) = doc.trailer().get(b"Info") else { return };
    let surface = Surface::Info;
    crate::read_value(doc, value, |value| {
        let Some(info) = value.as_dict() else {
            acc.problem(surface, format!("{tag}Info is not a dictionary"));
            return;
        };
        for (key, value) in info.iter() {
            acc.scanned(surface);
            let mut hits = BTreeSet::new();
            let mut searched = true;
            let complete = crate::read_value(doc, value, |value| {
                walk_strings(value, 0, &mut |value| {
                    if let Object::String(string) = value {
                        if let Some(found) = string_hits(needles, string, &acc.ctx) {
                            hits.extend(found);
                        } else {
                            searched = false;
                        }
                    }
                })
            });
            let location = format!("{tag}Info /{}", String::from_utf8_lossy(key));
            if !complete || !searched {
                acc.problem(surface, format!("{location} can't be swept in full"));
            }
            for index in hits {
                acc.survivor(surface, location.clone(), Some(index));
            }
        }
    });
}

pub(super) fn sweep_xmp(needles: &[Needle], doc: &Document, tag: &str, acc: &mut Acc) {
    let Some(root) = doc.root() else { return };
    let catalog = doc.get(root);
    let Some(packet) = catalog.as_dict().and_then(|dict| dict.get(b"Metadata")) else { return };
    let surface = Surface::Xmp;
    acc.scanned(surface);
    let location = format!("{tag}XMP metadata");
    let mut found = BTreeSet::new();
    let evidence = crate::read_value(doc, packet, |value| {
        let Object::Stream(stream) = value else { return Err("is not a stream") };
        let data = acc.ctx.decode(doc, stream).map_err(|()| "can't be decoded in full")?;
        found.extend(acc.bytes(surface, needles, &data, MIN_NEEDLE));
        let text = squash(&xml_unescape(&decode_text(&data)));
        let keys = needles
            .iter()
            .enumerate()
            .filter(|(_, needle)| needle.at_least(MIN_NEEDLE) && !needle.raw_view)
            .map(|(index, needle)| (index, needle.key.as_bytes()));
        pattern_matches(keys, text.as_bytes(), &acc.ctx, |index, _, _| {
            found.insert(index);
            true
        })
        .ok_or("could not be searched in full")
    });
    if let Err(reason) = evidence {
        acc.problem(surface, format!("{location} {reason}"));
    }
    for index in found {
        acc.survivor(surface, location.clone(), Some(index));
    }
}
