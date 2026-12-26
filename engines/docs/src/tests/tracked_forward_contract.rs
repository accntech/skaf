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
fn visible(edit: &mut Session) -> String {
    act(edit, "document.text")["text"].as_str().unwrap().to_owned()
}
fn checked(edit: &mut Session, byte: usize, stored: &str, shown: &str) {
    assert_eq!(edit.sel, crate::Selection::caret(Pos::body(0, byte)));
    assert_eq!(text(edit), stored);
    assert_eq!(visible(edit), shown);
}

#[test]
fn tracked_replacement_retains_original_bytes_and_reports_only_visible_text() {
    let mut edit = editor("Approved by Taylor, Clerk.");
    track(&mut edit);
    run(&mut edit, "select.text", json!({"text":"Taylor, Clerk"}));
    run(&mut edit, "text.insert", json!({"text":"Morgan, Lead"}));
    assert_eq!(text(&edit), "Approved by Morgan, LeadTaylor, Clerk.");
    assert_eq!(visible(&mut edit), "Approved by Morgan, Lead.");
}

#[test]
fn a_second_deletion_keeps_the_first_revisions_author_where_ranges_overlap() {
    let mut edit = editor("red green blue");
    track(&mut edit);
    for (person, begin, end) in [("Casey", 4, 9), ("Taylor", 0, 14)] {
        edit.author = person.into();
        select(&mut edit, (0, begin), (0, end));
        act(&mut edit, "text.delete");
    }
    let paragraph = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
    for (needle, person) in [("red", "Taylor"), ("green", "Casey"), ("blue", "Taylor")] {
        let id = paragraph.props_of_char(paragraph.text.find(needle).unwrap()).del.unwrap();
        assert_eq!(edit.doc.revisions[id as usize].author, person);
    }
    assert_eq!(text(&edit), "red green blue");
}

#[test]
fn forward_delete_advances_over_tracked_clusters_under_both_markup_views() {
    let original = "Réa\u{301}st";
    for markup in ["allMarkup", "noMarkup"] {
        let mut edit = editor(original);
        track(&mut edit);
        run(&mut edit, "review.markup", json!({"value":markup}));
        caret(&mut edit, 0, "Ré".len());
        for (segment, shown) in [("Réa\u{301}", "Rést"), ("Réa\u{301}s", "Rét"), ("Réa\u{301}st", "Ré")] {
            act(&mut edit, "text.delete");
            checked(&mut edit, segment.len(), original, shown);
        }
        let applied = edit.doc.clone();
        act(&mut edit, "edit.undo");
        checked(&mut edit, "Réa\u{301}s".len(), original, "Rét");
        act(&mut edit, "edit.redo");
        checked(&mut edit, original.len(), original, "Ré");
        assert_eq!(edit.doc, applied);
    }
}

#[test]
fn deleting_a_cluster_preserves_the_original_part_and_removes_the_authors_accent() {
    let mut edit = editor("Sop");
    track(&mut edit);
    caret(&mut edit, 0, 2);
    run(&mut edit, "text.insert", json!({"text":"\u{301}y"}));
    caret(&mut edit, 0, 1);
    for (byte, stored, shown) in [(2, "Soyp", "Syp"), (2, "Sop", "Sp"), (3, "Sop", "S")] {
        act(&mut edit, "text.delete");
        checked(&mut edit, byte, stored, shown);
    }
}

#[test]
fn word_delete_uses_live_text_in_all_markup_modes_and_preserves_undo() {
    let source = "étude dune rive";
    for markup in ["allMarkup", "noMarkup"] {
        let mut edit = editor(source);
        track(&mut edit);
        run(&mut edit, "review.markup", json!({"value":markup}));
        edit.author = "Casey".into();
        select(&mut edit, (0, 0), (0, "étude ".len()));
        act(&mut edit, "text.delete");
        edit.author = "Taylor".into();
        caret(&mut edit, 0, 0);
        let first = "étude ".len();
        let second = "étude dune ".len();
        for (cmd, at, shown) in [
            ("text.deleteWordForward", first, "dune rive"),
            ("text.deleteWordForward", second, "rive"),
            ("edit.undo", first, "dune rive"),
            ("edit.redo", second, "rive"),
        ] {
            act(&mut edit, cmd);
            checked(&mut edit, at, source, shown);
        }
    }
    let mut edit = editor("école camp");
    track(&mut edit);
    edit.author = "Casey".into();
    caret(&mut edit, 0, "éco".len());
    run(&mut edit, "text.insert", json!({"text":"g"}));
    caret(&mut edit, 0, 0);
    act(&mut edit, "text.deleteWordForward");
    checked(&mut edit, "école ".len(), "école camp", "camp");
    let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
    assert_eq!(p.text, "école camp");
    assert!(p.run_ranges().any(|(bytes, props)| props.del.is_some() && p.text[bytes].contains("école")));
    act(&mut edit, "text.deleteWordForward");
    checked(&mut edit, "école camp".len(), "école camp", "");
    act(&mut edit, "edit.undo");
    checked(&mut edit, "école ".len(), "école camp", "camp");
}

#[test]
fn untracked_word_delete_and_explicit_ranges_retain_their_existing_caret_rules() {
    let mut edit = editor("oak pine fir");
    for (command, result) in
        [("text.deleteWordForward", "pine fir"), ("text.deleteWordForward", "fir"), ("edit.undo", "pine fir"), ("edit.redo", "fir")]
    {
        act(&mut edit, command);
        checked(&mut edit, 0, result, result);
    }
    let source = "oak pine";
    let mut edit = editor(source);
    track(&mut edit);
    select(&mut edit, (0, 0), (0, 3));
    act(&mut edit, "text.deleteWordForward");
    assert_eq!(edit.sel, crate::Selection::caret(Pos::body(0, 0)));
    assert_eq!(text(&edit), source);
}
