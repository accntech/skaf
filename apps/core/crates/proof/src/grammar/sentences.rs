use super::lex::{Word, lower};
use super::{Language, Report};

pub(super) struct State {
    capital_first: bool,
    dialogue: bool,
}

impl State {
    pub(super) fn new(text: &str, language: Language, capital_first: bool) -> Self {
        let prefix = text.trim_start();
        let dialogue = prefix.starts_with(['—', '–']);
        // French headlines and fragments may start in lower case. A comma at
        // the end of a Portuguese fragment likewise does not make a sentence.
        let capital_first =
            capital_first && language != Language::French && !(language == Language::Portuguese && text.trim_end().ends_with([',', ';', ':']));
        Self { capital_first, dialogue }
    }

    pub(super) fn check(&mut self, report: &mut Report<'_>, previous: Option<Word<'_>>, word: Word<'_>) {
        if report.messages.capitals.is_empty() || word.opaque || word.raw.len() > 512 || !word.raw.chars().next().is_some_and(char::is_lowercase) {
            return;
        }
        let start = match previous {
            None => self.capital_first,
            Some(prev) if !prev.opaque => self.between(report.text, report.profile, prev, word),
            _ => false,
        };
        if start {
            report.replace(word.start..word.end, report.messages.capitals, word.cap(report.profile));
        }
    }

    fn between(&self, text: &str, language: Language, before: Word<'_>, after: Word<'_>) -> bool {
        let gap = &text[before.end..after.start];
        let mut terminal = None;
        let mut period_count = 0;
        for (at, ch) in gap.char_indices() {
            match ch {
                '.' => {
                    period_count += 1;
                    terminal = Some((at, ch));
                }
                '!' | '?' => terminal = Some((at, ch)),
                ch if ch.is_whitespace() || ch.is_control() || is_quote(ch) || matches!(ch, '(' | ')' | '[' | ']' | '—' | '–') => {}
                _ => return false,
            }
        }

        let Some((at, mark)) = terminal else { return false };
        let tail = &gap[at + mark.len_utf8()..];
        if !tail.chars().any(char::is_whitespace) {
            return false;
        }
        if mark == '.' {
            if period_count > 1 || ends_in_abbreviation(before.raw, language) {
                return false;
            }
        } else {
            let closed = closing_quote(tail);
            if matches!(language, Language::French | Language::Portuguese) && (closed || tail.contains(['—', '–'])) {
                return false;
            }
            if language == Language::French && (self.dialogue || french_speech(before.raw, after.raw)) {
                return false;
            }
            if matches!(language, Language::Polish | Language::Russian | Language::Croatian) && (closed && self.dialogue || tail.contains(['—', '–']))
            {
                return false;
            }
        }
        true
    }
}

fn is_quote(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '«' | '»' | '“' | '”' | '„' | '‘' | '’' | '‚' | '‹' | '›')
}

fn closing_quote(tail: &str) -> bool {
    let first = tail.trim_start_matches(char::is_control).chars().next();
    matches!(first, Some('"' | '\'' | '”' | '’' | '»' | '›'))
        || tail.trim_start_matches(|ch: char| ch.is_whitespace() || ch.is_control()).starts_with(['»', '”', '›'])
}

pub(super) fn ends_in_abbreviation(word: &str, language: Language) -> bool {
    if word.is_empty() || word.chars().all(char::is_numeric) || word.chars().nth(1).is_none() {
        return true;
    }
    if word.len() <= 8 && word.chars().all(|ch| matches!(ch, 'I' | 'V' | 'X' | 'L' | 'C' | 'D' | 'M')) {
        return true;
    }
    if word.len() > 24 {
        return false;
    }
    let word = lower(word, language);
    match language {
        Language::English => matches!(
            word.as_ref(),
            "mr" | "mrs"
                | "ms"
                | "dr"
                | "prof"
                | "jr"
                | "sr"
                | "st"
                | "vs"
                | "etc"
                | "fig"
                | "no"
                | "dept"
                | "rev"
                | "hon"
                | "al"
                | "approx"
                | "misc"
        ),
        Language::French => {
            matches!(word.as_ref(), "etc" | "mme" | "mlle" | "mm" | "mr" | "dr" | "pr" | "cf" | "fig" | "vol" | "env" | "av" | "chap")
        }
        Language::Polish => matches!(
            word.as_ref(),
            "np" | "itd" | "itp" | "tzn" | "tj" | "dr" | "prof" | "ryc" | "rys" | "ul" | "godz" | "por" | "ust" | "pt" | "ok" | "in"
        ),
        Language::Portuguese => {
            matches!(word.as_ref(), "etc" | "dr" | "dra" | "sr" | "sra" | "prof" | "av" | "pág" | "pag" | "séc" | "aprox" | "fig" | "obs")
        }
        Language::Italian => {
            matches!(word.as_ref(), "ecc" | "dott" | "prof" | "sig" | "sigg" | "ing" | "arch" | "art" | "fig" | "pag" | "avv" | "ca")
        }
        Language::Croatian => matches!(word.as_ref(), "npr" | "dr" | "itd" | "tj" | "prof" | "gosp" | "str" | "br" | "čl" | "god"),
        Language::Turkish => matches!(word.as_ref(), "vb" | "vs" | "vd" | "prof" | "doç" | "dr" | "mad" | "yy" | "sn" | "krş" | "bkz" | "örn"),
        Language::Russian => {
            matches!(word.as_ref(), "руб" | "коп" | "тыс" | "млн" | "ул" | "пр" | "им" | "гл" | "стр" | "ред" | "см" | "проф" | "акад" | "рис")
        }
        Language::Spanish => matches!(word.as_ref(), "sr" | "sra" | "srta" | "dr" | "dra" | "prof" | "av" | "pág" | "etc" | "núm" | "fig"),
        _ => false,
    }
}

fn french_speech(previous: &str, next: &str) -> bool {
    if previous.len() <= 16 {
        let previous = lower(previous, Language::French);
        if matches!(previous.as_ref(), "ah" | "oh" | "eh" | "zut" | "hélas" | "ô" | "chut" | "bravo") {
            return true;
        }
    }
    if next.len() <= 32 {
        let (verb, pronoun) = next.rsplit_once('-').unwrap_or((next, ""));
        let verb = verb.trim_end_matches("-t");
        if matches!(pronoun, "je" | "tu" | "il" | "elle" | "on" | "nous" | "vous" | "ils" | "elles") {
            return true;
        }
        return matches!(
            verb,
            "dit"
                | "disait"
                | "demanda"
                | "répondit"
                | "cria"
                | "murmura"
                | "reprit"
                | "reprend"
                | "ajouta"
                | "soupira"
                | "souffla"
                | "s'écria"
                | "s’écria"
        );
    }
    false
}
