//! East Asian numbering styles used by list labels and page numbers.

#[path = "cjk_symbol_data.rs"]
mod symbols;
use symbols::{EARTHLY, HEAVENLY, IDEOGRAPHS};

/// A u32 has at most ten decimal digits. Each digit can contribute a numeral and a
/// unit, and positional styles may also write a marker between groups of four.
struct Label {
    bytes: [u8; 96],
    len: usize,
}

impl Label {
    fn new() -> Self {
        Self { bytes: [0; 96], len: 0 }
    }

    fn push(&mut self, glyph: char) {
        self.len += glyph.encode_utf8(&mut self.bytes[self.len..]).len();
    }

    fn finish(&self) -> String {
        String::from_utf8_lossy(&self.bytes[..self.len]).into_owned()
    }
}

struct Decimal {
    /// The units digit comes first.
    digits: [usize; 10],
    used: usize,
}

impl Decimal {
    fn new(mut value: u32) -> Self {
        let mut out = Self { digits: [0; 10], used: 0 };
        loop {
            out.digits[out.used] = (value % 10) as usize;
            out.used += 1;
            value /= 10;
            if value == 0 {
                return out;
            }
        }
    }
}

type Digits = [char; 10];

const HANGUL: Digits = ['영', '일', '이', '삼', '사', '오', '육', '칠', '팔', '구'];
const WIDE: Digits = ['０', '１', '２', '３', '４', '５', '６', '７', '８', '９'];

struct Positional {
    digits: Digits,
    small: [char; 3],
    big: [char; 2],
    bridge: Option<char>,
    /// Bit for each position where one is implicit: ones, tens, hundreds, thousands.
    implicit: u8,
    leading_ten: bool,
}

impl Positional {
    fn render(&self, value: u32) -> String {
        if value == 0 {
            return self.bridge.unwrap_or('〇').to_string();
        }

        let decimal = Decimal::new(value);
        let mut label = Label::new();
        let mut previous: Option<usize> = None;
        for exponent in (0..decimal.used).rev() {
            let digit = decimal.digits[exponent];
            if digit == 0 {
                continue;
            }
            let group = exponent / 4;
            let place = exponent % 4;
            if let Some(last) = previous {
                let last_group = last / 4;
                let separated = if last_group == group {
                    last - exponent > 1
                } else {
                    label.push(self.big[last_group - 1]);
                    last_group - group > 1 || place < 3
                };
                if separated && let Some(zero) = self.bridge {
                    label.push(zero);
                }
            }

            let implicit = self.implicit & (1 << place) != 0 || self.leading_ten && previous.is_none() && place == 1;
            if digit != 1 || !implicit {
                label.push(self.digits[digit]);
            }
            if place != 0 {
                label.push(self.small[place - 1]);
            }
            previous = Some(exponent);
        }
        if let Some(last_group) = previous.map(|power| power / 4).filter(|&group| group > 0) {
            label.push(self.big[last_group - 1]);
        }
        label.finish()
    }
}

const SIMPLIFIED: Positional =
    Positional { digits: IDEOGRAPHS, small: ['十', '百', '千'], big: ['万', '亿'], bridge: Some('零'), implicit: 0, leading_ten: true };

const TAIWAN: Positional = Positional { big: ['萬', '億'], ..SIMPLIFIED };

const FINANCIAL_SIMPLIFIED: Positional =
    Positional {
        digits: ['零', '壹', '贰', '叁', '肆', '伍', '陆', '柒', '捌', '玖'], small: ['拾', '佰', '仟'], leading_ten: false, ..SIMPLIFIED
    };

const FINANCIAL_TRADITIONAL: Positional =
    Positional { digits: ['零', '壹', '貳', '參', '肆', '伍', '陸', '柒', '捌', '玖'], big: ['萬', '億'], ..FINANCIAL_SIMPLIFIED };

const JAPAN: Positional = Positional { big: ['万', '億'], bridge: None, implicit: 0b1110, leading_ten: false, ..SIMPLIFIED };

const FINANCIAL_JAPAN: Positional = Positional {
    digits: ['〇', '壱', '弐', '参', '四', '伍', '六', '七', '八', '九'],
    small: ['拾', '百', '阡'],
    big: ['萬', '億'],
    implicit: 0,
    ..JAPAN
};

const KOREA: Positional = Positional { digits: HANGUL, small: ['십', '백', '천'], big: ['만', '억'], ..JAPAN };

fn write_digits(value: u32, digits: &Digits, japanese_separators: bool) -> String {
    let decimal = Decimal::new(value);
    let mut label = Label::new();
    for position in (0..decimal.used).rev() {
        label.push(digits[decimal.digits[position]]);
        if japanese_separators {
            match position {
                8 => label.push('億'),
                4 => label.push('万'),
                _ => {}
            }
        }
    }
    label.finish()
}

/// Select the counting policy from the file format's existing vocabulary.
pub(crate) fn render(format: crate::section::NumFormat, n: u32) -> String {
    use crate::section::NumFormat::*;
    match format {
        ChineseCounting | TaiwaneseCounting => {
            if n < 100 {
                SIMPLIFIED.render(n)
            } else {
                write_digits(n, &IDEOGRAPHS, false)
            }
        }
        IdeographDigital | TaiwaneseDigital | KoreanDigital2 => write_digits(n, &IDEOGRAPHS, false),
        ChineseCountingThousand => SIMPLIFIED.render(n),
        ChineseLegalSimplified => FINANCIAL_SIMPLIFIED.render(n),
        IdeographLegalTraditional => FINANCIAL_TRADITIONAL.render(n),
        TaiwaneseCountingThousand => TAIWAN.render(n),
        JapaneseCounting => JAPAN.render(n),
        JapaneseLegal => FINANCIAL_JAPAN.render(n),
        JapaneseDigitalTenThousand => write_digits(n, &IDEOGRAPHS, true),
        KoreanCounting => KOREA.render(n),
        KoreanDigital => write_digits(n, &HANGUL, false),
        KoreanLegal => korean_words(n),
        IdeographTraditional => cycle_word(n, &HEAVENLY),
        IdeographZodiac => cycle_word(n, &EARTHLY),
        IdeographZodiacTraditional => combined_cycle(n),
        DecimalEnclosedCircle => unicode_ordinal(n, '①', 20),
        DecimalEnclosedCircleChinese => unicode_ordinal(n, '①', 10),
        DecimalEnclosedFullstop => unicode_ordinal(n, '⒈', 20),
        DecimalEnclosedParen => unicode_ordinal(n, '⑴', 20),
        IdeographEnclosedCircle => unicode_ordinal(n, '㊀', 10),
        DecimalFullWidth | DecimalFullWidth2 => write_digits(n, &WIDE, false),
        Aiueo => kana(n, GOJUON, true),
        AiueoFullWidth => kana(n, GOJUON, false),
        Iroha => kana(n, IROHA, true),
        IrohaFullWidth => kana(n, IROHA, false),
        Ganada => named_ordinal(n, "가나다라마바사아자차카타파하"),
        Chosung => named_ordinal(n, "ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅊㅋㅌㅍㅎ"),
        _ => n.to_string(),
    }
}

fn korean_words(n: u32) -> String {
    // Native cardinal forms from the National Institute of the Korean
    // Language's 21st Century Sejong Project, basic language data report,
    // chapter 2, page 149. The empty word omits a zero digit in this style.
    // https://www.korean.go.kr/common/download.do?c_file_name=c00b89d4-9169-4212-84b5-70506550db5a_0.pdf&file_path=reportData
    const WORDS: [(&str, &str); 10] = [
        ("", ""),
        ("하나", "열"),
        ("둘", "스물"),
        ("셋", "서른"),
        ("넷", "마흔"),
        ("다섯", "쉰"),
        ("여섯", "예순"),
        ("일곱", "일흔"),
        ("여덟", "여든"),
        ("아홉", "아흔"),
    ];
    if !(1..100).contains(&n) {
        return n.to_string();
    }
    let (_, tens) = WORDS[(n / 10) as usize];
    let (ones, _) = WORDS[(n % 10) as usize];
    let mut label = String::with_capacity(tens.len() + ones.len());
    label.push_str(tens);
    label.push_str(ones);
    label
}

fn combined_cycle(n: u32) -> String {
    if !(1..=60).contains(&n) {
        return n.to_string();
    }
    let index = n as usize - 1;
    let mut label = Label::new();
    label.push(HEAVENLY[index % HEAVENLY.len()]);
    label.push(EARTHLY[index % EARTHLY.len()]);
    label.finish()
}

fn cycle_word(n: u32, sequence: &[char]) -> String {
    n.checked_sub(1).and_then(|index| sequence.get(index as usize)).map_or_else(|| n.to_string(), char::to_string)
}

fn unicode_ordinal(n: u32, first: char, max: u32) -> String {
    match n.checked_sub(1).filter(|&offset| offset < max).and_then(|offset| char::from_u32(first as u32 + offset)) {
        Some(ch) => ch.to_string(),
        None => n.to_string(),
    }
}

fn named_ordinal(n: u32, alphabet: &str) -> String {
    n.checked_sub(1).and_then(|offset| alphabet.chars().nth(offset as usize)).map_or_else(|| n.to_string(), |glyph| glyph.to_string())
}

fn narrow_kana(glyph: char) -> char {
    const NARROW_ORDER: &str = "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
    NARROW_ORDER.chars().position(|ch| ch == glyph).and_then(|offset| char::from_u32(0xff66 + offset as u32)).unwrap_or(glyph)
}

fn kana(n: u32, alphabet: &str, narrow: bool) -> String {
    let Some(glyph) = n.checked_sub(1).and_then(|i| alphabet.chars().nth(i as usize)) else {
        return n.to_string();
    };
    if narrow { narrow_kana(glyph).to_string() } else { glyph.to_string() }
}

const GOJUON: &str = "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
const IROHA: &str = "イロハニホヘトチリヌルヲワカヨタレソツネナラムウヰノオクヤマケフコエテアサキユメミシヱヒモセス";

#[cfg(test)]
mod tests {
    use crate::section::NumFormat::*;

    #[test]
    fn positional_styles_use_language_specific_zeros_units_and_myriad_markers() {
        let value = 200_020_300;
        assert_eq!(ChineseCountingThousand.format(value), "二亿零二万零三百");
        assert_eq!(TaiwaneseCountingThousand.format(value), "二億零二萬零三百");
        assert_eq!(ChineseLegalSimplified.format(value), "贰亿零贰万零叁佰");
        assert_eq!(IdeographLegalTraditional.format(value), "貳億零貳萬零參佰");
        assert_eq!(JapaneseCounting.format(value), "二億二万三百");
        assert_eq!(JapaneseLegal.format(value), "弐億弐萬参百");
        assert_eq!(KoreanCounting.format(value), "이억이만삼백");
        assert_eq!(ChineseCountingThousand.format(803_000), "八十万三千");
        assert_eq!(ChineseCountingThousand.format(3010), "三千零一十");
        assert_eq!(JapaneseCounting.format(3010), "三千十");
    }

    #[test]
    fn digitwise_styles_keep_zero_positions_and_their_own_zero_symbols() {
        assert_eq!(ChineseCounting.format(108), "一〇八");
        assert_eq!(TaiwaneseCounting.format(57), "五十七");
        assert_eq!(IdeographDigital.format(108), "一〇八");
        assert_eq!(KoreanDigital.format(108), "일영팔");
        assert_eq!(JapaneseDigitalTenThousand.format(300_000_006), "三億〇〇〇〇万〇〇〇六");
        assert_eq!(DecimalFullWidth.format(u32::MAX), "４２９４９６７２９５");
        assert_eq!([ChineseCounting.format(0), KoreanCounting.format(0), KoreanDigital.format(0), KoreanLegal.format(0)], ["零", "〇", "영", "0"]);
        assert_eq!([KoreanLegal.format(42), KoreanLegal.format(94), KoreanLegal.format(100)], ["마흔둘", "아흔넷", "100"]);
    }

    #[test]
    fn finite_sequences_use_ordinary_decimal_when_exhausted() {
        let cases: [(crate::section::NumFormat, u32, &str); 14] = [
            (IdeographTraditional, 10, "癸"),
            (IdeographZodiac, 12, "亥"),
            (IdeographZodiacTraditional, 60, "癸亥"),
            (DecimalEnclosedCircle, 20, "⑳"),
            (DecimalEnclosedCircleChinese, 10, "⑩"),
            (DecimalEnclosedFullstop, 20, "⒛"),
            (DecimalEnclosedParen, 20, "⒇"),
            (IdeographEnclosedCircle, 10, "㊉"),
            (Aiueo, 46, "ﾝ"),
            (AiueoFullWidth, 46, "ン"),
            (Iroha, 47, "ｽ"),
            (IrohaFullWidth, 47, "ス"),
            (Ganada, 14, "하"),
            (Chosung, 14, "ㅎ"),
        ];
        for (format, end, final_glyph) in cases {
            assert_eq!(format.format(0), "0");
            assert_eq!(format.format(end), final_glyph);
            assert_eq!(format.format(end + 1), (end + 1).to_string());
            assert_eq!(format.format(u32::MAX), "4294967295");
        }
    }

    #[test]
    fn kana_width_preserves_historical_letters_without_narrow_forms() {
        assert_eq!(Aiueo.format(5), "ｵ");
        assert_eq!(AiueoFullWidth.format(5), "オ");
        assert_eq!(Iroha.format(25), "ヰ");
        assert_eq!(IrohaFullWidth.format(25), "ヰ");
        assert_eq!(Iroha.format(43), "ヱ");
        assert_eq!(IrohaFullWidth.format(43), "ヱ");
    }
}
