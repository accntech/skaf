//! Office producer variations that previously forced whole-document fallback.
use super::{LINKS, MAIN, Package, WORD};
use skaf_docs_docx::{read, write};
use skaf_docs_model::{Document, InlineObject, StoryRef};

fn archive(source: Package) -> Vec<u8> {
    skaf_docs_opc::zip_entries(&source.0.into_iter().collect::<Vec<_>>()).unwrap()
}

#[test]
fn a_directory_comment_does_not_hide_the_document() {
    let mut bytes = archive(Package::new("<w:p><w:r><w:t>Commented</w:t></w:r></w:p>"));
    let comment = b"created on export";
    let start = bytes.len() - 2;
    bytes[start..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    bytes.extend_from_slice(comment);
    assert_eq!(read(&bytes).unwrap().plain_text(StoryRef::Body), "Commented");
}

#[test]
fn a_blank_control_is_editable_and_formatted_end_properties_survive() {
    let package = Package::new(
        r#"<w:sdt><w:sdtPr><w:id w:val="108"/><w:alias w:val="Office"/></w:sdtPr><w:sdtEndPr><w:rPr><w:b/></w:rPr></w:sdtEndPr></w:sdt>"#,
    );
    let model = package.open();
    let saved = Package::save(&model);
    let root = saved.xml(MAIN);
    let props = root.find("w:sdtEndPr").unwrap();
    assert!(props.find("w:b").is_some());
    assert!(root.find("w:sdtContent").unwrap().child("w:p").is_some());
    assert_eq!(saved.open().body, model.body);
}

#[test]
fn sequential_bookmarks_with_a_shared_name_get_distinct_pairs() {
    let mark = r#"<w:bookmarkStart w:name="repeated" w:id="17" w:colFirst="0" w:colLast="0"/><w:r><w:t>line</w:t></w:r><w:bookmarkEnd w:id="17"/>"#;
    let package = Package::new(&format!("<w:p>{mark}{mark}</w:p>"));
    let model = package.open();
    let saved = Package::save(&model);
    let xml = saved.xml(MAIN);
    let p = xml.find("w:p").unwrap();
    let starts: Vec<_> = p.children("w:bookmarkStart").map(|e| e.attr("w:id").unwrap().to_owned()).collect();
    assert_eq!(starts.len(), 2);
    assert_ne!(starts[0], starts[1]);
    assert!(p.children("w:bookmarkEnd").map(|e| e.attr("w:id").unwrap()).eq(starts.iter()));
    assert_eq!(saved.open().body, model.body);
}

#[test]
fn astral_symbols_keep_their_font_and_unicode_value() {
    let source = |hex: &str| {
        Package::new(&format!(
            r#"<w:p><w:r><w16se:symEx xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex" w16se:font="Cambria Math" w16se:char="{hex}"/></w:r></w:p>"#
        ))
    };
    let doc = source("0001D7D8").open();
    let run = doc.body[0].as_para().unwrap();
    assert_eq!(run.text, "𝟘");
    assert_eq!(run.runs[0].props.sym_font.as_deref(), Some("Cambria Math"));
    assert_eq!(Package::save(&doc).open().body, doc.body);
    for bad in ["00110000", "0000D800", "00000000", "0000FFFC", "ZZZZZZZZ"] {
        assert!(read(&archive(source(bad))).is_err(), "{bad}");
    }
}

#[test]
fn a_list_keeps_legacy_spacing_and_its_own_picture_relationship() {
    let mut file =
        Package::new(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="41"/></w:numPr></w:pPr><w:r><w:t>Entry</w:t></w:r></w:p>"#);
    file.relations(LINKS, &[("rId4", "numbering", "numbering.xml")]);
    file.relations("word/_rels/numbering.xml.rels", &[("bullet", "image", "media/star.gif")]);
    let image = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    file.put("word/media/star.gif", image.to_vec());
    file.put("word/numbering.xml",format!(r##"<w:numbering xmlns:w="{WORD}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="{}">
<w:numPicBullet w:numPicBulletId="13"><w:pict><v:shape type="#_x0000_t75" style="width:0.25in;height:9pt"><v:imagedata r:id="bullet"/></v:shape></w:pict></w:numPicBullet>
<w:abstractNum w:abstractNumId="7"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="*"/><w:lvlPicBulletId w:val="13"/><w:legacy w:legacy="1" w:legacyIndent="360" w:legacySpace="0"/></w:lvl></w:abstractNum>
<w:num w:numId="41"><w:abstractNumId w:val="7"/></w:num><w:numIdMacAtCleanup w:val="16"/></w:numbering>"##,super::REL));
    let doc = file.open();
    let saved = Package::save(&doc);
    assert!(saved.xml("word/_rels/numbering.xml.rels").find("Relationship").is_some());
    let model = saved.open();
    let lists = &model.numbering;
    let level = lists.level(41, 0).unwrap();
    let marker = &lists.bullets[&level.picture.unwrap()];
    assert_eq!(marker.size, [18., 9.]);
    assert_eq!(lists.cleanup_id, Some(16));
    assert_eq!(level.legacy.unwrap().indent, Some(360));
    assert_eq!(model.media[marker.media.as_deref().unwrap()].as_slice(), image);
}

#[test]
fn detached_data_cannot_choose_arbitrary_package_names() {
    for path in ["../image1.pdf", "word/media/../evil.pdf", "word/vbaProject.bin", "word/document.xml", "another.xml"] {
        let mut doc = Document::from_text("ok");
        doc.passthrough.insert(format!("skaf:docx-detached/{path}"), std::sync::Arc::new(b"%PDF-".to_vec()));
        assert!(write(&doc).is_err(), "{path}");
    }
}

#[test]
fn end_control_properties_cannot_insert_unvalidated_xml() {
    let mut doc = Package::new("<w:sdt><w:sdtPr/><w:sdtContent><w:p/></w:sdtContent></w:sdt>").open();
    let p = doc.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(0)).unwrap();
    let InlineObject::ControlStart { control } = &mut p.objects[0] else { panic!("missing control") };
    control.end_pr_xml = "<w:sdtEndPr><w:rPr><w:altChunk/></w:rPr></w:sdtEndPr>".into();
    assert!(write(&doc).is_err());
}

#[test]
fn concatenated_bodies_keep_all_text_in_order() {
    let para = |text| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
    let package = Package::new(&[para("alpha"), para("beta"), para("gamma")].join("</w:body><w:body>"));
    let model = package.open();
    let saved = Package::save(&model);
    assert_eq!(saved.xml(MAIN).elements().filter(|node| node.name == "w:body").count(), 1);
    assert_eq!(saved.open().body.iter().map(|b| b.as_para().unwrap().text.as_str()).collect::<Vec<_>>(), ["alpha", "beta", "gamma"]);
}

#[test]
fn custom_numbering_preserves_pattern_fallback_and_durable_id() {
    use skaf_docs_model::{ListKind, numbering::CustomNumberFormat, props::NumRef, section::NumFormat};
    use std::sync::Arc;

    let mut doc = Document::from_text("Numbered item");
    let lists = Arc::make_mut(&mut doc.numbering);
    let id = lists.add_list(ListKind::Numbered);
    lists.durable_ids.insert(id, 6054);
    let level = &mut lists.abstracts[0].levels[0];
    level.format = NumFormat::DecimalZero;
    level.custom_format = Some(Box::new(CustomNumberFormat { pattern: "α, β, γ, ...".into(), has_fallback: true }));
    let para = doc.para_mut(skaf_docs_model::StoryRef::Body, &skaf_docs_model::Path::top(0)).unwrap();
    para.props.numbering = Some(NumRef::new(id, 0));

    let shared = skaf_docs_docx::to_shared_model(&doc).unwrap();
    assert_eq!(shared.numbering.durable_ids.get(&id), Some(&6054));
    let bytes = write(&doc).unwrap();
    let saved = read(&bytes).unwrap();
    assert_eq!(saved.numbering.durable_ids.get(&id), Some(&6054));
    let saved_level = saved.numbering.level(id, 0).unwrap();
    assert_eq!(saved_level.format, NumFormat::DecimalZero);
    assert_eq!(saved_level.custom_format, doc.numbering.level(id, 0).unwrap().custom_format);
    assert_eq!(saved.body[0].as_para().unwrap().text, "Numbered item");
}

#[test]
fn styles_accept_the_word_drawing_hint_but_not_unknown_markup() {
    const DRAWING: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
    let package = |prefix: &str, uri: &str, extra: &str| {
        let mut file = Package::new("<w:p/>");
        file.relations(LINKS, &[("style", "styles", "styles.xml")]);
        file.put(
            "word/styles.xml",
            format!(
                r#"<w:styles xmlns:w="{WORD}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
                    xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"
                    xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"
                    xmlns:{prefix}="{uri}" mc:Ignorable="w14 w15 {prefix}">
                    <w:style w:type="paragraph" w:styleId="Workshop"><w:name w:val="Workshop"/></w:style>
                    {extra}</w:styles>"#
            ),
        );
        archive(file)
    };
    for prefix in ["wp14", "drawing"] {
        let doc = read(&package(prefix, DRAWING, "")).unwrap();
        assert!(doc.styles.get("Workshop").is_some());
        assert!(Package::save(&doc).open().styles.get("Workshop").is_some());
    }
    assert!(read(&package("wp14", "urn:unknown", "")).is_err());
    assert!(read(&package("wp14", DRAWING, "<wp14:unknown/>")).is_err());
}
