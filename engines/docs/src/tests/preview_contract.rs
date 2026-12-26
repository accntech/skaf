use super::*;
use skaf_docs_model::{Document, Path};

#[test]
fn save_and_restore_versions_are_atomic_when_the_restore_is_refused() {
    let mut edit = Session::new(Document::from_text("Protected content"));
    run(&mut edit, "review.restrict", json!({"mode":"readOnly","password":"sample"}));
    run(&mut edit, "file.versions", json!({"save":"Snapshot"}));
    for (index, reason) in [
        (json!(0), "stop protection"),
        (json!(99), "no such version"),
        (json!(-1), "whole number for restore"),
        (json!(u64::from(u32::MAX) + 1), "no such version"),
    ] {
        let denied = edit.run("file.versions", &json!({"save":"Rejected","restore":index})).unwrap_err().to_string();
        assert!(denied.contains(reason), "{denied}");
        assert_eq!(edit.versions.len(), 1);
        assert_eq!(text(&edit), "Protected content");
    }
}

#[test]
fn preview_returns_its_own_document_and_does_not_apply_or_record_the_command() {
    for (content, rows, cols, after) in [("Map", 4, 3, None), ("North\nSouth", 2, 2, Some("South"))] {
        let mut edit = Session::new(Document::from_text(content));
        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,content.lines().next().unwrap().len())}));
        let before = (edit.doc.clone(), edit.sel.clone(), edit.rev(), edit.undo_depth(), edit.dirty);
        let (doc, _, layout) = edit.preview_layout("insert.table", &json!({"rows":rows,"cols":cols})).unwrap();
        let mut cells = 0;
        for (story, path) in layout.index.keys().filter(|(story, _)| *story == StoryRef::Body) {
            assert!(doc.para(*story, path).is_some());
            if path.0.len() == 4 {
                assert_eq!(path.0[0], 1);
                cells += 1;
            }
        }
        assert_eq!(cells, rows * cols);
        if let Some(value) = after {
            assert!(layout.index.keys().any(|(story, path)| *story == StoryRef::Body
                && path.0.len() == 1
                && path.0[0] > 1
                && doc.para(*story, path).is_some_and(|p| p.text == value)));
        }
        assert_eq!((edit.doc.clone(), edit.sel.clone(), edit.rev(), edit.undo_depth(), edit.dirty), before);
        assert_eq!(text(&edit), content);
        assert!(!edit.can_undo() && edit.last_command.is_none());
        assert!(edit.layout().index.keys().all(|(story, path)| *story != StoryRef::Body || path.0.len() != 4));
        assert!(edit.preview_layout("unregistered.preview", &json!({})).is_none());
    }
}

#[test]
fn the_typing_word_stays_free_of_spelling_marks_in_the_preview() {
    let mut edit = Session::new(Document::from_text("qzqz"));
    edit.view.proofing = true;
    run(&mut edit, "caret.docEnd", json!({}));
    run(&mut edit, "text.insert", json!({"text":" qzzx"}));
    let marks = |layout: &skaf_docs_layout::DocLayout, doc: &Document| {
        let source = doc.para_at(&Pos::body(0, 0)).unwrap();
        let mut marks = Vec::new();
        for item in &layout.pages[0].items {
            if let skaf_docs_layout::Placed::Lines { path, para, .. } = item
                && *path == Path::top(0)
            {
                marks.extend(para.issues.iter().filter(|(_, _, grammar)| !*grammar).map(|&(a, b, _)| source.text[a..b].to_owned()));
            }
        }
        marks
    };
    let actual = edit.layout();
    let (doc, _, preview) = edit.preview_layout("insert.table", &json!({"rows":2,"cols":2})).unwrap();
    for (paper, content) in [(&*actual, &edit.doc), (&*preview, &doc)] {
        assert_eq!(marks(paper, content), ["qzqz"]);
    }
}
