use super::redlines::odt;
use super::*;
use skaf_docs_model::ControlKind;
use std::collections::BTreeSet;

fn form(prefix: &str) -> Vec<u8> {
    let mut controls = String::from("<office:forms>");
    let mut layout = String::new();
    for (name, pair, current) in [("Paper", ["White", "Blue"], 1), ("Ink", ["Black", "Red"], 0)] {
        controls.push_str(&format!(r#"<form:form form:name="{name}">"#));
        for (i, word) in pair.into_iter().enumerate() {
            let key = format!("{prefix}{word}");
            controls.push_str(&format!(
                r#"<form:radio form:label="{key}" form:name="Color" form:id="{key}" form:current-selected="{}" form:selected="{}"/>"#,
                i == current,
                i == 0
            ));
            layout.push_str(&format!(r#"<text:p><draw:control draw:control="{key}" text:anchor-type="as-char"/></text:p>"#));
        }
        if name == "Paper" {
            controls.push_str(r#"<form:checkbox form:name="extra" form:current-state="checked" form:id="extra" form:label="Gift"/>"#);
            layout.push_str(r#"<text:p><draw:control draw:control="extra" text:anchor-type="as-char"/></text:p>"#);
        }
        controls.push_str("</form:form>");
    }
    odt(&format!("{controls}</office:forms>{layout}"))
}
fn read(key: &str) -> Document {
    crate::io::open_bytes("order.odt", &form(key)).unwrap()
}
fn reopen(doc: &Document) -> Document {
    crate::io::open_bytes("out.odt", &crate::io::save_bytes("out.odt", doc).unwrap()).unwrap()
}
fn state(d: &Document, name: &str) -> (u32, bool, bool) {
    let range = d.control_ranges(StoryRef::Body).into_iter().find(|r| r.control.title == name).unwrap_or_else(|| panic!("missing {name}"));
    let info = range.control.radio_state().unwrap();
    assert_eq!(info.group.name, "Color");
    let ControlKind::CheckBox { checked, .. } = range.control.kind else { panic!("unexpected form element") };
    assert_eq!(d.control_text(&range), if checked { "◉" } else { "○" });
    (info.group.form_id, info.initially_selected, checked)
}
fn verify(d: &Document, prefix: &str, white: bool) -> [u32; 2] {
    let find = |suffix: &str| state(d, &format!("{prefix}{suffix}"));
    let paper = find("White").0;
    let ink = find("Black").0;
    assert_ne!(paper, ink);
    assert_eq!(find("White"), (paper, true, white));
    assert_eq!(find("Blue"), (paper, false, !white));
    assert_eq!(find("Black"), (ink, true, true));
    assert_eq!(find("Red"), (ink, false, false));
    [paper, ink]
}
fn toggle(e: &mut Session, label: &str) {
    let pos = e.doc.control_ranges(StoryRef::Body).into_iter().find(|r| r.control.title == label).unwrap().content_start();
    run(e, "developer.toggleCheckBox", json!({"at":pos}));
}
fn copy(e: &mut Session) {
    action(e, "select.all");
    action(e, "edit.copy");
}
fn end(e: &mut Session) {
    action(e, "caret.docEnd");
}
fn last_pair(e: &mut Session) {
    run(e, "select.range", json!({"anchor":Pos::body(3,0),"focus":e.doc.end_of(StoryRef::Body)}));
}
fn choose(e: &mut Session, name: &str) {
    let item = e.doc.control_ranges(StoryRef::Body).into_iter().find(|r| r.control.title == name).unwrap();
    let mut right = item.markers.end;
    right.off += skaf_docs_model::para::OBJ.len_utf8();
    run(e, "select.range", json!({"anchor":item.markers.start,"focus":right}));
}
#[test]
fn group_edits_are_atomic_and_do_not_change_defaults() {
    let mut e = Session::new(reopen(&read("")));
    verify(&e.doc, "", false);
    toggle(&mut e, "White");
    verify(&e.doc, "", true);
    action(&mut e, "edit.undo");
    verify(&e.doc, "", false);
    action(&mut e, "edit.redo");
    verify(&e.doc, "", true);
    toggle(&mut e, "White");
    verify(&e.doc, "", true);
    run(&mut e, "developer.properties", json!({"control":"White","lockEdit":true}));
    let before = e.doc.clone();
    assert!(e.run("developer.toggleCheckBox", &json!({"control":"Blue"})).is_err());
    assert_eq!(before, e.doc);
    run(&mut e, "developer.properties", json!({"control":"White","lockEdit":false}));
    toggle(&mut e, "Blue");
    verify(&reopen(&e.doc), "", false);
}
fn separate(e: &mut Session) {
    let a = verify(&e.doc, "", false);
    let b = verify(&e.doc, "New", false);
    assert!(a.iter().all(|id| !b.contains(id)));
    let extras = e.doc.control_ranges(StoryRef::Body).into_iter().filter(|r| r.control.title == "Gift").collect::<Vec<_>>();
    assert_eq!(extras.len(), 2);
    for item in extras {
        assert!(matches!(item.control.kind, ControlKind::CheckBox { checked: true, .. }));
        assert!(item.control.radio_state().is_none());
    }
    let inserted = e.doc.clone();
    toggle(e, "NewWhite");
    assert_eq!(verify(&e.doc, "New", true), b);
    assert_eq!(verify(&e.doc, "", false), a);
    let saved = reopen(&e.doc);
    let old_ids = verify(&saved, "", false);
    assert!(verify(&saved, "New", true).iter().all(|i| !old_ids.contains(i)));
    action(e, "edit.undo");
    assert_eq!(e.doc, inserted);
}
#[test]
fn each_paste_route_allocates_its_own_form_ids() {
    for key in ["paste", "pasteMerge", "pasteNestedTable", "pasteSpecial", "pasteClipboardItem"] {
        let mut e = Session::new(read("New"));
        copy(&mut e);
        e.add_document(read(""));
        let args = match key {
            "pasteSpecial" => json!({"as":"formatted"}),
            "pasteClipboardItem" => {
                choose(&mut e, "White");
                action(&mut e, "edit.copy");
                json!({"index":1})
            }
            _ => json!({}),
        };
        end(&mut e);
        let before = e.doc.clone();
        run(&mut e, &format!("edit.{key}"), args);
        separate(&mut e);
        action(&mut e, "edit.undo");
        assert_eq!(e.doc, before);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inserted_files_use_new_form_ids() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("remote.odt");
    std::fs::write(&path, form("New")).unwrap();
    let mut e = Session::new(read(""));
    end(&mut e);
    run(&mut e, "insert.textFromFile", json!({"path":path}));
    separate(&mut e);
}

#[test]
fn paste_all_preserves_separate_documents_as_one_undo_step() {
    let mut e = Session::new(read("A"));
    copy(&mut e);
    e.add_document(read("B"));
    copy(&mut e);
    e.add_document(read(""));
    let base = e.doc.clone();
    end(&mut e);
    action(&mut e, "edit.pasteAllClipboard");
    let ids: BTreeSet<_> = ["A", "B", ""].into_iter().flat_map(|name| verify(&e.doc, name, false)).collect();
    assert_eq!(ids.len(), 6);
    assert!(e.undo());
    assert_eq!(base, e.doc);
}
#[test]
fn building_blocks_preserve_local_groups_and_remap_across_documents() {
    for command in ["insert.autoText", "insert.quickParts"] {
        let mut e = Session::new(read("New"));
        let local = e.doc.clone();
        action(&mut e, "select.all");
        run(&mut e, command, json!({"save":"Order"}));
        end(&mut e);
        run(&mut e, command, json!({"insert":"Order"}));
        for label in ["NewWhite", "NewBlue", "NewBlack", "NewRed"] {
            let ids: Vec<_> = e
                .doc
                .control_ranges(StoryRef::Body)
                .into_iter()
                .filter(|r| r.control.title == label)
                .map(|r| r.control.radio_state().unwrap().group.form_id)
                .collect();
            assert_eq!(ids, vec![state(&local, label).0; 2]);
        }
        assert!(e.undo());
        assert_eq!(e.doc, local);
        e.add_document(read(""));
        let base = e.doc.clone();
        end(&mut e);
        run(&mut e, command, json!({"insert":"Order"}));
        separate(&mut e);
        toggle(&mut e, "NewRed");
        assert!(!state(&e.doc, "NewBlack").2);
        verify(&e.doc, "", false);
        assert!(e.undo() && e.undo());
        assert_eq!(e.doc, base);
        assert!(e.building_blocks.contains_key("Order"));
    }
}

#[test]
fn saved_local_fragment_reserves_its_form_even_when_absent_from_the_body() {
    let mut e = Session::new(read(""));
    let local = state(&e.doc, "Black").0;
    let home = e.document_id();
    last_pair(&mut e);
    run(&mut e, "insert.quickParts", json!({"save":"Local"}));
    action(&mut e, "text.delete");
    assert!(e.clipboard.is_none() && e.clip_history.is_empty());
    let removed = e.doc.clone();
    e.add_document(read("New"));
    action(&mut e, "select.all");
    run(&mut e, "insert.autoText", json!({"save":"Remote"}));
    e.activate(home).unwrap();
    for (cmd, name) in [("insert.autoText", "Remote"), ("insert.quickParts", "Local")] {
        end(&mut e);
        run(&mut e, cmd, json!({"insert":name}));
    }
    toggle(&mut e, "NewWhite");
    assert!(!verify(&e.doc, "New", true).contains(&local));
    assert_eq!(state(&e.doc, "Black"), (local, true, true));
    for _ in 0..3 {
        assert!(e.undo());
    }
    assert_eq!(e.doc, removed);
}

#[test]
fn moving_or_copying_a_control_locally_keeps_its_group() {
    for (event, count) in [("edit.copy", 2), ("edit.cut", 1), ("edit.spike", 1)] {
        let mut e = Session::new(read(""));
        let paper = state(&e.doc, "Blue").0;
        choose(&mut e, "White");
        action(&mut e, event);
        let cut = e.doc.clone();
        end(&mut e);
        if event == "edit.spike" {
            run(&mut e, "insert.autoText", json!({"insert":"Spike"}));
            assert_eq!(state(&e.doc, "White"), (paper, true, false));
            assert!(e.building_blocks.contains_key("Spike"));
            assert!(e.undo());
            assert_eq!(e.doc, cut);
            end(&mut e);
            action(&mut e, "edit.insertSpike");
            assert!(!e.building_blocks.contains_key("Spike"));
        } else {
            action(&mut e, "edit.paste");
        }
        let forms: Vec<_> = e
            .doc
            .control_ranges(StoryRef::Body)
            .into_iter()
            .filter(|r| r.control.title == "White")
            .map(|r| r.control.radio_state().unwrap().group.form_id)
            .collect();
        assert_eq!(forms, vec![paper; count]);
        assert_eq!(state(&e.doc, "Blue"), (paper, false, true));
    }
}

#[test]
fn collected_controls_rejoin_their_source_groups_across_multiple_documents() {
    let mut e = Session::new(read(""));
    let reserved = state(&e.doc, "Black").0;
    let home = e.document_id();
    let a = e.add_document(read("A"));
    let b = e.add_document(read("B"));
    let sequence = [(a, "ABlack"), (home, "Black"), (a, "ARed"), (b, "BBlack"), (home, "Red")];
    for (source, name) in sequence {
        e.activate(source).unwrap();
        choose(&mut e, name);
        action(&mut e, "edit.spike");
    }
    e.add_document(read("Full"));
    copy(&mut e);
    e.activate(home).unwrap();
    e.reset_history();
    end(&mut e);
    action(&mut e, "edit.paste");
    let clipboard = verify(&e.doc, "Full", false);
    assert!(!clipboard.contains(&reserved));
    let base = e.doc.clone();
    for preview in [true, false] {
        end(&mut e);
        if preview {
            run(&mut e, "insert.autoText", json!({"insert":"Spike"}));
        } else {
            action(&mut e, "edit.insertSpike");
        }
        assert_eq!(e.building_blocks.contains_key("Spike"), preview);
        let ranges = e.doc.control_ranges(StoryRef::Body);
        let actual = ranges.iter().rev().take(sequence.len()).map(|r| r.control.title.as_str()).collect::<Vec<_>>();
        assert_eq!(actual, sequence.iter().rev().map(|(_, key)| *key).collect::<Vec<_>>());
        let foreign = state(&e.doc, "ABlack").0;
        assert_eq!(state(&e.doc, "ARed"), (foreign, false, false));
        let ids = BTreeSet::from([reserved, foreign, state(&e.doc, "BBlack").0, clipboard[0], clipboard[1]]);
        assert_eq!(ids.len(), 5);
        assert_eq!(state(&e.doc, "Black"), (reserved, true, true));
        assert_eq!(state(&e.doc, "Red"), (reserved, false, false));
        if preview {
            assert!(e.undo());
            assert_eq!(e.doc, base);
        }
    }
    toggle(&mut e, "ARed");
    for (key, selected) in [("ABlack", false), ("ARed", true), ("Black", true), ("BBlack", true)] {
        assert_eq!(state(&e.doc, key).2, selected);
    }
}

#[test]
fn a_cut_form_id_stays_reserved_in_either_clipboard_after_undo_eviction() {
    for (clear, current) in [(false, false), (true, false), (true, true)] {
        let mut e = Session::new(read(""));
        let local = state(&e.doc, "Black").0;
        let initial = e.doc.clone();
        let home = e.document_id();
        let remote = e.add_document(read("New"));
        copy(&mut e);
        e.activate(home).unwrap();
        last_pair(&mut e);
        action(&mut e, "edit.cut");
        let cut = e.doc.clone();
        if clear {
            e.reset_history();
        }
        if current {
            run(&mut e, "edit.deleteClipboardItem", json!({"index":0}));
            end(&mut e);
            run(&mut e, "edit.pasteClipboardItem", json!({"index":0}));
        } else {
            e.activate(remote).unwrap();
            copy(&mut e);
            e.activate(home).unwrap();
            end(&mut e);
            action(&mut e, "edit.paste");
        }
        let remote_only = e.doc.clone();
        assert!(!verify(&e.doc, "New", false).contains(&local));
        end(&mut e);
        if current {
            action(&mut e, "edit.paste");
        } else {
            run(&mut e, "edit.pasteClipboardItem", json!({"index":1}));
        }
        let both = e.doc.clone();
        toggle(&mut e, "NewWhite");
        verify(&e.doc, "New", true);
        assert_eq!(verify(&e.doc, "", false)[1], local);
        for (cmd, expected) in
            [("edit.undo", &both), ("edit.undo", &remote_only), ("edit.redo", &both), ("edit.undo", &remote_only), ("edit.undo", &cut)]
        {
            action(&mut e, cmd);
            assert_eq!(&e.doc, expected);
        }
        if !clear {
            assert!(e.undo());
            assert_eq!(e.doc, initial);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_requires_explicit_flattening_to_a_separate_copy() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("order.odt");
    let bytes = form("");
    std::fs::write(&source, &bytes).unwrap();
    let mut e = s();
    run(&mut e, "file.open", json!({"path":source}));
    let prior = e.doc.clone();
    e.dirty = true;
    let word = dir.path().join("labels.docx");
    for path in ["labels.rtf", ".rtf", ".xml", "labels.docx"].map(|name| dir.path().join(name)) {
        for (command, args) in [("file.saveAs", json!({"path":path})), ("file.save", json!({"path":path,"copy":true}))] {
            let problem = e.run(command, &args).unwrap_err();
            assert!(problem.to_string().contains("radio groups"));
            assert!(!path.exists());
            assert!(e.dirty);
            assert_eq!(e.path.as_ref(), Some(&source));
        }
    }
    for options in [json!({"path":word,"password":"sample"}), json!({"path":word,"flattenRadioControls":true})] {
        let err = e.run("file.save", &options).unwrap_err();
        assert!(err.to_string().contains("radio groups"));
        assert!(!word.exists() && e.password.is_none());
        assert_eq!(e.doc, prior);
    }
    let result = run(&mut e, "file.saveAs", json!({"copy":true,"flattenRadioControls":true,"path":word}));
    assert!(result["warning"].as_str().unwrap().contains("locked labels"));
    let labels = crate::io::open_path(&word).unwrap();
    let items = labels.control_ranges(StoryRef::Body);
    assert_eq!(items.len(), 5);
    assert_eq!(items.iter().filter(|r| r.control.lock.can_edit()).count(), 1);
    for item in items {
        let c = &item.control;
        if c.title == "Gift" {
            assert!(c.lock.can_edit() && matches!(c.kind, ControlKind::CheckBox { checked: true, .. }));
        } else {
            assert!(!c.lock.can_edit() && matches!(c.kind, ControlKind::RichText));
            assert!(labels.control_text(&item).contains(&c.title));
        }
    }
    let copy = dir.path().join("working.odt");
    let report = run(&mut e, "file.saveAs", json!({"path":copy,"copy":true}));
    assert!(report.get("warning").is_none());
    verify(&crate::io::open_path(&copy).unwrap(), "", false);
    assert!(e.dirty);
    assert_eq!(e.doc, prior);
    assert_eq!(e.path.as_ref(), Some(&source));
    assert_eq!(std::fs::read(source).unwrap(), bytes);
    let mut plain = s();
    action(&mut plain, "developer.checkBox");
    let path = dir.path().join("checkbox.docx");
    assert!(run(&mut plain, "file.save", json!({"path":path})).get("warning").is_none());
    assert!(path.exists());
}
