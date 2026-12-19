use anyhow::{Context, Result};
use serde_json::json;
use skaf_docs::{
    Session, Storage,
    doc::{Document, StoryRef},
};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
};
use wordcraft_engine::io;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const TEXT: &str = "Format fixture";
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const STRICT: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";

fn document() -> Result<Document> {
    let mut session = Session::new(Document::new());
    session.run("text.insert", &json!({"text": TEXT}))?;
    Ok(session.doc)
}

fn pack(filename: &str) -> Result<Vec<u8>> {
    io::save_bytes(filename, &document()?).map_err(anyhow::Error::msg)
}

fn zip_with(
    original: &[u8],
    modified_name: &str,
    modify: impl Fn(&str) -> String,
    extra: &[(&str, &[u8])],
) -> Result<Vec<u8>> {
    let mut original = ZipArchive::new(Cursor::new(original))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..original.len() {
        let mut part = original.by_index(index)?;
        let name = part.name()?.into_owned();
        out.start_file(&name, SimpleFileOptions::default())?;
        if name == modified_name {
            let mut xml = String::new();
            part.read_to_string(&mut xml)?;
            out.write_all(modify(&xml).as_bytes())?;
        } else {
            std::io::copy(&mut part, &mut out)?;
        }
    }
    for (name, bytes) in extra {
        out.start_file(*name, SimpleFileOptions::default())?;
        out.write_all(bytes)?;
    }
    Ok(out.finish()?.into_inner())
}

fn assert_guarded(filename: &str, bytes: Vec<u8>, export_allowed: bool) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join(filename);
    let copy = folder.path().join(format!("copy-{filename}"));
    let changed = folder.path().join("changed.docx");
    let pdf = folder.path().join("output.pdf");
    fs::write(&path, &bytes)?;
    let (mut storage, doc) = Storage::open(&path, bytes.clone())?;
    assert_eq!(doc.plain_text(StoryRef::Body).trim_end(), TEXT);
    assert!(storage.read_only());
    assert!(!storage.can_overwrite());
    assert!(storage.save(&path, &doc, true).is_err());
    assert!(storage.save(&copy, &doc, true).is_err());
    assert!(storage.save(&changed, &doc, true).is_err());
    assert!(!copy.exists());
    assert!(!changed.exists());
    storage.save(&path, &doc, false)?;
    storage.save(&copy, &doc, false)?;
    assert_eq!(fs::read(&copy)?, bytes);
    if export_allowed {
        storage.export_pdf(&pdf, &doc)?;
        assert!(fs::read(pdf)?.starts_with(b"%PDF"));
        assert_eq!(storage.path(), Some(copy.as_path()));
    } else {
        assert!(storage.export_pdf(&pdf, &doc).is_err());
        assert!(!pdf.exists());
    }
    assert_eq!(fs::read(path)?, bytes);
    Ok(())
}

#[test]
fn strict_main_namespace_is_guarded_even_under_a_legacy_extension() -> Result<()> {
    let bytes = zip_with(
        &pack("format.docx")?,
        "word/document.xml",
        |xml| xml.replace(TRANSITIONAL, STRICT),
        &[],
    )?;
    assert_guarded("strict.docx", bytes.clone(), true)?;
    assert_guarded("renamed.doc", bytes, true)
}

#[test]
fn signature_and_macro_parts_are_preserved_without_rewriting() -> Result<()> {
    let signed_marker = zip_with(
        &pack("format.docx")?,
        "",
        str::to_owned,
        &[("_xmlsignatures/origin.sigs", b"")],
    )?;
    assert_guarded("signed-marker.docx", signed_marker, true)?;
    for ext in ["docm", "dotm"] {
        let filename = format!("macro.{ext}");
        let macro_marker = zip_with(
            &pack(&filename)?,
            "",
            str::to_owned,
            &[("word/vbaProject.bin", b"inert marker for a test only")],
        )?;
        assert_guarded(&filename, macro_marker.clone(), true)?;
        assert_guarded("renamed.rtf", macro_marker, true)?;
    }
    Ok(())
}

#[test]
fn explicit_edit_and_write_restrictions_prevent_pdf_export() -> Result<()> {
    let mut locked = document()?;
    locked.settings.protection = Some("readOnly".into());
    let bytes = io::save_bytes("locked.docx", &locked).map_err(anyhow::Error::msg)?;
    assert_guarded("locked.docx", bytes, false)?;
    let write_reservation = zip_with(
        &pack("format.docx")?,
        "word/settings.xml",
        |xml| xml.replace("</w:settings>", "<w:writeProtection/></w:settings>"),
        &[],
    )?;
    assert_guarded("write-reserved.docx", write_reservation, false)
}

#[test]
fn encrypted_inputs_offer_no_write_or_export_path() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let doc = document()?;
    for ext in ["docx", "docm", "dotx", "dotm", "odt", "ott"] {
        let filename = format!("encrypted.{ext}");
        let path = folder.path().join(&filename);
        let bytes = io::save_bytes_with(
            &filename,
            &doc,
            Some("fixture-password"),
            &Default::default(),
        )
        .map_err(anyhow::Error::msg)?;
        fs::write(&path, &bytes)?;
        let failure = Storage::open(&path, bytes.clone())
            .err()
            .context("encrypted file opened")?;
        assert!(
            failure.to_string().contains("Encrypted documents"),
            "{failure:#}"
        );
        assert_eq!(fs::read(path)?, bytes);
    }
    Ok(())
}

#[test]
fn malformed_packages_and_unrecognized_extensions_are_refused() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("unexpected.txt", SimpleFileOptions::default())?;
    zip.write_all(b"Not a Word package")?;
    let unknown_zip = zip.finish()?.into_inner();
    let examples = [
        ("invalid.docx", b"invalid".to_vec()),
        ("truncated.docx", b"PK\x03\x04".to_vec()),
        ("unknown.docx", unknown_zip),
        ("unknown.zip", pack("format.docx")?),
    ];
    for (filename, bytes) in examples {
        let path = folder.path().join(filename);
        fs::write(&path, &bytes)?;
        assert!(Storage::open(&path, bytes.clone()).is_err(), "{filename}");
        assert_eq!(fs::read(path)?, bytes);
    }
    Ok(())
}

#[test]
fn dotx_can_save_as_template_but_does_not_overwrite_existing_templates() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("input.dotx");
    let copy = folder.path().join("edited.dotx");
    let new_template = folder.path().join("from-scratch.dotx");
    let original = pack("input.dotx")?;
    fs::write(&path, &original)?;
    let (mut storage, doc) = Storage::open(&path, original.clone())?;
    let mut session = Session::new(doc);
    session.run("caret.docEnd", &json!({}))?;
    session.run("text.insert", &json!({"text":" updated"}))?;
    assert!(
        Storage::default()
            .save(&new_template, &session.doc, true)
            .is_err()
    );
    assert!(!new_template.exists());
    assert!(storage.save(&path, &session.doc, true).is_err());
    storage.save(&copy, &session.doc, true)?;
    let edited = fs::read(&copy)?;
    assert!(!storage.can_overwrite());
    assert!(storage.save(&copy, &session.doc, true).is_err());
    assert_eq!(fs::read(&copy)?, edited);
    let mut parts = ZipArchive::new(Cursor::new(&edited))?;
    let mut content_types = String::new();
    parts
        .by_name("[Content_Types].xml")?
        .read_to_string(&mut content_types)?;
    assert!(content_types.contains("wordprocessingml.template.main+xml"));
    let (_, doc) = Storage::open(&copy, edited)?;
    assert!(doc.plain_text(StoryRef::Body).contains("updated"));
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[cfg(target_os = "macos")]
fn binary_template(path: &Path, has_macro_marker: bool) -> Result<Vec<u8>> {
    use craft_cfb::{CompoundFile, EntryKind, Version, Writer};

    let text = path.join("fixture.txt");
    fs::write(&text, TEXT)?;
    let output = std::process::Command::new("/usr/bin/textutil")
        .args(["-convert", "doc", "-stdout"])
        .arg(text)
        .output()?;
    assert!(output.status.success());
    let original = CompoundFile::open(&output.stdout)?;
    let mut template = Writer::new(Version::V3);
    for id in original.walk() {
        let entry = original.entry(id).context("missing compound entry")?;
        if entry.kind == EntryKind::Stream {
            let path = original.path(id).context("missing compound path")?;
            let mut bytes = original.read(id)?;
            if entry.name == "WordDocument" {
                // FibBase.fDot distinguishes a binary Word template from a document.
                *bytes.get_mut(10).context("missing FibBase flags")? |= 1;
            }
            template.stream_at(&path, bytes)?;
        }
    }
    if has_macro_marker {
        template.stream_at("Macros/VBA/dir", b"inert test part".to_vec())?;
    }
    Ok(template.finish())
}

#[cfg(target_os = "macos")]
#[test]
fn binary_templates_import_without_overwriting_and_vba_storage_is_guarded() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("input.dot");
    let copy = folder.path().join("edited.docx");
    let unchanged = folder.path().join("unchanged.dot");
    let pdf = folder.path().join("output.pdf");
    let original = binary_template(folder.path(), false)?;
    fs::write(&path, &original)?;
    let (mut storage, doc) = Storage::open(&path, original.clone())?;
    let (mut copy_storage, _) = Storage::open(&path, original.clone())?;
    copy_storage.save(&unchanged, &doc, false)?;
    assert_eq!(fs::read(&unchanged)?, original);
    let mut session = Session::new(doc);
    assert_eq!(session.doc.plain_text(StoryRef::Body).trim_end(), TEXT);
    session.run("caret.docEnd", &json!({}))?;
    session.run("text.insert", &json!({"text":" updated"}))?;
    assert!(storage.save(&path, &session.doc, true).is_err());
    storage.save(&copy, &session.doc, true)?;
    let (_, saved) = Storage::open(&copy, fs::read(&copy)?)?;
    assert!(saved.plain_text(StoryRef::Body).contains("updated"));
    storage.export_pdf(&pdf, &saved)?;
    assert!(fs::read(pdf)?.starts_with(b"%PDF"));
    assert_eq!(fs::read(path)?, original);
    assert_guarded("macro.dot", binary_template(folder.path(), true)?, true)
}

#[test]
fn opaque_parts_survive_an_unchanged_copy_and_block_lossy_overwrite() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("opaque.docx");
    let copy = folder.path().join("opaque-copy.docx");
    let part_name = "calibration/blob.dat";
    let payload = b"Opaque synthetic data";
    let original = zip_with(
        &pack("opaque.docx")?,
        "[Content_Types].xml",
        |xml| {
            xml.replace(
                "</Types>",
                "<Override PartName=\"/calibration/blob.dat\" ContentType=\"application/octet-stream\"/></Types>",
            )
        },
        &[(part_name, payload)],
    )?;
    fs::write(&path, &original)?;
    let (mut storage, doc) = Storage::open(&path, original.clone())?;
    let (mut copy_storage, _) = Storage::open(&path, original.clone())?;
    copy_storage.save(&copy, &doc, false)?;
    assert_eq!(fs::read(copy)?, original);
    let mut session = Session::new(doc);
    session.run("caret.docEnd", &json!({}))?;
    session.run("text.insert", &json!({"text": " updated"}))?;
    if storage.save(&path, &session.doc, true).is_ok() {
        let mut rewritten = ZipArchive::new(Cursor::new(fs::read(&path)?))?;
        let mut actual = Vec::new();
        rewritten.by_name(part_name)?.read_to_end(&mut actual)?;
        assert_eq!(actual, payload);
    } else {
        assert_eq!(fs::read(path)?, original);
    }
    Ok(())
}

#[test]
fn embedded_object_and_preview_survive_an_unrelated_edit() -> Result<()> {
    // A harmless compound object with a real inline PNG preview, never activated.
    let mut object = craft_cfb::Writer::new(craft_cfb::Version::V3);
    object.stream_at("Contents", b"Embedded text".to_vec())?;
    let payload = object.finish();
    let mut s = Session::new(document()?);
    s.run("caret.docEnd", &json!({}))?;
    s.run("insert.picture",&json!({"data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}))?;
    let bytes = io::save_bytes("sample.docx", &s.doc).map_err(anyhow::Error::msg)?;
    let bytes = zip_with(
        &bytes,
        "[Content_Types].xml",
        |xml| {
            xml.replace("</Types>",r#"<Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/></Types>"#)
        },
        &[("word/embeddings/oleObject1.bin", &payload)],
    )?;
    let bytes = zip_with(
        &bytes,
        "word/_rels/document.xml.rels",
        |xml| {
            xml.replace("</Relationships>",r#"<Relationship Id="rIdPackage" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="embeddings/oleObject1.bin"/></Relationships>"#)
        },
        &[],
    )?;
    let bytes = zip_with(
        &bytes,
        "word/document.xml",
        |xml| {
            let id = xml
                .split_once("r:embed=\"")
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap();
            let start = xml.find("<w:drawing>").unwrap();
            let end = xml.find("</w:drawing>").unwrap() + "</w:drawing>".len();
            let body = format!(
                r#"<w:object xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><v:shape id="embedded" style="width:72pt;height:36pt"><v:imagedata r:id="{id}"/></v:shape><o:OLEObject Type="Embed" ProgID="Package" ShapeID="embedded" DrawAspect="Content" ObjectID="_11223344" r:id="rIdPackage"/></w:object>"#
            );
            format!("{}{}{}", &xml[..start], body, &xml[end..])
        },
        &[],
    )?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("object.docx");
    fs::write(&path, &bytes)?;
    let (mut storage, doc) = Storage::open(&path, bytes.clone())?;
    let mut edit = Session::new(doc);
    edit.run("caret.docStart", &json!({}))?;
    edit.run("text.insert", &json!({"text":"Updated "}))?;
    let target = dir.path().join("edited.docx");
    storage.save(&target, &edit.doc, true)?;
    assert_eq!(fs::read(path)?, bytes);
    let mut zip = ZipArchive::new(fs::File::open(&target)?)?;
    let mut xml = String::new();
    zip.by_name("word/document.xml")?.read_to_string(&mut xml)?;
    assert!(xml.contains("o:OLEObject") && xml.contains("v:imagedata") && xml.contains("Updated"));
    let embedded = zip
        .file_names()
        .flatten()
        .find(|name| name.starts_with("word/embeddings/"))
        .context("missing embedded object")?
        .into_owned();
    let mut actual = vec![];
    zip.by_name(&embedded)?.read_to_end(&mut actual)?;
    assert_eq!(actual, payload);
    Ok(())
}

#[test]
fn blank_documents_only_create_transitional_docx() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for ext in skaf_docs::EXTENSIONS
        .iter()
        .copied()
        .chain(["xml", "zip", "bin"])
    {
        let path = dir.path().join(format!("new.{ext}"));
        let result = Storage::default().save(&path, &Document::new(), false);
        assert_eq!(result.is_ok(), ext == "docx", "{ext}");
        assert_eq!(path.exists(), ext == "docx");
        if ext == "docx" {
            let mut archive = ZipArchive::new(fs::File::open(path)?)?;
            let mut xml = String::new();
            archive
                .by_name("word/document.xml")?
                .read_to_string(&mut xml)?;
            assert!(xml.contains(TRANSITIONAL));
            assert!(!xml.contains(STRICT));
            assert!(
                !archive
                    .file_names()
                    .flatten()
                    .any(|part| part.contains("vbaProject") || part.contains("_xmlsignatures"))
            );
        }
    }
    Ok(())
}

#[test]
fn concurrent_local_edits_cannot_silently_replace_another_authors_version() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("shared.docx");
    let copy = dir.path().join("other.docx");
    let mut first = Storage::default();
    first.save(&path, &document()?, true)?;
    let (mut second, doc) = Storage::open(&path, fs::read(&path)?)?;
    let mut first_session = Session::new(doc.clone());
    let mut second_session = Session::new(doc);
    first_session.run("text.insert", &json!({"text":"First "}))?;
    second_session.run("text.insert", &json!({"text":"Second "}))?;
    first.save(&path, &first_session.doc, true)?;
    assert!(second.save(&path, &second_session.doc, true).is_err());
    second.save(&copy, &second_session.doc, true)?;
    for (target, expected) in [(&path, "First "), (&copy, "Second ")] {
        let (_, doc) = Storage::open(target, fs::read(target)?)?;
        assert_eq!(doc.plain_text(StoryRef::Body), format!("{expected}{TEXT}"));
    }
    Ok(())
}

/// Independently produced Office files. These are data-only inputs. This test
/// never starts Office, runs a macro, follows a relationship or modifies a fixture.
#[test]
#[ignore = "set SKAF_WORD_CORPUS to the pinned Apache POI and Open XML SDK samples"]
fn external_office_packages_preserve_all_bytes() -> Result<()> {
    let root =
        std::path::PathBuf::from(std::env::var_os("SKAF_WORD_CORPUS").context("SKAF_WORD_CORPUS")?);
    let cases = [
        (
            "SimpleMacro.docm",
            "This is a macro word processing document",
            "word/vbaProject.bin",
        ),
        (
            "hello-world-signed.docx",
            "Hello world",
            "_xmlsignatures/sig1.xml",
        ),
        (
            "CommentRangeStart.docx",
            "This is some text.",
            "word/comments.xml",
        ),
        (
            "highlight-Text Highlighting-val-blue.docx",
            "x",
            "word/document.xml",
        ),
        (
            "Open XML API testing Macro enabled.dotm",
            "Open XML API testing Macro enabled",
            "[Content_Types].xml",
        ),
        (
            "2D Column-O12-Word-Charts.docx",
            "",
            "word/charts/chart3.xml",
        ),
        ("Comment063.dotm", "On the Insert tab", "word/comments.xml"),
    ];
    for (name, text, marker) in cases {
        let bytes = fs::read(root.join(name)).with_context(|| name)?;
        let mut archive = ZipArchive::new(Cursor::new(&bytes))?;
        assert!(archive.by_name(marker)?.size() > 0, "{name}");
        if name.ends_with(".docx") && !name.contains("signed") {
            let mut body = String::new();
            archive
                .by_name("word/document.xml")?
                .read_to_string(&mut body)?;
            assert!(body.contains(STRICT), "{name}");
        }
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join(name);
        fs::write(&file, &bytes)?;
        let (mut storage, doc) = Storage::open(&file, bytes.clone()).with_context(|| name)?;
        if marker.starts_with("word/charts/") {
            use skaf_docs::doc::graphic::GraphicKind;
            use skaf_docs::doc::para::InlineObject;
            // Imported charts use WordCraft's display list. Only charts that
            // match its editable schema have a separate ChartSpec.
            let mut count = 0;
            for p in doc.body.iter().filter_map(|b| b.as_para()) {
                for off in p.object_offsets() {
                    if let Some(InlineObject::Graphic { graphic, .. }) = p.object_at(off) {
                        assert_eq!(graphic.kind, GraphicKind::Chart);
                        assert!(graphic.source.is_some());
                        assert!(!graphic.items.is_empty(), "empty chart {count}");
                        count += 1;
                    }
                }
            }
            assert_eq!(count, 3, "{name}");
        } else {
            assert!(doc.plain_text(StoryRef::Body).contains(text), "{name}");
        }
        assert!(storage.read_only() && !storage.can_overwrite(), "{name}");
        let copy = tmp.path().join(format!("copy-{name}"));
        let mut edit = Session::new(doc);
        edit.run("text.insert", &json!({"text":"attempted edit"}))?;
        assert!(storage.save(&file, &edit.doc, true).is_err(), "{name}");
        assert!(storage.save(&copy, &edit.doc, true).is_err(), "{name}");
        assert!(!copy.exists(), "{name}");
        let (_, doc) = Storage::open(&file, bytes.clone())?;
        storage.save(&copy, &doc, false)?;
        assert_eq!(fs::read(&file)?, bytes, "{name}");
        assert_eq!(fs::read(&copy)?, bytes, "{name}");
        let pdf = storage.pdf_bytes(&doc).with_context(|| name)?;
        assert!(pdf.starts_with(b"%PDF"));
        if marker.starts_with("word/charts/") {
            let rendered = lopdf::Document::load_mem(&pdf)?;
            let pages = rendered.get_pages().into_keys().collect::<Vec<_>>();
            let labels = rendered.extract_text(&pages)?;
            for label in [
                "Series 1",
                "Series 2",
                "Series 3",
                "Category 1",
                "Category 2",
                "Category 3",
                "Category 4",
            ] {
                assert_eq!(labels.matches(label).count(), 3, "{label}");
            }
        }
    }
    Ok(())
}
