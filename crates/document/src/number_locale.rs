//! Localized formats that accompany the document's numbering records.

pub(super) const HEBREW: &str = "אבגדהוזחטיכלמנסעפצקרשת";
pub(super) const DEVANAGARI_CONSONANTS: &str = "कखगघङचछजझञटठडढणतथदधनपफबभमयरलवशषसह";
pub(super) const DEVANAGARI_VOWELS: &str = "अआइईउऊऋएऐओऔ";
pub(super) const THAI_ALPHABET: &str = "กขคงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรฤลฦวศษสหฬอฮ";

/// Consecutive decimal digits in a script, from Unicode's zero scalar.
pub(super) fn digits(value: u32, zero: char) -> String {
    let mut output = String::new();
    output.extend(value.to_string().bytes().filter_map(|ascii| char::from_u32(u32::from(zero) + u32::from(ascii - b'0'))));
    output
}

/// An alphabetic sequence has no zero digit. The first symbol is reused at
/// each carry, so after the final single letter the sequence begins AA, AB.
pub(super) fn alphabetic(value: u32, symbols: &str) -> String {
    if value == 0 {
        return "0".to_owned();
    }
    let base = symbols.chars().count() as u32;
    let mut remaining = value;
    let mut stack = ['\0'; 32];
    let mut left = stack.len();
    while remaining != 0 {
        remaining -= 1;
        let index = (remaining % base) as usize;
        left -= 1;
        stack[left] = symbols.chars().nth(index).unwrap_or('?');
        remaining /= base;
    }
    stack[left..].iter().collect()
}

/// Hebrew additive numerals. Fifteen and sixteen use the traditional
/// spellings with tet, and multiples of a thousand carry a geresh.
pub(super) fn hebrew_number(value: u32) -> String {
    fn under_thousand(mut value: u32, out: &mut String) {
        const HUNDREDS: [char; 4] = ['ק', 'ר', 'ש', 'ת'];
        const TENS: [char; 9] = ['י', 'כ', 'ל', 'מ', 'נ', 'ס', 'ע', 'פ', 'צ'];
        const ONES: [char; 9] = ['א', 'ב', 'ג', 'ד', 'ה', 'ו', 'ז', 'ח', 'ט'];
        while value >= 400 {
            out.push(HUNDREDS[3]);
            value -= 400;
        }
        let hundreds = value / 100;
        if hundreds != 0 {
            out.push(HUNDREDS[hundreds as usize - 1]);
        }
        value %= 100;
        if matches!(value, 15 | 16) {
            out.push_str(if value == 15 { "טו" } else { "טז" });
            return;
        }
        let tens = value / 10;
        if tens != 0 {
            out.push(TENS[tens as usize - 1]);
        }
        if !value.is_multiple_of(10) {
            out.push(ONES[(value % 10) as usize - 1]);
        }
    }

    if !(1..1_000_000).contains(&value) {
        return value.to_string();
    }
    let mut label = String::new();
    if value >= 1000 {
        under_thousand(value / 1000, &mut label);
        label.push('׳');
    }
    under_thousand(value % 1000, &mut label);
    label
}

pub(super) fn rtl_alphabetic(value: u32) -> String {
    let label = alphabetic(value, HEBREW);
    let mut output = String::with_capacity(label.len() + '\u{200f}'.len_utf8());
    output.push('\u{200f}');
    output.push_str(&label);
    output
}

#[path = "number_hindi_data.rs"]
mod hindi;

pub(super) fn hindi_text(value: u32) -> String {
    fn append(out: &mut Vec<&'static str>, n: u32) {
        for (place, label) in [(1_000_000_000, "अरब"), (10_000_000, "करोड़"), (100_000, "लाख"), (1000, "हज़ार"), (100, "सौ")]
        {
            if n >= place {
                append(out, n / place);
                out.push(label);
                if !n.is_multiple_of(place) {
                    append(out, n % place);
                }
                return;
            }
        }
        out.push(hindi::BASE[n as usize]);
    }

    let mut tokens = Vec::new();
    append(&mut tokens, value);
    tokens.join(" ")
}

pub(super) fn thai_text(value: u32) -> String {
    const THAI: [&str; 10] = ["ศูนย์", "หนึ่ง", "สอง", "สาม", "สี่", "ห้า", "หก", "เจ็ด", "แปด", "เก้า"];

    fn append(out: &mut String, n: u32) {
        if n >= 1_000_000 {
            append(out, n / 1_000_000);
            out.push_str("ล้าน");
            if !n.is_multiple_of(1_000_000) {
                append(out, n % 1_000_000);
            }
        } else if n >= 100 {
            for (place, name) in [(100_000, "แสน"), (10_000, "หมื่น"), (1000, "พัน"), (100, "ร้อย")] {
                if n >= place {
                    out.push_str(THAI[(n / place) as usize]);
                    out.push_str(name);
                    if !n.is_multiple_of(place) {
                        append(out, n % place);
                    }
                    break;
                }
            }
        } else if n >= 10 {
            match n / 10 {
                1 => {}
                2 => out.push_str("ยี่"),
                digit => out.push_str(THAI[digit as usize]),
            }
            out.push_str("สิบ");
            match n % 10 {
                0 => {}
                1 => out.push_str("เอ็ด"),
                digit => out.push_str(THAI[digit as usize]),
            }
        } else {
            out.push_str(THAI[n as usize]);
        }
    }

    let mut label = String::new();
    append(&mut label, value);
    label
}

pub(super) fn vietnamese_text(value: u32) -> String {
    const VI: [&str; 10] = ["không", "một", "hai", "ba", "bốn", "năm", "sáu", "bảy", "tám", "chín"];

    fn append(out: &mut Vec<&'static str>, n: u32) {
        for (place, name) in [(1_000_000_000, "tỷ"), (1_000_000, "triệu"), (1000, "nghìn"), (100, "trăm")] {
            if n >= place {
                append(out, n / place);
                out.push(name);
                let rest = n % place;
                if rest == 0 {
                    return;
                }
                if place == 1000 && rest < 100 {
                    out.extend(["không", "trăm"]);
                }
                if rest < 10 {
                    out.push("lẻ");
                }
                append(out, rest);
                return;
            }
        }
        let ones = n % 10;
        match n / 10 {
            0 => out.push(VI[ones as usize]),
            1 => {
                out.push("mười");
                if ones != 0 {
                    out.push(if ones == 5 { "lăm" } else { VI[ones as usize] });
                }
            }
            tens => {
                out.extend([VI[tens as usize], "mươi"]);
                match ones {
                    0 => {}
                    1 => out.push("mốt"),
                    4 => out.push("tư"),
                    5 => out.push("lăm"),
                    other => out.push(VI[other as usize]),
                }
            }
        }
    }

    let mut words = Vec::new();
    append(&mut words, value);
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::NumFormat;

    #[test]
    fn numbering_covers_high_frequency_scripts_and_counting_systems() {
        use NumFormat::*;
        for (format, number, expected) in [
            (Hebrew1, 15, "טו"),
            (Hebrew1, 16, "טז"),
            (Hebrew1, 49, "מט"),
            (Hebrew2, 23, "\u{200f}אא"),
            (Hebrew2, 24, "\u{200f}אב"),
            (HindiVowels, 33, "ह"),
            (HindiVowels, 34, "कक"),
            (HindiVowels, 49, "कत"),
            (HindiConsonants, 3, "इ"),
            (HindiNumbers, 1024, "१०२४"),
            (HindiCounting, 14_205, "चौदह हज़ार दो सौ पाँच"),
            (ThaiLetters, 43, "ฮ"),
            (ThaiLetters, 44, "กก"),
            (ThaiLetters, 49, "กฉ"),
            (ThaiNumbers, 2025, "๒๐๒๕"),
            (ThaiCounting, 21, "ยี่สิบเอ็ด"),
            (VietnameseCounting, 105, "một trăm lẻ năm"),
            (VietnameseCounting, 1021, "một nghìn không trăm hai mươi mốt"),
            (BahtText, 39, "39"),
            (DollarText, 40, "40"),
        ] {
            assert_eq!(format.format(number), expected, "{format:?} at {number}");
        }
    }
}
