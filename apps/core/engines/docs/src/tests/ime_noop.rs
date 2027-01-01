//! Verify edit receipts and undo boundaries through the command interface.
use crate::Session;
use document::{Document, StoryRef};
use serde_json::json;

fn command(editor: &mut Session, id: &str) {
    editor.run(id, &json!({})).unwrap();
}

fn type_text(editor: &mut Session, text: &str) {
    editor.run("text.insert", &json!({"text":text})).unwrap();
}

#[test]
fn backspace_at_the_start_preserves_the_entire_edit_record() {
    let mut editor = Session::new(Document::new());
    type_text(&mut editor, "字");
    command(&mut editor, "caret.docStart");
    assert!(editor.pending_props().is_none());
    editor.take_pending_ime_application_change();
    let snapshot = |s: &mut Session| (s.ime_state_revision().unwrap(), s.dirty, s.rev(), s.undo_depth());
    let before = snapshot(&mut editor);
    command(&mut editor, "text.backspace");
    let result = editor.ime_edit_outcome();
    assert!(!result.classified && !result.state_changed && !result.content_changed);
    assert!(!editor.take_pending_ime_application_change());
    assert_eq!(snapshot(&mut editor), before);
}

#[test]
fn repeating_body_replacement_invalidates_handles_but_preserves_history() {
    let mut editor = Session::new(Document::new());
    let replace = |s: &mut Session| {
        s.run("document.setText", &json!({"text":"A second reading"})).unwrap();
    };
    let snapshot = |s: &Session| (s.document_id(), s.rev(), s.undo_depth());
    replace(&mut editor);
    let first = snapshot(&editor);
    let epoch = editor.ime_body_epoch();
    editor.take_pending_ime_application_change();
    replace(&mut editor);
    assert_eq!(snapshot(&editor), first);
    assert!(editor.ime_body_epoch() > epoch);
    assert!(!editor.take_pending_ime_application_change());
}

#[test]
fn intervening_tabs_consume_the_replacement_even_if_the_caret_returns() {
    let scenarios: &[(bool, bool, &[&str])] =
        &[(false, false, &["ac", "ab"]), (true, false, &["a\tc", "a\t", "a", "ab"]), (true, true, &["ac\t", "a\t", "a", "ab"])];
    for &(tab, restore, history) in scenarios {
        let mut editor = Session::new(Document::new());
        type_text(&mut editor, "ab");
        command(&mut editor, "text.backspace");
        assert_eq!(editor.doc.plain_text(StoryRef::Body), "a");
        editor.join_next_ime_text_replacement();
        let baseline = editor.undo_depth();
        let selection = editor.sel.clone();
        if tab {
            command(&mut editor, "text.tab");
            assert!(!editor.ime_edit_outcome().classified);
            assert_eq!(editor.undo_depth(), baseline + 1);
        }
        if restore {
            editor.sel = selection;
        }
        type_text(&mut editor, "c");
        assert_eq!(editor.undo_depth(), baseline + if tab { 2 } else { 0 });
        for (step, &expected) in history.iter().enumerate() {
            if step > 0 {
                command(&mut editor, "edit.undo");
            }
            assert_eq!(editor.doc.plain_text(StoryRef::Body), expected);
        }
    }
}
