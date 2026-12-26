//! Distinguish bad packages from valid documents with unsupported records.
//! Only called on a failed native import in builds without the other reader.
use crate::DocxError;
use skaf_docs_opc::{LazyPackage, Limits};
use skaf_docs_xml::{Doctype, Options};

fn archive_error(error: skaf_docs_opc::Error) -> DocxError {
    if error.is_limit() { DocxError::Limit(error.to_string()) } else { DocxError::Zip(error.to_string()) }
}

pub(super) fn classify(bytes: &[u8]) -> DocxError {
    let mut archive = match LazyPackage::open(bytes, &Limits::new(512, 32 << 20, 64 << 20)) {
        Err(err) => return archive_error(err),
        Ok(pkg) => pkg,
    };
    let links = match archive.rels("") {
        Ok(links) => links,
        Err(err) => return archive_error(err),
    };
    let main = match links.first("officeDocument") {
        Some(link) if link.external => return DocxError::NotWord("external main document".into()),
        Some(link) => link.target.as_str(),
        None => "word/document.xml",
    };
    let data = match archive.read(main) {
        Ok(Some(xml)) => xml,
        Ok(None) => return DocxError::MissingPart(main.to_owned()),
        Err(err) => return archive_error(err),
    };
    // Release each paragraph and table at its end tag. Do not try to open
    // external data, import chunks again or return a partially parsed story.
    let options = Options { doctype: Doctype::Reject, ..Options::local().strict() };
    match options.parse_matching_children::<skaf_docs_xml::Error>(&data, 2, "body", |_| true, |_| Ok(())) {
        Err(err) if err.is_limit() => DocxError::Limit(err.to_string()),
        Err(err) => DocxError::Xml(err.to_string()),
        Ok(root) if root.name != "document" || root.child("body").is_none() => DocxError::NotWord(main.to_owned()),
        Ok(_) => DocxError::Unsupported("open"),
    }
}
