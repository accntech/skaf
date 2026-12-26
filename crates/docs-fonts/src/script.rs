//! Segment text for shaping and select script-appropriate fallback families.

use std::ops::Range;
use unicode_properties::emoji::{EmojiStatus, UnicodeEmoji};
use unicode_script::{Script, UnicodeScript};

/// Whether the script uses contextual joining between adjacent characters.
pub fn joins_cursively(ch: char) -> bool {
    use Script::*;

    if ch < '\u{0600}' {
        return false;
    }
    matches!(
        ch.script(),
        Arabic
            | Syriac
            | Mongolian
            | Mandaic
            | Manichaean
            | Hanifi_Rohingya
            | Nko
            | Adlam
            | Phags_Pa
            | Old_Uyghur
            | Sogdian
            | Chorasmian
            | Psalter_Pahlavi
    )
}

fn concrete_script(ch: char) -> Option<Script> {
    use Script::*;
    match ch.script() {
        Common | Inherited | Unknown => None,
        Han | Hiragana | Katakana | Bopomofo => Some(Han),
        script => Some(script),
    }
}

/// Characters with neutral or inherited script attach to the preceding run, or the first
/// substantive run when they start the text. The return value covers every input byte.
pub(crate) fn script_runs(text: &str) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = 0;
    if !text.is_ascii() {
        let scripted = text.char_indices().filter_map(|(at, ch)| concrete_script(ch).map(|script| (at, script)));
        let mut previous = None;
        for (offset, script) in scripted {
            if previous.replace(script).is_some_and(|last| last != script) {
                runs.push(start..offset);
                start = offset;
            }
        }
    }
    runs.push(start..text.len());
    runs
}

/// True for scripts whose contextual shaping requires OpenType layout data.
pub fn needs_layout_tables(ch: char) -> bool {
    !ch.is_ascii() && script_has_layout(ch.script())
}

fn script_has_layout(script: Script) -> bool {
    use Script::*;
    matches!(
        script,
        Arabic
            | Syriac
            | Balinese
            | Javanese
            | Khmer
            | Lao
            | Myanmar
            | Tai_Tham
            | Thai
            | Tibetan
            | Bengali
            | Devanagari
            | Gujarati
            | Gurmukhi
            | Kannada
            | Malayalam
            | Oriya
            | Sinhala
            | Tamil
            | Telugu
    )
}

const COLOR_FACES: &[&str] = &["Noto Color Emoji", "Apple Color Emoji", "Segoe UI Emoji"];

/// Candidate families for system discovery and tie-breaking. Fonts still
/// have to cover the character, and OpenType layout support takes priority
/// when the script needs it. Prefer Noto first for cross-platform document
/// metrics, then other script-specific faces and platform UI fallbacks.
pub fn script_fallbacks(ch: char) -> &'static [&'static str] {
    use Script::*;

    if ch.is_ascii() {
        return &[];
    }
    if is_emoji(ch) {
        return COLOR_FACES;
    }
    match ch.script() {
        Bengali => &["Noto Sans Bengali", "Noto Serif Bengali", "Lohit Bengali", "Vrinda", "Kohinoor Bangla", "Nirmala UI"],
        Devanagari => &["Noto Sans Devanagari", "Noto Serif Devanagari", "Lohit Devanagari", "Mangal", "Kohinoor Devanagari", "Nirmala UI"],
        Gujarati => &["Noto Sans Gujarati", "Noto Serif Gujarati", "Nirmala UI"],
        Gurmukhi => &["Noto Sans Gurmukhi", "Noto Serif Gurmukhi", "Nirmala UI"],
        Kannada => &["Noto Sans Kannada", "Noto Serif Kannada", "Nirmala UI"],
        Khmer => &["Noto Sans Khmer", "Noto Serif Khmer", "Khmer OS", "Khmer UI", "Khmer Sangam MN", "Khmer MN", "Leelawadee UI"],
        Lao => &["Noto Sans Lao", "Noto Serif Lao", "Lao UI", "Lao Sangam MN", "Leelawadee UI"],
        Malayalam => &["Noto Sans Malayalam", "Noto Serif Malayalam", "Nirmala UI"],
        Myanmar => &["Noto Sans Myanmar", "Noto Serif Myanmar", "Padauk", "Pyidaungsu", "Myanmar Text", "Myanmar Sangam MN", "Myanmar MN"],
        Oriya => &["Noto Sans Oriya", "Noto Serif Oriya", "Nirmala UI"],
        Tamil => &["Noto Sans Tamil", "Noto Serif Tamil", "Nirmala UI"],
        Telugu => &["Noto Sans Telugu", "Noto Serif Telugu", "Nirmala UI"],
        Thai => &["Noto Sans Thai", "Noto Serif Thai", "Leelawadee", "Thonburi", "Leelawadee UI", "Tahoma"],
        _ => &[],
    }
}

/// Read the Unicode default presentation for a single character. Text-default
/// pictographs use text fallback even in the supplementary planes.
pub fn is_emoji(ch: char) -> bool {
    !ch.is_ascii()
        && matches!(
            ch.emoji_status(),
            EmojiStatus::EmojiPresentation
                | EmojiStatus::EmojiPresentationAndModifierBase
                | EmojiStatus::EmojiPresentationAndEmojiComponent
                | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
        )
}

/// A lower rank means the family is preferred.
pub fn fallback_rank(ch: char, family: &str) -> usize {
    if ch.is_ascii() {
        return 1;
    }
    let list = script_fallbacks(ch);
    if let Some(rank) = family_index(list, family) {
        return rank;
    }
    let script = ch.script();
    list.len() + usize::from(!script_has_layout(script) || !names_script(script, family))
}

fn family_index(list: &[&str], family: &str) -> Option<usize> {
    list.iter().position(|name| family.eq_ignore_ascii_case(name))
}

fn names_script(script: Script, family: &str) -> bool {
    let script = script.full_name();
    family.as_bytes().windows(script.len()).any(|window| {
        let letters = script.bytes().map(|byte| if byte == b'_' { b' ' } else { byte });
        window.iter().copied().zip(letters).all(|(given, expected)| given.eq_ignore_ascii_case(&expected))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_and_inherited_characters_never_split_a_run() {
        for (text, want) in [
            ("", vec![""]),
            ("plain text", vec!["plain text"]),
            ("[မြန်မာ] & latin", vec!["[မြန်မာ] & ", "latin"]),
            ("pali မြန်မာ၌ てすと日本ㄅ", vec!["pali ", "မြန်မာ၌ ", "てすと日本ㄅ"]),
            ("é\u{0301}", vec!["é\u{0301}"]),
        ] {
            let slices = script_runs(text).into_iter().map(|bytes| &text[bytes]).collect::<Vec<_>>();
            assert_eq!(slices, want, "{text}");
        }
    }

    #[test]
    fn named_families_follow_explicit_script_preferences() {
        for ch in ['က', 'ខ', 'ग', 'த', 'ᨠ'] {
            assert!(needs_layout_tables(ch));
        }
        for ch in ['Z', '雪'] {
            assert!(!needs_layout_tables(ch));
        }
        assert_eq!(fallback_rank('က', "noto sans myanmar"), 0);
        assert!(fallback_rank('က', "Padauk") < fallback_rank('က', "Myanmar Text"));
        assert!(fallback_rank('က', "Myanmar Text") < fallback_rank('က', "Unknown"));
        assert!(fallback_rank('த', "Noto Sans Tamil") < fallback_rank('த', "Nirmala UI"));
        assert!(fallback_rank('த', "Other Tamil") < fallback_rank('த', "Unnamed"));
        assert_eq!(fallback_rank('Z', "Article"), fallback_rank('Z', "Unnamed"));
    }

    #[test]
    fn presentation_symbols_prefer_color_without_reclassifying_arrows() {
        for ch in ['✅', '🔔', '⭐', '⌚', '🫶'] {
            assert_eq!(script_fallbacks(ch).first(), Some(&"Noto Color Emoji"));
            assert!(fallback_rank(ch, "Segoe UI Emoji") < fallback_rank(ch, "Segoe UI Symbol"));
        }
        for ch in ['✔', '☺', '🖥', '→', '\u{1F86A}', 'a', '1'] {
            assert!(!is_emoji(ch));
        }
    }
}
