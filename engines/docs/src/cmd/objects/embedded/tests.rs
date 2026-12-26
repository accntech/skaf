use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use skaf_docs_model::{
    Document, Paragraph, Pos,
    graphic::{Embedded, EmbeddedRef},
    para::OBJ,
    para_block,
};

use super::*;
use crate::Selection;

const NAME: &str = "budget.xlsx";
const PART: &str = "word/embeddings/budget.xlsx";
const WORKBOOK: &[u8] = b"PK\x03\x04 embedded bytes";
const ORIGINAL: &[u8] = b"contents of the other open document";
const XML: &str = r#"<w:object xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><v:shape><v:imagedata/></v:shape><o:OLEObject Type="Embed" ProgID="Excel.Sheet.12" DrawAspect="Content" r:id="rId1"/></w:object>"#;

fn relationship(kind: &str, target: &str, external: bool) -> EmbeddedRef {
    EmbeddedRef::new("rId1".into(), format!("{OOXML}/{kind}"), target.into(), external)
}

fn with_preview(document_xml: &str, refs: Vec<EmbeddedRef>) -> Document {
    let mut doc = Document::new();
    doc.media.insert("preview.png".into(), Arc::new(crate::tests::tiny_png()));
    doc.passthrough.insert(PART.into(), Arc::new(WORKBOOK.to_vec()));
    let mut para = Paragraph::new();
    para.push_object(
        InlineObject::Image {
            media: "preview.png".into(),
            w: 72.,
            h: 36.,
            alt: String::new(),
            float: Default::default(),
            crop: [0.; 4],
            fx: Default::default(),
            ole: Some(Arc::new(Embedded::new(document_xml.into(), refs))),
        },
        &Default::default(),
    );
    doc.body = vec![para_block(para)];
    doc
}

fn workbook() -> Document {
    with_preview(XML, vec![relationship("package", PART, false)])
}

fn select_preview(editor: &mut Session) {
    editor.sel = Selection::new(Pos::body(0, 0), Pos::body(0, OBJ.len_utf8()));
}

fn edit(document: Document) -> Session {
    let mut editor = Session::new(document);
    select_preview(&mut editor);
    editor
}

fn save_to(editor: &mut Session, path: &Path) -> CmdResult {
    editor.run("object.saveEmbedded", &json!({ "path": path }))
}

fn refuses(editor: &mut Session, path: &Path, reason: &str) {
    assert!(editor.why_disabled("object.saveEmbedded").unwrap_or_default().contains(reason));
    let error = save_to(editor, path).unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
    assert!(!path.exists());
}

#[test]
fn copy_writes_the_selected_workbook_and_leaves_the_editor_clean() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    let mut editor = edit(workbook());
    assert_eq!(editor.why_disabled("object.saveEmbedded"), None);
    let handle = embedded_file(&editor).unwrap();
    assert!(Arc::ptr_eq(&handle.bytes, &editor.doc.passthrough[PART]));
    assert_eq!(handle.part, PART);
    let result = save_to(&mut editor, &path).unwrap();
    assert_eq!(result, json!({"saved": true, "path": path, "part": PART, "name": NAME, "bytes": WORKBOOK.len()}));
    assert_eq!(fs::read(&path).unwrap(), WORKBOOK);
    assert!(!editor.dirty);
}

#[test]
fn missing_destination_opens_a_dialog_for_the_current_package() {
    let mut editor = edit(workbook());
    let result = editor.run("object.saveEmbedded", &json!({})).unwrap();
    assert_eq!(result, json!({"saved": false, "name": NAME}));
    assert_eq!(editor.ui_requests.last().unwrap(), &json!({"open": "saveEmbedded", "part": PART, "name": NAME}));
}

#[test]
fn imported_docx_package_stays_available_after_opening() {
    let data = skaf_docs_docx::write(&workbook()).unwrap();
    let editor = edit(skaf_docs_docx::read(&data).unwrap());
    let attachment = embedded_file(&editor).unwrap();
    assert_eq!(attachment.bytes.as_slice(), WORKBOOK);
    assert!(Arc::ptr_eq(&attachment.bytes, &editor.doc.passthrough[&attachment.part]));
}

#[test]
fn only_internal_package_relationships_offer_a_file_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unused.xlsx");
    let odf_marker = format!("{} mime=\"x\" ole=\"false\"/>", Embedded::ODF_OBJECT);
    for (document, expected) in [
        (with_preview(XML, vec![relationship("oleObject", PART, false)]), "older format"),
        (with_preview(XML, vec![relationship("oleObject", "file:///C:/Budget.xlsx", true)]), "linked"),
        (with_preview(&odf_marker, vec![relationship("package", PART, false)]), "OpenDocument"),
        (with_preview(XML, vec![relationship("package", PART, true)]), "no embedded file"),
        (with_preview(XML, vec![relationship("package", "word/embeddings/missing.xlsx", false)]), "no embedded file"),
    ] {
        refuses(&mut edit(document), &path, expected);
    }

    let mut document = workbook();
    document.objects_mut(&|o| matches!(o, InlineObject::Image { .. }), &mut |o| {
        if let InlineObject::Image { ole, .. } = o {
            *ole = None;
        }
    });
    refuses(&mut edit(document), &path, "select an embedded object");
}

#[test]
fn suggested_names_cannot_supply_paths_or_windows_device_aliases() {
    for (target, expected) in [
        ("word/embeddings/预算.xlsx", "预算.xlsx"),
        (r"word\embeddings\..\..\report.xlsx", "report.xlsx"),
        ("word/embeddings/..", "attachment.bin"),
        ("word/embeddings/price\u{202e}xcod.exe", "attachment.bin"),
        ("word/nul:fork", "attachment.bin"),
        ("word/PRN.xlsx", "attachment.bin"),
        ("word/COM¹.xlsx", "attachment.bin"),
        ("word/COM11.xlsx", "COM11.xlsx"),
        ("word/report.xlsx. ", "attachment.bin"),
    ] {
        assert_eq!(suggested_filename(target), expected);
    }
}

fn with_other_document(open: &Path) -> Session {
    fs::write(open, ORIGINAL).unwrap();
    let mut editor = Session::new(Document::new());
    editor.path = Some(open.into());
    editor.add_document(workbook());
    select_preview(&mut editor);
    editor
}

fn existing_aliases(path: &Path) -> Vec<PathBuf> {
    let parent = path.parent().unwrap();
    let base = path.file_name().unwrap();
    let nested = parent.join("nested");
    fs::create_dir(&nested).unwrap();
    let hard = parent.join("hard.docx");
    fs::hard_link(path, &hard).unwrap();
    let mut aliases = vec![path.to_path_buf(), parent.join(".").join(base), nested.join("..").join(base), hard];
    #[cfg(unix)]
    {
        let symbolic = parent.join("symbolic.docx");
        std::os::unix::fs::symlink(path, &symbolic).unwrap();
        aliases.push(symbolic);
    }
    let case_variant = parent.join(base.to_string_lossy().to_uppercase());
    if case_variant.exists() {
        aliases.push(case_variant);
    }
    aliases
}

fn expect_protection(editor: &mut Session, alias: &Path) {
    let error = save_to(editor, alias).unwrap_err().to_string();
    assert!(error.contains("open document"), "{}: {error}", alias.display());
}

#[test]
fn copying_cannot_overwrite_an_open_document_through_an_alias() {
    let dir = tempfile::tempdir().unwrap();
    let open = dir.path().join("Other.docx");
    let mut editor = with_other_document(&open);
    for alias in existing_aliases(&open) {
        expect_protection(&mut editor, &alias);
        assert_eq!(fs::read(alias).unwrap(), ORIGINAL);
    }
    let path = dir.path().join(NAME);
    save_to(&mut editor, &path).unwrap();
    assert_eq!(fs::read(path).unwrap(), WORKBOOK);
}

#[test]
fn confinement_keeps_other_open_documents_protected_from_writes() {
    use crate::file_access::{AutomationRoots, confine};

    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    let output = dir.path().join("output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    let open = output.join("Other.docx");
    let mut editor = with_other_document(&open);
    let aliases = existing_aliases(&open);
    let copy = output.join(NAME);
    let roots = AutomationRoots::new(Some(&input), Some(&output)).unwrap().unwrap();
    confine(Some(&roots), || {
        for alias in aliases {
            expect_protection(&mut editor, &alias);
        }
        save_to(&mut editor, &copy).unwrap();
    });
    assert_eq!(fs::read(open).unwrap(), ORIGINAL);
    assert_eq!(fs::read(copy).unwrap(), WORKBOOK);
}

#[test]
fn a_removed_open_document_still_reserves_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let open = dir.path().join("Other.docx");
    let mut editor = with_other_document(&open);
    let nested = dir.path().join("nested");
    fs::create_dir(&nested).unwrap();
    fs::remove_file(&open).unwrap();
    let mut paths = vec![open.clone(), nested.join("..").join("Other.docx"), dir.path().join("OTHER.DOCX")];
    #[cfg(unix)]
    {
        let shortcut = dir.path().join("shortcut");
        std::os::unix::fs::symlink(dir.path(), &shortcut).unwrap();
        let linked_file = dir.path().join("linked.docx");
        std::os::unix::fs::symlink(&open, &linked_file).unwrap();
        paths.extend([shortcut.join("Other.docx"), linked_file]);
    }
    for path in paths {
        expect_protection(&mut editor, &path);
        assert!(!open.exists());
    }
    for copy in [nested.join("Other.docx"), dir.path().join(NAME)] {
        save_to(&mut editor, &copy).unwrap();
        assert_eq!(fs::read(copy).unwrap(), WORKBOOK);
    }
}

#[cfg(unix)]
#[test]
fn an_open_symlink_reserves_the_file_it_named_after_removal() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("Other.docx");
    let shortcut = dir.path().join("shortcut.docx");
    std::os::unix::fs::symlink(&original, &shortcut).unwrap();
    let mut editor = with_other_document(&shortcut);
    fs::remove_file(&original).unwrap();
    expect_protection(&mut editor, &original);
    assert!(!original.exists());
}
