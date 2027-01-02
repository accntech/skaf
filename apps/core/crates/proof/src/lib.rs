//! Proofing services shared by the editor and layout engine.
//! Issue positions are byte offsets in the original UTF-8 paragraph.
mod grammar;
pub mod hyphen;
pub mod lang;
mod lexicon;
pub mod packs;
mod registry;
mod spelling;
mod thesaurus;
mod user;
pub use hyphen::vi;
pub use lang::{PackLocale, ProofLang};
pub use registry::{dictionary_load_error, installed_dictionaries, pack_dictionary_file, set_dictionaries_folder};
pub use spelling::{EnglishSource, en_variants, english_source, is_correct_in_with, missing_dictionary, suggest_in};
pub use thesaurus::synonyms;
use std::ops::Range;
pub use user::{MAX_CUSTOM_WORD_CHARS, add_word, custom_word, ignore_word, remove_word, user_dictionary};

mod data {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
    pub const LICENCES: &[(&str, &str)] = &[
        ("English word list", "Moby Hyphenator II by Grady Ward. Public domain, January 2001. Source: https://www.gutenberg.org/ebooks/3204"),
        ("Office vocabulary", "Skaf Docs supplemental vocabulary."),
    ];
}

pub mod hunspell {
    pub use crate::registry::find;
}
pub mod scowl {
    pub fn notice() -> Option<&'static str> {
        let text = crate::data::SCOWL_NOTICE;
        (!text.is_empty()).then_some(text)
    }
}

pub fn dictionary_generation() -> u64 {
    registry::dictionary_generation().wrapping_add(user::generation())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub start: usize,
    pub end: usize,
    pub kind: IssueKind,
    pub message: String,
    pub suggestions: Vec<String>,
    pub lang: ProofLang,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueKind {
    Spelling,
    Grammar,
}
/// Keep all three word filters in one immutable, hashable preference key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Options(u8);

#[derive(Clone, Copy, Debug, Default)]
pub struct Overrides {
    pub ignore_uppercase: Option<bool>,
    pub ignore_numbers: Option<bool>,
    pub ignore_internet: Option<bool>,
}

impl Options {
    pub const STANDARD: Self = Self::new(true, true, true);
    pub const fn new(uppercase: bool, numbers: bool, internet: bool) -> Self {
        Self(uppercase as u8 | ((numbers as u8) << 1) | ((internet as u8) << 2))
    }
    pub const fn ignore_uppercase(self) -> bool {
        self.0 & 1 != 0
    }
    pub const fn ignore_numbers(self) -> bool {
        self.0 & 2 != 0
    }
    pub const fn ignore_internet(self) -> bool {
        self.0 & 4 != 0
    }
    pub fn with(self, changes: Overrides) -> Self {
        Self::new(
            changes.ignore_uppercase.unwrap_or(self.ignore_uppercase()),
            changes.ignore_numbers.unwrap_or(self.ignore_numbers()),
            changes.ignore_internet.unwrap_or(self.ignore_internet()),
        )
    }
}
impl Default for Options {
    fn default() -> Self {
        Self::STANDARD
    }
}

#[test]
fn independent_spelling_switches() {
    let configured = Options::default().with(Overrides { ignore_numbers: Some(false), ..Default::default() });
    assert!(!configured.ignore_numbers() && configured.ignore_internet() && configured.ignore_uppercase());
}

macro_rules! locales {
    ($($module:ident => $tag:ident),* $(,)?) => {$(
        pub mod $module{
            pub fn has_dictionary() -> bool {
                crate::spelling::available(crate::ProofLang::$tag)
            }
            pub fn install_dictionary(aff:&str,dic:&str)->Result<(),String>{
                crate::spelling::install(crate::ProofLang::$tag,aff,dic)
            }
        }
    )*}
}
locales!(cs=>Cs,pl=>Pl,pt=>Pt,it=>It,id=>Id,hr=>Hr,gu=>Gu,hi=>Hi,tr=>Tr,ru=>Ru);
pub mod es {
    pub fn install_dictionary(language: crate::ProofLang, aff: &str, dic: &str) -> Result<(), String> {
        if !language.is_spanish() {
            return Err("A Spanish dictionary requires a Spanish locale".into());
        }
        crate::spelling::install(language, aff, dic)
    }
}

pub fn has_dictionary(tag: Option<&str>) -> bool {
    ProofLang::from_tag(tag).is_proofed()
}
pub fn is_correct_in(word: &str, lang: ProofLang) -> bool {
    is_correct_in_with(word, lang, &Options::STANDARD)
}
pub fn is_correct_for(word: &str, tag: Option<&str>) -> bool {
    is_correct_in(word, ProofLang::from_tag(tag))
}
pub fn is_correct_with(word: &str, options: &Options) -> bool {
    spelling::generic(word, options)
}
pub fn is_correct(word: &str) -> bool {
    spelling::generic(word, &Options::STANDARD)
}
pub fn suggest(word: &str, max: usize) -> Vec<String> {
    suggest_in(word, max, ProofLang::En)
}
pub fn check_grammar_in(text: &str, lang: ProofLang) -> Vec<Issue> {
    grammar::check(text, lang)
}
pub fn check_grammar(text: &str) -> Vec<Issue> {
    check_grammar_in(text, ProofLang::En)
}
pub fn check_spelling(text: &str) -> Vec<Issue> {
    check_spelling_in(text, ProofLang::En)
}
pub fn check_spelling_with(text: &str, options: &Options) -> Vec<Issue> {
    scan(text, options, |_| ProofLang::En)
}
pub fn check_spelling_in(text: &str, lang: ProofLang) -> Vec<Issue> {
    scan(text, &Options::STANDARD, |_| lang)
}

fn core(c: char) -> bool {
    c.is_alphanumeric() || unicode_normalization::char::is_combining_mark(c)
}
fn tokens(text: &str, mut accept: impl FnMut(usize, usize)) {
    // Pending punctuation is committed only if followed by another word character.
    let mut begin = None;
    let mut end = 0;
    let mut joining = false;
    for (offset, ch) in text.char_indices() {
        if core(ch) {
            begin.get_or_insert(offset);
            end = offset + ch.len_utf8();
            joining = false;
        } else if matches!(ch, '\u{200c}' | '\u{200d}') && (offset == end || joining) {
            joining = true;
        } else if joining || !matches!(ch, '-' | '\'' | '’') {
            if let Some(start) = begin.take() {
                accept(start, end);
            }
            joining = false;
        }
    }
    if let Some(start) = begin {
        accept(start, end);
    }
}

pub fn words(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    tokens(text, |a, b| ranges.push((a, b)));
    ranges
}

fn scan(text: &str, options: &Options, mut at: impl FnMut(usize) -> ProofLang) -> Vec<Issue> {
    let mut issues = Vec::new();
    // Borrow the token slices only for this scan. A long paragraph often
    // repeats the same words across many separate formatting runs.
    let mut seen = std::collections::HashMap::new();
    let mut pos = 0;
    for part in text.split_inclusive(char::is_whitespace) {
        let base = pos;
        pos += part.len();
        if options.ignore_internet() && (part.contains('@') || part.contains("://") || part.starts_with("www.")) {
            continue;
        }
        tokens(part, |a, b| {
            let start = base + a;
            let lang = at(start);
            let word = &part[a..b];
            if lang == ProofLang::Other || word.len() > 512 {
                return;
            }
            let check = || lang.is_english() && !word.is_ascii() && vi::is_vietnamese_word(word) || is_correct_in_with(word, lang, options);
            let correct = if text.len() < 128 {
                check()
            } else if seen.len() < 1024 {
                *seen.entry((word, lang)).or_insert_with(check)
            } else {
                seen.get(&(word, lang)).copied().unwrap_or_else(check)
            };
            if correct {
                return;
            }
            issues.push(Issue {
                start,
                end: base + b,
                lang,
                kind: IssueKind::Spelling,
                suggestions: Vec::new(),
                message: spelling::message(lang).to_owned(),
            });
        });
    }
    issues
}

fn language_runs<'a>(
    bytes: usize,
    spans: impl IntoIterator<Item = &'a (Range<usize>, ProofLang)>,
    default: ProofLang,
    language: impl Fn(ProofLang) -> ProofLang,
) -> Vec<(usize, ProofLang)> {
    let mut runs: Vec<(usize, ProofLang)> = Vec::new();
    let mut push = |end, lang| {
        if let Some(last) = runs.last_mut()
            && last.1 == lang
        {
            last.0 = end;
        } else {
            runs.push((end, lang));
        }
    };
    let mut cursor = 0;
    for (range, lang) in spans {
        if range.start >= bytes {
            break;
        }
        if range.is_empty() {
            continue;
        }
        if range.start > cursor {
            push(range.start, default);
        }
        if range.end > cursor {
            cursor = range.end.min(bytes);
            push(cursor, language(*lang));
        }
    }
    if cursor < bytes {
        push(bytes, default);
    }
    runs
}

pub fn check_text(text: &str, spans: &[(Range<usize>, ProofLang)]) -> Vec<Issue> {
    check_text_with(text, spans, &Options::STANDARD, true, false)
}

pub fn check_text_with(text: &str, spans: &[(Range<usize>, ProofLang)], options: &Options, include_grammar: bool, list_item: bool) -> Vec<Issue> {
    if text.is_empty() {
        return Vec::new();
    }
    let vietnamese = !text.is_ascii() && vi::looks_vietnamese(text);
    let language = |lang: ProofLang| if vietnamese && lang.is_english() { ProofLang::Other } else { lang };
    let default = language(ProofLang::En);
    // Build a run-end index. This also resolves gaps and overlapping ranges
    // without slicing at an untrusted byte offset.
    let runs = if spans.is_sorted_by_key(|(range, _)| range.start) {
        language_runs(text.len(), spans, default, language)
    } else {
        let mut sorted: Vec<_> = spans.iter().filter(|(range, _)| !range.is_empty() && range.start < text.len()).collect();
        sorted.sort_by_key(|(range, _)| range.start);
        language_runs(text.len(), sorted, default, language)
    };
    let at = |idx| runs.get(runs.partition_point(|(end, _)| *end <= idx)).map_or(default, |&(_, lang)| lang);
    // Token starts increase throughout the scan. Visit each language run
    // at most once, and retain binary search for random-access grammar issues.
    let mut remaining = runs.as_slice();
    let mut result = scan(text, options, |start| {
        while let Some((&(end, lang), rest)) = remaining.split_first() {
            if start < end {
                return lang;
            }
            remaining = rest;
        }
        default
    });
    if include_grammar {
        // Each language runs at most once. Retain the exact locale of the
        // affected run so suggestions and UI labels use the right dialect.
        let profile = |lang: ProofLang| match lang.built_in() {
            lang if lang.is_english() => ProofLang::En,
            lang if lang.is_spanish() => ProofLang::Es,
            ProofLang::Pack(locale) if locale.primary() == "fr" => ProofLang::from_tag(Some("fr")),
            ProofLang::Pack(_) => ProofLang::Other,
            lang => lang,
        };
        let mut checked = std::collections::BTreeSet::new();
        for &(_, lang) in &runs {
            let family = profile(lang);
            if family == ProofLang::Other || !checked.insert(family) {
                continue;
            }
            for mut issue in grammar::check_with_capitalization(text, family, !list_item) {
                let actual = at(issue.start);
                if profile(actual) == family {
                    issue.lang = actual;
                    result.push(issue);
                }
            }
        }
        result.sort_by_key(|issue| (issue.start, issue.end));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_joiners_and_punctuation_keep_original_offsets() {
        let text = "‘cafe\u{301}’ good-bye don’t क्\u{200d}ष";
        let tokens: Vec<_> = words(text).into_iter().map(|(s, e)| &text[s..e]).collect();
        assert_eq!(tokens, ["cafe\u{301}", "good-bye", "don’t", "क्\u{200d}ष"]);
    }

    #[test]
    fn spellcheck_filters_link_tokens_and_honours_mixed_ranges() {
        let text = "zzqx@mail.example,zzqx zzqxz colour color";
        let start = text.find("colour").unwrap();
        let runs = [(start..usize::MAX, ProofLang::EnGb), (1..3, ProofLang::Other)];
        let issues = check_text_with(text, &runs, &Options::STANDARD, false, false);
        let words: Vec<_> = issues.iter().map(|i| (&text[i.start..i.end], i.lang)).collect();
        assert_eq!(words, [("zzqxz", ProofLang::En), ("color", ProofLang::EnGb)]);
    }

    #[test]
    fn language_cursor_respects_duplicate_starts_and_nonmonotonic_input() {
        let text = "colour zqq colour color zqq";
        let spans = [(18..23, ProofLang::EnGb), (0..7, ProofLang::EnGb), (0..usize::MAX, ProofLang::Other), (usize::MAX..usize::MAX, ProofLang::En)];
        assert!(check_text_with(text, &spans, &Options::STANDARD, false, false).is_empty());
        let sorted = [(0..7, ProofLang::EnGb), (7..10, ProofLang::Other), (18..23, ProofLang::EnGb)];
        let issues = check_text_with(text, &sorted, &Options::STANDARD, false, false);
        assert_eq!(
            issues.iter().map(|issue| (issue.start, issue.lang)).collect::<Vec<_>>(),
            [(11, ProofLang::En), (18, ProofLang::EnGb), (24, ProofLang::En)]
        );
    }

    #[test]
    fn damaged_spans_never_become_string_boundaries() {
        let text = "“Héllo” 漢字. Ça va très bien. zzqxz";
        for i in 0..text.len() {
            let spans = [(i..usize::MAX, ProofLang::EnCa), (1..i, ProofLang::Other), (2..7, ProofLang::En)];
            for issue in check_text(text, &spans) {
                assert!(text.get(issue.start..issue.end).is_some());
            }
        }
    }

    #[test]
    fn suggestion_request_is_bounded() {
        assert!(suggest("exampel", 0).is_empty());
        assert!(suggest(&"x".repeat(8192), usize::MAX).is_empty());
        assert_eq!(suggest("Exampel", 1), ["Example"]);
    }

    #[test]
    fn short_word_suggestions_prefer_common_words_over_abbreviations() {
        let items = suggest("St", 6);
        assert!(!items.is_empty());
        for obscure in ["Bst", "Cst", "Dst", "Mst"] {
            assert!(!items.iter().any(|s| s == obscure), "unexpected obscure suggestion {obscure} in {items:?}");
        }
        assert!(items.iter().any(|s| matches!(s.as_str(), "Sat" | "Set" | "Sit" | "At" | "It" | "So")), "expected common words in {items:?}");
    }
}
