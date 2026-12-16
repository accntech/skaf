//! Recover a narrowly identified legacy Thai exporter map, not arbitrary missing Unicode.
//!
//! Some THSarabunPSK Identity-H subsets retain original glyph IDs but write Latin/control
//! destinations for Thai in ToUnicode (including an accidental 00ff..01ff range). The intact
//! Thai anchors identify the original nominal Thai order. Only that complete fingerprint is
//! accepted, and then only when every glyph the subset kept advances as its assumed character
//! does (a mark takes none); correct maps and unrelated fonts are never changed. No font
//! artwork is bundled.

use super::{Dict, Document, Metrics, Reads, Unicode, dict, first_descendant, identity_h, only_char, outlines, unicode_map};
use craft_pdf::cos::{DecodeBudget, Object};
use std::collections::BTreeMap;

/// Recover the nominal Thai codes and the presentation marks of this damaged legacy export.
/// The caller must record the repair, and attach the map to a copy of the page's font.
pub fn recovered_thai_map(doc: &Document, font: &Dict) -> Option<Vec<(u16, char)>> {
    use skrifa::{MetadataProvider as _, raw::TableProvider as _};
    let base = String::from_utf8_lossy(font.name(b"BaseFont")?);
    let family = base.rsplit('+').next()?;
    if !matches!(family, "THSarabunPSK" | "THSarabunPSK-Bold" | "THSarabunPSK-Italic" | "THSarabunPSK-BoldItalic")
        || font.name(b"Subtype") != Some(b"Type0")
        || !identity_h(doc, font)
    {
        return None;
    }
    let desc = first_descendant(doc, font)?;
    // A map given by reference is the name it refers to. A missing one is taken as Identity, the
    // default of PDF 1.x (ISO 32000-1), as `composite_glyph_maps` and the renderer take it; PDF 2.0
    // gives it no default and requires it with a `/FontFile2`.
    if desc.get(b"CIDToGIDMap").is_some_and(|m| doc.resolve(m).as_name() != Some(b"Identity".as_slice())) {
        return None;
    }
    let map = unicode_map(doc, font, true, &mut Reads::new(doc, &mut DecodeBudget::new(usize::MAX, 0)));
    if !verified_export(&map) {
        return None;
    }
    let source = embedded_truetype(doc, &desc)?;
    let face = skrifa::FontRef::new(&source).ok()?;
    let loca = face.loca(None).ok()?;
    let advances = face.glyph_metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
    outlines(&loca)
        .enumerate()
        .filter_map(|(gid, has_outline)| {
            if !has_outline {
                return None;
            }
            let ch = match gid {
                214..=271 => char::from_u32(gid as u32 + 0xd2b)?,
                272..=298 => char::from_u32(gid as u32 + 0xd2f)?,
                343 | 344 | 347 | 351..=353 | 356 | 358 => PUA_BASES[gid - 342],
                360 => '็',
                _ => return None,
            };
            let check = advances.advance_width(skrifa::GlyphId::new(gid as u32)).is_some_and(|w| (w == 0.0) == is_thai_mark(ch));
            Some(check.then_some((gid as u16, ch)))
        })
        .collect()
}

/// Anchor mappings and malformed destinations observed in supported export variants.
const BODY_MAP: &[(u32, char)] = &[
    (217, '\u{0e04}'),
    (226, '\u{0e0d}'),
    (250, '\u{0e25}'),
    (256, '\u{0e2b}'),
    (258, '\u{0e2d}'),
    (356, '\u{0e4c}'),
    (358, '\u{0e31}'),
    (360, '\u{0e47}'),
    (214, '\u{000f}'),
    (240, ')'),
    (248, '#'),
    (261, '>'),
    (263, '@'),
    (265, '>'),
    (273, 'N'),
    (352, 'N'),
    (353, 'O'),
];
const ATTACHMENT_MAP: &[(u32, char)] = &[
    (217, '\u{0e04}'),
    (256, '\u{0e2b}'),
    (258, '\u{0e2d}'),
    (297, '\u{0e58}'),
    (347, '\u{0e48}'),
    (356, '\u{0e4c}'),
    (358, '\u{0e31}'),
    (360, '\u{0e47}'),
    (214, '\u{000f}'),
    (226, '\u{000f}'),
    (240, '\u{0027}'),
    (248, '/'),
    (250, '1'),
    (265, 'B'),
    (273, 'N'),
    (352, 'N'),
    (353, 'O'),
];
const BOLD_MAP: &[(u32, char)] = &[
    (217, '\u{0e04}'),
    (226, '\u{0e0d}'),
    (232, '\u{0e13}'),
    (234, '\u{0e15}'),
    (236, '\u{0e17}'),
    (243, '\u{0e1e}'),
    (250, '\u{0e25}'),
    (256, '\u{0e2b}'),
    (258, '\u{0e2d}'),
    (356, '\u{0e4c}'),
    (214, '\u{000f}'),
    (240, '!'),
    (248, '1'),
    (263, '@'),
    (273, 'N'),
    (352, 'N'),
    (353, 'O'),
];

fn verified_export(map: &Unicode) -> bool {
    let signals = map.ranges.iter().fold(0, |flags, range| match (range.lo, range.hi, range.units.as_ref()) {
        (255, 511, [0x32]) => flags | 1,
        (255, 511, [0x30]) => flags | 2,
        _ => flags,
    });
    [(1, BODY_MAP), (1, ATTACHMENT_MAP), (2, BOLD_MAP)].into_iter().any(|(bit, profile)| {
        signals & bit != 0 && profile.iter().all(|&(code, expected)| map.text(code).and_then(|actual| only_char(&actual)) == Some(expected))
    })
}

/// The character each legacy Windows Thai presentation form U+F700 + index stands for: ฐ and ญ
/// without descenders, and the vowels and tone marks moved left, lower or both (the PUA
/// assignments of <https://linux.thai.net/~thep/th-otf/shaping.html>).
const PUA_BASES: [char; 27] = ['ฐ', 'ิ', 'ี', 'ึ', 'ื', '่', '้', '๊', '๋', '์', '่', '้', '๊', '๋', '์', 'ญ', 'ั', 'ํ', '็', '่', '้', '๊', '๋', '์', 'ุ', 'ู', 'ฺ'];

/// Whether a Thai character is a vowel or tone mark set above or below its base, with no advance
/// of its own (U+0E31, U+0E34–U+0E3A, U+0E47–U+0E4E). Sara Am and the other vowels advance.
fn is_thai_mark(ch: char) -> bool {
    matches!(u32::from(ch), 0x0e31 | 0x0e34..=0x0e3a | 0x0e47..=0x0e4e)
}

/// The glyph a legacy THSarabunPSK program draws Thai character `ch` with: U+0E01–U+0E3A are
/// glyphs 214–271 and U+0E3F–U+0E5B glyphs 272–298 (the order `recovered_thai_map` assumes).
fn legacy_glyph(ch: u32) -> Option<u32> {
    match ch {
        0x0e01..=0x0e3a => ch.checked_sub(0xd2b),
        0x0e3f..=0x0e5b => ch.checked_sub(0xd2f),
        _ => None,
    }
}

/// The TrueType program (`/FontFile2`) of a CIDFont, decoded within the editor's size cap.
fn embedded_truetype(doc: &Document, descendant: &Dict) -> Option<Vec<u8>> {
    let descriptor = dict(doc, descendant.get(b"FontDescriptor"))?;
    let program = doc.resolve(descriptor.get(b"FontFile2")?);
    let Object::Stream(program) = program.as_ref() else { return None };
    DecodeBudget::new(super::MAX_SFNT, 0).decode_with_damage(doc, program, super::MAX_SFNT).ok().map(|(data, _)| data)
}

/// Source glyph positions and the original PDF character codes that draw them. Empty codes
/// represent whitespace advances: no glyph is added to the font or substituted for a space.
pub struct ExistingThaiRun {
    pub shaped: crate::source_shaping::ShapedRun,
    pub codes: Vec<Vec<u8>>,
}

/// Unicode-to-glyph and glyph-to-PDF-code maps for a two-byte Identity-H TrueType font.
/// Used by the editor-only cmap adapter and by direct source-font shaping.
pub(super) fn composite_glyph_maps(
    doc: &Document,
    font: &Dict,
    bytes: &[u8],
    metrics: &Metrics,
    budget: &mut DecodeBudget,
) -> Option<(BTreeMap<u32, u32>, BTreeMap<u32, u16>)> {
    use skrifa::{MetadataProvider as _, raw::TableProvider as _};
    if !identity_h(doc, font) {
        return None;
    }
    let descendant = first_descendant(doc, font)?;
    let explicit = match descendant.get(b"CIDToGIDMap").map(|value| doc.resolve(value)).as_deref() {
        Some(Object::Stream(stream)) => Some(Reads::new(doc, budget).decode(stream, super::MAX_CID_TO_GID)?),
        Some(Object::Name(name)) if name == b"Identity" => None,
        None => None,
        _ => return None,
    };
    let face = skrifa::FontRef::new(bytes).ok()?;
    let loca = face.loca(None).ok()?;
    let drawn = outlines(&loca).collect::<Vec<_>>();
    let advances = face.glyph_metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
    let advance = |gid| advances.advance_width(skrifa::GlyphId::new(gid));
    let mut chars = BTreeMap::new();
    let mut codes = BTreeMap::new();
    let mut add = |code: u16, gid| {
        if gid == 0 || gid as usize >= loca.len().saturating_sub(1) {
            return;
        }
        let text = metrics.text_of(u32::from(code));
        let ch = text.as_deref().and_then(only_char);
        let is_spacing = || ch == Some(' ') && advance(gid).is_some_and(|w| w > 0.0);
        if !drawn[gid as usize] && !is_spacing() {
            return;
        }
        codes.entry(gid).or_insert(code);
        if let Some(ch) = ch.filter(|c| !c.is_control()) {
            let current = chars.entry(u32::from(ch)).or_insert(gid);
            *current = gid.min(*current);
        }
    };
    if let Some(map) = explicit.as_deref() {
        for (cid, gid) in (0..=u16::MAX).zip(map.as_chunks::<2>().0) {
            add(cid, u32::from(u16::from_be_bytes(*gid)));
        }
    } else {
        for cid in (1..=u16::MAX).take(drawn.len().saturating_sub(1)) {
            add(cid, u32::from(cid));
        }
    }
    let anchors_agree = chars.get(&0x0e01) == Some(&214)
        && chars.get(&0x0e2d) == Some(&258)
        && (chars.contains_key(&0xf70a) || (metrics.text_of(352).is_some_and(|t| t == "่") && metrics.text_of(353).is_some_and(|t| t == "้")));
    if thai_family(&metrics.base_font) && anchors_agree {
        let mut candidates = Vec::new();
        let mut confirmed = true;
        for (i, &nominal) in PUA_BASES.iter().enumerate() {
            let gid = 342 + i as u32;
            if drawn.get(gid as usize) != Some(&true) {
                continue;
            }
            if advance(gid).is_none_or(|w| (w > 0.0) != matches!(i, 0 | 15)) {
                confirmed = false;
                break;
            }
            let code = if explicit.is_some() { codes.get(&gid).copied() } else { Some(gid as u16) };
            if let Some(code) = code {
                let meaning = metrics.text_of(u32::from(code)).and_then(|t| only_char(&t));
                if meaning.is_some_and(|c| ('ก'..='๛').contains(&c) && c != nominal) {
                    confirmed = false;
                    break;
                }
                candidates.push((0xf700 + i as u32, gid, code));
            }
        }
        if confirmed {
            for (ch, gid, code) in candidates {
                chars.insert(ch, gid);
                codes.entry(gid).or_insert(code);
            }
        }
    }
    Some((chars, codes))
}

pub(super) fn thai_family(base: &str) -> bool {
    base.rsplit('+').next().is_some_and(|family| family.starts_with("THSarabunPSK"))
}

/// Shape Thai in a THSarabunPSK source font's own outlines and return codes for that same font.
/// No font program, family, weight or size is replaced. A program with OpenType Thai mark
/// positioning (a complete face loaded with Load font, say) is shaped by that layout; one
/// without it must be a verified legacy positional program, shaped with its nominal glyphs and
/// Windows PUA alternates. A subset missing a glyph the text needs is refused, so the caller can
/// try another subset of the same face or ask for its full font.
pub struct LegacyThaiFont {
    bytes: Vec<u8>,
    codes: BTreeMap<u32, u16>,
    space: f64,
    /// The program positions Thai marks itself (GPOS `mark`/`mkmk`).
    positioned: bool,
}

impl LegacyThaiFont {
    /// Read and verify the source font once for all wrapping/preview measurements. `None` for
    /// another family, a font with no Thai, and a program without Thai mark positioning whose
    /// Thai glyphs are not in the legacy order: the nominal and alternate marks this shaper
    /// assumes can't be trusted there, so it is shaped as an ordinary source font.
    ///
    /// Its streams, its metrics' too, are decoded against `budget`, which the caller shares
    /// between every font it reads: what they keep is the programs decoded and the editor cmaps
    /// added to them. Metrics read past it adapt nothing: the font is refused.
    pub fn from_pdf(doc: &Document, font: &Dict, space: f64, budget: &mut DecodeBudget) -> Result<Option<Self>, String> {
        let m = Metrics::from_dict_within(doc, font, budget);
        if !thai_family(&m.base_font) {
            return Ok(None);
        }
        if m.past_allowance {
            return Err("the source Thai font's metrics are past the edit's allowance".into());
        }
        if !space.is_finite() || space < 0.0 {
            return Err("the source space width is invalid".into());
        }
        let mut bytes = super::embedded_sfnt_within(doc, font, budget).ok_or("the source Thai font has no readable glyph program")?;
        let positioned = crate::source_shaping::has_thai_layout(&bytes);
        let (unicode, codes) = composite_glyph_maps(doc, font, &bytes, &m, budget).ok_or("the Thai source glyph codes cannot be recovered safely")?;
        if !thai_glyph_order(&unicode, positioned) {
            return Ok(None);
        }
        if !positioned {
            normalize_legacy_cmap(&mut bytes)?;
        }
        Ok(Some(Self { bytes, codes, space, positioned }))
    }

    /// Shape into glyphs that are already in this exact source face.
    pub fn shape(&self, text: &str) -> Result<ExistingThaiRun, String> {
        use crate::source_shaping::{ShapedGlyph, ShapedRun, shape, shape_legacy_thai};
        use skrifa::MetadataProvider as _;
        if text.len() > 262_144 || text.contains(['\n', '\r']) {
            return Err("shape one bounded Thai source row at a time".into());
        }
        let layout = if self.positioned {
            shape
        } else {
            let face = skrifa::FontRef::new(&self.bytes).map_err(|e| e.to_string())?;
            require_pua(&face.charmap(), text)?;
            shape_legacy_thai
        };
        let mut glyphs = Vec::new();
        let mut codes = Vec::new();
        let mut advance = 0.0;
        let mut words = text.split(' ').peekable();
        while let Some(word) = words.next() {
            if !word.is_empty() {
                let run = layout(&self.bytes, word)?;
                for mut glyph in run.glyphs {
                    let code = self
                        .codes
                        .get(&glyph.id.to_u32())
                        .ok_or("the Thai subset lacks a required contextual glyph; load the complete original face")?;
                    glyph.position[0] += advance;
                    glyphs.push(glyph);
                    codes.push(code.to_be_bytes().to_vec());
                }
                advance += run.advance;
            }
            if words.peek().is_some() {
                glyphs.push(ShapedGlyph { id: skrifa::GlyphId::NOTDEF, position: [advance, 0.0], text: " ".into() });
                codes.push(Vec::new());
                advance += self.space;
            }
            if glyphs.len() > 65_534 || !advance.is_finite() {
                return Err("Thai source row exceeds the shaping budget".into());
            }
        }
        Ok(ExistingThaiRun { shaped: ShapedRun { glyphs, advance }, codes })
    }
}

fn thai_glyph_order(unicode: &BTreeMap<u32, u32>, positioned: bool) -> bool {
    let mut any = false;
    for (&ch, &gid) in unicode.range(0x0e01..=0x0e5b) {
        any = true;
        if positioned || legacy_glyph(ch) == Some(gid) {
            continue;
        }
        if !(342..=368).contains(&gid) || !(matches!(ch, 0x0e0d | 0x0e10) || char::from_u32(ch).is_some_and(is_thai_mark)) {
            return false;
        }
    }
    any
}

/// Prevent positional variants from appearing in contexts that require the nominal glyph.
fn normalize_legacy_cmap(bytes: &mut Vec<u8>) -> Result<(), String> {
    use skrifa::MetadataProvider as _;
    let face = skrifa::FontRef::new(bytes).map_err(|e| e.to_string())?;
    let map = face.charmap();
    let positional = |(ch, gid): (u32, skrifa::GlyphId)| (0x0e01..=0x0e5b).contains(&ch) && (342..=368).contains(&gid.to_u32());
    if !map.mappings().any(positional) {
        return Ok(());
    }
    let nominal = map
        .mappings()
        .filter_map(|entry| {
            let (code, glyph) = entry;
            (!positional(entry) && glyph != skrifa::GlyphId::NOTDEF).then_some((code, glyph.to_u32()))
        })
        .take(65_537)
        .collect();
    super::append_editor_cmap(bytes, &nominal).ok_or_else(|| "the Thai source glyph map cannot be rebuilt safely".into())
}

#[derive(Default)]
struct MarkContext {
    consonant: char,
    above: bool,
}

impl MarkContext {
    fn alternate(&self, ch: char, next: Option<char>) -> Option<char> {
        let raised_base = matches!(self.consonant, 'ป' | 'ฝ' | 'ฟ');
        let code = u32::from(ch);
        let point = if ('่'..='์').contains(&ch) {
            let raised_mark = self.above || next == Some('ำ');
            let start = match (raised_base, raised_mark) {
                (true, true) => 0xf713,
                (true, false) => 0xf705,
                (false, false) => 0xf70a,
                (false, true) => return None,
            };
            start + code - 0xe48
        } else if ('ุ'..='ฺ').contains(&ch) {
            match self.consonant {
                'ฎ' | 'ฏ' => 0xf718 + code - 0xe38,
                'ญ' => 0xf70f,
                'ฐ' => 0xf700,
                _ => return None,
            }
        } else if raised_base {
            match ch {
                'ั' => 0xf710,
                'ิ'..='ื' => 0xf701 + code - 0xe34,
                '็' => 0xf712,
                'ํ' | 'ำ' => 0xf711,
                _ => return None,
            }
        } else {
            return None;
        };
        char::from_u32(point)
    }

    fn accept(&mut self, ch: char) {
        match ch {
            'ก'..='ฮ' => *self = Self { consonant: ch, above: false },
            'ั' | 'ิ'..='ื' | '็' | 'ํ'..='๎' => self.above = true,
            'ุ'..='ฺ' | '่'..='์' => {}
            _ => *self = Self::default(),
        }
    }
}

fn require_pua(cmap: &skrifa::charmap::Charmap<'_>, text: &str) -> Result<(), String> {
    let mut chars = text.chars().peekable();
    let mut context = MarkContext::default();
    while let Some(ch) = chars.next() {
        if context.alternate(ch, chars.peek().copied()).is_some_and(|required| cmap.map(required).is_none()) {
            return Err(format!(
                "the Thai subset lacks a required contextual mark for {ch} (U+{:04X}); load the complete original face or explicitly select a replacement font",
                u32::from(ch)
            ));
        }
        context.accept(ch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LegacyThaiFont, Metrics, composite_glyph_maps, is_thai_mark, recovered_thai_map};
    use craft_pdf::cos::{DecodeBudget, Dict, Document, Object, Stream};
    use std::collections::HashMap;

    /// Where table `tag` starts in an sfnt.
    fn table(program: &[u8], tag: &[u8; 4]) -> usize {
        let count = u16::from_be_bytes([program[4], program[5]]) as usize;
        let record = (0..count).map(|i| 12 + i * 16).find(|&r| &program[r..r + 4] == tag).unwrap();
        u32::from_be_bytes(program[record + 8..record + 12].try_into().unwrap()) as usize
    }

    /// Set glyph `gid`'s advance (a long `hmtx` entry).
    fn set_advance(program: &mut [u8], gid: usize, advance: u16) {
        let long = u16::from_be_bytes(program[table(program, b"hhea") + 34..][..2].try_into().unwrap()) as usize;
        assert!(gid < long, "a long hmtx entry");
        let at = table(program, b"hmtx") + gid * 4;
        program[at..at + 2].copy_from_slice(&advance.to_be_bytes());
    }

    /// Empty glyph `gid`, as a subsetter drops it: its data is left as the previous glyph's padding.
    fn drop_glyph(program: &mut [u8], gid: usize) {
        let long = program[table(program, b"head") + 51] == 1;
        let loca = table(program, b"loca");
        if long {
            let next: [u8; 4] = program[loca + (gid + 1) * 4..][..4].try_into().unwrap();
            program[loca + gid * 4..][..4].copy_from_slice(&next);
        } else {
            let next: [u8; 2] = program[loca + (gid + 1) * 2..][..2].try_into().unwrap();
            program[loca + gid * 2..][..2].copy_from_slice(&next);
        }
    }

    /// Inter's outlines standing in for a THSarabunPSK subset (no proprietary font is used): the
    /// glyphs where the exporter's order has a Thai mark or a mark-like alternate take no
    /// advance, the others 500 units.
    fn thai_ordered_program() -> Vec<u8> {
        let mut program = crate::script::INTER_REGULAR.to_vec();
        for gid in 214..=368usize {
            let mark = match gid {
                214..=298 => is_thai_mark(char::from_u32(gid as u32 + if gid <= 271 { 0xd2b } else { 0xd2f }).unwrap()),
                342..=368 => !matches!(gid, 342 | 357),
                _ => continue,
            };
            set_advance(&mut program, gid, if mark { 0 } else { 500 });
        }
        program
    }

    /// A THSarabunPSK Identity-H font over `program`, with `to_unicode`.
    fn thai_font(doc: &mut Document, program: &[u8], to_unicode: &[u8]) -> Dict {
        let file = Object::Ref(doc.add(Object::Stream(Stream::flate(Dict::new(), program))));
        thai_font_over(doc, file, Object::name("Identity"), to_unicode)
    }

    /// [`thai_font`] over the `/FontFile2` stream `file` and the `/CIDToGIDMap` `cid_to_gid`.
    fn thai_font_over(doc: &mut Document, file: Object, cid_to_gid: Object, to_unicode: &[u8]) -> Dict {
        let tu = doc.add(Object::Stream(Stream::flate(Dict::new(), to_unicode)));
        let mut descriptor = Dict::new();
        descriptor.set(b"FontFile2".to_vec(), file);
        let mut desc = Dict::new();
        desc.set(b"CIDToGIDMap".to_vec(), cid_to_gid);
        desc.set(b"FontDescriptor".to_vec(), Object::Dict(descriptor));
        let mut font = Dict::new();
        font.set(b"Subtype".to_vec(), Object::name("Type0"));
        font.set(b"BaseFont".to_vec(), Object::name("ABCDEF+THSarabunPSK"));
        font.set(b"Encoding".to_vec(), Object::name("Identity-H"));
        font.set(b"DescendantFonts".to_vec(), Object::Array(vec![Object::Dict(desc)]));
        font.set(b"ToUnicode".to_vec(), Object::Ref(tu));
        font
    }

    /// `data` as a Flate stream under a PNG predictor whose `/DecodeParms` is given by reference:
    /// read without that dictionary, each row's tag byte stays in the decoded bytes.
    fn predicted(doc: &mut Document, data: &[u8]) -> Object {
        let rows: Vec<u8> = data.iter().flat_map(|byte| [0, *byte]).collect();
        let mut parms = Dict::new();
        parms.set(b"Predictor".to_vec(), Object::Int(12));
        parms.set(b"Columns".to_vec(), Object::Int(1));
        let parms = doc.add(Object::Dict(parms));
        let mut stream = Stream::flate(Dict::new(), &rows);
        stream.dict.set(b"DecodeParms".to_vec(), Object::Ref(parms));
        Object::Ref(doc.add(Object::Stream(stream)))
    }

    /// An intact legacy map: nominal Thai and two tone alternates.
    const INTACT: &[u8] = b"2 beginbfrange <00d6> <010f> <0e01> <0110> <012a> <0e3f> endbfrange 2 beginbfchar <0160> <0e48> <0161> <0e49> endbfchar";

    /// A THSarabunPSK subset whose own cmap is Latin-only has its Thai mappings rebuilt from its
    /// `/CIDToGIDMap`. With that map left unread for want of the editor's allowance, the editor
    /// lists no copy, rather than the program without its Thai mappings.
    #[test]
    fn a_map_left_unread_for_the_allowance_lists_no_copy() {
        let mut doc = Document::new_empty();
        let program = include_bytes!("../../../../assets/fonts/Inter-Regular.ttf");
        let file = Object::Ref(doc.add(Object::Stream(Stream::flate(Dict::new(), program))));
        let map: Vec<u8> = (0u16..512).flat_map(u16::to_be_bytes).collect();
        let cid_to_gid = Object::Ref(doc.add(Object::Stream(Stream::flate(Dict::new(), &map))));
        let font = thai_font_over(&mut doc, file, cid_to_gid, INTACT);
        let mut budget = DecodeBudget::new(usize::MAX / 2, 0);
        assert!(crate::pdf::embedded_sfnt_within(&doc, &font, &mut budget).is_some());
        let cost = usize::MAX / 2 - budget.remaining();
        // The map the cmap is rebuilt from is read last: a byte short of the cost, it is refused.
        let mut short = DecodeBudget::new(cost - 1, 0);
        assert!(crate::pdf::embedded_sfnt_within(&doc, &font, &mut short).is_none(), "the program is listed without its Thai mappings");
        assert_eq!(short.refused(), 1);
    }

    /// `LegacyThaiFont::from_pdf` reads its metrics within the edit's allowance too: the subset's
    /// program, for its outlined glyphs, and its ToUnicode are paid for on top of what the
    /// editor's read of it pays. Metrics read past the allowance refuse the font before its
    /// program is read.
    #[test]
    fn a_legacy_fonts_metrics_are_paid_for_from_the_edits_allowance() {
        let mut doc = Document::new_empty();
        let program = thai_ordered_program();
        let font = thai_font(&mut doc, &program, INTACT);
        let mut editor = DecodeBudget::new(usize::MAX / 2, 0);
        assert!(crate::pdf::embedded_sfnt_within(&doc, &font, &mut editor).is_some());
        let editor_cost = usize::MAX / 2 - editor.remaining();
        let mut budget = DecodeBudget::new(usize::MAX / 2, 0);
        LegacyThaiFont::from_pdf(&doc, &font, 0.25, &mut budget).unwrap();
        assert_eq!(usize::MAX / 2 - budget.remaining(), editor_cost + program.len() + INTACT.len());
        let mut short = DecodeBudget::new(program.len() + INTACT.len() - 1, 0);
        let error = LegacyThaiFont::from_pdf(&doc, &font, 0.25, &mut short).err().unwrap_or_default();
        assert!(error.contains("past the edit's allowance"), "{error}");
    }

    /// The exporter's damaged map: intact anchors, Latin/control destinations for the other Thai
    /// codes, and the oversized range first.
    const DAMAGED: &[u8] = b"begincmap 1 begincodespacerange <0000> <ffff> endcodespacerange \
          1 beginbfrange <00ff><01ff><0032> endbfrange 17 beginbfrange \
          <00d9><00d9><0e04> <00e2><00e2><0e0d> <00fa><00fa><0e25> <0100><0100><0e2b> <0102><0102><0e2d> \
          <0164><0164><0e4c> <0166><0166><0e31> <0168><0168><0e47> \
          <00d6><00d6><000f> <00f0><00f0><0029> <00f8><00f8><0023> <0105><0105><003e> <0107><0107><0040> \
          <0109><0109><003e> <0111><0111><004e> <0160><0160><004e> <0161><0161><004f> endbfrange endcmap";

    /// The anchors identify the exporter, but the glyph order is still checked glyph by glyph: a
    /// mark where a letter belongs (or the reverse) anywhere in the kept glyphs refuses the whole
    /// map, and a glyph the subset dropped is left unmapped whatever its filler advance says.
    #[test]
    fn recovered_thai_map_checks_every_kept_glyph_against_the_font_program() {
        let mut doc = Document::new_empty();
        let font = thai_font(&mut doc, &thai_ordered_program(), DAMAGED);
        let recovered: HashMap<_, _> = recovered_thai_map(&doc, &font).unwrap().into_iter().collect();
        assert_eq!(recovered[&262], 'ั');
        assert_eq!(recovered[&297], '๘');
        // `/Encoding` given through a reference is the name it refers to.
        let mut indirect = font.clone();
        indirect.set(b"Encoding".to_vec(), Object::Ref(doc.add(Object::name("Identity-H"))));
        assert_eq!(recovered_thai_map(&doc, &indirect), recovered_thai_map(&doc, &font));
        // `/CIDToGIDMap` given through a reference is the name it refers to, and a missing one is
        // taken as Identity, the default of PDF 1.x (ISO 32000-1), as the renderer takes it.
        let with_map = |map: Option<Object>| {
            let mut f = font.clone();
            let Some(Object::Array(desc)) = f.get(b"DescendantFonts").cloned() else { panic!("fixture") };
            let Some(Object::Dict(mut desc)) = desc.first().cloned() else { panic!("fixture") };
            match map {
                Some(map) => desc.set(b"CIDToGIDMap".to_vec(), map),
                None => {
                    desc.remove(b"CIDToGIDMap");
                }
            }
            f.set(b"DescendantFonts".to_vec(), Object::Array(vec![Object::Dict(desc)]));
            f
        };
        let by_reference = with_map(Some(Object::Ref(doc.add(Object::name("Identity")))));
        assert_eq!(recovered_thai_map(&doc, &by_reference), recovered_thai_map(&doc, &font), "a map by reference");
        assert_eq!(recovered_thai_map(&doc, &with_map(None)), recovered_thai_map(&doc, &font), "a missing map");
        // Any other map is refused: one that moves glyphs, and another name.
        let moved = Object::Ref(doc.add(Object::Stream(Stream::flate(Dict::new(), &[0, 1, 0, 0]))));
        assert_eq!(recovered_thai_map(&doc, &with_map(Some(moved))), None, "a map that moves glyphs");
        assert_eq!(recovered_thai_map(&doc, &with_map(Some(Object::name("Foo")))), None, "another name");
        // 259–261 are ฮ, ฯ and ะ, between the last anchor (อ, 258) and the first mark: a font that
        // put Mai Han-akat one glyph earlier passes every anchor and only this check sees it.
        let mut shifted = thai_ordered_program();
        set_advance(&mut shifted, 261, 0);
        set_advance(&mut shifted, 262, 500);
        let shifted = thai_font(&mut doc, &shifted, DAMAGED);
        assert!(recovered_thai_map(&doc, &shifted).is_none(), "a kept glyph that advances unlike its character refuses the map");
        let mut dropped = thai_ordered_program();
        drop_glyph(&mut dropped, 262);
        set_advance(&mut dropped, 262, 500);
        let dropped = thai_font(&mut doc, &dropped, DAMAGED);
        let recovered = recovered_thai_map(&doc, &dropped).unwrap();
        assert!(recovered.iter().all(|(gid, _)| *gid != 262), "a dropped glyph is not mapped");
        assert!(recovered.iter().any(|(gid, _)| *gid == 263));
        let mut unreadable = font.clone();
        let Some(Object::Array(desc)) = unreadable.get(b"DescendantFonts").cloned() else { panic!("fixture") };
        let Some(Object::Dict(mut desc)) = desc.first().cloned() else { panic!("fixture") };
        desc.remove(b"FontDescriptor");
        unreadable.set(b"DescendantFonts".to_vec(), Object::Array(vec![Object::Dict(desc)]));
        assert!(recovered_thai_map(&doc, &unreadable).is_none(), "without the program nothing is verified, so nothing is mapped");
    }

    /// `program` without the tables a legacy subsetter leaves out.
    fn without_tables(program: &[u8], tags: &[&[u8; 4]]) -> Vec<u8> {
        let mut program = program.to_vec();
        let count = u16::from_be_bytes([program[4], program[5]]) as usize;
        let records: Vec<Vec<u8>> =
            program[12..12 + count * 16].chunks(16).filter(|r| !tags.iter().any(|t| &r[..4] == t.as_slice())).map(<[u8]>::to_vec).collect();
        program[4..6].copy_from_slice(&(records.len() as u16).to_be_bytes());
        for (i, record) in records.iter().enumerate() {
            program[12 + i * 16..28 + i * 16].copy_from_slice(record);
        }
        program
    }

    /// The font program and `/CIDToGIDMap` are read with `/DecodeParms` given by reference, as a
    /// viewer reads them: the map repair, the glyph codes and the shaper see the real bytes.
    #[test]
    fn thai_font_streams_are_read_with_decode_parms_given_by_reference() {
        let stripped = without_tables(&thai_ordered_program(), &[b"cmap", b"GSUB", b"GPOS"]);
        let mut doc = Document::new_empty();
        let program = predicted(&mut doc, &stripped);
        let damaged = thai_font_over(&mut doc, program.clone(), Object::name("Identity"), DAMAGED);
        assert!(recovered_thai_map(&doc, &damaged).is_some(), "the program is read with its predictor");
        let gids: Vec<u8> = (0u16..=368).flat_map(u16::to_be_bytes).collect();
        let map = predicted(&mut doc, &gids);
        let font = thai_font_over(&mut doc, program, map, INTACT);
        let metrics = Metrics::from_dict(&doc, &font);
        let (map, _) = composite_glyph_maps(&doc, &font, &stripped, &metrics, &mut DecodeBudget::new(1 << 20, 0)).unwrap();
        assert_eq!(map.get(&0x0e01), Some(&214), "the CIDToGIDMap is read with its predictor");
        let shaped =
            LegacyThaiFont::from_pdf(&doc, &font, 0.25, &mut DecodeBudget::new(1 << 26, 0)).unwrap().expect("a legacy subset").shape("ก่").unwrap();
        assert_eq!(shaped.shaped.glyphs.iter().map(|g| g.id.to_u32()).collect::<Vec<_>>(), [214, 352]);
    }

    /// A legacy subset that kept a Latin-only cmap of its own still reaches its Thai glyphs through
    /// the PDF's verified maps, and keeps its own mappings.
    #[test]
    fn a_latin_only_cmap_does_not_hide_a_legacy_subsets_thai_glyphs() {
        use skrifa::MetadataProvider as _;
        let program = without_tables(&thai_ordered_program(), &[b"GSUB", b"GPOS"]);
        let latin = skrifa::FontRef::new(&program).unwrap().charmap().map('A').unwrap();
        let mut doc = Document::new_empty();
        let font = thai_font(&mut doc, &program, INTACT);
        let shaped =
            LegacyThaiFont::from_pdf(&doc, &font, 0.25, &mut DecodeBudget::new(1 << 26, 0)).unwrap().expect("a legacy subset").shape("ก่").unwrap();
        assert_eq!(shaped.shaped.glyphs.iter().map(|g| g.id.to_u32()).collect::<Vec<_>>(), [214, 352]);
        let editor = crate::pdf::embedded_sfnt(&doc, &font).unwrap();
        assert_eq!(skrifa::FontRef::new(&editor).unwrap().charmap().map('A'), Some(latin), "the program's own mappings stay");
    }

    /// Only Thai with a mark to set on its base needs the program's mark positioning: digits and
    /// bare letters shape without it.
    #[test]
    fn thai_without_marks_shapes_without_mark_positioning() {
        let mut doc = Document::new_empty();
        let font = thai_font(&mut doc, &without_tables(&thai_ordered_program(), &[b"cmap", b"GSUB", b"GPOS"]), INTACT);
        let program = crate::pdf::embedded_sfnt(&doc, &font).unwrap();
        let shaped = crate::source_shaping::shape(&program, "๑๒๓กข").expect("nothing to position");
        assert_eq!(shaped.glyphs.iter().map(|g| g.id.to_u32()).collect::<Vec<_>>(), [290, 291, 292, 214, 215]);
        let error = crate::source_shaping::shape(&program, "กิ่").unwrap_err();
        assert!(error.contains("mark positioning"), "{error}");
    }

    /// A legacy subset whose map gives a shifted alternate as the nominal mark (its nominal glyph
    /// dropped) draws it only where that alternate belongs, and refuses text needing the nominal.
    #[test]
    fn a_legacy_alternate_is_not_drawn_as_the_nominal_mark() {
        let mut program = without_tables(&thai_ordered_program(), &[b"cmap", b"GSUB", b"GPOS"]);
        drop_glyph(&mut program, 265);
        let unicode = [INTACT, b" 1 beginbfchar <0157> <0e34> endbfchar"].concat();
        let mut doc = Document::new_empty();
        let font = thai_font(&mut doc, &program, &unicode);
        let font = LegacyThaiFont::from_pdf(&doc, &font, 0.25, &mut DecodeBudget::new(1 << 26, 0)).unwrap().expect("a legacy subset");
        let ids = |text: &str| font.shape(text).map(|run| run.shaped.glyphs.iter().map(|g| g.id.to_u32()).collect::<Vec<_>>());
        assert_eq!(ids("ปิ"), Ok(vec![240, 343]), "after an ascender, the alternate is the form needed");
        assert!(ids("กิ").is_err(), "elsewhere the nominal ิ is needed, which the subset dropped");
    }

    /// A THSarabunPSK program with its own Thai mark positioning is shaped by that layout; one
    /// without it only if every Thai glyph it keeps is where the legacy order has that character
    /// (the legacy shaper skips the positioning check). A subset needs no particular glyph.
    #[test]
    fn thai_source_programs_are_shaped_by_their_own_layout_or_as_verified_legacy() {
        let unicode = b"2 beginbfrange <00d6> <010f> <0e01> <0110> <012a> <0e3f> endbfrange 2 beginbfchar <0160> <0e48> <0161> <0e49> endbfchar";
        // `Some(positioned)` when the program can be shaped in place.
        let mode = |program: &[u8], unicode: &[u8]| {
            let mut doc = Document::new_empty();
            let font = thai_font(&mut doc, program, unicode);
            LegacyThaiFont::from_pdf(&doc, &font, 0.25, &mut DecodeBudget::new(1 << 26, 0)).unwrap().map(|f| f.positioned)
        };
        let stripped = without_tables(&thai_ordered_program(), &[b"cmap", b"GSUB", b"GPOS"]);
        assert_eq!(mode(&stripped, unicode), Some(false), "a legacy positional subset");
        let positioned = without_tables(&thai_ordered_program(), &[b"cmap", b"GSUB"]);
        assert_eq!(mode(&positioned, unicode), Some(true), "a face with Thai mark positioning uses it");
        // ก at another glyph than the legacy order's.
        let moved = b"2 beginbfrange <00d7> <010f> <0e02> <0110> <012a> <0e3f> endbfrange 1 beginbfchar <0024> <0e01> endbfchar";
        assert_eq!(mode(&stripped, moved), None, "out of the legacy order and without its own positioning");
        assert_eq!(mode(&positioned, moved), Some(true), "its own layout doesn't depend on the legacy order");
        // Some of the legacy glyphs, no ก or อ among them.
        assert_eq!(mode(&stripped, b"1 beginbfrange <00d7> <00e0> <0e02> endbfrange"), Some(false));
        assert_eq!(mode(&stripped, b"1 beginbfchar <0024> <0041> endbfchar"), None, "no Thai at all");
    }

    /// The Windows PUA alternates are used only when each one the subset kept advances as its
    /// form does: one mark out of place withdraws them all, so the shaper refuses instead of
    /// drawing another mark.
    #[test]
    fn legacy_thai_alternates_need_their_glyph_order_confirmed() {
        let unicode = b"2 beginbfrange <00d6> <010f> <0e01> <0110> <012a> <0e3f> endbfrange 2 beginbfchar <0160> <0e48> <0161> <0e49> endbfchar";
        let alternates_with = |program: &[u8], unicode: &[u8]| {
            let mut doc = Document::new_empty();
            let font = thai_font(&mut doc, program, unicode);
            let metrics = Metrics::from_dict(&doc, &font);
            let (map, _) = composite_glyph_maps(&doc, &font, program, &metrics, &mut DecodeBudget::new(1 << 20, 0)).unwrap();
            map.range(0xf700..=0xf71a).map(|(u, g)| (*u, *g)).collect::<Vec<_>>()
        };
        let alternates = |program: &[u8]| alternates_with(program, unicode);
        let ordered = alternates(&thai_ordered_program());
        assert!(ordered.contains(&(0xf70a, 352)) && ordered.contains(&(0xf710, 358)), "{ordered:?}");
        let mut misplaced = thai_ordered_program();
        set_advance(&mut misplaced, 352, 500);
        assert!(alternates(&misplaced).is_empty(), "one misplaced alternate withdraws them all");
        // A dropped alternate is simply absent; the others still come from the kept glyphs.
        let mut dropped = thai_ordered_program();
        drop_glyph(&mut dropped, 353);
        let kept = alternates(&dropped);
        assert!(kept.contains(&(0xf70a, 352)) && !kept.iter().any(|(_, g)| *g == 353), "{kept:?}");
        // Two marks of the same kind (both zero-advance) in another order: the PDF's own map says
        // glyph 343 is ี and 344 is ิ, the reverse of U+F701 and U+F702. None is used.
        let stated = b"2 beginbfrange <00d6> <010f> <0e01> <0110> <012a> <0e3f> endbfrange 4 beginbfchar <0157> <0e35> <0158> <0e34> <0160> <0e48> <0161> <0e49> endbfchar";
        assert!(alternates_with(&thai_ordered_program(), stated).is_empty(), "a stated meaning out of the PUA order withdraws them all");
        let agreeing = b"2 beginbfrange <00d6> <010f> <0e01> <0110> <012a> <0e3f> endbfrange 4 beginbfchar <0157> <0e34> <0158> <0e35> <0160> <0e48> <0161> <0e49> endbfchar";
        assert!(alternates_with(&thai_ordered_program(), agreeing).contains(&(0xf701, 343)));
    }

    #[test]
    fn damaged_legacy_thai_map_recovers_consonants_vowels_and_contextual_tones_only_for_its_fingerprint() {
        let mut doc = Document::new_empty();
        let data = b"begincmap 1 begincodespacerange <0000> <ffff> endcodespacerange 18 beginbfrange \
          <00d9><00d9><0e04> <00e2><00e2><0e0d> <00fa><00fa><0e25> <0100><0100><0e2b> <0102><0102><0e2d> \
          <0164><0164><0e4c> <0166><0166><0e31> <0168><0168><0e47> \
          <00d6><00d6><000f> <00f0><00f0><0029> <00f8><00f8><0023> <0105><0105><003e> <0107><0107><0040> \
          <0109><0109><003e> <0111><0111><004e> <0160><0160><004e> <0161><0161><004f> <00ff><01ff><0032> endbfrange endcmap";
        let mut font = thai_font(&mut doc, &thai_ordered_program(), data);
        let tu = font.get(b"ToUnicode").and_then(Object::as_ref).unwrap();
        // The corrupt range is declared before explicit anchors in the actual exporter.
        let data = String::from_utf8_lossy(data)
            .replace("18 beginbfrange", "1 beginbfrange <00ff><01ff><0032> endbfrange 17 beginbfrange")
            .replace(" <00ff><01ff><0032> endbfrange endcmap", " endbfrange endcmap");
        doc.set(tu, Object::Stream(craft_pdf::cos::Stream::flate(Dict::new(), data.as_bytes())));
        let recovered: HashMap<_, _> = recovered_thai_map(&doc, &font).unwrap().into_iter().collect();
        let title: String = [240, 248, 261, 214, 263, 253].into_iter().map(|code| recovered[&code]).collect();
        assert_eq!(title, "ประกาศ");
        assert_eq!(recovered[&265], 'ิ');
        assert_eq!(recovered[&273], 'เ');
        assert_eq!(recovered[&352], '่');
        assert_eq!(recovered[&353], '้');
        font.set(b"BaseFont".to_vec(), Object::name("ABCDEF+Unrelated"));
        assert!(recovered_thai_map(&doc, &font).is_none());
        font.set(b"BaseFont".to_vec(), Object::name("ABCDEF+THSarabunPSK"));
        doc.set(tu, Object::Stream(craft_pdf::cos::Stream::flate(Dict::new(), b"1 beginbfchar <00d9><0e04> endbfchar")));
        assert!(recovered_thai_map(&doc, &font).is_none(), "one plausible anchor cannot authorize guessing a map");
    }
}
