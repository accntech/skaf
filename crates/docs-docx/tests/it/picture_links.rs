use super::border_lines::{WORD, part, tags};
use skaf_docs_model::{CharProps, Document, InlineObject, Pos};
use std::sync::Arc;

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const DRAWING_URL: &str = "https://example.org/drawing";
const OUTER_URL: &str = "https://example.org/wrapper";

fn pixels() -> Vec<u8> {
    let raster = image::RgbaImage::from_pixel(2, 2, image::Rgba([34, 135, 53, 255]));
    skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(raster), image::ImageFormat::Png).unwrap()
}

fn embedded(id: u32, click: &str) -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline><wp:extent cx="254000" cy="190500"/><wp:docPr name="Sample" id="{id}"><a:hlinkClick r:id="{click}"/></wp:docPr><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr name="pixel.png" id="0"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="image"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="254000" cy="190500"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

fn imported(body: &str) -> Document {
    let root = format!(
        r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="main" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="drawing" Type="{REL}/hyperlink" TargetMode="External" Target="{DRAWING_URL}"/><Relationship Id="wrapper" Type="{REL}/hyperlink" TargetMode="External" Target="{OUTER_URL}"/><Relationship Id="image" Type="{REL}/image" Target="media/pixel.png"/></Relationships>"#
    );
    let document = format!(
        r#"<w:document xmlns:w="{WORD}" xmlns:r="{REL}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body><w:p>{body}</w:p><w:sectPr/></w:body></w:document>"#
    );
    let types = super::fixtures::content_types(
        &[("png", "image/png"), ("rels", "application/vnd.openxmlformats-package.relationships+xml")],
        &[("word/document.xml", super::fixtures::MAIN_CONTENT_TYPE)],
    );
    skaf_docs_docx::read(&crate::fixtures::zip(&[
        ("_rels/.rels", root.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("[Content_Types].xml", types.as_bytes()),
        ("word/media/pixel.png", &pixels()),
    ]))
    .unwrap()
}

fn links(doc: &Document) -> Vec<Option<String>> {
    let paragraph = doc.body[0].as_para().unwrap();
    paragraph
        .objects_with_offsets()
        .filter_map(|(at, obj)| matches!(obj, InlineObject::Image { .. }).then(|| paragraph.props_of_char(at).link.clone()))
        .collect()
}

#[test]
fn drawing_links_require_a_hyperlink_relationship_and_yield_to_the_wrapper() {
    let mut xml = embedded(31, "drawing");
    xml.push_str(&embedded(33, "image"));
    xml.push_str(&embedded(40, "missing"));
    xml.push_str(&format!(r#"<w:hyperlink r:id="wrapper">{}</w:hyperlink>"#, embedded(51, "drawing")));
    assert_eq!(links(&imported(&xml)), [Some(DRAWING_URL.into()), None, None, Some(OUTER_URL.into())]);
}

fn replace_document(bytes: &[u8], document: &str) -> Vec<u8> {
    let mut archived = skaf_docs_archive::Archive::open(bytes, skaf_docs_archive::Limits::new(10_000, 64 << 20)).unwrap();
    let names: Vec<_> = archived.names().map(|name| name.into_owned()).collect();
    let mut replacement = skaf_docs_archive::Writer::new();
    for name in names {
        let data = if name == "word/document.xml" { document.as_bytes().to_vec() } else { archived.read(&name, 16 << 20).unwrap().unwrap() };
        replacement.add(&name, &data, skaf_docs_archive::Compression::Deflated).unwrap();
    }
    replacement.finish().unwrap()
}

#[test]
fn external_links_are_shared_by_run_and_drawing_but_anchors_stay_on_the_run() {
    let mut doc = Document::new();
    doc.media.insert("pixel.png".into(), Arc::new(pixels()));
    for link in ["#Internal", DRAWING_URL] {
        let obj = InlineObject::Image {
            media: "pixel.png".into(),
            w: 20.0,
            h: 15.0,
            alt: String::new(),
            float: Default::default(),
            crop: [0.0; 4],
            ole: None,
            fx: Default::default(),
        };
        let props = CharProps { link: Some(link.into()), ..Default::default() };
        doc.insert_object(&Pos::body(0, 0), obj, &props).unwrap();
    }
    let bytes = skaf_docs_docx::write(&doc).unwrap();
    let xml = part(&bytes, "word/document.xml");
    let props = xml.split_once("<wp:docPr ").unwrap().1.split_once("</wp:docPr>").unwrap().0;
    let click = tags(props, "a:hlinkClick").next().unwrap();
    let (_, id) = click.split_once(r#"r:id=""#).unwrap();
    let (id, _) = id.split_once('"').unwrap();
    assert_eq!(tags(&xml, "a:hlinkClick").count(), 1);
    assert!(tags(&xml, "w:hyperlink").any(|tag| tag.contains(r#"w:anchor="Internal""#)));
    let rels = part(&bytes, "word/_rels/document.xml.rels");
    let external = tags(&rels, "Relationship").find(|tag| tag.contains(DRAWING_URL)).unwrap();
    assert!(external.contains(&format!(r#"Id="{id}""#)));
    assert_eq!(rels.matches(DRAWING_URL).count(), 1);
    let expected = [Some(DRAWING_URL.into()), Some("#Internal".into())];
    assert_eq!(links(&skaf_docs_docx::read(&bytes).unwrap()), expected);
    let start = format!(r#"<w:hyperlink r:id="{id}" w:history="1">"#);
    let (head, tail) = xml.split_once(&start).unwrap();
    let (drawing, rest) = tail.split_once("</w:hyperlink>").unwrap();
    let drawing_only = replace_document(&bytes, &format!("{head}{drawing}{rest}"));
    assert_eq!(links(&skaf_docs_docx::read(&drawing_only).unwrap()), expected);
}
