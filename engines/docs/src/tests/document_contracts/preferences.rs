use super::*;

fn default(e: &Session) -> Option<&str> {
    e.doc.styles.default_chr.lang.as_deref()
}

#[test]
fn locales_respect_a_user_override_and_auto_restores_the_os_locale() {
    let mut editor = s();
    editor.system_region = skaf_docs_geom::Region::from_tag("en_GB.UTF-8");
    editor.set_editing_language(editor.region_english().as_deref());
    assert_eq!(default(&editor), Some("en-GB"));
    for (region, language) in [("en-AU", Some("en-AU")), ("en-US", None), ("en-CA", Some("en-CA")), ("pl-PL", None), ("auto", Some("en-GB"))] {
        run(&mut editor, "file.options", json!({"region":region}));
        assert_eq!(editor.region_english().as_deref(), language);
    }
    editor.system_region = skaf_docs_geom::Region::from_tag("fr-FR");
    assert_eq!(editor.region_english(), None);
    editor.system_region = skaf_docs_geom::Region::from_tag("spa_MX.UTF-8");
    assert_eq!(editor.region_spanish(), "es-MX");
    editor.system_region = skaf_docs_geom::Region::from_tag("es_UY.UTF-8");
    editor.set_editing_language(Some(&editor.region_spanish()));
    assert_eq!(default(&editor), Some("es-UY"));
    for (region, expected) in
        [("es-419", "es-419"), ("es-ES", "es-ES"), ("es-MX", "es-MX"), ("fr-FR", "es-ES"), ("en-US", "es-ES"), ("auto", "es-UY")]
    {
        run(&mut editor, "file.options", json!({"region":region}));
        assert_eq!(editor.region_spanish(), expected);
    }
}

#[test]
fn language_updates_validate_before_mutation_and_support_unchecked_text() {
    let mut e = draft("Hello wrold");
    action(&mut e, "select.all");
    let id = "review.language";
    let before = e.doc.clone();
    for bad in [json!({"lang":""}), json!({"lang":"a bad tag"}), json!({"default":true,"noProof":true})] {
        assert!(e.run(id, &bad).is_err());
        assert_eq!(e.doc, before);
    }
    for (args, lang, count) in [
        (json!({"noProof":true}), "en-US", 0),
        (json!({"noProof":false}), "en-US", 1),
        (json!({"lang":"PL"}), "pl", -1),
        (json!({}), "en-US", 1),
        (json!({"lang":"zxx"}), "zxx", 0),
    ] {
        run(&mut e, id, args);
        let state = action(&mut e, "format.state");
        assert_eq!(state["lang"], lang);
        if lang == "en-US" {
            assert_eq!(state["noProof"], count == 0);
        }
        if count >= 0 {
            assert_eq!(action(&mut e, "review.issues").as_array().unwrap().len(), count as usize);
        }
    }
}

#[test]
fn every_new_cell_inherits_the_caret_language() {
    for tag in ["pl-PL", "fr-FR"] {
        let mut e = s();
        run(&mut e, "review.language", json!({"lang":tag}));
        run(&mut e, "text.insert", json!({"text":"Intro"}));
        action(&mut e, "text.newParagraph");
        let response = run(&mut e, "insert.table", json!({"rows":2,"cols":2}));
        let block = response["table"][0].as_u64().unwrap() as usize;
        for i in 0..4 {
            let pos = json!({"story":"body","path":[block,i/2,i%2,0],"off":0});
            run(&mut e, "caret.set", json!({"pos":pos}));
            assert_eq!(action(&mut e, "format.state")["lang"], tag);
            run(&mut e, "text.insert", json!({"text":format!("Cell {i}")}));
            let cell = &e.doc.body[block].as_table().unwrap().rows[i / 2].cells[i % 2];
            let line = cell.blocks[0].as_para().unwrap();
            assert_eq!(line.mark.lang.as_deref(), Some(tag));
            assert_eq!(line.props_of_char(0).lang.as_deref(), Some(tag));
        }
    }
}

#[test]
fn language_precedence_depends_on_origin_and_document_state() {
    let mut e = s();
    e.set_editing_language(Some("pl-PL"));
    assert!(!e.dirty && !e.can_undo());
    run(&mut e, "text.insert", json!({"text":"Woda"}));
    e.set_editing_language(None);
    assert_eq!(default(&e), Some("pl-PL"));
    e.set_editing_language(Some("pl"));
    action(&mut e, "file.new");
    assert_eq!(default(&e), Some("pl"));
    e.set_editing_language(Some("bad tag"));
    assert_eq!(e.editing_lang, None);
    run(&mut e, "review.language", json!({"default":true,"lang":"FR_fr"}));
    let prefs = serde_json::to_value(&e.prefs).unwrap();
    run(&mut e, "review.language", json!({"lang":"en-GB"}));
    action(&mut e, "edit.undo");
    action(&mut e, "file.new");
    assert_eq!(default(&e), Some("fr-FR"));
    let mut back = s();
    back.prefs = serde_json::from_value(prefs).unwrap();
    back.set_editing_language(Some("pl-PL"));
    assert!(!back.dirty && !back.can_undo());
    assert_eq!(default(&back), Some("fr-FR"));
    action(&mut back, "file.new");
    let mut input = Document::from_text("Imported");
    Arc::make_mut(&mut input.styles).default_chr.lang = Some("en-GB".into());
    for (file, data, language) in [("list.txt", b"Bonjour".to_vec(), "fr-FR"), ("kept.docx", skaf_docs_docx::write(&input).unwrap(), "en-GB")] {
        run(&mut back, "file.open", json!({"path":file,"data":cmd::insert::base64_encode(&data)}));
        back.set_editing_language(Some("ru-RU"));
        assert_eq!(default(&back), Some(language));
    }
    run(&mut back, "file.new", json!({"template":"letter"}));
    assert_eq!(default(&back), Some("en-US"));
}

#[test]
fn bad_preferences_and_protected_edits_do_not_poison_future_documents() {
    for value in [Value::Null, json!(42), json!([]), json!("bad tag")] {
        let mut e = s();
        e.prefs = serde_json::from_value(json!({"defaultLanguage":value,"detectLanguage":false})).unwrap();
        e.set_editing_language(Some("pl-PL"));
        assert_eq!(default(&e), Some("pl-PL"));
        assert!(!e.prefs.detect_language);
    }
    for prior in [Some("pl-PL"), None] {
        let mut e = Session::new(Document::from_text("Start\nAllowed range\nFinish"));
        e.prefs.default_language = prior.map(str::to_owned);
        e.set_editing_language(Some("en-US"));
        select(&mut e, "Allowed range");
        run(&mut e, "review.restrict", json!({"exception":"add"}));
        run(&mut e, "review.restrict", json!({"mode":"readOnly"}));
        select(&mut e, "Allowed");
        run(&mut e, "review.language", json!({"lang":"en-GB"}));
        let old = (e.doc.clone(), e.undo_labels(), serde_json::to_value(&e.prefs).unwrap());
        let err = e.run("review.language", &json!({"lang":"fr-FR","default":true})).unwrap_err();
        assert!(err.to_string().contains("only the editable regions"));
        assert_eq!(old, (e.doc.clone(), e.undo_labels(), serde_json::to_value(&e.prefs).unwrap()));
        let mut back = s();
        back.prefs = serde_json::from_value(old.2).unwrap();
        back.set_editing_language(Some("en-US"));
        action(&mut back, "file.new");
        assert_eq!(default(&back), Some(prior.unwrap_or("en-US")));
    }
}
