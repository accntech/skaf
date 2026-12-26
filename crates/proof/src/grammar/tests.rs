use super::*;

fn ranges(text: &str, language: ProofLang) -> Vec<(&str, String)> {
    check(text, language).into_iter().map(|issue| (&text[issue.start..issue.end], issue.suggestions.into_iter().next().unwrap_or_default())).collect()
}

#[test]
fn formats_keep_their_grammar_and_byte_offsets() {
    let cases = [
        (ProofLang::Pt, "Ele escreveu que que viria.", "que que", "que"),
        (ProofLang::It, "Pane pane, poi un pò di sale.", "Pane pane", "Pane"),
        (ProofLang::Pl, "Pamiętam że przyjedzie.", " że", ", że"),
        (ProofLang::Ru, "Он понял что ошибся.", " что", ", что"),
        (ProofLang::Cs, "To je věta věta.", "věta věta", "věta"),
        (ProofLang::Id, "Kita lihat buku buku baru.", "buku buku", "buku-buku"),
        (ProofLang::Gu, "શાળા શાળા છે.", "શાળા શાળા", "શાળા"),
        (ProofLang::Hi, "यह सच है है।", "है है", "है"),
        (ProofLang::Hr, "Ovo je je početak.", "je je", "je"),
        (ProofLang::Tr, "Bu bir , iki ve üç.", " ,", ","),
        (ProofLang::EsUy, "Llegaste temprano?", "Llegaste temprano?", "¿Llegaste temprano?"),
    ];
    for (lang, text, flagged, replacement) in cases {
        assert!(ranges(text, lang).contains(&(flagged, replacement.to_owned())), "{text}: {:?}", ranges(text, lang));
    }
}

#[test]
fn capitalization_ignores_ellipses_and_respects_list_fragments() {
    assert!(ranges("Someone waited... then left.", ProofLang::En).is_empty());
    let result = check_with_capitalization("read the book. another one is next.", ProofLang::En, false);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].suggestions, ["Another"]);
}

#[test]
fn french_rules_respect_canadian_spacing_and_dialogue() {
    let canadian = ProofLang::from_tag(Some("fr-CA"));
    let european = ProofLang::from_tag(Some("fr-FR"));
    assert!(check("Salut!", canadian).is_empty());
    assert_eq!(ranges("Salut!", european), [("!", "\u{202f}!".to_owned())]);
    assert_eq!(ranges("Voici la amie.", european), [("la amie", "l’amie".to_owned())]);
    assert_eq!(ranges("Elle ne a plus faim.", european), [("ne a", "n’a".to_owned())]);
    assert!(check("— Tu viens\u{202f}? demanda-t-elle.", european).is_empty());
}

#[test]
fn technical_tokens_and_deliberate_repetitions_stay_quiet() {
    assert!(check("देखो ३ : १ और धीरे धीरे चलो।", ProofLang::Hi).is_empty());
    assert!(check("Voir https://exemple.fr/a?b=c après.", ProofLang::from_tag(Some("fr-FR"))).is_empty());
    assert!(check("Ali 5. sınıfta okuyor.", ProofLang::Tr).is_empty());
    assert!(check("Espera... ya voy.", ProofLang::Es).is_empty());
    let long = format!("Alors{}", "?".repeat(200_000));
    assert_eq!(check(&long, ProofLang::from_tag(Some("fr-FR"))).len(), 1);
}

#[test]
fn turkish_paired_conjunctions_and_dotted_capitals() {
    let marks = ranges("Hem kalem, hem kâğıt al. iyi olur.", ProofLang::Tr);
    assert!(marks.contains(&(",", String::new())));
    assert!(marks.contains(&("iyi", "İyi".to_owned())));
}
