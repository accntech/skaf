use std::sync::Arc;

use skaf_docs_docx::{DocxError, XmlKind, read_xml, sniff_xml, write_wordml2003};
use skaf_docs_model::{
    Block, Blocks, CharProps, Comment, Document, InlineObject, Paragraph, PartKind, Revision, RevisionKind, Rgb, TextColor,
    numbering::ListKind,
    para::NoteKind,
    para_block,
    picfx::PicFx,
    props::{Align, NumRef},
    table::{Cell, Table},
};

fn story(text: &str) -> Blocks {
    vec![para_block(Paragraph::with_text(text, CharProps::default()))]
}

fn text_at(doc: &Document, id: u32) -> String {
    doc.parts[&id].blocks[0].as_para().unwrap().plain_text()
}

fn note_ref(p: &mut Paragraph, id: u32) {
    p.push_object(InlineObject::NoteRef { id, kind: NoteKind::Footnote, custom: String::new() }, &CharProps::default());
}

fn picture(key: &str, fx: PicFx) -> Arc<Block> {
    let mut p = Paragraph::new();
    p.push_object(
        InlineObject::Image {
            media: key.to_owned(),
            w: 48.0,
            h: 28.0,
            alt: "swatch".into(),
            crop: [0.0; 4],
            fx,
            float: Default::default(),
            ole: None,
        },
        &CharProps::default(),
    );
    para_block(p)
}

fn workbook() -> Document {
    let mut doc = Document::new();
    doc.core.title = "Winter <garden> & seed".into();
    doc.core.creator = "Ren".into();
    let header = doc.add_part(PartKind::Header, story("Cold frame"));
    let note = doc.add_part(PartKind::Footnote, story("Plant under cover."));
    let comment = doc.add_part(PartKind::Comment, story("Use the large pot."));
    doc.comments.insert(8, Comment { author: "Jess".into(), part: comment, ..Default::default() });
    doc.revisions.push(Revision { kind: RevisionKind::Insert, author: "Ren".into(), move_name: None, timing: From::from((String::new(), None)) });
    doc.last_section.headers.default = Some(header);
    let mut p = Paragraph::new();
    let empty = CharProps::default();
    p.push_object(InlineObject::CommentStart { id: 8 }, &empty);
    p.push_text("Use ", &empty);
    note_ref(&mut p, note);
    p.push_text(
        "gloves",
        &CharProps {
            size: Some(16.0),
            bold: Some(true),
            italic: Some(true),
            color: Some(TextColor::explicit(Rgb(31, 131, 11))),
            ..Default::default()
        },
    );
    p.push_text(" and ", &empty);
    p.push_text("read on", &CharProps { link: Some("https://example.org/guide?grow=yes&month=3".into()), ..Default::default() });
    p.push_object(InlineObject::CommentEnd { id: 8 }, &empty);
    p.props.align = Some(Align::Center);
    p.props.indent_left = Some(24.0);
    p.props.space_after = Some(9.0);
    let list = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
    let mut bullet = Paragraph::with_text("Step one", CharProps { ins: Some(0), ..Default::default() });
    bullet.props.numbering = Some(NumRef::new(list, 0));
    let photo = picture(&doc.add_media(super::word_xml::png(), "png"), PicFx::default());
    let mut grid = Table::new(2, 2, 280.0);
    grid.rows[0].cells[0] = Cell::with_text("Tools");
    grid.rows[0].cells[1] = Cell::with_text("Gloves");
    grid.rows[1].cells[0].props.shading = Some(Rgb(12, 144, 32));
    doc.body = vec![para_block(p), para_block(bullet), photo, Arc::new(Block::Grid(grid)), para_block(Paragraph::new())];
    doc
}

#[test]
fn round_trips_through_the_2003_reader() {
    let xml = write_wordml2003(&workbook()).unwrap();
    assert_eq!(sniff_xml(&xml), XmlKind::WordMl2003);
    let encoded = std::str::from_utf8(&xml).unwrap();
    for key in [
        "<w:wordDocument",
        "http://schemas.microsoft.com/office/word/2003/wordml",
        "<w:binData",
        "<w:hlink w:dest=\"https://example.org/guide?grow=yes&amp;month=3\"",
        "<w:footnote>",
        "<wx:sect>",
        "Word.Insertion",
        "Word.Comment",
    ] {
        assert!(encoded.contains(key), "missing {key}");
    }
    for key in ["<w:drawing", "w:szCs"] {
        assert!(!encoded.contains(key));
    }
    let doc = read_xml(&xml).unwrap();
    assert_eq!((doc.core.title.as_str(), doc.core.creator.as_str()), ("Winter <garden> & seed", "Ren"));
    let opening = doc.body[0].as_para().unwrap();
    assert_eq!(opening.plain_text(), "Use gloves and read on");
    assert_eq!((opening.props.align, opening.props.indent_left, opening.props.space_after), (Some(Align::Center), Some(24.0), Some(9.0)));
    let bold = opening.props_of_char(opening.text.find("gloves").unwrap());
    assert_eq!((bold.bold, bold.italic, bold.size), (Some(true), Some(true), Some(16.0)));
    assert_eq!(bold.color, Some(TextColor::explicit(Rgb(31, 131, 11))));
    let link = opening.props_of_char(opening.text.find("read on").unwrap());
    assert_eq!(link.link.as_deref(), Some("https://example.org/guide?grow=yes&month=3"));
    let note = opening.objects.iter().find_map(|item| if let InlineObject::NoteRef { id, .. } = item { Some(*id) } else { None }).unwrap();
    assert_eq!(text_at(&doc, note), "Plant under cover.");
    let comment = doc.comments.values().next().unwrap();
    assert_eq!(comment.author, "Jess");
    assert_eq!(text_at(&doc, comment.part), "Use the large pot.");
    let list = doc.body[1].as_para().unwrap();
    assert!(list.props.numbering.is_some());
    for revision in [list.mark.ins, list.props_of_char(0).ins] {
        assert_eq!(doc.revisions[revision.unwrap() as usize].author, "Ren");
    }
    let photo = doc.body[2].as_para().unwrap();
    assert!(matches!(&photo.objects[..], [InlineObject::Image { w: 48.0, h: 28.0, alt, .. }] if alt == "swatch"));
    assert_eq!(doc.media.len(), 1);
    let table = doc.body[3].as_table().unwrap();
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0].cells[1].blocks[0].as_para().unwrap().plain_text(), "Gloves");
    assert_eq!(table.rows[1].cells[0].props.shading, Some(Rgb(12, 144, 32)));
    assert_eq!(text_at(&doc, doc.last_section.headers.default.unwrap()), "Cold frame");
}

#[test]
fn control_characters_and_unsupported_content_do_not_break_the_file() {
    let mut doc = Document::new();
    let mut p = Paragraph::new();
    let props = CharProps { size: Some(f32::NAN), ..Default::default() };
    p.push_object(
        InlineObject::Opaque { format: "docx".into(), xml: "<w:r><w:t>label</w:t></w:r>".into(), text: "label".into() },
        &CharProps::default(),
    );
    p.push_text("a\u{2}b\u{FFFE}c & < > \"words\"", &props);
    doc.body = vec![para_block(p)];
    let bytes = write_wordml2003(&doc).unwrap();
    let serialized = std::str::from_utf8(&bytes).unwrap();
    assert!(['\u{2}', '\u{FFFE}'].into_iter().all(|ch| !serialized.contains(ch)));
    assert!(["<w:drawing", "<mc:"].into_iter().all(|tag| !serialized.contains(tag)));
    let reopened = read_xml(&bytes).unwrap();
    assert_eq!(reopened.body[0].as_para().unwrap().plain_text(), "labelabc & < > \"words\"");
}

#[test]
fn big_and_deep_documents_write() {
    let text = "soil ".repeat(400_000);
    let mut doc = Document::new();
    doc.body = story(&text);
    let xml = write_wordml2003(&doc).unwrap();
    assert_eq!(read_xml(&xml).unwrap().body[0].as_para().unwrap().plain_text(), text);
    let mut blocks = story("inside");
    for _ in 0..60 {
        let mut outer = Table::new(1, 1, 100.0);
        outer.rows[0].cells[0].blocks = blocks;
        blocks = vec![Arc::new(Block::Grid(outer)), para_block(Paragraph::new())];
    }
    doc.body = blocks;
    if let Ok(xml) = write_wordml2003(&doc) {
        let _ = read_xml(&xml);
    }
}

#[test]
fn picture_brightness_and_contrast_round_trip() {
    let inputs = [PicFx::new(70_000, -70_000, 0), PicFx::new(-30_000, 50_000, 40_000), PicFx::default()];
    let mut doc = Document::new();
    let key = doc.add_media(super::word_xml::png(), "png");
    doc.body = inputs.iter().map(|fx| picture(&key, *fx)).collect();
    let bytes = write_wordml2003(&doc).unwrap();
    let xml = std::str::from_utf8(&bytes).unwrap();
    assert!(xml.contains(r#"gain="19661f""#) && xml.contains(r#"blacklevel="22938f""#));
    let result = read_xml(&bytes).unwrap();
    let images: Vec<_> = result.body.iter().filter_map(|p| p.as_para()).flat_map(|p| &p.objects).collect();
    assert_eq!(images.len(), inputs.len());
    for (object, expected) in images.into_iter().zip(inputs) {
        let InlineObject::Image { fx, .. } = object else { panic!("expected image") };
        assert!((fx.bright - expected.bright).abs() <= 2 && (fx.contrast - expected.contrast).abs() <= 2);
        assert_eq!(fx.transparency, 0);
    }
}

#[test]
fn shared_header_and_repeated_note_are_not_inlined_per_reference() {
    let mut doc = Document::new();
    let title = doc.add_part(PartKind::Header, story(&("SHAREDHEADER ".to_owned() + &"H".repeat(10_000))));
    let note = doc.add_part(PartKind::Footnote, story(&("SHAREDNOTE ".to_owned() + &"N".repeat(10_000))));
    doc.last_section.headers.default = Some(title);
    let section = doc.last_section.clone();
    doc.body = (0..1000)
        .map(|i| {
            let mut p = Paragraph::with_text("Review", CharProps::default());
            p.section = Some(Box::new(section.clone()));
            if i < 500 {
                note_ref(&mut p, note);
            }
            para_block(p)
        })
        .collect();
    let bytes = write_wordml2003(&doc).unwrap();
    assert!(bytes.len() < 2_000_000);
    let xml = std::str::from_utf8(&bytes).unwrap();
    for token in ["SHAREDHEADER", "SHAREDNOTE"] {
        assert!((1..=3).contains(&xml.matches(token).count()), "{token}");
    }
    assert!(read_xml(&bytes).unwrap().body.len() >= 1000);
}

#[test]
fn headers_past_the_inlined_byte_budget_fail_the_export() {
    let mut doc = Document::new();
    let left = doc.add_part(PartKind::Header, story(&"L".repeat(1_000_000)));
    let right = doc.add_part(PartKind::Header, story(&"R".repeat(1_000_000)));
    doc.body = [left, right]
        .into_iter()
        .cycle()
        .take(80)
        .map(|id| {
            let mut p = Paragraph::with_text("Heading", CharProps::default());
            let mut section = doc.last_section.clone();
            section.headers.default = Some(id);
            p.section = Some(Box::new(section));
            para_block(p)
        })
        .collect();
    assert!(matches!(write_wordml2003(&doc), Err(DocxError::Limit(_))));
}
