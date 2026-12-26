use std::{collections::HashSet, sync::Arc};

use serde_json::{Value, json};
use skaf_docs_model::{
    Document, Path, Pos, StoryRef,
    control::{ControlKind, ControlRange},
    props::{Rgb, TextColor},
    styles::{Style, StyleKind},
};

use super::*;
use crate::Selection;

const BODY: StoryRef = StoryRef::Body;

fn command(editor: &mut Session, id: &str, inputs: Value) -> Value {
    editor.run(id, &inputs).unwrap_or_else(|error| panic!("{id} failed: {error}"))
}

fn type_text(editor: &mut Session, input: &str) {
    command(editor, "text.insert", json!({"text":input}));
}

fn body(editor: &Session) -> String {
    editor.doc.plain_text(BODY)
}

fn open_text_box() -> Session {
    let mut editor = Session::new(Document::from_text("City: "));
    command(&mut editor, "caret.docEnd", json!({}));
    command(&mut editor, "developer.plainText", json!({"tag":"city","title":"City"}));
    editor
}

fn active(editor: &Session) -> ControlRange {
    editor.doc.control_at(&editor.sel.drag.end).unwrap()
}

fn text_style(editor: &Session) -> Option<&str> {
    let point = active(editor).content_start();
    editor.doc.para_at(&point).unwrap().props_of_char(point.off).style.as_deref()
}

#[test]
fn calendar_accepts_valid_dates_and_formats_independent_of_suffix() {
    for (input, date) in [
        ("2032-02-29", Some((2032, 2, 29))),
        (" 2032-02-29T12:45:00Z ", Some((2032, 2, 29))),
        ("2025-02-29", None),
        ("0000-01-01", None),
        ("2026-+1-01", None),
        ("2026-01-+1", None),
        ("2026-02-3é", None),
        ("+026-01-01", None),
        ("-026-01-01", None),
        ("20x6-1-1", None),
        ("é", None),
    ] {
        assert_eq!(parse_date(input), date, "{input}");
    }
    assert_eq!(format_date_value("dddd, MMMM d, yyyy", 2024, 2, 29), "Thursday, February 29, 2024");
    assert_eq!(format_date_value("M/d/yyyy", 1970, 1, 1), "1/1/1970");
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(crate::cmd::civil_from_days(days_from_civil(2000, 3, 1)), (2000, 3, 1));
}

#[test]
fn proleptic_calendar_works_outside_chronos_representable_years() {
    let leap_day = days_from_civil(2400, 2, 29);
    for cycle in [-701, -403, 760, 973] {
        let year = 2400 + cycle * 400;
        let days = leap_day + cycle * 146_097;
        assert_eq!(days_from_civil(year, 2, 29), days);
        assert_eq!(crate::cmd::civil_from_days(days), (year, 2, 29));
        assert_eq!(days_in_month(year, 2), 29);
        assert_eq!(days_in_month(year + 1, 2), 28);
    }
    for bound in [i64::MIN, i64::MAX] {
        assert_eq!(days_from_civil(bound, 12, 31), 0);
        assert_eq!(days_in_month(bound, 10), 31);
    }
}

#[test]
fn placeholder_replacement_uses_the_controls_run_style() {
    let known_names = [("Feldplatzhalter", "Placeholder Text"), ("ReserveTexte", "Texte de réserve")];
    for ((id, name), replacement) in known_names.into_iter().zip([Some("Answer"), None]) {
        let mut editor = Session::new(Document::new());
        let styles = &mut Arc::make_mut(&mut editor.doc.styles).styles;
        styles.push(Style {
            id: id.into(),
            name: name.into(),
            kind: StyleKind::Character,
            chr: CharProps { color: Some(TextColor::explicit(Rgb(110, 110, 110))), ..Default::default() },
            ..Default::default()
        });
        styles.push(Style {
            id: "Answer".into(),
            name: "Answer".into(),
            kind: StyleKind::Character,
            chr: CharProps { bold: Some(true), ..Default::default() },
            ..Default::default()
        });
        command(&mut editor, "developer.plainText", json!({"tag":"answer"}));
        let range = active(&editor);
        if name == "Placeholder Text" {
            assert_eq!(text_style(&editor), Some(id));
            assert_eq!(editor.doc.styles.styles.iter().filter(|style| style.name == name).count(), 1);
        } else {
            editor.doc.format_range(&range.content_start(), &range.end, &|props| props.style = Some(id.into())).unwrap();
        }
        editor.doc.control_mut(&range.start).unwrap().run_props =
            replacement.map(|style| CharProps { style: Some(style.into()), ..Default::default() });
        let mut inside = range.content_start();
        inside.off += 1;
        command(&mut editor, "caret.set", json!({"pos":inside}));
        type_text(&mut editor, "Dublin");
        assert_eq!(text_style(&editor), replacement);
        assert_eq!(body(&editor), "Dublin");
    }
}

#[test]
fn control_line_policy_applies_to_typed_paragraphs_and_soft_breaks() {
    for allowed in [false, true] {
        let mut editor = open_text_box();
        command(&mut editor, "developer.properties", json!({"multiLine":allowed}));
        command(&mut editor, "text.insert", json!({"text":"North\rSouth","raw":true}));
        assert_eq!(editor.doc.body.len(), if allowed { 2 } else { 1 });
        assert_eq!(active(&editor).control.tag, "city");

        let mut editor = open_text_box();
        command(&mut editor, "developer.properties", json!({"multiLine":allowed}));
        type_text(&mut editor, "North");
        command(&mut editor, "text.lineBreak", json!({}));
        type_text(&mut editor, "South");
        let text = editor.doc.para(BODY, &Path::top(0)).unwrap().plain_text();
        assert_eq!(text.matches('\n').count(), usize::from(allowed));
        assert!(text.contains("North") && text.contains("South"));
    }
}

#[test]
fn editing_a_placeholder_keeps_undo_and_round_trip_behavior() {
    let mut editor = open_text_box();
    let info = command(&mut editor, "developer.control", json!({}));
    let expected = format!("City: {}", info["placeholder"].as_str().unwrap());
    assert_eq!(info["type"], "plainText");
    assert_eq!(info["showingPlaceholder"], true);
    assert_eq!(body(&editor), expected);
    command(&mut editor, "caret.right", json!({}));
    type_text(&mut editor, "O");
    type_text(&mut editor, "slo");
    assert_eq!(body(&editor), "City: Oslo");
    assert_eq!(text_style(&editor), None);
    let info = command(&mut editor, "developer.control", json!({}));
    assert_eq!(info["showingPlaceholder"], false);
    assert_eq!(info["text"], "Oslo");
    command(&mut editor, "text.newParagraph", json!({}));
    assert_eq!(editor.doc.body.len(), 1);
    for _ in 0..4 {
        command(&mut editor, "text.backspace", json!({}));
    }
    assert_eq!(body(&editor), expected);
    assert!(active(&editor).control.showing_placeholder);
    command(&mut editor, "text.backspace", json!({}));
    assert_eq!(body(&editor), expected);
    assert_eq!(editor.doc.control_ranges(BODY).len(), 1);
    for _ in 0..3 {
        command(&mut editor, "edit.undo", json!({}));
    }
    assert_eq!(body(&editor), "City: Os");
    let saved = skaf_docs_docx::write(&editor.doc).unwrap();
    let opened = skaf_docs_docx::read(&saved).unwrap();
    assert_eq!(opened.control_ranges(BODY)[0].control.tag, "city");
}

#[test]
fn checkbox_edit_and_delete_locks_have_separate_effects() {
    let mut editor = Session::new(Document::new());
    command(&mut editor, "developer.checkBox", json!({"tag":"done"}));
    assert_eq!(body(&editor), "☐");
    type_text(&mut editor, "✓");
    assert_eq!(body(&editor), "✓☐");
    command(&mut editor, "edit.undo", json!({}));
    let range = editor.doc.control_ranges(BODY).remove(0);
    editor.sel = Selection::new(range.content_start(), range.markers.end);
    assert!(editor.run("text.insert", &json!({"text":"x"})).is_err());
    assert_eq!(command(&mut editor, "developer.toggleCheckBox", json!({}))["checked"], true);
    assert_eq!(body(&editor), "☒");
    assert!(matches!(active(&editor).control.kind, ControlKind::CheckBox { checked: true, .. }));
    command(&mut editor, "developer.properties", json!({"control":"done","lockEdit":true}));
    assert!(editor.run("developer.toggleCheckBox", &json!({"control":"done"})).is_err());
    assert_eq!(body(&editor), "☒");
    command(&mut editor, "developer.properties", json!({"control":"done","lockEdit":false,"lockDelete":true}));
    command(&mut editor, "select.all", json!({}));
    let before = editor.doc.clone();
    assert!(editor.run("text.delete", &json!({})).is_err());
    assert!(editor.status.contains("can't be deleted"));
    assert_eq!(editor.doc, before);
    command(&mut editor, "developer.properties", json!({"control":"done","lockDelete":false}));
    command(&mut editor, "select.all", json!({}));
    command(&mut editor, "text.delete", json!({}));
    assert!(editor.doc.control_ranges(BODY).is_empty());
}

fn with_selected_match() -> Session {
    let mut editor = Session::new(Document::from_text("red red"));
    command(&mut editor, "edit.find", json!({"text":"red"}));
    command(&mut editor, "developer.richText", json!({"tag":"first"}));
    assert_eq!(body(&editor), "red red");
    editor
}

#[test]
fn replacement_checks_every_match_before_recording_changes() {
    for tracks in [false, true] {
        let mut editor = with_selected_match();
        command(&mut editor, "developer.properties", json!({"control":"first","lockEdit":true}));
        editor.doc.settings.track_changes = tracks;
        let baseline = (editor.doc.clone(), editor.sel.clone(), editor.undo_depth());
        let refused = editor.run("edit.replaceAll", &json!({"text":"red","with":"blue"}));
        assert!(refused.is_err());
        assert!(editor.status.contains("can't be edited"));
        assert_eq!((&editor.doc, &editor.sel, editor.undo_depth()), (&baseline.0, &baseline.1, baseline.2));
    }
}

#[test]
fn replacement_can_rewrite_content_inside_a_delete_protected_control() {
    let mut editor = with_selected_match();
    command(&mut editor, "developer.properties", json!({"control":"first","lockDelete":true}));
    let original = editor.doc.clone();
    let result = editor.run("edit.replaceAll", &json!({"text":"^gred^g","with":"blue"}));
    assert!(result.is_err());
    assert!(editor.status.contains("can't be deleted"));
    assert_eq!(editor.doc, original);
    let result = command(&mut editor, "edit.replaceAll", json!({"text":"red","with":"blue"}));
    assert_eq!(result["replaced"], 2);
    assert_eq!(body(&editor), "blue blue");
    assert_eq!(editor.doc.control_ranges(BODY).len(), 1);
    command(&mut editor, "edit.undo", json!({}));
    assert_eq!(editor.doc, original);
}

#[test]
fn form_controls_reopen_with_values_and_consistent_repeating_ids() {
    let mut editor = Session::new(Document::new());
    command(&mut editor, "developer.dropDown", json!({"tag":"colour","items":["White",{"display":"Green","value":"G"}]}));
    assert_eq!(command(&mut editor, "developer.chooseItem", json!({"control":"colour","value":"G"}))["display"], "Green");
    type_text(&mut editor, " until ");
    command(&mut editor, "developer.datePicker", json!({"tag":"expiry","format":"yyyy-MM-dd"}));
    command(&mut editor, "developer.setDate", json!({"control":"expiry","date":"2032-11-09"}));
    assert_eq!(body(&editor), "Green until 2032-11-09");
    assert!(editor.run("developer.setDate", &json!({"control":"expiry","date":"2032-02-30"})).is_err());
    command(&mut editor, "text.newParagraph", json!({}));
    type_text(&mut editor, "Remarks");
    command(&mut editor, "select.all", json!({}));
    command(&mut editor, "developer.richText", json!({"tag":"card"}));
    let start = editor.doc.control_ranges(BODY).into_iter().find(|range| range.control.tag == "card").unwrap().markers.start;
    editor.doc.control_mut(&start).unwrap().id = Some(1_000_004);
    command(&mut editor, "developer.repeatingSection", json!({}));

    let bytes = skaf_docs_docx::write(&editor.doc).unwrap();
    let restored = skaf_docs_docx::read(&bytes).unwrap();
    assert_eq!(restored.plain_text(BODY), body(&editor));
    let mut ids = HashSet::new();
    let kinds: HashSet<_> = restored
        .control_ranges(BODY)
        .into_iter()
        .map(|range| {
            assert!(ids.insert(range.control.id.unwrap()));
            (range.control.kind.name(), range.control.block)
        })
        .collect();
    assert_eq!(
        kinds,
        HashSet::from([("dropDown", false), ("date", false), ("richText", true), ("repeatingSection", true), ("repeatingSectionItem", true)])
    );
}

#[test]
fn invalid_initial_date_leaves_content_and_selection_available() {
    let mut editor = Session::new(Document::from_text("Keep this"));
    editor.sel = Selection::new(Pos::new(BODY, Path::top(0), 0), Pos::new(BODY, Path::top(0), "Keep this".len()));
    let selection = editor.sel.clone();
    assert!(editor.run("developer.datePicker", &json!({"date":"2099-02-29"})).is_err());
    assert_eq!(editor.sel, selection);
    assert_eq!(body(&editor), "Keep this");
    assert!(editor.doc.control_ranges(BODY).is_empty());
}
