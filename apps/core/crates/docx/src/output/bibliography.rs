//! A bibliography lives in a custom XML store. The store's own properties
//! are linked from the item, while the document refers to the item itself.
use super::*;
use document::Source;

const BIB: &str = "http://schemas.openxmlformats.org/officeDocument/2006/bibliography";
const STORE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/customXml";

pub(crate) const APA6: &str = "skaf:bibliography.apa6";
const SIXTH: &str = r"\APASixthEditionOfficeOnline.xsl";
pub(crate) const STORE_ID: &str = "skaf:bibliography.store-id";
fn valid_id(id: &str) -> bool {
    id.len() == 38
        && id.bytes().enumerate().all(|(i, b)| match i {
            0 => b == b'{',
            37 => b == b'}',
            9 | 14 | 19 | 24 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Word templates often carry a blank bibliography with a unique data store.
/// Recognize the complete record before reducing it to its ID and style.
pub(crate) fn blank_store(xml: &[u8], style: &str) -> Option<bool> {
    use xml_tree::{Doctype, Options};
    let options = Options { doctype: Doctype::Reject, ..Options::default().strict() };
    let root = options.parse(xml).ok()?;
    let sixth = style == "APA" && root.attr("Version") == Some("6") && root.attr("SelectedStyle") == Some(SIXTH);
    if root.name != "b:Sources"
        || root.elements().next().is_some()
        || !root.text().trim().is_empty()
        || root.attrs.len() != 4 + usize::from(sixth)
        || root.attr("xmlns:b")? != BIB
        || root.attr("xmlns")? != BIB
        || root.attr("StyleName")? != style
        || !sixth && root.attr("SelectedStyle")?.trim_start_matches(['/', '\\']) != format!("{style}.XSL")
    {
        return None;
    }
    Some(sixth)
}
pub(crate) fn store_id(props: &[u8]) -> Option<String> {
    use xml_tree::{Doctype, El, Options};
    let options = Options { doctype: Doctype::Reject, ..Options::default().strict() };
    fn child<'a>(node: &'a El, name: &str) -> Option<&'a El> {
        let mut it = node.elements();
        let first = it.next()?;
        (node.text().trim().is_empty() && first.name == name && it.next().is_none()).then_some(first)
    }
    let info = options.parse(props).ok()?;
    let refs = child(&info, "ds:schemaRefs")?;
    let entry = child(refs, "ds:schemaRef")?;
    let id = info.attr("ds:itemID")?;
    (info.name == "ds:datastoreItem"
        && info.attrs.len() == 2
        && info.attr("xmlns:ds")? == STORE
        && valid_id(id)
        && refs.attrs.is_empty()
        && entry.attrs.len() == 1
        && entry.attr("ds:uri")? == BIB
        && entry.elements().next().is_none()
        && entry.text().trim().is_empty())
    .then(|| id.to_owned())
}

fn leaf(xml: &mut Xml, key: &str, value: &str) {
    if !value.is_empty() {
        xml.tag(key).text(value)
    }
}

fn people(xml: &mut Xml, role: &str, list: &str, company: &str) -> Option<()> {
    if list.is_empty() && company.is_empty() {
        return Some(());
    }
    xml.open(role, &[]);
    if company.is_empty() {
        xml.open("b:NameList", &[]);
        for person in list.split("; ") {
            let (surname, given) = person.split_once(", ").unwrap_or((person, ""));
            if surname.is_empty() || surname.contains(';') || given.contains(';') {
                return None;
            }
            xml.open("b:Person", &[]);
            leaf(xml, "b:Last", surname);
            let (first, middle) = given.split_once(' ').unwrap_or((given, ""));
            leaf(xml, "b:First", first);
            leaf(xml, "b:Middle", middle);
            xml.close();
        }
        xml.close();
    } else {
        leaf(xml, "b:Corporate", company);
    }
    xml.close();
    Some(())
}

fn record(xml: &mut Xml, source: &Source) -> Option<()> {
    let kind = match source.kind.as_str() {
        "" | "book" => "Book",
        "bookSection" => "BookSection",
        "article" => "JournalArticle",
        "periodical" => "ArticleInAPeriodical",
        "website" => "InternetSite",
        "conference" => "ConferenceProceedings",
        "other" => "Misc",
        "report" => "Report",
        "patent" => "Patent",
        "case" => "Case",
        _ => return None,
    };
    xml.open("b:Source", &[]);
    leaf(xml, "b:Tag", &source.tag);
    leaf(xml, "b:SourceType", kind);
    if !source.author.is_empty() || !source.editor.is_empty() || !source.translator.is_empty() || !source.corporate.is_empty() {
        xml.open("b:Author", &[]);
        people(xml, "b:Author", &source.author, &source.corporate)?;
        people(xml, "b:Editor", &source.editor, "")?;
        people(xml, "b:Translator", &source.translator, "")?;
        xml.close();
    }
    for (name, value) in [
        ("b:Title", &source.title),
        ("b:JournalName", &source.journal),
        ("b:Year", &source.year),
        ("b:Month", &source.month),
        ("b:Day", &source.day),
        ("b:City", &source.city),
        ("b:Publisher", &source.publisher),
        ("b:Pages", &source.pages),
        ("b:Volume", &source.volume),
        ("b:Issue", &source.issue),
        ("b:Edition", &source.edition),
        ("b:URL", &source.url),
        ("b:DOI", &source.doi),
        ("b:StandardNumber", &source.doi),
    ] {
        leaf(xml, name, value)
    }
    for (tag, part) in ["b:YearAccessed", "b:MonthAccessed", "b:DayAccessed"].into_iter().zip(source.accessed.split('-')) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        leaf(xml, tag, part);
    }
    leaf(xml, "b:Accessed", &source.accessed);
    xml.close();
    Some(())
}

pub(super) fn attach(doc: &Document, pkg: &mut PackageOut, main: &mut RelsOut) -> Option<()> {
    let style = doc.settings.bib_style.as_deref();
    if doc.sources.is_empty() && style.is_none() {
        return Some(());
    }
    let (data, props) = serialize(doc)?;
    let mut own = RelsOut::default();
    own.add("customXmlProps", "itemProps1.xml", false);
    main.add("customXml", "../customXml/item1.xml", false);
    pkg.rels("customXml/item1.xml", &own);
    pkg.raw("customXml/item1.xml", data);
    pkg.xml_part("customXml/itemProps1.xml", "application/vnd.openxmlformats-officedocument.customXmlProperties+xml", props);
    Some(())
}

pub(crate) fn serialize(doc: &Document) -> Option<(Vec<u8>, Vec<u8>)> {
    if doc.sources.len() > crate::MAX_SOURCES {
        return None;
    }
    let label = doc.settings.bib_style.as_deref().unwrap_or("APA");
    if label.is_empty() || label.len() > 128 || !label.chars().all(|ch| ch.is_alphanumeric() || " ()-".contains(ch)) {
        return None;
    }
    let mut data = Xml::document();
    let sixth = label == "APA" && doc.passthrough.contains_key(APA6);
    let root = data.tag("b:Sources").attr("xmlns:b", BIB).attr("xmlns", BIB).attr("StyleName", label);
    if sixth {
        root.attr("SelectedStyle", SIXTH).attr("Version", "6").open();
    } else {
        root.attr("SelectedStyle", format_args!(r"\{label}.XSL")).open();
    }
    let mut tags = HashSet::with_capacity(doc.sources.len());
    for entry in &doc.sources {
        if entry.tag.is_empty() || !tags.insert(&entry.tag) {
            return None;
        }
        record(&mut data, entry)?;
    }
    data.close();
    let mut props = Xml::document();
    let id = match doc.passthrough.get(STORE_ID) {
        Some(raw) => {
            let id = std::str::from_utf8(raw).ok()?;
            if !valid_id(id) {
                return None;
            }
            id
        }
        None => "{3858D733-B354-4F7A-B85A-56A350879ABB}",
    };
    props.open("ds:datastoreItem", &[("xmlns:ds", STORE), ("ds:itemID", id)]);
    props.open("ds:schemaRefs", &[]);
    props.empty("ds:schemaRef", &[("ds:uri", BIB)]);
    props.close();
    props.close();
    Some((data.into_bytes(), props.into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{Path, StoryRef, para_block};
    #[test]
    fn sources_and_multiline_fields_reopen_without_losing_contributors() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut doc = Document::new();
        doc.settings.bib_style = Some("APA".into());
        doc.sources = vec![
            Source {
                tag: "A25".into(),
                kind: "article".into(),
                title: "Ice & snow".into(),
                author: "Doe, A; Ross, Ana".into(),
                editor: "Lin, Em".into(),
                translator: "Lee, Lin".into(),
                accessed: "2025-07-01".into(),
                doi: "10.1/test".into(),
                ..Default::default()
            },
            Source { tag: "B".into(), kind: "book".into(), corporate: "The Press".into(), ..Default::default() },
        ];
        let mut start = Paragraph::default();
        start.push_object(
            InlineObject::FieldStart { form: String::new(), instr: "ADDIN TEST {}".into(), locked: true, dirty: false },
            &Default::default(),
        );
        start.push_text("A", &CharProps { italic: Some(true), ..Default::default() });
        let mut end = Paragraph::with_text("B", Default::default());
        end.push_object(InlineObject::FieldEnd, &Default::default());
        doc.body = vec![para_block(start), para_block(end)];
        let data = write_as(&doc, Flavor::Document)?.ok_or("unexpected fallback")?;
        let again = crate::read(&data)?;
        assert_eq!(again.settings.bib_style, doc.settings.bib_style);
        assert_eq!(again.sources, doc.sources);
        let ranges = again.field_ranges(StoryRef::Body);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].instr, "ADDIN TEST {}");
        assert_eq!(ranges[0].end.path, Path::top(1));
        Ok(())
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    #[test]
    fn template_store_identity_survives_adding_a_source() {
        let mut model = Document::from_text("Bibliography");
        let id = "{503ABAD3-F633-42A4-93A9-BAE112BA26D3}";
        model.settings.bib_style = Some("APA".into());
        model.passthrough.insert(STORE_ID.into(), std::sync::Arc::new(id.as_bytes().to_vec()));
        for pass in 0..2 {
            let package = crate::output::write_as(&model, crate::Flavor::Document).unwrap().unwrap();
            model = crate::input::read_with_options(&package, &Default::default()).unwrap();
            assert_eq!(model.passthrough[STORE_ID].as_slice(), id.as_bytes());
            assert_eq!(model.sources.len(), pass);
            if pass == 0 {
                model.sources.push(Source { tag: "LocalSource".into(), title: "A study".into(), kind: "book".into(), ..Default::default() });
            }
        }
        assert_eq!(model.sources[0].title, "A study");
        model.passthrough.insert(STORE_ID.into(), std::sync::Arc::new(b"not-a-guid".to_vec()));
        assert!(serialize(&model).is_none());
    }
}
