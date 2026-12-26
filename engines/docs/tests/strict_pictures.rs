//! Exercise strict picture checking on actual DOCX relationships and page layouts.

use std::ops::RangeInclusive;

use skaf_docs_archive::{Compression, Writer};
use skaf_docs_layout::display::DisplayOptions;
use skaf_docs_layout::{LayoutCache, LayoutOptions, StrictOutput, layout, media_check, undecodable_pictures};
use skaf_docs_model::{Document, MissingPictureReason};

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const POSITION: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const PICTURE: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const LINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PART: &str = "word/header3.xml";
const HEADER_MEDIA: &str = "word/media/header-preview.unknown";
const BODY_MEDIA: &str = "word/media/body-preview.png";

fn square(color: [u8; 4]) -> Vec<u8> {
    let pixels = image::RgbaImage::from_pixel(6, 8, image::Rgba(color));
    skaf_docs_geom::picture::encode_png(&pixels.into()).expect("fixture PNG")
}

fn drawing(id: &str) -> String {
    format!(
        r#"
        <w:r><w:drawing><wp:inline xmlns:wp="{POSITION}">
          <wp:extent cx="762000" cy="635000"/><wp:docPr id="4" name="Preview"/>
          <a:graphic xmlns:a="{DRAWING}"><a:graphicData uri="{PICTURE}">
            <pic:pic xmlns:pic="{PICTURE}">
              <pic:nvPicPr><pic:cNvPr id="0" name="Preview"/><pic:cNvPicPr/></pic:nvPicPr>
              <pic:blipFill><a:blip r:embed="{id}"/></pic:blipFill>
              <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="762000" cy="635000"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr>
            </pic:pic>
          </a:graphicData></a:graphic>
        </wp:inline></w:drawing></w:r>"#
    )
}

fn relationships(links: &[(&str, &str, &str)]) -> String {
    let mut document = String::from(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (id, kind, target) in links {
        document.push_str(&format!(r#"<Relationship Id="{id}" Type="{LINK}/{kind}" Target="{target}"/>"#));
    }
    document.push_str("</Relationships>");
    document
}

fn open(header: &[u8], body: &[u8]) -> Document {
    let header_xml = format!(r#"<w:hdr xmlns:w="{WORD}" xmlns:r="{LINK}"><w:p>{}</w:p></w:hdr>"#, drawing("header-image"));
    let body_xml = format!(
        r#"<w:document xmlns:w="{WORD}" xmlns:r="{LINK}"><w:body>
             <w:p><w:r><w:t>Document preview</w:t></w:r>{}</w:p>
             <w:sectPr><w:headerReference w:type="default" r:id="page-header"/></w:sectPr>
           </w:body></w:document>"#,
        drawing("body-image")
    );
    let types = concat!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
        r#"<Default Extension="png" ContentType="image/png"/>"#,
        r#"<Default Extension="unknown" ContentType="application/octet-stream"/>"#,
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
        r#"</Types>"#,
    );
    let rels_root = relationships(&[("main", "officeDocument", "word/document.xml")]);
    let rels_body = relationships(&[("page-header", "header", "header3.xml"), ("body-image", "image", "media/body-preview.png")]);
    let rels_header = relationships(&[("header-image", "image", "media/header-preview.unknown")]);

    let mut archive = Writer::new();
    for (path, content) in [
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels_root.as_bytes()),
        ("word/document.xml", body_xml.as_bytes()),
        ("word/_rels/document.xml.rels", rels_body.as_bytes()),
        (PART, header_xml.as_bytes()),
        ("word/_rels/header3.xml.rels", rels_header.as_bytes()),
        (HEADER_MEDIA, header),
        (BODY_MEDIA, body),
    ] {
        archive.add(path, content, Compression::Deflated).expect("package part");
    }
    skaf_docs_docx::read(&archive.finish().expect("DOCX archive")).expect("read package")
}

fn missing(doc: &Document, pages: Option<RangeInclusive<usize>>) -> Vec<(String, String, MissingPictureReason)> {
    let pages_layout = layout(doc, &mut LayoutCache::new(), &LayoutOptions::default());
    let output = StrictOutput::Pdf;
    let serial = DisplayOptions::default();
    let (warnings, overflow, count) = undecodable_pictures(doc, &pages_layout, pages, &serial, output);
    assert_eq!((overflow, count), (false, warnings.len() as u64));
    warnings.into_iter().map(|warning| (warning.part().to_owned(), warning.story().to_owned(), warning.reason)).collect()
}

#[test]
fn a_corrupt_header_picture_reports_the_header_relationship() {
    let valid = square([0, 153, 110, 255]);
    let doc = open(b"damaged preview bytes", &valid);
    let expected = (HEADER_MEDIA.to_owned(), PART.to_owned(), MissingPictureReason::UnsupportedFormat);
    assert_eq!(missing(&doc, None).as_slice(), std::slice::from_ref(&expected));
    assert_eq!(missing(&doc, Some(0..=0)), [expected]);
    assert!(missing(&doc, Some(4..=7)).is_empty());
}

#[test]
fn a_truncated_body_png_reports_a_decode_failure_in_the_document_part() {
    let valid = square([23, 122, 206, 255]);
    let truncated = &valid[..valid.len() - 20];
    let doc = open(&valid, truncated);
    let expected = (BODY_MEDIA.to_owned(), "word/document.xml".to_owned(), MissingPictureReason::Undecodable);
    assert_eq!(missing(&doc, None), [expected]);
}

#[test]
fn picture_content_wins_over_the_extension_of_a_header_part() {
    let valid = square([91, 44, 229, 255]);
    let doc = open(&valid, &valid);
    assert!(missing(&doc, None).is_empty());
}

#[test]
fn the_pdf_picture_probe_rejects_empty_payloads_and_incomplete_metafiles() {
    let format = StrictOutput::Pdf;
    assert_eq!(media_check(&square([202, 8, 80, 255]), format), Ok(()));
    let metafile_header = [1, 0, 0, 0, 88, 0, 0, 0];
    for invalid in [b"".as_slice(), &metafile_header] {
        assert!(media_check(invalid, format).is_err());
    }
}
