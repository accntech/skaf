use super::*;
use skaf_docs_model::Document;

fn editor(source: &str) -> Session {
    Session::new(Document::from_text(source))
}
fn click(edit: &mut Session, cmd: &str) -> serde_json::Value {
    run(edit, cmd, json!({}))
}
fn at(edit: &mut Session, row: usize, byte: usize) {
    edit.sel = crate::Selection::caret(Pos::body(row, byte));
}
fn track(edit: &mut Session) {
    run(edit, "review.trackChanges", json!({"value":true}));
}
fn hide(edit: &mut Session) {
    run(edit, "review.markup", json!({"value":"noMarkup"}));
}
fn remove(edit: &mut Session, word: &str) {
    run(edit, "select.text", json!({"text":word}));
    click(edit, "text.delete");
}
fn walk(edit: &mut Session, command: &str, offsets: &[(usize, usize)]) {
    for &(row, off) in offsets {
        click(edit, command);
        assert_eq!(edit.sel.drag.end, Pos::body(row, off), "{command}");
    }
}
fn extended(edit: &mut Session, from: usize, through: usize, cmd: &str) {
    at(edit, 0, from);
    run(edit, cmd, json!({"extend":true}));
    assert_eq!(edit.sel.drag.start, Pos::body(0, from));
    assert_eq!(edit.sel.drag.end, Pos::body(0, through));
}

#[test]
fn markup_view_and_show_markup_switch_the_layout_without_removing_a_revision() {
    let mut edit = editor("About the subject");
    track(&mut edit);
    remove(&mut edit, "About");
    let gap = |edit: &mut Session| {
        let l = edit.layout();
        l.caret(&Pos::body(0, 5)).unwrap().x - l.caret(&Pos::body(0, 0)).unwrap().x
    };
    assert!(gap(&mut edit) > 5.);
    hide(&mut edit);
    assert!(gap(&mut edit).abs() < 0.01);
    for show in [true, false] {
        run(&mut edit, "review.showMarkup", json!({"value":show}));
        let measured = gap(&mut edit);
        assert!(if show { measured > 5. } else { measured.abs() < 0.01 });
    }
    assert_eq!(text(&edit), "About the subject");
}

#[test]
fn horizontal_movement_uses_visible_runs_but_preserves_raw_utf8_offsets() {
    let mut edit = editor("Aø🐚XYZλT");
    let mid = "Aø".len();
    let end = "Aø🐚".len();
    let distant = "Aø🐚XYZ".len();
    edit.doc.format_range(&Pos::body(0, 1), &Pos::body(0, mid), &|props| props.bold = Some(true)).unwrap();
    track(&mut edit);
    remove(&mut edit, "ø🐚");
    remove(&mut edit, "λ");
    assert_eq!(edit.doc.body[0].as_para().unwrap().deleted_ranges(), [1..mid, mid..end, distant..distant + 2]);
    at(&mut edit, 0, 1);
    walk(&mut edit, "caret.right", &[(0, mid)]);
    hide(&mut edit);
    extended(&mut edit, 1, end + 1, "caret.right");
    at(&mut edit, 0, end);
    walk(&mut edit, "caret.left", &[(0, 0)]);
    assert!(edit.sel.is_collapsed());
    at(&mut edit, 0, end + 1);
    walk(&mut edit, "caret.right", &[(0, end + 2)]);
    at(&mut edit, 0, distant + 2);
    walk(&mut edit, "caret.left", &[(0, end + 2)]);
}

#[test]
fn word_navigation_traverses_hidden_runs_and_deleted_paragraph_boundaries() {
    let mut edit = editor("elm fir birch");
    edit.doc.format_range(&Pos::body(0, 4), &Pos::body(0, 6), &|props| props.bold = Some(true)).unwrap();
    track(&mut edit);
    remove(&mut edit, "fir ");
    at(&mut edit, 0, 0);
    walk(&mut edit, "caret.wordRight", &[(0, 4)]);
    hide(&mut edit);
    extended(&mut edit, 0, 8, "caret.wordRight");
    at(&mut edit, 0, 4);
    walk(&mut edit, "caret.wordRight", &[(0, 13)]);
    at(&mut edit, 0, 13);
    walk(&mut edit, "caret.wordLeft", &[(0, 8), (0, 0)]);
    at(&mut edit, 0, 4);
    walk(&mut edit, "caret.wordLeft", &[(0, 0)]);

    let mut edit = editor("rain coat hung");
    track(&mut edit);
    remove(&mut edit, " ");
    hide(&mut edit);
    at(&mut edit, 0, 0);
    walk(&mut edit, "caret.wordRight", &[(0, 10)]);
    walk(&mut edit, "caret.wordLeft", &[(0, 0)]);

    let mut edit = editor("oak cedar\nelm beech");
    track(&mut edit);
    remove(&mut edit, "cedar");
    remove(&mut edit, "elm ");
    hide(&mut edit);
    at(&mut edit, 0, 0);
    walk(&mut edit, "caret.wordRight", &[(0, 4), (1, 0)]);
    at(&mut edit, 1, 9);
    walk(&mut edit, "caret.wordLeft", &[(1, 4), (0, 9)]);

    let mut edit = editor("oak cedar elm birch maple ash");
    for word in ["oak", "elm", "maple"] {
        run(&mut edit, "select.text", json!({"text":word}));
        click(&mut edit, "format.bold");
    }
    edit.doc.format_range(&Pos::body(0, 4), &Pos::body(0, 6), &|p| p.italic = Some(true)).unwrap();
    track(&mut edit);
    remove(&mut edit, "cedar ");
    remove(&mut edit, "maple ");
    hide(&mut edit);
    at(&mut edit, 0, 0);
    walk(&mut edit, "caret.wordRight", &[(0, 10), (0, 14), (0, 26), (0, 29)]);
    walk(&mut edit, "caret.wordLeft", &[(0, 26), (0, 14), (0, 10), (0, 0)]);

    let mut edit = editor("XY\nZZ\nUV");
    track(&mut edit);
    select(&mut edit, (0, 1), (2, 1));
    click(&mut edit, "text.delete");
    hide(&mut edit);
    at(&mut edit, 0, 1);
    walk(&mut edit, "caret.wordRight", &[(1, 0)]);
    at(&mut edit, 2, 1);
    walk(&mut edit, "caret.wordLeft", &[(1, 2)]);
}
#[test]
fn replacing_multiple_matches_tracks_each_change_and_reject_restores_the_source() {
    let input = "We travelled towards town and towards the coast.";
    let mut edit = editor(input);
    track(&mut edit);
    let result = run(&mut edit, "edit.replaceAll", json!({"text":"towards","with":"toward","matchCase":true}));
    assert_eq!(result["replaced"], 2);
    assert!(!click(&mut edit, "review.changes").as_array().unwrap().is_empty());
    click(&mut edit, "review.rejectAll");
    assert_eq!(text(&edit), input);
}
