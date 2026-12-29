//! Word source manager import. Consume one bibliography record at a time.
use crate::{DocxError, Sources};
use document::Source;
use std::collections::HashSet;
use xml_tree::{Canonical, El, Local, Options};

pub const MAX_SOURCES: usize = 10_000;
const VOCAB: &[(&str, &str)] = &[
    ("b", "http://schemas.openxmlformats.org/officeDocument/2006/bibliography"),
    ("b", "http://purl.oclc.org/ooxml/officeDocument/bibliography"),
    ("b", "http://schemas.microsoft.com/office/word/2004/10/bibliography"),
];
fn text(e: &El, key: &str) -> String {
    e.child_text(Local(key)).unwrap_or_default().into_owned()
}
fn people(group: &El) -> String {
    let listed = group.children(Local("NameList")).flat_map(|list| list.children(Local("Person")));
    let direct = group.children(Local("Person"));
    let mut names = String::new();
    let mut add = |p: &El| {
        let family = text(p, "Last");
        let given = text(p, "First");
        if family.is_empty() && given.is_empty() {
            return;
        }
        if !names.is_empty() {
            names.push_str("; ");
        }
        names.push_str(&family);
        if !given.is_empty() {
            names.push_str(", ");
            names.push_str(&given);
            let middle = text(p, "Middle");
            if !middle.is_empty() {
                names.push(' ');
                names.push_str(&middle);
            }
        }
    };
    let mut iter = listed.peekable();
    if iter.peek().is_none() {
        direct.for_each(add);
    } else {
        iter.for_each(&mut add);
    }
    names
}
fn contribution(record: &El, job: &str) -> String {
    let mut result = String::new();
    for role in record.children(Local("Author")).flat_map(|a| a.children(Local(job))) {
        let name = people(role);
        if !name.is_empty() {
            if !result.is_empty() {
                result.push_str("; ");
            }
            result.push_str(&name);
        }
    }
    if result.is_empty()
        && let Some(group) = record.child(Local(job))
    {
        return people(group);
    }
    result
}
fn source(e: &El) -> Source {
    let get = |name| text(e, name);
    let primary = e.child(Local("Author"));
    let role = primary.and_then(|a| a.child(Local("Author")));
    let mut author = role.map(people).unwrap_or_default();
    if author.is_empty() {
        author = primary.map(people).unwrap_or_default();
    }
    let corporate = role.map(|a| text(a, "Corporate").trim().to_owned()).unwrap_or_default();
    let mut accessed = get("Accessed");
    if accessed.is_empty() {
        for field in ["YearAccessed", "MonthAccessed", "DayAccessed"] {
            let part = get(field);
            if part.is_empty() {
                break;
            }
            if !accessed.is_empty() {
                accessed.push('-');
            }
            accessed.push_str(&part);
        }
    }
    let name = get("SourceType").trim().to_ascii_lowercase();
    let kind = match name.as_str() {
        "" => "book",
        "booksection" => "bookSection",
        "journalarticle" => "article",
        "articleinaperiodical" => "periodical",
        "internetsite" | "documentfrominternetsite" => "website",
        "conferenceproceedings" => "conference",
        "misc" => "other",
        value => value,
    }
    .to_owned();
    let mut doi = get("DOI");
    if doi.is_empty() {
        doi = get("StandardNumber");
    }
    Source {
        author,
        corporate,
        accessed,
        kind,
        doi,
        editor: contribution(e, "Editor"),
        translator: contribution(e, "Translator"),
        tag: get("Tag"),
        title: get("Title"),
        year: get("Year"),
        publisher: get("Publisher"),
        city: get("City"),
        journal: get("JournalName"),
        volume: get("Volume"),
        pages: get("Pages"),
        url: get("URL"),
        edition: get("Edition"),
        issue: get("Issue"),
        month: get("Month"),
        day: get("Day"),
    }
}
pub fn read_sources(data: &[u8]) -> Result<Sources, DocxError> {
    let mut list = Vec::new();
    let summary = visit_sources(data, |record| list.push(record))?;
    Ok(Sources { sources: list, style: summary.style, skipped: summary.skipped })
}

/// Parse one entry at a time. The summary reports the number of emitted
/// records and the source style. A later parse error can follow valid entries.
pub fn visit_sources(data: &[u8], mut emit: impl FnMut(Source)) -> Result<Sources<usize>, DocxError> {
    let ns = Canonical::new(VOCAB);
    let mut tags = HashSet::new();
    let mut pairs = HashSet::new();
    let mut sources = 0usize;
    let mut seen = 0usize;
    let root = Options { doctype: xml_tree::Doctype::Reject, ..Options::canonical(&ns).strict() }
        .parse_children::<xml_tree::Error>(data, 1, "b:Sources", "b:Source", |e| {
            seen += 1;
            if sources >= MAX_SOURCES {
                return Ok(());
            }
            let item = source(&e);
            let insert = if item.tag.is_empty() {
                let first = [&item.author, &item.corporate, &item.editor, &item.translator]
                    .into_iter()
                    .find(|name| !name.is_empty())
                    .cloned()
                    .unwrap_or_default();
                (!first.is_empty() || !item.title.is_empty()) && pairs.insert((item.title.clone(), first))
            } else {
                tags.insert(item.tag.clone())
            };
            if insert {
                sources += 1;
                emit(item);
            }
            Ok(())
        })
        .map_err(|e| DocxError::Xml(e.to_string()))?;
    if root.name != "b:Sources" {
        return Err(DocxError::NotWord("Expected a Word bibliography".into()));
    }
    let style = root.attr_local("StyleName").map(str::trim).filter(|v| !v.is_empty()).map(|v| v.chars().take(64).collect());
    Ok(Sources { style, sources, skipped: seen - sources })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contributor_and_identity_parity() {
        for &(_, ns) in VOCAB {
            let xml = format!(
                r#"<x:Sources xmlns:x="{ns}" StyleName=" APA "><x:Source><x:Tag>A</x:Tag><x:SourceType>BookSection</x:SourceType><x:Author><x:Author><x:NameList><x:Person><x:Last>Lim</x:Last><x:First>Pat</x:First></x:Person></x:NameList></x:Author></x:Author></x:Source><x:Source><x:Tag>A</x:Tag></x:Source><x:Source><x:Title>Reference</x:Title><x:YearAccessed>2022</x:YearAccessed></x:Source></x:Sources>"#
            );
            let new = read_sources(xml.as_bytes()).unwrap();
            assert_eq!(new.sources.len(), 2);
            assert_eq!(new.sources[0].author, "Lim, Pat");
            assert_eq!(new.style.as_deref(), Some("APA"));
            assert_eq!(new.sources[0].tag, "A");
            assert_eq!(new.sources[0].kind, "bookSection");
            assert_eq!(new.sources[1].title, "Reference");
            assert_eq!(new.sources[1].accessed, "2022");
            assert!(new.sources[1].tag.is_empty());
        }
        assert!(read_sources(b"<Sources/>").is_err());
    }
}

#[test]
fn duplicate_references_are_counted_without_emitting_a_second_record() {
    let xml=br#"<b:Sources xmlns:b="http://schemas.openxmlformats.org/officeDocument/2006/bibliography"><b:Source><b:Tag>same</b:Tag></b:Source><b:Source><b:Tag>same</b:Tag></b:Source></b:Sources>"#;
    let records = read_sources(xml).unwrap();
    assert_eq!((records.sources.len(), records.skipped), (1, 1));
}
