//! Select embedded fonts from the editor's retained package parts.
//! Nothing here resolves a filename on disk or follows an external link.
use skaf_docs_model::{Document, interop::EMBEDDED_PARTS};
use skaf_docs_xml::{Canonical, Limits, Options};
use std::collections::{HashMap, HashSet};

/// The requested face in the package font table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontStyle {
    Regular,
    Italic,
    Bold,
    BoldItalic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedFont<Name = String, Bytes = Vec<u8>> {
    pub name: Name,
    pub data: Bytes,
    pub style: FontStyle,
}

const NS: &[(&str, &str)] = &[
    ("w", "http://schemas.openxmlformats.org/wordprocessingml/2006/main"),
    ("w", "http://purl.oclc.org/ooxml/wordprocessingml/main"),
    ("r", "http://schemas.openxmlformats.org/officeDocument/2006/relationships"),
    ("r", "http://purl.oclc.org/ooxml/officeDocument/relationships"),
];

pub fn embedded_fonts(doc: &Document) -> Vec<EmbeddedFont> {
    let mut result = Vec::new();
    visit_embedded_fonts(doc, 256 << 20, |font| {
        result.push(EmbeddedFont { style: font.style, name: font.name.to_owned(), data: font.data.into_owned() });
    });
    result
}

/// Deliver one font at a time. Unmasked bytes stay in the document and
/// only fonts that require deobfuscation allocate a temporary buffer.
pub fn visit_embedded_fonts(doc: &Document, budget: usize, mut accept: impl FnMut(EmbeddedFont<&str, std::borrow::Cow<'_, [u8]>>)) {
    let _ = visit_parts(doc, budget.min(256 << 20), &mut accept);
}

fn visit_parts(doc: &Document, mut budget: usize, accept: &mut impl FnMut(EmbeddedFont<&str, std::borrow::Cow<'_, [u8]>>)) -> Option<()> {
    let bytes = doc.passthrough.get(EMBEDDED_PARTS)?;
    if bytes.len() > 16 << 20 {
        return None;
    }
    let manifest = std::str::from_utf8(bytes).ok()?;
    let (table, xml) = doc.passthrough.iter().find(|(name, _)| name.eq_ignore_ascii_case("word/fontTable.xml"))?;
    let mut targets = HashMap::new();
    for line in manifest.lines() {
        let mut fields = line.split('\t');
        if fields.next() != Some("R") || fields.next() != Some(table.as_str()) {
            continue;
        }
        let (Some(id), Some(ty), Some(target), Some("I")) = (fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
        if ty.ends_with("/font") && fields.next().is_none() && targets.len() < 65536 {
            targets.entry(id).or_insert(target);
        }
    }
    if targets.is_empty() {
        return None;
    }
    let ns = Canonical::new(NS);
    let limits =
        Limits { max_depth: 32, max_input: 8 << 20, max_elements: 200_000, max_nodes: 400_000, max_attrs_total: 400_000, ..Limits::default() };
    let root = Options::canonical(&ns).with_limits(limits).parse(xml).ok()?;
    let mut delivered = 0;
    let mut visited = HashSet::new();
    for entry in root.children("w:font") {
        let Some(name) = entry.attr("w:name").filter(|n| !n.is_empty() && n.len() <= 1024) else { continue };
        for style in entry.elements() {
            let face = match style.name.as_str() {
                "w:embedRegular" => FontStyle::Regular,
                "w:embedBold" => FontStyle::Bold,
                "w:embedItalic" => FontStyle::Italic,
                "w:embedBoldItalic" => FontStyle::BoldItalic,
                _ => continue,
            };
            let Some(&path) = style.attr("r:id").and_then(|id| targets.get(id)) else { continue };
            let Some(data) = doc.passthrough.get(path) else { continue };
            let key = match style.attr("w:fontKey") {
                None => [0; 16],
                Some(guid) => match guid_bytes(guid) {
                    Some(key) => key,
                    None => continue,
                },
            };
            if data.is_empty() || data.len() > budget || !visited.insert((name, path, key)) {
                continue;
            }
            let mut bytes = std::borrow::Cow::Borrowed(data.as_slice());
            if key != [0; 16] {
                // The first two GUID-sized blocks use little-endian mask order.
                for (byte, mask) in bytes.to_mut().iter_mut().take(32).zip(key.iter().rev().cycle()) {
                    *byte ^= mask;
                }
            }
            budget -= bytes.len();
            accept(EmbeddedFont { name, data: bytes, style: face });
            delivered += 1;
            if delivered == 4096 || budget == 0 {
                break;
            }
        }
        if delivered == 4096 || budget == 0 {
            break;
        }
    }
    Some(())
}

fn guid_bytes(text: &str) -> Option<[u8; 16]> {
    let mut digits = text.bytes().filter(|c| !matches!(c, b'{' | b'}' | b'-'));
    let mut key = [0u8; 16];
    for byte in &mut key {
        let mut nibble = || char::from(digits.next()?).to_digit(16).map(|n| n as u8);
        *byte = (nibble()? << 4) | nibble()?;
    }
    digits.next().is_none().then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn part_reuse_and_external_references_do_not_amplify_files() {
        let mut doc = Document::new();
        let xml = format!(
            r#"<w:fonts xmlns:w="{}" xmlns:r="{}"><w:font w:name="Demo"><w:embedRegular r:id="a" w:fontKey="{{01234567-89AB-CDEF-0123-456789ABCDEF}}"/><w:embedBold r:id="x"/><w:embedItalic r:id="a" w:fontKey="{{01234567-89AB-CDEF-0123-456789ABCDEF}}"/></w:font></w:fonts>"#,
            NS[0].1, NS[2].1
        );
        doc.passthrough.insert("word/fontTable.xml".into(), Arc::new(xml.into_bytes()));
        doc.passthrough.insert(
            EMBEDDED_PARTS.into(),
            Arc::new(b"R\tword/fontTable.xml\ta\tword/font\tword/font.bin\tI\nR\tword/fontTable.xml\tx\tword/font\tword/font.bin\tE\n".to_vec()),
        );
        doc.passthrough.insert("word/font.bin".into(), Arc::new(vec![0; 36]));
        visit_embedded_fonts(&doc, 35, |_| panic!("over-budget font delivered"));
        let output = embedded_fonts(&doc);
        assert_eq!(output.len(), 1);
        assert_eq!(&output[0].data[..4], &[0xef, 0xcd, 0xab, 0x89]);
        assert_eq!(&output[0].data[32..], &[0; 4]);
        let xml =
            format!(r#"<w:fonts xmlns:w="{}" xmlns:r="{}"><w:font w:name="Demo"><w:embedRegular r:id="a"/></w:font></w:fonts>"#, NS[0].1, NS[2].1);
        doc.passthrough.insert("word/fontTable.xml".into(), Arc::new(xml.into_bytes()));
        let mut count = 0;
        visit_embedded_fonts(&doc, 36, |font| {
            assert!(matches!(font.data, std::borrow::Cow::Borrowed(_)));
            count += 1;
        });
        assert_eq!(count, 1);
    }
}
