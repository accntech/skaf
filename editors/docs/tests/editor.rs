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

#[test]
fn underline_patterns_remain_distinct_after_docx_round_trip_and_pdf_export() -> Result<()> {
    use skaf_docs::doc::props::Underline;
    use skaf_docs::layout::display::{Draw, page_display};
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("Underlines.docx");
    let mut s = Session::new(Document::new());
    let styles = [
        Underline::Single,
        Underline::Double,
        Underline::Thick,
        Underline::Dotted,
        Underline::Dash,
        Underline::DotDash,
        Underline::DotDotDash,
        Underline::Wave,
    ];
    s.run(
        "text.insert",
        &json!({"text":"Alpha Bravo Charlie Delta Echo Foxtrot Golf Hotel"}),
    )?;
    for (word, style) in s
        .doc
        .plain_text(StoryRef::Body)
        .split_whitespace()
        .zip(styles)
    {
        s.run("select.text", &json!({"text":word}))?;
        s.run("format.underline", &json!({"style":style.ooxml()}))?;
    }
    Storage::default().save(&path, &s.doc, true)?;
    let (storage, doc) = Storage::open(&path, fs::read(&path)?)?;
    let actual: Vec<_> = doc.body[0]
        .as_para()
        .unwrap()
        .runs
        .iter()
        .filter_map(|r| r.props.underline)
        .collect();
    assert_eq!(actual, styles);
    let mut s = Session::new(doc);
    let layout = s.layout();
    let items = page_display(&s.doc, &layout.pages[0], &Default::default());
    let patterns: Vec<_> = items
        .iter()
        .filter_map(|draw| match draw {
            Draw::Line { stroke, .. } => stroke.dashes().map(<[f32]>::len),
            _ => None,
        })
        .collect();
    assert_eq!(patterns, [2, 2, 4, 6]);
    let pdf = lopdf::Document::load_mem(&storage.pdf_bytes(&s.doc)?)?;
    let stream = pdf.get_page_content(pdf.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&stream)?.operations;
    for count in [4, 6] {
        assert!(
            ops.iter().any(|op| op.operator == "d"
                && op.operands[0].as_array().is_ok_and(|a| a.len() == count))
        );
    }
    Ok(())
}

#[test]
fn typing_reuses_unchanged_pages_and_matches_full_pagination() -> Result<()> {
    use skaf_docs::{Selection, doc::Pos};
    use std::sync::Arc;

    let mut session =
        skaf_docs::editor_session(Document::from_text(&"A short line of text.\n".repeat(130)));
    let focus = Pos::body(53, 2);
    session.set_selection(Selection {
        anchor: focus.clone(),
        focus,
    });
    for text in ["warm ".to_owned(), "long words ".repeat(100)] {
        let initial = Arc::as_ptr(&session.layout());
        session.run("text.insert", &json!({"text": text, "paragraphs": false}))?;
        let actual = session.layout();
        if text == "warm " {
            assert_eq!(initial, Arc::as_ptr(&actual));
        }
        session.relayout();
        let full = session.layout();
        assert_eq!(actual.index, full.index);
        assert_eq!(actual.pages.len(), full.pages.len());
        for (page, expected) in actual.pages.iter().zip(&full.pages) {
            assert_eq!(format!("{page:?}"), format!("{expected:?}"));
        }
    }
    Ok(())
}
