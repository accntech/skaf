//! Rule-based grammar and typography checks over UTF-8 document paragraphs.
//!
//! Punctuation and word rules share byte-accurate lexical boundaries. They emit
//! replacements against the original paragraph without normalizing its offsets.

use std::ops::Range;

use crate::{Issue, IssueKind, ProofLang};

mod french;
mod grammar_rules;
mod lex;
mod punctuation;
mod sentences;
mod spanish;

use lex::{Word, words};

const MAX_ISSUES: usize = 16_384;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    English,
    Polish,
    Portuguese,
    Italian,
    Croatian,
    Turkish,
    Russian,
    Czech,
    Indonesian,
    Spanish,
    French,
    Hindi,
    Gujarati,
}

struct Messages {
    repeat: &'static str,
    quote: (&'static str, &'static str),
    spaces: &'static str,
    punctuation: &'static str,
    capitals: &'static str,
    doubled: &'static str,
}

impl Language {
    fn for_grammar(lang: ProofLang) -> Option<Self> {
        if lang.is_english() {
            return Some(Self::English);
        }
        if lang.is_spanish() {
            return Some(Self::Spanish);
        }
        Some(match lang.built_in() {
            ProofLang::Pl => Self::Polish,
            ProofLang::Pt => Self::Portuguese,
            ProofLang::It => Self::Italian,
            ProofLang::Hr => Self::Croatian,
            ProofLang::Tr => Self::Turkish,
            ProofLang::Ru => Self::Russian,
            ProofLang::Cs => Self::Czech,
            ProofLang::Id => Self::Indonesian,
            ProofLang::Pack(locale) if locale.primary() == "fr" => Self::French,
            ProofLang::Hi => Self::Hindi,
            ProofLang::Gu => Self::Gujarati,
            _ => return None,
        })
    }

    fn messages(self) -> Messages {
        let (repeat, quote, spaces, punctuation, capitals, doubled) = match self {
            Self::English => (
                "Repeated word",
                ("\"", "\""),
                "Extra space",
                "Remove the space before the punctuation",
                "Capitalize the first word of a sentence",
                "",
            ),
            Self::Polish => (
                "Powtórzone słowo",
                ("„", "”"),
                "Podwójna spacja",
                "Spacja przed znakiem interpunkcyjnym",
                "Wielka litera na początku zdania",
                "Podwójny znak interpunkcyjny",
            ),
            Self::Portuguese => (
                "Palavra repetida",
                ("\"", "\""),
                "Espaço duplo",
                "Espaço antes da pontuação",
                "Letra maiúscula no início da frase",
                "Pontuação duplicada",
            ),
            Self::Italian => (
                "Parola ripetuta",
                ("\"", "\""),
                "Doppio spazio",
                "Spazio prima della punteggiatura",
                "Maiuscola a inizio frase",
                "Punteggiatura doppia",
            ),
            Self::Croatian => (
                "Ponovljena riječ",
                ("„", "”"),
                "Dvostruki razmak",
                "Razmak ispred interpunkcijskog znaka",
                "Veliko slovo na početku rečenice",
                "Dvostruki interpunkcijski znak",
            ),
            Self::Turkish => (
                "Yinelenen sözcük",
                ("“", "”"),
                "Fazladan boşluk",
                "Noktalama işaretinden önce boşluk bırakılmaz",
                "Cümle büyük harfle başlar",
                "Tekrarlanan noktalama işareti",
            ),
            Self::Russian => (
                "Повтор слова",
                ("«", "»"),
                "Лишний пробел",
                "Пробел перед знаком препинания",
                "Начинайте предложение с прописной буквы",
                "Повтор знака препинания",
            ),
            Self::Czech => ("Opakované slovo", ("„", "“"), "Dvojitá mezera", "Mezera před interpunkcí", "", ""),
            Self::Indonesian => ("Kata berulang", ("“", "”"), "Spasi ganda", "Spasi sebelum tanda baca", "", ""),
            Self::Spanish => ("Palabra repetida", ("«", "»"), "Espacio doble", "Espacio antes de un signo de puntuación", "", ""),
            Self::French => ("Mot répété", ("«\u{a0}", "\u{a0}»"), "Espace en trop", "", "Majuscule au début de la phrase", ""),
            Self::Hindi => ("दोहराया गया शब्द", ("“", "”"), "दोहरा रिक्त स्थान", "विराम चिह्न से पहले रिक्त स्थान", "", ""),
            Self::Gujarati => ("પુનરાવર્તિત શબ્દ", ("“", "”"), "બેવડી જગ્યા", "વિરામચિહ્ન પહેલાં જગ્યા", "", ""),
        };
        Messages { repeat, quote, spaces, punctuation, capitals, doubled }
    }
}

struct Report<'a> {
    text: &'a str,
    lang: ProofLang,
    profile: Language,
    messages: Messages,
    issues: Vec<Issue>,
}

impl Report<'_> {
    fn add(&mut self, span: Range<usize>, message: impl Into<String>, suggestions: Vec<String>) {
        if self.issues.len() < MAX_ISSUES && span.start < span.end && self.text.get(span.clone()).is_some() {
            self.issues.push(Issue {
                start: span.start,
                end: span.end,
                kind: IssueKind::Grammar,
                message: message.into(),
                suggestions,
                lang: self.lang,
            });
        }
    }

    fn replace(&mut self, span: Range<usize>, message: impl Into<String>, replacement: impl Into<String>) {
        self.add(span, message, vec![replacement.into()]);
    }
}

pub(crate) fn check(text: &str, lang: ProofLang) -> Vec<Issue> {
    check_with_capitalization(text, lang, true)
}

pub(crate) fn check_with_capitalization(text: &str, lang: ProofLang, capital_first: bool) -> Vec<Issue> {
    let Some(profile) = Language::for_grammar(lang) else { return Vec::new() };
    let mut report = Report { text, lang, profile, messages: profile.messages(), issues: Vec::new() };
    punctuation::check(&mut report);
    if profile == Language::French {
        french::typography(&mut report);
    } else if profile == Language::Spanish {
        spanish::paired_marks(&mut report);
    }

    let mut words = words(text).peekable();
    let mut previous = None;
    let mut phrase = sentences::State::new(text, profile, capital_first);
    while let Some(word) = words.next() {
        if report.issues.len() == MAX_ISSUES {
            break;
        }
        if let Some(left) = previous {
            repeated(&mut report, left, word);
        }
        phrase.check(&mut report, previous, word);
        grammar_rules::check(&mut report, previous, word, words.peek().copied());
        previous = Some(word);
    }
    report.issues.sort_by_key(|issue| (issue.start, issue.end));
    report.issues
}

fn repeated(report: &mut Report<'_>, first: Word<'_>, second: Word<'_>) {
    if first.opaque || second.opaque || first.raw.len().max(second.raw.len()) > 512 {
        return;
    }
    let text = report.text;
    let gap = &text[first.end..second.start];
    if !lex::inline_space(gap) || !first.has_letters() || !second.has_letters() || !lex::same_word(first.raw, second.raw, report.profile) {
        return;
    }
    let lower = lex::lower(second.raw, report.profile);
    if grammar_rules::intentional_repeat(report.profile, &lower)
        || (report.profile == Language::French && !first.starts_uppercase() && second.starts_uppercase())
    {
        return;
    }

    let mut fixes = Vec::with_capacity(2);
    if report.profile == Language::Indonesian {
        fixes.push(format!("{}-{lower}", first.raw));
    }
    fixes.push(first.raw.to_owned());
    let (open, close) = report.messages.quote;
    let message = if report.profile == Language::Turkish {
        report.messages.repeat.to_owned()
    } else {
        format!("{}: {open}{}{close}", report.messages.repeat, second.raw)
    };
    report.add(first.start..second.end, message, fixes);
}

#[cfg(test)]
mod tests;
