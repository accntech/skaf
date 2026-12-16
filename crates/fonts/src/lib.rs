//! Baya PDF font services for text layout, PDF encoding and appearance streams.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#[cfg(test)]
mod cjk_scripts;
mod craft;
pub mod embedding;
pub mod fallback;
pub mod pdf;
pub mod plan;
mod script;
pub mod shaped_text;
mod shaping;
pub mod source_shaping;

pub use craft::*;
use craft_pdf::cos::{Dict, PdfString};
pub use craft_pdf::fonts::{
    Std14, Std14Match, UnicodeCMap, encodings, first_non_win_ansi, fits_win_ansi, win_ansi, win_ansi_byte, win_ansi_char, win_ansi_encodable,
};
pub use plan::{MAX_PLAN_GLYPHS, MAX_TYPE3_GLYPHS, PlannedType3, TextPlan};
pub use script::{
    GlyphError, GlyphOutline, INTER_REGULAR, MAX_SIGNATURE_CHARS, ScriptOutline, craft_glyph, face_has, japanese_glyph, japanese_glyph_from,
    script_missing, script_outline,
};
pub use shaping::*;

pub fn helvetica_width(s: &str, size: f64) -> f64 {
    Std14::Helvetica.text_width(s, size)
}
pub fn cjk_width(s: &str, size: f64) -> f64 {
    let mut total = 0.;
    for c in s.chars() {
        let units = match u32::from(c) {
            0xff61..=0xffdc | 0xffe8..=0xffee => 0.5,
            0x1100..=0x115f
            | 0x2e80..=0x303e
            | 0x3041..=0x4dbf
            | 0x4e00..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x20000..=0x3fffd => 1.,
            _ => helvetica_width(c.encode_utf8(&mut [0; 4]), 1.),
        };
        total += units * size;
    }
    total
}

pub fn inter_width(s: &str, size: f64) -> f64 {
    use skrifa::{FontRef, MetadataProvider, instance::Size};
    use std::sync::OnceLock;
    static FACE: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
    let Some(font) = FACE.get_or_init(|| FontRef::new(INTER_REGULAR).ok()) else { return helvetica_width(s, size) };
    let units = f64::from(font.metrics(Size::unscaled(), skrifa::instance::LocationRef::default()).units_per_em.max(1));
    let cmap = font.charmap();
    let metrics = font.glyph_metrics(Size::unscaled(), skrifa::instance::LocationRef::default());
    let advance: f64 = s.chars().filter_map(|c| metrics.advance_width(cmap.map(c)?)).map(f64::from).sum();
    advance * size / units
}
pub fn wrap(text: &str, size: f64, width: f64) -> Vec<String> {
    wrap_with(text, size, width, helvetica_width)
}
/// Greedy line breaking. Measure only the current word and its pending
/// whitespace. At a hard break combining characters stay with the base.
pub fn wrap_with(text: &str, size: f64, width: f64, measure: impl Fn(&str, f64) -> f64) -> Vec<String> {
    let mut lines = Vec::new();
    let normalized = text.replace("\r\n", "\n");
    for raw in normalized.split(['\r', '\n']) {
        if raw.is_empty() || measure(raw, size) <= width {
            lines.push(raw.to_owned());
            continue;
        }
        let mut line = String::new();
        let mut occupied = 0.;
        let mut left = raw;
        while !left.is_empty() {
            let start = left.trim_start_matches([' ', '\t']);
            let gap = &left[..left.len() - start.len()];
            let end = start.find([' ', '\t']).unwrap_or(start.len());
            let word = &start[..end];
            left = &start[end..];
            if word.is_empty() {
                break;
            }
            let span = measure(word, size);
            let spaces = measure(gap, size);
            let fits = occupied + span + spaces <= width;
            if !fits && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                occupied = 0.;
            }
            if fits {
                line.push_str(gap);
                occupied += spaces;
            }
            if span <= width {
                line.push_str(word);
                occupied += span;
                continue;
            }
            let mut chars = word.char_indices().peekable();
            while let Some((start, _)) = chars.next() {
                while chars.next_if(|(_, c)| shaped_text::joins_previous(*c)).is_some() {}
                let end = chars.peek().map_or(word.len(), |(pos, _)| *pos);
                let cluster = &word[start..end];
                let advance = measure(cluster, size);
                if !line.is_empty() && occupied + advance > width {
                    lines.push(std::mem::take(&mut line));
                    occupied = 0.;
                }
                line.push_str(cluster);
                occupied += advance;
            }
        }
        lines.push(line);
    }
    lines
}
pub fn first_undrawable(s: &str) -> Option<char> {
    s.chars().filter(|&c| c != '\r' && c != '\n').find(|&c| !win_ansi_encodable(c))
}
pub fn undrawable_message(what: &str, c: char) -> String {
    let code = u32::from(c);
    let printable = c.escape_debug();
    format!("the standard fonts can't draw \"{printable}\" (U+{code:04X}) in {what}; only Western European characters can be written there for now")
}
/// On-disk key used by previously saved files.
pub const UNDRAWN_MARK: &[u8] = b"PCUndrawn";
pub fn undrawn_mark(d: &Dict) -> Option<char> {
    d.get(UNDRAWN_MARK)?.as_string()?.to_text().chars().next()
}
pub fn set_undrawn_mark(d: &mut Dict, c: Option<char>) {
    if let Some(mark) = c {
        d.set(UNDRAWN_MARK.to_owned(), PdfString::text(mark.encode_utf8(&mut [0; 4])));
    } else {
        d.remove(UNDRAWN_MARK);
    }
}
pub fn literal(bytes: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(bytes.len() + 2);
    data.push(b'(');
    let mut start = 0;
    for (i, &item) in bytes.iter().enumerate() {
        let escaped = match item {
            b'\n' => b'n',
            b'\r' => b'r',
            b'(' | b')' | b'\\' => item,
            _ => continue,
        };
        data.extend_from_slice(&bytes[start..i]);
        data.extend_from_slice(&[b'\\', escaped]);
        start = i + 1;
    }
    data.extend_from_slice(&bytes[start..]);
    data.push(b')');
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_keeps_leading_spaces() {
        assert_eq!(wrap("    indented", 11.0, 500.0), ["    indented"]);
        assert_eq!(wrap("  a b\n c", 11.0, 500.0), ["  a b", " c"]);
        assert_eq!(wrap("", 11.0, 500.0), [""]);
        // A single leading space before a word that must be broken leaves no blank first line.
        let broken = wrap(" abcdefghijklmnopqrstuvwxyz", 11.0, 40.0);
        assert!(broken.len() > 1 && broken.iter().all(|l| !l.is_empty()), "{broken:?}");
        // So does indentation of two or more spaces: no whitespace-only line, same as one space.
        let broken = wrap("  abcdefghijklmnopqrstuvwxyz", 11.0, 40.0);
        assert!(broken.len() > 1 && broken.iter().all(|l| !l.trim().is_empty()), "{broken:?}");
        assert_eq!(broken, wrap(" abcdefghijklmnopqrstuvwxyz", 11.0, 40.0));
    }

    #[test]
    fn a_broken_thai_word_keeps_its_marks_on_their_letters() {
        // Every character one point wide: "น้ำ" (three characters) is one unit, never split.
        let lines = wrap_with("น้ำปั้นบุญฤทธิ์", 1.0, 2.0, |s, _| s.chars().count() as f64);
        assert_eq!(lines.concat(), "น้ำปั้นบุญฤทธิ์");
        assert_eq!(lines, ["น้ำ", "ปั้", "น", "บุ", "ญฤ", "ท", "ธิ์"]);
        assert!(lines.iter().all(|l| l.chars().next().is_some_and(|c| !shaped_text::joins_previous(c))), "{lines:?}");
    }

    #[test]
    fn crlf_is_one_line_break() {
        assert_eq!(wrap("a\r\nb", 12.0, 100.0), ["a", "b"]);
        assert_eq!(wrap("a\rb", 12.0, 100.0), ["a", "b"]);
        assert_eq!(wrap("a\nb", 12.0, 100.0), ["a", "b"]);
        assert_eq!(wrap("a\r\n\r\nb", 12.0, 100.0), ["a", "", "b"]);
        assert_eq!(wrap("a\n\rb", 12.0, 100.0), ["a", "", "b"]);
    }

    #[test]
    fn win_ansi_encodability_matches_the_encoder() {
        for c in ['a', 'é', 'ÿ', '€', '—', '™', '\t', '?'] {
            assert!(win_ansi_encodable(c), "{c:?}");
        }
        for c in ['中', 'あ', 'Ω', 'č', 'ă', '☃', '😀'] {
            assert!(!win_ansi_encodable(c), "{c:?}");
        }
        assert_eq!(first_non_win_ansi("Café — 5€"), None);
        assert_eq!(first_non_win_ansi("Dvořák"), Some('ř'));
        // Line breaks are laid out, not drawn; other controls would be written as `?`.
        assert_eq!(first_undrawable("Café\r\n— 5€\tok"), None);
        assert_eq!(first_undrawable("签名 Ada"), Some('签'));
        assert_eq!(first_undrawable("a\u{7}b"), Some('\u{7}'));
        assert_eq!(first_undrawable("𠀋"), Some('𠀋'));
        let m = undrawable_message("the comment", '签');
        assert_eq!(m, "the standard fonts can't draw \"签\" (U+7B7E) in the comment; only Western European characters can be written there for now");
        assert!(undrawable_message("the reason", '\u{7}').contains("\"\\u{7}\" (U+0007)"));
        assert!(undrawable_message("x", '𠀋').contains("(U+2000B)"));
    }

    #[test]
    fn the_undrawn_mark_records_one_character_and_clears() {
        let mut d = craft_pdf::cos::Dict::new();
        assert_eq!(undrawn_mark(&d), None);
        set_undrawn_mark(&mut d, Some('𠀋'));
        assert_eq!(undrawn_mark(&d), Some('𠀋'), "beyond U+FFFF, as a UTF-16 text string");
        set_undrawn_mark(&mut d, Some('签'));
        assert_eq!(undrawn_mark(&d), Some('签'));
        set_undrawn_mark(&mut d, None);
        assert!(!d.contains(UNDRAWN_MARK));
        // Another value under the key is not a character: no mark.
        d.set(UNDRAWN_MARK.to_vec(), craft_pdf::cos::Object::Bool(true));
        assert_eq!(undrawn_mark(&d), None);
    }

    #[test]
    fn inter_width_measures_latin_extended_and_ascii() {
        assert!(inter_width("Luka Petravić", 12.0) > 0.0);
        assert_eq!(inter_width("", 12.0), 0.0);
        let w = inter_width("čžšć", 10.0);
        assert!(w > 10.0 && w < 100.0);
    }

    #[test]
    fn widths_wrap_and_encode() {
        assert!(helvetica_width("MMMM", 10.0) > helvetica_width("iiii", 10.0) * 2.0);
        assert_eq!(helvetica_width("", 12.0), 0.0);
        let lines = wrap("the quick brown fox jumps over the lazy dog", 12.0, 80.0);
        assert!(lines.len() > 2 && lines.iter().all(|l| helvetica_width(l, 12.0) <= 80.0));
        assert_eq!(wrap("a\nb", 12.0, 100.0), ["a", "b"]);
        let long = wrap("Supercalifragilisticexpialidocious", 12.0, 40.0);
        assert!(long.len() > 3 && long.concat() == "Supercalifragilisticexpialidocious");
        assert_eq!(win_ansi("Café — 5€ ☃"), b"Caf\xe9 \x97 5\x80 ?");
        assert_eq!(literal(b"a(b)\\c"), b"(a\\(b\\)\\\\c)");
    }

    /// WinAnsiEncoding's 0xAD is the `hyphen` glyph and its 0xA0 is `space`, not U+00AD and
    /// U+00A0; MacRomanEncoding's 0xCA is `space` too.
    ///
    /// Annex D.2 gives each of those codes the same glyph name as the ordinary one (0x2D, 0x20),
    /// so the bytes a Windows codepage calls a soft hyphen and a non-breaking space draw ordinary
    /// ink and must extract as it. Reading them as the formatting characters hid them: a soft
    /// hyphen is invisible, so a search for "well-known" missed text that drew exactly that, and
    /// `redact`'s pattern matching missed it too; a non-breaking space does not match the space a
    /// reader types. Over the 989-file pdf.js corpus this takes the soft hyphens we extract from
    /// 117 to 13 (104 of them in `XiaoBiaoSong.pdf` alone) and the non-breaking spaces from 30 to
    /// 26; what remains comes from `/ToUnicode` maps, which say so explicitly and are not touched.
    /// pdftotext reads both codes as the ordinary character.
    #[test]
    fn the_alias_codes_read_as_the_glyph_they_draw() {
        assert_eq!(encodings::WIN_ANSI.get(0xAD), Some(&u32::from('-')));
        assert_eq!(encodings::WIN_ANSI.get(0x2D), Some(&u32::from('-')));
        assert_eq!(encodings::WIN_ANSI.get(0xA0), Some(&u32::from(' ')));
        assert_eq!(encodings::WIN_ANSI.get(0x20), Some(&u32::from(' ')));
        assert_eq!(encodings::MAC_ROMAN.get(0xCA), Some(&u32::from(' ')));
        assert_eq!(encodings::MAC_ROMAN.get(0x20), Some(&u32::from(' ')));
        // MacRoman has no soft hyphen; 0xAD there is `notequal`, and keeps it.
        assert_eq!(encodings::MAC_ROMAN.get(0xAD), Some(&0x2260));
        // Writing is unaffected: '-' and ' ' take the canonical low codes, and a caller holding a
        // literal U+00AD or U+00A0 still writes the high byte, which is the one that draws them.
        assert_eq!(win_ansi_byte('-'), Some(0x2D));
        assert_eq!(win_ansi_byte(' '), Some(0x20));
        assert_eq!(win_ansi_byte('\u{00ad}'), Some(0xAD));
        assert_eq!(win_ansi_byte('\u{00a0}'), Some(0xA0));
        assert_eq!(win_ansi("a-b c"), b"a-b c");
    }

    #[test]
    fn win_ansi_covers_the_0x80_to_0x9f_glyphs() {
        // Every character in the WinAnsiEncoding table encodes to its code and back (#347), except
        // where two codes share one glyph: 0xAD is `hyphen`, the same glyph as 0x2D, and 0xA0 is
        // `space`, the same glyph as 0x20, so each decodes to the ordinary character and that
        // character encodes back to the canonical low code. Round-tripping the *code* is what
        // cannot hold there; round-tripping the character still does.
        const ALIASES: &[u8] = &[0xA0, 0xAD];
        for (code, &u) in encodings::WIN_ANSI.iter().enumerate() {
            let Some(c) = char::from_u32(u).filter(|_| u != 0) else { continue };
            if ALIASES.contains(&(code as u8)) {
                let canonical = win_ansi_byte(c).expect("an aliased glyph still encodes");
                assert!(canonical < code as u8, "{c:?}: the canonical code is the lower one");
                assert_eq!(encodings::WIN_ANSI.get(usize::from(canonical)), Some(&u), "both codes mean the same character");
                continue;
            }
            assert_eq!(win_ansi_byte(c), Some(code as u8), "{c:?} (U+{u:04X})");
            assert_eq!(win_ansi(&c.to_string()), [code as u8]);
        }
        assert_eq!(
            win_ansi("Šta? žaba, œuvre — „ok“ ‰ ƒ † ‡ ˆ ˜ ‹›Ÿ"),
            b"\x8ata? \x9eaba, \x9cuvre \x97 \x84ok\x93 \x89 \x83 \x86 \x87 \x88 \x98 \x8b\x9b\x9f"
        );
        // Not in WinAnsi: č ć still need the fallback font; undefined codes are never produced.
        assert_eq!(win_ansi("čć\u{81}\u{8d}\t"), b"???? ");
        assert_eq!(win_ansi_byte('\0'), None);
    }

    #[test]
    fn unicode_cmaps_encode_cjk_text() {
        assert_eq!(UnicodeCMap::from_name(b"UniJIS-UTF16-H"), Some(UnicodeCMap::Utf16));
        assert_eq!(UnicodeCMap::from_name(b"UniGB-UCS2-V"), None);
        assert_eq!(UnicodeCMap::from_name(b"UniJIS-UCS2-HW-H"), Some(UnicodeCMap::Ucs2));
        assert_eq!(UnicodeCMap::from_name(b"UniKS-UTF8-H"), Some(UnicodeCMap::Utf8));
        assert_eq!(UnicodeCMap::from_name(b"UniJIS2004-UTF32-H"), Some(UnicodeCMap::Utf32));
        assert_eq!(UnicodeCMap::from_name(b"Identity-H"), None);
        assert_eq!(UnicodeCMap::from_name(b"90ms-RKSJ-H"), None);
        assert_eq!(UnicodeCMap::from_name(b"\xff\xfe"), None);
        assert_eq!(UnicodeCMap::Utf16.encode("令A"), [0x4e, 0xe4, 0x00, 0x41]);
        assert_eq!(UnicodeCMap::Utf16.encode("𠀋"), [0xd8, 0x40, 0xdc, 0x0b]);
        assert_eq!(UnicodeCMap::Ucs2.encode("𠀋\t"), [0x00, b'?', 0x00, b' ']);
        // That `?` is never written silently: callers check first.
        assert_eq!(UnicodeCMap::Ucs2.first_unencodable("令和𠀋"), Some('𠀋'));
        assert_eq!(UnicodeCMap::Ucs2.first_unencodable("令和"), None);
        for cmap in [UnicodeCMap::Utf16, UnicodeCMap::Utf8, UnicodeCMap::Utf32] {
            assert_eq!(cmap.first_unencodable("令和𠀋"), None, "{cmap:?}");
        }
        assert_eq!(UnicodeCMap::Utf8.encode("令"), "令".as_bytes());
        assert_eq!(UnicodeCMap::Utf32.encode("令"), [0, 0, 0x4e, 0xe4]);
        assert_eq!(cjk_width("令和", 10.0), 20.0);
        assert_eq!(cjk_width("ｱ", 10.0), 5.0);
        assert_eq!(cjk_width("A", 10.0), helvetica_width("A", 10.0));
        let lines = wrap_with("日本語のテキストは文字単位で折り返されます", 10.0, 45.0, cjk_width);
        assert!(lines.len() > 3 && lines.iter().all(|l| cjk_width(l, 10.0) <= 45.0), "{lines:?}");
    }

    /// Wrapping measures each word and character a bounded number of times, however many fit on a line.
    #[test]
    fn wrapping_measures_each_word_a_few_times() {
        let measured = std::cell::Cell::new(0usize);
        let measure = |s: &str, size: f64| {
            measured.set(measured.get() + s.len());
            helvetica_width(s, size)
        };
        let text = format!("{} {}", "word ".repeat(5_000), "x".repeat(5_000));
        let lines = wrap_with(&text, 1.0, 13_000.0, measure);
        assert_eq!(lines.len(), 2, "the words fit on one line, the long word on another");
        assert!(measured.get() <= 4 * text.len(), "{} bytes measured", measured.get());
        let narrow = wrap_with(&text, 10.0, 100.0, helvetica_width);
        assert!(narrow.iter().all(|l| helvetica_width(l, 10.0) <= 100.0), "{narrow:?}");
    }
}
