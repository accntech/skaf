//! Metadata that repeats redacted text (#2448).
//!
//! [`crate::apply`] removes the glyphs under the marks, but the same words are often in the
//! document information dictionary (`/Title`, `/Subject`, `/Keywords`…) and the XMP metadata
//! that mirrors it. Once the page no longer shows them, the metadata must not keep them either.
//!
//! An `/Info` entry whose text contains a redacted term is removed, and so is one whose whole
//! value is part of a removed run (an author "J. Li" redacted from a sentence, whose words are too
//! short to be terms; the reverse check #2598 also proposed). An XMP stream whose text
//! (element content, attribute values other than namespace declarations, comments and
//! processing instructions, entities decoded) contains one, or has a value that is part of a
//! removed run, is removed whole: editing the XML in place could leave it malformed or keep the
//! term in another spelling. A PDF/A identification in that packet goes with it.
//!
//! Fail-closed: XMP that isn't UTF-8 or UTF-16, or whose filter data is damaged or behind more than
//! one filter (it is decoded strictly, so nothing after damage goes unsearched), goes; text too
//! large to search against every term counts as matching, and when the removed text itself was cut short (too many runs or terms,
//! or a run too long to keep) every `/Info` string and every XMP stream goes, since what was
//! never collected can't be searched for. Terms are matched without regard to case or spacing,
//! and by their letters and digits alone, so "Blue fin", "BLUE-FIN" and a tracked heading
//! collected as "B L U E F I N" all match "Bluefin" (#2539 review).

use std::collections::HashSet;

use aho_corasick::AhoCorasick;
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use unicode_normalization::UnicodeNormalization;

/// Terms longer than this are cut (matching still finds the prefix).
const MAX_TERM_CHARS: usize = 4096;
const MAX_TERMS: usize = 20_000;
/// XMP packets larger than this, decoded, are removed without reading them.
pub(crate) const MAX_XMP_BYTES: usize = 16 * 1024 * 1024;
/// The searching (text length times terms, or value length times removed text) one scrub may
/// do in all; past it every entry and packet counts as matching (fail-closed), so a page of
/// removed text against a large packet, or against very many small values, stays quick.
const MAX_WORK: usize = 1 << 28;
/// Normalized text longer than this many times its input (plus 64 bytes) isn't searched: it
/// counts as matching. Ordinary text barely changes length; a few compatibility characters
/// (U+FDFA, the square katakana words) decompose to many.
const MAX_GROWTH: usize = 4;

/// `s` in Unicode compatibility form (NFKC), lower case, every run of whitespace made one space,
/// trimmed: "Mu\u{308}ller" (decomposed), "ＭÜＬＬＥＲ" (full width) and "Müller" are all
/// "müller", and the ligature "ﬁ" is "fi" (#2539 review). `None` when it would grow past
/// [`MAX_GROWTH`] times `s`.
fn normalize(s: &str) -> Option<String> {
    let cap = s.len().saturating_mul(MAX_GROWTH).saturating_add(64);
    let lowered = s.nfkc().flat_map(char::to_lowercase).nfkc();
    let mut result = String::with_capacity(s.len());
    let mut between_words = false;
    for character in lowered {
        if character.is_whitespace() {
            between_words = !result.is_empty();
        } else {
            if between_words {
                result.push(' ');
                between_words = false;
            }
            if result.len().saturating_add(character.len_utf8()) > cap {
                return None;
            }
            result.push(character);
        }
    }
    Some(result)
}

fn significant(s: &str, min: usize) -> bool {
    s.chars().filter(|c| c.is_alphanumeric()).count() >= min
}

/// The letters and digits of `s` alone: "blue-fin" and "b l u e f i n" are both "bluefin".
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// A removed run (normalized), and its letters and digits alone with where its words begin and
/// end among them, so a value can be found in it whatever its spacing but still as whole words.
struct Run {
    text: String,
    letters: String,
    /// `edges[i]`: byte `i` of `letters` begins a word (something other than a letter or digit
    /// comes before it in the run, or nothing does), or `i` is the end. One entry per byte of
    /// `letters`, and one for the end.
    edges: Vec<u64>,
}

impl Run {
    fn new(text: String) -> Self {
        let mut run = Self { letters: String::with_capacity(text.len()), edges: Vec::new(), text };
        let mut gap = true;
        for character in run.text.chars() {
            if character.is_alphanumeric() {
                if gap {
                    set_edge(&mut run.edges, run.letters.len());
                }
                run.letters.push(character);
                gap = false;
            } else {
                gap = true;
            }
        }
        set_edge(&mut run.edges, run.letters.len());
        run
    }

    /// Are the letters and digits `value` (squeezed) among the run's, beginning and ending at
    /// word edges? "bluefin" is in "b l u e f i n" and "bluef in"; "true" isn't in "untrue".
    fn holds_letters(&self, value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        self.letters.match_indices(value).any(|(start, word)| has_edge(&self.edges, start) && has_edge(&self.edges, start + word.len()))
    }
}

fn set_edge(bits: &mut Vec<u64>, byte: usize) {
    let group = byte / 64;
    if bits.len() <= group {
        bits.resize(group + 1, 0);
    }
    bits[group] |= 1 << (byte % 64);
}

fn has_edge(bits: &[u64], byte: usize) -> bool {
    bits.get(byte / 64).is_some_and(|group| group & (1 << (byte % 64)) != 0)
}

/// The terms to look for: each removed run (at least two letters or digits), and each of its
/// words with at least three, so "Smith, John" in `/Author` is caught when "John Smith" was
/// redacted. Shorter pieces would match nearly any text. `None` when a run is longer than
/// [`MAX_TERM_CHARS`] (or grows past [`MAX_GROWTH`] when normalized) or there are more than
/// [`MAX_TERMS`] terms: the caller then can't search
/// for all of it and must clear the metadata instead.
#[cfg(test)]
pub(crate) fn terms(removed: &[String]) -> Option<Vec<String>> {
    let normalized = read_runs(removed)?;
    compile_terms(&normalized)
}

fn read_runs(removed: &[String]) -> Option<Vec<String>> {
    let mut runs = Vec::new();
    let mut known = HashSet::new();
    for source in removed {
        let run = normalize(source)?;
        if run.chars().nth(MAX_TERM_CHARS).is_some() {
            return None;
        }
        if known.insert(run.clone()) {
            runs.push(run);
        }
    }
    Some(runs)
}

fn compile_terms(runs: &[String]) -> Option<Vec<String>> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for run in runs {
        let words = run.split(|c: char| !c.is_alphanumeric()).filter(|word| significant(word, 3));
        let entire = Some(run.as_str()).filter(|run| significant(run, 2));
        for term in entire.into_iter().chain(words) {
            if seen.insert(term) {
                if terms.len() == MAX_TERMS {
                    return None;
                }
                terms.push(term.to_owned());
            }
        }
    }
    Some(terms)
}

fn squeezed_terms(terms: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut output = Vec::new();
    for term in terms.iter().filter(|term| significant(term, 3)) {
        let letters = squeeze(term);
        if seen.insert(letters.clone()) {
            output.push(letters);
        }
    }
    output
}

/// The searching one scrub may do, across every `/Info` entry and XMP value: past it, each
/// further question is answered "yes" (fail-closed), so a packet of many small values can't add
/// up to more than one large one.
struct Work(std::cell::Cell<usize>);

impl Work {
    fn new(limit: usize) -> Self {
        Self(std::cell::Cell::new(limit))
    }

    /// Take `cost` from what is left; `false` (and nothing left) when it doesn't fit.
    fn spend(&self, cost: usize) -> bool {
        match self.0.get().checked_sub(cost) {
            Some(left) => {
                self.0.set(left);
                true
            }
            None => {
                self.0.set(0);
                false
            }
        }
    }
}

/// Does `text` hold a term, as written or, for `squeezed` terms, by its letters and digits alone?
fn mentions(text: &str, normal: &Patterns, squeezed: &Patterns, work: &Work) -> bool {
    if !work.spend(text.len().saturating_mul(normal.len().saturating_add(squeezed.len()))) {
        return true;
    }
    normal.contains(text) || (!squeezed.is_empty() && squeezed.contains(&squeeze(text)))
}

struct Patterns {
    strings: Vec<String>,
    matcher: Option<AhoCorasick>,
}

impl Patterns {
    fn new(strings: Vec<String>) -> Self {
        // Use the bounded direct search if a large capture would spend too much memory building
        // an automaton. Both paths use the same work budget and substring semantics.
        let bytes = strings.iter().fold(0usize, |total, text| total.saturating_add(text.len()));
        let matcher = (strings.len() > 1 && bytes <= 1 << 20).then(|| AhoCorasick::new(&strings).ok()).flatten();
        Self { strings, matcher }
    }

    fn len(&self) -> usize {
        self.strings.len()
    }

    fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    fn contains(&self, text: &str) -> bool {
        self.matcher.as_ref().map_or_else(|| self.strings.iter().any(|pattern| text.contains(pattern.as_str())), |matcher| matcher.is_match(text))
    }
}

/// Is `value` itself part of one of the removed `runs`, as whole words, compared as written or by
/// letters and digits alone ("Bluefin" is part of "b l u e f i n")? It needs three letters or
/// digits, so an entry such as "by" doesn't go with every sentence that contains it, and word
/// edges, so an XMP value "True" doesn't go with "untrue". Too much text to search counts as
/// part (fail-closed).
fn within(value: &str, runs: &Runs, work: &Work) -> bool {
    if !significant(value, 3) {
        return false;
    }
    if !work.spend(value.len().saturating_mul(runs.cost)) {
        return true;
    }
    let compact = squeeze(value);
    let first_is_word = value.starts_with(char::is_alphanumeric);
    let last_is_word = value.ends_with(char::is_alphanumeric);
    runs.runs.iter().any(|run| {
        if run.holds_letters(&compact) {
            return true;
        }
        run.text.match_indices(value).any(|(offset, text)| {
            let end = offset + text.len();
            let prefix = &run.text[..offset];
            let suffix = &run.text[end..];
            (!first_is_word || !prefix.ends_with(char::is_alphanumeric)) && (!last_is_word || !suffix.starts_with(char::is_alphanumeric))
        })
    })
}

struct Runs {
    runs: Vec<Run>,
    cost: usize,
}

impl Runs {
    fn new(texts: Vec<String>) -> Self {
        let mut cost = 0usize;
        let runs = texts
            .into_iter()
            .map(|text| {
                let run = Run::new(text);
                cost = cost.saturating_add(run.text.len()).saturating_add(run.letters.len());
                run
            })
            .collect();
        Self { runs, cost }
    }
}

/// Decode the five predefined XML entities and character references; anything else stays.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(offset) = text[from..].find('&') {
        let at = from + offset;
        out.push_str(&text[from..at]);
        let tail = &text[at + 1..];
        if let Some((character, consumed)) = entity(tail) {
            out.push(character);
            from = at + 1 + consumed;
        } else {
            out.push('&');
            from = at + 1;
        }
    }
    out.push_str(&text[from..]);
    out
}

fn entity(text: &str) -> Option<(char, usize)> {
    for (name, character) in [("amp;", '&'), ("lt;", '<'), ("gt;", '>'), ("quot;", '"'), ("apos;", '\'')] {
        if text.starts_with(name) {
            return Some((character, name.len()));
        }
    }
    let numeric = text.strip_prefix('#')?;
    let (digits, radix, prefix) = numeric.strip_prefix(['x', 'X']).map_or((numeric, 10, 1), |digits| (digits, 16, 2));
    let mut code = 0_u32;
    for (index, byte) in digits.bytes().enumerate() {
        if byte == b';' && index > 0 && code != 0 {
            return Some((char::from_u32(code)?, prefix + index + 1));
        }
        code = code.checked_mul(radix)?.checked_add(char::from(byte).to_digit(radix)?)?;
    }
    None
}

/// The text values an XML document carries, entities decoded: element content, attribute values
/// outside namespace declarations, CDATA, comments and instructions other than the xpacket wrapper.
pub(crate) fn xml_values(mut text: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut push = |text: &str, decode: bool| {
        if !text.trim().is_empty() {
            let value = if decode { unescape(text) } else { text.to_owned() };
            if !value.trim().is_empty() {
                values.push(value);
            }
        }
    };
    while let Some((body, markup)) = text.split_once('<') {
        push(body, true);
        if let Some((prefix, suffix)) = [("![CDATA[", "]]>"), ("!--", "-->"), ("?", "?>")].into_iter().find(|(prefix, _)| markup.starts_with(prefix))
        {
            let body = &markup[prefix.len()..];
            let (value, remaining) = body.split_once(suffix).unwrap_or((body, ""));
            if prefix != "?" || value.split_whitespace().next() != Some("xpacket") {
                push(value, false);
            }
            text = remaining;
        } else {
            text = attributes(markup, &mut push);
        }
    }
    push(text, true);
    values
}

fn attributes<'a>(markup: &'a str, push: &mut impl FnMut(&str, bool)) -> &'a str {
    let mut chars = markup.char_indices();
    let mut name = String::new();
    let mut previous = String::new();
    while let Some((at, character)) = chars.next() {
        match character {
            '>' => return &markup[at + 1..],
            quote @ ('"' | '\'') => {
                let end = chars.by_ref().find(|(_, candidate)| *candidate == quote).map_or(markup.len(), |(at, _)| at);
                let attribute = if name.is_empty() { &previous } else { &name };
                if attribute != "xmlns" && !attribute.starts_with("xmlns:") {
                    push(&markup[at + 1..end], true);
                }
                name.clear();
                previous.clear();
            }
            '=' => {}
            '/' => {
                name.clear();
                previous.clear();
            }
            space if space.is_whitespace() => {
                if !name.is_empty() {
                    std::mem::swap(&mut name, &mut previous);
                    name.clear();
                }
            }
            _ => name.push(character),
        }
    }
    ""
}

/// Decode an XMP packet: UTF-8 (with or without a byte-order mark), or UTF-16 told by its mark
/// or, as a packet usually begins `<?xpacket` with the mark inside the attribute, by the zero
/// byte of its first character. `None` for anything else or any invalid sequence, so text that
/// can't be read faithfully is never searched lossily (the caller removes it).
pub(crate) fn decode_xmp(bytes: &[u8]) -> Option<String> {
    let (order, payload): (fn([u8; 2]) -> u16, _) = match bytes {
        [0xef, 0xbb, 0xbf, utf8 @ ..] => return std::str::from_utf8(utf8).ok().map(str::to_owned),
        [0xfe, 0xff, rest @ ..] => (u16::from_be_bytes, rest),
        [0xff, 0xfe, rest @ ..] => (u16::from_le_bytes, rest),
        [0, second, ..] if *second != 0 => (u16::from_be_bytes, bytes),
        [first, 0, ..] if *first != 0 => (u16::from_le_bytes, bytes),
        _ => return std::str::from_utf8(bytes).ok().map(str::to_owned),
    };
    let (units, trailing) = payload.as_chunks::<2>();
    if !trailing.is_empty() {
        return None;
    }
    char::decode_utf16(units.iter().copied().map(order)).collect::<Result<String, _>>().ok()
}

/// The text of a text string, as searched for the removed text. ISO 32000-2 §7.9.2.2.1 defines
/// PDFDocEncoding, UTF-16BE (`FE FF`) and UTF-8 (`EF BB BF`) only, but a string behind an `FF FE`
/// mark is UTF-16LE to any reader that takes it as such, and read through PDFDocEncoding it
/// could never match: it is read as UTF-16LE (an odd last byte is left out, a lone surrogate
/// becomes U+FFFD), so the search stays fail-closed (#2539 review).
pub(crate) fn text_string(s: &craft_pdf::cos::PdfString) -> String {
    let Some(payload) = s.bytes.strip_prefix(&[0xff, 0xfe]) else { return s.to_text() };
    let mut text = String::with_capacity(payload.len() / 2);
    let code_units = payload.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes);
    text.extend(char::decode_utf16(code_units).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)));
    text
}

/// The text values of an XMP stream, or `None` when it can't be read.
fn xmp_values(doc: &Document, o: &Object) -> Option<Vec<String>> {
    xmp_text(doc, o).map(|t| xml_values(&t))
}

/// The decoded text of an XMP stream, or `None` when it can't be read.
pub(crate) fn xmp_text(doc: &Document, o: &Object) -> Option<String> {
    crate::read_value(doc, o, |value| {
        let Object::Stream(stream) = value else { return None };
        match stream.dict.get(b"Filter") {
            None | Some(Object::Null) => {
                return (stream.raw.len() <= MAX_XMP_BYTES).then(|| decode_xmp(&stream.raw)).flatten();
            }
            Some(Object::Array(filters)) if filters.len() > 1 && stream.filters().len() > 1 => return None,
            _ => {}
        }
        // Keep strict decoding for filtered streams, including indirect parameters.
        let decoded = doc.with_direct_parms(stream).decoded_first_filter_strict(MAX_XMP_BYTES).ok()?;
        decode_xmp(&decoded)
    })
}

/// What the removed text is looked for with, and the searching left to do it.
pub(crate) struct Search {
    lookup: Lookup,
    work: Work,
}

enum Lookup {
    /// Nothing with text was removed: nothing can hold it.
    Nothing,
    /// The removed text couldn't be collected or searched for in full: everything counts as
    /// holding it (fail-closed).
    Everything,
    /// The terms ([`terms`]), the same by their letters and digits alone ([`squeezed_terms`]),
    /// and the distinct runs, normalized.
    Terms(Patterns, Patterns, Runs),
}

impl Search {
    /// The search for `removed` text, with `limit` steps of searching ([`MAX_WORK`] outside
    /// tests). `complete` is false when the collection of removed text was cut short; then, as
    /// when the terms exceed their limits, everything matches.
    pub(crate) fn new(removed: &[String], complete: bool, limit: usize) -> Self {
        let lookup = (|| {
            if !complete {
                return None;
            }
            let normalized = read_runs(removed)?;
            let terms = compile_terms(&normalized)?;
            if terms.is_empty() {
                Some(Lookup::Nothing)
            } else {
                let squeezed = squeezed_terms(&terms);
                Some(Lookup::Terms(Patterns::new(terms), Patterns::new(squeezed), Runs::new(normalized)))
            }
        })()
        .unwrap_or(Lookup::Everything);
        Self { lookup, work: Work::new(limit) }
    }

    /// [`Search::new`] with the whole work limit.
    pub(crate) fn of(removed: &[String], complete: bool) -> Self {
        Self::new(removed, complete, MAX_WORK)
    }

    /// Nothing with text was removed.
    pub(crate) fn is_nothing(&self) -> bool {
        matches!(self.lookup, Lookup::Nothing)
    }

    /// The removed text couldn't be searched for: everything matches.
    pub(crate) fn is_everything(&self) -> bool {
        matches!(self.lookup, Lookup::Everything)
    }

    /// Does `text` hold the removed text: a term, or wholly part of a removed run? Past the
    /// work limit, yes (fail-closed).
    pub(crate) fn text(&self, text: &str) -> bool {
        match &self.lookup {
            Lookup::Nothing => false,
            Lookup::Everything => true,
            Lookup::Terms(terms, squeezed, runs) => {
                normalize(text).is_none_or(|text| mentions(&text, terms, squeezed, &self.work) || within(&text, runs, &self.work))
            }
        }
    }

    /// Does the XMP stream `o` hold the removed text? A stream that can't be read does
    /// (fail-closed), unless nothing with text was removed.
    pub(crate) fn xmp(&self, doc: &Document, o: &Object) -> bool {
        match &self.lookup {
            Lookup::Nothing => false,
            Lookup::Everything => true,
            Lookup::Terms(terms, squeezed, runs) => xmp_values(doc, o).is_none_or(|values| {
                normalize(&values.join(" ")).is_none_or(|packet| mentions(&packet, terms, squeezed, &self.work))
                    || values.iter().any(|value| normalize(value).is_none_or(|value| within(&value, runs, &self.work)))
            }),
        }
    }
}

/// What [`scrub`] did.
#[derive(Debug, Default)]
pub(crate) struct Scrubbed {
    /// `/Info` entries and XMP streams removed.
    pub(crate) removed: usize,
    /// What became of the PDF/A and PDF/UA identification of a removed catalog packet.
    pub(crate) identification: crate::Identification,
}

/// Remove the metadata that still holds `removed` text: matching `/Info` entries, and the
/// catalog's and pages' XMP streams that mention it. `complete` is false when the collection of
/// removed text was cut short; then, as when the terms themselves exceed their limits, every
/// `/Info` string and every XMP stream goes. A removed catalog packet's PDF/A and PDF/UA
/// identification is written back in a packet of its own ([`crate::identification`]).
pub(crate) fn scrub(doc: &mut Document, removed: &[String], complete: bool) -> Result<Scrubbed, craft_pdf::cos::CosError> {
    scrub_within(doc, removed, complete, MAX_WORK)
}

/// [`scrub`] with the searching it may do given, so tests can run out of it.
pub(crate) fn scrub_within(doc: &mut Document, removed: &[String], complete: bool, limit: usize) -> Result<Scrubbed, craft_pdf::cos::CosError> {
    let search = Search::new(removed, complete, limit);
    let mut result = Scrubbed::default();
    if search.is_nothing() {
        return Ok(result);
    }
    let info = doc.trailer().get(b"Info").and_then(|info| {
        crate::read_value(doc, info, |value| {
            let dict = value.as_dict()?;
            let mut kept = Dict::new();
            let mut removed = 0;
            for (key, value) in dict.iter() {
                let matched = crate::read_value(doc, value, |value| value.as_string().is_some_and(|string| search.text(&text_string(string))));
                if matched {
                    removed += 1;
                } else {
                    kept.set(key.clone(), value.clone());
                }
            }
            (removed != 0).then_some((info.as_ref(), kept, removed))
        })
    });
    if let Some((reference, kept, count)) = info {
        if let Some(reference) = reference {
            doc.update_dict(reference, |dict| *dict = kept)?;
        } else {
            doc.trailer_mut().set(b"Info".to_vec(), Object::Dict(kept));
        }
        result.removed += count;
    }

    let root = doc.root();
    for reference in catalog_and_pages(doc) {
        let holder = doc.get(reference);
        let Some(packet) = holder.as_dict().and_then(|dict| dict.get(b"Metadata")) else { continue };
        if !search.xmp(doc, packet) {
            continue;
        }
        let replacement = if Some(reference) == root {
            let (identification, retained) = crate::identification::keep(doc, packet, &search);
            result.identification = identification;
            retained.map(|stream| doc.add(Object::Stream(stream)))
        } else {
            None
        };
        doc.update_dict(reference, |dict| {
            if let Some(replacement) = replacement {
                dict.set(b"Metadata".to_vec(), Object::Ref(replacement));
            } else {
                dict.remove(b"Metadata");
            }
        })?;
        result.removed += 1;
    }
    Ok(result)
}

/// The catalog and the pages: the objects whose XMP [`scrub`] checks.
pub(crate) fn catalog_and_pages(doc: &Document) -> Vec<ObjRef> {
    let mut holders: Vec<ObjRef> = doc.root().into_iter().collect();
    holders.extend(baya_pdf_model::pages(doc).iter().map(|p| p.obj));
    holders
}
