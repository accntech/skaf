//! Check the import diagnostics used to decide whether a lossless export is possible.
use skaf_docs_model::{Document, InlineObject, MissingPictureReason as Reason};
use skaf_docs_opc::{PackageOut, RelsOut};

const BODY: &str = "word/document.xml";
const BANNER: &str = "word/header2.xml";
const PHOTO: &str = "word/media/ok.png";
const STORY_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
    xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
    xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing""#;

#[derive(Default)]
struct Story {
    runs: String,
    links: RelsOut,
}

impl Story {
    fn place(&mut self, target: Option<&str>, external: bool, linked: bool, vml: bool) {
        let id = target.map(|name| self.links.add("image", name, external)).unwrap_or_else(|| "unresolved".into());
        let xml = if vml {
            let key = if linked { "href" } else { "id" };
            format!(r#"<w:pict><v:shape style="width:32pt;height:32pt" id="logo"><v:imagedata r:{key}="{id}"/></v:shape></w:pict>"#)
        } else {
            let key = if linked { "link" } else { "embed" };
            format!(
                r#"<w:drawing><wp:inline><wp:extent cx="406400" cy="406400"/><wp:docPr id="2" name="Logo"/>
                <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="Logo"/><pic:cNvPicPr/></pic:nvPicPr>
                <pic:blipFill><a:blip r:{key}="{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                <pic:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                </a:graphicData></a:graphic></wp:inline></w:drawing>"#
            )
        };
        self.runs.push_str("<w:r>");
        self.runs.push_str(&xml);
        self.runs.push_str("</w:r>");
    }

    fn read(self, header: bool) -> Document {
        let mut package = PackageOut::default();
        let mut root = RelsOut::default();
        root.add("officeDocument", BODY, false);
        package.rels("", &root);
        let (content, section) = if header {
            package.rels(BANNER, &self.links);
            package.xml_part(
                BANNER,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml",
                format!("<w:hdr {STORY_NS}><w:p>{}</w:p></w:hdr>", self.runs).into_bytes(),
            );
            let mut main = RelsOut::default();
            let id = main.add("header", "header2.xml", false);
            package.rels(BODY, &main);
            (String::new(), format!(r#"<w:headerReference w:type="default" r:id="{id}"/>"#))
        } else {
            package.rels(BODY, &self.links);
            (self.runs, String::new())
        };
        if self.links.items.iter().any(|r| r.target == "media/ok.png") {
            let image = image::DynamicImage::new_rgba8(3, 2);
            let data = skaf_docs_geom::picture::encode_format(&image, image::ImageFormat::Png).unwrap();
            package.binary(PHOTO, "image/png", data);
        }
        let xml = format!("<w:document {STORY_NS}><w:body><w:p>{content}</w:p><w:sectPr>{section}</w:sectPr></w:body></w:document>");
        package.xml_part(BODY, skaf_docs_docx::Flavor::Document.main_content_type(), xml.into_bytes());
        skaf_docs_docx::read(&package.finish().unwrap()).unwrap()
    }
}

fn problems(doc: &Document) -> Vec<(&str, &str, Reason)> {
    doc.missing_pictures.list.iter().map(|issue| (issue.story(), issue.part(), issue.reason)).collect()
}

#[test]
fn external_missing_and_link_only_pictures_are_recorded_and_still_dropped() {
    let mut story = Story::default();
    let remote = "http://127.0.0.1:9/never-fetched.png";
    let file = "file:///C:/pics/linked.png";
    story.place(Some(remote), true, false, false);
    story.place(Some("media/absent.png"), false, false, false);
    story.place(Some(file), true, true, false);
    story.place(None, false, false, false);
    let doc = story.read(false);
    assert!(doc.body[0].as_para().unwrap().objects.is_empty());
    assert!(!doc.missing_pictures.truncated);
    assert_eq!(
        problems(&doc),
        [
            (BODY, remote, Reason::ExternalTarget),
            (BODY, "word/media/absent.png", Reason::MissingPart),
            (BODY, file, Reason::LinkOnly),
            (BODY, "unresolved", Reason::MissingPart)
        ]
    );
}

#[test]
fn a_header_pictures_story_is_the_header_part() {
    let remote = "https://example.invalid/logo.png";
    let mut story = Story::default();
    story.place(Some(remote), true, false, false);
    story.place(Some("media/ok.png"), false, false, false);
    let doc = story.read(true);
    let report = &doc.missing_pictures;
    assert_eq!(problems(&doc), [(BANNER, remote, Reason::ExternalTarget)]);
    assert_eq!(report.main, BODY);
    assert!(report.part_names.values().any(|name| name.as_ref() == BANNER));
    assert_eq!(report.media_parts["ok.png"], PHOTO);
}

#[test]
fn a_picture_that_is_there_is_not_recorded() {
    let mut story = Story::default();
    story.place(Some("media/ok.png"), false, false, false);
    let doc = story.read(false);
    assert!(problems(&doc).is_empty());
    assert!(matches!(&doc.body[0].as_para().unwrap().objects[..], [InlineObject::Image { .. }]));
}

#[test]
fn vml_image_data_links_are_recorded() {
    let mut story = Story::default();
    let a = "https://example.invalid/inline.png";
    let b = "https://example.invalid/reference.png";
    story.place(Some(a), true, false, true);
    story.place(Some(b), true, true, true);
    story.place(Some("media/missing.png"), false, false, true);
    let doc = story.read(false);
    assert_eq!(
        problems(&doc),
        [(BODY, a, Reason::ExternalTarget), (BODY, b, Reason::LinkOnly), (BODY, "word/media/missing.png", Reason::MissingPart)]
    );
}

#[test]
fn the_list_is_capped_and_the_document_is_still_equal() {
    use skaf_docs_model::MAX_MISSING_PICTURES as LIMIT;
    let mut story = Story::default();
    for n in 0..LIMIT + 5 {
        story.place(Some(&format!("media/gone{n}.png")), false, false, false);
    }
    let doc = story.read(false);
    assert!(doc.missing_pictures.truncated);
    assert_eq!(doc.missing_pictures.list.len(), LIMIT);
    let mut copy = doc.clone();
    copy.missing_pictures = Default::default();
    assert_eq!(copy, doc);
    assert!(!serde_json::to_string(&doc).unwrap().contains("gone"));
}

#[test]
fn the_notes_of_a_part_share_one_copy_of_its_name() {
    const PART: &str = "word/footnotes.xml";
    let mut doc = Document::from_text("Note references");
    for number in 1..=4 {
        let paragraph = skaf_docs_model::Paragraph::with_text(&number.to_string(), Default::default());
        let key = doc.add_part(skaf_docs_model::PartKind::Footnote, vec![skaf_docs_model::para_block(paragraph)]);
        let skaf_docs_model::Block::Text(line) = std::sync::Arc::make_mut(&mut doc.body[0]) else { unreachable!() };
        line.push_object(
            InlineObject::NoteRef { kind: skaf_docs_model::para::NoteKind::Footnote, id: key, custom: String::new() },
            &Default::default(),
        );
    }
    let saved = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    let names = &saved.missing_pictures.part_names;
    assert!(names.len() >= 4);
    let first = names.values().next().unwrap();
    assert_eq!(&**first, PART);
    assert!(names.values().all(|value| std::sync::Arc::ptr_eq(value, first)));
}

#[test]
fn unreferenced_notes_retain_their_shared_source() {
    let mut pkg = PackageOut::default();
    let mut main = RelsOut::default();
    main.add("footnotes", "footnotes.xml", false);
    pkg.rels(BODY, &main);
    let mut root = RelsOut::default();
    root.add("officeDocument", BODY, false);
    pkg.rels("", &root);
    pkg.xml_part(
        BODY,
        skaf_docs_docx::Flavor::Document.main_content_type(),
        format!("<w:document {STORY_NS}><w:body><w:p/></w:body></w:document>").into_bytes(),
    );
    let records = (1..=3).map(|id| format!("<w:footnote w:id='{id}'><w:p><w:r><w:t>Note {id}</w:t></w:r></w:p></w:footnote>")).collect::<String>();
    pkg.xml_part(
        "word/footnotes.xml",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml",
        format!("<w:footnotes {STORY_NS}>{records}</w:footnotes>").into_bytes(),
    );
    let reopened = skaf_docs_docx::read(&pkg.finish().unwrap()).unwrap();
    let mut sources = reopened.missing_pictures.part_names.values();
    assert_eq!(sources.len(), 3);
    let path = sources.next().unwrap();
    assert_eq!(&**path, "word/footnotes.xml");
    assert!(sources.all(|other| std::sync::Arc::ptr_eq(path, other)));
}
