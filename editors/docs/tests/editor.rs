use anyhow::Result;
use serde_json::json;
use skaf_docs::{
    Session, Storage,
    doc::{Document, StoryRef},
};
use std::fs;

#[test]
fn edit_save_overwrite_and_reopen_word_file() -> Result<()> {
    let mut session = Session::new(Document::new());
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("Letter.docx");
    let mut storage = Storage::default();
    session.run("text.insert", &json!({"text":"Résumé Ω 42"}))?;
    session.run("select.all", &json!({}))?;
    session.run("format.bold", &json!({}))?;
    storage.save(&path, &session.doc, true)?;
    assert!(storage.can_overwrite());
    session.run("caret.docEnd", &json!({}))?;
    session.run("text.newParagraph", &json!({}))?;
    session.run("text.insert", &json!({"text":"Alpha beta"}))?;
    storage.save(&path, &session.doc, true)?;
    let original = fs::read(&path)?;
    let (mut reopened, doc) = Storage::open(&path, original.clone())?;
    assert_eq!(doc.plain_text(StoryRef::Body), "Résumé Ω 42\nAlpha beta");
    assert!(
        doc.body[0].as_para().unwrap().runs[0]
            .props
            .bold
            .unwrap_or(false)
    );
    reopened.save(&path, &doc, false)?;
    assert_eq!(fs::read(&path)?, original);
    Ok(())
}

#[test]
fn pages_review_and_history_survive_word_serialization() -> Result<()> {
    let mut s = Session::new(Document::new());
    let none = json!({});
    s.run("text.insert", &json!({"text":"Alpha gamma"}))?;
    s.run("select.text", &json!({"text":"Alpha"}))?;
    s.run("review.newComment", &json!({"text":"Check"}))?;
    s.run("caret.docEnd", &none)?;
    s.run("insert.pageBreak", &none)?;
    s.run("text.insert", &json!({"text":"Second"}))?;
    assert_eq!(s.layout().pages.len(), 2);
    s.run("review.trackChanges", &none)?;
    s.run("select.text", &json!({"text":"gamma"}))?;
    s.run("text.insert", &json!({"text":"delta"}))?;
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("Review.docx");
    Storage::default().save(&path, &s.doc, true)?;
    let (_, doc) = Storage::open(&path, fs::read(&path)?)?;
    assert_eq!(doc.comments.len(), 1);
    assert!(doc.settings.track_changes);
    let mut reopened = Session::new(doc);
    reopened.run("review.rejectAll", &none)?;
    assert!(
        reopened
            .doc
            .plain_text(StoryRef::Body)
            .contains("Alpha gamma")
    );
    reopened.run("edit.undo", &none)?;
    reopened.run("review.acceptAll", &none)?;
    assert!(
        reopened
            .doc
            .plain_text(StoryRef::Body)
            .contains("Alpha delta")
    );
    assert_eq!(reopened.layout().pages.len(), 2);
    Ok(())
}

#[test]
fn templates_and_imports_keep_the_original_and_save_an_editable_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut source = Session::new(Document::new());
    source.run("text.insert", &json!({"text": "Imported paragraph"}))?;
    for ext in ["dotx", "dotm", "docm", "rtf", "odt", "ott"] {
        let filename = format!("source.{ext}");
        let original =
            wordcraft_engine::io::save_bytes(&filename, &source.doc).map_err(anyhow::Error::msg)?;
        check_import(dir.path(), ext, original)?;
    }
    Ok(())
}

fn check_import(dir: &std::path::Path, ext: &str, original: Vec<u8>) -> Result<()> {
    let path = dir.join(format!("source.{ext}"));
    fs::write(&path, &original)?;
    let (mut storage, doc) = Storage::open(&path, original.clone())?;
    assert!(
        doc.plain_text(StoryRef::Body)
            .contains("Imported paragraph"),
        "{ext}"
    );
    let mut copy = dir.join(format!("unchanged.{ext}"));
    let (mut other, _) = Storage::open(&path, original.clone())?;
    other.save(&copy, &doc, false)?;
    assert_eq!(fs::read(&copy)?, original);
    copy = dir.join(format!("edited-{ext}.docx"));
    if matches!(ext, "docm" | "dotm") {
        assert!(storage.read_only());
        assert!(storage.save(&copy, &doc, true).is_err());
    } else {
        let mut session = Session::new(doc);
        session.run("caret.docEnd", &json!({}))?;
        session.run("text.insert", &json!({"text": " updated"}))?;
        if ext != "dotx" {
            assert!(storage.save(&path, &session.doc, true).is_err());
        }
        storage.save(&copy, &session.doc, true)?;
        let (_, reopened) = Storage::open(&copy, fs::read(&copy)?)?;
        assert!(reopened.plain_text(StoryRef::Body).contains("updated"));
        let pdf = copy.with_extension("pdf");
        storage.export_pdf(&pdf, &reopened)?;
        assert!(fs::read(pdf)?.starts_with(b"%PDF"));
    }
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn import_binary_word_document_from_textutil() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fixture.txt");
    fs::write(&path, "Imported paragraph")?;
    let output = std::process::Command::new("/usr/bin/textutil")
        .args(["-convert", "doc", "-stdout"])
        .arg(path)
        .output()?;
    assert!(output.status.success());
    assert!(output.stdout.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]));
    check_import(dir.path(), "doc", output.stdout)
}
