//! Map known Strict identifiers when retaining XML in a Transitional package.
use skaf_docs_xml::{Doctype, El, Options};
use std::borrow::Cow;
// The writer emits Transitional OOXML. Change only the known namespace
// declarations on the element. The same strings in prose stay intact.
pub(super) fn declarations(root: &mut El) {
    for (key, uri) in &mut root.attrs {
        if !key.starts_with("xmlns:") && key != "xmlns" {
            continue;
        }
        let replacement = match uri.as_str() {
            "http://purl.oclc.org/ooxml/wordprocessingml/main" => "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://purl.oclc.org/ooxml/officeDocument/math" => "http://schemas.openxmlformats.org/officeDocument/2006/math",
            "http://purl.oclc.org/ooxml/officeDocument/relationships" => "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://purl.oclc.org/ooxml/schemaLibrary/main" => "http://schemas.openxmlformats.org/schemaLibrary/2006/main",
            "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing" => "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
            "http://purl.oclc.org/ooxml/drawingml/main" => "http://schemas.openxmlformats.org/drawingml/2006/main",
            "http://purl.oclc.org/ooxml/drawingml/chart" => "http://schemas.openxmlformats.org/drawingml/2006/chart",
            "http://purl.oclc.org/ooxml/drawingml/picture" => "http://schemas.openxmlformats.org/drawingml/2006/picture",
            _ => continue,
        };
        *uri = replacement.into();
    }
}

pub(super) fn relationship(ty: &str) -> Cow<'_, str> {
    match ty.strip_prefix("http://purl.oclc.org/ooxml/officeDocument/relationships/") {
        Some(kind @ ("webSettings" | "font" | "fontTable")) => {
            Cow::Owned(format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"))
        }
        _ => Cow::Borrowed(ty),
    }
}

// Only apply to known Word and chart XML, never to user XML stores or binaries.
pub(super) fn retained(data: Vec<u8>) -> Option<Vec<u8>> {
    let Ok(xml) = std::str::from_utf8(&data) else { return Some(data) };
    if !xml.contains("http://purl.oclc.org/ooxml/") {
        return Some(data);
    }
    let mut root =
        Options { doctype: Doctype::Reject, comments: true, pis: true, cdata: true, drop_blank_text: false, ..Options::default().strict() }
            .parse(&data)
            .ok()?;
    fn visit(node: &mut El) {
        declarations(node);
        for child in node.elements_mut() {
            visit(child)
        }
    }
    visit(&mut root);
    Some(root.to_xml().into_bytes())
}
#[cfg(test)]
mod tests {
    #[test]
    fn a_namespace_uri_can_also_be_user_content() {
        let uri = "http://purl.oclc.org/ooxml/drawingml/chart";
        let doc = format!(r#"<c:chartSpace xmlns:c="{uri}" title="{uri}"><c:t>{uri}</c:t></c:chartSpace>"#);
        let out = String::from_utf8(super::retained(doc.into_bytes()).unwrap()).unwrap();
        assert_eq!(out.matches(uri).count(), 2);
        assert!(out.contains("http://schemas.openxmlformats.org/drawingml/2006/chart"));
    }
}
