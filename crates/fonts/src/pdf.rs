//! What content editing and redaction need from a PDF font: how to split a string into character
//! codes, each code's advance width, the glyph height (ascent, descent), and what each code means
//! (Unicode) — and back, which text the font can show. Widths come from the font dictionary
//! (`/Widths`, `/W`, `/DW`, `/MissingWidth`); a simple font with no `/Widths` uses its embedded
//! sfnt program's advances, else the exact published standard-14 metrics ([`crate::Std14`]).
//!
//! Meanings come from `/ToUnicode`, else the encoding (`/Encoding` base and `/Differences` glyph
//! names, ISO 32000-2 Annex D). A code may deliberately have **no** meaning: where the font's own
//! built-in encoding governs and we hold no table for it — Symbol, ZapfDingbats, MacExpert — this
//! module reports nothing rather than the Latin letter at that code. Callers must treat a missing
//! meaning as "unknown", never as "absent": `redact` matches on this map, and a wrong character
//! there is worse than no character.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{DecodeBudget, Dict, Document, Object, Stream};

/// How the bytes of a string map to codes.
#[derive(Clone, Debug, PartialEq)]
enum Codes {
    One,
    Two,
    /// Codespace ranges `(length, low, high)` from an embedded CMap.
    Ranges(Vec<(usize, Vec<u8>, Vec<u8>)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Metrics {
    codes: Codes,
    /// Simple fonts: `/FirstChar` and `/Widths`.
    first: u32,
    widths: Vec<f64>,
    /// Composite fonts: CID → width, and CID ranges with one width.
    cid_widths: HashMap<u32, f64>,
    cid_ranges: Spans<f64>,
    /// Code → CID for embedded non-identity CMaps (`cidrange` / `cidchar`).
    cid_map: Spans<u32>,
    default: f64,
    /// Composite fonts with an explicit `/DW`: `/W` may leave out the glyphs that have that
    /// width (Chrome and Skia do), so a CID missing from `/W` is not a missing glyph.
    explicit_default: bool,
    /// The standard-14 face to measure with when the dictionary carries no `/Widths`.
    std14: Option<crate::Std14>,
    /// [`Metrics::std14`] is the face `/BaseFont` names (or a common alias of it), not a guess.
    std14_named: bool,
    /// Glyph units → text space (0.001, or `/FontMatrix[0]` for Type 3).
    pub scale: f64,
    /// Glyph box in text space per unit of font size.
    pub ascent: f64,
    pub descent: f64,
    pub composite: bool,
    /// Code → Unicode text.
    unicode: Unicode,
    /// `/BaseFont` (or Type 3 descriptor's `/FontName`), and whether it is a subset (`ABCDEF+Name`: other glyphs are missing).
    pub base_font: String,
    pub subset: bool,
    /// Whether the PDF identifies this face as bold or italic. These come from the
    /// font name and, when present, `/FontDescriptor` flags/weight/angle.
    pub bold: bool,
    pub italic: bool,
    /// Italic from the font name or a non-zero `/ItalicAngle` only: the descriptor's Italic flag
    /// alone doesn't count, since exporters set it on upright faces.
    pub slanted: bool,
    /// Whether this font draws Indic text in visual order (pre-base vowel signs before their
    /// consonant): a known legacy Indic font whose Unicode mapping is Indic. See [`legacy_indic_font`].
    pub visual_order: bool,
    /// Bytes per code for writing new text (1 for simple fonts, else the codespace length).
    code_len: usize,
    /// Valid single-character explicit mappings, preindexed once for large full CJK fonts.
    explicit_reverse: HashMap<char, u32>,
    /// Subset CIDFontType2 only: one bit per CID (below 65 536) whose glyph has an outline in the
    /// embedded program. See [`cids_with_outlines`].
    outlined_cids: Vec<u64>,
    /// Whether this font is an OCR placeholder font with no real letterforms (e.g. `/Glyphless`).
    glyphless: bool,
    /// A stream these metrics come from (a CMap, the program, `/CIDToGIDMap`, a Type 3 glyph
    /// description) was left unread because the decode allowance [`Metrics::from_dict_within`]
    /// was given was spent: what it would have decided (code lengths, CIDs, widths, meanings, a
    /// Type 3 font's height) is a guess. It is set exactly when the allowance counted a refusal
    /// during the read ([`DecodeBudget::refused`]), which callers that share it may refuse on; a
    /// read that fails without one, such as an empty stream behind a filter nothing decodes,
    /// doesn't set it, with or without anything left.
    pub past_allowance: bool,
    /// A codespace range of the embedded CMap was dropped (not one to four bytes, or past the range
    /// limit): how the font's codes split into characters is then a guess, and a caller that must
    /// know which text a string holds (redaction) refuses to rely on it.
    pub codespaces_dropped: bool,
}

fn nums(doc: &Document, value: Option<&Object>) -> Vec<f64> {
    let Some(array) = value.map(|value| doc.resolve(value)) else { return Vec::new() };
    let Some(values) = array.as_array() else { return Vec::new() };
    values.iter().map(|entry| doc.resolve(entry).as_f64().unwrap_or_default()).collect()
}

fn dict(doc: &Document, value: Option<&Object>) -> Option<Dict> {
    doc.resolve(value?).as_dict().cloned()
}

fn strip_subset_prefix(name: &str) -> &str {
    match name.as_bytes() {
        [a, b, c, d, e, f, b'+', ..] if [a, b, c, d, e, f].into_iter().all(u8::is_ascii_uppercase) => &name[7..],
        _ => name,
    }
}

fn glyphless_font_name(name: &str) -> bool {
    let name = strip_subset_prefix(name).as_bytes();
    [b"glyphless".as_slice(), b"hiddenhorzocr", b"hiddenvertocr"]
        .into_iter()
        .any(|prefix| name.get(..prefix.len()).is_some_and(|actual| actual.eq_ignore_ascii_case(prefix)))
}

fn has_glyphless_font_name(doc: &Document, font: &Dict) -> bool {
    let recognized = |name: Option<&[u8]>| name.is_some_and(|name| glyphless_font_name(&String::from_utf8_lossy(name)));
    if recognized(font.name(b"BaseFont")) {
        return true;
    }
    let descendant = first_descendant(doc, font);
    let metrics_owner = descendant.as_ref().unwrap_or(font);
    if descendant.is_some() && recognized(metrics_owner.name(b"BaseFont")) {
        return true;
    }
    metrics_owner.get(b"FontDescriptor").is_some_and(|descriptor| doc.resolve(descriptor).as_dict().is_some_and(|d| recognized(d.name(b"FontName"))))
}

/// If every non-zero `/CIDToGIDMap` entry (skipping CID 0) maps to the exact same glyph ID and
/// there are at least 64 such entries, returns that shared glyph ID.
fn shared_single_gid(map: &[u8]) -> Option<usize> {
    let mut candidate = 0;
    let mut matches = 0;
    for pair in map.as_chunks::<2>().0.iter().skip(1) {
        let gid = u16::from_be_bytes(*pair);
        match gid {
            0 => {}
            gid if candidate == 0 || candidate == gid => {
                candidate = gid;
                matches += 1;
            }
            _ => return None,
        }
    }
    (matches >= 64).then_some(usize::from(candidate))
}

fn outlines<'a>(loca: &'a skrifa::raw::tables::loca::Loca<'_>) -> impl Iterator<Item = bool> + 'a {
    let offsets = (0..=loca.len().min(65536)).map(move |i| loca.get_raw(i));
    offsets.clone().zip(offsets.skip(1)).map(|(start, end)| start.zip(end).is_some_and(|(a, b)| a < b))
}

fn only_outlined_gid_from_loca(loca: &skrifa::raw::tables::loca::Loca<'_>) -> Option<usize> {
    let mut glyphs = outlines(loca).enumerate().skip(1).filter_map(|(i, drawn)| drawn.then_some(i));
    let only = glyphs.next()?;
    glyphs.next().is_none().then_some(only)
}

/// Returns `Some(gid)` when the TrueType program in `face` has exactly one outlined glyph ID.
fn only_outlined_gid(face: &skrifa::FontRef<'_>) -> Option<usize> {
    use skrifa::raw::TableProvider as _;
    let loca = face.loca(None).ok()?;
    only_outlined_gid_from_loca(&loca)
}

/// Whether `descendant`'s `/CIDToGIDMap` stream maps at least 64 CIDs solely to `mapped_gid`.
/// Returns `None` if decoding failed or spent the allowance.
fn stream_shares_single_gid(doc: &Document, descendant: Option<&Dict>, mapped_gid: usize, budget: &mut DecodeBudget) -> Option<bool> {
    let reference = descendant.and_then(|dict| dict.get(b"CIDToGIDMap"));
    let Some(value) = reference.map(|value| doc.resolve(value)) else { return Some(false) };
    let Object::Stream(stream) = value.as_ref() else { return Some(false) };
    let refusals = budget.refused();
    match budget.decode_stages_within(doc, stream, MAX_CID_TO_GID) {
        Ok(bytes) => Some(shared_single_gid(&bytes) == Some(mapped_gid)),
        Err(_) => (budget.refused() == refusals).then_some(false),
    }
}

#[cfg(test)]
fn is_glyphless(doc: &Document, font: &Dict) -> bool {
    let mut budget = DecodeBudget::new(usize::MAX, 0);
    let mut reads = Reads::new(doc, &mut budget);
    has_glyphless_font_name(doc, font) || composite_outlines_and_glyphless(doc, font, false, None, &mut reads).1
}

/// Whether `font`'s `/Encoding` is the name Identity-H, given directly or through a reference,
/// as [`Metrics::from_dict`] reads it (a Type 0 font's `/Encoding` may be indirect).
fn identity_h(doc: &Document, font: &Dict) -> bool {
    font.get(b"Encoding").is_some_and(|e| doc.resolve(e).as_name() == Some(b"Identity-H".as_slice()))
}

/// Whether `base_font` (subset tag allowed) names a legacy Indic font family that is laid out in
/// visual order (Kruti Dev, DevLys, Chanakya, Shusha, Shivaji, Walkman, Akruti, APS-DV, DV-TT…).
fn legacy_indic_font(base_font: &str) -> bool {
    let name = strip_subset_prefix(base_font).as_bytes();
    let prefixes = [b"aps-".as_slice(), b"dv-"];
    let names = [b"kruti".as_slice(), b"devlys", b"chanakya", b"shusha", b"shivaji", b"walkman", b"akruti"];
    prefixes.into_iter().any(|word| name.get(..word.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(word)))
        || names.into_iter().any(|word| name.windows(word.len()).any(|window| window.eq_ignore_ascii_case(word)))
}

/// A source PDF's sfnt program for an in-memory editor. Never a bundled font or an export
/// fallback. Type 1/Type 3 programs cannot be consumed by an sfnt text renderer.
pub fn embedded_sfnt(doc: &Document, font: &Dict) -> Option<Vec<u8>> {
    // No total: one font's two programs, and the metrics read that may adapt one, are each
    // bounded by that stream's own limit.
    embedded_sfnt_within(doc, font, &mut DecodeBudget::new(usize::MAX, 0))
}

/// The largest embedded sfnt program read for the editor.
const MAX_SFNT: usize = 16 << 20;

/// [`embedded_sfnt`], decoding against `budget`, which an enumeration of a page's fonts shares:
/// each program decoded is charged whether or not it turns out to be usable, and so are the
/// streams of the metrics read that adapts a program without a Unicode cmap.
pub fn embedded_sfnt_within(doc: &Document, font: &Dict, budget: &mut DecodeBudget) -> Option<Vec<u8>> {
    if has_glyphless_font_name(doc, font) {
        return None;
    }
    let descendant = first_descendant(doc, font);
    let descriptor = dict(doc, descendant.as_ref().unwrap_or(font).get(b"FontDescriptor"))?;
    let program_keys = [b"FontFile2".as_slice(), b"FontFile3".as_slice()];
    for key in program_keys {
        let Some(object) = descriptor.get(key).map(|value| doc.resolve(value)) else { continue };
        let Object::Stream(stream) = object.as_ref() else { continue };
        let Ok(bytes) = budget.decode_stages_within(doc, stream, MAX_SFNT) else { continue };
        if let Some(adapted) = adapt_program(bytes, doc, font, descendant.as_ref(), budget) {
            return Some(adapted);
        }
    }
    None
}

fn adapt_program(mut bytes: Vec<u8>, doc: &Document, font: &Dict, descendant: Option<&Dict>, budget: &mut DecodeBudget) -> Option<Vec<u8>> {
    use skrifa::{MetadataProvider as _, raw::TableProvider as _};
    let face = skrifa::FontRef::from_index(&bytes, 0).ok()?;
    if face.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default()).units_per_em == 0 {
        return None;
    }
    let charmap = face.charmap();
    let has_unicode = charmap.mappings().next().is_some();
    let single_gid = only_outlined_gid(&face);
    let composite = font.name(b"Subtype") == Some(b"Type0");
    let repairable = !composite || identity_h(doc, font);
    let thai = font.name(b"BaseFont").is_some_and(|name| thai::thai_family(&String::from_utf8_lossy(name)));
    if (has_unicode && !thai) || !repairable {
        let usable = has_unicode && single_gid.is_none_or(|gid| stream_shares_single_gid(doc, descendant, gid, budget) == Some(false));
        return usable.then_some(bytes);
    }
    let m = Metrics::from_dict_with_glyphless(doc, font, budget, single_gid.is_none().then_some(false));
    if m.past_allowance || m.glyphless {
        return None;
    }
    let mut map = std::collections::BTreeMap::new();
    if m.composite {
        let refused = budget.refused();
        match composite_glyph_maps(doc, font, &bytes, &m, budget) {
            Some((entries, _)) => map = entries,
            None if budget.refused() > refused => return None,
            None => {}
        }
        if has_unicode {
            if map.keys().all(|&scalar| char::from_u32(scalar).is_some_and(|c| charmap.map(c).is_some())) {
                return Some(bytes);
            }
            map.extend(charmap.mappings().filter(|(_, gid)| gid.to_u32() != 0).take(65537).map(|(code, gid)| (code, gid.to_u32())));
        }
    } else if has_unicode {
        return Some(bytes);
    } else if let Ok(cmap) = face.cmap() {
        for code in 0..256 {
            let character = m.unicode.text(code).and_then(|text| only_char(&text));
            let glyph = cmap.map_codepoint(code).or_else(|| cmap.map_codepoint(code + 0xf000));
            if let (Some(ch), Some(gid)) = (character, glyph)
                && gid.to_u32() != 0
            {
                map.entry(u32::from(ch)).or_insert(gid.to_u32());
            }
        }
    }
    if map.is_empty() {
        return None;
    }
    let can_use_map = append_editor_cmap(&mut bytes, &map).is_some();
    (has_unicode || can_use_map)
        .then_some(bytes)
        .filter(|program| skrifa::FontRef::new(program).is_ok_and(|font| font.charmap().mappings().next().is_some()))
}

/// The CIDs (below 65 536) of a subset Type 0 font over an embedded TrueType program whose glyph
/// has outline data, plus whether the font is a shared-glyph placeholder font. Decodes
/// `FontFile2` and `/CIDToGIDMap` at most once each against `reads`.
fn composite_outlines_and_glyphless(
    doc: &Document,
    font: &Dict,
    is_subset: bool,
    known_glyphless: Option<bool>,
    reads: &mut Reads<'_>,
) -> (Vec<u64>, bool) {
    use skrifa::raw::TableProvider as _;
    let empty = (Vec::new(), known_glyphless == Some(true));
    if empty.1 || (!is_subset && known_glyphless == Some(false)) {
        return empty;
    }
    let Some(descendant) = first_descendant(doc, font) else { return empty };
    let map = descendant.get(b"CIDToGIDMap").map(|value| doc.resolve(value));
    let mut check_gid = None;
    if !is_subset {
        let Some(Object::Stream(stream)) = map.as_deref() else { return empty };
        check_gid = reads.decode(stream, MAX_CID_TO_GID).as_deref().and_then(shared_single_gid);
        if check_gid.is_none() {
            return empty;
        }
    }
    let Some(descriptor) = dict(doc, descendant.get(b"FontDescriptor")) else { return empty };
    let Some(program) = descriptor.get(b"FontFile2").map(|value| doc.resolve(value)) else { return empty };
    let Object::Stream(stream) = program.as_ref() else { return empty };
    let Some(bytes) = reads.decode(stream, MAX_SFNT) else { return empty };
    let Ok(face) = skrifa::FontRef::from_index(&bytes, 0) else { return empty };
    let Ok(loca) = face.loca(None) else { return empty };
    if let Some(check) = check_gid {
        return (Vec::new(), only_outlined_gid_from_loca(&loca) == Some(check));
    }
    match map.as_deref() {
        None | Some(Object::Name(_)) => (bit_set_below_64k(outlines(&loca).enumerate().filter_map(|(i, yes)| yes.then_some(i as u32))), false),
        Some(Object::Stream(stream)) => {
            let Some(bytes) = reads.decode(stream, MAX_CID_TO_GID) else { return empty };
            let drawn = outlines(&loca).collect::<Vec<_>>();
            if known_glyphless.is_none()
                && let Some(gid) = shared_single_gid(&bytes)
                && drawn.get(gid) == Some(&true)
                && drawn.iter().skip(1).filter(|&&yes| yes).take(2).count() == 1
            {
                return (Vec::new(), true);
            }
            let cids = bytes.as_chunks::<2>().0.iter().enumerate().filter_map(|(i, pair)| {
                let index = usize::from(u16::from_be_bytes(*pair));
                drawn.get(index).copied().unwrap_or(false).then_some(i as u32)
            });
            (bit_set_below_64k(cids), false)
        }
        _ => empty,
    }
}

/// A simple font with no `/Widths` is drawn (and found by text search) with its embedded
/// program's own advances, so measure with them too; a standard-14 guess from the name can be
/// wider and leave the end of a line outside a redaction mark (#2130). The glyph is looked up
/// the way the renderer does: the encoding's character in the Unicode cmap, else the code itself
/// (as in a symbolic cmap), else `.notdef`. Only sfnt programs are read; others keep the guess.
fn embedded_widths(doc: &Document, font: &Dict, m: &mut Metrics, reads: &mut Reads<'_>) {
    let Some(descriptor) = dict(doc, font.get(b"FontDescriptor")) else { return };
    let widths = [b"FontFile2".as_slice(), b"FontFile3"].into_iter().find_map(|key| {
        let object = doc.resolve(descriptor.get(key)?);
        let Object::Stream(stream) = object.as_ref() else { return None };
        program_widths(&reads.decode(stream, MAX_SFNT)?, m)
    });
    if let Some(widths) = widths {
        m.widths = widths;
        m.first = 0;
    }
}

fn program_widths(bytes: &[u8], m: &Metrics) -> Option<Vec<f64>> {
    use skrifa::{
        GlyphId, MetadataProvider as _,
        instance::{LocationRef, Size},
        raw::TableProvider as _,
    };
    let face = skrifa::FontRef::from_index(bytes, 0).ok()?;
    let size = Size::unscaled();
    let location = LocationRef::default();
    let units = f64::from(face.metrics(size, location).units_per_em);
    if units == 0.0 {
        return None;
    }
    let advances = face.glyph_metrics(size, location);
    let charmap = face.charmap();
    let cmap = face.cmap().ok();
    let present = |glyph: &GlyphId| *glyph != GlyphId::NOTDEF;
    let width_at = |code| {
        let scalar = m.unicode.encoding.get(&code).and_then(|value| only_char(value));
        let mut glyph = scalar.and_then(|ch| charmap.map(ch)).filter(present);
        if let (None, Some(cmap)) = (glyph, &cmap) {
            glyph = [code, code + 0xf000, code + 0xf100, code + 0xf200].into_iter().find_map(|symbol| cmap.map_codepoint(symbol).filter(present));
        }
        let width = match (glyph, m.subset) {
            (Some(gid), _) => advances.advance_width(gid),
            (None, false) => advances.advance_width(GlyphId::NOTDEF),
            (None, true) => None,
        };
        width.map_or(0.0, |w| f64::from(w) * 1000.0 / units)
    };
    Some((0..256).map(width_at).collect())
}

/// Add or replace an editor-only cmap with a bounded Unicode format-12 table.
/// Checked ranges prevent damaged sfnt offsets from indexing outside the source program.
fn append_editor_cmap(bytes: &mut Vec<u8>, mappings: &std::collections::BTreeMap<u32, u32>) -> Option<()> {
    if mappings.len() > 65536 {
        return None;
    }
    let cmap = editor_cmap(mappings);
    let original_count = usize::from(u16::from_be_bytes(bytes.get(4..6)?.try_into().ok()?));
    if !(1..=256).contains(&original_count) {
        return None;
    }
    let directory_end = 12 + original_count * 16;
    let mut tables = std::collections::BTreeMap::new();
    tables.insert(*b"cmap", cmap.as_slice());
    for record in bytes.get(12..directory_end)?.as_chunks::<16>().0 {
        let tag: [u8; 4] = record[0..4].try_into().ok()?;
        if tag == *b"cmap" {
            continue;
        }
        let start = usize::try_from(be(&record[8..12])).ok()?;
        let len = usize::try_from(be(&record[12..16])).ok()?;
        if start < directory_end && len != 0 {
            return None;
        }
        if tables.insert(tag, bytes.get(start..start.checked_add(len)?)?).is_some() {
            return None;
        }
    }
    let count = u16::try_from(tables.len()).ok()?;
    if count > 256 {
        return None;
    }
    let selector = count.ilog2() as u16;
    let search_range = 16u16 << selector;
    let mut program = Vec::with_capacity(bytes.len().saturating_add(cmap.len()).saturating_add(16));
    program.extend_from_slice(bytes.get(..4)?);
    for word in [count, search_range, selector, count * 16 - search_range] {
        program.extend_from_slice(&word.to_be_bytes());
    }
    program.resize(12 + usize::from(count) * 16, 0);
    let mut adjustment = None;
    for (i, (tag, data)) in tables.into_iter().enumerate() {
        let start = program.len();
        // A font collection may share bytes; the resulting standalone sfnt is bounded.
        if start.checked_add(data.len())? > MAX_SFNT + cmap.len() + 4096 {
            return None;
        }
        program.extend_from_slice(data);
        if tag == *b"head" {
            if data.len() < 12 {
                return None;
            }
            program[start + 8..start + 12].fill(0);
            adjustment = Some(start + 8);
        }
        let checksum = sfnt_checksum(&program[start..]);
        program.resize(program.len().next_multiple_of(4), 0);
        let slot = 12 + i * 16;
        program[slot..slot + 4].copy_from_slice(&tag);
        program[slot + 4..slot + 8].copy_from_slice(&checksum.to_be_bytes());
        program[slot + 8..slot + 12].copy_from_slice(&u32::try_from(start).ok()?.to_be_bytes());
        program[slot + 12..slot + 16].copy_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
    }
    if let Some(start) = adjustment {
        let sum = 0xb1b0afba_u32.wrapping_sub(sfnt_checksum(&program));
        program[start..start + 4].copy_from_slice(&sum.to_be_bytes());
    }
    *bytes = program;
    Some(())
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let (words, suffix) = data.as_chunks::<4>();
    let mut pad = [0; 4];
    pad[..suffix.len()].copy_from_slice(suffix);
    words.iter().map(|word| u32::from_be_bytes(*word)).fold(u32::from_be_bytes(pad), u32::wrapping_add)
}

fn editor_cmap(mappings: &std::collections::BTreeMap<u32, u32>) -> Vec<u8> {
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for (&code, &gid) in mappings {
        if let Some((first, last, base)) = groups.last_mut()
            && last.checked_add(1) == Some(code)
            && base.checked_add(code - *first) == Some(gid)
        {
            *last = code;
        } else {
            groups.push((code, code, gid));
        }
    }
    let mut cmap = Vec::with_capacity(28 + groups.len() * 12);
    cmap.extend_from_slice(&[0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12, 0, 12, 0, 0]);
    for word in [16 + groups.len() as u32 * 12, 0, groups.len() as u32] {
        cmap.extend_from_slice(&word.to_be_bytes());
    }
    for (first, last, gid) in groups {
        for word in [first, last, gid] {
            cmap.extend_from_slice(&word.to_be_bytes());
        }
    }
    cmap
}

fn descriptor_flags(doc: &Document, descriptor: &Dict) -> u32 {
    let value = descriptor.get(b"Flags").and_then(|v| doc.resolve(v).as_f64()).unwrap_or(0.0) as i64;
    u32::try_from(value).unwrap_or(0)
}

/// Most mappings a CMap may add, where each `bfchar` or array-form entry counts one and each sequential
/// range counts two (it covers at least two codes). So a CMap with at most this many codes is kept whole;
/// mappings past the budget are ignored, so a stream of them can't take minutes or gigabytes.
const MAX_CMAP_ENTRIES: usize = 1 << 20;
/// Most codespace or CID ranges kept from a CMap; Adobe's largest published CMaps have a few
/// thousand.
const MAX_CMAP_RANGES: usize = 1 << 16;
/// Largest decoded Encoding or ToUnicode CMap stream read; real CMaps stay well under it, and a larger
/// one is left unread (behind one filter not decoded past it; behind several, see `Reads::decode`).
const MAX_CMAP_BYTES: usize = 16 << 20;
/// Largest decoded `/CIDToGIDMap` stream read: two bytes for each CID below 65,536.
const MAX_CID_TO_GID: usize = 1 << 17;

/// The streams one reading of a font decodes, against the caller's allowance, and whether one was
/// left unread because that allowance was spent.
struct Reads<'a> {
    doc: &'a Document,
    budget: &'a mut DecodeBudget,
    refused: bool,
}

impl<'a> Reads<'a> {
    fn new(doc: &'a Document, budget: &'a mut DecodeBudget) -> Self {
        Self { doc, budget, refused: false }
    }

    /// `stream` decoded within `max` and the allowance, its `/DecodeParms` read where they are given
    /// by reference too, through a view of the stream that copies no more of its dictionary than
    /// its filters and parameters; `None` when it can't be, noting when the allowance is why.
    ///
    /// Each of its filter stages is held to `max`, as a decode without an allowance holds it, and
    /// the stages together to `max` for each of them ([`DecodeBudget::decode_stages_within`]): a
    /// map of 65,536 CIDs behind ASCIIHex and Flate, its Flate data smaller than the map, makes
    /// all of `MAX_CID_TO_GID` in its last stage, with the hex stage's output on top. So a stream
    /// reads here when it reads without an allowance and what is left pays for it. A stream with a
    /// stage past `max` is unread. When what is left is more than what the stages before that one
    /// made and `max`, it is charged those two and isn't refused; otherwise, with more left than
    /// the stages' total (behind one filter, `max`), it is charged that total and isn't refused;
    /// with no more left than that total, it spends all of it and counts as refused. Only what
    /// the allowance counts as refused ([`DecodeBudget::refused`]) is noted: a read that fails
    /// without one, such as an empty stream behind a filter nothing decodes, fails the same with
    /// more left, and callers that refuse on that count must agree with [`Metrics::past_allowance`].
    fn decode(&mut self, stream: &Stream, max: usize) -> Option<Vec<u8>> {
        let refused = self.budget.refused();
        match self.budget.decode_stages_within(self.doc, stream, max) {
            Ok(data) => Some(data),
            Err(_) => {
                self.refused |= self.budget.refused() > refused;
                None
            }
        }
    }
}

/// Most Type 3 glyph descriptions read for their `d1` box. A simple font shows at most 256 codes.
const MAX_TYPE3_GLYPHS: usize = 256;
/// Largest decoded Type 3 glyph description read for its `d1` box; a larger one is skipped.
const MAX_TYPE3_GLYPH_BYTES: usize = 64 << 10;
/// Decoded bytes all of one font's glyph descriptions may take together.
const MAX_TYPE3_FONT_BYTES: usize = 4 << 20;
/// Farthest a Type 3 glyph box reaches from the baseline, in text space per unit of font size. A
/// bitmap font drawn in page units at `0.01 Tf` is a few thousand; past this a box is garbage, and
/// clamping it keeps the run boxes built from it finite.
const MAX_TYPE3_EXTENT: f64 = 1e6;

/// The union of the boxes a Type 3 font's glyph descriptions declare with `d1` (ISO 32000-2
/// §9.6.4, Table 111), in glyph space, and whether every description chosen was read; `None` when
/// no glyph declares one (`d0` glyphs don't). The descriptions the encoding's `/Differences`
/// names are chosen, since it "shall specify the complete character encoding" (Table 110); only a
/// font without one has its first descriptions chosen. Reads at most [`MAX_TYPE3_GLYPHS`]
/// descriptions within [`MAX_TYPE3_FONT_BYTES`], each charged to the reading's allowance too.
fn type3_glyph_box(doc: &Document, font: &Dict, reads: &mut Reads<'_>) -> Option<([f64; 4], bool)> {
    let procedures = dict(doc, font.get(b"CharProcs"))?;
    let encoding = dict(doc, font.get(b"Encoding"));
    let differences = encoding.as_ref().and_then(|e| e.get(b"Differences")).map(|o| doc.resolve(o));
    let mut seen = HashSet::new();
    let mut chosen = Vec::new();
    for name in differences.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_name) {
        if let Some(proc) = procedures.get(name)
            && seen.insert(name)
        {
            chosen.push(proc);
            if chosen.len() > MAX_TYPE3_GLYPHS {
                break;
            }
        }
    }
    let mut complete = if chosen.is_empty() {
        chosen.extend(procedures.iter().take(MAX_TYPE3_GLYPHS).map(|(_, value)| value));
        procedures.len() <= MAX_TYPE3_GLYPHS
    } else {
        chosen.len() <= MAX_TYPE3_GLYPHS && encoding.as_ref().is_none_or(|d| !d.contains(b"BaseEncoding"))
    };
    let mut total = MAX_TYPE3_FONT_BYTES;
    let mut envelope = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for value in chosen.into_iter().take(MAX_TYPE3_GLYPHS) {
        let object = doc.resolve(value);
        let Object::Stream(stream) = object.as_ref() else { continue };
        if reads.budget.refuses(stream) {
            reads.refused = true;
            complete = false;
            break;
        }
        let initial = reads.budget.remaining();
        let refusals = reads.budget.refused();
        let box_data = reads.budget.decode_with_damage(doc, stream, total.min(MAX_TYPE3_GLYPH_BYTES));
        let charged = initial.saturating_sub(reads.budget.remaining());
        total = total.saturating_sub(charged);
        match box_data {
            Ok((data, _)) => {
                if let Some([x, y, end_x, end_y]) = d1_box(&data) {
                    envelope[0] = envelope[0].min(x).min(end_x);
                    envelope[1] = envelope[1].min(y).min(end_y);
                    envelope[2] = envelope[2].max(x).max(end_x);
                    envelope[3] = envelope[3].max(y).max(end_y);
                }
            }
            Err(_) => {
                let refused = reads.budget.refused() > refusals;
                reads.refused |= refused;
                if refused || total == 0 {
                    complete = false;
                    break;
                }
            }
        }
    }
    envelope[0].is_finite().then_some((envelope, complete))
}

/// The glyph box `llx lly urx ury` of a glyph description that begins with `wx wy llx lly urx ury
/// d1`; `None` for `d0` or anything else first.
fn d1_box(data: &[u8]) -> Option<[f64; 4]> {
    let mut lexer = Lexer::new(data);
    let read = |lexer: &mut Lexer<'_>| match lexer.next()? {
        Tok::Word(bytes) => std::str::from_utf8(bytes).ok()?.parse::<f64>().ok().filter(|&value| value.is_finite()),
        _ => None,
    };
    read(&mut lexer)?;
    read(&mut lexer)?;
    let mut bounds = [0.0; 4];
    for coordinate in &mut bounds {
        *coordinate = read(&mut lexer)?;
    }
    (lexer.next()? == Tok::Word(b"d1")).then_some(bounds)
}

/// The lowest and highest text-space y of the glyph-space box `r` under a font matrix whose
/// y column is `b`, `d`, `f` (§9.2.4): a flipped matrix (`d < 0`) turns the box over. `None`
/// when the box has no height in text space or the numbers overflow; clamped to
/// [`MAX_TYPE3_EXTENT`].
fn text_y_extent([x0, y0, x1, y1]: [f64; 4], b: f64, d: f64, f: f64) -> Option<(f64, f64)> {
    let (ax, bx) = if b < 0.0 { (x1, x0) } else { (x0, x1) };
    let (ay, by) = if d < 0.0 { (y1, y0) } else { (y0, y1) };
    let lo = b * ax + d * ay + f;
    let hi = b * bx + d * by + f;
    (lo.is_finite() && hi.is_finite() && lo < hi).then_some((lo.max(-MAX_TYPE3_EXTENT), hi.min(MAX_TYPE3_EXTENT)))
}

/// Code → Unicode of a font. Explicit mappings and sequential ranges are kept as declared, so a range
/// costs one record however many codes it covers; where two overlap, the one declared later wins.
#[derive(Clone, Debug, Default, PartialEq)]
struct Unicode {
    /// Simple fonts: the encoding table and `/Differences`, which ToUnicode overrides.
    encoding: HashMap<u32, String>,
    /// `bfchar` and array-form entries: the text of each code, with the declaration order of its last one.
    explicit: HashMap<u32, (u32, String)>,
    /// Sequential `bfrange` records, in declaration order.
    ranges: Vec<BfRange>,
    /// Which record covers each stretch of codes; see [`cover_index`].
    cover: Vec<(u64, Option<usize>)>,
    /// The latest-declared range covering each code below 65 536, as an index into `ranges` (`u32::MAX` for
    /// none); empty without ranges. See [`owners_below_64k`].
    low: Vec<u32>,
    /// One bit per code below 65 536 that has an explicit entry; empty without any. A miss then skips the
    /// hash lookup. See [`bit_set_below_64k`].
    explicit_low: Vec<u64>,
    /// Codes of `encoding` whose text is a reading of numbered glyph names, not stated by the font.
    guessed: HashSet<u32>,
}

/// A sequential `bfrange`: code `lo + k` (up to `hi`) maps to `units` with its last unit moved on by `k`.
#[derive(Clone, Debug, PartialEq)]
struct BfRange {
    lo: u32,
    hi: u32,
    /// Declaration order, shared with the explicit entries.
    seq: u32,
    units: Box<[u16]>,
}

impl Unicode {
    fn may_be_explicit(&self, code: u32) -> bool {
        code >= 65536 || contains_bit(&self.explicit_low, code)
    }

    fn covering(&self, code: u32) -> Option<&BfRange> {
        let id = if code < 65536 { *self.low.get(code as usize)? as usize } else { owner(&self.cover, code)? };
        self.ranges.get(id)
    }

    fn text(&self, code: u32) -> Option<Cow<'_, str>> {
        let sequential = self.covering(code);
        let exact = self.may_be_explicit(code).then(|| self.explicit.get(&code)).flatten();
        match (exact, sequential) {
            (Some((priority, text)), item) if item.is_none_or(|r| *priority >= r.seq) => Some(Cow::Borrowed(text)),
            (_, Some(item)) => Some(Cow::Owned(item.text_at(code))),
            _ => self.encoding.get(&code).map(|s| Cow::Borrowed(s.as_str())),
        }
    }
}

impl BfRange {
    fn text_at(&self, code: u32) -> String {
        let Some((&tail, prefix)) = self.units.split_last() else { return String::new() };
        let tail = tail.wrapping_add(code.saturating_sub(self.lo) as u16);
        char::decode_utf16(prefix.iter().copied().chain(std::iter::once(tail))).map(|v| v.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    }

    fn first_code(&self, ch: char, valid: impl Fn(u32) -> bool) -> Option<u32> {
        let try_unit = |unit: u16, base: u16| {
            let offset = u32::from(unit.wrapping_sub(base));
            let code = self.lo.checked_add(offset)?;
            (code <= self.hi && valid(code)).then_some(code)
        };
        match self.units.as_ref() {
            [base] if ch == char::REPLACEMENT_CHARACTER => {
                let offsets = [(0xD800u16, 0xDFFFu16), (0xFFFD, 0xFFFD)];
                let mut best = None;
                for (first, last) in offsets {
                    let shift = first.wrapping_sub(*base);
                    let clipped = if (*base >= first) && (*base <= last) { 0 } else { shift };
                    let Some(start) = self.lo.checked_add(u32::from(clipped)) else { continue };
                    let mut unit = base.wrapping_add(clipped);
                    for code in start..=self.hi.min(best.unwrap_or(u32::MAX)) {
                        if !(first..=last).contains(&unit) {
                            break;
                        }
                        if valid(code) {
                            best = Some(code);
                            break;
                        }
                        unit = unit.wrapping_add(1);
                    }
                    if clipped == 0 && shift != 0 {
                        let Some(wrapped) = self.lo.checked_add(u32::from(shift)) else { continue };
                        for (code, _) in (wrapped..=self.hi.min(best.unwrap_or(u32::MAX))).zip(first..*base) {
                            if valid(code) {
                                best = Some(code);
                                break;
                            }
                        }
                    }
                }
                best
            }
            [base] => try_unit(u16::try_from(u32::from(ch)).ok()?, *base),
            [high, base] => {
                let mut utf16 = [0; 2];
                let [a, b] = ch.encode_utf16(&mut utf16) else { return None };
                (*high == *a).then(|| try_unit(*b, *base)).flatten()
            }
            _ => None,
        }
    }
}

/// A token of a CMap stream (PostScript syntax, ISO 32000-2 §9.10.3).
#[derive(Debug, PartialEq)]
enum Tok<'a> {
    /// A `<…>` string; `None` when it isn't an even number of hex digits.
    Hex(Option<Vec<u8>>),
    Open,
    Close,
    /// An operator, number or name (with its `/`), a `(…)` string or a `<<`/`>>`.
    Word(&'a [u8]),
}

/// Splits a CMap into tokens without assuming whitespace between them (`<01><0041>` is two
/// strings), skipping `%` comments.
struct Lexer<'a>(&'a [u8]);

impl<'a> Lexer<'a> {
    fn new(source: &'a [u8]) -> Self {
        Self(source)
    }

    fn take(&mut self, n: usize) -> &'a [u8] {
        let (token, rest) = self.0.split_at(n.min(self.0.len()));
        self.0 = rest;
        token
    }

    fn skip_literal(&mut self) {
        let mut level = 1usize;
        while let Some(&b) = self.0.first() {
            self.take(1);
            match b {
                b'\\' => {
                    self.take(1);
                }
                b'(' => level += 1,
                b')' => {
                    level -= 1;
                    if level == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn hex(&mut self) -> Tok<'a> {
        let end = self.0.iter().position(|&b| b == b'>');
        let Some(end) = end else {
            self.0 = &[];
            return Tok::Hex(None);
        };
        let content = self.take(end);
        self.take(1);
        let mut bytes = Vec::new();
        let mut high = None;
        for b in content.iter().copied().filter(|b| !space(*b)) {
            let nibble = match b {
                b'0'..=b'9' => b - b'0',
                b'A'..=b'F' => b - b'A' + 10,
                b'a'..=b'f' => b - b'a' + 10,
                _ => return Tok::Hex(None),
            };
            if let Some(h) = high.take() {
                if bytes.len() < MAX_DESTINATION_UNITS * 2 {
                    bytes.push(h * 16 + nibble);
                }
            } else {
                high = Some(nibble);
            }
        }
        Tok::Hex((high.is_none() && !bytes.is_empty()).then_some(bytes))
    }
}

fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delimit(b: u8) -> bool {
    space(b) || b"()<>[]{}/%".contains(&b)
}

impl<'a> Iterator for Lexer<'a> {
    type Item = Tok<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let begin = self.0.iter().position(|&b| !space(b))?;
            self.take(begin);
            if self.0.first() != Some(&b'%') {
                break;
            }
            let end = self.0.iter().position(|&b| matches!(b, b'\r' | b'\n')).unwrap_or(self.0.len());
            self.take(end);
        }
        let (&first, remaining) = self.0.split_first()?;
        match first {
            b'[' => {
                self.take(1);
                Some(Tok::Open)
            }
            b']' => {
                self.take(1);
                Some(Tok::Close)
            }
            b'<' | b'>' if remaining.first() == Some(&first) => Some(Tok::Word(self.take(2))),
            b'<' => {
                self.take(1);
                Some(self.hex())
            }
            b'(' => {
                self.take(1);
                self.skip_literal();
                Some(Tok::Word(b"()"))
            }
            b'/' => {
                let len = remaining.iter().position(|&b| delimit(b)).unwrap_or(remaining.len());
                Some(Tok::Word(self.take(len + 1)))
            }
            b'>' | b')' | b'{' | b'}' => Some(Tok::Word(self.take(1))),
            _ => {
                let len = remaining.iter().position(|&b| delimit(b)).unwrap_or(remaining.len());
                Some(Tok::Word(self.take(len + 1)))
            }
        }
    }
}

fn be(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |value, &digit| (value << 8) | u32::from(digit))
}

fn style_from_name(name: &str) -> (bool, bool) {
    let name = name.split_once('+').map_or(name, |(_, family)| family).as_bytes();
    let contains = |word: &[u8]| name.windows(word.len()).any(|window| window.eq_ignore_ascii_case(word));
    (
        [b"bold".as_slice(), b"black", b"heavy", b"demi"].into_iter().any(contains),
        [b"italic".as_slice(), b"oblique", b"slanted"].into_iter().any(contains),
    )
}

/// The next entry of a `begin… end…` section: `N` tokens, or `None` at its `end` operator or
/// the end of the stream.
fn entry<'a, const N: usize>(lexer: &mut Lexer<'a>, end: &[u8]) -> Option<[Tok<'a>; N]> {
    let mut fields = std::array::from_fn(|_| Tok::Word(b""));
    for slot in &mut fields {
        let next = lexer.next()?;
        if matches!(next,Tok::Word(w) if w==end) {
            return None;
        }
        *slot = next;
    }
    Some(fields)
}

fn number(token: &Tok) -> Option<u32> {
    let Tok::Word(digits) = token else { return None };
    std::str::from_utf8(digits).ok()?.parse().ok()
}

fn hex_token<'a>(token: &'a Tok<'_>) -> Option<&'a [u8]> {
    let Tok::Hex(Some(bytes)) = token else { return None };
    Some(bytes)
}

fn code(token: &Tok) -> Option<u32> {
    let bytes = hex_token(token)?;
    (bytes.len() <= 4).then(|| be(bytes))
}

pub fn base_font_name(doc: &Document, font: &Dict) -> String {
    let name = font.name(b"BaseFont").map(|raw| String::from_utf8_lossy(raw).into_owned());
    name.or_else(|| {
        (font.name(b"Subtype") == Some(b"Type3")).then_some(())?;
        let source = doc.resolve(font.get(b"FontDescriptor")?);
        Some(String::from_utf8_lossy(source.as_dict()?.name(b"FontName")?).into_owned())
    })
    .unwrap_or_default()
}

type CodeSpace = (usize, Vec<u8>, Vec<u8>);
type CidSpan = (u32, u32, u32);

fn parse_cmap(data: &[u8]) -> (Vec<CodeSpace>, Vec<CidSpan>, bool) {
    let mut bounds: [Vec<CodeSpace>; 4] = std::array::from_fn(|_| Vec::new());
    let mut mapping = Vec::new();
    let mut seen = HashSet::new();
    let mut incomplete = false;
    let mut lexer = Lexer::new(data);
    while let Some(token) = lexer.next() {
        match token {
            Tok::Word(b"begincodespacerange") => {
                while let Some([lo, hi]) = entry(&mut lexer, b"endcodespacerange") {
                    let (Some(a), Some(b)) = (hex_token(&lo), hex_token(&hi)) else { continue };
                    let len = a.len();
                    if !(1..=4).contains(&len) || len != b.len() {
                        incomplete = true;
                        continue;
                    }
                    let key = (len, be(a), be(b));
                    if seen.contains(&key) {
                        continue;
                    }
                    if seen.len() == MAX_CMAP_RANGES {
                        incomplete = true;
                        continue;
                    }
                    seen.insert(key);
                    bounds[len - 1].push((len, a.to_vec(), b.to_vec()));
                }
            }
            Tok::Word(b"begincidrange") => {
                while let Some([from, to, id]) = entry(&mut lexer, b"endcidrange") {
                    if mapping.len() >= MAX_CMAP_RANGES {
                        continue;
                    }
                    if let (Some(lo), Some(hi), Some(cid)) = (code(&from), code(&to), number(&id)) {
                        mapping.push((lo, hi, cid));
                    }
                }
            }
            Tok::Word(b"begincidchar") => {
                while let Some([from, id]) = entry(&mut lexer, b"endcidchar") {
                    if mapping.len() >= MAX_CMAP_RANGES {
                        continue;
                    }
                    if let (Some(lo), Some(cid)) = (code(&from), number(&id)) {
                        mapping.push((lo, lo, cid));
                    }
                }
            }
            _ => {}
        }
    }
    (bounds.into_iter().flatten().collect(), mapping, incomplete)
}

impl Metrics {
    fn empty() -> Self {
        Self {
            codes: Codes::One,
            first: 0,
            widths: Vec::new(),
            cid_widths: HashMap::new(),
            cid_ranges: Spans::default(),
            cid_map: Spans::default(),
            default: 500.0,
            explicit_default: false,
            std14: None,
            std14_named: false,
            scale: 0.001,
            ascent: 0.9,
            descent: -0.25,
            composite: false,
            unicode: Unicode::default(),
            base_font: String::new(),
            subset: false,
            bold: false,
            italic: false,
            slanted: false,
            visual_order: false,
            code_len: 1,
            explicit_reverse: HashMap::new(),
            outlined_cids: Vec::new(),
            glyphless: false,
            past_allowance: false,
            codespaces_dropped: false,
        }
    }

    pub fn fallback() -> Self {
        let mut face = Self::empty();
        face.std14 = Some(crate::Std14::Helvetica);
        face.base_font = "Helvetica".into();
        for code in b' '..=b'~' {
            let ch = char::from(code);
            face.unicode.encoding.insert(u32::from(code), ch.to_string());
            face.explicit_reverse.insert(ch, u32::from(code));
        }
        face
    }

    pub fn from_dict(doc: &Document, font: &Dict) -> Self {
        Self::from_dict_within(doc, font, &mut DecodeBudget::new(usize::MAX, 0))
    }

    pub fn from_dict_within(doc: &Document, font: &Dict, allowance: &mut DecodeBudget) -> Self {
        Self::from_dict_with_glyphless(doc, font, allowance, None)
    }

    fn from_dict_with_glyphless(doc: &Document, font: &Dict, allowance: &mut DecodeBudget, known: Option<bool>) -> Self {
        let mut reads = Reads::new(doc, allowance);
        let mut face = Self::empty();
        face.base_font = base_font_name(doc, font);
        face.subset =
            face.base_font.as_bytes().get(..7).is_some_and(|v| v[6] == b'+' && v[..6].iter().all(u8::is_ascii_uppercase)) && face.base_font.len() > 7;
        let style = style_from_name(&face.base_font);
        (face.bold, face.italic, face.slanted) = (style.0, style.1, style.1);
        let subtype = font.name(b"Subtype");
        if subtype == Some(b"Type0") {
            face.configure_cid(doc, font, &mut reads);
        } else {
            face.configure_simple(doc, font, subtype == Some(b"Type3"), &mut reads);
        }
        face.glyphless = has_glyphless_font_name(doc, font);
        if face.composite && !face.glyphless {
            (face.outlined_cids, face.glyphless) = composite_outlines_and_glyphless(doc, font, face.subset, known, &mut reads);
        }
        face.unicode = unicode_map(doc, font, face.composite, &mut reads);
        if face.std14.is_some() && !face.glyphless {
            embedded_widths(doc, font, &mut face, &mut reads);
        }
        face.past_allowance = reads.refused;

        let mut inverse = HashMap::new();
        for (&id, text) in face.unicode.encoding.iter().chain(face.unicode.explicit.iter().map(|(id, (_, text))| (id, text))) {
            if let Some(ch) = only_char(text)
                && !face.text_is_guess(id)
                && face.shows(id, ch)
            {
                keep(&mut inverse, ch, id);
            }
        }
        face.explicit_reverse = inverse;
        if legacy_indic_font(&face.base_font) {
            let indic = |c: char| (0x0900..=0x0D7F).contains(&u32::from(c));
            face.visual_order =
                face.unicode.encoding.values().chain(face.unicode.explicit.values().map(|(_, s)| s)).flat_map(|s| s.chars()).any(indic)
                    || face.unicode.ranges.iter().flat_map(|r| &r.units).any(|u| (0x0900..=0x0D7F).contains(u));
        }
        face
    }

    fn configure_cid(&mut self, doc: &Document, font: &Dict, reads: &mut Reads<'_>) {
        self.composite = true;
        self.code_len = 2;
        self.default = 1000.0;
        self.codes = Codes::Two;
        if let Some(enc) = font.get(b"Encoding").map(|v| doc.resolve(v))
            && let Object::Stream(program) = enc.as_ref()
            && let Some(raw) = reads.decode(program, MAX_CMAP_BYTES)
        {
            let (ranges, cid, incomplete) = parse_cmap(&raw);
            self.codespaces_dropped = incomplete;
            self.cid_map = Spans::new(cid);
            if let Some(&(len, ref _a, ref _b)) = ranges.last() {
                self.code_len = len;
                self.codes = Codes::Ranges(ranges);
            }
        }
        if let Some(descendant) = first_descendant(doc, font) {
            if let Some(width) = resolved_number(doc, &descendant, b"DW") {
                self.default = width;
                self.explicit_default = true;
            }
            if let Some(raw) = descendant.get(b"W").map(|v| doc.resolve(v))
                && let Some(widths) = raw.as_array()
            {
                self.configure_cid_widths(doc, widths);
            }
            if let Some(descriptor) = dict(doc, descendant.get(b"FontDescriptor")) {
                self.apply_descriptor(doc, &descriptor, false);
            }
        }
    }

    fn configure_cid_widths(&mut self, doc: &Document, mut widths: &[Object]) {
        let mut spans = Vec::new();
        while let [first, second, tail @ ..] = widths {
            let Some(start) = doc.resolve(first).as_f64().map(|x| x as u32) else { break };
            let second = doc.resolve(second);
            if let Some(row) = second.as_array() {
                for (cid, entry) in (start..=u32::MAX).zip(row) {
                    if let Some(width) = doc.resolve(entry).as_f64() {
                        self.cid_widths.insert(cid, width);
                    }
                }
                widths = tail;
            } else if let Some((width, tail)) = tail.split_first() {
                if spans.len() < MAX_CMAP_ENTRIES
                    && let (Some(end), Some(width)) = (second.as_f64(), doc.resolve(width).as_f64())
                {
                    spans.push((start, end as u32, width));
                }
                widths = tail;
            } else {
                break;
            }
        }
        self.cid_ranges = Spans::new(spans);
    }

    fn configure_simple(&mut self, doc: &Document, font: &Dict, type3: bool, reads: &mut Reads<'_>) {
        let descriptor = dict(doc, font.get(b"FontDescriptor"));
        self.first = resolved_number(doc, font, b"FirstChar").unwrap_or(0.0) as u32;
        self.widths = nums(doc, font.get(b"Widths"));
        self.default = descriptor.as_ref().and_then(|d| resolved_number(doc, d, b"MissingWidth")).unwrap_or(0.0);
        let mut type3_bounds = false;
        if type3 {
            if let [a, b, _, d, _, f] = nums(doc, font.get(b"FontMatrix")).as_slice() {
                self.scale = *a;
                let computed = type3_glyph_box(doc, font, reads);
                let declared = <[f64; 4]>::try_from(nums(doc, font.get(b"FontBBox"))).ok().filter(|r| r.iter().any(|&x| x != 0.0));
                let boxes = [
                    computed.filter(|x| x.1).map(|(r, _)| (r, 0.0, 0.0)),
                    declared.map(|r| (r, 0.5, -0.1)),
                    computed.filter(|x| !x.1).map(|(r, _)| (r, 0.0, 0.0)),
                ];
                for (bounds, top, bottom) in boxes.into_iter().flatten() {
                    if let Some((min, max)) = text_y_extent(bounds, *b, *d, *f) {
                        self.ascent = max.max(top);
                        self.descent = min.min(bottom);
                        type3_bounds = true;
                        break;
                    }
                }
            }
        } else if self.widths.is_empty() {
            let matched = crate::Std14::recognise(&self.base_font);
            self.std14_named = matches!(matched, Some((_, crate::Std14Match::Alias)));
            self.std14 = Some(matched.map_or(crate::Std14::Helvetica, |(face, _)| face));
        }
        if let Some(d) = descriptor {
            self.apply_descriptor(doc, &d, type3_bounds);
        }
    }

    fn apply_descriptor(&mut self, doc: &Document, d: &Dict, geometry_has_extent: bool) {
        let flags = descriptor_flags(doc, d);
        let slanted = resolved_number(doc, d, b"ItalicAngle").is_some_and(|v| v.abs() > 0.1);
        self.slanted |= slanted;
        self.italic |= slanted || flags & 64 != 0;
        self.bold |= flags & 262144 != 0 || resolved_number(doc, d, b"FontWeight").is_some_and(|v| v >= 600.0);
        if !geometry_has_extent {
            self.ascent = resolved_number(doc, d, b"Ascent").filter(|x| *x > 300.0).map_or(0.9, |x| x.min(1500.0) * 0.001);
            self.descent = resolved_number(doc, d, b"Descent").filter(|x| *x < -50.0).map_or(-0.25, |x| x.max(-600.0) * 0.001);
        }
    }

    fn iter_codes<'a>(&'a self, mut bytes: &'a [u8]) -> impl Iterator<Item = (u32, usize)> + 'a {
        std::iter::from_fn(move || {
            if bytes.is_empty() {
                return None;
            }
            let desired = match &self.codes {
                Codes::One => 1,
                Codes::Two => 2,
                Codes::Ranges(ranges) => ranges
                    .iter()
                    .find_map(|(n, lo, hi)| {
                        bytes.get(..*n).filter(|prefix| prefix.iter().zip(lo).zip(hi).all(|((&x, &a), &b)| x >= a && x <= b)).map(|_| *n)
                    })
                    .unwrap_or_else(|| ranges.first().map_or(1, |entry| entry.0)),
            };
            let len = desired.clamp(1, bytes.len());
            let (here, tail) = bytes.split_at(len);
            bytes = tail;
            Some((be(here), len))
        })
    }

    pub fn codes(&self, bytes: &[u8]) -> Vec<(u32, usize)> {
        self.iter_codes(bytes).collect()
    }

    pub(crate) fn cid(&self, code: u32) -> u32 {
        match self.cid_map.find(code) {
            Some((lo, _, cid)) => cid.saturating_add(code - *lo),
            None if self.cid_map.is_empty() => code,
            None => 0,
        }
    }

    fn metric_for(&self, code: u32) -> Option<f64> {
        if self.composite {
            let cid = self.cid(code);
            self.cid_widths.get(&cid).copied().or_else(|| self.cid_ranges.find(cid).map(|span| span.2))
        } else {
            self.widths.get(code.checked_sub(self.first)? as usize).copied()
        }
    }
    fn standard_advance(&self, code: u32) -> Option<f64> {
        let face = self.std14?;
        let code = if matches!(face, crate::Std14::Symbol | crate::Std14::ZapfDingbats) {
            code
        } else {
            self.unicode.encoding.get(&code).and_then(|s| only_char(s)).and_then(crate::win_ansi_byte).map_or(code, u32::from)
        };
        let advance = face.width(u8::try_from(code).ok()?);
        (advance != 0.0).then_some(advance)
    }

    pub fn width(&self, code: u32) -> f64 {
        self.metric_for(code)
            .map(|w| w * self.scale)
            .or_else(|| (!self.composite).then(|| self.standard_advance(code).map(|w| w / 1000.0)).flatten())
            .unwrap_or(self.default * self.scale)
    }

    pub fn width_declared(&self, code: u32) -> bool {
        self.metric_for(code).is_some()
            || (self.composite && self.explicit_default)
            || (!self.composite && self.std14_named && self.standard_advance(code).is_some())
    }

    pub fn is_space(&self, code: u32, len: usize) -> bool {
        (code, len) == (32, 1)
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        let mut text = String::new();
        for (code, _) in self.iter_codes(bytes) {
            if let Some(entry) = self.text_of(code) {
                text.push_str(&entry);
            }
        }
        text
    }

    pub fn text_of(&self, code: u32) -> Option<Cow<'_, str>> {
        self.unicode.text(code)
    }

    pub fn text_is_guess(&self, code: u32) -> bool {
        self.unicode.guessed.contains(&code) && !self.unicode.may_be_explicit(code) && self.unicode.covering(code).is_none()
    }

    fn has_glyph(&self, code: u32) -> bool {
        if self.glyphless {
            return false;
        }
        if self.composite {
            let cid = self.cid(code);
            return cid != 0 && (!self.subset || self.metric_for(code).is_some() || self.has_outline(code).unwrap_or(self.explicit_default));
        }
        if let Some(width) = self.metric_for(code) {
            if width > 0.0 {
                return true;
            }
            return code == 32 && (!self.subset || !self.text_of(code).is_some_and(|t| t.chars().all(char::is_whitespace)));
        }
        self.widths.is_empty() && !self.subset
    }

    pub fn has_outline(&self, code: u32) -> Option<bool> {
        (self.composite && !self.outlined_cids.is_empty()).then(|| contains_bit(&self.outlined_cids, self.cid(code)))
    }

    fn shows(&self, code: u32, ch: char) -> bool {
        self.has_glyph(code) && self.text_of(code).is_some_and(|value| only_char(&value) == Some(ch))
    }

    pub fn encode(&self, text: &str) -> Option<Vec<u8>> {
        if self.glyphless || self.past_allowance && !text.is_empty() {
            return None;
        }
        let mut result = Vec::with_capacity(text.len().checked_mul(self.code_len)?);
        let mut mapped = HashMap::new();
        for ch in text.chars() {
            let id = *mapped
                .entry(ch)
                .or_insert_with(|| {
                    let mut best = self.explicit_reverse.get(&ch).copied();
                    for range in &self.unicode.ranges {
                        if best.is_some_and(|code| code <= range.lo) {
                            continue;
                        }
                        if let Some(current) = range.first_code(ch, |code| self.shows(code, ch)) {
                            best = Some(best.map_or(current, |old| old.min(current)));
                        }
                    }
                    best
                })
                .as_ref()?;
            let bytes = id.to_be_bytes();
            let at = 4 - self.code_len.clamp(1, 4);
            if bytes[..at].iter().any(|&byte| byte != 0) {
                return None;
            }
            result.extend_from_slice(&bytes[at..]);
        }
        Some(result)
    }
}

fn first_descendant(doc: &Document, font: &Dict) -> Option<Dict> {
    let values = doc.resolve(font.get(b"DescendantFonts")?);
    let instance = values.as_array()?.first()?;
    doc.resolve(instance).as_dict().cloned()
}

fn resolved_number(doc: &Document, dict: &Dict, key: &[u8]) -> Option<f64> {
    doc.resolve(dict.get(key)?).as_f64()
}

/// Most UTF-16 units kept from one ToUnicode destination: the CMap format allows destinations of up
/// to 512 bytes, and every glyph a sequential range covers builds its text from the whole of one.
const MAX_DESTINATION_UNITS: usize = 256;

/// The UTF-16 code units of CMap hex bytes, at most [`MAX_DESTINATION_UNITS`] of them.
fn unicode_units(bytes: &[u8]) -> impl Iterator<Item = u16> {
    let limited = &bytes[..bytes.len().min(MAX_DESTINATION_UNITS * 2)];
    let (pairs, tail) = limited.as_chunks::<2>();
    pairs.iter().map(|pair| u16::from_be_bytes(*pair)).chain(tail.first().map(|&b| u16::from(b) << 8))
}

fn utf16(bytes: &[u8]) -> String {
    char::decode_utf16(unicode_units(bytes)).map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// The character `s` is made of, if it is exactly one.
fn only_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// Keeps the lowest code found for `c`.
fn keep(reverse: &mut HashMap<char, u32>, c: char, code: u32) {
    reverse.entry(c).and_modify(|r| *r = (*r).min(code)).or_insert(code);
}

/// Spends `cost` of the budget; `false` when less is left.
fn spend(budget: &mut usize, cost: usize) -> bool {
    let Some(left) = budget.checked_sub(cost) else { return false };
    *budget = left;
    true
}

/// Adds an explicit mapping; `false` once the budget is spent.
fn add_explicit(out: &mut Unicode, budget: &mut usize, seq: &mut u32, code: u32, text: String) -> bool {
    if !spend(budget, 1) {
        return false;
    }
    *seq = seq.saturating_add(1);
    out.explicit.insert(code, (*seq, text));
    true
}

/// Adds a sequential range, which covers at least two codes and so costs two; `false` once the budget is spent.
fn add_range(out: &mut Unicode, budget: &mut usize, seq: &mut u32, lo: u32, hi: u32, units: Box<[u16]>) -> bool {
    if !spend(budget, 2) {
        return false;
    }
    *seq = seq.saturating_add(1);
    out.ranges.push(BfRange { lo, hi, seq: *seq, units });
    true
}

#[cfg(test)]
thread_local! {
    /// Code span records read by CID and width lookups, for the tests that keep a lookup logarithmic.
    static SPAN_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one span record read (tests only).
#[inline]
fn count_span_reads() {
    #[cfg(test)]
    SPAN_READS.with(|c| c.set(c.get().saturating_add(1)));
}

/// Code spans `(lo, hi, value)` in declaration order, where the first-declared span covering a code
/// wins, indexed so that a lookup is one binary search.
#[derive(Clone, Debug, Default, PartialEq)]
struct Spans<T> {
    spans: Vec<(u32, u32, T)>,
    /// The span covering each stretch of codes; see [`stretches`].
    cover: Vec<(u64, Option<usize>)>,
}

impl<T> Spans<T> {
    fn new(spans: Vec<(u32, u32, T)>) -> Self {
        let intervals = spans.iter().map(|span| (span.0, span.1)).collect::<Vec<_>>();
        let cover = stretches(&intervals, false);
        Self { spans, cover }
    }

    fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    fn find(&self, code: u32) -> Option<&(u32, u32, T)> {
        self.spans.get(owner(&self.cover, code)?)
    }
}

fn owner(index: &[(u64, Option<usize>)], code: u32) -> Option<usize> {
    let n = index.partition_point(|(edge, _)| {
        count_span_reads();
        *edge <= u64::from(code)
    });
    index.get(n.checked_sub(1)?)?.1
}

fn cover_index(ranges: &[BfRange]) -> Vec<(u64, Option<usize>)> {
    let bounds = ranges.iter().map(|r| (r.lo, r.hi)).collect::<Vec<_>>();
    stretches(&bounds, true)
}

/// Sort the distinct endpoints once, then paint the pieces in priority
/// order. The successor links skip already claimed pieces without visiting
/// them again, even when every interval covers the whole range.
fn stretches(spans: &[(u32, u32)], last_wins: bool) -> Vec<(u64, Option<usize>)> {
    let mut edges = Vec::with_capacity(spans.len() * 2);
    for &(lo, hi) in spans.iter().filter(|&&(lo, hi)| lo <= hi) {
        edges.push(u64::from(lo));
        edges.push(u64::from(hi) + 1);
    }
    edges.sort_unstable();
    edges.dedup();
    let mut winner = vec![None; edges.len()];
    let mut successor = (0..=edges.len()).collect::<Vec<_>>();
    for step in 0..spans.len() {
        let id = if last_wins { spans.len() - 1 - step } else { step };
        let (lo, hi) = spans[id];
        if lo > hi {
            continue;
        }
        let left = edges.partition_point(|&x| x < u64::from(lo));
        let right = edges.partition_point(|&x| x < u64::from(hi) + 1);
        let mut cursor = available(&mut successor, left);
        while cursor < right {
            winner[cursor] = Some(id);
            let next = available(&mut successor, cursor + 1);
            successor[cursor] = next;
            cursor = next;
        }
    }
    let mut result = Vec::new();
    for entry in edges.into_iter().zip(winner) {
        if result.last().is_none_or(|&(_, prev)| prev != entry.1) {
            result.push(entry);
        }
    }
    result
}

fn available(successor: &mut [usize], mut i: usize) -> usize {
    while successor[i] != i {
        let skip = successor[successor[i]];
        successor[i] = skip;
        i = skip;
    }
    i
}

fn contains_bit(words: &[u64], code: u32) -> bool {
    words.get(code as usize >> 6).is_some_and(|w| w & (1u64 << (code & 63)) != 0)
}

fn bit_set_below_64k(codes: impl Iterator<Item = u32>) -> Vec<u64> {
    let mut words = Vec::new();
    for code in codes.filter(|c| *c < 65536) {
        let i = code as usize >> 6;
        if i >= words.len() {
            words.resize(i + 1, 0);
        }
        words[i] |= 1u64 << (code & 63);
    }
    words
}

fn owners_below_64k(cover: &[(u64, Option<usize>)]) -> Vec<u32> {
    let mut table = Vec::new();
    let mut last_covered = 0usize;
    for pair in cover.windows(2) {
        let [(from, which), (end, _)] = pair else { continue };
        if *from >= 65536 {
            break;
        }
        let until = (*end).min(65536) as usize;
        table.resize(*from as usize, u32::MAX);
        table.resize(until, which.map_or(u32::MAX, |id| id as u32));
        if which.is_some() {
            last_covered = until;
        }
    }
    table.truncate(last_covered);
    table
}

/// `bfchar`/`bfrange` entries of a ToUnicode CMap, at most [`MAX_CMAP_ENTRIES`] mappings of them.
fn parse_to_unicode(data: &[u8], out: &mut Unicode) {
    parse_to_unicode_within(data, out, MAX_CMAP_ENTRIES);
}

/// [`parse_to_unicode`] with an explicit entry allowance.
fn parse_to_unicode_within(data: &[u8], out: &mut Unicode, mut remaining: usize) {
    let mut recorded = 0u32;
    let mut lexer = Lexer::new(data);
    'outer: while let Some(section) = lexer.next() {
        match section {
            Tok::Word(b"beginbfchar") => {
                while let Some([id, utf]) = entry(&mut lexer, b"endbfchar") {
                    let (Some(id), Some(utf)) = (code(&id), hex_token(&utf)) else { continue };
                    if !add_explicit(out, &mut remaining, &mut recorded, id, utf16(utf)) {
                        break 'outer;
                    }
                }
            }
            Tok::Word(b"beginbfrange") => {
                while let Some([first, last, value]) = entry(&mut lexer, b"endbfrange") {
                    let (Some(lo), Some(hi)) = (code(&first), code(&last)) else { break };
                    if value == Tok::Open {
                        let mut positions = lo..=hi;
                        for token in lexer.by_ref() {
                            if token == Tok::Close {
                                break;
                            }
                            if let (Some(position), Some(destination)) = (positions.next(), hex_token(&token))
                                && !add_explicit(out, &mut remaining, &mut recorded, position, utf16(destination))
                            {
                                break 'outer;
                            }
                        }
                    } else if let Some(destination) = hex_token(&value) {
                        let Some(delta) = hi.checked_sub(lo).filter(|x| *x < 65536) else { continue };
                        let fit = if delta == 0 {
                            add_explicit(out, &mut remaining, &mut recorded, lo, utf16(destination))
                        } else {
                            add_range(out, &mut remaining, &mut recorded, lo, hi, unicode_units(destination).collect())
                        };
                        if !fit {
                            break 'outer;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    index_unicode(out);
}

fn index_unicode(out: &mut Unicode) {
    out.cover = cover_index(&out.ranges);
    out.low = owners_below_64k(&out.cover);
    out.explicit_low = bit_set_below_64k(out.explicit.keys().copied());
}

/// A glyph name's text, by the Adobe Glyph List *algorithm* — the published naming rules, not
/// the AGL data table, which this crate does not hold.
///
/// A name is cut at its first `.`, because a suffix marks a variant of the same character rather
/// than a different one (`a.sc` is small-capital `a`, `one.oldstyle` is still `1`). What remains
/// is split on `_` into components, so a ligature name yields several characters (`f_i` is "fi").
/// Each component is read as an Annex D name, as `uniXXXX` with one or more four-hex-digit values,
/// or as `uXXXX` through `uXXXXXX`.
///
/// Returns `None` rather than a partial answer: a name is either fully understood or not, and half
/// a ligature would be worse than admitting we cannot read it.
pub fn glyph_text(name: &str) -> Option<String> {
    let mut text = String::new();
    for part in name.split_once('.').map_or(name, |(prefix, _)| prefix).split('_') {
        if let Ok(index) = crate::encodings::NAMES.binary_search_by_key(&part, |&(name, _)| name) {
            text.push(char::from_u32(crate::encodings::NAMES[index].1)?);
        } else if let Some(units) = part.strip_prefix("uni") {
            let (units, remainder) = units.as_bytes().as_chunks::<4>();
            if units.is_empty() || !remainder.is_empty() {
                return None;
            }
            for unit in units {
                text.push(glyph_scalar(unit)?);
            }
        } else {
            let digits = part.strip_prefix('u')?.as_bytes();
            if !(4..=6).contains(&digits.len()) {
                return None;
            }
            text.push(glyph_scalar(digits)?);
        }
    }
    Some(text)
}

#[cfg(test)]
fn uppercase_hex_forms(name: &str) -> bool {
    glyph_text(name).is_some()
}

fn glyph_scalar(hex: &[u8]) -> Option<char> {
    let value = hex.iter().try_fold(0, |acc, &digit| {
        let value = match digit {
            b'0'..=b'9' => digit - b'0',
            b'A'..=b'F' => digit - b'A' + 10,
            _ => return None,
        };
        Some((acc << 4) | u32::from(value))
    })?;
    char::from_u32(value)
}

/// The numbers a glyph name outside the glyph list may give its glyph: one to three letters, then
/// one to six digits, read in decimal and in hexadecimal (`G92`, `C174`), ignoring a `.` suffix.
fn glyph_name_numbers(name: &str) -> impl Iterator<Item = u32> + '_ {
    let stem = name.split('.').next().unwrap_or_default();
    (1..=3).flat_map(move |letters| {
        let digits = stem.get(..letters).zip(stem.get(letters..)).and_then(|(l, d)| {
            let ok = l.bytes().all(|b| b.is_ascii_alphabetic()) && (1..=6).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_hexdigit());
            ok.then_some(d)
        });
        digits.into_iter().flat_map(|d| [10, 16].into_iter().filter_map(move |radix| u32::from_str_radix(d, radix).ok()))
    })
}

/// Text for the `/Differences` names [`glyph_text`] cannot read that only number their glyph
/// (`/G41` … `/GFF`, as the Windows PostScript driver names the fonts it converts). The renderer's
/// text layer reads them the same way only once craft-libs#3374 lands; until then this is the editor
/// and extraction alone.
///
/// Only when every such name in `unread` sits at the code it numbers, at 0x20 or above: a font
/// whose names count its glyphs (`/C1` at 1, `/C70` at 2) says nothing about characters. A code
/// then reads as its character in `named`, the base encoding the font names. With none named it
/// reads as its Latin-1 character, not Standard's, as the text layer does; a control, or a code
/// the named table leaves undefined, reads as nothing.
fn numbered_name_texts(unread: &[(u32, String)], named: Option<&[u32; 256]>) -> Vec<(u32, String)> {
    let mut result = Vec::new();
    for (code, name) in unread {
        let Ok(index) = u8::try_from(*code) else { continue };
        let mut candidates = glyph_name_numbers(name).peekable();
        if candidates.peek().is_none() {
            continue;
        }
        if *code < 32 || !candidates.any(|n| n == *code) {
            return Vec::new();
        }
        let scalar = named.map_or(*code, |table| table[usize::from(index)]);
        if let Some(c) = char::from_u32(scalar).filter(|c| !c.is_control()) {
            result.push((*code, c.to_string()));
        }
    }
    result
}

/// [`glyph_text`] for names that stand for exactly one character.
pub fn glyph_unicode(name: &str) -> Option<char> {
    only_char(&glyph_text(name)?)
}

/// What each code of an embedded TrueType font that isn't flagged non-symbolic and names no base
/// encoding shows, by the `post` table name of the glyph its `cmap` selects (the way the renderer
/// selects it: the code, then at 0xF000, 0xF100 and 0xF200). Such a font's codes need not be
/// Standard or WinAnsi: FrameMaker files distilled with Distiller 3 number them in the Macintosh
/// glyph order, 29 below ASCII, so `Solid` read as `6ROLG` and typing set the wrong glyphs (#3962).
/// Codes without a glyph, and fonts whose `post` table names no glyphs, are left out (the latter
/// to [`symbolic_mac_roman_texts`]). A code whose glyph has no name with a Unicode value reads
/// as WinAnsi, as the renderer reads it (vendored hayro-interpret patch (79)), so the editor and
/// extraction agree: `€` for code 0x80, which Standard leaves without a character.
fn symbolic_glyph_texts(doc: &Document, font: &Dict, reads: &mut Reads<'_>) -> Vec<(u32, String)> {
    use skrifa::raw::{
        FontData, FontRead as _, TableProvider as _,
        tables::post::Post,
        types::{Tag, Version16Dot16},
    };
    let Some(bytes) = symbolic_program(doc, font, reads) else { return Vec::new() };
    let Ok(face) = skrifa::FontRef::from_index(&bytes, 0) else { return Vec::new() };
    let Ok(cmap) = face.cmap() else { return Vec::new() };
    let Some(data) = face.table_data(Tag::new(b"post")) else { return Vec::new() };
    let raw = data.as_bytes();
    let repaired = match raw {
        [0, 0, 0, version @ 1..=3, payload @ ..] => Some([&[0, *version, 0, 0], payload].concat()),
        _ => None,
    };
    let Ok(post) = Post::read(FontData::new(repaired.as_deref().unwrap_or(raw))) else { return Vec::new() };
    let version = post.version();
    if version != Version16Dot16::VERSION_1_0
        && !(version == Version16Dot16::VERSION_2_0 && post.glyph_name_index().is_some_and(|table| !table.is_empty()))
    {
        return Vec::new();
    }
    let custom = post_custom_names(&post);
    let (drawn, _) = symbolic_codes(&cmap, false);
    drawn
        .into_iter()
        .enumerate()
        .filter_map(|(i, glyph)| {
            let id = u16::try_from(glyph?.to_u32()).ok()?;
            let text = post_name(&post, &custom, id).and_then(glyph_text).or_else(|| {
                let ch = char::from_u32(crate::encodings::WIN_ANSI[i]).filter(|&ch| ch != '\0')?;
                Some(ch.to_string())
            })?;
            Some((i as u32, text))
        })
        .collect()
}

fn symbolic_program(doc: &Document, font: &Dict, reads: &mut Reads<'_>) -> Option<Vec<u8>> {
    let descriptor = dict(doc, font.get(b"FontDescriptor"))?;
    if descriptor_flags(doc, &descriptor) & 32 != 0 {
        return None;
    }
    let data = doc.resolve(descriptor.get(b"FontFile2")?);
    let Object::Stream(stream) = data.as_ref() else { return None };
    reads.decode(stream, MAX_SFNT)
}

type SymbolicCodes = [Option<skrifa::GlyphId>; 256];

fn symbolic_codes(cmap: &skrifa::raw::tables::cmap::Cmap<'_>, windows_first: bool) -> (SymbolicCodes, SymbolicCodes) {
    use skrifa::{GlyphId, raw::tables::cmap::PlatformId};
    let mut first = [None; 256];
    let mut windows = [None; 256];
    let mut mac = [None; 256];
    for record in cmap.encoding_records() {
        let (offsets, is_windows, is_mac): (&[u32], bool, bool) = match (record.platform_id(), record.encoding_id()) {
            (PlatformId::Windows, 0 | 1) => (&[0, 0xf000, 0xf100, 0xf200], true, false),
            (PlatformId::Macintosh, 0) => (&[0], false, true),
            (PlatformId::Unicode, 0) => (&[0], false, false),
            _ => continue,
        };
        let Ok(subtable) = record.subtable(cmap.offset_data()) else { continue };
        let target = if windows_first && is_windows { &mut windows } else { &mut first };
        for (code, slot) in target.iter_mut().enumerate() {
            let mac_slot = &mut mac[code];
            if slot.is_some() && !(is_mac && mac_slot.is_none()) {
                continue;
            }
            let bare = subtable.map_codepoint(code as u32);
            if is_mac && mac_slot.is_none() {
                *mac_slot = bare;
            }
            if slot.is_none() {
                *slot = bare.filter(|&gid| gid != GlyphId::NOTDEF).or_else(|| {
                    offsets[1..].iter().find_map(|offset| subtable.map_codepoint(code as u32 + offset).filter(|&gid| gid != GlyphId::NOTDEF))
                });
            }
        }
    }
    (std::array::from_fn(|i| windows[i].or(first[i])), mac)
}

/// The names a version 2.0 `post` table spells out, in order, read once. `Post::glyph_name` walks
/// this data from its start for each glyph it is asked about, which over a font program of up to
/// 16 MiB, asked about 256 codes, is work an untrusted file can make large. Reading stops at the
/// first name that can't be read, as each lookup would.
fn post_custom_names<'a>(post: &skrifa::raw::tables::post::Post<'a>) -> Vec<&'a str> {
    let Some(names) = post.string_data() else { return Vec::new() };
    let limit = post.glyph_name_index().and_then(|indices| indices.iter().map(|i| usize::from(i.get())).max());
    let standard = skrifa::raw::tables::post::DEFAULT_GLYPH_NAMES.len();
    let count = limit.map_or(0, |index| (index + 1).saturating_sub(standard));
    names.iter().take(count).map_while(|item| Some(item.ok()?.as_str())).collect()
}

/// `glyph`'s name in `post`, as `Post::glyph_name` gives it, with the table's own names from
/// [`post_custom_names`].
fn post_name<'a>(post: &skrifa::raw::tables::post::Post<'a>, custom: &[&'a str], glyph: u16) -> Option<&'a str> {
    use skrifa::raw::{tables::post::DEFAULT_GLYPH_NAMES, types::Version16Dot16};
    match post.version() {
        Version16Dot16::VERSION_1_0 => DEFAULT_GLYPH_NAMES.get(usize::from(glyph)).copied(),
        Version16Dot16::VERSION_2_0 => {
            let index = usize::from(post.glyph_name_index()?.get(usize::from(glyph))?.get());
            match index.checked_sub(DEFAULT_GLYPH_NAMES.len()) {
                None => DEFAULT_GLYPH_NAMES.get(index).copied(),
                Some(i) => custom.get(i).copied(),
            }
        }
        _ => None,
    }
}

/// The table of a Latin base encoding a simple font names.
fn named_base_table(name: Option<&[u8]>) -> Option<&'static [u32; 256]> {
    match name? {
        b"WinAnsiEncoding" => Some(&crate::encodings::WIN_ANSI),
        b"MacRomanEncoding" => Some(&crate::encodings::MAC_ROMAN),
        b"StandardEncoding" => Some(&crate::encodings::STANDARD),
        _ => None,
    }
}

/// Code → Unicode for a font: its ToUnicode CMap (for a composite font, also the name
/// `/Identity-H` or `/Identity-V`, read as code = Unicode), else (simple fonts) its encoding.
fn unicode_map(doc: &Document, font: &Dict, composite: bool, reads: &mut Reads<'_>) -> Unicode {
    let mut out = if composite { Unicode::default() } else { simple_unicode(doc, font, reads) };
    let to_unicode = font.get(b"ToUnicode").map(|value| doc.resolve(value));
    match to_unicode.as_deref() {
        Some(Object::Stream(stream)) => {
            if let Some(data) = reads.decode(stream, MAX_CMAP_BYTES) {
                parse_to_unicode(&data, &mut out);
            }
        }
        Some(Object::Name(name)) if composite && matches!(name.as_slice(), b"Identity-H" | b"Identity-V") => {
            let pages = (1u32..=255).filter(|p| !(0xd8..=0xdf).contains(p));
            let ranges = [(32, 126), (160, 255)].into_iter().chain(pages.map(|page| (page * 256, page * 256 + 255)));
            out.ranges.extend(ranges.enumerate().map(|(i, (lo, hi))| BfRange { lo, hi, seq: i as u32 + 1, units: Box::new([lo as u16]) }));
            index_unicode(&mut out);
        }
        _ => {}
    }
    out
}

fn simple_unicode(doc: &Document, font: &Dict, reads: &mut Reads<'_>) -> Unicode {
    let encoding = font.get(b"Encoding").map(|e| doc.resolve(e));
    let base_name = match encoding.as_deref() {
        Some(Object::Name(name)) => Some(name.as_slice()),
        Some(Object::Dict(dict)) => dict.name(b"BaseEncoding"),
        _ => None,
    };
    let named = named_base_table(base_name);
    let builtin_symbol = font.name(b"BaseFont").is_some_and(|raw| {
        matches!(crate::Std14::from_base_font(&String::from_utf8_lossy(raw)), Some(crate::Std14::Symbol | crate::Std14::ZapfDingbats))
    });
    let allow_latin = named.is_some() || (!builtin_symbol && base_name != Some(b"MacExpertEncoding"));
    let mut out = Unicode::default();
    if allow_latin {
        let chosen = named.unwrap_or(&crate::encodings::STANDARD);
        out.encoding.extend(chosen.iter().enumerate().filter_map(|(code, &point)| {
            let ch = char::from_u32(point).filter(|&ch| ch != '\0')?;
            Some((code as u32, ch.to_string()))
        }));
    }
    if base_name.is_none() && !builtin_symbol {
        out.encoding.extend(symbolic_glyph_texts(doc, font, reads));
        out.encoding.extend(symbolic_mac_roman_texts(doc, font, reads));
    }
    if let Some(Object::Dict(dict)) = encoding.as_deref()
        && let Some(list) = dict.get(b"Differences")
        && let Some(items) = doc.resolve(list).as_array()
    {
        let guess_names = allow_latin && matches!(font.name(b"Subtype"), Some(b"Type1" | b"MMType1" | b"Type3"));
        let mut unread = std::collections::BTreeMap::new();
        let mut code = 0;
        for item in items {
            match item {
                Object::Int(position) => code = u32::try_from((*position).max(0)).unwrap_or(u32::MAX),
                Object::Name(raw) => {
                    let name = String::from_utf8_lossy(raw);
                    if let Some(text) = glyph_text(&name) {
                        out.encoding.insert(code, text);
                        unread.remove(&code);
                    } else {
                        out.encoding.remove(&code);
                        if guess_names && code <= 255 {
                            unread.insert(code, name.into_owned());
                        }
                    }
                    code = code.saturating_add(1);
                }
                _ => {}
            }
        }
        if !unread.is_empty() {
            for (code, text) in numbered_name_texts(&unread.into_iter().collect::<Vec<_>>(), named) {
                out.guessed.insert(code);
                out.encoding.insert(code, text);
            }
        }
    }
    out
}

/// What each code of an embedded TrueType font that isn't flagged non-symbolic, names no base
/// encoding and doesn't name its glyphs shows when two things say the code is Mac OS Roman: its
/// Macintosh Roman (1, 0) `cmap` subtable selects the glyph the code draws (ISO 32000-2 §9.6.5.4:
/// single bytes "look up the associated glyph descriptions" there, and a (3, 0) subtable maps "the
/// single-byte codes in the (1, 0) subtable" prepended with 0xF0), and the glyph sits where the
/// standard Macintosh glyph order (the 258 names of a version 1.0 `post` table) puts that Mac OS
/// Roman character. So code 0x88 drawn with glyph 106, `agrave`, is `à`, where Standard has
/// nothing and WinAnsi `ˆ`, while a Windows subset in the same order whose codes are WinAnsi (0x92
/// drawn with glyph 183, `quoteright`) keeps its reading. The glyph drawn is found the way the
/// renderer finds it: the Windows (3, 0) and (3, 1) subtables first, with the code and the code at
/// 0xF000, 0xF100 and 0xF200, then the Macintosh and Unicode-platform ones. The renderer's text
/// layer reads the same codes the same way (vendored hayro-interpret patch (101)).
fn symbolic_mac_roman_texts(doc: &Document, font: &Dict, reads: &mut Reads<'_>) -> Vec<(u32, String)> {
    use skrifa::raw::{TableProvider as _, tables::post::DEFAULT_GLYPH_NAMES, types::Tag};
    let Some(bytes) = symbolic_program(doc, font, reads) else { return Vec::new() };
    let Ok(face) = skrifa::FontRef::from_index(&bytes, 0) else { return Vec::new() };
    let writes_names = face
        .table_data(Tag::new(b"post"))
        .is_some_and(|data| matches!(data.as_bytes().get(..4), Some([0, 1, 0, 0] | [0, 2, 0, 0] | [0, 0, 0, 1] | [0, 0, 0, 2])));
    if writes_names || face.cff().is_ok() {
        return Vec::new();
    }
    let Ok(cmap) = face.cmap() else { return Vec::new() };
    let (drawn, mac) = symbolic_codes(&cmap, true);
    drawn
        .into_iter()
        .zip(mac)
        .enumerate()
        .filter_map(|(code, (drawn, mac))| {
            let gid = drawn.filter(|&gid| Some(gid) == mac)?;
            let ch = char::from_u32(crate::encodings::MAC_ROMAN[code]).filter(|&c| c != '\0')?;
            let name = *DEFAULT_GLYPH_NAMES.get(gid.to_u32() as usize)?;
            (glyph_unicode(name) == Some(ch) || (code == 0xca && name == "nonbreakingspace")).then(|| (code as u32, ch.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod encoding_tests {
    use craft_pdf::cos::{Dict, Document, Object};

    use super::*;

    /// A simple Type 1 font, optionally symbolic-flagged and optionally with an `/Encoding`.
    fn simple(base: &str, flags: Option<i64>, enc: Option<Object>) -> (Document, Dict) {
        let doc = Document::new_empty();
        let mut d = Dict::new();
        d.set(b"Type".to_vec(), Object::name("Font"));
        d.set(b"Subtype".to_vec(), Object::name("Type1"));
        d.set(b"BaseFont".to_vec(), Object::name(base));
        if let Some(f) = flags {
            let mut desc = Dict::new();
            desc.set(b"Flags".to_vec(), Object::Int(f));
            d.set(b"FontDescriptor".to_vec(), Object::Dict(desc));
        }
        if let Some(e) = enc {
            d.set(b"Encoding".to_vec(), e);
        }
        (doc, d)
    }

    fn differences(items: Vec<Object>) -> Object {
        let mut enc = Dict::new();
        enc.set(b"Differences".to_vec(), Object::Array(items));
        Object::Dict(enc)
    }

    /// The glyph list specification's hex forms: `uni` and groups of exactly four uppercase
    /// digits, `u` and four to six.
    #[test]
    fn glyph_names_take_uppercase_hex_in_whole_groups() {
        assert_eq!(glyph_text("uni20ac"), None, "the specification's hex digits are uppercase");
        assert_eq!(glyph_text("u1f600"), None);
        assert_eq!(glyph_text("uni65"), None, "`uni` takes groups of exactly four digits");
        assert_eq!(glyph_text("u65"), None, "`u` takes four to six digits");
        assert_eq!(glyph_text("u0010FFFF"), None);
        assert_eq!(glyph_text("uni0065").as_deref(), Some("e"));
        assert_eq!(glyph_text("u0065").as_deref(), Some("e"), "`u` and four digits");
        assert_eq!(glyph_text("u1F600").as_deref(), Some("\u{1f600}"), "`u` and five");
        assert_eq!(glyph_text("u10FFFF").as_deref(), Some("\u{10ffff}"), "`u` and six, the last code point");
    }

    #[test]
    fn glyph_names_follow_the_naming_algorithm() {
        // Annex D names and the two hex forms, as before.
        assert_eq!(glyph_text("quotedblleft").as_deref(), Some("\u{201c}"));
        assert_eq!(glyph_text("uni20AC").as_deref(), Some("\u{20ac}"));
        assert_eq!(glyph_text("u1F600").as_deref(), Some("\u{1f600}"));
        // A suffix marks a variant of the same character, so the stem still reads.
        assert_eq!(glyph_text("a.sc").as_deref(), Some("a"));
        assert_eq!(glyph_text("one.oldstyle").as_deref(), Some("1"));
        assert_eq!(glyph_text("A.alt017").as_deref(), Some("A"));
        // `_` joins components, so a ligature name is more than one character.
        assert_eq!(glyph_text("f_i").as_deref(), Some("fi"));
        assert_eq!(glyph_text("f_f_l").as_deref(), Some("ffl"));
        assert_eq!(glyph_text("a_uni0301").as_deref(), Some("a\u{301}"));
        // `uniXXXX` carries several values, so one name can be a whole cluster.
        assert_eq!(glyph_text("uni00660069").as_deref(), Some("fi"));
        assert_eq!(glyph_text("uni004100300041").as_deref(), Some("A0A"));
        // Both forms combine with a suffix.
        assert_eq!(glyph_text("uni00660069.alt").as_deref(), Some("fi"));

        // Not names: unknown, empty, a half-read ligature, bad hex, and the `+` that
        // `from_str_radix` would otherwise accept.
        assert_eq!(glyph_text("nonsense"), None);
        assert_eq!(glyph_text(""), None);
        assert_eq!(glyph_text(".notdef"), None);
        assert_eq!(glyph_text("f_nonsense"), None, "half a ligature is not an answer");
        assert_eq!(glyph_text("uni00"), None, "not a whole four-digit value");
        assert_eq!(glyph_text("uni0041004"), None);
        assert_eq!(glyph_text("uni+041"), None, "a sign is not a hex digit");
        assert_eq!(glyph_text("u+0041"), None);
        assert_eq!(glyph_text("uniD800"), None, "a lone surrogate half is not a character");
        // Glyph-index names carry no meaning, and must not be guessed at.
        assert_eq!(glyph_text("g3"), None);
        assert_eq!(glyph_text("index42"), None);

        // `glyph_unicode` is the single-character view of the same algorithm.
        assert_eq!(glyph_unicode("uni20AC"), Some('\u{20ac}'));
        assert_eq!(glyph_unicode("a.sc"), Some('a'));
        assert_eq!(glyph_unicode("f_i"), None, "a ligature is not one character");
    }

    #[test]
    fn numbered_glyph_names_under_mac_expert_read_as_nothing() {
        let mut enc = Dict::new();
        enc.set(b"BaseEncoding".to_vec(), Object::name("MacExpertEncoding"));
        enc.set(b"Differences".to_vec(), Object::Array(vec![Object::Int(0x41), Object::name("G41")]));
        let (doc, d) = simple("Expert", None, Some(Object::Dict(enc)));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.text_of(0x41), None);
        assert!(!m.text_is_guess(0x41));
    }

    #[test]
    fn a_ligature_or_unreadable_name_in_differences_is_handled() {
        // A ligature name maps one code to two characters, so text extraction reads "fi".
        let (doc, d) = simple("Custom", None, Some(differences(vec![Object::Int(65), Object::name("f_i")])));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.decode(b"A"), "fi");

        // An unreadable name must *remove* the base encoding's letter rather than leave it
        // standing in: code 65 is no longer "A", because the font says it is something else.
        let (doc, d) = simple("Custom", None, Some(differences(vec![Object::Int(65), Object::name("g7")])));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.text_of(65), None);
        assert_eq!(m.text_of(66).as_deref(), Some("B"), "neighbouring codes keep their meaning");
    }

    /// The Windows PostScript driver names its converted fonts' glyphs `/G41` … `/GFF`, with no
    /// `/ToUnicode`: each reads as its code's character in the base encoding, as the renderer's
    /// text layer reads it, so the editor, find and redaction see the same text as copy does.
    #[test]
    fn numbered_glyph_names_at_their_own_codes_read_through_the_base_encoding() {
        let names = |base: Option<&str>, items: &[(i64, &str)]| {
            let mut enc = Dict::new();
            if let Some(b) = base {
                enc.set(b"BaseEncoding".to_vec(), Object::name(b));
            }
            let diffs = items.iter().flat_map(|(c, n)| [Object::Int(*c), Object::name(n)]).collect();
            enc.set(b"Differences".to_vec(), Object::Array(diffs));
            let (doc, d) = simple("MSTT31c5f0", None, Some(Object::Dict(enc)));
            Metrics::from_dict(&doc, &d)
        };
        let driver = [(0x41, "G41"), (0x92, "G92"), (0x96, "G96"), (0xE9, "GE9")];
        let m = names(Some("WinAnsiEncoding"), &driver);
        assert_eq!(m.decode(b"A\x92\x96\xe9"), "A\u{2019}\u{2013}\u{e9}");
        // The text is a reading of the names, which redaction must not rely on.
        assert!(m.text_is_guess(0x41) && m.text_is_guess(0x92));
        // The Standard base reads too, and so do the other font kinds that take the names.
        let m = names(Some("StandardEncoding"), &[(0x41, "G41")]);
        assert_eq!(m.text_of(0x41).as_deref(), Some("A"));
        for kind in ["MMType1", "Type3"] {
            let mut enc = Dict::new();
            enc.set(b"BaseEncoding".to_vec(), Object::name("WinAnsiEncoding"));
            enc.set(b"Differences".to_vec(), Object::Array(vec![Object::Int(0x92), Object::name("G92")]));
            let (doc, mut d) = simple("MSTT31c5f0", None, Some(Object::Dict(enc)));
            d.set(b"Subtype".to_vec(), Object::name(kind));
            assert_eq!(Metrics::from_dict(&doc, &d).text_of(0x92).as_deref(), Some("\u{2019}"), "{kind}");
        }
        let m = names(Some("MacRomanEncoding"), &[(0x8A, "G8A")]);
        assert_eq!(m.text_of(0x8A).as_deref(), Some("\u{e4}"));
        // With no base encoding named, Latin-1, whose 0x80-0x9F are controls and read as nothing.
        let m = names(None, &driver);
        assert_eq!(m.decode(b"A\x92\x96\xe9"), "A\u{e9}");
        // A name numbering another code makes every numbered name in the font a count, not a code.
        let m = names(Some("WinAnsiEncoding"), &[(0x41, "G41"), (0x42, "G01")]);
        assert_eq!((m.text_of(0x41), m.text_of(0x42)), (None, None));
        // So does one at a control code, as a glyph counter from 1 has.
        let m = names(Some("WinAnsiEncoding"), &[(0x01, "C1"), (0x41, "G41")]);
        assert_eq!(m.text_of(0x41), None);
        // A later entry for a code replaces an earlier numbered name there, whether it reads or not.
        let m = names(None, &[(0x41, "G41"), (0x41, "uni0042")]);
        assert_eq!(m.text_of(0x41).as_deref(), Some("B"));
        let m = names(Some("WinAnsiEncoding"), &[(0x41, "G41"), (0x41, "g7")]);
        assert_eq!(m.text_of(0x41), None);
        // A TrueType font's names are its `post` names, which the renderer doesn't read this way.
        let mut enc = Dict::new();
        enc.set(b"BaseEncoding".to_vec(), Object::name("WinAnsiEncoding"));
        enc.set(b"Differences".to_vec(), Object::Array(vec![Object::Int(0x92), Object::name("G92")]));
        let (doc, mut d) = simple("Arial", None, Some(Object::Dict(enc)));
        d.set(b"Subtype".to_vec(), Object::name("TrueType"));
        assert_eq!(Metrics::from_dict(&doc, &d).text_of(0x92), None);
        // A named table is the only source: a code it leaves undefined (Standard has no 0xA0) reads as nothing.
        let m = names(Some("StandardEncoding"), &[(0xA0, "GA0")]);
        assert_eq!(m.text_of(0xA0), None);
        // A reading of the names reads text but never writes it: the glyph may draw another character.
        let m = names(Some("WinAnsiEncoding"), &driver);
        assert_eq!(m.text_of(0x41).as_deref(), Some("A"));
        assert_eq!(m.encode("A"), None);
        // Symbol's codes aren't Latin, so its numbered names stay unread with no base named.
        let mut enc = Dict::new();
        enc.set(b"Differences".to_vec(), Object::Array(vec![Object::Int(0x61), Object::name("G61")]));
        let (doc, d) = simple("Symbol", None, Some(Object::Dict(enc)));
        assert_eq!(Metrics::from_dict(&doc, &d).text_of(0x61), None);
    }

    #[test]
    fn symbol_and_dingbats_are_not_read_as_latin() {
        // Symbol's built-in encoding puts `alpha` at 0x61. We hold no table for it, so the honest
        // answer is none at all -- never "a", which would corrupt find, copy and redaction.
        for base in ["Symbol", "ZapfDingbats", "ABCDEF+Symbol"] {
            let (doc, d) = simple(base, Some(4), None);
            let m = Metrics::from_dict(&doc, &d);
            assert_eq!(m.text_of(0x61), None, "{base} must not claim 'a'");
            assert_eq!(m.decode(b"abg"), "", "{base}");
        }

        // MacExpert is small caps and oldstyle figures at these codes, and we hold no table.
        let (doc, d) = simple("Times-Roman", None, Some(Object::name("MacExpertEncoding")));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.text_of(0x61), None);

        // /Differences still applies on top of a built-in encoding we cannot read.
        let (doc, d) = simple("Symbol", Some(4), Some(differences(vec![Object::Int(0x61), Object::name("uni03B1")])));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.text_of(0x61).as_deref(), Some("\u{3b1}"), "the font told us this one");
        assert_eq!(m.text_of(0x62), None, "and nothing about this one");
    }

    #[test]
    fn a_named_base_encoding_is_always_honoured() {
        // Naming an encoding is a deliberate statement, so it wins even on Symbol.
        for name in ["WinAnsiEncoding", "MacRomanEncoding", "StandardEncoding"] {
            let mut enc = Dict::new();
            enc.set(b"BaseEncoding".to_vec(), Object::name(name));
            let (doc, d) = simple("Symbol", Some(4), Some(Object::Dict(enc)));
            let m = Metrics::from_dict(&doc, &d);
            assert_eq!(m.text_of(0x61).as_deref(), Some("a"), "{name} was asked for by name");
        }
    }

    /// The Annex D.2 alias codes read, through the whole decode path, as the ink they draw.
    ///
    /// This is the map `redact` matches its patterns on (`unicode_map`), so a code that decodes
    /// to an invisible formatting character is a silent miss, not a cosmetic one: "well-known"
    /// written with the 0xAD byte matched no search and no redaction pattern.
    #[test]
    fn the_alias_codes_decode_as_ordinary_ink_and_encode_back_to_the_low_code() {
        let (doc, d) = simple("Helvetica", None, Some(Object::name("WinAnsiEncoding")));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.decode(b"well\xadknown"), "well-known");
        assert_eq!(m.decode(b"a\xa0b"), "a b");
        assert_eq!(m.encode("well-known a b").as_deref(), Some(&b"well-known a b"[..]), "the low code is the one written");

        let (doc, d) = simple("Helvetica", None, Some(Object::name("MacRomanEncoding")));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.decode(b"a\xcab"), "a b");
        assert_eq!(m.decode(b"a\xadb"), "a\u{2260}b", "MacRoman 0xAD is `notequal`, not a hyphen");
        assert_eq!(m.encode("a b").as_deref(), Some(&b"a b"[..]));

        // An explicit /Differences name still says what it says: this is a property of those
        // codes in those tables, not of the glyph names.
        let (doc, d) = simple("Helvetica", None, Some(differences(vec![Object::Int(0x41), Object::name("sfthyphen"), Object::name("nbspace")])));
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.decode(b"AB"), "\u{ad}\u{a0}");
    }

    /// Pins a deliberate restraint, so it is not "fixed" into a regression: a great many ordinary
    /// Latin TrueType subsets set the `/FontDescriptor` symbolic flag and still rely on a Latin
    /// encoding. Suppressing the implicit table on the flag would lose real text on a large share
    /// of real documents, so only Symbol and ZapfDingbats -- named, and unambiguous -- suppress it.
    #[test]
    fn the_symbolic_flag_alone_does_not_suppress_the_latin_default() {
        let (doc, d) = simple("SomeSubsetFont", Some(4), None);
        let m = Metrics::from_dict(&doc, &d);
        assert_eq!(m.text_of(0x61).as_deref(), Some("a"));
        assert_eq!(m.decode(b"abc"), "abc");
    }

    #[test]
    fn unusable_programs_still_spend_the_decode_budget() {
        // 128 resources naming one 1 MiB program that isn't a font: each decode is charged,
        // so an enumeration stops decoding once the shared budget is spent.
        let mut doc = Document::new_empty();
        let program = doc.add(craft_pdf::cos::Stream::flate(Dict::new(), &vec![0; 1 << 20]));
        let descriptor: Dict = [(b"FontFile2".to_vec(), Object::Ref(program))].into_iter().collect();
        let descriptor = doc.add(descriptor);
        let font: Dict = [(b"FontDescriptor".to_vec(), Object::Ref(descriptor))].into_iter().collect();
        let mut budget = DecodeBudget::new(64 << 20, 0);
        for _ in 0..128 {
            assert!(embedded_sfnt_within(&doc, &font, &mut budget).is_none());
        }
        assert_eq!(budget.remaining(), 0);
    }

    #[test]
    fn named_glyphless_ocr_fonts_are_recognised_without_a_shared_gid_map() {
        for base in ["GlyphlessFont", "ABCDEF+Glyphless", "HiddenHorzOCR", "ABCDEF+HiddenVertOCR"] {
            let (doc, d) = simple(base, None, Some(Object::name("WinAnsiEncoding")));
            let m = Metrics::from_dict(&doc, &d);
            assert!(m.glyphless && is_glyphless(&doc, &d), "{base} must be marked glyphless by name alone");
            assert!(!m.has_glyph(b'A'.into()), "{base} must not claim visible glyph outlines");
            assert!(m.encode("A").is_none(), "{base} must not encode replacement text");
        }
    }
}

mod thai;
use thai::composite_glyph_maps;
pub use thai::{ExistingThaiRun, LegacyThaiFont, recovered_thai_map};
