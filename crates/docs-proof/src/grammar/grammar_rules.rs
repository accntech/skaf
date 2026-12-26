use super::lex::{Word, inline_space, lower};
use super::{Language, Report, french};

pub(super) fn intentional_repeat(language: Language, word: &str) -> bool {
    match language {
        Language::English => matches!(word, "had" | "that" | "bye" | "ha" | "no"),
        Language::Polish => matches!(word, "tak" | "nie" | "no" | "to" | "ha" | "ach" | "oj" | "bardzo" | "puk" | "hop"),
        Language::Portuguese => {
            matches!(word, "sim" | "não" | "ora" | "vai" | "bem" | "muito" | "lá" | "cá" | "devagar" | "ah" | "oh" | "ui" | "tchau" | "oi")
        }
        Language::Italian => matches!(word, "sì" | "no" | "piano" | "presto" | "molto" | "via" | "dai" | "bene" | "ah" | "oh" | "ciao"),
        Language::Croatian => matches!(word, "da" | "ne" | "ha" | "ajde" | "brzo" | "polako" | "jako" | "malo" | "hop" | "kuc"),
        Language::Turkish => matches!(
            word,
            "adım"
                | "ağır"
                | "açık"
                | "bir"
                | "birer"
                | "bol"
                | "derin"
                | "döne"
                | "güzel"
                | "hızlı"
                | "koşa"
                | "sakin"
                | "sıra"
                | "sık"
                | "teker"
                | "tıkır"
                | "usul"
                | "yavaş"
                | "yer"
                | "zaman"
                | "uzun"
                | "yeni"
                | "doya"
                | "dolu"
                | "renk"
                | "çeşit"
                | "tek"
                | "hafif"
        ),
        Language::Russian => matches!(word, "да" | "нет" | "ну" | "так" | "ха" | "ох" | "ай" | "ой" | "очень" | "еле" | "тихо" | "чуть" | "тук"),
        Language::Czech => matches!(word, "ne" | "ano" | "už" | "to" | "tak" | "jo" | "ha" | "ach"),
        Language::Spanish => matches!(word, "sí" | "no" | "muy" | "ya" | "bueno" | "vale" | "ja" | "ay" | "uy" | "olé"),
        Language::French => matches!(
            word,
            "nous" | "vous" | "si" | "oui" | "non" | "très" | "bien" | "vite" | "bora" | "bye" | "tchin" | "bla" | "ha" | "ah" | "oh" | "eh" | "bon"
        ),
        Language::Hindi => matches!(
            word,
            "धीरे"
                | "बार"
                | "घर"
                | "कभी"
                | "अपने"
                | "छोटे"
                | "बड़े"
                | "लंबे"
                | "रोज़"
                | "जल्दी"
                | "अलग"
                | "साथ"
                | "हाँ"
                | "नहीं"
                | "कहाँ"
                | "जगह"
                | "एक"
        ),
        Language::Gujarati => matches!(word, "હા" | "ના" | "ધીમે" | "સાચે" | "ઘણી" | "રોજ" | "વખત" | "અલગ" | "નાના" | "મોટા"),
        Language::Indonesian => false,
    }
}

pub(super) fn check(report: &mut Report<'_>, previous: Option<Word<'_>>, word: Word<'_>, following: Option<Word<'_>>) {
    if word.opaque || word.raw.len() > 512 {
        return;
    }
    if report.profile == Language::Italian {
        italian_word(report, word);
    }
    let Some(before) = previous.filter(|previous| !previous.opaque && previous.raw.len() <= 512) else { return };
    let gap = &report.text[before.end..word.start];
    if report.profile == Language::Turkish {
        turkish_comma(report, before, word, gap);
    }
    if !inline_space(gap) {
        return;
    }

    match report.profile {
        Language::English => english_article(report, before, word),
        Language::Italian => italian_pair(report, before, word),
        Language::French => french::elision(report, before, word),
        Language::Polish | Language::Russian => {
            clause_comma(report, before, word, following);
            if report.profile == Language::Polish {
                polish_preposition(report, before, word);
            }
        }
        _ => {}
    }
}

fn english_article(report: &mut Report<'_>, article: Word<'_>, word: Word<'_>) {
    let a = article.raw.eq_ignore_ascii_case("a");
    let an = article.raw.eq_ignore_ascii_case("an");
    if (!a && !an) || !word.raw.chars().next().is_some_and(char::is_alphabetic) {
        return;
    }
    let vowel = vowel_sound(word.raw);
    if a == vowel {
        let fix = match (vowel, article.starts_uppercase()) {
            (true, false) => "an",
            (true, true) => "An",
            (false, false) => "a",
            (false, true) => "A",
        };
        let message = if vowel { "Use \"an\" before a vowel sound" } else { "Use \"a\" before a consonant sound" };
        report.replace(article.start..article.end, message, fix);
    }
}

fn vowel_sound(raw: &str) -> bool {
    if (raw.len() <= 5 && raw.bytes().all(|b| b.is_ascii_uppercase())) || (raw.len() == 1 && raw.is_ascii()) {
        return raw.chars().next().is_some_and(|ch| "AEFHILMNORSX".contains(ch.to_ascii_uppercase()));
    }
    let word = lower(raw, Language::English);
    if ["hour", "honest", "honor", "honour", "heir"].into_iter().any(|prefix| word.starts_with(prefix)) {
        return true;
    }
    if ["univ", "union", "unit", "unique", "unif", "use", "usual", "util", "euro", "ewe", "one", "once"]
        .into_iter()
        .any(|prefix| word.starts_with(prefix))
    {
        return false;
    }
    word.starts_with(['a', 'e', 'i', 'o', 'u', 'à', 'é', 'è', 'î', 'ô', 'ù'])
}

fn clause_comma(report: &mut Report<'_>, previous: Word<'_>, word: Word<'_>, next: Option<Word<'_>>) {
    let lang = report.profile;
    let current = lower(word.raw, lang);
    let before = lower(previous.raw, lang);
    let next = next.filter(|next| inline_space(&report.text[word.end..next.start]));
    let keep = match lang {
        Language::Polish => {
            let opens = matches!(current.as_ref(), "że" | "iż" | "ponieważ" | "gdyż" | "aby" | "żeby" | "jeśli" | "jeżeli" | "gdyby" | "lecz" | "bo")
                || current.starts_with("któr");
            let attached = matches!(
                before.as_ref(),
                "i" | "lub"
                    | "ani"
                    | "oraz"
                    | "albo"
                    | "a"
                    | "chyba"
                    | "mimo"
                    | "pomimo"
                    | "tylko"
                    | "tak"
                    | "dlatego"
                    | "jak"
                    | "że"
                    | "nawet"
                    | "zanim"
                    | "w"
                    | "we"
                    | "na"
                    | "przez"
                    | "od"
                    | "do"
                    | "za"
                    | "po"
                    | "przed"
                    | "pod"
                    | "nad"
                    | "przy"
                    | "o"
                    | "z"
                    | "ze"
                    | "dla"
            ) || (current.starts_with("któr") && matches!(before.as_ref(), "to" | "wiadomo" | "byle"));
            opens && !attached
        }
        Language::Russian => {
            let compound = matches!(current.as_ref(), "потому" | "оттого") && next.is_some_and(|word| word.raw == "что");
            let relative = current.starts_with("котор") && current != "который-то";
            let opens = matches!(current.as_ref(), "что" | "чтобы" | "поскольку" | "если" | "хотя") || relative || compound;
            let attached = matches!(
                before.as_ref(),
                "и" | "или"
                    | "а"
                    | "но"
                    | "даже"
                    | "только"
                    | "лишь"
                    | "так"
                    | "потому"
                    | "оттого"
                    | "того"
                    | "тем"
                    | "то"
                    | "будто"
                    | "время"
                    | "условии"
                    | "более"
                    | "не"
                    | "в"
                    | "во"
                    | "на"
                    | "через"
                    | "у"
                    | "за"
                    | "под"
                    | "над"
                    | "об"
                    | "о"
                    | "с"
                    | "со"
                    | "при"
                    | "для"
                    | "к"
                    | "по"
                    | "без"
            ) || (current == "хотя" && next.is_some_and(|next| next.raw == "бы"));
            opens && !attached
        }
        _ => false,
    };
    if keep {
        let label = match lang {
            Language::Polish => format!("Brak przecinka przed „{}”", word.raw),
            _ => format!("Возможно, пропущена запятая перед «{}»", word.raw),
        };
        report.replace(previous.end..word.end, label, format!(", {}", word.raw));
    }
}

fn polish_preposition(report: &mut Report<'_>, before: Word<'_>, word: Word<'_>) {
    let prep = lower(before.raw, Language::Polish);
    if !matches!(prep.as_ref(), "w" | "z") {
        return;
    }
    let folded = lower(word.raw, Language::Polish);
    let mut chars = folded.chars().peekable();
    let Some(first) = chars.next() else { return };
    if (first, chars.peek().copied()) == ('s', Some('z')) || (first, chars.peek().copied()) == ('r', Some('z')) {
        chars.next();
    }
    let initial = match prep.as_ref() {
        "w" => matches!(first, 'w' | 'f'),
        _ => matches!(first, 's' | 'ś' | 'z' | 'ź' | 'ż'),
    };
    let consonant = chars.next().is_some_and(|ch| ch.is_alphabetic() && !"aąeęioóuy".contains(ch));
    if (initial && consonant) || (prep == "z" && folded == "mną") {
        let fix = format!("{}e", before.raw);
        report.replace(before.start..before.end, format!("Użyj „{fix}” przed „{}”", word.raw), fix);
    }
}

fn turkish_comma(report: &mut Report<'_>, left: Word<'_>, right: Word<'_>, gap: &str) {
    let Some(comma) = gap.find(',') else { return };
    if gap[comma + 1..].chars().any(|ch| !ch.is_whitespace()) || gap[..comma].chars().any(|ch| !ch.is_whitespace()) {
        return;
    }
    let coordinates = |raw: &str, earlier: usize, later: usize| {
        if raw.len() > 16 {
            return false;
        }
        let word = lower(raw, Language::Turkish);
        if matches!(word.as_ref(), "ve" | "veya" | "yahut" | "ile" | "de" | "da") {
            return true;
        }
        if matches!(word.as_ref(), "hem" | "ne" | "ister" | "gerek") {
            let prefix = &report.text[report.text.ceil_char_boundary(earlier.saturating_sub(256))..earlier];
            let suffix = &report.text[later..report.text.floor_char_boundary(later.saturating_add(256).min(report.text.len()))];
            let same = |part: &str| lower(part, Language::Turkish) == word;
            return prefix
                .rsplit(['.', '?', '!', ';'])
                .next()
                .is_some_and(|line| line.rsplit(|ch: char| !ch.is_alphabetic()).filter(|word| !word.is_empty()).take(8).any(same))
                || suffix
                    .split(['.', '?', '!', ';'])
                    .next()
                    .is_some_and(|line| line.split(|ch: char| !ch.is_alphabetic()).filter(|word| !word.is_empty()).take(8).any(same));
        }
        false
    };
    if coordinates(right.raw, right.start, right.end) || coordinates(left.raw, left.start, left.end) {
        report.replace(left.end + comma..left.end + comma + 1, "Bağlaçla birlikte gereksiz virgül", "");
    }
}

fn italian_word(report: &mut Report<'_>, word: Word<'_>) {
    let norm = lower(word.raw, Language::Italian);
    if let Some((part, ending)) = norm.split_once(['\'', '’']) {
        if part == "qual" && matches!(ending, "è" | "era") {
            let fix = word.raw.replace(['\'', '’'], " ");
            report.replace(word.start..word.end, "Scrivi “qual è” senza apostrofo", fix);
        } else if article(part) && ending.chars().next().is_some_and(italian_vowel) && italian_masculine(ending) {
            let fix = word.raw.replace(['\'', '’'], " ");
            report.replace(word.start..word.end, "L’articolo maschile non richiede l’apostrofo", fix);
        }
    }
    if word.raw == "E"
        && let Some(mark @ ('\'' | '’')) = report.text[word.end..].chars().next()
        && !report.text[..word.start].ends_with(['\'', '’', '"', '“', '«'])
    {
        report.replace(word.start..word.end + mark.len_utf8(), "Usa “È” per il verbo essere", "È");
    }
}

fn italian_pair(report: &mut Report<'_>, before: Word<'_>, word: Word<'_>) {
    let left = lower(before.raw, Language::Italian);
    let right = lower(word.raw, Language::Italian);
    if left == "un" && matches!(word.raw, "po" | "pò") && !report.text[word.end..].starts_with(['\'', '’']) {
        report.replace(word.start..word.end, "“Po’” si scrive con l’apostrofo", "po’");
    } else if article(&left) && !word.starts_uppercase() && right.chars().next().is_some_and(italian_vowel) && italian_feminine(&right) {
        report.replace(before.start..word.end, "L’articolo femminile richiede l’apostrofo", format!("{}’{}", before.raw, word.raw));
    }
}

fn article(word: &str) -> bool {
    matches!(word, "un" | "nessun" | "ciascun" | "qualcun" | "alcun")
}

fn italian_vowel(ch: char) -> bool {
    "aeiouàèéìòóùh".contains(ch)
}

fn italian_masculine(word: &str) -> bool {
    word.ends_with('o') && !matches!(word, "auto" | "eco")
}

fn italian_feminine(word: &str) -> bool {
    if matches!(word, "auto" | "eco") {
        return true;
    }
    word.len() >= 3
        && word.ends_with('a')
        && !["ista", "ita", "ota", "cida", "ema", "oma", "eta"].into_iter().any(|ending| word.ends_with(ending))
        && !matches!(word, "atleta" | "acrobata" | "astronauta" | "autista" | "una" | "era")
}
