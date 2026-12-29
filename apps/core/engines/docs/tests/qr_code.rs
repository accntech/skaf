#![cfg(test)]

use archive::{Archive, Compression, Limits, Writer};
use serde_json::json;
use skaf_docs_engine::{
    Selection, Session,
    cmd::insert::selected_qr_text,
    doc::{
        Document, Pos,
        para::{InlineObject, OBJ},
    },
};

const ORIGINAL: &str = "https://example.com/?a=1&b=2\r\nCafé • 東京";
const REPLACEMENT: &str = "https://example.org/updated";

fn insert(session: &mut Session, text: &str) {
    session.run("insert.qrCode", &json!({"text": text, "width": 90})).unwrap();
}

fn select(session: &mut Session, index: usize) {
    session.sel = Selection::new(Pos::body(0, index * OBJ.len_utf8()), Pos::body(0, (index + 1) * OBJ.len_utf8()));
}

fn picture(doc: &Document, index: usize) -> (&str, &[u8], f32, f32) {
    let objects = &doc.body[0].as_para().unwrap().objects;
    let InlineObject::Image { media, alt, w, h, .. } = &objects[index] else { panic!("expected a picture") };
    (alt, &doc.media[media], *w, *h)
}

#[test]
fn qr_code_round_trips_as_a_word_picture_with_editable_source() {
    let mut session = Session::new(Document::new());
    insert(&mut session, ORIGINAL);
    insert(&mut session, ORIGINAL);
    let file = docx::write(&session.doc).unwrap();
    let mut archive = Archive::open(&file, Limits::new(128, 8 << 20)).unwrap();
    let main = archive.read("word/document.xml", 1 << 20).unwrap().unwrap();
    assert!(std::str::from_utf8(&main).unwrap().contains("<a:blip r:embed="));
    let rels = archive.read("word/_rels/document.xml.rels", 1 << 20).unwrap().unwrap();
    assert!(std::str::from_utf8(&rels).unwrap().contains("/relationships/image"));
    let name = archive.names().find(|name| name.starts_with("word/media/") && name.ends_with(".png")).unwrap().into_owned();
    let png = archive.read(&name, 1 << 20).unwrap().unwrap();
    let pixels = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().into_luma8();
    assert_eq!(pixels.width(), pixels.height());
    assert_eq!(pixels.get_pixel(0, 0)[0], 255);
    assert!(pixels.as_raw().contains(&0));

    let mut session = Session::new(docx::read(&file).unwrap());
    select(&mut session, 0);
    assert_eq!(selected_qr_text(&session), Some(ORIGINAL));
    session.run("object.altText", &json!({"text": "Read the guide"})).unwrap();
    session.run("qrCode.edit", &json!({"text": REPLACEMENT})).unwrap();
    assert_eq!(selected_qr_text(&session), Some(REPLACEMENT));
    let (alt, updated, w, h) = picture(&session.doc, 0);
    assert_eq!((alt, w, h), ("Read the guide", 90., 90.));
    assert_ne!(updated, png.as_slice());
    assert_eq!(picture(&session.doc, 1).1, png.as_slice());

    session.run("edit.undo", &json!({})).unwrap();
    assert_eq!(selected_qr_text(&session), Some(ORIGINAL));
    assert_eq!(picture(&session.doc, 0).1, png.as_slice());
    session.run("edit.redo", &json!({})).unwrap();
    let mut reopened = Session::new(docx::read(&docx::write(&session.doc).unwrap()).unwrap());
    select(&mut reopened, 0);
    assert_eq!(selected_qr_text(&reopened), Some(REPLACEMENT));
    select(&mut reopened, 1);
    assert_eq!(selected_qr_text(&reopened), Some(ORIGINAL));
    reopened.run("picture.change", &json!({"data": skaf_docs_engine::cmd::insert::base64_encode(&png)})).unwrap();
    assert_eq!(selected_qr_text(&reopened), None);
}

#[test]
fn invalid_qr_text_leaves_the_picture_unchanged() {
    let mut session = Session::new(Document::new());
    insert(&mut session, ORIGINAL);
    select(&mut session, 0);
    let before = session.doc.clone();
    for text in ["  ", &"x".repeat(3000)] {
        assert!(session.run("insert.qrCode", &json!({"text": text})).is_err());
        assert!(session.run("qrCode.edit", &json!({"text": text})).is_err());
        assert_eq!(session.doc, before);
        assert_eq!(selected_qr_text(&session), Some(ORIGINAL));
    }

    let file = docx::write(&session.doc).unwrap();
    let mut archive = Archive::open(&file, Limits::new(128, 8 << 20)).unwrap();
    let names: Vec<_> = archive.names().map(|name| name.into_owned()).collect();
    let mut writer = Writer::new();
    for name in names {
        let mut bytes = archive.read(&name, 2 << 20).unwrap().unwrap();
        if name == "word/document.xml" {
            let encoded = skaf_docs_engine::cmd::insert::base64_encode(ORIGINAL.as_bytes());
            let xml = std::str::from_utf8(&bytes).unwrap();
            assert!(xml.contains(&encoded));
            bytes = xml.replace(&encoded, "invalid!").into_bytes();
        }
        writer.add(&name, &bytes, Compression::Deflated).unwrap();
    }
    let mut reopened = Session::new(docx::read(&writer.finish().unwrap()).unwrap());
    select(&mut reopened, 0);
    assert_eq!(selected_qr_text(&reopened), None);
    assert_eq!(picture(&reopened.doc, 0).1, picture(&before, 0).1);
}
