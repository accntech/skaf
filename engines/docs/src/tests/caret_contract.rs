use super::*;
use skaf_docs_model::para::OBJ;

fn inspect(edit: &mut Session) -> serde_json::Value {
    run(edit, "document.inspect", json!({}))
}
fn set(edit: &mut Session, i: usize, offset: usize, extend: bool) {
    run(edit, "caret.set", json!({"pos":Pos::body(i,offset),"extend":extend}));
}

#[test]
fn inspection_includes_sample_tables_and_reports_current_paragraph_style() {
    let mut edit = Session::new(crate::sample::sample_document());
    let view = inspect(&mut edit);
    assert!(view["pages"].as_u64().unwrap() > 0);
    assert!(view["blocks"].as_array().unwrap().iter().any(|row| row["type"] == "table"));
    let current = run(&mut edit, "format.state", json!({}));
    assert_eq!(current["styleName"], "Title");
}

#[test]
fn inspector_offsets_allow_selection_between_bookmarks_or_after_a_visible_field() {
    let mut edit = Session::new(skaf_docs_model::Document::from_text("Start clause end"));
    run(&mut edit, "select.text", json!({"text":"clause"}));
    run(&mut edit, "insert.bookmark", json!({"name":"clause_bookmark"}));
    let result = inspect(&mut edit);
    let row = &result["blocks"][0];
    assert_eq!(row["text"], "Start clause end");
    let marks = row["objects"].as_array().unwrap();
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[0]["type"], "bookmarkStart");
    let off = |m: &serde_json::Value| m["off"].as_u64().unwrap() as usize;
    set(&mut edit, 0, off(&marks[0]) + OBJ.len_utf8(), false);
    set(&mut edit, 0, off(&marks[1]), true);
    assert_eq!(edit.selected_text(), "clause");
    assert!(row["len"].as_u64().unwrap() > "Start clause end".len() as u64);

    let mut edit = Session::new(skaf_docs_model::Document::from_text("Results"));
    run(&mut edit, "references.caption", json!({"label":"Table","text":"résumé"}));
    let result = inspect(&mut edit);
    let (index, caption) = result["blocks"].as_array().unwrap().iter().enumerate().find(|(_, row)| row["style"] == "Caption").unwrap();
    let field = caption["objects"].as_array().unwrap().iter().find(|v| v["type"] == "field").unwrap();
    let offset = field["textAt"].as_u64().unwrap() as usize;
    let width = field["textLen"].as_u64().unwrap() as usize;
    let summary = caption["text"].as_str().unwrap();
    assert_eq!(&summary[offset..offset + width], field["result"].as_str().unwrap());
    assert!(width > 0 && summary.ends_with("résumé"));
    set(&mut edit, index, off(field) + OBJ.len_utf8(), false);
    set(&mut edit, index, caption["len"].as_u64().unwrap() as usize, true);
    assert_eq!(edit.selected_text(), &summary[offset + width..]);
}

#[test]
fn caret_moves_by_visual_lines_words_and_document_boundary() {
    let line = "data table";
    let mut edit = Session::new(skaf_docs_model::Document::from_text(&format!("contents\n{line}")));
    run(&mut edit, "caret.down", json!({}));
    assert_eq!(edit.sel.drag.end.path.last(), 1);
    run(&mut edit, "caret.end", json!({}));
    assert_eq!(edit.sel.drag.end, Pos::body(1, line.len()));
    run(&mut edit, "caret.up", json!({"extend":true}));
    assert_eq!(edit.sel.drag.end.path.last(), 0);
    assert!(!edit.sel.is_collapsed());
    run(&mut edit, "caret.wordLeft", json!({}));
    run(&mut edit, "caret.docEnd", json!({}));
    assert_eq!(edit.sel.drag.end, Pos::body(1, line.len()));
    run(&mut edit, "caret.left", json!({}));
    assert_eq!(edit.sel.drag.end, Pos::body(1, line.len() - 1));
}

#[test]
fn text_selection_does_not_truncate_occurrence_numbers() {
    let mut edit = Session::new(skaf_docs_model::Document::from_text("index index"));
    run(&mut edit, "select.text", json!({"text":"index","occurrence":2}));
    let previous = (edit.sel.clone(), edit.undo_depth());
    for count in [1u64 << 32, 2u64 << 32].map(|n| n + 1) {
        let res = edit.run("select.text", &json!({"text":"index","occurrence":count}));
        assert!(matches!(res, Err(crate::CmdError::Failed(_))), "{count}");
        assert_eq!((edit.sel.clone(), edit.undo_depth()), previous);
    }
}
