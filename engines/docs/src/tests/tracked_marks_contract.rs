use super::*;
use skaf_docs_model::Document;
fn editor(source: &str) -> Session {
    Session::new(Document::from_text(source))
}
fn act(edit: &mut Session, cmd: &str) -> serde_json::Value {
    run(edit, cmd, json!({}))
}
fn track(edit: &mut Session) {
    run(edit, "review.trackChanges", json!({"value":true}));
}
fn caret(edit: &mut Session, i: usize, off: usize) {
    run(edit, "caret.set", json!({"pos":Pos::body(i,off)}));
}
fn author(edit: &Session, revision: Option<u32>) -> Option<&str> {
    revision.and_then(|i| edit.doc.revisions.get(i as usize)).map(|r| r.author.as_str())
}

#[test]
fn the_person_who_splits_a_paragraph_owns_only_its_inserted_mark() {
    for offset in [None, Some(7)] {
        let mut edit = editor("north");
        act(&mut edit, "caret.docEnd");
        track(&mut edit);
        edit.author = "Casey".into();
        run(&mut edit, "text.insert", json!({"text":" south"}));
        edit.author = "Taylor".into();
        if let Some(offset) = offset {
            caret(&mut edit, 0, offset);
        }
        act(&mut edit, "text.newParagraph");
        let mark = |row| &edit.doc.para_at(&Pos::body(row, 0)).unwrap().mark;
        assert_eq!(author(&edit, mark(0).ins), Some("Taylor"));
        assert_eq!((mark(1).ins, mark(1).del), (None, None));
    }
}

fn clean(edit: &Session) {
    assert!(edit.doc.revisions.is_empty());
    assert!(edit.doc.body.iter().filter_map(|p| p.as_para()).all(|p| p.mark.ins.is_none() && p.mark.del.is_none()));
}
fn split(source: &str, index: usize) -> Session {
    let mut edit = editor(source);
    run(&mut edit, "file.setAuthor", json!({"name":"Test reviewer"}));
    track(&mut edit);
    caret(&mut edit, 0, index);
    act(&mut edit, "text.newParagraph");
    edit
}

#[test]
fn accepting_or_rejecting_inserted_marks_preserves_undo_and_revision_ownership() {
    for (source, at) in [("Cargo for North", 10), ("Cargo for East", 10)] {
        let expected = [&source[..at], &source[at..]];
        let mut edit = split(source, at);
        assert_eq!(body_texts(&edit), expected);
        let changes = act(&mut edit, "review.changes");
        assert_eq!(changes.as_array().unwrap().len(), 1);
        assert_eq!(changes[0]["kind"], "insert");
        assert_eq!(changes[0]["author"], "Test reviewer");
        act(&mut edit, "review.rejectAll");
        assert_eq!(body_texts(&edit), [source]);
        clean(&edit);
        act(&mut edit, "edit.undo");
        assert_eq!(body_texts(&edit), expected);
        assert!(edit.doc.body[0].as_para().unwrap().mark.ins.is_some());
        act(&mut edit, "edit.redo");
        assert_eq!(body_texts(&edit), [source]);
    }
    let source = "Cargo for North";
    for (operations, accepted) in [
        (&["edit.undo", "edit.redo", "review.rejectAll"][..], false),
        (&["review.acceptAll"][..], true),
        (&["caret.docStart", "review.nextChange", "review.reject"][..], false),
        (&["review.accept"][..], true),
    ] {
        let mut edit = split(source, 10);
        if operations == ["review.accept"] {
            caret(&mut edit, 0, 10);
        }
        for command in operations {
            act(&mut edit, command);
        }
        let expected = if accepted { vec![&source[..10], &source[10..]] } else { vec![source] };
        assert_eq!(body_texts(&edit), expected);
        if operations.last().unwrap().ends_with("All") {
            clean(&edit);
        } else {
            assert!(edit.doc.body.iter().filter_map(|p| p.as_para()).all(|p| p.mark.ins.is_none() && p.mark.del.is_none()));
        }
        assert_eq!(act(&mut edit, "review.changes"), json!([]));
    }
}

#[test]
fn resolving_multiline_deletions_keeps_the_undeleted_paragraph_break() {
    let source = ["Map", "Chart", "Index", "Legend", "Scale"];
    for accept in [false, true] {
        let mut edit = editor(&source.join("\n"));
        track(&mut edit);
        select(&mut edit, (0, 3), (2, 5));
        act(&mut edit, "text.delete");
        assert_eq!(body_texts(&edit), source);
        act(&mut edit, if accept { "review.acceptAll" } else { "review.rejectAll" });
        assert_eq!(body_texts(&edit), if accept { vec!["Map", "Legend", "Scale"] } else { source.to_vec() });
        clean(&edit);
    }
    let mut edit = editor("Map\n\nScale");
    track(&mut edit);
    caret(&mut edit, 1, 0);
    run(&mut edit, "text.insert", json!({"text":"Chart"}));
    assert_eq!(body_texts(&edit), ["Map", "Chart", "Scale"]);
    act(&mut edit, "review.rejectAll");
    assert_eq!(body_texts(&edit), ["Map", "", "Scale"]);
}

#[test]
fn rejecting_inserted_paragraphs_does_not_change_adjacent_heading_styles() {
    let mut edit = editor("Chapter");
    act(&mut edit, "caret.docEnd");
    run(&mut edit, "para.style", json!({"style":"Heading1"}));
    track(&mut edit);
    act(&mut edit, "text.newParagraph");
    run(&mut edit, "text.insert", json!({"text":"Note"}));
    act(&mut edit, "text.newParagraph");
    assert_eq!(body_texts(&edit), ["Chapter", "Note", ""]);
    act(&mut edit, "review.rejectAll");
    assert_eq!(body_texts(&edit), ["Chapter"]);
    assert_eq!(para_style(&edit, 0).as_deref(), Some("Heading1"));

    let mut edit = editor("Foreword\nChapter");
    caret(&mut edit, 1, 0);
    run(&mut edit, "para.style", json!({"style":"Heading1"}));
    track(&mut edit);
    run(&mut edit, "text.insert", json!({"text":"New"}));
    act(&mut edit, "text.newParagraph");
    run(&mut edit, "review.trackChanges", json!({"value":false}));
    caret(&mut edit, 1, 0);
    run(&mut edit, "para.style", json!({"style":"Normal"}));
    assert_eq!(body_texts(&edit), ["Foreword", "New", "Chapter"]);
    assert_eq!(para_style(&edit, 2).as_deref(), Some("Heading1"));
    act(&mut edit, "review.rejectAll");
    assert_eq!(body_texts(&edit), ["Foreword", "Chapter"]);
    assert_eq!(para_style(&edit, 1).as_deref(), Some("Heading1"));
    act(&mut edit, "edit.undo");
    act(&mut edit, "review.acceptAll");
    assert_eq!(body_texts(&edit), ["Foreword", "New", "Chapter"]);
    assert_eq!(para_style(&edit, 2).as_deref(), Some("Heading1"));
}

#[test]
fn deleting_paragraph_marks_moves_the_caret_and_tracks_only_original_marks() {
    let start = || {
        let mut edit = editor("Map\nScale");
        track(&mut edit);
        edit.author = "Casey".into();
        edit
    };
    for (forward, accept) in [(false, true), (false, false), (true, true)] {
        let mut edit = start();
        if forward {
            caret(&mut edit, 0, 3);
        } else {
            caret(&mut edit, 1, 0);
        }
        act(&mut edit, if forward { "text.delete" } else { "text.backspace" });
        assert_eq!(body_texts(&edit), ["Map", "Scale"]);
        assert_eq!(edit.sel.drag.end, if forward { Pos::body(1, 0) } else { Pos::body(0, 3) });
        assert_eq!(author(&edit, edit.doc.body[0].as_para().unwrap().mark.del), Some("Casey"));
        assert_eq!(act(&mut edit, "review.changes")[0]["kind"], "delete");
        act(&mut edit, if accept { "review.acceptAll" } else { "review.rejectAll" });
        assert_eq!(body_texts(&edit), if accept { vec!["MapScale"] } else { vec!["Map", "Scale"] });
        clean(&edit);
    }
    let mut edit = start();
    caret(&mut edit, 1, 5);
    act(&mut edit, "text.newParagraph");
    assert_eq!(body_texts(&edit), ["Map", "Scale", ""]);
    act(&mut edit, "text.backspace");
    assert_eq!(body_texts(&edit), ["Map", "Scale"]);
    assert!(edit.doc.body.iter().filter_map(|p| p.as_para()).all(|p| p.mark.ins.is_none() && p.mark.del.is_none()));
}
