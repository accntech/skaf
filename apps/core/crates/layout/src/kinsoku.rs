//! Character boundaries for East Asian text. All offsets are UTF-8 byte offsets.

use unicode_segmentation::UnicodeSegmentation;

/// The layout engine treats Hangul and the kana combining marks separately.
pub fn is_east_asian(c: char) -> bool {
    matches!(c,
        '\u{2e80}'..='\u{2fff}' | '、'..='\u{3098}' | '゛'..='\u{312f}' |
        '\u{3190}'..='\u{31ff}' | '㐀'..='\u{4dbf}' | '一'..='\u{9fff}' |
        '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '！'..='\u{ffef}' |
        '\u{20000}'..='\u{3ffff}')
}

fn small_kana(c: char) -> bool {
    match c {
        'ㇰ'..='ㇿ' | 'ｧ'..='ｯ' => true,
        'ぁ'..='ゖ' | 'ァ'..='ヶ' => {
            // Hiragana and katakana share the same layout within their Unicode blocks.
            matches!((c as u32 - 0x3040) % 0x60, 1 | 3 | 5 | 7 | 9 | 0x23 | 0x43 | 0x45 | 0x47 | 0x4e | 0x55 | 0x56)
        }
        _ => false,
    }
}

fn starts_line(c: char) -> bool {
    !small_kana(c)
        && !matches!(
            c,
            '！' | '？'
                | '：'
                | '；'
                | '％'
                | '￠'
                | '，'
                | '．'
                | '、'
                | '。'
                | '・'
                | '｡'
                | '｣'
                | '､'
                | '･'
                | '々'
                | '〻'
                | 'ゝ'
                | 'ゞ'
                | 'ヽ'
                | 'ヾ'
                | '゛'
                | '゜'
                | 'ﾞ'
                | 'ﾟ'
                | 'ー'
                | 'ｰ'
                | '〉'
                | '》'
                | '」'
                | '』'
                | '】'
                | '〕'
                | '〗'
                | '〙'
                | '〛'
                | '〞'
                | '〟'
                | '）'
                | '］'
                | '｝'
                | '｠'
        )
}

fn ends_line(c: char) -> bool {
    !matches!(c, '＄' | '￡' | '￥' | '〈' | '《' | '「' | '『' | '【' | '〔' | '〖' | '〘' | '〚' | '〝' | '（' | '［' | '｛' | '｟' | '｢')
}

fn allow_between(offsets: &mut Vec<usize>, chars: impl Iterator<Item = (usize, char)>, accepts: impl Fn(char) -> bool) {
    let mut adjacent = false;
    for (offset, c) in chars {
        let enabled = accepts(c);
        if enabled && adjacent {
            offsets.push(offset);
        }
        adjacent = enabled;
    }
}

/// Refine the line breaker's candidates in place, retaining a sorted set.
pub fn apply(text: &str, opps: &mut Vec<usize>, kinsoku: bool, word_wrap: bool) {
    if kinsoku {
        opps.retain(|&i| {
            let Some((left, right)) = text.split_at_checked(i) else {
                return true;
            };
            left.chars().next_back().is_none_or(ends_line) && right.chars().next().is_none_or(starts_line)
        });
    } else {
        allow_between(opps, text.char_indices(), is_east_asian);
    }
    if !word_wrap {
        let heads = text.grapheme_indices(true).filter_map(|(i, s)| Some((i, s.chars().next()?)));
        allow_between(opps, heads, |c| c.is_alphanumeric() && !is_east_asian(c));
    }
    if !opps.is_sorted() {
        opps.sort_unstable();
    }
    opps.dedup();
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum AsianSide {
    Left,
    Right,
}

fn korean(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{a960}'..='\u{a97f}' |
        '\u{ac00}'..='\u{d7ff}' | '\u{ffa0}'..='\u{ffdc}')
}

/// Return which glyph supplies the extra gap at an alphabet or numeral change.
pub fn auto_space(a: char, b: char, de: bool, dn: bool) -> Option<AsianSide> {
    if !(de || dn) {
        return None;
    }
    let (side, eastern, other) = match (is_east_asian(a), is_east_asian(b)) {
        (true, false) => (AsianSide::Left, a, b),
        (false, true) => (AsianSide::Right, b, a),
        _ => return None,
    };
    let permitted = (dn && other.is_ascii_digit()) || (de && other.is_alphabetic());
    (permitted && eastern.is_alphanumeric() && !korean(eastern) && !korean(other)).then_some(side)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_switches_are_independent_and_symmetric() {
        for (left, right, letters, numbers) in [
            ('院', '9', false, true),
            ('カ', 'A', true, false),
            ('字', 'a', true, false),
            ('漢', 'é', true, false),
            ('、', '5', false, false),
            ('、', '8', false, false),
            ('漢', '%', false, false),
            ('漢', '한', false, false),
            ('한', 'A', false, false),
            ('a', 'b', false, false),
            ('漢', '字', false, false),
            ('漢', '１', false, false),
            ('\u{ffa1}', 'T', false, false),
        ] {
            for (de, dn) in [(true, true), (false, true), (true, false), (false, false)] {
                let gap = letters && de || numbers && dn;
                assert_eq!(auto_space(left, right, de, dn), gap.then_some(AsianSide::Left));
                assert_eq!(auto_space(right, left, de, dn), gap.then_some(AsianSide::Right));
            }
        }
    }

    fn candidates(s: &str, strict: bool, wrap: bool) -> Vec<usize> {
        let mut cuts: Vec<_> = unicode_linebreak::linebreaks(s).map(|(i, _)| i).take_while(|i| *i < s.len()).collect();
        apply(s, &mut cuts, strict, wrap);
        cuts
    }

    #[test]
    fn line_openers_and_closers_stay_with_their_text() {
        let s = "東京、「庭園」。カフェ";
        let relaxed = candidates(s, false, true);
        let strict = candidates(s, true, true);
        for ch in "、庭」。".chars() {
            let pos = s.find(ch).unwrap_or(usize::MAX);
            assert!(relaxed.contains(&pos) && !strict.contains(&pos));
        }
        assert!(s.match_indices(['「', 'カ']).all(|(i, _)| strict.contains(&i)));
    }

    #[test]
    fn kana_modifiers_do_not_begin_a_strict_line() {
        let extensions = ('ㇰ'..='ㇿ').chain('ｧ'..='ｯ');
        for ch in extensions.chain("ぁァぃィぅゥぇェぉォっッゃャゅュょョゎヮゕヵゖヶーｰ".chars()) {
            assert!(is_east_asian(ch));
            assert!(!starts_line(ch), "{ch}");
            let text = format!("海{ch}空");
            assert!(!candidates(&text, true, true).contains(&3));
            assert!(candidates(&text, false, true).contains(&3));
        }
    }

    #[test]
    fn word_breaks_use_graphemes_and_keep_existing_boundaries_unique() {
        for strict in [true, false] {
            assert_eq!(candidates("First paragraph (total), 50%.", strict, true), [6, 16, 25]);
            assert_eq!(candidates("Hello café", strict, false), [1, 2, 3, 4, 6, 7, 8, 9]);
        }
        let mut cuts = vec![4, 1, 1];
        apply("ae\u{301}b", &mut cuts, true, false);
        assert_eq!(cuts, [1, 4]);
    }
}
