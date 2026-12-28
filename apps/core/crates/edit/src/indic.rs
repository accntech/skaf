//! Convert legacy visual-order Indic runs at the PDF boundary. Cluster slices stay in UTF-8.
pub fn is_indic_consonant(c: char) -> bool {
    let n = c as u32;
    ((0x0900..0x0d80).contains(&n) && (0x15..=0x39).contains(&(n % 128)))
        || matches!(n,0x958..=0x95f|0x978..=0x97f|0x9dc..=0x9df|0xa59..=0xa5e|0xb5c..=0xb5f|0xc58..=0xc5a|0xcde|0xd3a)
}
pub fn is_indic_nukta(c: char) -> bool {
    let n = c as u32;
    (0x900..0xb80).contains(&n) && n % 128 == 0x3c
}
pub fn is_indic_virama(c: char) -> bool {
    let n = c as u32;
    (0x900..0xd80).contains(&n) && n % 128 == 0x4d
}
pub fn is_indic_pre_base_vowel(c: char) -> bool {
    matches!(c as u32,0x93f|0x9bf|0x9c7..=0x9c8|0xa3f|0xabf|0xb3f|0xbc6..=0xbc8|0xd46..=0xd48)
}
fn vowel(s: &str) -> usize {
    let mut chars = s.chars();
    if !chars.next().is_some_and(is_indic_pre_base_vowel) {
        return 0;
    }
    while let Some(c) = chars.as_str().chars().next() {
        let n = c as u32;
        if !(0x900..0xb80).contains(&n) || !(1..=3).contains(&(n % 128)) {
            break;
        }
        chars.next();
    }
    s.len() - chars.as_str().len()
}
fn consonants(input: &str) -> usize {
    let mut tail = input;
    while let Some(next) = tail.strip_prefix(is_indic_consonant) {
        tail = next.strip_prefix(is_indic_nukta).unwrap_or(next);
        let Some(join) = tail.strip_prefix(is_indic_virama) else { break };
        tail = join.strip_prefix(['\u{200c}', '\u{200d}']).unwrap_or(join);
    }
    input.len() - tail.len()
}
fn exchange(mut text: &str, first: fn(&str) -> usize, second: fn(&str) -> usize) -> String {
    let mut result = String::with_capacity(text.len());
    while let Some(c) = text.chars().next() {
        let n = first(text);
        if n == 0 {
            result.push(c);
            text = &text[c.len_utf8()..];
            continue;
        }
        let (left, rest) = text.split_at(n);
        let (right, next) = rest.split_at(second(rest));
        result.push_str(right);
        result.push_str(left);
        text = next
    }
    result
}
pub fn to_visual(text: &str) -> String {
    exchange(text, consonants, vowel)
}
pub fn to_logical(text: &str) -> String {
    exchange(text, vowel, consonants)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_words_roundtrip() {
        // किताब (kitab): k + i + t + aa + b
        let visual = "\u{093F}\u{0915}\u{0924}\u{093E}\u{092C}";
        let logical = "\u{0915}\u{093F}\u{0924}\u{093E}\u{092C}";
        assert_eq!(to_logical(visual), logical);
        assert_eq!(to_visual(logical), visual);

        // दिन (din): d + i + n
        let visual_din = "\u{093F}\u{0926}\u{0928}";
        let logical_din = "\u{0926}\u{093F}\u{0928}";
        assert_eq!(to_logical(visual_din), logical_din);
        assert_eq!(to_visual(logical_din), visual_din);
    }

    #[test]
    fn decomposed_nukta_with_pre_base_vowel() {
        // Decomposed ड़ि: DDA (U+0921) + NUKTA (U+093C) + Short I (U+093F)
        let logical = "\u{0921}\u{093C}\u{093F}";
        let visual = "\u{093F}\u{0921}\u{093C}";
        assert_eq!(to_logical(visual), logical);
        assert_eq!(to_visual(logical), visual);

        // Decomposed ढ़ि: DDHA (U+0922) + NUKTA (U+093C) + Short I (U+093F)
        let logical_ddhi = "\u{0922}\u{093C}\u{093F}";
        let visual_ddhi = "\u{093F}\u{0922}\u{093C}";
        assert_eq!(to_logical(visual_ddhi), logical_ddhi);
        assert_eq!(to_visual(logical_ddhi), visual_ddhi);
    }

    #[test]
    fn precomposed_nukta_with_pre_base_vowel() {
        // Precomposed ड़ि (U+095C + U+093F)
        let logical = "\u{095C}\u{093F}";
        let visual = "\u{093F}\u{095C}";
        assert_eq!(to_logical(visual), logical);
        assert_eq!(to_visual(logical), visual);
    }

    #[test]
    fn full_words_with_nukta_and_pre_base_vowel() {
        // बढ़िया (badhiya): ba + ddha + nukta + short_i + ya + aa
        let logical = "\u{092C}\u{0922}\u{093C}\u{093F}\u{092F}\u{093E}";
        let visual = "\u{092C}\u{093F}\u{0922}\u{093C}\u{092F}\u{093E}";
        assert_eq!(to_logical(visual), logical);
        assert_eq!(to_visual(logical), visual);

        // खिड़की (khirki): kha + short_i + dda + nukta + ka + long_ii
        let logical_khirki = "\u{0916}\u{093F}\u{0921}\u{093C}\u{0915}\u{0940}";
        let visual_khirki = "\u{093F}\u{0916}\u{0921}\u{093C}\u{0915}\u{0940}";
        assert_eq!(to_logical(visual_khirki), logical_khirki);
        assert_eq!(to_visual(logical_khirki), visual_khirki);
    }

    #[test]
    fn complex_conjuncts_with_pre_base_vowel() {
        // स्थिति (sthiti): sa + virama + tha + short_i + ta + short_i
        let logical = "\u{0938}\u{094D}\u{0925}\u{093F}\u{0924}\u{093F}";
        let visual = "\u{093F}\u{0938}\u{094D}\u{0925}\u{093F}\u{0924}";
        assert_eq!(to_logical(visual), logical);
        assert_eq!(to_visual(logical), visual);
    }

    #[test]
    fn other_indic_scripts_pre_base_vowels() {
        // Bengali কি (ki): KA (U+0995) + I (U+09BF)
        let b_logical = "\u{0995}\u{09BF}";
        let b_visual = "\u{09BF}\u{0995}";
        assert_eq!(to_logical(b_visual), b_logical);
        assert_eq!(to_visual(b_logical), b_visual);

        // Gurmukhi ਕਿ (ki): KA (U+0A15) + I (U+0A3F)
        let g_logical = "\u{0A15}\u{0A3F}";
        let g_visual = "\u{0A3F}\u{0A15}";
        assert_eq!(to_logical(g_visual), g_logical);
        assert_eq!(to_visual(g_logical), g_visual);
    }

    #[test]
    fn non_indic_text_is_untouched() {
        for s in ["", "Hello world!", "PDF 123", "日本語テキスト", "123.45"] {
            assert_eq!(to_logical(s), s);
            assert_eq!(to_visual(s), s);
        }
    }
}
