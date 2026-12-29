#![cfg(test)]

use std::sync::Arc;

use doc::{
    Block, Document, Paragraph, Path, Pos, StoryRef,
    numbering::ListKind,
    props::{CharProps, NumRef, ParaProps},
    section::NumFormat,
    styles::Style,
};
use serde_json::{Value, json};
use skaf_docs_engine::{Selection, Session, doc};

fn anchor(index: usize, offset: usize) -> Pos {
    Pos::new(StoryRef::Body, Path::top(index), offset)
}

fn raw_block(doc: &Document, index: usize) -> Option<&Paragraph> {
    doc.body.get(index)?.as_para()
}

const TWO_QUESTIONS: &str =
    "1. How much?\na) ₱1\tb) ₱2\tc) ₱3\td) ₱4\n2. Why?\na) A short answer\nb) The second answer\nc) The third answer\nd) The fourth answer";

fn report(session: &mut Session, scope: &str, layout: &str) -> Value {
    session.run("para.previewExamChoices", &json!({ "scope": scope, "layout": layout })).unwrap()
}

fn args(preview: &Value, scope: &str, layout: &str, excluded: &[usize]) -> Value {
    json!({ "scope": scope, "layout": layout, "revision": preview["revision"], "selection": preview["selection"], "excluded": excluded })
}

fn texts(session: &Session) -> Vec<&str> {
    session.doc.body.iter().filter_map(|b| b.as_para().map(|p| p.text.as_str())).collect()
}

#[test]
fn stacks_existing_rows_without_changing_option_text_or_runs() {
    let mut doc = Document::from_text(TWO_QUESTIONS);
    let row = doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
    let at = row.text.find("₱2").unwrap();
    row.format(at, at + "₱2".len(), &|format: &mut CharProps| format.bold = Some(true)).unwrap();
    let mut session = Session::new(doc);
    let before = session.doc.clone();
    let preview = report(&mut session, "all", "stacked");
    assert_eq!(preview["items"][0]["choices"], json!(["a) ₱1", "b) ₱2", "c) ₱3", "d) ₱4"]));
    assert_eq!(preview["items"][0]["status"], "stacked");
    assert_eq!(session.doc, before);
    assert_eq!(session.undo_depth(), 0);

    session.run("para.formatExamChoices", &args(&preview, "all", "stacked", &[2])).unwrap();
    assert_eq!(&texts(&session)[..6], ["1. How much?", "a)\t₱1", "b)\t₱2", "c)\t₱3", "d)\t₱4", "2. Why?"]);
    assert_eq!(raw_block(&session.doc, 2).unwrap().props_of_char("b)\t".len()).bold, Some(true));
    assert_eq!(&texts(&session)[6..], ["a) A short answer", "b) The second answer", "c) The third answer", "d) The fourth answer"]);
    assert_eq!(session.undo_depth(), 1);
    session.run("edit.undo", &json!({})).unwrap();
    assert_eq!(session.doc, before);
    session.run("edit.redo", &json!({})).unwrap();
    assert_eq!(&texts(&session)[1..5], ["a)\t₱1", "b)\t₱2", "c)\t₱3", "d)\t₱4"]);
}

#[test]
fn auto_verifies_each_slot_and_can_merge_a_vertical_group() {
    let width_fixture = |width| {
        let mut doc = Document::from_text(
            "1. What is the amount?\na) ₱1\tb) ₱2\tc) ₱3\td) ₱4\n2. Which is the fee?\na) None\nb) The full annual fee\nc) Half\nd) One peso",
        );
        doc.last_section.page_w = width;
        doc.last_section.margin_left = 72.;
        doc.last_section.margin_right = 72.;
        for index in 0..doc.body.len() {
            let paragraph = doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap();
            paragraph.format(0, paragraph.len(), &|style| style.size = Some(11.)).unwrap();
        }
        doc
    };
    let mut session = Session::new(width_fixture(800.));
    let preview = report(&mut session, "all", "auto");
    assert_eq!(preview["items"][0]["status"], "compact");
    assert_eq!(preview["items"][1]["status"], "compact");
    session.run("para.formatExamChoices", &args(&preview, "all", "auto", &[])).unwrap();
    assert_eq!(texts(&session).len(), 4);
    let compact = raw_block(&session.doc, 3).unwrap();
    assert_eq!(compact.props.tabs.as_ref().unwrap().len(), 3);
    let repeated = report(&mut session, "all", "auto");
    assert!(repeated["items"].as_array().unwrap().iter().all(|item| item["changed"] == false));
    session.run("para.formatExamChoices", &args(&repeated, "all", "auto", &[])).unwrap();
    assert_eq!(session.undo_depth(), 1);

    let mut narrow = Session::new(width_fixture(300.));
    let preview = report(&mut narrow, "all", "auto");
    assert_eq!(preview["items"][0]["status"], "compact");
    assert_eq!(preview["items"][1]["status"], "stacked");

    let mut medium = Session::new(width_fixture(410.));
    let preview = report(&mut medium, "all", "auto");
    assert_eq!(preview["items"][0]["columns"], 4);
    assert_eq!(preview["items"][1]["columns"], 2);
}

#[test]
fn custom_rows_survive_word_round_trips_and_can_be_stacked_again() {
    use skaf_docs_engine::io::{open_bytes, save_bytes};

    for (columns, order, expected) in [
        (2, [0, 2, 1, 3], &["a) ₱1\tc) ₱3", "b) ₱2\td) ₱4"][..]),
        (3, [0, 2, 3, 1], &["a) ₱1\tc) ₱3\td) ₱4", "b) ₱2"]),
        (4, [0, 1, 2, 3], &["a) ₱1\tb) ₱2\tc) ₱3\td) ₱4"]),
    ] {
        let mut doc = Document::from_text(TWO_QUESTIONS);
        doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.space_after = Some(9.);
        let mut session = Session::new(doc);
        let mut params = json!({ "layout": "columns", "columns": columns, "only": 0 });
        let preview = session.run("para.previewExamChoices", &params).unwrap();
        assert_eq!(preview["items"].as_array().unwrap().len(), 1);
        assert_eq!(preview["items"][0]["columns"], columns);
        assert_eq!(preview["items"][0]["choice_order"], json!(order));
        params["revision"] = preview["revision"].clone();
        session.run("para.formatExamChoices", &params).unwrap();
        assert_eq!(&texts(&session)[1..1 + expected.len()], expected);
        assert_eq!(raw_block(&session.doc, expected.len()).unwrap().props.space_after, Some(9.));
        assert!((1..expected.len()).all(|i| raw_block(&session.doc, i).unwrap().props.space_after != Some(9.)));
        assert_eq!(texts(&session)[1 + expected.len()], "2. Why?");

        let bytes = save_bytes("Exam.docx", &session.doc).unwrap();
        let mut reopened = Session::new(open_bytes("Exam.docx", &bytes).unwrap());
        let repeated = reopened.run("para.previewExamChoices", &params).unwrap();
        assert_eq!(repeated["items"][0]["columns"], columns);
        assert_eq!(repeated["items"][0]["changed"], false);
        assert_eq!(repeated["items"][0]["choice_order"], json!(order));
        assert_eq!(repeated["items"][0]["choices"], json!(["a) ₱1", "b) ₱2", "c) ₱3", "d) ₱4"]));

        let mut params = json!({ "layout": "stacked", "only": 0 });
        let preview = reopened.run("para.previewExamChoices", &params).unwrap();
        params["revision"] = preview["revision"].clone();
        reopened.run("para.formatExamChoices", &params).unwrap();
        assert_eq!(&texts(&reopened)[1..5], ["a)\t₱1", "b)\t₱2", "c)\t₱3", "d)\t₱4"]);
        assert_eq!(raw_block(&reopened.doc, 4).unwrap().props.space_after, Some(9.));
    }
}

#[test]
fn variable_choice_counts_survive_columns_and_docx_round_trip() {
    use skaf_docs_engine::io::{open_bytes, save_bytes};

    let text = "1. Correct?\na) Yes\nb) No\n2. Which?\nA. One\tB. Two\tC. Three\n3. Priority?\na) A\nb) B\nc) C\nd) D\ne) E\nf) F\nNext section.";
    let expected = json!([["a) Yes", "b) No"], ["A. One", "B. Two", "C. Three"], ["a) A", "b) B", "c) C", "d) D", "e) E", "f) F"]]);
    let mut session = Session::new(Document::from_text(text));
    let snapshot_choices = |preview: &Value| Value::Array(preview["items"].as_array().unwrap().iter().map(|item| item["choices"].clone()).collect());
    let auto = report(&mut session, "all", "auto");
    assert_eq!(snapshot_choices(&auto), expected);
    assert_eq!(auto["items"][0]["columns"], 2);
    assert_eq!(auto["items"][1]["columns"], 3);

    let mut request = json!({ "layout": "columns", "columns": 4 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    request["revision"] = preview["revision"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(preview["items"][2]["choice_order"], json!([0, 2, 4, 5, 1, 3]));
    assert!(texts(&session).ends_with(&["a) A\tc) C\te) E\tf) F", "b) B\td) D", "Next section."]));
    assert_eq!(texts(&session).last(), Some(&"Next section."));
    let bytes = save_bytes("Exam.docx", &session.doc).unwrap();
    let mut reopened = Session::new(open_bytes("Exam.docx", &bytes).unwrap());
    let repeated = reopened.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(snapshot_choices(&repeated), expected);
    assert!(repeated["items"].as_array().unwrap().iter().all(|item| item["changed"] == false));
}

#[test]
fn manual_accepts_two_choices_and_larger_unlabeled_selections() {
    let mut session = Session::new(Document::from_text("a) Yes\nb) No\nNext prompt\nOne\nTwo\nThree\nFour\nFive\nSix\nEnd"));
    session.sel = Selection::new(anchor(0, 0), anchor(2, 0));
    let preview = report(&mut session, "manual", "auto");
    assert_eq!(preview["items"][0]["choices"], json!(["a) Yes", "b) No"]));
    assert_eq!(preview["items"][0]["columns"], 2);
    session.sel = Selection::new(anchor(3, 0), anchor(9, 0));
    let preview = report(&mut session, "manual", "auto");
    assert_eq!(preview["items"][0]["choices"], json!(["One", "Two", "Three", "Four", "Five", "Six"]));
    session.run("para.formatExamChoices", &args(&preview, "manual", "auto", &[])).unwrap();
    assert_eq!(&texts(&session)[3..], ["One\tTwo\tThree\tFour", "Five\tSix", "End"]);
}

#[test]
fn column_first_groups_keep_each_answer_attached_to_its_label() {
    let source = "1. True?\na) Yes\tb) No\n2. Which?\na) Apple\td) Date\nb) Banana\te) Elderberry\nc) Cherry\n3. Done?\na) Yes\tb) No";
    let mut session = Session::new(Document::from_text(source));
    let preview = report(&mut session, "all", "stacked");
    assert_eq!(preview["items"][1]["choices"], json!(["a) Apple", "b) Banana", "c) Cherry", "d) Date", "e) Elderberry"]));
    session.run("para.formatExamChoices", &args(&preview, "all", "stacked", &[])).unwrap();
    assert_eq!(&texts(&session)[4..10], ["a)\tApple", "b)\tBanana", "c)\tCherry", "d)\tDate", "e)\tElderberry", "3. Done?"]);
}

#[test]
fn typed_bullets_reflow_in_all_scopes_and_repeat_without_changes() {
    for (scope, beginning) in [("all", 0), ("selection", 0), ("manual", 1)] {
        let mut session = Session::new(Document::from_text("1. Which?\n• One\t• Two\n• Three\n• Four\nNext paragraph"));
        session.sel = Selection::new(anchor(beginning, 0), anchor(4, 0));
        let mut request = json!({ "scope": scope, "layout": "columns", "columns": 2 });
        let preview = session.run("para.previewExamChoices", &request).unwrap();
        assert_eq!(preview["items"][0]["choices"], json!(["• One", "• Two", "• Three", "• Four"]));
        assert_eq!(preview["items"][0]["marked"], true);
        assert_eq!(preview["items"][0]["columns"], 2, "{scope}: {preview}");
        request["revision"] = preview["revision"].clone();
        request["selection"] = preview["selection"].clone();
        session.run("para.formatExamChoices", &request).unwrap();
        assert_eq!(texts(&session), ["1. Which?", "• One\t• Two", "• Three\t• Four", "Next paragraph"]);
        session.sel = Selection::new(anchor(beginning, 0), anchor(3, 0));
        let repeated = session.run("para.previewExamChoices", &request).unwrap();
        assert_eq!(repeated["items"][0]["changed"], false, "{scope}: {repeated}");
        let preview = report(&mut session, scope, "stacked");
        session.run("para.formatExamChoices", &args(&preview, scope, "stacked", &[])).unwrap();
        assert_eq!(texts(&session), ["1. Which?", "•\tOne", "•\tTwo", "•\tThree", "•\tFour", "Next paragraph"]);
    }
}

#[test]
fn native_word_bullets_keep_each_marker_and_answer_formatting() {
    use skaf_docs_engine::io::{open_bytes, save_bytes};

    let mut doc = Document::from_text("1. Which?\nOne\nTwo\nThree\nFour\nNext paragraph");
    let numbers = Arc::make_mut(&mut doc.numbering);
    let id = numbers.add_list(ListKind::Bullet);
    let marker = &mut numbers.abstracts.last_mut().unwrap().levels[0];
    marker.text = "\u{f0b7}".into();
    marker.chr.font = Some("Symbol".into());
    let reference = NumRef::new(id, 0);
    Arc::make_mut(&mut doc.styles).upsert(Style {
        id: "TestBullets".into(),
        name: "Test Bullets".into(),
        para: ParaProps { numbering: Some(reference), ..ParaProps::default() },
        ..Style::default()
    });
    for index in 1..=4 {
        doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.style = Some("TestBullets".into());
    }
    let two = doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap();
    two.format(0, two.len(), &|props| props.bold = Some(true)).unwrap();
    let mut session = Session::new(doc);

    let preview = report(&mut session, "all", "stacked");
    assert_eq!(preview["items"][0]["choices"], json!(["• One", "• Two", "• Three", "• Four"]));
    session.run("para.formatExamChoices", &args(&preview, "all", "stacked", &[])).unwrap();
    let two = raw_block(&session.doc, 2).unwrap();
    assert_eq!(two.text, "Two");
    assert_eq!(session.doc.styles.resolve_para(&two.props).numbering, Some(reference));

    let mut request = json!({ "layout": "columns", "columns": 2 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"][0]["columns"], 2, "{preview}");
    request["revision"] = preview["revision"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(texts(&session), ["1. Which?", "• One\t• Two", "• Three\t• Four", "Next paragraph"]);
    let first_row = raw_block(&session.doc, 1).unwrap();
    assert_eq!(first_row.props.numbering, Some(NumRef::new(0, 0)));
    assert_eq!(session.doc.styles.resolve_para(&first_row.props).numbering, None);
    assert_eq!(first_row.props_of_char(first_row.text.find("Two").unwrap()).bold, Some(true));

    let bytes = save_bytes("Exam.docx", &session.doc).unwrap();
    let mut reopened = Session::new(open_bytes("Exam.docx", &bytes).unwrap());
    let repeated = reopened.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(repeated["items"][0]["choices"], preview["items"][0]["choices"]);
    assert_eq!(repeated["items"][0]["changed"], false);
    let stacked = report(&mut reopened, "all", "stacked");
    reopened.run("para.formatExamChoices", &args(&stacked, "all", "stacked", &[])).unwrap();
    assert_eq!(texts(&reopened), ["1. Which?", "•\tOne", "•\tTwo", "•\tThree", "•\tFour", "Next paragraph"]);
}

fn native_letter_list(text: &str, depths: &[(usize, u8)]) -> (Document, u32) {
    let mut doc = Document::from_text(text);
    let lists = Arc::make_mut(&mut doc.numbering);
    let id = lists.add_list(ListKind::Legal);
    let letters = &mut lists.abstracts.last_mut().unwrap().levels[1];
    letters.format = NumFormat::LowerLetter;
    letters.text = "%2.".into();
    for &(i, depth) in depths {
        doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props.numbering = Some(NumRef::new(id, depth));
    }
    (doc, id)
}

#[test]
fn word_letter_lists_format_under_numbered_questions() {
    use skaf_docs_engine::io::{open_bytes, save_bytes};

    let (mut doc, id) = native_letter_list(
        "What is this?\nFirst\nSecond\nThird\nWhat is next?\nYes\nNo\nYour registration",
        &[(0, 0), (1, 1), (2, 1), (3, 1), (4, 0), (5, 1), (6, 1)],
    );
    Arc::make_mut(&mut doc.numbering).nums.iter_mut().find(|list| list.id == id).unwrap().start_overrides.push((0, 1));
    let mut session = Session::new(doc);
    for scope in ["selection", "manual"] {
        let start = if scope == "manual" { 1 } else { 0 };
        session.sel = Selection::new(anchor(start, 0), anchor(4, 0));
        let preview = report(&mut session, scope, "stacked");
        assert_eq!(preview["items"][0]["choices"], json!(["a. First", "b. Second", "c. Third"]));
        assert_eq!(preview["items"][0]["status"], "stacked");
        session.run("para.formatExamChoices", &args(&preview, scope, "stacked", &[])).unwrap();
        assert_eq!(raw_block(&session.doc, 1).unwrap().props.numbering, Some(NumRef::new(id, 1)));
    }
    let preview = report(&mut session, "all", "auto");
    assert_eq!(preview["items"][0]["question"], "What is this?");
    assert_eq!(preview["items"][0]["choices"], json!(["a. First", "b. Second", "c. Third"]));
    assert_eq!(preview["items"][0]["columns"], 3, "{preview}");
    assert_eq!(preview["items"][1]["choices"], json!(["a. Yes", "b. No"]));
    session.run("para.formatExamChoices", &args(&preview, "all", "auto", &[4])).unwrap();
    assert_eq!(session.layout().paragraph_label_at(&anchor(3, 0), 0), Some("a."));
    let remaining = report(&mut session, "all", "auto");
    assert_eq!(remaining["items"][0]["changed"], false);
    assert_eq!(remaining["items"][1]["choices"], preview["items"][1]["choices"]);
    session.run("para.formatExamChoices", &args(&remaining, "all", "auto", &[])).unwrap();
    assert_eq!(texts(&session), ["What is this?", "a. First\tb. Second\tc. Third", "What is next?", "a. Yes\tb. No", "Your registration"]);
    for (i, marker) in [(0, "1."), (2, "2.")] {
        assert_eq!(session.layout().paragraph_label_at(&anchor(i, 0), 0), Some(marker));
    }
    let bytes = save_bytes("Exam.docx", &session.doc).unwrap();
    let mut reopened = Session::new(open_bytes("Exam.docx", &bytes).unwrap());
    let repeated = report(&mut reopened, "all", "auto");
    assert_eq!(repeated["items"][0]["choices"], preview["items"][0]["choices"]);
    assert_eq!(repeated["items"][1]["choices"], preview["items"][1]["choices"]);
    assert!(repeated["items"].as_array().unwrap().iter().all(|item| item["changed"] == false));
}

#[test]
fn word_letter_lists_keep_numbers_in_later_items() {
    let (mut doc, id) = native_letter_list("What is this?\nFirst\nSecond\nSome other text\nA later list item", &[(0, 0), (1, 1), (2, 1), (4, 1)]);
    let lists = Arc::make_mut(&mut doc.numbering);
    let mut continued = lists.num(id).unwrap().clone();
    continued.id += 1;
    doc.para_mut(StoryRef::Body, &Path::top(4)).unwrap().props.numbering = Some(NumRef::new(continued.id, 1));
    Arc::make_mut(&mut doc.numbering).nums.push(continued);
    let mut session = Session::new(doc.clone());
    let mut request = json!({ "layout": "columns", "columns": 2 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"][0]["status"], "stacked");
    assert_eq!(preview["items"][0]["choices"], json!(["a. First", "b. Second"]));
    request["revision"] = preview["revision"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(session.layout().paragraph_label_at(&anchor(4, 0), 0), Some("c."));

    let mut doc = doc;
    let lists = Arc::make_mut(&mut doc.numbering);
    lists.nums.iter_mut().find(|list| list.id == id).unwrap().start_overrides.push((1, 2));
    let mut session = Session::new(doc);
    let preview = report(&mut session, "all", "auto");
    assert_eq!(preview["items"][0]["status"], "skipped");
}

#[test]
fn column_layout_replaces_trailing_tabs_from_native_choice_paragraphs() {
    use skaf_docs_engine::io::{open_bytes, save_bytes};

    let (doc, _) =
        native_letter_list("What is the carrying amount?\n₱216,000\t\n₱228,000\t\n₱252,000\t\n₱240,000", &[(0, 0), (1, 1), (2, 1), (3, 1), (4, 1)]);
    let mut session = Session::new(doc);
    let mut request = json!({ "layout": "columns", "columns": 2 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"][0]["columns"], 2, "{preview}");
    assert_eq!(preview["items"][0]["choice_order"], json!([0, 2, 1, 3]));
    request["revision"] = preview["revision"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(texts(&session), ["What is the carrying amount?", "a. ₱216,000\tc. ₱252,000", "b. ₱228,000\td. ₱240,000"]);
    let bytes = save_bytes("Exam.docx", &session.doc).unwrap();
    let mut reopened = Session::new(open_bytes("Exam.docx", &bytes).unwrap());
    let repeated = reopened.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(repeated["items"][0]["columns"], 2);
    assert_eq!(repeated["items"][0]["changed"], false);
}

#[test]
fn bullet_formatter_skips_partial_and_nested_groups_and_ordered_lists() {
    let build = |kind, depths: &[u8]| {
        let mut doc = Document::from_text("1. Which?\nOne\nTwo\nThree\nFour\nEnd");
        let id = Arc::make_mut(&mut doc.numbering).add_list(kind);
        for (i, &depth) in depths.iter().enumerate() {
            doc.para_mut(StoryRef::Body, &Path::top(i + 1)).unwrap().props.numbering = Some(NumRef::new(id, depth));
        }
        Session::new(doc)
    };
    let mut session = build(ListKind::Bullet, &[0, 0, 0, 0]);
    for (scope, start, end) in [("selection", 0, 3), ("manual", 1, 3), ("manual", 2, 5)] {
        session.sel = Selection::new(anchor(start, 0), anchor(end, 0));
        assert_eq!(report(&mut session, scope, "auto")["items"][0]["status"], "skipped");
    }
    for mut session in [build(ListKind::Bullet, &[0, 0, 1, 1]), build(ListKind::Legal, &[0, 0, 0, 0])] {
        assert_eq!(report(&mut session, "all", "auto")["items"][0]["status"], "skipped");
    }
}

#[test]
fn picture_bullets_keep_their_native_list_when_columns_are_requested() {
    let mut doc = Document::from_text("1. Which?\nOne\nTwo");
    let numbers = Arc::make_mut(&mut doc.numbering);
    let id = numbers.add_list(ListKind::Bullet);
    numbers.abstracts.last_mut().unwrap().levels[0].picture = Some(1);
    let reference = NumRef::new(id, 0);
    for i in 1..=2 {
        doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props.numbering = Some(reference);
    }
    let mut session = Session::new(doc);
    let mut request = json!({ "layout": "columns", "columns": 2 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"][0]["status"], "stacked");
    assert_eq!(preview["items"][0]["choices"], json!(["• One", "• Two"]));
    request["revision"] = preview["revision"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(texts(&session), ["1. Which?", "One", "Two"]);
    assert!((1..=2).all(|i| raw_block(&session.doc, i).unwrap().props.numbering == Some(reference)));
}

#[test]
fn a_valid_prefix_does_not_hide_incomplete_choices() {
    for invalid in ["a) One", "a) One\nb) Two\nd) Four", "a) One\tb) Two\tc)   ", "a) One\nb) Two\nb) Duplicate", "a) One\nb) Two\n\nc) Three"] {
        let mut session = Session::new(Document::from_text(&format!("1. Which?\n{invalid}")));
        let preview = report(&mut session, "all", "auto");
        assert_eq!(preview["items"][0]["status"], "skipped", "{invalid:?}");
    }
    let mut session = Session::new(Document::from_text("a) One\nb) Two\nc) Three"));
    session.sel = Selection::new(anchor(0, 0), anchor(1, "b) Two".len()));
    assert_eq!(report(&mut session, "manual", "auto")["items"][0]["status"], "skipped");
}

#[test]
fn single_question_preview_is_bound_to_its_target_and_remaps_selection() {
    let mut session = Session::new(Document::from_text(TWO_QUESTIONS));
    session.sel = Selection::new(anchor(6, "d) The fourth answer".len()), anchor(0, 0));
    let before = session.doc.body[2..].to_vec();
    let mut request = json!({ "scope": "selection", "layout": "stacked", "only": 0 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"].as_array().unwrap().len(), 1);
    request["revision"] = preview["revision"].clone();
    request["selection"] = preview["selection"].clone();
    request["only"] = json!(2);
    assert!(session.run("para.formatExamChoices", &request).is_err());
    request["only"] = json!(0);
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(session.doc.body[5..], before);
    assert_eq!(session.sel, Selection::new(anchor(9, "d) The fourth answer".len()), anchor(0, 0)));

    session.run("edit.undo", &json!({})).unwrap();
    session.sel = Selection::new(anchor(1, "a) ₱1\tb) ₱2\tc) ₱3\td) ₱4".len()), anchor(0, 0));
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    request["revision"] = preview["revision"].clone();
    request["selection"] = preview["selection"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(session.sel, Selection::new(anchor(4, "d)\t₱4".len()), anchor(0, 0)));
}

#[test]
fn stacked_question_reflows_with_the_visible_selection_in_both_scopes() {
    let original = "  16. Which amount applies?\na) 78,000\nb) 73,000\nc) 90,000\nd) 81,000  \n17. Next question?";
    for scope in ["selection", "manual"] {
        let mut doc = Document::from_text(original);
        for id in 1..=4 {
            let p = doc.para_mut(StoryRef::Body, &Path::top(id)).unwrap();
            p.props.indent_left = Some(12.);
            p.props.keep_lines = Some(true);
            p.props.space_after = Some(if id == 4 { 4.5 } else { 0. });
            p.mark.font = Some("Courier New".into());
            p.mark.size = Some(9.);
        }
        let mut session = Session::new(doc);
        let mut params = json!({"scope":scope, "layout":"columns", "columns":2});
        session.sel = Selection::new(anchor(4, "d) 81,000".len()), anchor(0, 2));
        let preview = session.run("para.previewExamChoices", &params).unwrap();
        assert_eq!(preview["items"][0]["columns"], 2, "{scope}: {preview}");
        params["revision"] = preview["revision"].clone();
        params["selection"] = preview["selection"].clone();
        let stem = session.doc.body[0].clone();
        session.run("para.formatExamChoices", &params).unwrap();
        assert_eq!(&texts(&session)[1..], ["a) 78,000\tc) 90,000", "b) 73,000\td) 81,000  ", "17. Next question?"]);
        if scope == "manual" {
            assert_eq!(session.doc.body[0], stem);
        }
        session.run("edit.undo", &json!({})).unwrap();
        session.sel = Selection::new(anchor(0, 2), anchor(4, "d) 81,00".len()));
        let incomplete = session.run("para.previewExamChoices", &params).unwrap();
        assert_eq!(incomplete["items"][0]["status"], "skipped");
    }
}

#[test]
fn manual_selection_formats_unrecognized_questions_without_editing_adjacent_text() {
    let selected = "a) One\tb) Two\tc) Three\td) Four";
    let original = format!("An unnumbered prompt\n{selected}\nUnrelated text");
    let mut session = Session::new(Document::from_text(&original));
    assert_eq!(report(&mut session, "all", "auto")["items"], json!([]));
    session.sel = Selection::new(anchor(1, 0), anchor(2, 0));
    let mut request = json!({ "scope": "manual", "layout": "columns", "columns": 2 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"][0]["question"], "Selected answer choices");
    assert_eq!(preview["items"][0]["id"], 1);
    assert_eq!(preview["items"][0]["columns"], 2);
    request["revision"] = preview["revision"].clone();
    request["selection"] = preview["selection"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    assert_eq!(texts(&session), ["An unnumbered prompt", "a) One\tc) Three", "b) Two\td) Four", "Unrelated text"]);
    session.sel = Selection::new(anchor(1, 1), anchor(2, "b) Two\td) Four".len()));
    let partial = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(partial["items"][0]["status"], "skipped");
    assert!(partial["items"][0]["columns"].is_null());
}

#[test]
fn manual_formatting_preserves_unlabeled_choices_in_both_directions() {
    let mut session = Session::new(Document::from_text("Prompt\nOne\nTwo\nThree\nFour\nNew prompt"));
    session.sel = Selection::new(anchor(1, 0), anchor(4, "Four".len()));
    let mut params = json!({ "scope": "manual", "layout": "columns", "columns": 3 });
    let preview = session.run("para.previewExamChoices", &params).unwrap();
    assert_eq!(preview["items"][0]["choices"], json!(["One", "Two", "Three", "Four"]));
    assert_eq!(preview["items"][0]["columns"], 3);
    params["revision"] = preview["revision"].clone();
    params["selection"] = preview["selection"].clone();
    session.run("para.formatExamChoices", &params).unwrap();
    assert_eq!(texts(&session), ["Prompt", "One\tTwo\tThree", "Four", "New prompt"]);
    session.sel = Selection::new(anchor(1, 0), anchor(2, "Four".len()));
    let preview = session.run("para.previewExamChoices", &params).unwrap();
    assert_eq!(preview["items"][0]["changed"], false);
    params["layout"] = json!("stacked");
    let stacked = session.run("para.previewExamChoices", &params).unwrap();
    params["revision"] = stacked["revision"].clone();
    params["selection"] = stacked["selection"].clone();
    session.run("para.formatExamChoices", &params).unwrap();
    assert_eq!(texts(&session), ["Prompt", "One", "Two", "Three", "Four", "New prompt"]);
}

#[test]
fn questions_with_table_choices_are_reported_without_mutating_the_table() {
    let mut doc = Document::from_text("1. Which choice?\nUnrelated paragraph");
    let mut table = doc::Table::new(1, 4, 200.);
    for (cell, answer) in table.rows[0].cells.iter_mut().zip(["a) One", "b) Two", "c) Three", "d) Four"]) {
        cell.blocks = Document::from_text(answer).body;
    }
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table.clone())).unwrap();
    let mut session = Session::new(doc);
    let preview = report(&mut session, "all", "auto");
    assert_eq!(preview["items"][0]["status"], "skipped");
    assert!(preview["items"][0]["reason"].as_str().unwrap().contains("in a table"));
    session.run("para.formatExamChoices", &args(&preview, "all", "auto", &[])).unwrap();
    assert_eq!(session.doc.body[1].as_table(), Some(&table));
    assert_eq!(session.undo_depth(), 0);
}

#[test]
fn complex_or_long_choices_fall_back_and_keep_manual_line_breaks() {
    let mut doc = Document::from_text("1. Which option applies?\na) First sentence.\nb) Another answer\nc) Third answer\nd) Fourth answer");
    let answer = doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
    let continuation = "\nA second sentence adds an explanation.";
    answer.insert_text(answer.len(), continuation, &CharProps { italic: Some(true), ..CharProps::default() }).unwrap();
    let mut session = Session::new(doc);
    let mut request = json!({ "layout": "columns", "columns": 2 });
    let preview = session.run("para.previewExamChoices", &request).unwrap();
    assert_eq!(preview["items"][0]["status"], "stacked");
    assert_eq!(preview["items"][0]["columns"], 1);
    assert!(preview["items"][0]["reason"].as_str().unwrap().contains("does not fit"));
    request["revision"] = preview["revision"].clone();
    session.run("para.formatExamChoices", &request).unwrap();
    let answer = raw_block(&session.doc, 1).unwrap();
    assert_eq!(answer.text, format!("a)\tFirst sentence.{continuation}"));
    assert_eq!(answer.props_of_char(answer.text.find('\n').unwrap() + 1).italic, Some(true));
    assert_eq!(report(&mut session, "all", "auto")["items"][0]["columns"], 1);
}

#[test]
fn skips_ambiguous_groups_and_stops_at_incomplete_selection() {
    let mut session = Session::new(Document::from_text(
        "1. Outline\na) One\nb) Two\nc) Three\nd) Four\n2. Missing?\na) One\nb) Two\nd) Four\n3. Missing?\na) One\nb) Two\nc) Three\nd) Four\nf) Six",
    ));
    let preview = report(&mut session, "all", "auto");
    assert_eq!(preview["items"].as_array().unwrap().len(), 3);
    assert!(preview["items"].as_array().unwrap().iter().all(|item| item["status"] == "skipped"));
    session.sel = Selection::new(anchor(0, 2), anchor(4, "d) Four".len()));
    let preview = report(&mut session, "selection", "stacked");
    assert_eq!(preview["items"][0]["status"], "skipped");
    assert!(preview["items"][0]["reason"].as_str().unwrap().contains("selection"));
    session.sel = Selection::new(anchor(0, 0), anchor(4, "d) Four".len()));
    let preview = report(&mut session, "selection", "stacked");
    assert_eq!(preview["items"][0]["status"], "stacked");
    let request = args(&preview, "selection", "stacked", &[]);
    session.sel = Selection::caret(anchor(0, 0));
    assert!(session.run("para.formatExamChoices", &request).unwrap_err().to_string().contains("selection changed"));
    assert_eq!(session.undo_depth(), 0);
}

#[test]
fn rejects_a_stale_preview_after_an_edit_and_keeps_tracking_safe() {
    let mut session = Session::new(Document::from_text(TWO_QUESTIONS));
    let preview = report(&mut session, "all", "auto");
    session.run("text.insert", &json!({"text": "Updated "})).unwrap();
    let doc = session.doc.clone();
    let undo = session.undo_depth();
    assert!(session.run("para.formatExamChoices", &args(&preview, "all", "auto", &[])).unwrap_err().to_string().contains("document changed"));
    assert_eq!(session.doc, doc);
    assert_eq!(session.undo_depth(), undo);

    let mut tracked = Document::from_text(TWO_QUESTIONS);
    tracked.settings.track_changes = true;
    let preview = report(&mut Session::new(tracked), "all", "auto");
    assert!(preview["items"].as_array().unwrap().iter().all(|item| item["status"] == "skipped"));
}

#[test]
fn changes_before_a_bookmark_and_table_leave_those_anchors_intact() {
    let mut session = Session::new(Document::from_text("1. How much?\na) ₱1\tb) ₱2\tc) ₱3\td) ₱4\nAfter the questions"));
    session.run("caret.set", &json!({"pos":anchor(2, 0)})).unwrap();
    session.run("insert.bookmark", &json!({"name":"AfterExam"})).unwrap();
    let table = doc::Table::new(1, 1, 120.);
    session.doc.insert_block(StoryRef::Body, &Path::top(2), Block::Grid(table.clone())).unwrap();
    let preview = report(&mut session, "all", "stacked");
    session.run("para.formatExamChoices", &args(&preview, "all", "stacked", &[])).unwrap();
    assert_eq!(session.doc.body[5].as_table(), Some(&table));
    let bookmarks = session.doc.bookmarks();
    assert_eq!(bookmarks.len(), 1);
    assert_eq!(bookmarks[0].0, "AfterExam");
    assert_eq!(bookmarks[0].1.path, Path::top(6));
    assert_eq!(session.doc.body[6].as_para().unwrap().plain_text(), "After the questions");
}

#[test]
fn answer_styles_do_not_turn_options_into_extra_questions() {
    let mut doc = Document::from_text(TWO_QUESTIONS);
    for i in 3..doc.body.len() {
        doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props.style = Some("ExamChoice".into());
    }
    let preview = report(&mut Session::new(doc), "all", "stacked");
    assert_eq!(preview["items"].as_array().unwrap().len(), 2);
}

#[test]
fn only_flow_affecting_floats_in_the_same_page_group_prevent_compact_rows() {
    use doc::{
        SectionProps,
        para::{Float, InlineObject, Wrap},
        section::SectionStart,
    };

    let with_float = |wrap, start| {
        let mut doc = Document::from_text("Diagram\n1. What fits?\na) 1\nb) 2\nc) 3\nd) 4");
        let preceding = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        preceding.section = Some(Box::new(SectionProps::default()));
        preceding
            .insert_object(
                0,
                InlineObject::Image {
                    media: "diagram".into(),
                    ole: None,
                    float: Float { wrap, ..Float::default() },
                    w: 15.,
                    h: 15.,
                    fx: Default::default(),
                    crop: [0.; 4],
                    alt: String::new(),
                },
                &CharProps::default(),
            )
            .unwrap();
        doc.last_section.start = start;
        report(&mut Session::new(doc), "all", "auto")["items"][0]["status"].clone()
    };
    assert_eq!(with_float(Wrap::Square, SectionStart::NextPage), "compact");
    assert_eq!(with_float(Wrap::BehindText, SectionStart::Continuous), "compact");
    assert_eq!(with_float(Wrap::Square, SectionStart::Continuous), "stacked");
}
