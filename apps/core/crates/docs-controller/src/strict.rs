//! Read-only compatibility adapter. The chart renderer expects Transitional
//! DrawingML identifiers even when the parent document uses Strict OOXML.
use anyhow::{Context, Result, ensure};
use quick_xml::{Reader, events::Event};
use std::io::{Cursor, Read, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

const STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/";

fn drawing_names(xml: &str) -> Result<String> {
    let mut out = String::new();
    let mut last = 0;
    let mut reader = Reader::from_str(xml);
    loop {
        let tag = match reader.read_event()? {
            Event::Start(tag) | Event::Empty(tag) => tag,
            Event::Eof => break,
            _ => continue,
        };
        let graphic_data = tag.local_name().as_ref() == "graphicData";
        for attribute in tag.attributes() {
            let attribute = attribute?;
            let name = attribute.key.as_ref();
            if (name == "xmlns" || name.starts_with("xmlns:") || (graphic_data && name == "uri"))
                && attribute.value.starts_with(STRICT)
            {
                // The slice reader borrows the original bytes. Replace only the
                // URI prefix, preserving whitespace, entities and quote style.
                let range = xml
                    .as_bytes()
                    .subslice_range(attribute.value.as_bytes())
                    .context("Could not locate the Strict namespace in the source XML.")?;
                out.push_str(&xml[last..range.start]);
                out.push_str(DRAWING);
                last = range.start + STRICT.len();
            }
        }
    }
    out.push_str(&xml[last..]);
    Ok(out)
}

/// The temporary package is used solely for display and export. Storage retains
/// the entire original archive for any subsequent byte-for-byte copies.
pub(super) fn preview(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut archive = archive::open_zip(bytes, archive::OFFICE_MAX_ZIP_ENTRIES)?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let mut budget = 256 * 1024 * 1024_u64;
    for index in 0..archive.len() {
        let part = archive.by_index(index)?;
        let name = part.name()?.into_owned();
        ensure!(
            part.size() <= budget,
            "Strict package exceeds the preview limit."
        );
        budget -= part.size();
        if name.starts_with("word/") && name.ends_with(".xml") {
            let mut raw = Vec::new();
            let size = part.size();
            part.take(size + 1).read_to_end(&mut raw)?;
            ensure!(raw.len() as u64 == size, "Invalid Strict XML part size.");
            out.start_file(name, SimpleFileOptions::default())?;
            if let Ok(xml) = std::str::from_utf8(&raw)
                && xml.contains(STRICT)
            {
                out.write_all(drawing_names(xml)?.as_bytes())?;
            } else {
                out.write_all(&raw)?;
            }
        } else {
            out.raw_copy_file(part)?;
        }
    }
    Ok(out.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_non_namespace_bytes_in_strict_documents() -> Result<()> {
        let xml = format!(
            r#"<a:graphicData xmlns = '{STRICT}main' xmlns:a="{STRICT}main" a:uri='{STRICT}x' uri = '{STRICT}chart&amp;y'><!--é{STRICT}--><x uri='{STRICT}chart'/><![CDATA[{STRICT}main]]></a:graphicData>"#
        );
        let expected = format!(
            r#"<a:graphicData xmlns = '{DRAWING}main' xmlns:a="{DRAWING}main" a:uri='{STRICT}x' uri = '{DRAWING}chart&amp;y'><!--é{STRICT}--><x uri='{STRICT}chart'/><![CDATA[{STRICT}main]]></a:graphicData>"#
        );
        assert_eq!(drawing_names(&xml)?, expected);
        assert!(drawing_names("<a xmlns:x='unterminated>").is_err());
        Ok(())
    }

    #[test]
    fn only_namespace_and_graphic_identifiers_change() -> Result<()> {
        let xml = format!(
            r#"<graphicData xmlns:a='{STRICT}main' uri="{STRICT}chart" title="{STRICT}chart"><a:t>{STRICT}chart</a:t></graphicData>"#
        );
        let expected = format!(
            r#"<graphicData xmlns:a='{DRAWING}main' uri="{DRAWING}chart" title="{STRICT}chart"><a:t>{STRICT}chart</a:t></graphicData>"#
        );
        assert_eq!(drawing_names(&xml)?, expected);
        Ok(())
    }
}
