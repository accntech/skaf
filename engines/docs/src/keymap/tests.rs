use serde_json::json;

use super::*;
use crate::{CommandSpec, Session};

fn catalog() -> Registry {
    Registry::new(vec![
        CommandSpec::new("sample.one", "First", "Test", |_, _| Ok(Value::Null)).key("Mod+O / F8"),
        CommandSpec::new("sample.two", "Second", "Test", |_, _| Ok(Value::Null)).key("Shift+F8"),
        CommandSpec::new("sample.three", "Third", "Test", |_, _| Ok(Value::Null)).key(""),
    ])
}

#[test]
fn portable_keys_are_independent_of_the_platform_used_for_matching() {
    for (input, portable) in [
        ("  option+mod+shift+arrowup ", "Cmd+Alt+Shift+Up"),
        ("⇧⌥⌘↓", "Cmd+Alt+Shift+Down"),
        ("Control++", "Ctrl++"),
        ("Cmd+Shift++", "Cmd+Shift++"),
        ("cmd+pgdn", "Cmd+PageDown"),
        ("Alt+num7", "Alt+7"),
        ("Shift+F35", "Shift+F35"),
        ("Ctl+Semicolon", "Ctrl+;"),
    ] {
        assert_eq!(Chord::parse(input).unwrap().portable(), portable);
    }
    for invalid in ["", "hyper+W", "Ctrl+", "Ctrl+Ctrl+X", "F36", "Ctrl+A Ctrl+B", "A+B"] {
        assert!(Chord::parse(invalid).is_err(), "{invalid:?}");
    }
    let open = Chord::parse("Ctrl+O").unwrap();
    let registry = catalog();
    let preferences = Overrides::new();
    assert_eq!(Keymap::new(&registry, preferences.clone(), false).holder(&open), Some("sample.one"));
    assert_eq!(Keymap::new(&registry, preferences, true).holder(&open), None);
}

#[test]
fn reassigning_a_key_changes_both_commands_and_can_be_reset() {
    let registry = catalog();
    let mut map = Keymap::new(&registry, Overrides::new(), false);
    let f8 = Chord::parse("F8").unwrap();
    let binding = Binding::parse("Application: F8").unwrap();
    assert_eq!(map.assign("sample.two", binding.clone()).unwrap(), Some("sample.one"));
    assert_eq!(map.holder(&f8), Some("sample.two"));
    assert_eq!(map.bindings("sample.one").iter().map(Binding::text).collect::<Vec<_>>(), ["Cmd+O"]);
    assert_eq!(map.bindings("sample.two").iter().map(Binding::text).collect::<Vec<_>>(), ["Shift+F8", "F8"]);
    assert!(map.remove("sample.two", &binding));
    assert_eq!(map.holder(&f8), None);

    let preferences = map.into_overrides();
    assert_eq!(serde_json::to_value(&preferences).unwrap(), json!({"sample.one": "Cmd+O"}));
    let mut restored = Keymap::new(&registry, preferences, false);
    assert_eq!(restored.holder(&f8), None);
    restored.reset_all();
    assert_eq!(restored.holder(&f8), Some("sample.one"));
}

#[test]
fn editor_distinguishes_press_patterns_and_refuses_unavailable_keys() {
    let registry = catalog();
    let mut map = Keymap::new(&registry, Overrides::new(), false);
    assert!(matches!(map.assign("sample.two", Binding::parse("Alt+Q").unwrap()), Err(AssignError::Reserved(_))));
    assert!(matches!(map.assign("sample.two", Binding::parse("Sidebar: Q").unwrap()), Err(AssignError::UnknownScope(_))));
    assert!(matches!(map.assign("sample.two", Binding::parse("Hold Alt+Y").unwrap()), Err(AssignError::NotHoldable(_))));
    assert!(matches!(map.assign("sample.missing", Binding::parse("Alt+M").unwrap()), Err(AssignError::UnknownCommand)));
    assert!(Binding::parse("F7 F8").is_err());

    assert_eq!(map.assign("sample.two", Binding::parse("F8 F8").unwrap()).unwrap(), None);
    assert_eq!(map.assign("sample.two", Binding::parse("Hold Shift+Z").unwrap()).unwrap(), None);
    assert_eq!(map.holder(&Chord::parse("F8").unwrap()), Some("sample.one"));
    assert_eq!(map.holder(&Chord::parse("Shift+Z").unwrap()), None);
    assert_eq!(map.bindings("sample.two").iter().map(Binding::text).collect::<Vec<_>>(), ["Shift+F8", "F8 F8"]);
}

#[test]
fn saved_maps_keep_unknown_entries_and_round_trip_both_shapes() {
    let raw = json!({"sample.one": "", "sample.two": ["unused text"], "addon.open": "Mod+G", "bad": 42});
    let overrides: Overrides = serde_json::from_value(raw).unwrap();
    assert_eq!(overrides.get("addon.open").unwrap(), ["Mod+G"]);
    assert!(overrides.get("bad").is_none());
    assert_eq!(serde_json::to_value(&overrides).unwrap(), json!({"addon.open":"Mod+G","sample.one":"","sample.two":"unused text"}));

    let registry = catalog();
    let mut keymap = Keymap::new(&registry, overrides, false);
    assert!(keymap.bindings("sample.one").is_empty());
    assert_eq!(keymap.holder(&Chord::parse("Shift+F8").unwrap()), Some("sample.two"));
    keymap.assign("sample.two", Binding::parse("F12").unwrap()).unwrap();
    let overrides = keymap.into_overrides();
    assert_eq!(
        serde_json::to_value(&overrides).unwrap(),
        json!([
            {"command":"addon.open","keys":["Mod+G"]},
            {"command":"sample.one","keys":[]},
            {"command":"sample.two","keys":["Shift+F8","F12","unused text"]}
        ])
    );
    assert_eq!(serde_json::from_value::<Overrides>(serde_json::to_value(&overrides).unwrap()).unwrap(), overrides);

    let duplicate: Overrides =
        serde_json::from_value(json!([{"command":"once","keys":["E"]},{"command":"once","keys":["Q"]},{"command":"missing"}])).unwrap();
    assert_eq!(duplicate.get("once").unwrap(), ["E"]);
    assert!(duplicate.get("missing").is_none());
}

#[test]
fn caps_loaded_preferences_and_leaves_them_intact_when_a_steal_cannot_fit() {
    let long = "x".repeat(129);
    let keys: Vec<String> = (1..=35).map(|n| format!("F{n}")).collect();
    let preferences: Overrides = serde_json::from_value(json!({"sample.three":keys,"discard":long})).unwrap();
    assert!(preferences.get("discard").is_none());
    assert_eq!(preferences.get("sample.three").unwrap().len(), MAX_KEYS);
    let registry = catalog();
    let mut map = Keymap::new(&registry, preferences.clone(), false);
    assert!(matches!(map.assign("sample.three", Binding::parse("Mod+O").unwrap()), Err(AssignError::TooMany)));
    assert_eq!(map.holder(&Chord::parse("Mod+O").unwrap()), Some("sample.one"));
    assert_eq!(map.into_overrides(), preferences);
}

#[test]
fn legacy_assignments_win_over_removals_while_bad_fields_are_ignored() {
    let registry = catalog();
    let stored = json!({
        "assigned": {"F8":"sample.three", "Shift+F8":"sample.two", "X":"missing", "invalid++M":"sample.one"},
        "removed": ["Mod+O", "F8", 42],
    });
    let overrides = overrides_from_legacy(&registry, &stored);
    assert_eq!(overrides.get("sample.one").unwrap(), &[] as &[String]);
    assert!(overrides.get("sample.two").is_none());
    assert_eq!(overrides.get("sample.three").unwrap(), ["F8"]);

    let map = registry_keymap(&registry, &overrides);
    assert_eq!(map.holder(&Chord::parse("F8").unwrap()), Some("sample.three"));
    assert_eq!(map.holder(&Chord::parse("Mod+O").unwrap()), None);
}

#[test]
fn customize_keyboard_commands_return_changes_without_opening_the_dialog() {
    let mut session = Session::new(skaf_docs_model::Document::new());
    let output = session
        .run("tools.customizeKeyboard", &json!({"assign":{"command":"format.italic","key":"Mod+B"},"key":"Mod+B","command":"format.italic"}))
        .unwrap();
    assert_eq!(output["assignedTo"], "format.italic");
    assert_eq!(output["replaced"], "format.bold");
    assert_eq!(output["key"], "Cmd+B");
    assert_eq!(output["keys"], json!(["Cmd+I", "Cmd+B"]));
    assert_eq!(output["custom"], serde_json::to_value(session.keymap()).unwrap());
    assert!(session.ui_requests.is_empty());
    assert!(session.run("tools.customizeKeyboard", &json!({"reset":true,"key":"unusable"})).is_err());
    assert!(session.keymap().is_empty(), "reset survives an error in a later part of the request");
    session.run("tools.customizeKeyboard", &json!({})).unwrap();
    assert_eq!(session.ui_requests.last().unwrap(), &json!({"open":"customizeKeyboard"}));
}
