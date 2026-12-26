use super::*;
use serde_json::Value;
use skaf_docs_model::{Document, ParaProps};

fn editor(value: &str) -> Session {
    Session::new(Document::from_text(value))
}
fn act(edit: &mut Session, cmd: &str) -> Value {
    run(edit, cmd, json!({}))
}
fn author(edit: &mut Session, name: &str) -> Value {
    run(edit, "file.setAuthor", json!({"name":name}))
}

#[test]
fn author_parameters_are_documented_validated_and_written_to_review_records() {
    let reg = cmd::registry();
    for (id, signature) in [("review.trackChanges", r#""value"?: bool"#), ("file.setAuthor", r#""name": string"#)] {
        assert!(reg.get(id).unwrap().params.contains(signature));
    }
    let mut edit = editor("starter");
    for args in [Value::Null, json!({}), json!({"name":17}), json!({"name":""}), json!({"name":" \t\n "}), json!({"name":"\u{0}\u{7}"})] {
        assert!(edit.run("file.setAuthor", &args).is_err());
        assert_eq!(edit.author, "Skaf Docs User");
    }
    for (name, expected) in [("Ada\u{0}\u{1b} Lord", "Ada Lord"), ("\u{0} Ada  Lord", "Ada  Lord"), ("\u{1b}\t Ada  Lord \u{0}", "Ada  Lord")] {
        assert_eq!(author(&mut edit, name)["name"], expected);
        assert_eq!(edit.author, expected);
    }
    author(&mut edit, &"ñ".repeat(100_000));
    assert_eq!(edit.author.chars().count(), cmd::file::MAX_AUTHOR_CHARS);
    assert_eq!(author(&mut edit, "  Scout (review)\n")["name"], "Scout (review)");
    assert!(edit.ui_requests.is_empty());
    for _ in 0..2 {
        assert_eq!(run(&mut edit, "review.trackChanges", json!({"value":true}))["value"], true);
    }
    act(&mut edit, "caret.docEnd");
    run(&mut edit, "text.insert", json!({"text":" extra"}));
    select(&mut edit, (0, 0), (0, 4));
    act(&mut edit, "text.delete");
    let list = act(&mut edit, "review.changes");
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(list.as_array().unwrap().iter().all(|item| item["author"] == "Scout (review)"));
    run(&mut edit, "select.text", json!({"text":"extra"}));
    run(&mut edit, "review.newComment", json!({"text":"Check this"}));
    assert_eq!(edit.doc.comments.len(), 1);
    assert!(edit.doc.comments.values().all(|c| c.author == "Scout (review)" && c.initials == "S("));
}

#[test]
fn privacy_removes_identity_and_dates_only_from_the_export() {
    let mut edit = editor("Start");
    author(&mut edit, "Jun Avery");
    run(&mut edit, "file.properties", json!({"author":"Jun Avery"}));
    run(&mut edit, "review.trackChanges", json!({"value":true}));
    act(&mut edit, "caret.docEnd");
    run(&mut edit, "text.insert", json!({"text":" more"}));
    run(&mut edit, "select.text", json!({"text":"more"}));
    run(&mut edit, "review.newComment", json!({"text":"Expanded"}));
    assert_eq!(act(&mut edit, "file.privacy"), json!({"removePersonalInfo":false,"removeDateTime":false}));
    let reopen = |doc: &Document| skaf_docs_docx::read(&skaf_docs_docx::write(doc).unwrap()).unwrap();
    let raw = reopen(&edit.doc);
    assert!(!raw.comments.is_empty() && raw.comments.values().all(|c| c.author == "Jun Avery" && !c.date.is_empty()));
    let args = json!({"removePersonalInfo":true,"removeDateTime":true});
    assert_eq!(run(&mut edit, "file.privacyOptions", args.clone()), args);
    let private = reopen(&edit.doc);
    assert!(private.settings.remove_personal_info && private.settings.remove_date_time);
    assert!(private.comments.values().all(|c| c.author == "Author" && c.date.is_empty()));
    assert!(!private.revisions.is_empty() && private.revisions.iter().all(|r| r.author == "Author" && r.timing.local.is_empty()));
    assert!(private.core.creator.is_empty() && private.core.last_modified_by.is_empty());
    assert!(edit.doc.comments.values().all(|c| c.author == "Jun Avery" && !c.date.is_empty()));
    assert!(edit.doc.revisions.iter().any(|r| r.author == "Jun Avery"));
    assert_eq!(edit.doc.core.creator, "Jun Avery");
    act(&mut edit, "edit.undo");
    assert!(!edit.doc.settings.remove_personal_info);
}

#[test]
fn privacy_query_is_read_only_even_when_editing_is_protected() {
    let mut edit = editor("Draft document");
    let start = (edit.undo_depth(), edit.dirty);
    assert_eq!(act(&mut edit, "file.privacy"), json!({"removePersonalInfo":false,"removeDateTime":false}));
    for bad in [json!({}), json!({"removePersonalInfo":"yes"})] {
        assert!(edit.run("file.privacyOptions", &bad).is_err());
    }
    assert_eq!((edit.undo_depth(), edit.dirty), start);
    edit.doc.settings.protection = Some("readOnly".into());
    assert_eq!(act(&mut edit, "file.privacy")["removeDateTime"], false);
}

#[test]
fn paragraph_break_flags_support_explicit_values_and_defaults() {
    type Read = fn(&ParaProps) -> Option<bool>;
    let cases: [(&str, Read); 4] = [
        ("para.keepNext", |p| p.keep_next),
        ("para.keepLines", |p| p.keep_lines),
        ("para.pageBreakBefore", |p| p.page_break_before),
        ("para.widowControl", |p| p.widow_control),
    ];
    let registry = cmd::registry();
    for (id, read) in cases {
        assert!(registry.get(id).unwrap().params.contains(r#""value"?: bool"#));
        let mut edit = editor("Subheading");
        act(&mut edit, "caret.docEnd");
        let flag = |page: &Session, row| read(&page.doc.para_at(&Pos::body(row, 0)).unwrap().props);
        for set in [true, true, false, false, true] {
            run(&mut edit, id, json!({"value":set}));
            assert_eq!(flag(&edit, 0), Some(set));
        }
        act(&mut edit, "text.newParagraph");
        assert_eq!(flag(&edit, 1), Some(true));
        for (data, want) in [(json!({"value":false}), false), (json!({}), true), (json!({}), false), (json!({"value":"yes"}), true)] {
            run(&mut edit, id, data);
            assert_eq!((flag(&edit, 0), flag(&edit, 1)), (Some(true), Some(want)));
        }
    }
}

#[test]
fn comment_edit_undo_reply_timestamp_and_delete_preserve_body_text() {
    let mut edit = editor("Please check this");
    run(&mut edit, "select.text", json!({"text":"check"}));
    let comment = run(&mut edit, "review.newComment", json!({"text":"Mark"}))["id"].as_u64().unwrap();
    assert_eq!(act(&mut edit, "review.comments")[0]["text"], "Mark");
    assert_eq!(text(&edit), "Please check this");
    run(&mut edit, "review.editComment", json!({"id":comment,"text":"Line one\nLine two"}));
    assert_eq!(act(&mut edit, "review.comments")[0]["text"], "Line one\nLine two");
    assert!(edit.undo());
    assert_eq!(act(&mut edit, "review.comments")[0]["text"], "Mark");
    assert!(edit.run("review.editComment", &json!({"id":789,"text":"Absent"})).is_err());
    let child = run(&mut edit, "review.reply", json!({"id":comment,"text":"Agree"}))["id"].as_u64().unwrap() as u32;
    assert_eq!(edit.doc.comments[&child].parent, Some(comment as u32));
    assert_eq!(edit.doc.comments.len(), 2);
    for entry in edit.doc.comments.values() {
        assert!(entry.date.ends_with('Z'));
        assert_eq!(entry.date_utc.as_deref(), Some(entry.date.as_str()));
    }
    run(&mut edit, "review.deleteComment", json!({"id":comment}));
    assert!(edit.doc.comments.is_empty());
    assert!(edit.doc.body[0].as_para().unwrap().objects.is_empty());
}

#[test]
fn empty_comments_delete_by_identifier_and_caret() {
    for source in ["", "Item to consider"] {
        for by_id in [false, true] {
            let mut edit = editor(source);
            if !source.is_empty() {
                run(&mut edit, "caret.set", json!({"pos":Pos::body(0,6)}));
            }
            let id = act(&mut edit, "review.newComment")["id"].clone();
            assert_eq!(act(&mut edit, "review.comments")[0]["text"], "");
            run(&mut edit, "review.deleteComment", if by_id { json!({"id":id}) } else { json!({}) });
            assert!(edit.doc.comments.is_empty() && edit.doc.body[0].as_para().unwrap().objects.is_empty());
            assert_eq!(text(&edit), source);
        }
    }
}
