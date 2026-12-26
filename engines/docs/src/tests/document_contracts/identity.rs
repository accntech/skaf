use super::*;
use skaf_docs_model::{CharProps, InlineObject};

#[test]
fn outline_aliases_each_form_a_complete_transaction() {
    let mut e = draft("First\rNext");
    for command in ["outline.promote", "outline.demote", "outline.moveUp", "outline.moveDown"] {
        let before = (e.doc.clone(), e.sel.clone(), e.undo_depth());
        action(&mut e, command);
        assert_ne!(e.doc, before.0);
        assert_eq!(e.undo_depth(), before.2 + 1);
        action(&mut e, "edit.undo");
        assert_eq!((e.doc.clone(), e.sel.clone(), e.undo_depth()), before);
        action(&mut e, "edit.redo");
    }
}

#[test]
fn bookmark_choices_hide_and_reuse_automatic_heading_targets() {
    let mut e = draft("Summary\rJump from here\rSources");
    for (i, level) in [(0, 1), (2, 2)] {
        point(&mut e, i, 0);
        run(&mut e, "para.style", json!({"style":format!("Heading{level}")}));
    }
    select(&mut e, "Jump");
    run(&mut e, "insert.bookmark", json!({"name":"Here"}));
    let menu = action(&mut e, "link.targets");
    assert_eq!(menu["top"], true);
    for (i, caption) in ["Summary", "Sources"].into_iter().enumerate() {
        assert_eq!(menu["headings"][i]["level"], i + 1);
        assert_eq!(menu["headings"][i]["text"], caption);
    }
    select(&mut e, "here");
    run(&mut e, "insert.link", json!({"bookmark":"Here"}));
    let target = &menu["headings"][1]["block"];
    for args in [json!({"heading":target}), json!({"heading":target,"text":"Citations"}), json!({"top":true})] {
        point(&mut e, 1, 0);
        run(&mut e, "insert.link", args);
    }
    assert_eq!(action(&mut e, "link.targets")["bookmarks"], json!(["Here"]));
    let p = e.doc.body[1].as_para().unwrap();
    let links: Vec<_> = p.run_ranges().filter_map(|(range, props)| Some((props.link.as_deref()?, &p.text[range]))).collect();
    assert!(links.contains(&("#Here", "here")) && links.contains(&("#_top", "Top of the Document")), "{links:?}");
    let hidden: Vec<_> = links.iter().filter(|(link, _)| link.starts_with("#_Toc")).collect();
    assert!(!hidden.is_empty() && hidden.iter().all(|(link, _)| *link == hidden[0].0));
    assert!(hidden.iter().any(|(_, title)| title.contains("Sources")));
    run(&mut e, "edit.goto", json!({"bookmark":"Here"}));
    assert_ne!(e.sel.drag.end, Pos::body(0, 0));
    run(&mut e, "edit.goto", json!({"bookmark":"_top"}));
    assert_eq!(e.sel.drag.end, Pos::body(0, 0));
    let rev = e.rev();
    for invalid in [json!({"bookmark":"missing"}), json!({"heading":1})] {
        assert!(e.run("insert.link", &invalid).is_err());
    }
    assert_eq!(e.rev(), rev);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn rename_is_confined_and_never_overwrites_another_document() {
    use crate::file_access::{AutomationRoots, confine};
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("Original.docm");
    let occupied = root.path().join("Reserved.docm");
    fs::write(&src, b"unmodified").unwrap();
    fs::write(&occupied, b"reserved").unwrap();
    let mut e = draft("not saved");
    e.path = Some(src.clone());
    let id = "file.rename";
    let roots = AutomationRoots::new(Some(root.path()), None).unwrap();
    assert!(confine(roots.as_ref(), || e.run(id, &json!({"name":"blocked"}))).is_err());
    assert!(src.exists() && !root.path().join("blocked.docm").exists());
    for (input, filename) in [
        (" Log ", "Log.docm"),
        ("Log", "Log.docm"),
        ("log", "log.docm"),
        ("May.docm", "May.docm"),
        ("May.2025", "May.2025.docm"),
        (".docm", ".docm.docm"),
        ("Été", "Été.docm"),
        ("Détails.docm", "Détails.docm"),
        ("Info.DOCM", "Info.DOCM"),
    ] {
        run(&mut e, id, json!({"name":input}));
        let path = root.path().join(filename);
        assert!(e.dirty && !src.exists());
        assert_eq!(e.path.as_ref(), Some(&path));
        assert!(fs::read_dir(root.path()).unwrap().any(|entry| entry.unwrap().file_name() == filename));
        assert!(e.run(id, &json!({"name":"Reserved"})).is_err());
        assert_eq!(e.path.as_ref(), Some(&path));
        assert_eq!(fs::read(&path).unwrap(), b"unmodified");
        assert_eq!(fs::read(&occupied).unwrap(), b"reserved");
    }
}

#[test]
fn switching_files_or_comparing_retires_unsaved_names_and_history() {
    for (command, args) in [
        ("file.new", json!({})),
        ("file.open", json!({"path":"new.txt","data":"aGk="})),
        ("review.compare", json!({"text":"Edited","showIn":"new"})),
        ("review.compare", json!({"text":"Edited","showIn":"revised"})),
    ] {
        let mut e = Session::new(Document::from_text("Original"));
        e.doc.core.title = "Metadata".into();
        for bad in ["", "  ", "bad/name", "../escape", "x\\y", "line\nbreak", "suffix."] {
            assert!(e.run("file.rename", &json!({"name":bad})).is_err());
            assert!(e.file_name.is_none());
        }
        run(&mut e, "file.rename", json!({"name":" Révision "}));
        assert_eq!(e.file_name.as_deref(), Some("Révision"));
        assert_eq!(e.doc.core.title, "Metadata");
        assert!(e.path.is_none() && !e.dirty && !e.can_undo());
        run(&mut e, "file.versions", json!({"save":"Before"}));
        assert_eq!(e.versions.len(), 1);
        run(&mut e, command, args);
        assert!(e.file_name.is_none() && e.versions.is_empty());
        assert!(e.run("file.versions", &json!({"restore":0})).is_err());
        if command == "file.open" {
            run(&mut e, "file.versions", json!({"save":"Current"}));
            run(&mut e, "text.insert", json!({"text":"extra"}));
            run(&mut e, "file.versions", json!({"restore":0}));
            assert_eq!(text(&e), "hi");
        } else {
            assert!(e.path.is_none());
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn repeated_comparison_produces_independent_unsaved_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("seed.docx");
    let mut initial = draft("Before");
    run(&mut initial, "file.save", json!({"path":path}));
    let mut e = draft("Unrelated");
    run(&mut e, "file.versions", json!({"save":"first"}));
    for i in 0..2 {
        let depth = e.undo_depth();
        e.dirty = false;
        run(&mut e, "review.compare", json!({"original":path,"text":"After"}));
        assert!(e.dirty && e.versions.is_empty());
        if i > 0 {
            assert_eq!(e.undo_depth(), depth + 1);
        }
        assert!(e.run("file.versions", &json!({"restore":0})).is_err());
    }
}

#[test]
fn protected_original_survives_denied_comparison_and_envelope_creation() {
    for envelope in [false, true] {
        let mut e = Session::new(Document::from_text("Confidential"));
        e.path = Some("private.docx".into());
        e.file_name = Some("private.docx".into());
        run(&mut e, "file.versions", json!({"save":"Before"}));
        if envelope {
            let region = InlineObject::PermStart { id: 3, group: String::new(), editor: e.author.clone() };
            let end = e.doc.end_of(StoryRef::Body);
            e.doc.insert_object(&end, InlineObject::PermEnd { id: 3 }, &CharProps::default()).unwrap();
            e.doc.insert_object(&Pos::body(0, 0), region, &CharProps::default()).unwrap();
        }
        run(&mut e, "review.restrict", json!({"mode":"readOnly"}));
        let id = e.document_id();
        let initial = (e.doc.clone(), e.dirty, e.path.clone(), e.file_name.clone());
        e.password = Some(crate::io::Password::new("local-test-value"));
        e.bib_style = "Chicago".into();
        if envelope {
            run(&mut e, "mailings.envelopes", json!({"delivery":"Addressee"}));
            assert_ne!(e.document_id(), id);
            e.activate(id).unwrap();
        } else {
            assert!(e.run("review.compare", &json!({"text":"Revised","showIn":"new"})).is_err());
        }
        assert_eq!(initial, (e.doc.clone(), e.dirty, e.path.clone(), e.file_name.clone()));
        assert_eq!(e.versions.len(), 1);
        assert_eq!(e.password.as_ref().unwrap().as_str(), "local-test-value");
        assert_eq!(e.bib_style, "Chicago");
    }
}
