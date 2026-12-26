//! The editor's directional and complex-script policies. Layout handles the full
//! Unicode bidirectional algorithm independently.

use unicode_segmentation::UnicodeSegmentation;

const RTL_BLOCKS: [(u32, u32); 5] = [(0x0590, 0x08ff), (0xfb1d, 0xfdff), (0xfe70, 0xfeff), (0x10800, 0x10fff), (0x1e800, 0x1efff)];

/// Whether to use the editor's right-to-left script handling, including for
/// digits and marks in those scripts.
pub fn is_rtl_script(c: char) -> bool {
    let value = u32::from(c);
    (0x0590..=0x1efff).contains(&value) && RTL_BLOCKS.iter().any(|&(first, last)| first <= value && value <= last)
}

/// Whether a character uses the complex-script properties in Word formatting.
pub fn is_complex_script(c: char) -> bool {
    (0x0900..=0x0eff).contains(&u32::from(c)) || is_rtl_script(c)
}

/// Whether a character participates in editor word selection and movement.
pub fn is_word_char(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || matches!(c, '_' | '\'');
    }
    c.is_alphanumeric()
        || matches!(
            c,
            '\u{200c}' | '\u{200d}' | '\u{0640}' | '\u{0670}'
                | '\u{0300}'..='\u{036f}'
                | '\u{0610}'..='\u{061a}'
                | '\u{064b}'..='\u{065f}'
                | '\u{06d6}'..='\u{06dc}'
                | '\u{06df}'..='\u{06e8}'
                | '\u{06ea}'..='\u{06ed}'
                | '\u{08d3}'..='\u{08ff}'
        )
}

/// Whether a typed character joins the previous letter's grapheme and may
/// inherit its direction.
pub fn attaches_to_previous(c: char) -> bool {
    if c.is_ascii() {
        return false;
    }
    let mut utf8 = [b' '; 5];
    let end = c.encode_utf8(&mut utf8[1..]).len() + 1;
    std::str::from_utf8(&utf8[..end]).is_ok_and(|sample| sample.graphemes(true).next().is_some_and(|first| first.len() == end))
}

/// Whether the text has a character in a right-to-left script block.
pub fn has_rtl(text: &str) -> bool {
    text.contains(is_rtl_script)
}

/// Guess the editor's paragraph direction from its first letter or explicit
/// left-to-right or right-to-left mark. Other text has the left-to-right default.
pub fn first_strong_is_rtl(text: &str) -> bool {
    text.chars()
        .find_map(|ch| match ch {
            '\u{200e}' => Some(false),
            '\u{200f}' => Some(true),
            letter if letter.is_alphabetic() => Some(is_rtl_script(letter)),
            _ => None,
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complex_formatting_covers_rtl_blocks_and_indic_letters() {
        for sample in ["پچژگکی", "سلام", "۰۱۲۳۴۵۶۷۸۹", "שָׁלוֹם"] {
            assert!(sample.chars().all(|c| is_rtl_script(c) && is_complex_script(c)), "{sample}");
        }
        assert!(is_complex_script('क') && !is_rtl_script('क'));
        assert!(!is_rtl_script('\u{200c}'));
        assert!(!is_complex_script('W'));
        assert!(has_rtl("2025 — שלום"));
        assert!(!has_rtl("2025 — Hello"));
    }

    #[test]
    fn the_first_letter_or_mark_decides_direction() {
        for (sample, rtl) in [
            ("123. من ناوم هێڤاره", true),
            ("سلام", true),
            ("۰۱۲. Bonjour שלום", false),
            (" 123", false),
            ("", false),
            ("\u{200e}שלום", false),
            ("\u{200f}Hi", true),
        ] {
            assert_eq!(first_strong_is_rtl(sample), rtl, "{sample:?}");
        }
    }

    #[test]
    fn word_membership_and_grapheme_attachment_are_independent() {
        for word in ["کِتاب", "می‌خواهم", "foo_bar", "let's", "e\u{0301}", "کتــاب"] {
            assert!(word.chars().all(is_word_char), "{word}");
        }
        for delimiter in [' ', '،', '.', '-'] {
            assert!(!is_word_char(delimiter));
        }
        for mark in ['\u{064e}', '\u{0650}', '\u{0651}', '\u{0670}', '\u{05b4}', '\u{0301}', '\u{200d}'] {
            assert!(attaches_to_previous(mark), "{mark:?}");
        }
        for text in "بאa1 .ـ".chars() {
            assert!(!attaches_to_previous(text), "{text:?}");
        }
    }
}
