//! PDF/A identification and document information in bounded XMP packets.

use std::fmt::Write as _;
use std::rc::Rc;

use craft_pdf::cos::Document;
use craft_xml::El;

pub(crate) const MAX_XMP_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const PDFA_ID: &str = "http://www.aiim.org/pdfa/ns/id/";
pub(crate) const PDFUA_ID: &str = "http://www.aiim.org/pdfua/ns/id/";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Clone)]
pub(crate) struct NsScope<'a>(Option<Rc<NamespaceFrame<'a>>>);

struct NamespaceFrame<'a> {
    local: Vec<(&'a str, &'a str)>,
    parent: NsScope<'a>,
}

impl<'a> NsScope<'a> {
    pub(crate) fn root() -> Self {
        Self(None)
    }

    pub(crate) fn child(&self, element: &'a El) -> Self {
        let mut definitions = element.ns_decls();
        let Some(first) = definitions.next() else { return self.clone() };
        Self(Some(Rc::new(NamespaceFrame { local: std::iter::once(first).chain(definitions).collect(), parent: self.clone() })))
    }

    fn namespace(&self, prefix: &str) -> Option<&'a str> {
        let mut current = self.0.as_deref();
        while let Some(frame) = current {
            if let Some((_, uri)) = frame.local.iter().rev().find(|(name, _)| *name == prefix) {
                return (!uri.is_empty()).then_some(*uri);
            }
            current = frame.parent.0.as_deref();
        }
        (prefix == "xml").then_some(XML)
    }

    pub(crate) fn el_ns(&self, element: &El) -> Option<&'a str> {
        self.namespace(element.prefix())
    }

    pub(crate) fn attr_ns(&self, attribute: &str) -> Option<&'a str> {
        let (prefix, _) = attribute.split_once(':')?;
        if prefix == "xmlns" { None } else { self.namespace(prefix) }
    }

    pub(crate) fn attr(&self, element: &'a El, ns: &str, local: &str) -> Option<&'a str> {
        element.attrs.iter().find_map(|(name, value)| {
            let (_, local_name) = name.split_once(':')?;
            (local_name == local && self.attr_ns(name) == Some(ns)).then_some(value.as_str())
        })
    }

    pub(crate) fn is(&self, element: &El, ns: &str, local: &str) -> bool {
        element.local() == local && self.el_ns(element) == Some(ns)
    }
}

pub(crate) struct Packet<'a> {
    source: &'a str,
    tree: Option<El>,
}

impl<'a> Packet<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        Self { source, tree: parse(source) }
    }

    pub(crate) fn identifier(&self, namespace: &str, local: &str) -> Option<String> {
        if self.source.len() > MAX_XMP_BYTES {
            return None;
        }
        if let Some(tree) = &self.tree
            && let Ok(result) = find_identifier(tree, namespace, local)
        {
            return result;
        }
        let prefix = match namespace {
            PDFA_ID => "pdfaid",
            PDFUA_ID => "pdfuaid",
            _ => return None,
        };
        value(self.source, &format!("{prefix}:{local}"))
    }
}

fn find_identifier(tree: &El, uri: &str, field: &str) -> Result<Option<String>, ()> {
    let mut descendants = Vec::new();
    let mut element = Some((tree, NsScope::root().child(tree)));
    loop {
        if let Some((node, namespace)) = element.take() {
            let declared = |prefix: &str| prefix.is_empty() || matches!(prefix, "xml" | "xmlns") || namespace.namespace(prefix).is_some();
            if !declared(node.prefix()) || node.attrs.iter().any(|(name, _)| name.split_once(':').is_some_and(|(prefix, _)| !declared(prefix))) {
                return Err(());
            }
            if let Some(found) = namespace.attr(node, uri, field) {
                return Ok(Some(found.trim().to_string()));
            }
            if namespace.is(node, uri, field) {
                return Ok(Some(node.text().trim().to_string()));
            }
            descendants.push((node.elements(), namespace));
        }
        while let Some((children, parent)) = descendants.last_mut() {
            if let Some(child) = children.next() {
                element = Some((child, parent.child(child)));
                break;
            }
            descendants.pop();
        }
        if element.is_none() {
            return Ok(None);
        }
    }
}

pub(crate) fn parse(xmp: &str) -> Option<El> {
    if xmp.len() > MAX_XMP_BYTES || !within_limits(xmp.as_bytes()) {
        return None;
    }
    let limits = craft_xml::Limits { max_depth: 1024, max_nodes: 100_000, max_attrs_total: 4096, ..craft_xml::Limits::DEFAULT };
    let options = craft_xml::Options { doctype: craft_xml::Doctype::Reject, ..craft_xml::Options::default() };
    options.strict().with_limits(limits).parse(xmp.as_bytes()).ok()
}

fn within_limits(mut bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut attributes = 0;
    while let Some(start) = bytes.iter().position(|&byte| byte == b'<') {
        bytes = &bytes[start + 1..];
        let delimiter: Option<&[u8]> = if bytes.starts_with(b"!--") {
            bytes = &bytes[3..];
            Some(b"-->")
        } else if bytes.starts_with(b"![CDATA[") {
            bytes = &bytes[8..];
            Some(b"]]>")
        } else if bytes.starts_with(b"?") {
            bytes = &bytes[1..];
            Some(b"?>")
        } else if bytes.starts_with(b"!") {
            return false; // The XML parser rejects declarations other than comments and CDATA.
        } else if bytes.starts_with(b"/") {
            depth = depth.saturating_sub(1);
            Some(b">")
        } else {
            None
        };
        if let Some(delimiter) = delimiter {
            let Some(end) = bytes.windows(delimiter.len()).position(|window| window == delimiter) else { return false };
            bytes = &bytes[end + delimiter.len()..];
            continue;
        }

        depth += 1;
        if depth > 1024 {
            return false;
        }
        let mut local = 0;
        let mut scanner = bytes.iter().enumerate();
        let mut last = 0;
        loop {
            let Some((index, &byte)) = scanner.next() else { return false };
            match byte {
                b'>' => {
                    bytes = &bytes[index + 1..];
                    depth -= usize::from(last == b'/');
                    break;
                }
                quote @ (b'\'' | b'"') => {
                    if !scanner.by_ref().any(|(_, &byte)| byte == quote) {
                        return false;
                    }
                    last = quote;
                }
                b'=' => {
                    local += 1;
                    attributes += 1;
                    if local > 128 || attributes > 4096 {
                        return false;
                    }
                    last = byte;
                }
                other if !other.is_ascii_whitespace() => last = byte,
                _ => {}
            }
        }
    }
    true
}

pub fn value(source: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let prefix = format!("{key}={quote}");
        if let Some((_, rest)) = source.split_once(&prefix) {
            return Some(decode_entities(rest.split_once(quote)?.0));
        }
    }
    let (_, rest) = source.split_once(&format!("<{key}>"))?;
    let (content, _) = rest.split_once(&format!("</{key}>"))?;
    let content = if let Some((_, list)) = content.split_once("<rdf:li") { list.split_once('>')?.1.split_once("</rdf:li>")?.0 } else { content };
    Some(decode_entities(content.trim()))
}

fn decode_entities(mut rest: &str) -> String {
    let mut text = String::with_capacity(rest.len());
    while let Some(index) = rest.find('&') {
        text.push_str(&rest[..index]);
        rest = &rest[index..];
        let matches = [("&lt;", '<'), ("&gt;", '>'), ("&quot;", '"'), ("&apos;", '\''), ("&amp;", '&')];
        if let Some((value, next)) = matches.iter().find_map(|&(entity, ch)| rest.strip_prefix(entity).map(|tail| (ch, tail))) {
            text.push(value);
            rest = next;
        } else {
            text.push('&');
            rest = &rest[1..];
        }
    }
    text.push_str(rest);
    text
}

pub fn iso_date(pdf: &str) -> Option<String> {
    let source = pdf.trim().trim_start_matches("D:");
    let end = source.bytes().position(|byte| !byte.is_ascii_digit()).unwrap_or(source.len());
    let date = &source[..end];
    let year = date.get(..4)?;
    let part = |index, default| date.get(index..index + 2).unwrap_or(default);
    let mut output = format!("{year}-{}-{}T{}:{}:{}", part(4, "01"), part(6, "01"), part(8, "00"), part(10, "00"), part(12, "00"));
    if let Some(sign @ (b'+' | b'-')) = source.as_bytes().get(end).copied() {
        let mut offset = [b'0'; 4];
        let mut digits = source[end + 1..].bytes().filter(u8::is_ascii_digit);
        for pair in offset.as_chunks_mut::<2>().0 {
            if let (Some(first), Some(second)) = (digits.next(), digits.next()) {
                *pair = [first, second];
            }
        }
        output.extend([sign, offset[0], offset[1], b':', offset[2], offset[3]].map(char::from));
    } else {
        output.push('Z');
    }
    Some(output)
}

fn write_text(output: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\u{FFFE}' | '\u{FFFF}' => {}
            '\t' | '\r' | '\n' | '\u{20}'.. => output.push(ch),
            _ => {}
        }
    }
}

pub fn packet(doc: &Document, level: crate::Level) -> String {
    let mut output = String::from(concat!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
        " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
        "  <rdf:Description rdf:about=\"\"\n",
        "    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n",
        "    xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n",
        "    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n",
        "    xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\n",
    ));
    let _ = writeln!(output, "   <pdfaid:part>{}</pdfaid:part>\n   <pdfaid:conformance>B</pdfaid:conformance>", level.part());
    if let Some(info) = doc.trailer().get(b"Info").map(|info| doc.resolve(info))
        && let Some(info) = info.as_dict()
    {
        let describe = |source: &[u8]| -> Option<String> {
            let value = doc.resolve(info.get(source)?);
            Some(value.as_string()?.to_text()).filter(|value| !value.is_empty())
        };
        for (key, name, inner_open, inner_close) in [
            (b"Title".as_slice(), "dc:title", "<rdf:Alt><rdf:li xml:lang=\"x-default\">", "</rdf:li></rdf:Alt>"),
            (b"Author", "dc:creator", "<rdf:Seq><rdf:li>", "</rdf:li></rdf:Seq>"),
            (b"Subject", "dc:description", "<rdf:Alt><rdf:li xml:lang=\"x-default\">", "</rdf:li></rdf:Alt>"),
            (b"Keywords", "pdf:Keywords", "", ""),
            (b"Producer", "pdf:Producer", "", ""),
            (b"Creator", "xmp:CreatorTool", "", ""),
        ] {
            if let Some(text) = describe(key) {
                let _ = write!(output, "   <{name}>{inner_open}");
                write_text(&mut output, &text);
                let _ = writeln!(output, "{inner_close}</{name}>");
            }
        }
        for (key, name) in [(b"CreationDate".as_slice(), "xmp:CreateDate"), (b"ModDate", "xmp:ModifyDate")] {
            if let Some(date) = describe(key).and_then(|value| iso_date(&value)) {
                let _ = writeln!(output, "   <{name}>{date}</{name}>");
            }
        }
    }
    output.push_str("  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>");
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_attribute_and_element_forms() {
        let a = "<rdf:Description pdfaid:part=\"2\" pdfaid:conformance='B'/>";
        assert_eq!(value(a, "pdfaid:part").as_deref(), Some("2"));
        assert_eq!(value(a, "pdfaid:conformance").as_deref(), Some("B"));
        let e = "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">A &amp; B</rdf:li></rdf:Alt></dc:title><pdfaid:part>3</pdfaid:part>";
        assert_eq!(value(e, "dc:title").as_deref(), Some("A & B"));
        assert_eq!(value(e, "pdfaid:part").as_deref(), Some("3"));
        assert_eq!(value(e, "pdfuaid:part"), None);
    }

    #[test]
    fn pdf_dates_become_iso_dates() {
        assert_eq!(iso_date("D:20240105093000+01'00'").as_deref(), Some("2024-01-05T09:30:00+01:00"));
        assert_eq!(iso_date("D:20240105").as_deref(), Some("2024-01-05T00:00:00Z"));
        assert_eq!(iso_date("D:20240105120000Z").as_deref(), Some("2024-01-05T12:00:00Z"));
        assert_eq!(iso_date("junk"), None);
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn attribute_and_namespace_budgets_bound_parser_work() {
        let prefix = r#"<root xmlns:a="http://www.aiim.org/pdfa/ns/id/" a:part="2" "#;
        let attrs = |count| (0..count).map(|i| format!("x{i}=\"v=1\" ")).collect::<String>();
        let at_limit = format!("{prefix}{}/>", attrs(126));
        assert_eq!(Packet::new(&at_limit).identifier(PDFA_ID, "part").as_deref(), Some("2"));
        let over_limit = format!("{prefix}{}/>", attrs(127));
        assert_eq!(Packet::new(&over_limit).identifier(PDFA_ID, "part"), None);
        let namespaces = (0..129).map(|i| format!("xmlns:n{i}=\"urn:{i}\" ")).collect::<String>();
        assert_eq!(Packet::new(&format!("<root {namespaces}/>")).identifier(PDFA_ID, "part"), None);
        let many_elements = format!("<root>{}</root>", r#"<n a="v"/>"#.repeat(4097));
        assert!(!within_limits(many_elements.as_bytes()));
        // Not well-formed (the prefix is never declared): read by the conventional prefix, as before.
        let undeclared = r#"<rdf:Description pdfaid:part="3" pdfaid:conformance="u"/>"#;
        assert_eq!(Packet::new(undeclared).identifier(PDFA_ID, "part").as_deref(), Some("3"));
        assert_eq!(Packet::new(undeclared).identifier(PDFA_ID, "conformance").as_deref(), Some("u"));
        let over_bytes = format!("<root>{}</root>", " ".repeat(8 * 1024 * 1024));
        assert_eq!(Packet::new(&over_bytes).identifier(PDFA_ID, "part"), None);
    }
}
