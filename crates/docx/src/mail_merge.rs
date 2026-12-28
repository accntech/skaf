//! Word mail merge source links. The codec never opens external sources.
use std::{collections::BTreeMap, sync::Arc};

use document::{Document, interop::SETTINGS_ORIG};
use opc::{ContentTypes, LazyPackage, PackageOut, Rels, RelsOut};
use xml_tree::{Canonical, Doctype, El, Options};

use crate::setting_parts::{parse, target, valid_target};

const DATA: &str = "skaf:settings.mail-source";
const ODSO: &str = "skaf:settings.odso-source";
const SHEET: &str = "skaf:settings.mail-sheet";
const EDITED: &str = "skaf:settings.mail-edited";
const RECIPIENTS: &str = "skaf:settings.mail-recipients";
const RECIPIENTS_MS: &str = "skaf:settings.mail-recipients-ms";
const RECIPIENTS_PART: &str = "word/recipientData.xml";
const RECIPIENTS_CT: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.mailMergeRecipientData+xml";
const RECIPIENTS_MS_CT: &str = "application/vnd.ms-word.mailMergeRecipientData+xml";
const SOURCE_REL: &str = "mailMergeSource";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Source {
    /// The external relationship target, usually a file URI.
    pub target: String,
    pub sheet: Option<String>,
}

/// Read a source without opening it. A native data source may have two links.
pub fn source(doc: &Document) -> Option<Source> {
    let read = |key| std::str::from_utf8(doc.passthrough.get(key)?).ok();
    if edited(doc) {
        return Some(Source { target: read(DATA)?.to_owned(), sheet: read(SHEET).map(str::to_owned) });
    }
    let data = read(DATA);
    let odso = read(ODSO);
    let default = data.or(odso)?;
    let settings = doc.passthrough.get(SETTINGS_ORIG).and_then(|bytes| parse(bytes));
    let imported = settings.as_ref().and_then(|root| root.child("w:mailMerge"));
    let native = imported.and_then(|merge| merge.child_attr("w:dataType", "w:val")) == Some("native");
    let target = if native { odso.unwrap_or(default) } else { default };
    Some(Source { target: target.to_owned(), sheet: imported.and_then(imported_sheet) })
}

/// Set a new file connection or clear the mail merge settings for a finished batch.
pub fn set_source(doc: &mut Document, source: Option<&Source>) {
    let Some(source) = source else {
        for key in [DATA, ODSO, SHEET, RECIPIENTS, RECIPIENTS_MS] {
            doc.passthrough.remove(key);
        }
        if doc.passthrough.contains_key(SETTINGS_ORIG) {
            doc.passthrough.insert(EDITED.into(), Arc::new(Vec::new()));
        }
        return;
    };
    if !valid_target(&source.target) {
        return;
    }
    doc.passthrough.insert(EDITED.into(), Arc::new(Vec::new()));
    doc.passthrough.insert(DATA.into(), Arc::new(source.target.as_bytes().to_vec()));
    doc.passthrough.remove(ODSO);
    doc.passthrough.remove(SHEET);
    doc.passthrough.remove(RECIPIENTS);
    doc.passthrough.remove(RECIPIENTS_MS);
    if let Some(sheet) = &source.sheet {
        doc.passthrough.insert(SHEET.into(), Arc::new(sheet.as_bytes().to_vec()));
    }
}

fn imported_sheet(merge: &El) -> Option<String> {
    let odso = merge.child("w:odso").and_then(|odso| odso.child_attr("w:table", "w:val"));
    if let Some(sheet) = odso.and_then(|table| table.strip_suffix('$')).filter(|sheet| !sheet.is_empty()) {
        return Some(sheet.to_owned());
    }
    let query = merge.child_attr("w:query", "w:val")?.trim();
    // Read only the worksheet name from a plain SELECT-all query. Never run it.
    let prefix = "SELECT * FROM ";
    let (keyword, table) = query.split_at_checked(prefix.len())?;
    if !keyword.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let (start, end) = match table.as_bytes().first()? {
        b'`' => ('`', '`'),
        b'[' => ('[', ']'),
        _ => return None,
    };
    let sheet = table.strip_prefix(start)?.strip_suffix(end)?.strip_suffix('$')?;
    let mut characters = sheet.chars();
    let mut name = String::with_capacity(sheet.len());
    while let Some(character) = characters.next() {
        if character == end && characters.next() != Some(end) {
            return None;
        }
        name.push(character);
    }
    (!name.is_empty()).then_some(name)
}

pub(crate) fn is_key(key: &str) -> bool {
    matches!(key, DATA | ODSO | SHEET | EDITED | RECIPIENTS | RECIPIENTS_MS)
}

pub(crate) fn edited(doc: &Document) -> bool {
    doc.passthrough.contains_key(EDITED)
}

pub(crate) fn capture(passthrough: &mut BTreeMap<String, Arc<Vec<u8>>>, merge: &El, links: &Rels) -> Option<()> {
    if let Some(node) = merge.child("w:dataSource") {
        let link = target(links, node, SOURCE_REL)?;
        passthrough.insert(DATA.into(), Arc::new(link.as_bytes().to_vec()));
    }
    if let Some(node) = merge.child("w:odso").and_then(|odso| odso.child("w:src")) {
        let link = target(links, node, SOURCE_REL)?;
        passthrough.insert(ODSO.into(), Arc::new(link.as_bytes().to_vec()));
    }
    Some(())
}

fn recipient_relation(kind: &str) -> bool {
    matches!(kind, "recipientData" | "mailMergeRecipientData")
}

pub(crate) fn load_recipients(
    doc: &mut Document,
    package: &mut LazyPackage<'_>,
    settings: Option<&[u8]>,
    links: &Rels,
    types: Option<&ContentTypes>,
) -> Option<Option<String>> {
    let mut internal = links.list.iter().filter(|link| !link.external);
    let Some(link) = internal.next() else { return Some(None) };
    if internal.next().is_some() || !recipient_relation(link.kind()) {
        return None;
    }
    let root = parse(settings?)?;
    let odso = root.child("w:mailMerge")?.child("w:odso")?;
    let id = odso.child_attr("w:recipientData", "r:id")?;
    if !links.by_id(id).is_some_and(|edge| std::ptr::eq(edge, link)) || !package.rels(&link.target).ok()?.list.is_empty() {
        return None;
    }
    let key = match types?.of(&link.target)? {
        RECIPIENTS_CT => RECIPIENTS,
        RECIPIENTS_MS_CT => RECIPIENTS_MS,
        _ => return None,
    };
    let bytes = package.read_limited(&link.target, 4 << 20).ok()??;
    let names = Canonical::new(&[
        ("w", "http://schemas.openxmlformats.org/wordprocessingml/2006/main"),
        ("ws", "http://purl.oclc.org/ooxml/wordprocessingml/main"),
        ("wne", "http://schemas.microsoft.com/office/word/2006/wordml"),
    ]);
    let parsed = Options { doctype: Doctype::Reject, ..Options::canonical(&names).strict() }.parse(&bytes).ok()?;
    if !matches!(parsed.name.as_str(), "w:recipients" | "ws:recipients" | "wne:recipients") {
        return None;
    }
    doc.passthrough.insert(key.into(), Arc::new(bytes));
    Some(Some(link.target.clone()))
}

pub(crate) fn write_recipients(doc: &Document, package: &mut PackageOut) {
    for (key, content_type) in [(RECIPIENTS, RECIPIENTS_CT), (RECIPIENTS_MS, RECIPIENTS_MS_CT)] {
        if let Some(data) = doc.passthrough.get(key) {
            package.typed_shared(RECIPIENTS_PART, content_type, Arc::clone(data));
        }
    }
}

pub(crate) fn rebind(doc: &Document, merge: &mut El, links: &mut RelsOut) -> Option<()> {
    let mut bind = |key, node: &mut El| {
        let link = std::str::from_utf8(doc.passthrough.get(key)?).ok()?;
        if !valid_target(link) {
            return None;
        }
        node.set_attr("r:id", links.add(SOURCE_REL, link, true));
        Some(())
    };
    if let Some(node) = merge.child_mut("w:dataSource") {
        bind(DATA, node)?;
    }
    if let Some(odso) = merge.child_mut("w:odso") {
        if let Some(node) = odso.child_mut("w:src") {
            bind(ODSO, node)?;
        }
        if let Some(node) = odso.child_mut("w:recipientData") {
            if !(doc.passthrough.contains_key(RECIPIENTS) || doc.passthrough.contains_key(RECIPIENTS_MS)) {
                return None;
            }
            node.set_attr("r:id", links.add("recipientData", opc::file_of(RECIPIENTS_PART), false));
        }
    }
    Some(())
}

fn value(name: &str, value: impl ToString) -> El {
    let mut node = El::new(name);
    node.set_attr("w:val", value);
    node
}

pub(crate) fn settings(doc: &Document, links: &mut RelsOut) -> Option<El> {
    let source = source(doc)?;
    let mut merge = El::new("w:mailMerge");
    merge.push(value("w:mainDocumentType", "formLetters"));
    let csv = source.target.to_ascii_lowercase().ends_with(".csv");
    if csv {
        merge.push(El::new("w:linkToQuery"));
    }
    merge.push(value("w:dataType", if csv { "textFile" } else { "spreadsheet" }));
    let table = source.sheet.as_deref().filter(|sheet| !sheet.is_empty()).map(|sheet| format!("{sheet}$"));
    if let Some(table) = &table {
        merge.push(value("w:query", format!("SELECT * FROM `{}`", table.replace('`', "``"))));
    }
    let relationship = links.add(SOURCE_REL, &source.target, true);
    let mut data = El::new("w:dataSource");
    data.set_attr("r:id", &relationship);
    merge.push(data);

    if !csv {
        let mut odso = El::new("w:odso");
        if let Some(table) = table {
            odso.push(value("w:table", table));
        }
        let mut src = El::new("w:src");
        src.set_attr("r:id", relationship);
        odso.push(src);
        odso.push(value("w:type", "native"));
        odso.push(value("w:fHdr", 1));
        merge.push(odso);
    }
    Some(merge)
}
