//! Character classification, transformed-text offsets and font choice.
use super::{Document, FaceRef, OBJ, ResolvedChar, SOFT_HYPHEN};
use skaf_docs_fonts::{Feature, FontDb, feature_value, word};
use skaf_docs_model::props::{Ligatures, ThemeFont};

/// A shaping span ends whenever any of these attributes changes.
#[derive(Clone, PartialEq)]
pub(super) struct SegKey {
    pub(super) complex: bool,
    pub(super) rtl: bool,
    pub(super) small: bool,
    pub(super) twin_height: bool,
    pub(super) face: Option<FaceRef>,
}
impl SegKey {
    pub(super) fn same(&self, rhs: &Self) -> bool {
        self == rhs
    }
}

pub(super) fn is_khmer(ch: char) -> bool {
    matches!(ch, '\u{1780}'..='\u{17ff}'|'\u{19e0}'..='\u{19ff}')
}
pub(super) fn is_mark(ch: char) -> bool {
    if ch.is_ascii() || ch.is_control() {
        return false;
    }
    use unicode_bidi::BidiClass;
    matches!(unicode_bidi::bidi_class(ch), BidiClass::BN | BidiClass::NSM)
}

fn want_upper(style: &ResolvedChar, ch: char) -> bool {
    style.caps || style.small_caps && ch.is_lowercase()
}
pub(super) fn upper_char(ch: char) -> char {
    if ch.is_ascii() { ch.to_ascii_uppercase() } else { ch.to_uppercase().next().unwrap_or(ch) }
}
pub(super) fn caps_expands(ch: char) -> bool {
    !ch.is_ascii() && ch.to_uppercase().nth(1).is_some()
}
pub(crate) fn caps_char(style: &ResolvedChar, ch: char) -> char {
    if !want_upper(style, ch) {
        return ch;
    }
    upper_char(ch)
}
pub(crate) fn push_caps(style: &ResolvedChar, ch: char, target: &mut String) {
    if ch.is_ascii() || !want_upper(style, ch) {
        target.push(caps_char(style, ch));
    } else {
        target.extend(ch.to_uppercase());
    }
}
pub(crate) fn ligature_features(flags: Ligatures) -> [Feature; 4] {
    [(b"liga", flags.standard), (b"clig", flags.contextual), (b"hlig", flags.historical), (b"dlig", flags.discretional)]
        .map(|(name, enabled)| feature_value(name, u32::from(enabled)))
}

/// Given byte boundaries in expanded text (for example two capitals
/// representing a single letter), recover the enclosing source interval.
pub(crate) fn remap_range(offsets: &[usize], sources: &[usize], end: usize, from: usize, to: usize) -> (usize, usize) {
    let source = |byte| {
        let index = offsets.partition_point(|value| *value < byte);
        sources.get(index).copied().unwrap_or(end)
    };
    let [a, b] = [from, to].map(source);
    if b < a { (b, a) } else { (a, b) }
}

pub(super) fn is_numeral_digit(ch: char) -> bool {
    matches!(ch,'0'..='9'|'٠'..='٩')
}

/// A digit adopts RTL context from either side of the entire numeric span.
/// Only rescan spans whose right neighbor supplies new information.
pub(super) fn context_digit_dirs(text: &str, levels: &[u8], base: usize) -> Vec<bool> {
    let mut flags = vec![false; text.len()];
    let rtl = |index: usize| base.checked_add(index).and_then(|at| levels.get(at)).is_some_and(|v| v & 1 == 1);
    let mut left = false;
    let mut pending = None;
    for (byte, ch) in text.char_indices() {
        if is_numeral_digit(ch) {
            flags[byte] = left || rtl(byte);
            if !flags[byte] {
                pending.get_or_insert(byte);
            }
            continue;
        }
        if matches!(ch, ' ' | '\t' | '۰'..='۹' | '\u{66b}' | '\u{66c}') {
            continue;
        }
        left = rtl(byte);
        if let Some(first) = pending.take()
            && left
        {
            for (relative, digit) in text[first..byte].char_indices() {
                if is_numeral_digit(digit) {
                    flags[first + relative] = true;
                }
            }
        }
    }
    flags
}

pub(super) const MISSING_SANS_FONT: &str = "Calibri";
pub(super) const MISSING_ROMAN_FONT: &str = "Cambria";

/// Match a missing, non-script name that starts with a core family label.
/// Taking a byte prefix avoids allocating a lowercased copy of a long name.
fn core_family(name: &str) -> Option<&'static str> {
    let clean = name.trim();
    [("Arial", "Arial"), ("Helv", "Arial"), ("Times", "Times New Roman"), ("Courier", "Courier New"), ("Segoe UI", "Segoe UI")]
        .into_iter()
        .find_map(|(prefix, canonical)| clean.get(..prefix.len())?.eq_ignore_ascii_case(prefix).then_some(canonical))
}

#[derive(Clone, Copy)]
enum Slot {
    Primary,
    Script,
}

fn choose<'a>(db: &FontDb, doc: &'a Document, requested: &'a str, slot: Slot) -> &'a str {
    let settings = &doc.settings;
    let has_list = requested.contains(';');
    let primary = matches!(slot, Slot::Primary);
    let listed = |families: &[String]| {
        !families.is_empty()
            && requested.split(';').any(|component| {
                let family = component.trim();
                !family.is_empty() && families.iter().any(|s| s.eq_ignore_ascii_case(family))
            })
    };
    let alternative = settings.font_alt_names.iter().find_map(|(name, alias)| name.eq_ignore_ascii_case(requested).then(|| alias.trim()));
    let roman = listed(&settings.roman_fonts);
    if (!primary || requested.trim().is_empty()) && !roman && alternative.is_none() {
        return requested;
    }

    let installed = |family: &str| {
        let plain = word::charset_base_family(family);
        db.has_family(family) || (plain != family && db.has_family(plain))
    };
    if has_list {
        if !word::resolve_in(db, requested, false, false).substituted {
            return requested;
        }
    } else if installed(requested) {
        return requested;
    }
    if let Some(alias) = alternative
        && !alias.is_empty()
        && (alias.eq_ignore_ascii_case(MISSING_SANS_FONT) || installed(alias) || word::has_installed_substitute_in(db, alias))
    {
        return alias;
    }
    if word::is_thai_family(requested) || word::has_named_substitutes(requested) || skaf_docs_model::symbol_fonts::is_symbol_font(requested) {
        return requested;
    }
    if primary
        && !has_list
        && let Some(core) = core_family(requested)
    {
        return core;
    }
    if roman {
        return MISSING_ROMAN_FONT;
    }
    let fixed_pitch = listed(&settings.modern_fonts);
    match (fixed_pitch && alternative.is_some(), primary && !has_list) {
        (true, _) => MISSING_ROMAN_FONT,
        (_, true) if fixed_pitch || !word::uses_generic_serif_or_monospace_fallback(requested) => MISSING_SANS_FONT,
        _ => requested,
    }
}

pub(super) fn lookup_family_in<'a>(db: &FontDb, doc: &'a Document, requested: &'a str) -> &'a str {
    choose(db, doc, requested, Slot::Primary)
}
pub(super) fn lookup_script_family_in<'a>(db: &FontDb, doc: &'a Document, requested: &'a str) -> &'a str {
    choose(db, doc, requested, Slot::Script)
}
pub(super) fn lookup_family<'a>(doc: &'a Document, requested: &'a str) -> &'a str {
    choose(FontDb::global(), doc, requested, Slot::Primary)
}

/// Word applies Thai fallback to a mixed run. Keep only the first instance
/// of each eligible code point, independent of the length of the paragraph.
fn thai_coverage(text: &str) -> Vec<char> {
    let mut bits = [0u64; 12];
    text.chars()
        .filter(|&ch| {
            let index = match ch as usize {
                n @ 0x21..=0x24f if ch != SOFT_HYPHEN && !ch.is_whitespace() && !ch.is_control() => n,
                n @ 0xe00..=0xe7f => n - 0xe00 + 0x250,
                _ => return false,
            };
            let bucket = &mut bits[index / 64];
            let mask = 1u64 << (index % 64);
            let new = (*bucket & mask) == 0;
            *bucket |= mask;
            new
        })
        .collect()
}

pub(crate) fn thai_run_face_in(
    db: &FontDb,
    font: &str,
    substituted: bool,
    primary: &FaceRef,
    text: &str,
    bold: bool,
    italic: bool,
) -> Option<FaceRef> {
    if substituted && word::is_thai_family(font) {
        let sample = thai_coverage(text);
        if sample.iter().any(|&ch| !primary.covers(ch)) {
            let face = db.fallback_for_run(&sample, primary.id(), bold, italic)?;
            return Some(FaceRef::of(&face));
        }
    }
    None
}

pub fn substitute_face(doc: &Document, name: &str) -> Option<FaceRef> {
    name.chars().find(|c| !c.is_whitespace())?;
    let mapped = lookup_family(doc, name);
    let resolution = word::resolve(mapped, false, false);
    match (mapped == name, resolution.substituted) {
        (true, false) => None,
        _ => Some(resolution.face),
    }
}

/// Prefer an explicitly named East Asian family to any matching script
/// entry, even if the script appears earlier in the theme record.
fn theme_east_asian<'a>(doc: &'a Document, group: &str) -> Option<&'a str> {
    let bytes = doc.passthrough.get(skaf_docs_model::interop::THEME_FONTS)?;
    let mut script = None;
    for record in std::str::from_utf8(bytes).ok()?.lines() {
        let mut columns = record.splitn(4, '\t');
        if columns.next() != Some(group) {
            continue;
        }
        let (Some(tag), Some(key), Some(font)) = (columns.next(), columns.next(), columns.next()) else { continue };
        if font.trim().is_empty() {
            continue;
        }
        if (tag, key) == ("face", "ea") {
            return Some(font);
        }
        if script.is_none() && tag == "script" && doc.settings.theme_ea_script.as_deref() == Some(key) {
            script = Some(font);
        }
    }
    script
}

pub(super) fn east_asian_font<'a>(doc: &'a Document, style: &'a ResolvedChar) -> Option<&'a str> {
    use ThemeFont::*;
    let family = match style.font_ea_theme {
        None => style.font_ea.as_deref()?,
        Some(MajorBidi | MinorBidi) => return None,
        Some(MajorAscii | MajorHAnsi) => &doc.settings.major_font,
        Some(MinorAscii | MinorHAnsi) => &doc.settings.minor_font,
        Some(MajorEastAsia) => return theme_east_asian(doc, "major"),
        Some(MinorEastAsia) => return theme_east_asian(doc, "minor"),
    };
    (!family.trim().is_empty()).then_some(family)
}

pub fn east_asian_substitute_face(doc: &Document, ea: &str, latin: &str) -> Option<FaceRef> {
    if ea.trim().is_empty() || !word::resolve(ea, false, false).substituted {
        return None;
    }
    let preferred = word::resolve(lookup_family(doc, latin), false, false).face;
    let sample = '日';
    if !preferred.covers(sample)
        && let Some(replacement) = FontDb::global().fallback_for_run(&[sample], preferred.id(), false, false)
    {
        return Some(FaceRef::of(&replacement));
    }
    Some(preferred)
}

pub fn reported_font_name(name: &str) -> &str {
    match name.char_indices().nth(256) {
        None => name,
        Some((limit, _)) => &name[..limit],
    }
}

/// Skip document markers, blanks, zero-width controls and variation selectors.
pub fn draws_something(ch: char) -> bool {
    if ch == OBJ || ch.is_control() || ch.is_whitespace() {
        return false;
    }
    !matches!(u32::from(ch),
        0xad|0x34f|0x61c|0x115f..=0x1160|0x17b4..=0x17b5|0x180b..=0x180f|
        0x200b..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0x3164|0xfe00..=0xfe0f|
        0xfeff|0xffa0|0xfff0..=0xfff8|0x1bca0..=0x1bca3|0x1d173..=0x1d17a|0xe0000..=0xe0fff)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_thai_coverage_is_bounded_by_the_alphabet() {
        let sample = thai_coverage(&"อxéอ\t.\u{ad}\u{e7f}🙂".repeat(32_768));
        assert_eq!(sample, ['อ', 'x', 'é', '.', '\u{e7f}']);
        assert!(sample.capacity() <= 16);
    }
    #[test]
    fn numeral_context_comes_from_neighbors_and_stops_at_punctuation() {
        let text = "1 ٢\t۳ז.3";
        let mut levels = vec![0; 3 + text.len()];
        levels[3 + text.find('ז').unwrap()] = 1;
        let flags = context_digit_dirs(text, &levels, 3);
        assert_eq!(flags.iter().enumerate().filter(|(_, v)| **v).map(|(i, _)| i).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(context_digit_dirs(text, &levels, usize::MAX), vec![false; text.len()]);
    }
}
