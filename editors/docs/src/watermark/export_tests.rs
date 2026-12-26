use super::*;
use crate::{Storage, editor_session};
use std::io::{Cursor, Read};
use zip::ZipArchive;

fn headers(path: &Path) -> anyhow::Result<Vec<String>> {
    let mut zip = ZipArchive::new(Cursor::new(std::fs::read(path)?))?;
    let mut result = vec![];
    for i in 0..zip.len() {
        let mut part = zip.by_index(i)?;
        let name = part.name()?;
        if name.starts_with("word/header") && name.ends_with(".xml") {
            let mut xml = String::new();
            part.read_to_string(&mut xml)?;
            roxmltree::Document::parse(&xml)?;
            result.push(xml);
        }
    }
    Ok(result)
}

#[test]
fn word_watermarks_have_unique_names_and_detach_only_new_headers() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("word.docx");
    let png = dir.path().join("picture.png");
    image::RgbaImage::new(129, 87).save(&png)?;
    let mut doc = Document::from_text("Body");
    doc.last_section.title_page = true;
    doc.settings.even_odd_headers = true;
    let mut session = editor_session(doc);
    session.run(PICTURE, &json!({"path":png,"scale":75,"washout":true}))?;
    Storage::default().save(&path, &session.doc, true)?;
    let mut names = BTreeSet::new();
    for xml in headers(&path)? {
        let tree = roxmltree::Document::parse(&xml)?;
        let mut shapes = tree
            .descendants()
            .filter(|n| n.has_tag_name(("urn:schemas-microsoft-com:vml", "shape")));
        let shape = shapes.next().unwrap();
        assert!(shapes.next().is_none());
        let name = shape.attribute("id").unwrap();
        assert!(
            name.strip_prefix("WordPictureWatermark")
                .unwrap()
                .parse::<u32>()
                .is_ok()
        );
        assert!(names.insert(name.to_owned()));
        assert_eq!(shape.attribute("type"), Some("#_x0000_t75"));
        let data = shape
            .children()
            .find(|n| n.has_tag_name("imagedata"))
            .unwrap();
        assert_eq!(data.attribute("gain"), Some("19661f"));
        assert_eq!(data.attribute("blacklevel"), Some("22938f"));
        assert!(
            data.attribute((
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
                "id"
            ))
            .is_some()
        );
        assert!(!xml.contains("<w:drawing>"));
    }
    assert_eq!(names.len(), 3);
    let (mut storage, doc) = Storage::open(&path, std::fs::read(&path)?)?;
    assert!(storage.can_overwrite());
    let mut session = editor_session(doc);
    session.run(PICTURE, &json!({"scale":45,"washout":false}))?;
    storage.save(&path, &session.doc, true)?;
    for xml in headers(&path)? {
        assert!(xml.contains("WordPictureWatermark"));
        assert!(!xml.contains("blacklevel="));
    }
    let (mut storage, doc) = Storage::open(&path, std::fs::read(&path)?)?;
    assert!(storage.can_overwrite());
    let mut session = editor_session(doc);
    session.run(REMOVE, &json!({}))?;
    assert!(referenced_headers(&session.doc).is_empty());
    storage.save(&path, &session.doc, true)?;
    assert!(headers(&path)?.is_empty());
    Ok(())
}

#[test]
fn upgrade_legacy_watermark_keeps_same_image_as_regular_header_picture() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.docx");
    let png = dir.path().join("picture.png");
    image::RgbaImage::new(80, 48).save(&png)?;
    let mut doc = Document::from_text("Body");
    let id = doc.add_part(
        PartKind::Header,
        vec![para_block(
            Paragraph::with_text("Keep this header", CharProps::default()).styled("Header"),
        )],
    );
    doc.last_section.headers.default = Some(id);
    let mut session = editor_session(doc);
    session.run(PICTURE, &json!({"path":png,"washout":false}))?;
    let mut ordinary = existing_picture(&session.doc).unwrap().clone();
    if let InlineObject::Image { float, .. } = &mut ordinary {
        float.alt = AltText::default();
    }
    let at = session.doc.start_of(StoryRef::part(id));
    session
        .doc
        .insert_object(&at, ordinary, &CharProps::default())?;
    let legacy = skaf_docs_engine::io::save_bytes("legacy.docx", &session.doc)
        .map_err(anyhow::Error::msg)?;
    std::fs::write(&path, &legacy)?;
    let (mut storage, doc) = Storage::open(&path, legacy)?;
    assert!(storage.can_overwrite());
    storage.save(&path, &doc, true)?;
    let xml = &headers(&path)?[0];
    assert_eq!(xml.matches("<w:drawing>").count(), 1);
    assert_eq!(xml.matches("WordPictureWatermark").count(), 1);
    let (mut storage, doc) = Storage::open(&path, std::fs::read(&path)?)?;
    assert!(storage.can_overwrite());
    assert!(picture_options(&doc).is_some_and(|options| !options.washout));
    let mut session = editor_session(doc);
    session.run(REMOVE, &json!({}))?;
    storage.save(&path, &session.doc, true)?;
    let xml = &headers(&path)?[0];
    assert!(xml.contains("Keep this header"));
    assert_eq!(xml.matches("<w:drawing>").count(), 1);
    assert!(!xml.contains("WordPictureWatermark"));
    Ok(())
}

#[test]
fn picture_format_edits_survive_watermark_export() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let png = dir.path().join("picture.png");
    image::RgbaImage::new(120, 65).save(&png)?;
    let mut session = editor_session(Document::from_text("Body"));
    session.run(PICTURE, &json!({"path":png}))?;
    let story = StoryRef::part(session.doc.last_section.headers.default.unwrap());
    let at = session.doc.start_of(story);
    for transparency in [0, 30_000] {
        let para = session.doc.para_mut(story, &at.path)?;
        let Some(InlineObject::Image {
            float, crop, fx, ..
        }) = para.object_at_mut(0)
        else {
            panic!("missing image")
        };
        float.flip_h = true;
        float.rot = 20.;
        *crop = [0.05, 0.1, 0.15, 0.2];
        fx.transparency = transparency;
        para.touch();
        let path = dir.path().join(format!("crop{transparency}.docx"));
        Storage::default().save(&path, &session.doc, true)?;
        assert!(headers(&path)?[0].contains("WordPictureWatermark"));
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let Some(InlineObject::Image {
            float, crop, fx, ..
        }) = existing_picture(&doc)
        else {
            panic!("lost watermark")
        };
        assert_eq!(*crop, [0.05, 0.1, 0.15, 0.2]);
        assert_eq!(float.rot, 20.);
        assert!(float.flip_h);
        assert_eq!(fx.transparency, transparency);
    }
    Ok(())
}

#[test]
fn transparency_is_absolute_and_never_changes_a_shared_image() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let png = dir.path().join("source.png");
    let path = dir.path().join("transparent.docx");
    let mut image = image::RgbaImage::from_pixel(20, 10, image::Rgba([15, 41, 92, 255]));
    image.put_pixel(0, 0, image::Rgba([57, 81, 102, 128]));
    image.put_pixel(1, 0, image::Rgba([11, 22, 33, 0]));
    image.save(&png)?;
    let original = std::fs::read(&png)?;
    let mut session = editor_session(Document::from_text("Keep this body"));
    session.run(PICTURE, &json!({"path":png,"washout":false}))?;
    let mut ordinary = existing_picture(&session.doc).unwrap().clone();
    if let InlineObject::Image { float, .. } = &mut ordinary {
        float.alt = AltText::default();
    }
    let story = StoryRef::part(session.doc.last_section.headers.default.unwrap());
    let at = session.doc.start_of(story);
    let mut after = at.clone();
    after.off += OBJ.len_utf8();
    session
        .doc
        .insert_object(&after, ordinary, &CharProps::default())?;
    session.set_selection(crate::Selection::new(at, after));
    session.run(
        "picture.adjust",
        &json!({"field":"transparency","percent":43.25}),
    )?;
    let mut storage = Storage::default();
    for (percent, alpha, half) in [
        (43.25, 145, 73),
        (75., 64, 32),
        (100., 0, 0),
        (25., 191, 96),
    ] {
        if percent != 43.25 {
            session.run(PICTURE, &json!({"transparency":percent,"washout":true}))?;
        }
        storage.save(&path, &session.doc, true)?;
        let xml = &headers(&path)?[0];
        assert_eq!(xml.matches("WordPictureWatermark").count(), 1);
        assert_eq!(xml.matches("<w:drawing>").count(), 1);
        assert!(!xml.contains("alphaModFix"));
        let bytes = std::fs::read(&path)?;
        let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
        let mut media = vec![];
        for i in 0..zip.len() {
            let mut part = zip.by_index(i)?;
            if part.name()?.starts_with("word/media/") {
                let mut buffer = vec![];
                part.read_to_end(&mut buffer)?;
                media.push(buffer);
            }
        }
        assert_eq!(media.len(), 2);
        assert!(media.contains(&original));
        let rendered = media.iter().find(|m| **m != original).unwrap();
        let pixels = image::load_from_memory(rendered)?.into_rgba8();
        assert_eq!(pixels.get_pixel(4, 0).0, [15, 41, 92, alpha]);
        assert_eq!(pixels.get_pixel(0, 0).0, [57, 81, 102, half]);
        assert_eq!(pixels.get_pixel(1, 0).0[3], 0);
        drop(zip);
        let (opened, doc) = Storage::open(&path, bytes)?;
        assert!(opened.can_overwrite());
        assert_eq!(picture_options(&doc).unwrap().transparency, percent);
        let Some(InlineObject::Image { media, .. }) = existing_picture(&doc) else {
            panic!("lost picture")
        };
        assert_eq!(&*doc.media[media], &original);
        storage = opened;
        session = editor_session(doc);
    }
    session.run(PICTURE, &json!({"scale":80,"washout":false}))?;
    assert_eq!(picture_options(&session.doc).unwrap().transparency, 25.);
    for amount in [-0.1, 100.1] {
        assert!(
            session
                .run(PICTURE, &json!({"transparency":amount}))
                .is_err()
        );
    }
    session.run(REMOVE, &json!({}))?;
    storage.save(&path, &session.doc, true)?;
    let xml = &headers(&path)?[0];
    assert_eq!(xml.matches("<w:drawing>").count(), 1);
    assert!(!xml.contains("WordPictureWatermark"));
    Ok(())
}
