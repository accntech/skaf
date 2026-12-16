//! Caller-supplied regular expressions for Search & Redact (`redact_mark regex`).
//!
//! Parse with a nesting limit, require a nonzero minimum match length, and compile
//! the same syntax tree under bounded program and automaton cache sizes. Only
//! whole-match offsets are needed. Checksums are optional.

use regex_automata::{meta::Regex, nfa::thompson::WhichCaptures};
use std::ops::Range;
use thiserror::Error;

/// Longest expression accepted, in bytes.
pub const MAX_REGEX_LEN: usize = 1024;
/// Most matches accepted for one page; one more makes [`UserRegex::find`] fail, so a page is never
/// marked only in part.
pub const MAX_MATCHES_PER_TEXT: usize = 10_000;
/// Cap on the compiled program and on the lazy-DFA cache, in bytes.
const SIZE_LIMIT: usize = 1 << 20;
/// Cap on parenthesis nesting.
const NEST_LIMIT: u32 = 32;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RegexError {
    #[error("regex is empty")]
    Empty,
    #[error("regex is {0} bytes long; at most {MAX_REGEX_LEN} are allowed")]
    TooLong(usize),
    #[error("invalid or too complex regex: {0}")]
    Invalid(String),
    #[error("regex matches the empty string, so it would mark nothing useful; require at least one character")]
    MatchesEmpty,
    #[error("regex has more than {MAX_MATCHES_PER_TEXT} matches on one page; narrow it so that every match can be marked")]
    TooManyMatches,
}

/// Checksum a match must pass to be kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validator {
    /// Luhn (ISO/IEC 7812): digits only, spaces and hyphens ignored.
    Luhn,
    /// ISO 7064 MOD 97-10: letters count as 10..35 and the number mod 97 must be 1. Letters and
    /// digits only, spaces and hyphens ignored.
    Mod97,
    /// IBAN check (ISO 13616): the first four characters move to the end, then MOD 97-10.
    Iban,
}

/// Ids accepted for `validate`.
pub const VALIDATORS: [Validator; 3] = [Validator::Luhn, Validator::Mod97, Validator::Iban];

impl Validator {
    pub fn id(self) -> &'static str {
        match self {
            Validator::Luhn => "luhn",
            Validator::Mod97 => "mod97",
            Validator::Iban => "iban",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        VALIDATORS.into_iter().find(|v| v.id() == id)
    }

    /// Whether `s` passes the checksum.
    pub fn check(self, s: &str) -> bool {
        let mut symbols = s.bytes().filter(|byte| !matches!(byte, b' ' | b'-'));
        match self {
            Self::Luhn => luhn(symbols.rev()),
            Self::Mod97 => mod97(symbols),
            Self::Iban => {
                let mut head = [0; 4];
                let mut length = 0;
                for byte in symbols.by_ref() {
                    head[length] = byte;
                    length += 1;
                    if length == head.len() {
                        break;
                    }
                }
                mod97(symbols.chain(head[..length].iter().copied()))
            }
        }
    }
}

fn luhn(digits: impl Iterator<Item = u8>) -> bool {
    const DOUBLED: [u8; 10] = [0, 2, 4, 6, 8, 1, 3, 5, 7, 9];
    let mut remainder = 0;
    let mut count = 0;
    for byte in digits {
        let d = usize::from(byte.wrapping_sub(b'0'));
        let Some(&doubled) = DOUBLED.get(d) else { return false };
        let contribution = if count & 1 == 0 { d as u8 } else { doubled };
        remainder = (remainder + contribution) % 10;
        count += 1;
    }
    count >= 2 && remainder == 0
}

fn mod97(symbols: impl Iterator<Item = u8>) -> bool {
    let mut remainder = 0;
    let mut count = 0;
    for symbol in symbols {
        let (radix, digit) = match symbol {
            b'0'..=b'9' => (10, u32::from(symbol - b'0')),
            b'A'..=b'Z' => (100, 10 + u32::from(symbol - b'A')),
            b'a'..=b'z' => (100, 10 + u32::from(symbol - b'a')),
            _ => return false,
        };
        remainder = (remainder * radix + digit) % 97;
        count += 1;
    }
    count >= 2 && remainder == 1
}

/// An expression for marking nonempty text. A checksum further narrows its matches.
#[derive(Debug, Clone)]
pub struct UserRegex {
    re: Regex,
    validator: Option<Validator>,
}

impl UserRegex {
    pub fn new(source: &str, validator: Option<Validator>) -> Result<Self, RegexError> {
        match source.len() {
            0 => return Err(RegexError::Empty),
            1..=MAX_REGEX_LEN => (),
            length => return Err(RegexError::TooLong(length)),
        }
        let syntax =
            regex_syntax::ParserBuilder::new().nest_limit(NEST_LIMIT).build().parse(source).map_err(|why| RegexError::Invalid(why.to_string()))?;
        // A finite set of example strings cannot cover every combination of
        // anchors, word boundaries, character sets and line-ending modes.
        if syntax.properties().minimum_len() == Some(0) {
            return Err(RegexError::MatchesEmpty);
        }
        let policy = Regex::config()
            .which_captures(WhichCaptures::Implicit)
            .nfa_size_limit(Some(SIZE_LIMIT))
            .onepass_size_limit(Some(SIZE_LIMIT))
            .dfa_size_limit(Some(SIZE_LIMIT))
            .hybrid_cache_capacity(SIZE_LIMIT);
        let re = Regex::builder().configure(policy).build_from_hir(&syntax).map_err(|why| RegexError::Invalid(why.to_string()))?;
        Ok(Self { validator, re })
    }

    /// Character ranges of `text` the expression matches (non-overlapping, left to right).
    ///
    /// Fails with [`RegexError::TooManyMatches`] when more than [`MAX_MATCHES_PER_TEXT`] matches
    /// are kept, instead of returning a partial list the caller would take for complete.
    pub fn find(&self, text: &[char]) -> Result<Vec<Range<usize>>, RegexError> {
        let source: String = text.iter().collect();
        let mut result = Vec::new();
        let mut offsets = CharacterOffsets { source: source.as_bytes(), byte: 0, character: 0 };
        for matched in self.re.find_iter(source.as_str()) {
            if matched.is_empty() || self.validator.is_some_and(|validator| !validator.check(&source[matched.range()])) {
                continue;
            }
            if result.len() >= MAX_MATCHES_PER_TEXT {
                return Err(RegexError::TooManyMatches);
            }
            let start = offsets.advance(matched.start());
            let end = offsets.advance(matched.end());
            result.push(start..end);
        }
        Ok(result)
    }
}

/// The regex iterator returns non-overlapping UTF-8 matches in source order. Count leading
/// bytes only across the newly traversed interval, without a per-byte index.
struct CharacterOffsets<'a> {
    source: &'a [u8],
    byte: usize,
    character: usize,
}

impl CharacterOffsets<'_> {
    fn advance(&mut self, to: usize) -> usize {
        self.character += self.source[self.byte..to].iter().filter(|&&byte| byte >> 6 != 2).count();
        self.byte = to;
        self.character
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn finds_matches_as_char_ranges_with_multibyte_text() {
        let r = UserRegex::new(r"\d{2}( \d{2}){2}", None).unwrap();
        let t = chars("Ré 85 05 78 et 91 12 34 fin");
        let found: Vec<String> = r.find(&t).unwrap().into_iter().map(|g| t[g].iter().collect()).collect();
        assert_eq!(found, ["85 05 78", "91 12 34"]);
    }

    #[test]
    fn validators_filter_matches() {
        let t = chars("ok 4539 1488 0343 6467 bad 4539 1488 0343 6468");
        let r = UserRegex::new(r"\d{4}( \d{4}){3}", Some(Validator::Luhn)).unwrap();
        assert_eq!(r.find(&t).unwrap().len(), 1);
        let t = chars("GB82 WEST 1234 5698 7654 32 and GB83 WEST 1234 5698 7654 32");
        let r = UserRegex::new(r"GB\d\d WEST( \d{4}){3} \d\d", Some(Validator::Iban)).unwrap();
        assert_eq!(r.find(&t).unwrap().len(), 1);
        assert!(Validator::Mod97.check("98") && !Validator::Mod97.check("99"));
        assert!(!Validator::Luhn.check("12a4") && !Validator::Mod97.check("é1") && !Validator::Luhn.check("0"));
    }

    #[test]
    fn hostile_expressions_are_refused_or_stay_linear() {
        assert_eq!(UserRegex::new("", None).unwrap_err(), RegexError::Empty);
        assert!(matches!(UserRegex::new(&"a".repeat(MAX_REGEX_LEN + 1), None), Err(RegexError::TooLong(_))));
        assert!(matches!(UserRegex::new("(unclosed", None), Err(RegexError::Invalid(_))));
        assert!(matches!(UserRegex::new(r"(a)\1", None), Err(RegexError::Invalid(_))), "no back-references");
        for empty in ["a*", r"\b", "(?m)^", r"\B", "(?m)$", r"\d*|x"] {
            assert_eq!(UserRegex::new(empty, None).unwrap_err(), RegexError::MatchesEmpty, "{empty}");
        }
        assert!(UserRegex::new(r"\bfoo\b", None).is_ok());
        assert!(matches!(UserRegex::new(r"\p{L}{1000}{1000}", None), Err(RegexError::Invalid(_))), "compiled size is capped");
        assert!(matches!(UserRegex::new(&format!("{}a{}", "(".repeat(100), ")".repeat(100)), None), Err(RegexError::Invalid(_))));
        // Classic catastrophic pattern finishes at once on a long non-matching input.
        let r = UserRegex::new(r"(a+)+$", None).unwrap();
        let mut t = chars(&"a".repeat(50_000));
        t.push('!');
        assert!(r.find(&t).unwrap().is_empty());
    }

    #[test]
    fn ascii_and_unicode_boundaries_can_disagree_inside_a_word() {
        // At the join in "aé" the ASCII word ends, yet the Unicode word continues.
        let expression = r"(?-u:\b)\B";
        assert_eq!(UserRegex::new(expression, None).unwrap_err(), RegexError::MatchesEmpty);
        let pattern = UserRegex::new(r"(?P<name>\p{L}+)", None).unwrap();
        assert_eq!(pattern.find(&chars("é 中")).unwrap(), [0..1, 2..3]);
    }

    #[test]
    fn more_than_the_cap_of_matches_is_an_error_not_a_partial_list() {
        let r = UserRegex::new("x", None).unwrap();
        let at_cap = chars(&"x ".repeat(MAX_MATCHES_PER_TEXT));
        assert_eq!(r.find(&at_cap).unwrap().len(), MAX_MATCHES_PER_TEXT);
        let over = chars(&"x ".repeat(MAX_MATCHES_PER_TEXT + 1));
        assert_eq!(r.find(&over).unwrap_err(), RegexError::TooManyMatches);
    }
}
