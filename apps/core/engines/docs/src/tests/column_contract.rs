use super::*;
use serde_json::Value;

fn set(edit: &mut Session, a: (usize, usize), b: (usize, usize)) -> Value {
    run(edit, "select.column", json!({"anchor":Pos::body(a.0,a.1),"focus":Pos::body(b.0,b.1)}))
}
fn command(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
fn center(edit: &mut Session) {
    assert_eq!(set(edit, (0, 2), (2, 4))["rows"], json!(vec!["cd"; 3]));
}

#[test]
fn rectangular_copy_round_trips_as_parallel_paragraphs() {
    let mut edit = column_doc();
    center(&mut edit);
    let copied = command(&mut edit, "edit.copy");
    assert_eq!(copied["text"], ["cd"; 3].join("\n"));
    assert_eq!(edit.clipboard.as_ref().unwrap().blocks.len(), 3);
    command(&mut edit, "caret.docEnd");
    assert!(edit.column_segments().is_none());
    edit.prefs.autocorrect.enabled = false;
    command(&mut edit, "text.newParagraph");
    command(&mut edit, "edit.paste");
    assert_eq!(body_texts(&edit), ["abcdef", "abcdef", "abcdef", "cd", "cd", "cd"]);
}

#[test]
fn rectangle_editing_changes_only_each_selected_slice() {
    for (command_id, replacement) in [("text.delete", None), ("edit.cut", None), ("text.insert", Some("X"))] {
        let mut edit = column_doc();
        let original = text(&edit);
        center(&mut edit);
        let result = match replacement {
            Some(value) => run(&mut edit, command_id, json!({"text":value})),
            None => command(&mut edit, command_id),
        };
        if command_id == "edit.cut" {
            assert_eq!(result["text"], ["cd"; 3].join("\n"));
        }
        if command_id == "text.delete" {
            assert_eq!(edit.sel, crate::Selection::caret(Pos::body(0, 2)));
        }
        let first = if replacement.is_some() { "abXef" } else { "abef" };
        assert_eq!(body_texts(&edit), [first, "abef", "abef"]);
        command(&mut edit, "edit.undo");
        assert_eq!(text(&edit), original);
    }
}

#[test]
fn rectangular_formatting_stays_active_across_bold_toggle_and_case_change() {
    let mut edit = column_doc();
    center(&mut edit);
    command(&mut edit, "format.bold");
    for row in 0..3 {
        let p = edit.doc.para_at(&Pos::body(row, 0)).unwrap();
        for (position, bold) in [(1, false), (2, true), (3, true), (4, false)] {
            assert_eq!(p.props_of_char(position).bold == Some(true), bold);
        }
    }
    assert!(edit.column_segments().is_some());
    command(&mut edit, "format.bold");
    assert_ne!(edit.doc.para_at(&Pos::body(1, 0)).unwrap().props_of_char(2).bold, Some(true));
    run(&mut edit, "format.changeCase", json!({"mode":"upper"}));
    assert_eq!(body_texts(&edit), ["abCDef"; 3]);
}

#[test]
fn column_mode_accepts_keyboard_navigation_and_mouse_coordinates() {
    let mut edit = column_doc();
    run(&mut edit, "caret.set", json!({"pos":{"block":0,"off":1}}));
    assert_eq!(command(&mut edit, "select.column")["columnMode"], true);
    for key in ["right", "right", "down"] {
        command(&mut edit, &format!("caret.{key}"));
    }
    assert_eq!(command(&mut edit, "caret.down")["rows"], json!(vec!["bc"; 3]));
    command(&mut edit, "text.backspace");
    assert_eq!(body_texts(&edit), ["adef"; 3]);
    assert!(!edit.column_mode());
    command(&mut edit, "select.column");
    command(&mut edit, "select.collapse");
    assert!(!edit.column_mode());

    let mut edit = column_doc();
    let layout = edit.layout();
    let point = |row, off| {
        let at = layout.caret(&Pos::body(row, off)).unwrap();
        json!({"page":at.page,"x":at.x,"y":at.top+2.})
    };
    let result = run(&mut edit, "select.column", json!({"from":point(0,1),"to":point(1,5)}));
    assert_eq!(result["rows"], json!(vec!["bcde"; 2]));
    for args in [json!({"from":{"page":99,"x":1,"y":1},"to":point(0,1)}), json!({"from":1,"to":"invalid"}), json!({"anchor":2,"focus":{}})] {
        assert!(edit.run("select.column", &args).is_err());
    }
}
