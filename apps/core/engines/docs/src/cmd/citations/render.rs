use std::borrow::Cow;
use std::fmt::Write;

use super::Source;
use super::styles::{Cite, CiteStyle, Field, Name, Names, style};

pub(super) fn corporate(src: &Source) -> Option<&str> {
    let author = src.corporate.trim();
    (!author.is_empty()).then_some(author)
}

fn people(input: &str) -> impl Iterator<Item = (&str, &str)> + Clone {
    input.split(';').map(str::trim).filter(|name| !name.is_empty()).map(|name| {
        if let Some((family, given)) = name.split_once(',') {
            (family.trim(), given.trim())
        } else if let Some((given, family)) = name.rsplit_once(' ') {
            (family, given.trim_end())
        } else {
            (name, "")
        }
    })
}

pub(super) fn first_surname(input: &str) -> Option<&str> {
    people(input).next().map(|(family, _)| family)
}

fn append(out: &mut String, text: &str) {
    let text = if out.ends_with('.') { text.strip_prefix('.').unwrap_or(text) } else { text };
    out.push_str(text);
}

fn push_initials(out: &mut String, given: &str, periods: bool) {
    for (index, initial) in given.split_whitespace().filter_map(|word| word.chars().next()).enumerate() {
        if index != 0 {
            out.push(' ');
        }
        out.push(initial);
        if periods {
            out.push('.');
        }
    }
}

fn push_name(out: &mut String, (family, given): (&str, &str), name: Name) {
    let (given_first, separator, capitals, initials) = match name {
        Name::LastFirst => (false, ", ", false, None),
        Name::FirstLast => (true, " ", false, None),
        Name::LastInitials => (false, ", ", false, Some(true)),
        Name::InitialsLast => (true, " ", false, Some(true)),
        Name::LastSpaceInitials => (false, " ", false, Some(true)),
        Name::UpperLastFirst => (false, ", ", true, None),
        Name::UpperLastBareInitials => (false, " ", true, Some(false)),
    };
    let join = if given.is_empty() || family.is_empty() { "" } else { separator };
    let family: Cow<'_, str> = if capitals { family.to_uppercase().into() } else { family.into() };
    let push_given = |out: &mut String| match initials {
        Some(periods) => push_initials(out, given, periods),
        None => out.push_str(given),
    };
    if given_first {
        push_given(out);
        out.push_str(join);
        out.push_str(&family);
    } else {
        out.push_str(&family);
        out.push_str(join);
        push_given(out);
    }
}

fn bibliography_author<'a>(source: &'a Source, names: &Names<impl AsRef<str>>) -> Cow<'a, str> {
    if let Some(organization) = corporate(source) {
        return organization.into();
    }
    let count = people(&source.author).count();
    let display = names.displayed(count);
    let mut out = String::new();
    for (index, author) in people(&source.author).take(display).enumerate() {
        if index > 0 {
            out.push_str(names.separator(display, index));
        }
        push_name(&mut out, author, names.format(index));
    }
    if display < count {
        out.push_str(names.truncated());
    }
    out.into()
}

fn citation_author<'a>(source: &'a Source, format: &CiteStyle) -> Cow<'a, str> {
    if let Some(organization) = corporate(source) {
        return organization.into();
    }
    let mut names = people(&source.author).map(|(family, _)| family).peekable();
    let Some(first) = names.next() else { return source.title.as_str().into() };
    if names.peek().is_none() {
        return first.into();
    }
    let remaining = names.clone().take(format.et_al_from.max(2) - 1).count();
    if remaining + 1 >= format.et_al_from.max(2) {
        return format!("{first} et al.").into();
    }
    let mut out = first.to_owned();
    while let Some(family) = names.next() {
        if names.peek().is_some() {
            out.push_str(", ");
        } else {
            let _ = write!(out, " {} ", format.and);
        }
        out.push_str(family);
    }
    out.into()
}

/// Format an in-text reference using the selected citation style.
pub fn cite(source: &Source, style_name: &str, number: usize, pages: &str) -> String {
    cite_with_style(source, style(style_name), number, pages)
}

pub(super) fn cite_with_style(source: &Source, format: &CiteStyle, number: usize, pages: &str) -> String {
    let mut out = String::new();
    if let Some((open, close, pages_sep)) = format.cite.number_delimiters() {
        let _ = write!(out, "{open}{number}");
        if let Some(separator) = pages_sep.filter(|_| !pages.is_empty()) {
            out.push_str(separator);
            out.push_str(pages);
        }
        out.push_str(close);
        return out;
    }
    match format.cite {
        Cite::Number { .. } => {}
        Cite::AuthorDate { year_sep, pages_sep } => {
            let _ = write!(out, "({}{year_sep}{}", citation_author(source, format), source.year);
            if !pages.is_empty() {
                out.push_str(pages_sep);
                out.push_str(pages);
            }
            out.push(')');
        }
        Cite::AuthorPage => {
            out.push('(');
            out.push_str(&citation_author(source, format));
            if !pages.is_empty() {
                out.push(' ');
                out.push_str(pages);
            }
            out.push(')');
        }
    }
    out
}

fn publication_type(source: &Source) -> &'static str {
    let kind = source.kind.as_str();
    let is = |expected| kind.eq_ignore_ascii_case(expected);
    if is("web") || is("website") {
        return "EB/OL";
    }
    match (!source.journal.is_empty() || is("article"), kind.is_empty() || is("book"), is("report"), !source.url.is_empty()) {
        (true, _, _, false) => "J",
        (true, _, _, true) => "J/OL",
        (_, true, _, false) => "M",
        (_, true, _, true) => "M/OL",
        (_, _, true, false) => "R",
        (_, _, true, true) => "R/OL",
        (_, _, _, false) => "Z",
        (_, _, _, true) => "Z/OL",
    }
}

/// Format a bibliography entry for a source, using its assigned number if the style requires one.
pub fn entry(source: &Source, style_name: &str, number: usize) -> String {
    let format = style(style_name);
    let authors = bibliography_author(source, &format.names);
    let fields = format.reference_fields(!source.journal.is_empty());
    let year = if source.year.is_empty() { "n.d." } else { &source.year };
    let mut output = String::with_capacity(authors.len().saturating_add(source.title.len()).saturating_add(48));
    for part in fields {
        let value: &str = match part.field {
            Field::Number => {
                append(&mut output, part.prefix);
                let _ = write!(output, "{number}");
                append(&mut output, part.suffix);
                continue;
            }
            Field::Imprint => {
                let (city, publisher) = (&source.city, &source.publisher);
                if !city.is_empty() && !publisher.is_empty() {
                    append(&mut output, part.prefix);
                    append(&mut output, city);
                    output.push_str(": ");
                    output.push_str(publisher);
                    append(&mut output, part.suffix);
                    continue;
                }
                if city.is_empty() { publisher } else { city }
            }
            Field::Names => &authors,
            Field::Title => &source.title,
            Field::Year => year,
            Field::Publisher => &source.publisher,
            Field::City => &source.city,
            Field::Journal => &source.journal,
            Field::Volume => &source.volume,
            Field::Pages => &source.pages,
            Field::Url => &source.url,
            Field::PublicationType => publication_type(source),
            Field::EndOfSentence => ".",
        };
        if !part.omit_if_empty || !value.is_empty() {
            append(&mut output, part.prefix);
            append(&mut output, value);
            append(&mut output, part.suffix);
        }
    }
    output
}

#[cfg(test)]
mod bibliography_tests {
    use super::*;

    #[test]
    fn formats_books_and_articles_in_each_style() {
        let book = Source {
            author: "Lucía García; Alex Wu".into(),
            title: "Canopy".into(),
            city: "Manila".into(),
            publisher: "Mabini Press".into(),
            year: "2026".into(),
            ..Source::default()
        };
        let journal = Source {
            corporate: " Research Group. ".into(),
            title: "Coasts.".into(),
            journal: "Maritime".into(),
            volume: "4".into(),
            pages: "7–12".into(),
            ..Source::default()
        };
        let gost =
            ("5. García L., Wu A. Canopy. – Manila : Mabini Press, 2026.", "5. Research Group. Coasts. // Maritime. – n.d. – Vol. 4. – P. 7–12.");
        let entries = [
            ("APA", ("García, L., & Wu, A. (2026). Canopy. Mabini Press.", "Research Group. (n.d.). Coasts. Maritime, 4, 7–12.")),
            ("Chicago", ("García, Lucía, and Alex Wu. 2026. Canopy. Manila: Mabini Press.", "Research Group. n.d. Coasts. Maritime, 4, 7–12.")),
            ("GB/T 7714", ("[5] GARCÍA L, WU A. Canopy[M]. Manila: Mabini Press, 2026.", "[5] Research Group. Coasts.[J]. Maritime, n.d., 4: 7–12.")),
            ("GOST (name sort)", gost),
            ("GOST (title sort)", gost),
            (
                "Harvard (Anglia)",
                ("García, L. and Wu, A., 2026. Canopy. Manila: Mabini Press.", "Research Group., n.d. Coasts. Maritime, 4, pp. 7–12."),
            ),
            ("IEEE", ("[5] L. García, A. Wu, “Canopy,” Manila: Mabini Press, 2026.", "[5] Research Group., “Coasts.,” Maritime, 4, 7–12, n.d.")),
            (
                "ISO 690 (author-date)",
                ("GARCÍA, Lucía and WU, Alex, 2026. Canopy. Manila: Mabini Press.", "Research Group., n.d. Coasts. Maritime, 4, 7–12."),
            ),
            (
                "ISO 690 (numerical)",
                ("5. GARCÍA, Lucía and WU, Alex. Canopy. Manila: Mabini Press, 2026.", "5. Research Group. Coasts. Maritime. n.d., 4, 7–12."),
            ),
            ("MLA", ("García, Lucía, et al. “Canopy.” Mabini Press, 2026.", "Research Group. “Coasts.” Maritime, 4, 7–12, n.d.")),
            (
                "SIST02",
                ("5) García, Lucía; Wu, Alex. Canopy. Manila, Mabini Press, 2026.", "5) Research Group. Coasts. Maritime. n.d., vol. 4, p. 7–12."),
            ),
            ("Turabian", ("García, Lucía, and Alex Wu. Canopy. Manila: Mabini Press, 2026.", "Research Group. “Coasts.” Maritime 4 (n.d.): 7–12.")),
        ];
        assert_eq!(entries.len(), super::super::styles::STYLES.len());
        for (name, (expected_book, expected_journal)) in entries {
            assert_eq!(entry(&book, name, 5), expected_book, "{name} book");
            assert_eq!(entry(&journal, name, 5), expected_journal, "{name} article");
        }
    }

    #[test]
    fn bibliography_fields_allow_partial_data_and_treat_urls_as_literal() {
        let record = Source { title: "Soil".into(), city: "Hilo".into(), url: "https://example.test/a?key=${Volume}".into(), ..Source::default() };
        assert_eq!(entry(&record, "Harvard", 1), "n.d. Soil. Hilo. Available at: <https://example.test/a?key=${Volume}>.");
        assert_eq!(entry(&record, "APA", 1), "(n.d.). Soil. https://example.test/a?key=${Volume}");
        assert_eq!(entry(&record, "GOST", 9), "9. Soil. – Hilo : n.d. – URL: https://example.test/a?key=${Volume}.");
    }

    #[test]
    fn reference_template_describes_the_typed_layout() {
        let apa = style("APA");
        assert_eq!(apa.reference_template(false), "?[${Names}. ](${Year}). ${Title}.?[ ${Publisher}.]?[ ${Url}]");
        assert_eq!(apa.reference_template(true), "?[${Names}. ](${Year}). ${Title}. ${Journal}?[, ${Volume}]?[, ${Pages}].?[ ${Url}]");
        assert_eq!(apa.bibliography_heading(), "References");
    }
}
