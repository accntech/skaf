//! Citation style metadata and bibliography layouts.

mod bibliography;

pub(super) use bibliography::{Field, Placement};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Author,
    Title,
    Cited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    FirstLast,
    InitialsLast,
    LastFirst,
    LastInitials,
    LastSpaceInitials,
    UpperLastBareInitials,
    UpperLastFirst,
}

#[derive(Clone, Copy, Debug)]
pub struct Names<Punctuation = &'static str> {
    formats: [Name; 2],
    separators: [Punctuation; 3],
    limit: Option<std::num::NonZeroUsize>,
    truncated: Punctuation,
}

impl<Punctuation: AsRef<str>> Names<Punctuation> {
    pub(super) fn displayed(&self, count: usize) -> usize {
        self.limit.map_or(count, |limit| count.min(limit.get()))
    }

    pub(super) fn separator(&self, count: usize, index: usize) -> &str {
        self.separators[if count == 2 { 1 } else { usize::from(index + 1 == count) * 2 }].as_ref()
    }

    pub(super) fn format(&self, index: usize) -> Name {
        self.formats[usize::from(index != 0)]
    }

    pub(super) fn truncated(&self) -> &str {
        self.truncated.as_ref()
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Cite {
    AuthorPage,
    Number { open: &'static str, close: &'static str, pages_sep: Option<&'static str> },
    AuthorDate { year_sep: &'static str, pages_sep: &'static str },
}

/// A style pairs in-text citation rules with the book and journal layouts.
#[derive(Debug)]
pub struct CiteStyle<Contributors = Names, Pattern = &'static str> {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub cite: Cite,
    pub and: &'static str,
    pub et_al_from: usize,
    pub order: Order,
    pub names: Contributors,
    bibliography: Bibliography<Pattern>,
    placements: [&'static [Placement]; 2],
}

#[derive(Debug)]
struct Bibliography<Pattern> {
    book: Pattern,
    article: Pattern,
    heading: Pattern,
}

impl<Contributors, Pattern: Copy> CiteStyle<Contributors, Pattern> {
    /// Describe the field order. `${Field}` refers to a source field.
    /// Omit a `?[...]` section, including its punctuation, when its field is empty.
    pub fn reference_template(&self, article: bool) -> Pattern {
        if article { self.bibliography.article } else { self.bibliography.book }
    }

    pub fn bibliography_heading(&self) -> Pattern {
        self.bibliography.heading
    }
}

impl<Contributors, Pattern> CiteStyle<Contributors, Pattern> {
    pub(super) fn reference_fields(&self, article: bool) -> &'static [Placement] {
        self.placements[usize::from(article)]
    }

    pub fn numbered(&self) -> bool {
        self.cite.number_delimiters().is_some()
    }
}

impl Cite {
    pub(super) fn number_delimiters(self) -> Option<(&'static str, &'static str, Option<&'static str>)> {
        match self {
            Self::Number { open, close, pages_sep } => Some((open, close, pages_sep)),
            Self::AuthorPage | Self::AuthorDate { .. } => None,
        }
    }
}

use Name::*;
use Order::*;

const fn contributors(first: Name, rest: Name, punctuation: [&'static str; 3], max: usize) -> Names {
    Names {
        formats: [first, rest],
        separators: punctuation,
        limit: std::num::NonZeroUsize::new(max),
        truncated: if max == 0 { "" } else { ", et al." },
    }
}

const COMMAS: [&str; 3] = [", "; 3];
const FULL_NAMES: Names = contributors(LastFirst, FirstLast, [", ", ", and ", ", and "], 0);
const CAPITALIZED_FULL: Names = contributors(UpperLastFirst, UpperLastFirst, [", ", " and ", " and "], 0);

const fn dated(year_sep: &'static str, pages_sep: &'static str) -> Cite {
    Cite::AuthorDate { year_sep, pages_sep }
}

const fn bracketed(pages_sep: Option<&'static str>) -> Cite {
    Cite::Number { open: "[", close: "]", pages_sep }
}

const PARENTHESIZED: Cite = Cite::Number { open: "(", close: ")", pages_sep: Some(", p. ") };

macro_rules! profile {
    ($name:literal, $aliases:expr, $cite:expr, ($and:literal, $et_al:literal), $order:expr, $names:expr,
     $layout:expr, $title:literal $(,)?) => {
        CiteStyle {
            name: $name,
            aliases: $aliases,
            order: $order,
            names: $names,
            cite: $cite,
            and: $and,
            et_al_from: $et_al,
            bibliography: Bibliography { book: $layout[0].description, article: $layout[1].description, heading: $title },
            placements: [$layout[0].fields, $layout[1].fields],
        }
    };
}

const GOST_NAMES: Names = contributors(LastSpaceInitials, LastSpaceInitials, COMMAS, 0);

pub static STYLES: [CiteStyle; 12] = [
    profile!(
        "APA",
        &["apa"],
        dated(", ", ", p. "),
        ("&", 3),
        Author,
        contributors(LastInitials, LastInitials, [", ", ", & ", ", & "], 0),
        bibliography::APA,
        "References",
    ),
    profile!("Chicago", &["chicago"], dated(" ", ", "), ("and", 3), Author, FULL_NAMES, bibliography::CHICAGO, "References",),
    profile!(
        "GB/T 7714",
        &["gb"],
        bracketed(Some(", ")),
        ("and", 3),
        Cited,
        contributors(UpperLastBareInitials, UpperLastBareInitials, COMMAS, 3),
        bibliography::GB,
        "References",
    ),
    profile!("GOST (name sort)", &["gost", "gostname"], bracketed(Some(", p. ")), ("and", 3), Author, GOST_NAMES, bibliography::GOST, "References",),
    profile!("GOST (title sort)", &["gosttitle"], bracketed(Some(", p. ")), ("and", 3), Title, GOST_NAMES, bibliography::GOST, "References",),
    profile!(
        "Harvard (Anglia)",
        &["harvard"],
        dated(", ", ", p. "),
        ("and", 4),
        Author,
        contributors(LastInitials, LastInitials, [", ", " and ", " and "], 0),
        bibliography::HARVARD,
        "References",
    ),
    profile!(
        "IEEE",
        &["ieee"],
        bracketed(None),
        ("and", 3),
        Cited,
        contributors(InitialsLast, InitialsLast, COMMAS, 0),
        bibliography::IEEE,
        "References",
    ),
    profile!("ISO 690 (author-date)", &["iso690"], dated(" ", ", p. "), ("and", 4), Author, CAPITALIZED_FULL, bibliography::ISO_DATE, "References",),
    profile!(
        "ISO 690 (numerical)",
        &["iso690num", "iso690nmerical"],
        PARENTHESIZED,
        ("and", 4),
        Cited,
        CAPITALIZED_FULL,
        bibliography::ISO_NUMBER,
        "References",
    ),
    profile!("MLA", &["mla"], Cite::AuthorPage, ("and", 3), Author, contributors(LastFirst, LastFirst, COMMAS, 1), bibliography::MLA, "Works Cited",),
    profile!(
        "SIST02",
        &["sist"],
        PARENTHESIZED,
        ("and", 3),
        Cited,
        contributors(LastFirst, LastFirst, ["; "; 3], 0),
        bibliography::SIST,
        "References",
    ),
    profile!("Turabian", &["turabian"], dated(" ", ", "), ("and", 4), Author, FULL_NAMES, bibliography::TURABIAN, "Bibliography",),
];

pub fn find_style(label: &str) -> Option<&'static CiteStyle> {
    let label = label.trim();
    if let Some(exact) = STYLES.iter().find(|style| style.name.eq_ignore_ascii_case(label)) {
        return Some(exact);
    }
    const MAX_ALIAS_BYTES: usize = 24;
    let mut prefix = [0u8; MAX_ALIAS_BYTES];
    let mut count = 0;
    for byte in label.bytes().filter(u8::is_ascii_alphanumeric).take(MAX_ALIAS_BYTES) {
        prefix[count] = byte.to_ascii_lowercase();
        count += 1;
    }
    let key = &prefix[..count];
    STYLES
        .iter()
        .flat_map(|style| style.aliases.iter().map(move |alias| (style, alias.as_bytes())))
        .filter(|(_, alias)| key.starts_with(alias))
        .max_by_key(|(_, alias)| alias.len())
        .map(|(style, _)| style)
}

pub fn style(label: &str) -> &'static CiteStyle {
    match find_style(label) {
        Some(format) => format,
        // The first entry is the default for an unrecognized style.
        None => &STYLES[0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_aliases_prefer_the_more_specific_name() {
        for (label, name) in [
            ("  MLA  ", "MLA"),
            ("GoST-Title.xsl", "GOST (title sort)"),
            ("GOST NamE.xsL", "GOST (name sort)"),
            ("ISO690Nmerical.XSL", "ISO 690 (numerical)"),
            ("ISO 690 .xsl", "ISO 690 (author-date)"),
            ("GB_T-7714", "GB/T 7714"),
        ] {
            assert_eq!(find_style(label).map(|style| style.name), Some(name), "{label}");
        }
        assert!(find_style("Unlisted Style").is_none());
        assert_eq!(style("Unlisted Style").name, "APA");
    }
}
