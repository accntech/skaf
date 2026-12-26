use super::*;

fn split(tag: &str, text: &str) -> String {
    hyphenate_word_in(text, &Limits::default(), ProofLang::from_tag(Some(tag)))
}

#[test]
fn boundary_patterns_raise_priorities_and_even_scores_suppress_breaks() {
    let patterns = Patterns::parse(
        r"
        % comment ab3c
        \message{ignore {a7b} this}
        \patterns{.a1b .a3bc ab4c abc1d d1e}
        \hyphenation{reg-u-lar compact}
    ",
    );
    assert_eq!(patterns.len(), 5);
    assert_eq!(patterns.exception("compact"), Some([].as_slice()));
    assert_eq!(patterns.exception("regular"), Some([3, 4].as_slice()));
    let word: Vec<_> = "abcde".chars().collect();
    assert_eq!(patterns.values(&word), Some(vec![0, 3, 4, 1, 1, 0]));
    assert_eq!(patterns.points(&word), Some(vec![1, 3, 4]));
    assert!(!patterns.fits(&['π']));
    assert!(patterns.estimated_bytes() >= patterns.len());
}

#[test]
fn exception_encoding_round_trips_accented_words_and_empty_masks() {
    let entries = ["co-op-er-ate", "résu-mé", "re-sume", "quiet", "hy-phen"].map(dict::parse_hyphenated);
    let start = Dictionary::from_entries(entries.into());
    let end = Dictionary::from_bytes(&start.to_bytes()).unwrap();
    assert_eq!(start.iter().collect::<Vec<_>>(), end.iter().collect::<Vec<_>>());
    assert_eq!(end.get("quiet"), Some(0));
    assert_eq!(end.get("missing"), None);
    let plain = Dictionary::from_text("boun·da·ry\nsa·ti·re\n# a comment\n".as_bytes());
    assert_eq!(plain.get("boundary"), Some((1 << 4) | (1 << 6)));
}

#[test]
fn pattern_exceptions_remain_usable_without_alphabet_entries() {
    let exceptions = Patterns::parse(r"\hyphenation{re-print unbroken}");
    assert!(!exceptions.is_empty());
    assert_eq!(exceptions.len(), 0);
    assert_eq!(exceptions.exception("reprint"), Some([2].as_slice()));
    assert_eq!(exceptions.exception("unbroken"), Some([].as_slice()));
}

#[test]
fn regional_german_and_portuguese_share_base_patterns_without_packs() {
    for (base, region, word) in [("de-DE", "de-CH", "Silbentrennung"), ("de-AT", "de-LI", "Strassenbau"), ("pt-BR", "pt-PT", "biblioteca")] {
        assert_eq!(split(base, word), split(region, word));
    }
}

#[test]
fn turkish_rules_and_caps_are_applied_per_run() {
    assert_eq!(split("tr", "Ankara’dan, İstanbul'daki"), "An-ka-ra’dan, İs-tan-bul'da-ki");
    assert_eq!(split("tr", "ANKARA"), "ANKARA");
    assert_eq!(word_breaks_in("Ankara", ProofLang::Tr).1, Source::Rules);
    let limits = Limits { capitalized: false, ..Limits::default() };
    assert_eq!(hyphenate_word_in("«Ankara»—ankara", &limits, ProofLang::Tr), "«Ankara»—an-ka-ra");
}

#[test]
fn cyrillic_rules_keep_signs_and_consonant_groups() {
    assert_eq!(split("bg", "майката и добре"), "май-ка-та и до-бре");
    assert_eq!(split("ru", "подъезд пальто семья"), "подъ-езд паль-то се-мья");
    assert_eq!(split("en", "подъезд пальто"), "подъезд пальто");
}

#[test]
fn indic_limits_preserve_conjuncts_and_original_scalar_indices() {
    for (tag, word, want) in [
        ("gu", "વિદ્યાર્થી", "વિ-દ્યા-ર્થી"),
        ("gu", "પુસ્\u{200d}તક", "પુ-સ્\u{200d}તક"),
        ("gu", "અમદાવાદ", "અમ-દા-વાદ"),
        ("hi", "«विद्यार्थी»", "«वि-द्या-र्थी»"),
        ("mr-IN", "महाराष्ट्र", "महा-रा-ष्ट्र"),
        ("bn-IN", "বিদ্যাল\u{09af}\u{09bc}", "বি-দ্যা-ল\u{09af}\u{09bc}"),
        ("as", "অসমী\u{09af}\u{09bc}া", "অস-মী-\u{09af}\u{09bc}া"),
        ("pa", "ਗੁਰਮੁਖੀ", "ਗੁ-ਰ-ਮੁ-ਖੀ"),
        ("or", "ବିଦ୍ୟାଳୟ", "ବି-ଦ୍ୟା-ଳୟ"),
        ("ta-IN", "தமிழ்நாடு", "தமிழ்-நா-டு"),
        ("te", "తెలుగు", "తె-లు-గు"),
        ("kn", "ಕನ್ನಡಿಗ", "ಕನ್ನ-ಡಿಗ"),
        ("ml", "മലയാളം", "മല-യാ-ളം"),
    ] {
        assert_eq!(split(tag, word), want, "{tag} {word}");
    }
}

#[test]
fn canonical_composition_maps_breaks_back_without_editing_input() {
    let (folded, mapping) = normalized(&['s', 'a', '\u{0301}', 't']);
    assert_eq!(folded, ['s', 'á', 't']);
    assert_eq!(mapping, Some(vec![Some(0), Some(1), Some(3)]));
}

#[test]
fn vietnamese_character_markers_cover_both_spellings() {
    assert!(vi::looks_vietnamese("Tôi đã hiểu tiếng Việt"));
    assert!(vi::is_vietnamese_word("Vie\u{0323}\u{0302}t"));
    assert!(!vi::looks_vietnamese("That is a person named Luận."));
    assert!(!vi::is_vietnamese_word("tête"));
}

#[test]
fn long_rule_runs_and_limits_still_allow_sorted_breaks() {
    let word = "ankara".repeat(10_000);
    let breaks = hyphen_points_in(&word, &Limits::default(), ProofLang::Tr);
    assert!(breaks.len() > 10_000);
    assert!(breaks.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn polish_transition_keeps_rz_and_separates_doubled_consonants() {
    for (word, expected) in [("morze", 2), ("parku", 3), ("panna", 3)] {
        let letters: Vec<_> = word.chars().collect();
        assert_eq!(super::rules::polish(&letters), [expected]);
    }
}
