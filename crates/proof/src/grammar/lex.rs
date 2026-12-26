use std::borrow::Cow;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use super::Language;

#[derive(Clone, Copy)]
pub(super) struct Chunk<'a> {
    pub(super) raw: &'a str,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) opaque: bool,
}

pub(super) fn chunks(s: &str) -> impl Iterator<Item = Chunk<'_>> {
    let mut remaining = s;
    std::iter::from_fn(move || {
        remaining = remaining.trim_start_matches(char::is_whitespace);
        if remaining.is_empty() {
            return None;
        }
        let start = s.len() - remaining.len();
        let size = remaining.find(char::is_whitespace).unwrap_or(remaining.len());
        let raw = &remaining[..size];
        remaining = &remaining[size..];
        Some(Chunk { raw, start, end: start + size, opaque: non_prose(raw) })
    })
}

#[derive(Clone, Copy)]
pub(super) struct Word<'a> {
    pub(super) raw: &'a str,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) opaque: bool,
}

impl Word<'_> {
    pub(super) fn starts_uppercase(self) -> bool {
        self.raw.chars().next().is_some_and(char::is_uppercase)
    }

    pub(super) fn has_letters(self) -> bool {
        self.raw.chars().any(char::is_alphabetic)
    }

    pub(super) fn cap(self, language: Language) -> String {
        let mut chars = self.raw.chars();
        let mut result = String::with_capacity(self.raw.len());
        if let Some(first) = chars.next() {
            match (language, first) {
                (Language::Turkish, 'i') => result.push('İ'),
                (_, first) => result.extend(first.to_uppercase()),
            }
        }
        result.push_str(chars.as_str());
        result
    }
}

pub(super) fn words(text: &str) -> impl Iterator<Item = Word<'_>> {
    chunks(text).flat_map(|chunk| {
        let mut at = 0;
        std::iter::from_fn(move || {
            if chunk.opaque {
                if at != 0 {
                    return None;
                }
                at = chunk.raw.len();
                return Some(Word { raw: chunk.raw, start: chunk.start, end: chunk.end, opaque: true });
            }
            let rest = &chunk.raw[at..];
            let start = at + rest.find(char::is_alphanumeric)?;
            let mut end = start;
            let mut input = chunk.raw[start..].char_indices().peekable();
            while let Some((byte, ch)) = input.next() {
                let joins =
                    matches!(ch, '\'' | '’' | '-' | '‑') && end != start && input.peek().is_some_and(|&(_, following)| following.is_alphanumeric());
                let extension = ch.is_alphanumeric() || (!ch.is_ascii() && is_combining_mark(ch)) || matches!(ch, '\u{200c}' | '\u{200d}');
                if !extension && !joins {
                    break;
                }
                end = start + byte + ch.len_utf8();
            }
            at = end;
            Some(Word { raw: &chunk.raw[start..end], start: chunk.start + start, end: chunk.start + end, opaque: false })
        })
    })
}

fn non_prose(chunk: &str) -> bool {
    let term = chunk.trim_matches(['(', ')', '[', ']', '{', '}', '"', '\'', '“', '”', '«', '»', ',', ';', '!', '?']);
    if term.contains("://")
        || term.get(..4).is_some_and(|begin| begin.eq_ignore_ascii_case("www."))
        || term.split_once('@').is_some_and(|(left, right)| !left.is_empty() && right.contains('.'))
        || term.contains('\\')
        || term.starts_with(['/', '~']) && term.contains('/')
    {
        return true;
    }

    let Some((name, ext)) = term.trim_end_matches('.').rsplit_once('.') else { return false };
    !name.is_empty()
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "com"
                | "net"
                | "org"
                | "edu"
                | "gov"
                | "dev"
                | "app"
                | "io"
                | "txt"
                | "doc"
                | "docx"
                | "pdf"
                | "html"
                | "htm"
                | "zip"
                | "png"
                | "jpg"
                | "rs"
                | "js"
                | "ts"
                | "fr"
                | "pl"
                | "pt"
                | "ru"
                | "id"
                | "it"
                | "tr"
        )
}

pub(super) fn inline_space(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| matches!(c, ' ' | '\t' | '\u{a0}' | '\u{202f}' | '\u{2009}'))
}

pub(super) fn same_word(a: &str, b: &str, lang: Language) -> bool {
    if a.is_ascii() && b.is_ascii() && lang != Language::Turkish {
        return a.eq_ignore_ascii_case(b);
    }
    fold(a, lang).nfc().eq(fold(b, lang).nfc())
}

pub(super) fn lower(s: &str, lang: Language) -> Cow<'_, str> {
    if s.bytes().all(|c| c.is_ascii() && !c.is_ascii_uppercase()) { Cow::Borrowed(s) } else { Cow::Owned(fold(s, lang).nfc().collect()) }
}

fn fold(s: &str, lang: Language) -> impl Iterator<Item = char> + '_ {
    s.chars().flat_map(move |ch| match (lang, ch) {
        (Language::Turkish, 'I') => 'ı'.to_lowercase(),
        (Language::Turkish, 'İ') => 'i'.to_lowercase(),
        _ => ch.to_lowercase(),
    })
}
