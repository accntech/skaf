//! Word-division opportunities for layout and the manual hyphenation command.

use std::sync::OnceLock;

use unicode_normalization::{IsNormalized, UnicodeNormalization, char::is_combining_mark, is_nfc_quick};

use crate::data::{DE_PAT, EN_US_DIC, EN_US_PAT, IT_PAT, PL_PAT, PT_PAT};

pub mod dict;
pub mod patterns;
mod rules;
pub mod vi;

pub use crate::lang::ProofLang;
pub use dict::Dictionary;
pub use patterns::Patterns;
use rules::Indic;

impl Dictionary {
    /// The embedded English exception list.
    pub fn en_us() -> &'static Self {
        static ENGLISH: OnceLock<Dictionary> = OnceLock::new();
        ENGLISH.get_or_init(|| {
            if EN_US_DIC.is_empty() { Self::default() } else { Self::from_bytes(EN_US_DIC).unwrap_or_else(|_| Self::from_text(EN_US_DIC)) }
        })
    }
}

impl Patterns {
    pub fn en_us() -> &'static Self {
        static PATTERNS: OnceLock<Patterns> = OnceLock::new();
        PATTERNS.get_or_init(|| Self::parse(EN_US_PAT))
    }

    pub fn pl() -> &'static Self {
        static PATTERNS: OnceLock<Patterns> = OnceLock::new();
        PATTERNS.get_or_init(|| Self::parse(PL_PAT))
    }

    pub fn pt() -> &'static Self {
        static PATTERNS: OnceLock<Patterns> = OnceLock::new();
        PATTERNS.get_or_init(|| Self::parse(PT_PAT))
    }

    pub fn it() -> &'static Self {
        static PATTERNS: OnceLock<Patterns> = OnceLock::new();
        PATTERNS.get_or_init(|| Self::parse(IT_PAT))
    }

    pub fn de() -> &'static Self {
        static PATTERNS: OnceLock<Patterns> = OnceLock::new();
        PATTERNS.get_or_init(|| Self::parse(DE_PAT))
    }
}

/// Hyphenation policy in letters. Before scanning a run the three
/// thresholds are normalized once, including when users select zero.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub min_word: usize,
    /// Required letters on the left and right of a break.
    pub margins: [usize; 2],
    pub capitalized: bool,
}
impl Default for Limits {
    fn default() -> Self {
        Self { min_word: 5, margins: [2, 2], capitalized: true }
    }
}
struct ActiveLimits {
    min_word: std::num::NonZeroUsize,
    margins: [usize; 2],
    capitalized: bool,
}
impl Limits {
    fn normalized(&self) -> ActiveLimits {
        let margins = self.margins.map(|n| n.max(1));
        let shortest = self.min_word.max(margins[0].saturating_add(margins[1]));
        ActiveLimits {
            min_word: std::num::NonZeroUsize::new(shortest).unwrap_or(std::num::NonZeroUsize::MIN),
            margins,
            capitalized: self.capitalized,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Data(Lookup),
    Generated(Rule),
    None,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    Lexicon,
    Pattern,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Estimate,
    Language,
}

#[allow(non_upper_case_globals, reason = "These names are the public hyphenation strategy identifiers.")]
impl Source {
    pub const Dictionary: Self = Self::Data(Lookup::Lexicon);
    pub const Patterns: Self = Self::Data(Lookup::Pattern);
    pub const Rules: Self = Self::Generated(Rule::Language);
    pub const Heuristic: Self = Self::Generated(Rule::Estimate);
    pub const fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Dictionary => "dictionary",
            Self::Patterns => "patterns",
            Self::Rules => "rules",
            Self::Heuristic => "heuristic",
            Self::None => return None,
        })
    }
    fn record(&mut self, source: Self) {
        if *self == Self::None {
            *self = source
        }
    }
}

fn apostrophe(ch: char) -> bool {
    matches!(ch, '\'' | '’' | 'ʼ')
}

fn in_run(ch: char, indic: Option<Indic>) -> bool {
    ch.is_alphabetic() || apostrophe(ch) || is_combining_mark(ch) || indic.is_some() && rules::joiner(ch)
}

fn lower(ch: char) -> char {
    if apostrophe(ch) { '\'' } else { ch.to_lowercase().next().unwrap_or(ch) }
}

fn dictionary_breaks(mask: u64, end: usize) -> Vec<usize> {
    let mut result = Vec::new();
    let mut pending = mask & !1;
    while pending != 0 {
        let index = pending.trailing_zeros() as usize;
        if index >= end {
            break;
        }
        result.push(index);
        pending &= pending - 1;
    }
    result
}

fn english(core: &[char], spelling: &str) -> (Vec<usize>, Source) {
    let dictionary = Dictionary::en_us();
    let patterns = Patterns::en_us();
    let lookup = |word: &str| {
        if dictionary.is_empty() { crate::spelling::break_mask(word) } else { dictionary.get(word) }
    };
    if let Some(mask) = lookup(spelling) {
        return (dictionary_breaks(mask, core.len()), Source::Dictionary);
    }
    for ending in ["'s", "s", "es", "ed", "d"] {
        if let Some(stem) = spelling.strip_suffix(ending) {
            let letters = stem.chars().count();
            if letters >= 2
                && let Some(mask) = lookup(stem)
            {
                return (dictionary_breaks(mask, letters), Source::Dictionary);
            }
        }
    }
    by_pattern(patterns, false, core, spelling, true)
}

fn by_pattern(patterns: &Patterns, polish: bool, letters: &[char], spelling: &str, enable_fallback: bool) -> (Vec<usize>, Source) {
    if let Some(explicit) = patterns.exception(spelling) {
        return (explicit.to_vec(), Source::Dictionary);
    }
    if patterns.has_patterns()
        && let Some(points) = patterns.points(letters)
    {
        return (points, Source::Patterns);
    }
    if enable_fallback || patterns.has_patterns() {
        let points = if polish { rules::polish(letters) } else { rules::generic(letters) };
        (points, Source::Heuristic)
    } else {
        (Vec::new(), Source::None)
    }
}

struct Context {
    built_in: ProofLang,
    pack: Option<std::sync::Arc<Patterns>>,
    indic: Option<Indic>,
}

impl Context {
    fn new(lang: ProofLang) -> Self {
        let built_in = lang.built_in();
        Self { built_in, pack: crate::packs::hyphenation(lang), indic: Indic::for_language(built_in) }
    }

    fn divide(&self, letters: &[char]) -> (Vec<usize>, Source) {
        if letters.len() < 2 {
            return (Vec::new(), Source::None);
        }
        let lang = self.built_in;
        let spelling: String = letters.iter().collect();
        if let Some(patterns) = self.pack.as_deref() {
            let explicit = patterns.exception(&spelling).is_some();
            let knows = explicit || patterns.fits(letters);
            let applies = match lang {
                ProofLang::Pl | ProofLang::Pt | ProofLang::It | ProofLang::De => true,
                ProofLang::Bg => knows && letters.iter().copied().all(rules::is_bulgarian),
                ProofLang::Ru => knows && letters.iter().copied().all(rules::is_cyrillic),
                ProofLang::Tr => knows && letters.iter().copied().all(rules::is_turkish),
                _ => self.indic.map_or(knows, |script| knows && script.accepts(letters)),
            };
            if applies && (explicit || patterns.has_patterns()) {
                return by_pattern(patterns, lang == ProofLang::Pl, letters, &spelling, false);
            }
        }

        let embedded = match lang {
            ProofLang::Pl => Some(Patterns::pl()),
            ProofLang::Pt => Some(Patterns::pt()),
            ProofLang::It => Some(Patterns::it()),
            ProofLang::De => Some(Patterns::de()),
            _ => None,
        };
        if let Some(patterns) = embedded {
            return by_pattern(patterns, lang == ProofLang::Pl, letters, &spelling, false);
        }
        if let Some(script) = self.indic.filter(|script| script.accepts(letters)) {
            return (script.points(letters), Source::Rules);
        }
        match lang {
            ProofLang::Bg if letters.iter().copied().all(rules::is_bulgarian) => (rules::slavic(letters, true), Source::Rules),
            ProofLang::Ru if letters.iter().copied().all(rules::is_cyrillic) => (rules::slavic(letters, false), Source::Heuristic),
            ProofLang::Tr if letters.iter().copied().all(|ch| ch == '\'' || rules::is_turkish(ch)) => (rules::turkish(letters), Source::Rules),
            _ => english(letters, &spelling),
        }
    }
}

/// Convert canonical groups to NFC, retaining each group's original char index.
fn normalized(core: &[char]) -> (Vec<char>, Option<Vec<Option<usize>>>) {
    if is_nfc_quick(core.iter().copied()) == IsNormalized::Yes {
        return (core.iter().copied().map(lower).collect(), None);
    }
    let mut output = Vec::with_capacity(core.len());
    let mut mappings = Vec::with_capacity(core.len());
    let mut start = 0;
    while start < core.len() {
        let mut end = start + 1;
        while core.get(end).is_some_and(|&ch| is_combining_mark(ch)) {
            end += 1;
        }
        for (index, ch) in core[start..end].iter().copied().nfc().enumerate() {
            output.push(lower(ch));
            mappings.push((index == 0).then_some(start));
        }
        start = end;
    }
    if output.len() < core.len() { (output, Some(mappings)) } else { (core.iter().copied().map(lower).collect(), None) }
}

fn points_allowed(core: &[char], points: &mut Vec<usize>, limits: &ActiveLimits) {
    let (letters, upper) =
        core.iter().fold(
            (0usize, 0usize),
            |(letters, upper), ch| {
                if ch.is_alphabetic() { (letters + 1, upper + usize::from(ch.is_uppercase())) } else { (letters, upper) }
            },
        );
    if letters < limits.min_word.get() || upper == letters || !limits.capitalized && core.first().is_some_and(|ch| ch.is_uppercase()) {
        points.clear();
        return;
    }
    let minimum_left = limits.margins[0];
    let minimum_right = limits.margins[1];
    let mut cursor = 0;
    let mut before = 0;
    points.retain(|&point| {
        if point >= cursor {
            before += core[cursor..point].iter().filter(|ch| ch.is_alphabetic()).count();
            cursor = point;
        } else {
            return false;
        }
        before >= minimum_left && letters.saturating_sub(before) >= minimum_right
    });
}

fn run_breaks(word: &str, lang: ProofLang, limits: Option<&Limits>) -> (Vec<usize>, Source) {
    let policy = limits.map(Limits::normalized);
    let mut output = Vec::new();
    let mut source = Source::None;
    let mut context = None;
    let indic = Indic::for_language(lang.built_in());
    let mut run = Vec::new();
    // The API uses scalar positions. Count them before skipping separators,
    // but keep only one letter run in memory at a time.
    let mut input = word.chars().enumerate();
    while let Some((start, first)) = input.next() {
        if !in_run(first, indic) {
            continue;
        }
        run.clear();
        run.push(first);
        run.extend(input.by_ref().map(|(_, ch)| ch).take_while(|&ch| in_run(ch, indic)));
        let Some(left) = run.iter().position(|&ch| !apostrophe(ch)) else { continue };
        let right = run.iter().rposition(|&ch| !apostrophe(ch)).map_or(left, |last| last + 1);
        let core = &run[left..right];
        if core.len() < 2 {
            continue;
        }
        let (letters, locations) = normalized(core);
        let (mut points, hit) = context.get_or_insert_with(|| Context::new(lang)).divide(&letters);
        source.record(hit);
        points.retain_mut(|point| {
            if *point == 0 || *point >= letters.len() || letters[*point - 1] == '\'' || letters[*point] == '\'' {
                return false;
            }
            if let Some(locations) = &locations {
                if let Some(Some(original)) = locations.get(*point) {
                    *point = *original;
                } else {
                    return false;
                }
            }
            true
        });
        if let Some(limits) = &policy {
            points_allowed(core, &mut points, limits);
        }
        output.extend(points.into_iter().map(|point| start + left + point));
    }
    (output, source)
}

/// Unrestricted English break points, expressed as Unicode scalar indices.
pub fn word_breaks(word: &str) -> (Vec<usize>, Source) {
    word_breaks_in(word, ProofLang::En)
}

/// Unrestricted break points in the requested proofing language.
pub fn word_breaks_in(word: &str, lang: ProofLang) -> (Vec<usize>, Source) {
    run_breaks(word, lang, None)
}

/// English break points allowed by the paragraph limits.
pub fn hyphen_points(word: &str, limits: &Limits) -> Vec<usize> {
    hyphen_points_in(word, limits, ProofLang::En)
}

/// Break points in the requested language, filtered per letter run.
pub fn hyphen_points_in(word: &str, limits: &Limits, lang: ProofLang) -> Vec<usize> {
    run_breaks(word, lang, Some(limits)).0
}

pub fn hyphenate_word(word: &str, limits: &Limits) -> String {
    hyphenate_word_in(word, limits, ProofLang::En)
}

pub fn hyphenate_word_in(word: &str, limits: &Limits, lang: ProofLang) -> String {
    let mut breaks = hyphen_points_in(word, limits, lang).into_iter().peekable();
    if breaks.peek().is_none() {
        return word.to_owned();
    }
    let mut result = String::with_capacity(word.len() + breaks.len());
    for (index, ch) in word.chars().enumerate() {
        if breaks.peek() == Some(&index) {
            result.push('-');
            breaks.next();
        }
        result.push(ch);
    }
    result
}

#[cfg(test)]
mod tests;
