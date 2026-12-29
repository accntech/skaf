//! Produce files for the independent Microsoft Word interoperability harness.
//!
//! Run the ignored test with a generated Word fixture in SKAF_WORD_INPUT and a
//! fresh destination directory in SKAF_WORD_OUTPUT.

#![cfg(test)]

use anyhow::{Context, Result};
use serde_json::json;
use skaf_docs::{Session, Storage, doc};
use std::{env, fs, path::PathBuf};

const HEADING: &str = "Interoperability heading";
const UNICODE: &str = "Word fixture 01234: Café — 東京 — العربية";
const APPENDED: &str = "Edited by Skaf — ñ Ω";
const NATIVE_HEADING: &str = "Résumé Ω 42";

fn check_word_fixture(document: &doc::Document) {
    let heading = document.body[0].as_para().expect("heading paragraph");
    assert_eq!(heading.text, HEADING);
    assert!(!heading.runs.is_empty());
    assert!(heading.runs.iter().all(|run| run.props.bold == Some(true)));
    let text = document.plain_text(doc::StoryRef::Body);
    assert!(text.contains(UNICODE));
    let tables = document
        .body
        .iter()
        .filter_map(|block| block.as_table())
        .map(|table| {
            table
                .rows
                .iter()
                .map(|row| row.cells.len())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(tables, vec![vec![2, 2]]);
}

#[test]
#[ignore = "requires a generated Word fixture and a fresh output directory"]
fn generate_word_interop_outputs() -> Result<()> {
    let input = PathBuf::from(env::var_os("SKAF_WORD_INPUT").context("set SKAF_WORD_INPUT")?);
    let output = PathBuf::from(env::var_os("SKAF_WORD_OUTPUT").context("set SKAF_WORD_OUTPUT")?);
    fs::create_dir_all(&output)?;
    let original = fs::read(&input)?;
    let (mut storage, document) = Storage::open(&input, original.clone())?;
    check_word_fixture(&document);
    let original_text = document.plain_text(doc::StoryRef::Body);
    let mut session = Session::new(document);
    let no_args = json!({});

    session.run("caret.docEnd", &no_args)?;
    session.run("text.insert", &json!({"text": "x", "raw": true}))?;
    session.run("text.backspace", &no_args)?;
    assert_eq!(session.doc.plain_text(doc::StoryRef::Body), original_text);
    let rewritten = output.join("word-reserialized.docx");
    storage.save(&rewritten, &session.doc, true)?;
    let rewritten_bytes = fs::read(&rewritten)?;
    assert_ne!(rewritten_bytes, original);
    let (_, rewritten_doc) = Storage::open(&rewritten, rewritten_bytes)?;
    check_word_fixture(&rewritten_doc);
    assert_eq!(rewritten_doc.plain_text(doc::StoryRef::Body), original_text);

    let (mut storage, document) = Storage::open(&input, original.clone())?;
    let mut session = Session::new(document);
    session.run("caret.docEnd", &no_args)?;
    session.run("text.newParagraph", &no_args)?;
    session.run("text.insert", &json!({"text": APPENDED, "raw": true}))?;
    let edited = output.join("word-edited.docx");
    storage.save(&edited, &session.doc, true)?;
    let (_, edited_doc) = Storage::open(&edited, fs::read(&edited)?)?;
    check_word_fixture(&edited_doc);
    let edited_text = edited_doc.plain_text(doc::StoryRef::Body);
    assert!(edited_text.starts_with(&original_text));
    assert_eq!(
        edited_doc
            .body
            .last()
            .and_then(|block| block.as_para())
            .map(|p| p.text.as_str()),
        Some(APPENDED)
    );
    assert_eq!(fs::read(&input)?, original);

    let mut native = Session::new(doc::Document::new());
    native.run("layout.size", &json!({"name": "Letter"}))?;
    native.run("layout.orientation", &json!({"value": "portrait"}))?;
    native.run(
        "layout.margins",
        &json!({"top": 72, "bottom": 72, "left": 72, "right": 72}),
    )?;
    native.run("format.font", &json!({"name": "Arial"}))?;
    native.run("format.size", &json!({"size": 12}))?;
    native.run("text.insert", &json!({"text": NATIVE_HEADING, "raw": true}))?;
    native.run("text.newParagraph", &no_args)?;
    native.run("format.font", &json!({"name": "Arial"}))?;
    native.run("format.size", &json!({"size": 12}))?;
    native.run("text.insert", &json!({"text": "Alpha beta", "raw": true}))?;
    native.run("caret.docEnd", &no_args)?;
    native.run("caret.wordLeft", &json!({"extend": true}))?;
    native.run("text.insert", &json!({"text": "gamma", "raw": true}))?;
    assert_eq!(
        native.doc.plain_text(doc::StoryRef::Body),
        "Résumé Ω 42\nAlpha gamma"
    );
    native.run("edit.undo", &no_args)?;
    assert_eq!(
        native.doc.plain_text(doc::StoryRef::Body),
        "Résumé Ω 42\nAlpha beta"
    );
    native.run("edit.redo", &no_args)?;
    native.run("caret.docStart", &no_args)?;
    native.run("caret.end", &json!({"extend": true}))?;
    native.run("format.bold", &json!({"value": true}))?;

    let mut storage = Storage::default();
    let native_path = output.join("skaf-reference.docx");
    storage.save(&native_path, &native.doc, true)?;
    let (_, reopened) = Storage::open(&native_path, fs::read(&native_path)?)?;
    let paragraphs = reopened
        .body
        .iter()
        .map(|block| block.as_para().expect("reference paragraph"))
        .collect::<Vec<_>>();
    assert_eq!(paragraphs.len(), 2);
    assert_eq!(paragraphs[0].text, NATIVE_HEADING);
    assert_eq!(paragraphs[1].text, "Alpha gamma");
    assert!(
        paragraphs[0]
            .runs
            .iter()
            .all(|run| run.props.bold == Some(true))
    );
    assert!(
        paragraphs[1]
            .runs
            .iter()
            .all(|run| run.props.bold.is_none())
    );
    for run in paragraphs.iter().flat_map(|paragraph| &paragraph.runs) {
        assert_eq!(run.props.font.as_deref(), Some("Arial"));
        assert_eq!(run.props.size, Some(12.0));
    }
    let section = &reopened.last_section;
    assert_eq!((section.page_w, section.page_h), (612.0, 792.0));
    assert_eq!(
        [
            section.margin_top,
            section.margin_bottom,
            section.margin_left,
            section.margin_right
        ],
        [72.0; 4]
    );
    assert!(!section.landscape);
    assert_eq!(Session::new(reopened).layout().pages.len(), 1);
    storage.export_pdf(&output.join("skaf-reference.pdf"), &native.doc)?;
    assert_eq!(storage.path(), Some(native_path.as_path()));
    rich_word_reference(&output)
}

#[test]
#[ignore = "requires the reference DOCX after a further edit in Microsoft Word"]
fn reopen_word_edit() -> Result<()> {
    let path = PathBuf::from(env::var_os("SKAF_WORD_REVERSE").context("set SKAF_WORD_REVERSE")?);
    let (_, doc) = Storage::open(&path, fs::read(&path)?)?;
    let text = doc.plain_text(doc::StoryRef::Body);
    assert_eq!(
        text.trim_end(),
        "Résumé Ω 42\nAlpha gamma\nWord added a paragraph — ä Ω"
    );
    assert!(
        doc.body[0]
            .as_para()
            .unwrap()
            .runs
            .iter()
            .all(|r| r.props.bold == Some(true))
    );
    assert_eq!(Session::new(doc).layout().pages.len(), 1);
    Ok(())
}

fn rich_word_reference(output: &std::path::Path) -> Result<()> {
    let path = output.join("skaf-reference.docx");
    let (_, doc) = Storage::open(&path, fs::read(&path)?)?;
    let mut s = Session::new(doc);
    let none = json!({});
    s.run("caret.docEnd", &none)?;
    s.run("text.newParagraph", &none)?;
    s.run("insert.table", &json!({"rows":2,"cols":2}))?;
    for cell in ["A", "B", "C", "D"] {
        if cell != "A" {
            s.run("text.tab", &none)?;
        }
        s.run("text.insert", &json!({"text":cell}))?;
    }
    s.run("caret.docEnd", &none)?;
    // A single PNG pixel, sized to one inch on the printed page.
    s.run("insert.picture",&json!({"width":72,"alt":"Sample square","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}))?;
    s.run(
        "picture.size",
        &json!({"width":72,"height":72,"lockAspect":false}),
    )?;
    s.run("text.pageBreak", &none)?;
    s.run("text.insert", &json!({"text":"Second"}))?;
    s.run("select.text", &json!({"text":"Alpha"}))?;
    s.run("review.newComment", &json!({"text":"Check"}))?;
    s.run("review.trackChanges", &none)?;
    s.run("select.text", &json!({"text":"gamma"}))?;
    s.run("text.insert", &json!({"text":"delta"}))?;
    Storage::default().save(&output.join("skaf-review.docx"), &s.doc, true)?;
    s.run("review.rejectAll", &none)?;
    assert!(
        s.doc
            .plain_text(doc::StoryRef::Body)
            .contains("Alpha gamma")
    );
    s.run("select.text", &json!({"text":"gamma"}))?;
    s.run("text.insert", &json!({"text":"delta"}))?;
    s.run("review.acceptAll", &none)?;
    assert!(
        s.doc
            .plain_text(doc::StoryRef::Body)
            .contains("Alpha delta")
    );
    let final_path = output.join("skaf-reviewed.docx");
    Storage::default().save(&final_path, &s.doc, true)?;
    let (_, doc) = Storage::open(&final_path, fs::read(&final_path)?)?;
    assert_eq!(doc.comments.len(), 1);
    assert_eq!(Session::new(doc).layout().pages.len(), 2);
    Ok(())
}

#[test]
#[ignore = "requires a Letter reference written independently in Microsoft Word"]
fn read_word_ui_reference() -> Result<()> {
    let input =
        PathBuf::from(env::var_os("SKAF_WORD_UI_REFERENCE").context("set SKAF_WORD_UI_REFERENCE")?);
    let output = PathBuf::from(env::var_os("SKAF_WORD_OUTPUT").context("set SKAF_WORD_OUTPUT")?);
    let original = fs::read(&input)?;
    let (mut storage, doc) = Storage::open(&input, original.clone())?;
    let mut session = Session::new(doc);
    assert_eq!(
        session.doc.plain_text(doc::StoryRef::Body),
        "Résumé Ω 42\nAlpha gamma"
    );
    assert_eq!(session.layout().pages.len(), 1);
    let section = &session.doc.last_section;
    assert_eq!((section.page_w, section.page_h), (612., 792.));
    assert_eq!(
        [
            section.margin_left,
            section.margin_right,
            section.margin_top,
            section.margin_bottom
        ],
        [72.; 4]
    );
    for (index, block) in session.doc.body.iter().enumerate() {
        let p = block.as_para().context("expected a paragraph")?;
        assert!(!p.runs.is_empty());
        for r in &p.runs {
            assert_eq!(r.props.font.as_deref(), Some("Arial"));
            assert_eq!(r.props.bold.unwrap_or(false), index == 0);
        }
    }
    fs::create_dir_all(&output)?;
    storage.export_pdf(&output.join("word-ui-import.pdf"), &session.doc)?;
    session.run("caret.docEnd", &json!({}))?;
    session.run("text.insert", &json!({"text":" revised"}))?;
    let edited = output.join("word-ui-edit.docx");
    storage.save(&edited, &session.doc, true)?;
    let (_, doc) = Storage::open(&edited, fs::read(&edited)?)?;
    assert_eq!(
        doc.plain_text(doc::StoryRef::Body),
        "Résumé Ω 42\nAlpha gamma revised"
    );
    assert_eq!(fs::read(input)?, original);
    Ok(())
}

#[test]
#[ignore = "requires the Letter reference saved by Word as a binary DOT"]
fn read_word_ui_template() -> Result<()> {
    let input = PathBuf::from(env::var_os("SKAF_WORD_DOT").context("set SKAF_WORD_DOT")?);
    let original = fs::read(&input)?;
    let (mut storage, doc) = Storage::open(&input, original.clone())?;
    let mut s = Session::new(doc);
    assert_eq!(
        s.doc.plain_text(doc::StoryRef::Body).trim_end(),
        "Résumé Ω 42\nAlpha gamma"
    );
    assert!(!storage.can_overwrite());
    let dir = tempfile::tempdir()?;
    let copy = dir.path().join("copy.dot");
    storage.save(&copy, &s.doc, false)?;
    assert_eq!(fs::read(&copy)?, original);
    s.run("caret.docEnd", &json!({}))?;
    s.run("text.insert", &json!({"text":" revised"}))?;
    assert!(storage.save(&copy, &s.doc, true).is_err());
    let target = dir.path().join("edited.docx");
    storage.save(&target, &s.doc, true)?;
    let (_, doc) = Storage::open(&target, fs::read(&target)?)?;
    assert!(doc.plain_text(doc::StoryRef::Body).contains("revised"));
    storage.export_pdf(&dir.path().join("result.pdf"), &doc)?;
    assert_eq!(fs::read(&input)?, original);
    Ok(())
}

#[test]
#[ignore = "requires the Word UI reference with enforced read-only protection"]
fn read_word_ui_protected_copy() -> Result<()> {
    let input =
        PathBuf::from(env::var_os("SKAF_WORD_PROTECTED").context("set SKAF_WORD_PROTECTED")?);
    let original = fs::read(&input)?;
    let (mut storage, doc) = Storage::open(&input, original.clone())?;
    assert!(storage.read_only());
    assert!(!storage.can_overwrite());
    assert!(storage.pdf_bytes(&doc).is_err());
    let folder = tempfile::tempdir()?;
    let copy = folder.path().join("protected.docx");
    assert!(storage.save(&copy, &doc, true).is_err());
    storage.save(&copy, &doc, false)?;
    assert_eq!(fs::read(&copy)?, original);
    assert_eq!(fs::read(&input)?, original);
    Ok(())
}

#[test]
#[ignore = "requires the rich DOCX after resizing the image in Microsoft Word"]
fn preserve_word_picture_resize_after_further_edit() -> Result<()> {
    use std::io::Read;
    let path =
        PathBuf::from(env::var_os("SKAF_WORD_RICH_EDIT").context("set SKAF_WORD_RICH_EDIT")?);
    let original = fs::read(&path)?;
    let (mut storage, doc) = Storage::open(&path, original.clone())?;
    let mut session = Session::new(doc);
    assert_eq!(session.layout().pages.len(), 2);
    assert_eq!(session.doc.comments.len(), 1);
    session.run("caret.docEnd", &json!({}))?;
    session.run("text.insert", &json!({"text":" revised"}))?;
    let dir = tempfile::tempdir()?;
    let copy = dir.path().join("edited.docx");
    storage.save(&copy, &session.doc, true)?;
    for file in [&path, &copy] {
        let mut package = zip::ZipArchive::new(fs::File::open(file)?)?;
        let mut xml = String::new();
        package
            .by_name("word/document.xml")?
            .read_to_string(&mut xml)?;
        let extent = xml
            .split_once("<wp:extent ")
            .context("missing drawing dimensions")?
            .1
            .split('>')
            .next()
            .unwrap_or("");
        assert!(
            extent.contains("cx=\"1080000\"") && extent.contains("cy=\"914400\""),
            "{extent}"
        );
    }
    let (_, doc) = Storage::open(&copy, fs::read(&copy)?)?;
    assert_eq!(doc.comments.len(), 1);
    assert!(
        doc.plain_text(doc::StoryRef::Body)
            .contains("Second revised")
    );
    assert_eq!(fs::read(path)?, original);
    Ok(())
}
