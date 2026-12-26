use super::*;
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::{fs, path::Path};

fn props(edit: &mut Session, custom: Value) -> Value {
    run(edit, "file.properties", json!({"custom":custom}))
}
fn property(name: &str, value: Value) -> Value {
    json!({(name):value})
}
fn reopen_docx(edit: &Session) -> skaf_docs_model::Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(&edit.doc).unwrap()).unwrap()
}
fn command(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
#[cfg(not(target_arch = "wasm32"))]
fn path_command(edit: &mut Session, id: &str, path: &Path) -> Value {
    run(edit, id, json!({"path":path.to_string_lossy()}))
}
fn write_text(edit: &mut Session, value: &str) {
    run(edit, "text.insert", json!({"text":value}));
}
#[cfg(not(target_arch = "wasm32"))]
fn file_text(path: &Path) -> String {
    crate::io::open_path(path).unwrap().plain_text(StoryRef::Body)
}

#[test]
fn custom_properties_follow_case_insensitive_lookup_and_case_sensitive_names_on_save() {
    let mut edit = s();
    let result = props(&mut edit, json!({"summary":"review","notes":"<record/>"}));
    let entries = result["custom"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|p| p["name"] == "summary" && p["value"] == "review" && p["kind"] == "lpwstr"));
    assert_eq!(edit.doc.custom_prop("NOTES"), Some("<record/>"));
    let result = props(&mut edit, json!({"Summary":null}));
    assert_eq!(result["custom"].as_array().unwrap().len(), 1);
    for input in [json!(7), json!({"":"invalid"}), json!({"label":7})] {
        assert!(edit.run("file.properties", &json!({"custom":input})).is_err());
    }
    command(&mut edit, "edit.undo");
    assert_eq!(edit.doc.custom_prop("summary"), Some("review"));
    props(&mut edit, json!({"Summary":"review","summary":null}));
    let saved = reopen_docx(&edit);
    assert_eq!(saved.custom_props.len(), 2);
    let summary = saved.custom_props.iter().find(|p| p.name == "Summary").unwrap();
    assert_eq!(summary.value, "review");
    assert_eq!(saved.custom_prop("Notes"), Some("<record/>"));
    props(&mut edit, json!({"Summary":null,"Author":"L. Gray"}));
    let saved = reopen_docx(&edit);
    assert_eq!(saved.custom_props.len(), 2);
    assert_eq!(saved.custom_prop("Summary"), None);
    assert_eq!(saved.custom_prop("Notes"), Some("<record/>"));
    assert_eq!(saved.custom_prop("Author"), Some("L. Gray"));
}

#[test]
fn legacy_custom_names_can_be_removed_and_linked_updates_are_bounded_and_atomic() {
    let mut edit = s();
    let long = "p".repeat(crate::cmd::file::MAX_CUSTOM_NAME + 1);
    edit.doc.custom_props.push(skaf_docs_model::CustomProp {
        name: long.clone(),
        value: "<entry/>".into(),
        kind: "raw".into(),
        ..Default::default()
    });
    props(&mut edit, property(&long, Value::Null));
    assert!(edit.doc.custom_props.is_empty());
    assert!(edit.run("file.properties", &json!({"custom":property(&long,json!("new"))})).is_err());

    let field = "Owner";
    let bookmark = "OwnerRef";
    edit.doc.set_custom_prop(field, "Initial");
    edit.doc.custom_props[0].link_target = Some(bookmark.into());
    let (before, depth) = (edit.doc.clone(), edit.undo_depth());
    let big = "n".repeat(crate::cmd::file::MAX_CUSTOM_VALUE + 1);
    for invalid in [
        json!({"value":"new","linkTarget":6}),
        json!({"value":6,"linkTarget":bookmark}),
        json!({"value":"new","linkTarget":bookmark,"kind":"raw"}),
        json!({"value":big,"linkTarget":bookmark}),
        json!({"value":"new","linkTarget":big}),
    ] {
        assert!(edit.run("file.properties", &json!({"title":"Unexpected","custom":{(field):null,"Replacement":invalid}})).is_err());
        assert_eq!((&edit.doc, edit.undo_depth()), (&before, depth));
    }
    props(&mut edit, json!({(field):{"value":"Updated","linkTarget":bookmark}}));
    props(&mut edit, json!({(field):"In review"}));
    assert_eq!(edit.doc.custom_props[0].link_target.as_deref(), Some(bookmark));
    for update in [json!({"value":"Unlinked","linkTarget":null}), json!({"value":"Unlinked"})] {
        edit.doc.custom_props[0].link_target = Some(bookmark.into());
        props(&mut edit, property(field, update));
        assert_eq!(edit.doc.custom_props[0].link_target, None);
    }
}

#[test]
fn document_identity_survives_edits_and_changes_on_each_new_document() {
    let mut edit = s();
    let active = edit.document_id();
    write_text(&mut edit, "Record");
    command(&mut edit, "format.bold");
    assert_eq!(edit.document_id(), active);
    run(&mut edit, "file.new", json!({"template":"letter"}));
    let letter = edit.document_id();
    assert_ne!(active, letter);
    command(&mut edit, "file.new");
    assert_ne!(letter, edit.document_id());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn every_mailings_result_has_an_untitled_session_and_independent_save_history() {
    let home = scratch_dir("mail-result");
    let input = home.join("source.docx");
    let output = home.join("result.docx");
    for op in ["mailings.envelopes", "mailings.labels", "mailings.finish"] {
        let mut edit = s();
        run(&mut edit, "mailings.recipients", json!({"csv":"First Name\nMateo\nShan"}));
        write_text(&mut edit, "Dear ");
        run(&mut edit, "mailings.insertField", json!({"field":"First Name"}));
        path_command(&mut edit, "file.save", &input);
        let initial = fs::read(&input).unwrap();
        write_text(&mut edit, ", pending");
        let expected = (text(&edit), edit.undo_labels().len());
        let document = edit.document_id();
        command(&mut edit, op);
        let body = text(&edit);
        assert_ne!(body, expected.0, "{op}");
        assert_ne!(edit.document_id(), document);
        assert_eq!(edit.with_document(document, |s| (text(s), s.undo_labels().len())).unwrap(), expected);
        assert!(edit.path.is_none());
        assert_eq!(command(&mut edit, "file.save")["saved"], false);
        assert_eq!(fs::read(&input).unwrap(), initial);
        command(&mut edit, "edit.undo");
        assert_eq!(text(&edit), body);
        path_command(&mut edit, "file.saveAs", &output);
        let written = file_text(&output);
        command(&mut edit, "edit.redo");
        assert_eq!(text(&edit), body);
        command(&mut edit, "file.save");
        assert_eq!(file_text(&output), written);
    }
    fs::remove_dir_all(home).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn text_and_markdown_saves_follow_the_current_document_path() {
    let home = scratch_dir("text-saves");
    for extension in ["txt", "md"] {
        let source = home.join(format!("initial.{extension}"));
        fs::write(&source, b"").unwrap();
        let mut edit = s();
        path_command(&mut edit, "file.open", &source);
        write_text(&mut edit, "Summary");
        assert!(edit.dirty);
        assert_eq!(command(&mut edit, "file.save")["saved"], true);
        assert!(!edit.dirty);
        assert!(fs::read_to_string(&source).unwrap().contains("Summary"));
        write_text(&mut edit, " added");
        path_command(&mut edit, "file.save", &source);
        assert!(!edit.dirty);
        write_text(&mut edit, "!");
        let new_path = home.join(format!("duplicate.{extension}"));
        path_command(&mut edit, "file.saveAs", &new_path);
        assert!(new_path.exists());
        if extension == "txt" {
            assert!(edit.dirty);
            assert_eq!(edit.path.as_deref(), Some(source.as_path()));
        }
    }

    let markdown = home.join("source.md");
    fs::write(&markdown, "Background\n").unwrap();
    for target in ["new.md", "alternate.markdown", "UPPER.MD"] {
        let mut edit = s();
        let destination = home.join(target);
        path_command(&mut edit, "file.open", &markdown);
        write_text(&mut edit, "Changes ");
        path_command(&mut edit, "file.saveAs", &destination);
        assert_eq!(edit.path.as_deref(), Some(destination.as_path()));
        assert!(!edit.dirty);
        write_text(&mut edit, "More ");
        command(&mut edit, "file.save");
        assert!(!edit.dirty);
        assert!(fs::read_to_string(&destination).unwrap().contains("More"));
        assert_eq!(fs::read_to_string(&markdown).unwrap(), "Background\n");
    }
    let plain = home.join("source.txt");
    fs::write(&plain, "Background\n").unwrap();
    for (source, target) in [(&markdown, "copy.txt"), (&plain, "copy.md")] {
        let mut edit = s();
        path_command(&mut edit, "file.open", source);
        write_text(&mut edit, "Changes ");
        path_command(&mut edit, "file.saveAs", &home.join(target));
        assert!(edit.dirty);
        assert_eq!(edit.path.as_deref(), Some(source.as_path()));
    }
    fs::remove_dir_all(home).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn document_copies_leave_file_identity_dirty_state_and_save_metadata() {
    let home = scratch_dir("document-copies");
    for format in ["docx", "odt", "rtf"] {
        let original = home.join(format!("source-{format}.docx"));
        let copy = home.join(format!("copy.{format}"));
        let mut edit = s();
        write_text(&mut edit, "Original");
        path_command(&mut edit, "file.save", &original);
        write_text(&mut edit, " changed");
        let stamps = (edit.doc.core.revision, edit.doc.core.modified.clone());
        let result = run(&mut edit, "file.saveAs", json!({"path":copy.to_string_lossy(),"copy":true}));
        assert_eq!(result["saved"], true);
        assert_eq!(file_text(&copy), "Original changed");
        assert!(edit.dirty);
        assert_eq!(edit.path.as_deref(), Some(original.as_path()));
        assert_eq!((edit.doc.core.revision, edit.doc.core.modified.clone()), stamps);
        command(&mut edit, "file.save");
        assert_eq!(file_text(&original), "Original changed");
        assert!(!edit.dirty);
    }
    let original = home.join("missing-target.docx");
    let mut edit = s();
    write_text(&mut edit, "Initial");
    for named in [false, true] {
        if named {
            path_command(&mut edit, "file.save", &original);
            write_text(&mut edit, " edited");
        }
        let error = edit.run("file.save", &json!({"copy":true})).unwrap_err();
        assert!(error.to_string().contains("copy"));
        assert!(edit.ui_requests.is_empty());
        assert!(edit.dirty);
    }
    assert_eq!(file_text(&original), "Initial");
    fs::remove_dir_all(home).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn save_failure_preserves_dirty_state_and_file_metadata() {
    let mut edit = s();
    write_text(&mut edit, "Unsaved");
    let (properties, zoom) = (edit.doc.core.clone(), edit.doc.settings.zoom);
    let folder = scratch_dir("save-failure");
    let destination = folder.join("absent").join("draft.docx");
    let result = edit.run("file.save", &json!({"path":destination.to_string_lossy()}));
    assert!(result.is_err());
    assert!(!destination.exists());
    assert_eq!(edit.doc.core, properties);
    assert_eq!(edit.doc.settings.zoom, zoom);
    assert!(edit.path.is_none() && edit.dirty);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn flat_opc_and_word_2003_xml_save_and_open_as_word_documents() {
    use skaf_docs_docx::XmlKind;
    let message = "Editorial record for the archive";
    let mut edit = s();
    write_text(&mut edit, message);
    let flat = crate::io::save_bytes("record.xml", &edit.doc).unwrap();
    assert_eq!(skaf_docs_docx::sniff_xml(&flat), XmlKind::FlatOpc);
    assert_eq!(crate::io::open_bytes("read.XML", &flat).unwrap().body, reopen_docx(&edit).body);
    let error = crate::io::open_bytes("feed.xml", b"<feed><entry/></feed>").unwrap_err();
    assert!(error.contains("not a Word XML document"));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let home = scratch_dir("legacy-wordml");
        let path = home.join("record.xml");
        let utf8 = path.to_string_lossy();
        let kind = || skaf_docs_docx::sniff_xml(&fs::read(&path).unwrap());
        run(&mut edit, "file.saveAs", json!({"path":utf8,"format":"wordml2003"}));
        assert_eq!(kind(), XmlKind::WordMl2003);
        assert!(file_text(&path).contains(message));
        command(&mut edit, "file.save");
        assert_eq!(kind(), XmlKind::WordMl2003);
        run(&mut edit, "file.save", json!({"path":utf8,"format":"flatopc"}));
        assert_eq!(kind(), XmlKind::FlatOpc);
        for args in [
            json!({"path":home.join("new.docx").to_string_lossy(),"format":"wordml2003"}),
            json!({"path":utf8,"format":"unknown"}),
            json!({"path":utf8,"format":5}),
        ] {
            assert!(edit.run("file.save", &args).is_err());
        }
        fs::remove_dir_all(home).unwrap();
    }
}
