use std::io::{Cursor, Write};
use std::path::PathBuf;

use lopdf::Document;
use serde::Deserialize;
use serde_json::{Value, json};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::storage::write_fresh_output;
use super::{Session, get_document, input, recognition_image};

type Archive = ZipWriter<Cursor<Vec<u8>>>;
const CAP: usize = 64 * 1024 * 1024;
const BASE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
fn clean(s: &str) -> String {
    quick_xml::escape::escape(
        s.chars()
            .filter(|c| !c.is_control() || "\n\r\t".contains(*c))
            .collect::<String>(),
    )
    .into_owned()
}
fn entry(zip: &mut Archive, path: &str, data: &[u8]) -> Result<(), String> {
    zip.start_file(
        path,
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )
    .map_err(|e| e.to_string())?;
    zip.write_all(data).map_err(|e| e.to_string())
}
fn relationship(id: u32, kind: &str, to: &str) -> String {
    format!(r#"<Relationship Id="rId{id}" Type="{BASE}/{kind}" Target="{to}"/>"#)
}
fn relations(zip: &mut Archive, path: &str, body: &str) -> Result<(), String> {
    entry(
        zip,
        path,
        format!(r#"<Relationships xmlns="{NS}">{body}</Relationships>"#).as_bytes(),
    )
}
fn package(pdf: &Document, pages: &[String], slides: bool) -> Result<Vec<u8>, String> {
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    let (main, kind) = if slides {
        ("ppt/presentation.xml", "presentationml.presentation")
    } else {
        ("word/document.xml", "wordprocessingml.document")
    };
    relations(
        &mut zip,
        "_rels/.rels",
        &relationship(1, "officeDocument", main),
    )?;
    let mut types = format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/{main}" ContentType="application/vnd.openxmlformats-officedocument.{kind}.main+xml"/>"#
    );
    if slides {
        let mut list = String::new();
        let mut links = String::new();
        let mut size = 0;
        types.push_str(r#"<Default Extension="png" ContentType="image/png"/>"#);
        for n in 1..=pages.len() as u32 {
            let (png, width, height) = recognition_image(pdf, n, 96.)?;
            size += png.len();
            if size > CAP {
                return Err("slide images exceed the export limit".into());
            }
            let scale = (9144000. / f64::from(width)).min(6858000. / f64::from(height));
            let (w, h) = (
                (scale * f64::from(width)) as u32,
                (scale * f64::from(height)) as u32,
            );
            let (x, y) = ((9144000 - w) / 2, (6858000 - h) / 2);
            let path = format!("slides/slide{n}.xml");
            types.push_str(&format!(r#"<Override PartName="/ppt/{path}" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#));
            links.push_str(&relationship(n, "slide", &path));
            list.push_str(&format!(r#"<p:sldId id="{}" r:id="rId{n}"/>"#, 255 + n));
            entry(&mut zip, &format!("ppt/media/page{n}.png"), &png)?;
            relations(
                &mut zip,
                &format!("ppt/slides/_rels/slide{n}.xml.rels"),
                &relationship(1, "image", &format!("../media/page{n}.png")),
            )?;
            let xml = format!(
                r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="{BASE}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:pic><p:nvPicPr><p:cNvPr id="2" name="Page {n}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId1"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:spTree></p:cSld></p:sld>"#
            );
            entry(&mut zip, &format!("ppt/{path}"), xml.as_bytes())?;
        }
        relations(&mut zip, "ppt/_rels/presentation.xml.rels", &links)?;
        let xml = format!(
            r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="{BASE}"><p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#
        );
        entry(&mut zip, main, xml.as_bytes())?;
    } else {
        let mut xml = String::from(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
        );
        for (n, page) in pages.iter().enumerate() {
            if n > 0 {
                xml.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
            }
            for line in page.lines() {
                xml.push_str(&format!(
                    r#"<w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
                    clean(line)
                ));
                if xml.len() > CAP {
                    return Err("Word document exceeds the export limit".into());
                }
            }
        }
        xml.push_str("</w:body></w:document>");
        entry(&mut zip, main, xml.as_bytes())?;
    }
    types.push_str("</Types>");
    entry(&mut zip, "[Content_Types].xml", types.as_bytes())?;
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}
fn rtf(pages: &[String]) -> Vec<u8> {
    let mut text = String::from(r"{\rtf1\ansi\uc1 ");
    for (index, page) in pages.iter().enumerate() {
        if index > 0 {
            text.push_str(r"\page ")
        }
        for unit in page.encode_utf16() {
            match unit {
                10 => text.push_str(r"\par "),
                92 | 123 | 125 => {
                    text.push('\\');
                    text.push(unit as u8 as char);
                }
                32..=126 => text.push(unit as u8 as char),
                _ => text.push_str(&format!("\\u{}?", unit as i16)),
            }
        }
    }
    text.push('}');
    text.into_bytes()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    doc: usize,
    path: PathBuf,
    html_mode: Option<String>,
}
pub(super) fn run(session: &mut Session, value: Value) -> Result<Value, String> {
    let req: Export = input("doc_export_office", value)?;
    let item = get_document(&mut session.documents, req.doc)?;
    item.allow_document_access()?;
    let pdf = &item.pdf;
    let suffix = req
        .path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let format = match suffix.as_str() {
        "markdown" => "md",
        "md" | "html" | "rtf" | "docx" | "pptx" => &suffix,
        _ => return Err("unsupported Office export extension".into()),
    };
    if !matches!(req.html_mode.as_deref(), None | Some("simple" | "rich")) {
        return Err("unknown HTML mode".into());
    }
    let count = pdf.get_pages().len();
    if count == 0 || count > 1000 {
        return Err("export needs 1 to 1000 pages".into());
    }
    let mut pages = vec![];
    let mut total = 0;
    for n in 1..=count as u32 {
        let text = if format == "pptx" {
            String::new()
        } else {
            crate::automation::content::text::read_text(pdf, n)?
        };
        total += text.len();
        if total > 8 * 1024 * 1024 {
            return Err("exported text exceeds limit".into());
        }
        pages.push(text);
    }
    let bytes = match format {
        "docx" | "pptx" => package(pdf, &pages, format == "pptx")?,
        "html" => {
            let mut html = String::from(
                r#"<!doctype html><html><head><meta charset="utf-8"><title>Document</title>"#,
            );
            if req.html_mode.as_deref() != Some("simple") {
                html.push_str("<style>section{break-after:page;white-space:pre-wrap}</style>")
            }
            html.push_str("</head><body>");
            for text in pages {
                html.push_str(&format!(
                    "<section><p>{}</p></section>",
                    clean(&text).replace('\n', "<br>")
                ));
            }
            html.push_str("</body></html>");
            html.into_bytes()
        }
        "rtf" => rtf(&pages),
        _ => format!("{}\n", pages.join("\n\n---\n\n")).into_bytes(),
    };
    if bytes.len() > CAP {
        return Err("exported file exceeds limit".into());
    }
    let path = write_fresh_output(session.root.as_ref(), &req.path, &bytes)?;
    Ok(
        json!({"path":path,"bytes":bytes.len(),"format":format,"truncated":false,"truncated_pages":[]}),
    )
}
