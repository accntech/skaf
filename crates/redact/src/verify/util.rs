//! Shared helpers of the proof: what one proof may spend, text and byte search, and the
//! spellings a string can have in a PDF.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};

use craft_pdf::cos::{DecodeBudget, Dict, Document, Object, Stream};
use sha2::{Digest, Sha256};

use crate::verify::limits::{MAX_STREAM, MAX_TOTAL_DECODED, MAX_WORK, MIN_NEEDLE};

/// What one proof may spend, and what it knows about the document it checks.
pub(super) struct Ctx {
    /// Digests of the decoded content of the overlay streams (their boxes and labels are drawn
    /// on purpose and are neither text to look for nor paint to flag).
    pub(super) overlay: HashSet<String>,
    /// Decoded bytes of the proof so far: one allowance for the whole proof, failures charged
    /// too (see [`Ctx::decode`]), so a stream referenced many times, or one that fails after
    /// decoding part of itself, cannot decode again for free.
    pub(super) decoded: Cell<u64>,
    pub(super) work: Cell<u64>,
}

impl Ctx {
    pub(super) fn new(overlay: HashSet<String>) -> Self {
        Ctx { overlay, decoded: Cell::new(0), work: Cell::new(0) }
    }

    /// Decode `s` strictly: a stream that is damaged, longer than [`MAX_STREAM`], or one more
    /// than [`MAX_TOTAL_DECODED`] allows is an error (never silently truncated data). Every
    /// attempt is charged to the cumulative allowance, failures included: a decode that fails
    /// past the one-stream cap pays the cap, and one that fails mid-way pays what it decoded
    /// before the error — the work of finding out is not work a repeated reference gets for free.
    /// `/DecodeParms` given by reference are read in `doc`, as redaction itself reads them.
    pub(super) fn decode(&self, doc: &Document, s: &Stream) -> Result<Vec<u8>, ()> {
        let previous = self.decoded.get();
        let remaining = MAX_TOTAL_DECODED.saturating_sub(previous).min(MAX_STREAM as u64) as usize;
        let mut allowance = DecodeBudget::new(remaining, usize::MAX);
        let attempt = allowance.decode_strict(doc, s);
        // Failed decoding has consumed the work it took to discover the failure.
        let charged = remaining - allowance.remaining();
        self.decoded.set(previous.saturating_add(charged as u64));
        attempt.map_err(|_| ())
    }

    /// Is the cumulative decode allowance used up? A decode refused then says nothing about the
    /// stream, so it must not pass for a stream that can't be decoded.
    pub(super) fn decode_spent(&self) -> bool {
        self.decoded.get() >= MAX_TOTAL_DECODED
    }

    /// Spend `n` units of search work; false once [`MAX_WORK`] is used up.
    pub(super) fn charge(&self, n: usize) -> bool {
        let used = self.work.get().saturating_add(n as u64);
        self.work.set(used);
        used <= MAX_WORK
    }

    /// Is this decoded content one of the overlay streams this run created?
    pub(super) fn is_overlay(&self, data: &[u8]) -> bool {
        !self.overlay.is_empty() && self.overlay.contains(&sha256(&[data]))
    }

    /// (tests) A context whose cumulative decode allowance has `left` bytes left.
    #[cfg(test)]
    pub(super) fn with_decode_left(left: u64) -> Self {
        Ctx { overlay: HashSet::new(), decoded: Cell::new(MAX_TOTAL_DECODED.saturating_sub(left)), work: Cell::new(0) }
    }
}

/// Follow `o` to its object; a reference that can't be loaded is an error (a missing object is
/// `Null` for [`Document::resolve`], which would read as "empty").
pub(super) fn read_strict<T>(doc: &Document, object: &Object, read: impl FnOnce(&Object) -> T) -> Result<T, ()> {
    match object.as_ref() {
        Some(reference) => doc.try_get(reference.num).map(|value| read(&value)).map_err(|_| ()),
        None => Ok(read(object)),
    }
}

fn hexadecimal<'a>(bytes: &'a [u8], digits: &'a [u8; 16]) -> impl Iterator<Item = u8> + 'a {
    bytes.iter().flat_map(move |byte| [digits[usize::from(byte >> 4)], digits[usize::from(byte & 0xf)]])
}

pub(super) fn hex(bytes: &[u8]) -> String {
    hexadecimal(bytes, b"0123456789abcdef").map(char::from).collect()
}

pub(super) fn sha256<T: AsRef<[u8]>>(parts: &[T]) -> String {
    let digest = parts.iter().map(AsRef::as_ref).fold(Sha256::new(), |mut state, part| {
        state.update((part.len() as u64).to_be_bytes());
        state.update(part);
        state
    });
    hex(digest.finalize().as_slice())
}

/// The text of `s` without whitespace (page text is compared whitespace-blind: a gap in a `TJ`
/// is a space in one extraction and nothing in another).
pub(super) fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && *c != '\u{feff}').collect()
}

pub(super) fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

/// The words of a run worth looking for on their own (a run that survives in pieces).
pub(super) fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().filter(|word| word.chars().nth(MIN_NEEDLE - 1).is_some()).collect()
}

pub(super) fn count(hay: &str, needle: &str) -> usize {
    if needle.is_empty() { 0 } else { hay.matches(needle).count() }
}

pub(super) fn pdf_header(hay: &[u8]) -> bool {
    hay.windows(5).any(|window| window == b"%PDF-")
}

fn escape_literal(bytes: &[u8]) -> Vec<u8> {
    let mut literal = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'(' | b')' | b'\\' => literal.extend([b'\\', byte]),
            b'\n' => literal.extend(*b"\\n"),
            b'\r' => literal.extend(*b"\\r"),
            b'\t' => literal.extend(*b"\\t"),
            other => literal.push(other),
        }
    }
    literal
}

/// Every way `text` can be spelled in a PDF, including its byte orders and literal encodings.
pub(crate) fn survivor_encodings(text: &str) -> Vec<Vec<u8>> {
    let mut big = Vec::with_capacity(text.len());
    let mut little = Vec::with_capacity(text.len());
    for unit in text.encode_utf16() {
        big.extend(unit.to_be_bytes());
        little.extend(unit.to_le_bytes());
    }
    let prefixed = |mark: [u8; 2], encoded: &[u8]| {
        let mut value = Vec::with_capacity(encoded.len() + 2);
        value.extend(mark);
        value.extend_from_slice(encoded);
        value
    };
    spellings([text.as_bytes().to_vec(), prefixed([0xFE, 0xFF], &big), big, prefixed([0xFF, 0xFE], &little), little])
}

pub(super) fn spellings(forms: impl IntoIterator<Item = Vec<u8>>) -> Vec<Vec<u8>> {
    let mut output = Vec::<Vec<u8>>::new();
    let hasher = RandomState::new();
    let mut positions = HashMap::<u64, Vec<usize>>::new();
    for data in forms.into_iter().filter(|data| !data.is_empty()) {
        let uppercase = hexadecimal(&data, b"0123456789ABCDEF").collect();
        let lowercase = hexadecimal(&data, b"0123456789abcdef").collect();
        let quoted = escape_literal(&data);
        let octal = data.iter().flat_map(|byte| [b'\\', b'0' + (byte >> 6), b'0' + ((byte >> 3) & 7), b'0' + (byte & 7)]).collect();
        for encoding in [uppercase, lowercase, quoted, octal, data] {
            let bucket = positions.entry(hasher.hash_one(&encoding)).or_default();
            if !bucket.iter().any(|&index| output[index] == encoding) {
                bucket.push(output.len());
                output.push(encoding);
            }
        }
    }
    output
}

pub(super) fn decode_text(bytes: &[u8]) -> String {
    let (decode, payload): (fn([u8; 2]) -> u16, _) = match bytes {
        [0xfe, 0xff, rest @ ..] => (u16::from_be_bytes, rest),
        [0xff, 0xfe, rest @ ..] => (u16::from_le_bytes, rest),
        _ => return String::from_utf8_lossy(bytes).into_owned(),
    };
    char::decode_utf16(payload.as_chunks::<2>().0.iter().copied().map(decode)).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

pub(super) fn xml_unescape(text: &str) -> String {
    let mut cursor = 0;
    let mut decoded = String::with_capacity(text.len());
    while let Some(offset) = text[cursor..].find('&') {
        let from = cursor + offset;
        decoded.push_str(&text[cursor..from]);
        cursor = from + 1;
        if let Some((character, consumed)) = xml_entity(&text[cursor..]) {
            decoded.push(character);
            cursor += consumed;
        } else {
            decoded.push('&');
        }
    }
    decoded.push_str(&text[cursor..]);
    decoded
}

fn xml_entity(text: &str) -> Option<(char, usize)> {
    match text.as_bytes() {
        [b'a', b'm', b'p', b';', ..] => return Some(('&', 4)),
        [b'l', b't', b';', ..] => return Some(('<', 3)),
        [b'g', b't', b';', ..] => return Some(('>', 3)),
        [b'q', b'u', b'o', b't', b';', ..] => return Some(('"', 5)),
        [b'a', b'p', b'o', b's', b';', ..] => return Some(('\'', 5)),
        _ => {}
    }
    let content = text.strip_prefix('#')?;
    let (radix, prefix, digits) = content.strip_prefix(['x', 'X']).map_or((10, 1, content), |digits| (16, 2, digits));
    let mut value = 0u32;
    for (index, byte) in digits.bytes().enumerate() {
        if byte == b';' {
            return (index != 0).then(|| char::from_u32(value).map(|character| (character, prefix + index + 1))).flatten();
        }
        value = value.checked_mul(radix)?.checked_add(char::from(byte).to_digit(radix)?)?;
    }
    None
}

pub(super) fn image_codec(dict: &Dict) -> bool {
    let pixel_data =
        |filter: &Object| matches!(filter.as_name(), Some(b"DCTDecode" | b"DCT" | b"JPXDecode" | b"CCITTFaxDecode" | b"CCF" | b"JBIG2Decode"));
    dict.get(b"Filter").is_some_and(|filter| filter.as_array().map_or_else(|| pixel_data(filter), |filters| filters.iter().any(pixel_data)))
}
