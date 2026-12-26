use super::*;
use skaf_docs_model::control::{ContentControl, ControlKind, ControlLock, ListItem};

fn control(file: &mut Session, phrase: &str, kind: &str, details: Value) {
    select(file, phrase);
    run(file, &format!("developer.{kind}"), details);
}

#[test]
fn forms_keep_fields_while_allowing_value_changes_and_navigation() {
    let mut file = editor("Request:\nChoose a department\nEnter initials\nArchive");
    control(&mut file, "Choose a department", "dropDown", json!({"tag":"dept","items":["Operations","Finance"]}));
    control(&mut file, "Enter initials", "plainText", json!({"tag":"initials"}));
    let end = file.doc.end_of(StoryRef::Body);
    file.sel = Selection::caret(end);
    run(&mut file, "developer.plainText", json!({"tag":"empty"}));
    assert_eq!(state(&file)["formFields"], 3);

    assert_eq!(crate::cmd::controls::insertion_ids().count(), 9);
    let design = crate::cmd::controls::insertion_ids().chain(["developer.removeControl", "developer.properties"]);
    for verb in design.clone() {
        assert!(file.registry.get(verb).is_some(), "{verb} must be registered");
        assert!(file.why_disabled(verb).is_none());
    }
    protect(&mut file, "forms");
    assert_eq!(state(&file)["formFields"], 3);
    let mut controls = file.doc.control_ranges(StoryRef::Body);
    controls.sort_by(|a, b| a.start.cmp(&b.start));
    let mut from = file.doc.start_of(StoryRef::Body);
    for range in controls.iter().chain(controls.first()) {
        let (start, end) = next_region(&file, &from).unwrap();
        assert_eq!((start, end.clone()), (range.content_start(), range.end.clone()));
        from = end;
    }
    run(&mut file, "developer.chooseItem", json!({"control":"dept","value":"Finance"}));
    select(&mut file, "Enter initials");
    run(&mut file, "text.insert", json!({"text":"JN"}));
    let blank = file.doc.control_ranges(StoryRef::Body).into_iter().find(|range| range.control.tag == "empty").unwrap();
    file.sel = Selection::caret(blank.content_start());
    run(&mut file, "text.insert", json!({"text":"Ada"}));
    assert!(visible(&file).contains("\nFinance\nJN\nArchiveAda"));
    for verb in design {
        assert!(file.why_disabled(verb).unwrap().contains("stop protection"), "{verb}");
        blocked(&mut file, &[(verb, json!({"control":"dept","tag":"other"}))]);
    }
    select(&mut file, "Archive");
    blocked(&mut file, &[("text.insert", json!({"text":"Discard"})), ("format.bold", json!({}))]);
    stop(&mut file);
    run(&mut file, "developer.removeControl", json!({"control":"dept"}));
    assert_eq!(state(&file)["formFields"], 2);
    protect(&mut file, "readOnly");
    assert!(next_region(&file, &file.doc.start_of(StoryRef::Body)).is_none());
}

#[test]
fn content_locked_fields_and_nested_content_stay_frozen() {
    let mut file = editor("Enter initials and seat number.");
    control(&mut file, "Enter initials and seat number.", "richText", json!({"tag":"section"}));
    control(&mut file, "seat number", "comboBox", json!({"tag":"seat","items":["A1","B2"]}));
    run(&mut file, "developer.properties", json!({"control":"seat","lockEdit":true,"lockDelete":true}));
    protect(&mut file, "forms");
    assert_eq!(state(&file)["formFields"], 1);
    select(&mut file, "initials");
    run(&mut file, "format.bold", json!({}));
    select(&mut file, "Enter");
    run(&mut file, "text.insert", json!({"text":"Initial"}));
    let seat = file.doc.control_ranges(StoryRef::Body).into_iter().find(|range| range.control.tag == "seat").unwrap();
    file.sel = Selection::new(seat.content_start(), seat.markers.end);
    blocked(
        &mut file,
        &[
            ("format.bold", json!({})),
            ("text.insert", json!({"text":"other"})),
            ("developer.chooseItem", json!({"control":"seat","value":"A1"})),
            ("developer.removeControl", json!({"control":"seat"})),
            ("developer.properties", json!({"control":"seat","lockEdit":false})),
            ("developer.properties", json!({"control":"seat","lockDelete":false})),
            ("developer.properties", json!({"control":"seat","title":"Other title"})),
        ],
    );
    stop(&mut file);
    run(&mut file, "developer.properties", json!({"control":"seat","lockEdit":false}));
    assert_eq!(state(&file)["formFields"], 2);
}

#[test]
fn empty_locked_field_keeps_its_properties_under_forms_protection() {
    let mut file = editor("Other writable field");
    control(&mut file, "writable", "richText", json!({"tag":"open"}));
    let at = file.doc.end_of(StoryRef::Body);
    let mut drop = ContentControl::new(ControlKind::DropDown { items: vec![ListItem::new("Blue".into(), "blue".into())], last_value: String::new() });
    drop.lock = ControlLock::ContentLocked;
    drop.tag = "color".into();
    let after = file.doc.insert_object(&at, InlineObject::ControlStart { control: Box::new(drop) }, &CharProps::default()).unwrap();
    file.doc.insert_object(&after, InlineObject::ControlEnd, &CharProps::default()).unwrap();
    protect(&mut file, "forms");
    assert_eq!(state(&file)["formFields"], 1);
    for property in ["lockEdit", "lockDelete"] {
        for value in [Value::Bool(false), Value::Bool(true), Value::Null] {
            let mut args = json!({"control":"color"});
            args[property] = value;
            blocked(&mut file, &[("developer.properties", args)]);
        }
    }
    blocked(&mut file, &[("developer.chooseItem", json!({"control":"color","value":"blue"}))]);
    // The transaction checks field design even when the control's visible text is empty.
    let original = file.doc.clone();
    let mut changed = original.clone();
    changed.control_mut(&at).unwrap().lock = ControlLock::Unlocked;
    assert!(!outside_unchanged(&original, &changed, ""));
}

#[test]
fn other_protection_modes_keep_control_attributes_but_freeze_lock_flags() {
    let mut file = editor("Name goes here");
    control(&mut file, "Name", "richText", json!({"tag":"name"}));
    run(&mut file, COMMAND, json!({"formatting":true}));
    run(&mut file, "developer.properties", json!({"control":"name","title":"Full name"}));
    assert_eq!(file.doc.control_ranges(StoryRef::Body)[0].control.title, "Full name");
    blocked(
        &mut file,
        &[
            ("developer.properties", json!({"control":"name","lockEdit":false})),
            ("developer.properties", json!({"control":"name","lockDelete":false})),
        ],
    );
    stop(&mut file);
    select(&mut file, "Name");
    run(&mut file, COMMAND, json!({"exception":"add"}));
    protect(&mut file, "readOnly");
    blocked(&mut file, &[("developer.properties", json!({"control":"name","lockEdit":true}))]);
    stop(&mut file);
    run(&mut file, "developer.properties", json!({"control":"name","lockEdit":true}));
    assert_eq!(file.doc.fillable_controls(), 0);
    protect(&mut file, "forms");
    blocked(&mut file, &[("text.insert", json!({"text":"Blocked"}))]);
}

#[test]
fn a_field_in_one_table_cell_does_not_allow_editing_its_neighbor() {
    let mut file = editor("Travel form");
    run(&mut file, "insert.table", json!({"rows":1,"cols":2}));
    run(&mut file, "text.insert", json!({"text":"Currency"}));
    run(&mut file, "text.tab", json!({}));
    run(&mut file, "text.insert", json!({"text":"Select"}));
    control(&mut file, "Select", "dropDown", json!({"tag":"currency","items":["EUR","USD"]}));
    protect(&mut file, "forms");
    run(&mut file, "developer.chooseItem", json!({"control":"currency","value":"EUR"}));
    assert!(visible(&file).contains("EUR"));
    select(&mut file, "Currency");
    blocked(&mut file, &[("text.insert", json!({"text":"Modified"}))]);
}

#[test]
fn orphan_content_controls_leave_their_surroundings_protected() {
    let mut file = editor("Heading\nOption\nClosing");
    control(&mut file, "Option", "dropDown", json!({"tag":"valid","items":["Open","Closed"]}));
    let caption = Pos::body(0, "Head".len());
    file.doc.insert_object(&caption, InlineObject::ControlEnd, &CharProps::default()).unwrap();
    let mut cursor = Pos::body(2, 0);
    for _ in 0..32 {
        let field = ContentControl::new(ControlKind::Text { multi_line: false });
        cursor = file.doc.insert_object(&cursor, InlineObject::ControlStart { control: Box::new(field) }, &CharProps::default()).unwrap();
    }
    protect(&mut file, "forms");
    assert_eq!(state(&file)["formFields"], 1);
    run(&mut file, "developer.chooseItem", json!({"control":"valid","value":"Closed"}));
    for phrase in ["ing", "Closing"] {
        select(&mut file, phrase);
        blocked(&mut file, &[("text.insert", json!({"text":"Written"}))]);
    }
}
