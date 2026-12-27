//! Generate nearby spellings with bounded search and deterministic ranking.
use super::{BTreeSet, Lexicon, ProofLang, en_variants, english, get, normalized};
fn restore_case(input: &str, mut suggestion: String) -> String {
    if input.chars().all(|c| !c.is_lowercase()) {
        return suggestion.to_uppercase();
    }
    if input.starts_with(char::is_uppercase)
        && let Some(ch) = suggestion.chars().next()
    {
        suggestion.replace_range(..ch.len_utf8(), &ch.to_uppercase().to_string());
    }
    suggestion
}
fn common(input: &str) -> Option<&'static str> {
    Some(match input {
        "helo" | "helllo" => "hello",
        "wrold" | "worldd" | "wrld" => "world",
        "teh" | "hte" => "the",
        "adn" => "and",
        "recieve" => "receive",
        "definately" => "definitely",
        "beautifull" => "beautiful",
        "seperate" => "separate",
        "occured" => "occurred",
        "mispelled" | "misspeled" => "misspelled",
        "mispelling" => "misspelling",
        "wierd" => "weird",
        "becuase" => "because",
        "thier" => "their",
        "untill" => "until",
        "adress" => "address",
        "tommorow" => "tomorrow",
        "alot" => "a lot",
        "publically" => "publicly",
        "documment" => "document",
        "exampel" => "example",
        _ => return None,
    })
}
fn known(dict: Option<&Lexicon>, word: &str, fuel: &mut usize) -> bool {
    dict.map_or_else(|| english::root(word), |d| d.can_suggest(word, fuel))
}

fn has_vowel(word: &str) -> bool {
    word.bytes().any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
}

fn candidate_rank(source_first: Option<char>, lang: ProofLang, score: u8, s: &str) -> (u8, u8, u8) {
    if score <= 3 {
        return (0, score, 0);
    }
    let same_first = u8::from(s.chars().next() != source_first);
    if !lang.is_english() {
        return (1, score, same_first);
    }
    if score == 8 {
        return (3, score, same_first);
    }
    let tier = if english::supplement(s) {
        1
    } else if has_vowel(s) && english::in_core(s) {
        2
    } else if has_vowel(s) {
        3
    } else {
        4
    };
    (tier, same_first, score)
}

pub fn suggest_in(word: &str, max: usize, lang: ProofLang) -> Vec<String> {
    if max == 0 || word.len() > 192 || word.chars().count() > 48 || lang == ProofLang::Other {
        return Vec::new();
    }
    let normalized = normalized(word);
    let source = normalized.to_lowercase();
    if source.is_empty() {
        return Vec::new();
    }
    let source_first = source.chars().next();
    let loaded = get(lang);
    let book = loaded.book.as_deref();
    if book.is_none() && !lang.is_english() {
        return Vec::new();
    }
    let mut scores = BTreeSet::<(u8, u8, u8, String)>::new();
    let push_score = |scores: &mut BTreeSet<(u8, u8, u8, String)>, score: u8, item: String| {
        let (a, b, c) = candidate_rank(source_first, lang, score, &item);
        scores.insert((a, b, c, item));
    };
    if let Some(other) = en_variants::preferred(&source, lang) {
        push_score(&mut scores, 0, other);
    }
    if lang.is_english()
        && let Some(fix) = common(&source)
    {
        push_score(&mut scores, 1, fix.to_owned());
    }
    // The cost of a suggestion search includes all intermediate forms.
    // After the shared budget runs out, direct stem lookups remain available.
    let mut fuel = 262_144;
    let mut alphabet: Vec<_> = ('a'..='z').collect();
    alphabet.extend(source.chars());
    if let Some(dict) = book {
        alphabet.extend(dict.alphabet.iter().take(80));
        for spelling in dict.accent_matches(&source) {
            push_score(&mut scores, 2, spelling.to_owned());
        }
        for (old, new) in dict.replacements.iter().take(1024) {
            if !old.is_empty() && source.contains(old) {
                let option = source.replacen(old, new, 1);
                if !option.trim().is_empty() && option.split_whitespace().all(|piece| dict.can_suggest(piece, &mut fuel)) {
                    push_score(&mut scores, 3, option);
                }
            }
        }
    }
    alphabet.sort_unstable();
    alphabet.dedup();
    let mut candidate = String::with_capacity(source.len() + 4);
    let mut budget = if book.is_some() { 1400 } else { 3600 };
    let mut visit = |score: u8, s: &str| {
        if budget == 0 || s == source || s.is_empty() {
            return;
        }
        budget -= 1;
        if known(book, s, &mut fuel) {
            push_score(&mut scores, score, s.to_owned());
        }
    };
    for (idx, ch) in source.char_indices() {
        let a = &source[..idx];
        let b = &source[idx + ch.len_utf8()..];
        candidate.clear();
        candidate.push_str(a);
        candidate.push_str(b);
        visit(5, &candidate);
        if let Some(next) = b.chars().next() {
            candidate.clear();
            candidate.push_str(a);
            candidate.push(next);
            candidate.push(ch);
            candidate.push_str(&b[next.len_utf8()..]);
            visit(4, &candidate);
        }
    }
    for (idx, ch) in source.char_indices().chain(std::iter::once((source.len(), '\0'))) {
        let (a, b) = source.split_at(idx);
        for &value in &alphabet {
            candidate.clear();
            candidate.push_str(a);
            candidate.push(value);
            candidate.push_str(b);
            visit(6, &candidate);
            if !b.is_empty() && value != ch {
                candidate.clear();
                candidate.push_str(a);
                candidate.push(value);
                candidate.push_str(&b[ch.len_utf8()..]);
                visit(7, &candidate);
            }
        }
    }
    for (idx, _) in source.char_indices().skip(1) {
        let (a, b) = source.split_at(idx);
        if lang.is_english() && (a.len() < 3 || b.len() < 3) {
            continue;
        }
        if known(book, a, &mut fuel) && known(book, b, &mut fuel) {
            push_score(&mut scores, 8, format!("{a} {b}"));
        }
    }
    let mut result = Vec::new();
    for (_, _, _, item) in scores {
        let rendered = if let Some(dict) = book { dict.display(&item) } else { item };
        let rendered = restore_case(&normalized, rendered);
        if rendered != normalized && !result.contains(&rendered) {
            result.push(rendered);
        }
        if result.len() >= max.min(64) {
            break;
        }
    }
    result
}
