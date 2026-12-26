use super::lex::{Word, chunks, inline_space, lower};
use super::{Language, ProofLang, Report, punctuation};

const NBSP: char = '\u{a0}';
const NARROW_NBSP: char = '\u{202f}';

pub(super) fn typography(report: &mut Report<'_>) {
    let quebec = matches!(report.lang, ProofLang::Pack(locale) if locale.as_str().eq_ignore_ascii_case("fr-ca"));
    for chunk in chunks(report.text) {
        if chunk.opaque || punctuation::is_face(chunk.raw) {
            continue;
        }
        let mut previous = report.text[..chunk.start].chars().next_back();
        let mut chars = chunk.raw.char_indices().peekable();
        while let Some((offset, ch)) = chars.next() {
            let at = chunk.start + offset;
            let next = chars.peek().map(|&(_, ch)| ch);
            let separated = previous.is_none_or(char::is_whitespace);
            if ch == '«' && next.is_some_and(|c| c != '»') {
                report.replace(at..at + ch.len_utf8(), "Espace insécable après le guillemet ouvrant", format!("«{NBSP}"));
            } else if ch == '»' && !separated && previous != Some('«') {
                report.replace(at..at + ch.len_utf8(), "Espace insécable avant le guillemet fermant", format!("{NBSP}»"));
            } else if !separated && !previous.is_some_and(|c| matches!(c, ';' | ':' | '!' | '?' | '«')) {
                let requested = match ch {
                    ':' if next.is_none_or(|c| !c.is_alphanumeric()) => Some((NBSP, "Espace insécable avant les deux-points")),
                    ';' if !quebec && next.is_none_or(|c| !c.is_alphanumeric()) => {
                        Some((NARROW_NBSP, "Espace fine insécable avant le point-virgule"))
                    }
                    '!' | '?' if !quebec => Some((NARROW_NBSP, "Espace fine insécable avant ce signe")),
                    _ => None,
                };
                if let Some((space, note)) = requested {
                    report.replace(at..at + ch.len_utf8(), note, format!("{space}{ch}"));
                }
            }
            previous = Some(ch);
        }
    }
    straight_quotes(report);
}

fn straight_quotes(report: &mut Report<'_>) {
    let text = report.text;
    let mut start = None;
    for chunk in chunks(text) {
        if chunk.opaque {
            continue;
        }
        for (i, _) in chunk.raw.match_indices('"') {
            let at = chunk.start + i;
            if let Some(open) = start.take() {
                let phrase = text[open + 1..at].trim();
                if phrase.len() <= 4096 && phrase.chars().any(char::is_alphabetic) && !phrase.contains(['\r', '\n']) {
                    report.replace(open..at + 1, "Utiliser les guillemets français", format!("«{NBSP}{phrase}{NBSP}»"));
                }
            } else if !text[..at].chars().next_back().is_some_and(char::is_numeric) {
                start = Some(at);
            }
        }
    }
}

pub(super) fn elision(report: &mut Report<'_>, left: Word<'_>, right: Word<'_>) {
    if right.starts_uppercase() || !inline_space(&report.text[left.end..right.start]) {
        return;
    }
    let source = lower(left.raw, Language::French);
    let elide = match source.as_ref() {
        "de" => "d",
        "le" | "la" => "l",
        "je" => "j",
        "ne" => "n",
        "me" => "m",
        "te" => "t",
        "se" => "s",
        "que" => "qu",
        _ => return,
    };
    let word = lower(right.raw, Language::French);
    let valid_single = (word == "y" && matches!(source.as_ref(), "je" | "ne" | "me" | "te" | "se"))
        || (word == "a" && matches!(source.as_ref(), "ne" | "me" | "te" | "se" | "que"));
    if matches!(word.as_ref(), "oui" | "onze" | "onzième" | "une" | "ouate" | "ouistiti") || (word.chars().nth(1).is_none() && !valid_single) {
        return;
    }
    let needs = word == "y"
        || word.starts_with(|ch: char| "aàâäæeéèêëiîïoôöœuùûü".contains(ch))
        || [
            "homme",
            "humain",
            "habit",
            "hôtel",
            "hiver",
            "histoire",
            "heure",
            "hérit",
            "honneur",
            "hôpital",
            "humeur",
            "humide",
            "horizon",
            "homolog",
            "hormone",
            "héroïne",
        ]
        .into_iter()
        .any(|known| word.starts_with(known));
    if needs {
        let short = if left.starts_uppercase() { format!("{}{}", elide[..1].to_ascii_uppercase(), &elide[1..]) } else { elide.to_owned() };
        report.replace(left.start..right.end, "Élision devant une voyelle ou un h muet", format!("{short}’{}", right.raw));
    }
}
