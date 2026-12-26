//! Grapheme-based cursor stops with additional boundaries suppressed for scripts
//! where a shaping cluster extends beyond an ordinary grapheme.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

fn stacker(c: char) -> bool {
    matches!(c, '\u{1039}' | '\u{17d2}' | '\u{1a60}')
}

fn trailing_sign(c: char) -> bool {
    let value = u32::from(c);
    match value >> 8 {
        0x10 => matches!(value, 0x102b..=0x103e | 0x1056..=0x1059 | 0x105e..=0x1060 |
            0x1062..=0x1064 | 0x1067..=0x106d | 0x1071..=0x1074 | 0x1082..=0x108d | 0x108f | 0x109a..=0x109d),
        0x17 => matches!(value, 0x17b4..=0x17d1 | 0x17d3 | 0x17dd),
        0x1a => matches!(value, 0x1a55..=0x1a5e | 0x1a61..=0x1a7c | 0x1a7f),
        0xa9 => value == 0xa9e5,
        0xaa => matches!(value, 0xaa7b..=0xaa7d),
        _ => false,
    }
}

/// Whether shaping joins a stacker or dependent sign to the neighboring character.
pub fn joins_cluster(prev: char, next: char) -> bool {
    stacker(prev) || trailing_sign(next)
}

/// The extra shaping rule, applied at offsets known to separate graphemes.
fn splits_shaping(text: &str, offset: usize) -> bool {
    let (before, after) = text.split_at(offset);
    match (before.chars().next_back(), after.chars().next()) {
        (Some(left), Some(right)) => !joins_cluster(left, right),
        _ => true,
    }
}

fn ascii_boundary(text: &str, offset: usize) -> Option<bool> {
    let bytes = text.as_bytes();
    if offset == 0 || offset >= bytes.len() {
        return Some(true);
    }
    let pair = (bytes[offset - 1], bytes[offset]);
    (pair.0.is_ascii() && pair.1.is_ascii()).then_some(pair != (b'\r', b'\n'))
}

/// Whether the supplied byte offset is a caret stop.
pub fn is_cluster_boundary(text: &str, off: usize) -> bool {
    if let Some(boundary) = ascii_boundary(text, off) {
        return boundary;
    }
    text.is_char_boundary(off) && splits_shaping(text, off) && GraphemeCursor::new(off, text.len(), true).is_boundary(text, 0).unwrap_or(true)
}

/// Count caret units without allocating an offset for every character.
pub fn cluster_count(text: &str) -> usize {
    if text.is_ascii() {
        return text.len() - text.matches("\r\n").count();
    }
    text.grapheme_indices(true).filter(|(offset, _)| splits_shaping(text, *offset)).count()
}

#[cfg(test)]
#[test]
fn count_agrees_with_the_editable_boundaries() {
    for input in ["", "abc\r\nxyz", "\r\n\r\n", "👩‍💻🧑🏽", "a\u{301}", "က\u{1039}က", "नमस्ते"] {
        assert_eq!(cluster_count(input), cluster_starts(input).len(), "{input:?}");
    }
}

/// The UTF-8 offsets where shaping clusters begin.
pub fn cluster_starts(text: &str) -> Vec<usize> {
    if text.is_ascii() {
        let mut crlf = text.match_indices("\r\n").peekable();
        if crlf.peek().is_none() {
            return (0..text.len()).collect();
        }
        let mut starts = Vec::new();
        let mut first = 0;
        for (offset, _) in crlf {
            starts.extend(first..offset + 1);
            first = offset + 2;
        }
        starts.extend(first..text.len());
        return starts;
    }
    text.grapheme_indices(true).map(|(at, _)| at).filter(|&at| splits_shaping(text, at)).collect()
}

/// Caret stop immediately before the starting byte position.
pub fn prev_cluster(text: &str, off: usize) -> usize {
    let origin = text.floor_char_boundary(off);
    if let Some(at) = origin.checked_sub(1)
        && ascii_boundary(text, at) == Some(true)
        && text.as_bytes()[at].is_ascii()
    {
        return at;
    }
    let mut cursor = GraphemeCursor::new(origin, text.len(), true);
    while let Ok(Some(at)) = cursor.prev_boundary(text, 0) {
        if splits_shaping(text, at) {
            return at;
        }
    }
    0
}

/// Caret stop immediately after the starting byte position.
pub fn next_cluster(text: &str, off: usize) -> usize {
    let origin = text.floor_char_boundary(off);
    if text.as_bytes().get(origin).is_some_and(u8::is_ascii) && ascii_boundary(text, origin + 1) == Some(true) {
        return origin + 1;
    }
    let mut cursor = GraphemeCursor::new(origin, text.len(), true);
    while let Ok(Some(at)) = cursor.next_boundary(text, 0) {
        if splits_shaping(text, at) {
            return at;
        }
    }
    text.len()
}

/// Whether Backspace removes the scalar on its own.
pub fn backspaces_by_char(c: char) -> bool {
    let value = u32::from(c);
    match value {
        // Brahmic-script blocks.
        0x0900..=0x109f | 0x1780..=0x17ff | 0x1a20..=0x1aaf | 0x1b00..=0x1b7f | 0xa980..=0xa9ff | 0xaa60..=0xaa7f => true,
        // Arabic nonspacing marks. Letter-shaped annotations remain ordinary clusters.
        0x0610..=0x061a
        | 0x064b..=0x065f
        | 0x0670
        | 0x06d6..=0x06dc
        | 0x06df..=0x06e4
        | 0x06e7..=0x06e8
        | 0x06ea..=0x06ed
        | 0x0897..=0x089f
        | 0x08ca..=0x08e1
        | 0x08e3..=0x08ff
        | 0x10efa..=0x10eff => true,
        _ => false,
    }
}

fn myanmar_base(value: u32) -> bool {
    matches!(value, 0x1000..=0x102a | 0x103f | 0x1050..=0x1055 | 0x105a..=0x105d |
        0x1061 | 0x1065..=0x1066 | 0x106e..=0x1070 | 0x1075..=0x1081 | 0x108e)
}

fn myanmar_neighbor(c: char) -> bool {
    matches!(c, '\u{1000}'..='\u{109f}' | '\u{a9e0}'..='\u{a9ff}' | '\u{aa60}'..='\u{aa7f}') && c != '\u{1039}'
}

/// Soft wrap opportunities inside Myanmar text. A syllable starts with a base
/// consonant or independent vowel whose neighbors do not mark it as stacked or final.
pub fn myanmar_breaks(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut right = None;
    let mut after_medial = None;
    let mut chars = text.char_indices().rev().peekable();
    while let Some((offset, current)) = chars.next() {
        let following = if matches!(right, Some('\u{103b}' | '\u{103e}')) { after_medial } else { right };
        let is_final = matches!(following, Some('\u{1037}' | '\u{1039}' | '\u{103a}'));
        if !is_final && myanmar_base(u32::from(current)) && chars.peek().is_some_and(|&(_, c)| myanmar_neighbor(c)) {
            starts.push(offset);
        }
        after_medial = right;
        right = Some(current);
    }
    starts.reverse();
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_clusters(text: &str, clusters: &[&str]) {
        let expected: Vec<_> = clusters
            .iter()
            .scan(0, |offset, piece| {
                let start = *offset;
                *offset += piece.len();
                assert_eq!(&text[start..*offset], *piece);
                Some(start)
            })
            .collect();
        assert_eq!(clusters.iter().map(|part| part.len()).sum::<usize>(), text.len());
        assert_eq!(cluster_starts(text), expected, "{text:?}");
        for (index, &start) in expected.iter().enumerate() {
            let after = expected.get(index + 1).copied().unwrap_or(text.len());
            assert!(is_cluster_boundary(text, start), "{text:?} at {start}");
            assert_eq!(next_cluster(text, start), after);
            assert_eq!(prev_cluster(text, after), start);
            for inside in start + 1..after {
                assert!(!is_cluster_boundary(text, inside), "{text:?} at {inside}");
            }
        }
    }

    #[test]
    fn syllables_keep_their_dependent_signs_and_subscripts() {
        check_clusters("မြန်မာစာ", &["မြ", "န်", "မာ", "စာ"]);
        check_clusters("ကြေး", &["ကြေး"]);
        check_clusters("မ္ဘာ", &["မ္ဘာ"]);
        check_clusters("အင်္ဂလိပ်", &["အ", "င်္ဂ", "လိ", "ပ်"]);
        check_clusters("ខ្មែរ", &["ខ្មែ", "រ"]);
        check_clusters("क्षि हि", &["क्षि", " ", "हि"]);
        check_clusters("e\u{301}a", &["e\u{301}", "a"]);
        check_clusters("🇺🇸🇲🇲a", &["🇺🇸", "🇲🇲", "a"]);
        check_clusters("x👩‍👩‍👧‍👦y", &["x", "👩‍👩‍👧‍👦", "y"]);
    }

    #[test]
    fn ascii_matches_extended_graphemes_and_bidirectional_stepping() {
        fn compare(text: &str) {
            let segments: Vec<_> = text.graphemes(true).collect();
            check_clusters(text, &segments);
        }
        compare("");
        compare("a");
        compare("a\r\nb\n\rc\r\r\n\n");
        compare("Hello, world.");
        compare(&(0..=127).map(char::from).collect::<String>());
        for first in 0u8..=127 {
            for last in 0u8..=127 {
                compare(std::str::from_utf8(&[first, last]).unwrap());
            }
        }
    }

    #[test]
    fn caret_clamps_unusual_byte_offsets() {
        let text = "မြန်မာစာ";
        assert_eq!(next_cluster(text, 1), 6);
        assert_eq!(prev_cluster(text, 13), 6);
        assert_eq!(next_cluster(text, text.len()), text.len());
        assert_eq!(next_cluster(text, usize::MAX), text.len());
        assert_eq!(prev_cluster(text, 0), 0);
        assert!(is_cluster_boundary(text, usize::MAX));
        assert_eq!(prev_cluster("", 5), 0);
        assert_eq!(next_cluster("", 0), 0);
    }

    #[test]
    fn myanmar_wrap_ignores_finals_and_stacked_consonants() {
        assert_eq!(myanmar_breaks("မြန်မာစာ"), [12, 18]);
        assert_eq!(myanmar_breaks("aကျွန်စာb"), ["aကျွန်".len()]);
        for single in ["", "abcက", "မ္ဘာ", "ကျွန်", "ကခ\u{103b}\u{103a}", "ကခ\u{103e}\u{1037}"] {
            assert!(myanmar_breaks(single).is_empty(), "{single:?}");
        }
    }

    #[test]
    fn delete_unit_is_distinct_from_the_visual_cluster() {
        for mark in ['ေ', 'ि', '្', '\u{064e}', '\u{06e7}', '\u{10eff}'] {
            assert!(backspaces_by_char(mark), "{mark:?}");
        }
        for other in ['\u{301}', 'a', '語', 'ب', '\u{06e5}', '\u{08e2}'] {
            assert!(!backspaces_by_char(other), "{other:?}");
        }
    }
}
