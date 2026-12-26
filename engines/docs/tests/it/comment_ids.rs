//! Exercise the command boundary with valid, missing and malformed comment IDs.
use serde_json::{Value, json};
use skaf_docs_engine::{CmdError, Session};
use skaf_docs_model::{Document, InlineObject, Path, StoryRef};

fn make_session(near: bool) -> Session {
    let mut app = Session::new(Document::from_text("Agenda for revision"));
    let target = json!({"text":"Agenda"});
    app.run("select.text", &target).unwrap();
    let note = app.run("review.newComment", &json!({"text":"Ask the team"})).unwrap();
    assert_eq!(note["id"], 0);
    if near {
        app.run("select.text", &target).unwrap();
        app.run("select.collapse", &json!({})).unwrap();
    } else {
        app.run("caret.docEnd", &json!({})).unwrap();
        app.run("text.newParagraph", &json!({})).unwrap();
    }
    app
}

fn compare_saved(expected: &Document) {
    let mut file = skaf_docs_docx::write(expected).unwrap();
    for pass in 0..2 {
        let saved = skaf_docs_docx::read(&file).unwrap();
        assert_eq!(saved.plain_text(StoryRef::Body), expected.plain_text(StoryRef::Body));
        assert_eq!(saved.comments.len(), expected.comments.len());
        for (source, copy) in expected.comments.values().zip(saved.comments.values()) {
            assert_eq!(copy.author, source.author);
            assert_eq!(copy.initials, source.initials);
            assert_eq!(copy.parent, source.parent);
            assert_eq!(copy.resolved, source.resolved);
            assert_eq!(copy.date, source.date);
            assert_eq!(saved.plain_text(StoryRef::part(copy.part)), expected.plain_text(StoryRef::part(source.part)));
        }
        if pass == 0 {
            file = skaf_docs_docx::write(&saved).unwrap()
        }
    }
}

fn reject_invalid(command: &str) {
    let inputs: Vec<Value> = serde_json::from_str(r#"[-1,0.5,0.0,"0",null,false,true,{},[],4294967296,4294967301,18446744073709551615]"#).unwrap();
    for near in [false, true] {
        let mut app = make_session(near);
        app.run("format.bold", &json!({})).unwrap();
        app.run("edit.undo", &json!({})).unwrap();
        assert!(app.can_redo());
        let original = app.doc.clone();
        let focus = app.sel.clone();
        let dirty = app.dirty;
        let undo = app.undo_labels();
        let redo = app.redo_label().map(str::to_owned);
        for id in &inputs {
            let error = app.run(command, &json!({"id":id,"text":"must not be applied"})).unwrap_err();
            let CmdError::Params(reason) = error else { panic!("{command} rejected {id} with {error:?}") };
            if id.as_u64().is_some_and(|n| n > u64::from(u32::MAX)) {
                assert!(reason.contains("32-bit"))
            }
            assert_eq!(app.doc, original);
            assert_eq!(app.sel, focus);
            assert_eq!(app.dirty, dirty);
            assert_eq!(app.undo_labels(), undo);
            assert_eq!(app.redo_label(), redo.as_deref());
            compare_saved(&app.doc);
        }
    }
}

#[test]
fn delete_comment_rejects_invalid_ids() {
    reject_invalid("review.deleteComment")
}
#[test]
fn resolve_comment_rejects_invalid_ids() {
    reject_invalid("review.resolveComment")
}
#[test]
fn reply_rejects_invalid_comment_ids() {
    reject_invalid("review.reply")
}
#[test]
fn edit_comment_rejects_invalid_ids() {
    reject_invalid("review.editComment")
}

fn exercise(command: &str, params: Value) {
    let mut app = make_session(true);
    let before = app.doc.clone();
    let depth = app.undo_depth();
    app.run(command, &params).unwrap();
    assert_eq!(app.undo_depth(), depth + 1);
    let edited = app.doc.clone();
    assert_ne!(edited, before);
    if command == "review.deleteComment" {
        assert!(edited.comments.is_empty())
    }
    app.run("edit.undo", &json!({})).unwrap();
    assert_eq!(app.doc, before);
    app.run("edit.redo", &json!({})).unwrap();
    assert_eq!(app.doc, edited);
    compare_saved(&app.doc);
}

#[test]
fn valid_comment_ids_and_omitted_caret_ids_keep_undo_redo_and_docx_fidelity() {
    for action in ["resolveComment", "deleteComment", "editComment", "reply"] {
        let command = format!("review.{action}");
        exercise(&command, json!({"text":"Approved","id":0}));
        if matches!(action, "deleteComment" | "resolveComment") {
            exercise(&command, json!({}))
        }
    }
}

#[test]
fn delete_all_rejects_an_explicit_invalid_id() {
    let cmd = "review.deleteComment";
    for param in [json!({"all":true,"id":null}), json!({"resolved":true,"id":-1})] {
        let mut session = make_session(true);
        let snapshot = session.doc.clone();
        assert!(matches!(session.run(cmd, &param), Err(CmdError::Params(_))));
        assert_eq!(session.doc, snapshot);
    }
    exercise(cmd, json!({"all":true}));
    exercise(cmd, json!({"id":0,"all":true}));
}

#[test]
fn largest_comment_id_is_accepted_without_a_caret_fallback() {
    let mut session = make_session(false);
    let doc = &mut session.doc;
    let entry = doc.comments.remove(&0).unwrap();
    let max = u32::MAX;
    doc.comments.insert(max, entry);
    let para = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    for anchor in &mut para.objects {
        match anchor {
            InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } => *id = max,
            _ => (),
        }
    }
    let args = json!({"id":max,"text":"Last possible ID","value":true});
    session.run("review.resolveComment", &args).unwrap();
    assert!(session.doc.comments[&max].resolved);
    session.run("review.editComment", &args).unwrap();
    let story = StoryRef::part(session.doc.comments[&max].part);
    assert_eq!(session.doc.plain_text(story), "Last possible ID");
    session.run("review.deleteComment", &args).unwrap();
    assert!(session.doc.comments.is_empty());
    session.run("edit.undo", &json!({})).unwrap();
    assert_eq!(session.doc.plain_text(story), "Last possible ID");
    assert!(session.doc.comments.contains_key(&max));
}
