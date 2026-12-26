use super::*;
use std::sync::Arc;

#[test]
fn formatting_restrictions_admit_styles_and_disallow_direct_changes() {
    let mut file = editor("Sources\nReferences\n");
    run(&mut file, "insert.table", json!({"rows": 1, "cols": 1}));
    run(&mut file, "text.insert", json!({"text": "Item"}));
    select(&mut file, "Sources");
    run(&mut file, "format.bold", json!({}));
    run(&mut file, "edit.copyFormat", json!({}));
    let report = run(&mut file, COMMAND, json!({"formatting":true,"lockedStyles": ["TableGrid","heading 1"]}));
    assert_eq!(report["protection"], "none");
    assert!(report["lockedStyles"].as_array().unwrap().contains(&json!("Heading1")));
    assert!(report["lockedStyles"].as_array().unwrap().contains(&json!("TableGrid")));
    run(&mut file, COMMAND, json!({"mode":"none","formatting":true}));
    select(&mut file, "References");
    blocked(&mut file, &[("edit.pasteFormat", json!({})), ("para.heading1", json!({}))]);
    run(&mut file, "para.heading2", json!({}));
    select(&mut file, "Item");
    blocked(
        &mut file,
        &[
            ("table.style", json!({"style":"TableGrid"})),
            ("table.shading", json!({"color":"557733"})),
            ("table.borders", json!({"kind":"none"})),
            ("table.cellAlign", json!({"value":"bottomRight"})),
            ("table.rowHeight", json!({"height":28})),
            ("table.properties", json!({"align":"center"})),
        ],
    );

    let template = crate::io::save_bytes("spec.docx", &Document::from_text("Example")).unwrap();
    let data = crate::cmd::insert::base64_encode(&template);
    blocked(
        &mut file,
        &[
            ("tools.attachTemplate", json!({"path":"spec.dotx","update":true,"data":data})),
            ("styles.copyFrom", json!({"path":"spec.dotx","styles":["Heading 1"],"data":data})),
        ],
    );
    run(&mut file, "tools.attachTemplate", json!({"path":"spec.dotx"}));
    assert_eq!(file.doc.settings.attached_template.as_deref(), Some("spec.dotx"));
}

#[test]
fn an_exception_does_not_allow_document_wide_layout_or_style_changes() {
    let mut file = editor("Heading\nEnter change here\nEnd.");
    exception(&mut file, "Enter change here");
    protect(&mut file, "readOnly");
    blocked(
        &mut file,
        &[
            ("layout.orientation", json!({"value":"landscape"})),
            ("layout.margins", json!({"preset":"narrow"})),
            ("styles.modify", json!({"style":"Normal","chr":{"bold":true}})),
        ],
    );
    run(&mut file, "format.charStyle", json!({"style":"Strong"}));
}

#[test]
fn review_mode_requires_tracking_and_prevents_accepting_or_rejecting_revisions() {
    let mut file = editor("Schedule available.");
    protect(&mut file, "trackedChanges");
    assert!(file.doc.settings.track_changes);
    assert_eq!(file.why_disabled("text.insert"), None);
    select(&mut file, "available");
    run(&mut file, "text.insert", json!({"text":"posted"}));
    assert!(!file.doc.revisions.is_empty());
    let actions: Vec<_> = ["accept", "reject", "acceptAndNext", "rejectAndNext", "acceptAll", "rejectAll", "trackChanges"]
        .into_iter()
        .map(|name| format!("review.{name}"))
        .collect();
    for command in &actions {
        assert_eq!(file.why_disabled(command), Some("This document records edits as revisions."));
        blocked(&mut file, &[(command, json!({}))]);
    }
    run(&mut file, "review.trackingOptions", json!({"trackMoves":false}));
    assert!(!file.doc.settings.track_moves);
}

#[test]
fn workflow_controls_stay_available_where_they_only_read_or_change_the_view() {
    for mode in ["readOnly", "comments", "forms"] {
        let mut file = editor("Top\nEntry");
        protect(&mut file, mode);
        for verb in ["file.info", "file.privacy", "file.inspect", "view.zoom", "caret.right"] {
            assert!(file.why_disabled(verb).is_none(), "{verb} in {mode}");
        }
        let comment_reason = file.why_disabled("review.newComment");
        assert_eq!(comment_reason.is_none(), mode == "comments");
        assert!(file.why_disabled("text.insert").is_some());
        assert_eq!(file.why_disabled("review.trackingOptions"), None);
        blocked(&mut file, &[("review.trackingOptions", json!({"trackMoves":false}))]);
        assert!(file.doc.settings.track_moves);
        run(&mut file, "review.trackingOptions", json!({"insertColor":"003355"}));
        for id in ["file.info", "file.privacy", "file.inspect"] {
            run(&mut file, id, json!({}));
        }
        run(&mut file, "file.versions", json!({"save":"snapshot"}));
        stop(&mut file);
        exception(&mut file, "Entry");
        protect(&mut file, "readOnly");
        assert_eq!(file.why_disabled("format.bold"), None);
        assert_eq!(file.why_disabled("text.insert"), None);
    }
}

#[test]
fn global_commands_need_protection_stopped_across_every_mode() {
    let operations = [
        ("file.properties", json!({"title":"Updated","custom":{"Owner":"Jo"}})),
        ("file.privacyOptions", json!({"removePersonalInfo":true})),
        ("file.inspect", json!({"remove":["comments"]})),
        ("file.setAuthor", json!({"name":"Jo"})),
        ("file.versions", json!({"restore":0})),
    ];
    for mode in ["readOnly", "comments", "forms", "trackedChanges"] {
        let mut file = editor("Original form");
        run(&mut file, "file.versions", json!({"save":"original"}));
        let previous_author = file.author.clone();
        run(&mut file, COMMAND, json!({"mode":mode,"password":"fixture only"}));
        blocked(&mut file, &operations);
        assert_eq!(file.author, previous_author);
        assert_eq!(file.versions.len(), 1);
        run(&mut file, COMMAND, json!({"stop":true,"password":"fixture only"}));
        run(&mut file, "file.versions", json!({"restore":0}));
        assert!(!enforced(&file.doc));
        assert!(file.doc.settings.protect_hash.is_empty());
        for (command, args) in &operations[..4] {
            run(&mut file, command, args.clone());
        }
        assert_eq!(file.author, "Jo");
        assert!(file.doc.settings.remove_personal_info);
        assert_eq!(file.doc.core.title, "Updated");
    }
}

#[test]
fn document_wide_state_and_existing_story_metadata_are_compared() {
    let mut original = Document::from_text("Main body");
    original.glossary.push(skaf_docs_model::BuildingBlock {
        name: "notice".into(),
        blocks: vec![skaf_docs_model::para_block(Paragraph::with_text("Annex", CharProps::default()))],
        ..Default::default()
    });
    let story = original.add_part(PartKind::Header, Vec::new());
    let variations: [fn(&mut Document); 4] = [
        |doc| doc.core.title = "Different".into(),
        |doc| doc.settings.remove_personal_info = true,
        |doc| {
            doc.glossary[0].blocks[0] =
                skaf_docs_model::para_block(Paragraph::with_text("Annex", CharProps { lang: Some("fi-FI".into()), ..Default::default() }))
        },
        |doc| Arc::make_mut(&mut doc.styles).default_chr.bold = Some(true),
    ];
    assert!(outside_unchanged(&original, &original.clone(), "Jo"));
    for edit in variations {
        let mut candidate = original.clone();
        edit(&mut candidate);
        assert!(!outside_unchanged(&original, &candidate, "Jo"));
    }
    let mut candidate = original.clone();
    candidate.parts.get_mut(&story).unwrap().kind = PartKind::Footer;
    assert!(!outside_unchanged(&original, &candidate, "Jo"));
}

#[test]
fn explicit_stop_is_required_for_active_editing_and_password_protection() {
    let mut file = editor("Front\nResponse");
    exception(&mut file, "Response");
    protect(&mut file, "readOnly");
    blocked(&mut file, &[("file.protect", json!({"mode":"none"})), (COMMAND, json!({"mode":"comments"}))]);
    stop(&mut file);
    assert!(!enforced(&file.doc));
    for (mode, formatting) in [("readOnly", true), ("none", true), ("forms", false)] {
        let mut file = editor("Front\nResponse");
        if mode != "forms" {
            exception(&mut file, "Response");
        }
        if mode == "forms" {
            select(&mut file, "Response");
            run(&mut file, "developer.dropDown", json!({"items":["Yes","No"],"tag":"answer"}));
        }
        run(&mut file, COMMAND, json!({"mode":mode,"formatting":formatting,"password":"example password","lockedStyles":["Heading1"]}));
        if mode == "forms" {
            run(&mut file, "developer.chooseItem", json!({"control":"answer","value":"Yes"}));
        }
        let bytes = crate::io::save_bytes("reply.docx", &file.doc).unwrap_or_else(|error| panic!("saving {mode}: {error}"));
        file = Session::new(crate::io::open_bytes("reply.docx", &bytes).unwrap());
        assert_eq!(state(&file)["protection"], mode);
        assert_eq!(state(&file)["formatting"], formatting);
        assert_eq!(state(&file)["password"], true);
        assert_eq!(file.doc.perm_ranges().len(), usize::from(mode != "forms"));
        assert!(file.doc.styles.get("Heading1").is_some_and(|style| style.locked));
        let password = [("w:algorithmName", "SHA-512")];
        assert!(file.doc.settings.protect_hash.iter().any(|(key, value)| password.contains(&(key.as_str(), value.as_str()))));
        blocked(
            &mut file,
            &[
                (COMMAND, json!({"stop":true})),
                (COMMAND, json!({"stop":true,"password":"incorrect"})),
                (COMMAND, json!({"mode":"trackedChanges","password":"different"})),
            ],
        );
        if mode == "forms" {
            assert!(visible(&file).contains("Yes"));
            select(&mut file, "Front");
            blocked(&mut file, &[("text.insert", json!({"text":"Other"}))]);
        }
        run(&mut file, COMMAND, json!({"stop":true,"password":"example password"}));
        assert!(!enforced(&file.doc));
        assert!(file.last_command.as_ref().is_none_or(|(_, args)| args.get("password").is_none()));
    }
}

#[test]
fn docx_password_check_preserves_known_legacy_and_rejects_unknown_metadata() {
    for (algorithm, available) in [("4", true), ("1", false)] {
        let mut file = editor("Legacy packet");
        file.doc.settings.protection = Some("readOnly".into());
        // Fixed ECMA-376-compatible fixture with password "Example".
        file.doc.settings.protect_hash = [
            ("w:cryptProviderType", "rsaFull"),
            ("w:cryptAlgorithmClass", "hash"),
            ("w:cryptAlgorithmType", "typeAny"),
            ("w:cryptAlgorithmSid", algorithm),
            ("w:cryptSpinCount", "100000"),
            ("w:hash", "pEWelKoH6SVpvMmyPAJ8bHA/g/s="),
            ("w:salt", "AAECAwQFBgcICQoLDA0ODw=="),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
        blocked(&mut file, &[(COMMAND, json!({"stop":true,"password":"unrelated"})), (COMMAND, json!({"stop":true}))]);
        let attempt = file.run(COMMAND, &json!({"stop":true,"password":"Example"}));
        if available {
            assert!(attempt.is_ok());
            assert!(!enforced(&file.doc));
        } else {
            assert!(attempt.unwrap_err().to_string().contains(super::super::UNSUPPORTED_PASSWORD));
            assert!(enforced(&file.doc));
        }
    }
}

#[test]
fn recipient_navigation_can_continue_without_altering_a_protected_document() {
    let mut file = editor("Dear guest");
    select(&mut file, "guest");
    run(&mut file, "mailings.insertField", json!({"field":"Guest"}));
    run(&mut file, "mailings.recipients", json!({"rows":[{"Guest":"Jo"},{"Guest":"Lia"}]}));
    run(&mut file, "mailings.preview", json!({"value":true}));
    assert!(visible(&file).contains("Jo"));
    protect(&mut file, "readOnly");
    let saved = file.doc.clone();
    run(&mut file, "mailings.recipients", json!({"rows":[{"Guest":"Noa"}]}));
    run(&mut file, "mailings.filterRecipients", json!({"rules":[{"field":"Guest","op":"equal","value":"Noa"}]}));
    run(&mut file, "mailings.sortRecipients", json!({"field":"Guest","descending":false}));
    run(&mut file, "mailings.editRecipients", json!({"rows":[{"Guest":"Sal"}]}));
    blocked(&mut file, &[("mailings.next", json!({})), ("insert.editHeader", json!({})), ("insert.editFooter", json!({}))]);
    assert_eq!(file.doc, saved);
}
