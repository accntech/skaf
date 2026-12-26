//! Supplemental input tests for legacy code pages, rich paste, and imported numbering.

use crate::Session;
use serde_json::{Value, json};
use skaf_docs_model::{Document, ListKind, Paragraph, Path, Pos, StoryRef, Style, props::NumRef};
use std::sync::Arc;

fn new_editor() -> Session {
    Session::new(Document::new())
}

fn command(editor: &mut Session, name: &str, params: Value) -> Value {
    editor.run(name, &params).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn invoke(editor: &mut Session, name: &str) -> Value {
    command(editor, name, json!({}))
}

fn keys(editor: &mut Session, input: &str) {
    for key in input.chars() {
        match key {
            '\n' => invoke(editor, "text.newParagraph"),
            '\t' => invoke(editor, "text.tab"),
            '\u{8}' => invoke(editor, "text.backspace"),
            c => command(editor, "text.insert", json!({"text": c.to_string()})),
        };
    }
}

fn type_document(input: &str) -> Session {
    let mut editor = new_editor();
    keys(&mut editor, input);
    editor
}

fn paragraphs(editor: &Session) -> impl Iterator<Item = &Paragraph> {
    editor.doc.body.iter().filter_map(|block| block.as_para())
}

fn body(editor: &Session) -> String {
    editor.doc.plain_text(StoryRef::Body)
}

fn point(editor: &mut Session, block: usize, off: usize) {
    command(editor, "caret.set", json!({"pos": {"block": block, "off": off}}));
}

fn undo(editor: &mut Session) {
    invoke(editor, "edit.undo");
}

fn redo(editor: &mut Session) {
    invoke(editor, "edit.redo");
}

fn raw(editor: &mut Session, value: &str) {
    command(editor, "text.insert", json!({"text":value,"raw":true}));
}

fn track(editor: &mut Session) {
    command(editor, "review.trackChanges", json!({"value":true}));
}

fn formatting(editor: &Session) -> Vec<(String, skaf_docs_model::props::ParaProps)> {
    paragraphs(editor).map(|p| (p.text.clone(), p.props.clone())).collect()
}

#[test]
fn alt_codes_respect_byte_tables_decimal_unicode_and_invalid_inputs() {
    use crate::cmd::text::oem_code_page;
    use skaf_docs_model::encoding::{alt_code_char, windows_code_pages};
    for (code, expected) in [
        ("0233", 'é'),
        ("0128", '€'),
        ("0150", '–'),
        ("065", 'A'),
        ("0032", ' '),
        ("0255", 'ÿ'),
        ("233", 'Θ'),
        ("130", 'é'),
        ("155", '¢'),
        ("65", 'A'),
        ("1", '☺'),
        ("7", '•'),
        ("127", '⌂'),
        ("176", '░'),
        ("8364", '€'),
        ("09733", '★'),
        ("128512", '😀'),
        ("0185", '¹'),
    ] {
        assert_eq!(alt_code_char(code, 1252, 437), Some(expected), "{code}");
    }
    for (code, ansi, oem, expected) in [
        ("233", 1252, 850, 'Ú'),
        ("130", 1252, 850, 'é'),
        ("155", 1252, 850, 'ø'),
        ("0185", 1250, 852, 'ą'),
        ("165", 1250, 852, 'ą'),
        ("0207", 1251, 866, 'П'),
        ("143", 1251, 866, 'П'),
        ("0193", 1253, 737, 'Α'),
        ("128", 1253, 737, 'Α'),
        ("0253", 1254, 857, 'ı'),
        ("141", 1254, 857, 'ı'),
        ("8364", 1251, 866, '€'),
    ] {
        assert_eq!(alt_code_char(code, ansi, oem), Some(expected));
    }
    for code in ["", "0", "000", "0009", "0013", "0127", "0129", "x1", "-5", "55296", "1114112", "99999999999999999999", "4294967361"] {
        assert_eq!(alt_code_char(code, 1252, 437), None, "{code:?}");
    }
    assert_eq!(alt_code_char("213", 1254, 857), None);
    assert_eq!(alt_code_char("0219", 874, 437), None);
    for (locale, expected) in
        [(None, 437), (Some("en-US"), 437), (Some("en_GB.UTF-8"), 850), (Some("fr-FR"), 850), (Some("de"), 850), (Some("ru-RU"), 437)]
    {
        assert_eq!(oem_code_page(locale), expected);
    }
    for (locale, pages) in [
        (None, (1252, 437)),
        (Some("en-US"), (1252, 437)),
        (Some("de-DE"), (1252, 850)),
        (Some("pl-PL"), (1250, 852)),
        (Some("sr-Latn-RS"), (1250, 852)),
        (Some("ru_RU.UTF-8"), (1251, 866)),
        (Some("el-GR"), (1253, 737)),
        (Some("tr-TR"), (1254, 857)),
        (Some("ja-JP"), (1252, 437)),
    ] {
        assert_eq!(windows_code_pages(locale), pages);
    }
}

#[test]
fn rich_paste_retains_imported_character_formatting_and_is_undoable() {
    let html = "<h2>Schedule</h2><h2>Milestones</h2>";
    let imported = skaf_docs_formats::html::import(html).unwrap();
    let first = imported.body[0].as_para().unwrap();
    let inherited = imported.styles.resolve_char(first.props.style.as_deref(), first.props_of_char(0));
    for (action, parameters) in [("edit.paste", json!({"html":html})), ("edit.pasteSpecial", json!({"as":"html","html":html}))] {
        for lead in ["", "Draft: "] {
            let mut editor = new_editor();
            command(&mut editor, "para.style", json!({"style":"Normal"}));
            if !lead.is_empty() {
                raw(&mut editor, lead);
            }
            let before = editor.doc.clone();
            command(&mut editor, action, parameters.clone());
            let check = |editor: &Session| {
                assert_eq!(body(editor), format!("{lead}Schedule\nMilestones"));
                assert_eq!(paragraphs(editor).count(), 2);
                for p in paragraphs(editor) {
                    let props = editor.doc.styles.resolve_char(p.props.style.as_deref(), p.props_of_char(0));
                    assert_eq!((props.size, props.bold), (inherited.size, inherited.bold));
                }
            };
            check(&editor);
            undo(&mut editor);
            assert_eq!(editor.doc, before);
            redo(&mut editor);
            check(&editor);
        }
    }
}

#[test]
fn an_imported_style_numbered_list_outdents_cancel_and_undo() {
    let mut draft = Document::from_text("Pear\nApple\nFig\nMelon\n");
    let list = Arc::make_mut(&mut draft.numbering).add_list(ListKind::Numbered);
    for (id, depth) in [("Fruits", 0), ("Varieties", 1)] {
        let mut style = Style { id: id.into(), name: id.into(), based_on: Some("Normal".into()), ..Style::default() };
        style.para.numbering = Some(NumRef::new(list, depth));
        Arc::make_mut(&mut draft.styles).styles.push(style);
    }
    for (index, id) in ["Fruits", "Fruits", "Varieties", "Varieties", "Varieties"].into_iter().enumerate() {
        draft.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.style = Some(id.into());
    }
    let bytes = skaf_docs_docx::write(&draft).unwrap();
    let loaded = crate::io::open_bytes("styled.docx", &bytes).unwrap();
    let mut editor = Session::new(loaded);
    assert!(paragraphs(&editor).all(|p| p.props.numbering.is_none()));
    let levels = |editor: &Session| {
        paragraphs(editor).map(|p| editor.doc.styles.resolve_para(&p.props).numbering.filter(|n| n.num() != 0).map(|n| n.level())).collect::<Vec<_>>()
    };
    let before = [Some(0), Some(0), Some(1), Some(1), Some(1)];
    assert_eq!(levels(&editor), before);
    point(&mut editor, 4, 0);
    keys(&mut editor, "\n");
    assert_eq!(levels(&editor), [Some(0), Some(0), Some(1), Some(1), Some(0)]);
    assert_eq!(editor.sel.drag.end, Pos::body(4, 0));
    keys(&mut editor, "\n");
    assert_eq!(levels(&editor), [Some(0), Some(0), Some(1), Some(1), None]);
    undo(&mut editor);
    undo(&mut editor);
    assert_eq!(levels(&editor), before);
}

#[test]
fn rejecting_a_tracked_rich_paste_restores_the_original_paragraph_styles() {
    let mut editor = new_editor();
    command(&mut editor, "para.style", json!({"style": "Normal"}));
    raw(&mut editor, "Draft: ");
    let original = formatting(&editor);
    track(&mut editor);
    let html = "<h2>Schedule</h2><h2>Milestones</h2>";
    command(&mut editor, "edit.paste", json!({"html": html}));
    assert_eq!(body(&editor), "Draft: Schedule\nMilestones");
    assert!(paragraphs(&editor).any(|p| p.props != original[0].1));
    invoke(&mut editor, "review.rejectAll");
    assert_eq!(formatting(&editor), original);
    assert!(editor.doc.revisions.is_empty());
}

#[test]
fn repeated_select_all_from_a_table_is_stable_and_deletes_the_whole_document() {
    for (before, after) in [("", ""), ("Report\n", "End of report")] {
        for action in ["text.delete", "text.backspace"] {
            let mut editor = type_document(before);
            command(&mut editor, "insert.table", json!({"rows": 2, "cols": 2}));
            let in_cell = editor.sel.drag.end.clone();
            keys(&mut editor, "Quarterly");
            invoke(&mut editor, "caret.docEnd");
            keys(&mut editor, after);
            command(&mut editor, "caret.set", json!({"pos": in_cell}));
            assert_eq!(editor.doc.body.iter().filter(|block| block.as_table().is_some()).count(), 1);
            let mut settled = false;
            for _ in 0..6 {
                let previous = editor.sel.clone();
                invoke(&mut editor, "select.all");
                if editor.sel == previous {
                    settled = true;
                    break;
                }
            }
            assert!(settled, "{action}");
            invoke(&mut editor, action);
            assert!(editor.doc.body.iter().all(|block| block.as_para().is_some()));
            assert!(body(&editor).is_empty());
        }
    }
}
