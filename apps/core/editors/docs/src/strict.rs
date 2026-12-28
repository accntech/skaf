//! Read-only compatibility adapter. The chart renderer expects Transitional
//! DrawingML identifiers even when the parent document uses Strict OOXML.
use anyhow::{Result, ensure};
use std::io::{Cursor, Read, Write};
use xmlparser::{Token, Tokenizer};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/";

fn drawing_names(xml: &str) -> Result<String> {
    let mut out = String::new();
    let mut last = 0;
    let mut graphic_data = false;
    for token in Tokenizer::from(xml) {
        match token? {
            Token::ElementStart { local, .. } => graphic_data = local.as_str() == "graphicData",
            Token::Attribute {
                prefix,
                local,
                value,
                ..
            } if prefix.as_str() == "xmlns"
                || (prefix.is_empty()
                    && (local.as_str() == "xmlns"
                        || (graphic_data && local.as_str() == "uri"))) =>
            {
                if let Some(kind) = value.as_str().strip_prefix(STRICT) {
                    out.push_str(&xml[last..value.start()]);
                    out.push_str(DRAWING);
                    out.push_str(kind);
                    last = value.end();
                }
            }
            _ => {}
        }
    }
    out.push_str(&xml[last..]);
    Ok(out)
}

/// The temporary package is used solely for display and export. Storage retains
/// the entire original archive for any subsequent byte-for-byte copies.
pub(super) fn preview(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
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
