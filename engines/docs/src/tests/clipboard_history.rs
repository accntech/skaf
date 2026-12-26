use super::*;
use serde_json::Value;
use skaf_docs_model::Document;

fn editor(input: &str) -> Session {
    Session::new(Document::from_text(input))
}
fn act(edit: &mut Session, command: &str) -> Value {
    run(edit, command, json!({}))
}
fn select_text(edit: &mut Session, value: &str) {
    run(edit, "select.text", json!({"text":value}));
}
fn spike(edit: &Session) -> Option<String> {
    edit.building_blocks.get("Spike").map(|f| f.plain_text())
}

#[test]
fn spike_preserves_clipboard_and_formatting_and_can_paste_without_emptying() {
    let mut edit = editor("Rain then sun.\n");
    select_text(&mut edit, "then");
    act(&mut edit, "edit.copy");
    for value in ["Rain", "sun"] {
        select_text(&mut edit, value);
        if value == "Rain" {
            act(&mut edit, "format.bold");
        }
        act(&mut edit, "edit.spike");
    }
    let body = " then .\n";
    assert_eq!(text(&edit), body);
    assert_eq!(spike(&edit).as_deref(), Some("Rain\nsun\n"));
    assert_eq!((edit.clipboard_text.as_str(), edit.clip_history.len()), ("then", 1));
    act(&mut edit, "caret.docEnd");
    for count in 1..=2 {
        run(&mut edit, "insert.autoText", json!({"insert":"Spike"}));
        assert_eq!(spike(&edit).as_deref(), Some("Rain\nsun\n"));
        assert_eq!(text(&edit), format!("{body}{}", "Rain\nsun\n".repeat(count)));
    }
    assert!(bold_at(&edit, 1, 0));
    act(&mut edit, "edit.insertSpike");
    assert!(spike(&edit).is_none());
    assert_eq!(text(&edit), format!("{body}{}", "Rain\nsun\n".repeat(3)));
    assert!(matches!(edit.run("edit.insertSpike", &json!({})), Err(crate::CmdError::Disabled(_))));
    act(&mut edit, "edit.undo");
    assert_eq!(text(&edit), format!("{body}{}", "Rain\nsun\n".repeat(2)));
}

#[test]
fn spike_requires_a_selection_and_protection_applies_to_cut_and_insert() {
    let mut edit = editor("blue gold\n");
    assert!(matches!(edit.run("edit.spike", &json!({})), Err(crate::CmdError::Disabled(_))));
    assert_eq!(spike(&edit), None);
    assert_eq!(text(&edit), "blue gold\n");
    select_text(&mut edit, "blue");
    act(&mut edit, "edit.spike");
    assert_eq!(text(&edit), " gold\n");
    act(&mut edit, "edit.undo");
    assert_eq!(text(&edit), "blue gold\n");
    assert_eq!(spike(&edit).as_deref(), Some("blue\n"));
    act(&mut edit, "caret.docEnd");
    act(&mut edit, "edit.insertSpike");
    assert_eq!(text(&edit), "blue gold\nblue\n");
    act(&mut edit, "edit.undo");
    assert_eq!(text(&edit), "blue gold\n");

    let mut edit = editor("Heading locked.\nRecord below.\n");
    select_text(&mut edit, "Record below.");
    run(&mut edit, "review.restrict", json!({"exception":"add"}));
    run(&mut edit, "review.restrict", json!({"mode":"readOnly"}));
    select_text(&mut edit, "below");
    act(&mut edit, "edit.spike");
    assert_eq!(spike(&edit).as_deref(), Some("below\n"));
    let before = text(&edit);
    select_text(&mut edit, "locked");
    for command in ["edit.spike", "edit.insertSpike"] {
        assert!(edit.run(command, &json!({})).is_err());
        assert_eq!(text(&edit), before);
        assert_eq!(spike(&edit).as_deref(), Some("below\n"));
    }
}

fn previews(items: &Value) -> Vec<&str> {
    items.as_array().unwrap().iter().map(|entry| entry["preview"].as_str().unwrap()).collect()
}

#[test]
fn clipboard_pane_stores_unique_items_and_can_paste_one_or_all_as_a_single_edit() {
    let source = "oak elm ash";
    let mut edit = editor(source);
    for word in ["oak", "elm", "ash", "ash"] {
        select_text(&mut edit, word);
        act(&mut edit, "edit.copy");
    }
    assert_eq!(previews(&act(&mut edit, "edit.clipboardItems")), ["ash", "elm", "oak"]);
    assert_eq!(act(&mut edit, "edit.clipboardPane")["value"], true);
    assert!(edit.view.clipboard_pane);
    act(&mut edit, "caret.docEnd");
    for (command, params, suffix) in [("edit.pasteClipboardItem", json!({"index":1}), "elm"), ("edit.pasteAllClipboard", json!({}), "oakelmash")] {
        run(&mut edit, command, params);
        assert_eq!(text(&edit), format!("{source}{suffix}"));
        assert_eq!(edit.clipboard_text, "ash");
        act(&mut edit, "edit.undo");
        assert_eq!(text(&edit), source);
    }
    let remaining = run(&mut edit, "edit.deleteClipboardItem", json!({"index":0}));
    assert_eq!(previews(&remaining), ["elm", "oak"]);
    act(&mut edit, "edit.clearClipboard");
    assert!(edit.clip_history.is_empty());
    assert!(edit.run("edit.pasteClipboardItem", &json!({"index":0})).is_err());
}

#[test]
fn clipboard_history_enforces_item_and_payload_limits() {
    let cap = crate::cmd::edit::CLIP_MAX_ITEMS;
    let tokens = (0..cap + 6).map(|i| format!("leaf{i:02}")).collect::<Vec<_>>();
    let mut edit = editor(&tokens.join(" "));
    for word in &tokens {
        select_text(&mut edit, word);
        act(&mut edit, "edit.cut");
    }
    let output = act(&mut edit, "edit.clipboardItems");
    let expected = tokens.iter().rev().take(cap).map(String::as_str).collect::<Vec<_>>();
    assert_eq!(previews(&output), expected);
    let before = text(&edit);
    for bad in [json!({"index":cap}), json!({"index":-1}), json!({"index":1e300}), json!({"index":"x"}), json!({})] {
        for command in ["edit.pasteClipboardItem", "edit.deleteClipboardItem"] {
            assert!(edit.run(command, &bad).is_err());
        }
    }
    assert_eq!(text(&edit), before);
    assert_eq!(edit.clip_history.len(), cap);
    run(&mut edit, "document.setText", json!({"text":"z".repeat(3<<20)}));
    act(&mut edit, "select.all");
    act(&mut edit, "edit.copy");
    assert_eq!(edit.clipboard_text.len(), 3 << 20);
    assert_eq!(edit.clip_history.items()[0].text, tokens[tokens.len() - 1]);
}
