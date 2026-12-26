use super::*;

mod input;
mod interpretation;
mod output;

fn launch() -> Session {
    Session::new(Document::new())
}

fn merge(file: &mut Session, command: &str, parameters: Value) -> Value {
    file.run(command, &parameters).unwrap_or_else(|error| panic!("{command} failed: {error}"))
}

fn simple(file: &mut Session, command: &str) -> Value {
    merge(file, command, json!({}))
}

fn rows(file: &mut Session, input: Value) -> Value {
    merge(file, "mailings.recipients", input)
}

fn text(file: &Session) -> String {
    file.doc.plain_text(StoryRef::Body)
}

fn put(file: &mut Session, s: &str) {
    merge(file, "text.insert", json!({"text":s}));
}

fn field(file: &mut Session, name: &str) {
    merge(file, "mailings.insertField", json!({"field":name}));
}

fn instr(file: &mut Session, code: &str) {
    merge(file, "insert.field", json!({"instr":code,"result":"stored"}));
}

fn view(file: &mut Session, on: bool) {
    merge(file, "mailings.preview", json!({"value":on}));
}

fn dir(file: &mut Session) {
    merge(file, "mailings.start", json!({"kind":"directory"}));
}

fn encoded(bytes: &[u8]) -> String {
    crate::cmd::insert::base64_encode(bytes)
}

#[test]
fn merging_text_identical_to_the_source_opens_a_fresh_undo_history() {
    let mut file = Session::new(Document::from_text("Draft"));
    put(&mut file, "!");
    let active = file.document_id();
    let saved = text(&file);
    assert_eq!(file.undo_depth(), 1);
    rows(&mut file, json!({"rows":[{"Name":"Lee"}]}));
    simple(&mut file, "mailings.finish");
    assert_ne!(file.document_id(), active);
    assert_eq!(file.undo_depth(), 0);
    assert_eq!(text(&file), saved);
    simple(&mut file, "edit.undo");
    assert_eq!(text(&file), saved);
    file.activate(active).unwrap();
    assert_eq!(file.undo_depth(), 1);
}

#[test]
fn merging_to_disk_does_not_change_the_current_document_or_undo_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mailing.docx");
    let mut file = launch();
    put(&mut file, "Copy for ");
    rows(&mut file, json!({"rows":[{"Name":"Lee"}]}));
    field(&mut file, "Name");
    let expected = (file.document_id(), file.doc.clone(), file.undo_depth(), file.dirty);
    merge(&mut file, "mailings.finish", json!({"path":path}));
    assert_eq!((file.document_id(), file.doc.clone(), file.undo_depth(), file.dirty), expected);
    let bytes = std::fs::read(&path).unwrap();
    let reopened = skaf_docs_docx::read(&bytes).unwrap();
    assert_eq!(reopened.plain_text(StoryRef::Body), "Copy for Lee");
}

#[test]
fn merging_too_many_generated_blocks_keeps_the_original_document() {
    let mut file = launch();
    let active = file.document_id();
    file.doc.body = vec![para_block(Paragraph::with_text("Prepared document", CharProps::default())); 1_000];
    file.merge.rows = vec![vec![String::from("Recipient")]; 210];
    let out = file.run("mailings.finish", &json!({}));
    assert!(matches!(out,Err(CmdError::Failed(message)) if message.contains("output limit")));
    assert_eq!((file.document_id(), file.doc.body.len()), (active, 1_000));
}

#[test]
fn greeting_and_city_fields_flow_through_preview_and_letter_merge() {
    let mut file = launch();
    rows(&mut file, json!({"csv":"First Name,Last Name,City\nMina,Ward,Bath\nLea,Grant,Brno"}));
    simple(&mut file, "mailings.greetingLine");
    simple(&mut file, "text.newParagraph");
    put(&mut file, "Meet in ");
    field(&mut file, "City");
    assert!(text(&file).contains("«City»"));
    view(&mut file, true);
    assert!(text(&file).contains("Dear Mina Ward,"));
    simple(&mut file, "mailings.next");
    assert!(text(&file).contains("Brno"));
    assert_eq!(simple(&mut file, "mailings.checkErrors")["ok"], true);
    assert_eq!(simple(&mut file, "mailings.finish")["records"], 2);
    let output = text(&file);
    for expected in ["Meet in Bath", "Dear Lea Grant,", "Meet in Brno"] {
        assert!(output.contains(expected), "{output}");
    }
    assert_eq!(file.layout().pages.len(), 2);
}

fn sample_records() -> Session {
    let mut file = launch();
    let data = ["Ava", "Bo", "Cai", "Dara"].map(|name| json!({"Name": name}));
    rows(&mut file, json!({"rows": data}));
    dir(&mut file);
    field(&mut file, "Name");
    file
}

#[test]
fn preview_navigation_and_merge_ranges_use_one_based_record_numbers() {
    let mut file = sample_records();
    let modes = [
        ("mailings.last", json!({}), 4, "Dara"),
        ("mailings.first", json!({}), 1, "Ava"),
        ("mailings.goToRecord", json!({"record":3}), 3, "Cai"),
        ("mailings.goToRecord", json!({"record":" 2 "}), 2, "Bo"),
        ("mailings.goToRecord", json!({"record":999}), 4, "Dara"),
        ("mailings.goToRecord", json!({"record":-9}), 1, "Ava"),
    ];
    for (op, args, record, person) in modes {
        let shown = merge(&mut file, op, args);
        assert_eq!((shown["record"].as_u64(), shown["of"].as_u64()), (Some(record), Some(4)));
        assert_eq!(text(&file), person);
    }
    for args in [json!({}), json!({"record":"two"}), json!({"record":2.5})] {
        assert!(matches!(file.run("mailings.goToRecord", &args), Err(CmdError::Params(_))));
    }

    for command in ["mailings.finish", "mailings.printDocuments"] {
        for (args, output, count) in [
            (json!({"records":"current"}), "Cai", 1),
            (json!({"from":2,"to":3,"records":null}), "Bo\nCai", 2),
            (json!({"records":"all","from":3,"to":99}), "Cai\nDara", 2),
            (json!({"records":"all","from":null,"to":null}), "Ava\nBo\nCai\nDara", 4),
        ] {
            let mut editor = sample_records();
            merge(&mut editor, "mailings.goToRecord", json!({"record":3}));
            assert_eq!(merge(&mut editor, command, args)["records"], count);
            assert_eq!(text(&editor), output);
            assert_eq!(editor.ui_requests.contains(&json!({"open":"print"})), command == "mailings.printDocuments");
        }
    }
}

#[test]
fn malformed_or_empty_ranges_never_open_a_document_or_print_dialog() {
    let mut file = sample_records();
    for command in ["mailings.finish", "mailings.printDocuments"] {
        let active = file.document_id();
        let original = file.doc.clone();
        for bad in [
            json!({"from":"2"}),
            json!({"from":0}),
            json!({"to":-1}),
            json!({"to":1.5}),
            json!({"records":false}),
            json!({"from":u32::MAX as u64+2}),
            json!({"from":4,"to":3}),
            json!({"from":5}),
            json!({"records":"random"}),
        ] {
            assert!(file.run(command, &bad).is_err(), "{command} {bad}");
            assert_eq!(file.document_id(), active);
            assert_eq!(file.doc, original);
            assert!(file.ui_requests.is_empty());
        }
    }
    let message = file.run("mailings.finish", &json!({"from":5})).unwrap_err();
    assert_eq!(message.to_string(), "no records from 5 to 4 (the list has 4)");
    let mut print = sample_records();
    let report = merge(&mut print, "mailings.printDocuments", json!({"from":4,"path":"ignored.docx"}));
    assert_eq!(report["records"], 1);
    assert_eq!(text(&print), "Dara");
    assert!(print.ui_requests.contains(&json!({"open":"print"})));
}

#[test]
fn recipient_preview_ends_when_a_new_list_contains_no_records() {
    let mut file = launch();
    field(&mut file, "Town");
    rows(&mut file, json!({"csv":"Town\nRome"}));
    simple(&mut file, "mailings.first");
    rows(&mut file, json!({"csv":"Town\nRiga"}));
    assert_eq!(text(&file), "Riga");
    rows(&mut file, json!({"csv":"Town\n"}));
    assert!(!file.merge.preview);
    assert_eq!(text(&file), "«Town»");
    rows(&mut file, json!({"csv":"Town\nBern"}));
    assert_eq!(text(&file), "«Town»");
}
