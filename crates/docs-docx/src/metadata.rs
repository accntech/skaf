//! Read package titles and Word XML identifiers without decoding a document.
use skaf_docs_opc::{LazyPackage, Limits};
use skaf_docs_xml::{Event, Options, to_utf8};
use std::io::Read;
/// Scalar application properties that the reader can preserve on a new save.
/// One bit per key keeps duplicate detection local to each part.
#[derive(Default)]
pub(crate) struct ExtendedKeys(u8);

impl ExtendedKeys {
    // Return None for properties managed by the producer or by the full reader.
    pub(crate) fn accept(&mut self, key: &str) -> Option<bool> {
        let flag = match key {
            "Company" => 1,
            "Manager" => 2,
            "Template" => 4,
            "HyperlinkBase" => 8,
            "HyperlinksChanged" => 16,
            "LinksUpToDate" => 32,
            "ScaleCrop" => 64,
            "SharedDoc" => 128,
            _ => return None,
        };
        let fresh = self.0 & flag == 0;
        self.0 |= flag;
        Some(fresh)
    }
}

pub const MAX_XML_FILE: usize = 1 << 30;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XmlKind {
    FlatOpc,
    WordMl2003,
    Other,
}

pub fn sniff_xml(data: &[u8]) -> XmlKind {
    // The classifier only needs the prolog and first start tag. Never transcode
    // the entire attachment just to choose an importer.
    let prefix = to_utf8(&data[..data.len().min(2 << 20)]);
    let mut events = Options::default().strict().events(&prefix);
    for _ in 0..10000 {
        match events.next() {
            Ok(Some(Event::Start { name, attrs })) => {
                let (prefix, local) = name.split_once(':').unwrap_or(("", &name));
                let uri = attrs.iter().find_map(|(k, v)| {
                    let declared = if k == "xmlns" { "" } else { k.strip_prefix("xmlns:")? };
                    (declared == prefix).then_some(v.as_str())
                });
                return match (local, uri) {
                    ("package", Some("http://schemas.microsoft.com/office/2006/xmlPackage")) => XmlKind::FlatOpc,
                    ("wordDocument", Some("http://schemas.microsoft.com/office/word/2003/wordml")) => XmlKind::WordMl2003,
                    _ => XmlKind::Other,
                };
            }
            Ok(Some(_)) => continue,
            _ => break,
        }
    }
    XmlKind::Other
}
pub fn package_title(package: impl Read, max_part: u64) -> Option<String> {
    const MAX: u64 = 64 << 20;
    let mut data = Vec::new();
    package.take(MAX + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX {
        return None;
    }
    let limit = max_part.min(MAX);
    let mut archive = LazyPackage::open(&data, &Limits::new(65536, MAX, MAX)).ok()?;
    let xml = archive.read_limited("docProps/core.xml", limit).ok()??;
    let root = Options::default().strict().parse(&xml).ok()?;
    let value = root.child("dc:title")?.text();
    let title = value.trim();
    (!title.is_empty()).then(|| title.to_owned())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classify_only_the_root() {
        let sample = r#"<?xml version="1.0"?><x:package xmlns:x="http://schemas.microsoft.com/office/2006/xmlPackage"/>"#;
        assert_eq!(sniff_xml(sample.as_bytes()), XmlKind::FlatOpc);
        let wide: Vec<_> = std::iter::once(0xfeff).chain(sample.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert_eq!(sniff_xml(&wide), XmlKind::FlatOpc);
        assert_eq!(sniff_xml(b"<html><w:wordDocument/></html>"), XmlKind::Other);
    }
}
