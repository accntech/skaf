//! Ordered boundary stream for CJK and Thai. Dictionary cuts stay in byte order throughout.
use icu_segmenter::{LineSegmenter, LineSegmenterBorrowed};
use std::sync::LazyLock;
static THAI: LazyLock<LineSegmenterBorrowed<'static>> = LazyLock::new(|| LineSegmenter::new_dictionary(Default::default()));
fn thai(c: char) -> bool {
    (0xe01..=0xe5b).contains(&(c as u32))
}
fn thai_no_start(c: char) -> bool {
    matches!(c as u32,0xe2f..=0xe3a|0xe45..=0xe4e)
}
fn no_start(c: char) -> bool {
    const CLOSING: &str = ")]}»’”!?.,:;%‰°℃‐–〜‼⁇⁈⁉・　、。〃〆々〻〕〉》」』】〙〗〟〞ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ゛゜ゝゞ゠ーヽヾ！％），．：；？］｝｠～｡｣､･ｰﾞﾟ";
    matches!(c as u32,0x31f0..=0x31ff|0xff67..=0xff6f) || CLOSING.contains(c)
}
fn opening(ch: char) -> bool {
    "([{«‘“$£¥€〈《「『【〔〖〘〝（［｛｟｢＄￡￥".contains(ch)
}
// ICU 2.4 joins a Thai word to following numbers, Latin runs and opening
// punctuation. Keep the editor's wrap point there, without splitting a number
// or detaching its Thai unit. U+0E50..U+0E59 are the Thai digits.
fn after_thai_word(left: char, right: char) -> bool {
    matches!(left as u32, 0x0e01..=0x0e3a | 0x0e40..=0x0e4e)
        && (right.is_ascii_alphanumeric() || matches!(right as u32, 0x0e50..=0x0e59) || opening(right))
}
fn allowed(left: char, right: char) -> bool {
    !thai_no_start(right) && !no_start(right) && !(0xe40..=0xe44).contains(&(left as u32)) && !opening(left)
}
fn cjk(ch: char) -> bool {
    matches!(ch as u32,0x2e80..=0x2fdf|0x3000..=0x30ff|0x3190..=0x31ff|0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0xfe30..=0xfe4f|0xff00..=0xffef|0x20000..=0x3fffd)
}
fn between(a: char, b: char) -> bool {
    (cjk(a) || cjk(b)) && allowed(a, b)
}
fn scan(word: &str, mut visit: impl FnMut(usize, bool)) {
    let mut dictionary = word.chars().any(thai).then(|| THAI.segment_str(word)).into_iter().flatten().peekable();
    let mut previous = None;
    for (offset, right) in word.char_indices() {
        while dictionary.peek().is_some_and(|p| *p < offset) {
            dictionary.next();
        }
        let cut = previous.is_some_and(|left| {
            let thai_cut = dictionary.peek() == Some(&offset) && (thai(left) || thai(right));
            between(left, right) || ((thai_cut || after_thai_word(left, right)) && allowed(left, right))
        });
        visit(offset, cut);
        previous = Some(right)
    }
}
pub(crate) fn breaks(word: &str) -> Vec<usize> {
    let mut offsets = vec![];
    if !word.is_ascii() {
        scan(word, |i, cut| {
            if cut {
                offsets.push(i)
            }
        })
    }
    offsets
}
pub(crate) fn pieces(word: &str) -> Vec<&str> {
    if word.is_empty() {
        return vec![];
    }
    if word.is_ascii() {
        return vec![word];
    }
    let mut parts = vec![];
    let mut start = 0;
    scan(word, |i, cut| {
        if cut {
            parts.push(&word[start..i]);
            start = i
        }
    });
    parts.push(&word[start..]);
    parts
}
pub(crate) fn breaks_before_chars(word: &str) -> Vec<bool> {
    if word.is_ascii() {
        return vec![false; word.len()];
    }
    let mut flags = vec![];
    scan(word, |_, yes| flags.push(yes));
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ideographs_and_kana_break_between_characters_except_around_kinsoku_marks() {
        assert_eq!(pieces("日本語の文章"), ["日", "本", "語", "の", "文", "章"]);
        // Closing punctuation and small kana stay with the character before them; an opening
        // bracket stays with the one after it.
        assert_eq!(pieces("ちょっと、「はい」。"), ["ちょっ", "と、", "「は", "い」。"]);
        assert_eq!(pieces("コーヒー"), ["コー", "ヒー"]);
        assert_eq!(pieces("（例）です"), ["（例）", "で", "す"]);
        // Latin text inside a Japanese sentence breaks before and after it, never inside it.
        assert_eq!(pieces("PDFを編集"), ["PDF", "を", "編", "集"]);
        assert_eq!(pieces("価格は￥100です"), ["価", "格", "は", "￥100", "で", "す"]);
        // Words of space-separated writing are never cut.
        assert_eq!(pieces("wrapping"), ["wrapping"]);
        assert_eq!(pieces("한국어"), ["한국어"]);
        assert_eq!(pieces(""), Vec::<&str>::new());
        assert!(!between('a', 'b') && between('字', 'a') && !between('字', '。') && !between('「', '字'));
    }

    #[test]
    fn thai_breaks_between_dictionary_words() {
        assert_eq!(pieces("ภาษาไทยไม่มีช่องว่างระหว่างคำ"), ["ภาษา", "ไทย", "ไม่มี", "ช่อง", "ว่าง", "ระหว่าง", "คำ"]);
        assert_eq!(pieces("น้ำประปาสะอาด"), ["น้ำ", "ประปา", "สะอาด"]);
        assert_eq!(pieces("การประปาส่วนภูมิภาค"), ["การ", "ประปา", "ส่วน", "ภูมิภาค"]);
    }

    #[test]
    fn thai_vowels_marks_and_repetition_stay_with_the_word_before_them() {
        // The dictionary alone would start a row with Mai Yamok, with the Sara Aa of a decomposed
        // Sara Am, or with a closing bracket.
        assert_eq!(pieces("เด็กๆชอบกินขนม"), ["เด็กๆ", "ชอบ", "กิน", "ขนม"]);
        assert_eq!(pieces("ท\u{0e4d}\u{0e32}งาน"), ["ท\u{0e4d}\u{0e32}", "งาน"]);
        assert_eq!(pieces("กรุงเทพฯเป็นเมืองหลวง"), ["กรุงเทพฯ", "เป็น", "เมือง", "หลวง"]);
        assert_eq!(pieces("สวัสดีครับ(ทดสอบ)"), ["สวัสดี", "ครับ", "(ทดสอบ)"]);
    }

    #[test]
    fn thai_keeps_numbers_and_latin_whole() {
        assert_eq!(pieces("ราคา100บาทต่อเดือน"), ["ราคา", "100บาท", "ต่อ", "เดือน"]);
        assert_eq!(pieces("พ.ศ.2569"), ["พ.ศ.2569"]);
        assert_eq!(pieces("PDF"), ["PDF"]);
        assert_eq!(breaks("ไทย"), Vec::<usize>::new());
    }

    #[test]
    fn thai_boundary_before_another_run_keeps_the_run_intact() {
        assert_eq!(pieces("ฉบับPDF"), ["ฉบับ", "PDF"]);
        assert_eq!(pieces("ภาษาไทย๑๒๓บาท"), ["ภาษา", "ไทย", "๑๒๓บาท"]);
        assert_eq!(pieces("ไทย2.3ไทย"), ["ไทย", "2.3ไทย"]);
        assert_eq!(pieces("ไทย[คำ]"), ["ไทย", "[คำ]"]);
        assert_eq!(pieces("ไทย!"), ["ไทย!"]);
        assert_eq!(pieces("ไทยๆ100บาท"), ["ไทยๆ", "100บาท"]);
    }

    #[test]
    fn breaks_before_chars_marks_the_first_character_of_each_later_piece() {
        let flags = breaks_before_chars("น้ำประปา");
        let starts: Vec<usize> = flags.iter().enumerate().filter_map(|(i, &b)| b.then_some(i)).collect();
        // น ้ ำ | ป ร ะ ป า
        assert_eq!(starts, [3]);
        assert_eq!(breaks_before_chars(""), Vec::<bool>::new());
    }

    #[test]
    fn pieces_of_arbitrary_thai_rejoin_to_the_input_and_never_start_with_a_mark() {
        // A deterministic generator over Thai, Latin, digits and CJK, including mark-only runs and
        // unusual orders that no dictionary word has.
        let alphabet: Vec<char> = ('\u{0e01}'..='\u{0e5b}').chain(['a', '1', '(', ')', '字', 'の', '.']).collect();
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..2000 {
            let mut word = String::new();
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = (state >> 59) as usize + 1;
            for _ in 0..len {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let pick = (state >> 33) as usize % alphabet.len();
                word.extend(alphabet.get(pick));
            }
            let parts = pieces(&word);
            assert_eq!(parts.concat(), word);
            assert!(parts.iter().all(|p| !p.is_empty()), "{word:?} gave {parts:?}");
            for part in parts.iter().skip(1) {
                let first = part.chars().next().unwrap_or(' ');
                assert!(!thai_no_start(first) && !no_start(first), "{word:?} gave {parts:?}");
            }
            assert_eq!(breaks_before_chars(&word).len(), word.chars().count());
        }
    }
}
