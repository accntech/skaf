use super::*;

#[test]
fn note_marker_styles_do_not_escape_into_the_next_word() {
    for (kind, style) in [("footnote", "FootnoteReference"), ("endnote", "EndnoteReference")] {
        let mut e = draft("End");
        run(&mut e, &format!("references.{kind}"), json!({"text":"citation"}));
        let end = e.doc.end_of(StoryRef::Body);
        let p = e.doc.para_at(&end).unwrap();
        assert_eq!(p.props_at(p.len()).style.as_deref(), Some(style));
        e.sel = crate::Selection::caret(end);
        assert!(e.typing_props().style.is_none());
        run(&mut e, "text.insert", json!({"text":"!"}));
        let p = e.doc.para_at(&e.sel.drag.end).unwrap();
        assert!(p.props_of_char(p.len() - 1).style.is_none());
    }
}

#[test]
fn rtf_list_labels_leave_the_content_intact() {
    let lines = "Jan\nFeb\nMar";
    for kind in ["numbering", "defineBullet", "multilevel", "bullets"] {
        let mut e = Session::new(Document::from_text(lines));
        action(&mut e, "select.all");
        action(&mut e, &format!("para.{kind}"));
        let data = crate::io::save_bytes("months.rtf", &e.doc).unwrap();
        let doc = crate::io::open_bytes("months.rtf", &data).unwrap();
        assert_eq!(doc.plain_text(StoryRef::Body), lines);
    }
}

#[test]
fn independent_margin_updates_compose() {
    let mut e = s();
    run(&mut e, "insert.table", json!({"rows":2,"cols":2}));
    let path = e.sel.drag.end.path.cell().unwrap().0;
    let mut values = [0., 5.4, 0., 5.4];
    for (index, key, n) in [(2, "bottom", 11.), (1, "left", 8.), (0, "top", 4.), (3, "right", 7.)] {
        values[index] = n;
        run(&mut e, "table.cellMargins", json!({(key):n}));
        assert_eq!(e.doc.table(StoryRef::Body, &path).unwrap().props.cell_margins, Some(values));
    }
    run(&mut e, "table.cellMargins", json!({"left":0,"right":0}));
    assert_eq!(e.doc.table(StoryRef::Body, &path).unwrap().props.cell_margins, Some([4., 0., 11., 0.]));
}

#[test]
fn ui_backlog_limits_entries_and_total_bytes() {
    let mut e = s();
    let payload = json!({"text":"A".repeat(1024*1024)});
    for _ in 0..201 {
        e.run("edit.pasteSpecial", &payload).unwrap();
        action(&mut e, "edit.goto");
    }
    assert!(e.ui_requests.len() <= 64);
    assert!(serde_json::to_vec(&e.ui_requests).unwrap().len() < 4 * 1024 * 1024);
}

#[test]
fn composition_identity_follows_body_swaps_and_equation_lifetime() {
    let mut e = s();
    let mut epoch = e.ime_body_epoch();
    run(&mut e, "text.insert", json!({"text":"T"}));
    assert_eq!(e.ime_body_epoch(), epoch);
    run(&mut e, "insert.equation", json!({"linear":"2n+1"}));
    let token = e.math.as_ref().unwrap().session;
    assert!(e.run("document.setText", &json!({})).is_err());
    assert_eq!(e.math.as_ref().unwrap().session, token);
    for _ in 0..2 {
        run(&mut e, "document.setText", json!({"text":"T"}));
        assert!(e.math.is_none());
        assert!(e.ime_body_epoch() > epoch);
        epoch = e.ime_body_epoch();
    }
    assert!(e.undo() && e.ime_body_epoch() > epoch);
}

#[test]
fn repeated_removal_of_a_redline_is_inert() {
    let mut e = draft("July");
    run(&mut e, "review.trackChanges", json!({"value":true}));
    let region = crate::Selection::new(Pos::body(0, 1), Pos::body(0, 3));
    e.sel = region.clone();
    action(&mut e, "text.backspace");
    let prior = (e.doc.revisions.len(), e.ime_state_revision().unwrap());
    e.sel = region.clone();
    action(&mut e, "text.backspace");
    let edit = e.ime_edit_outcome();
    assert!(edit.classified && !(edit.content_changed || edit.state_changed));
    assert_eq!((e.doc.revisions.len(), e.ime_state_revision().unwrap()), prior);
    e.sel = region;
    assert!(e.ime_state_revision().unwrap() > prior.1);
}

#[test]
fn keyboard_substitutions_are_reported_to_composition_clients() {
    for (input, expected) in [("\"", Some("“")), ("Item (c) ", None), ("* ", None), ("K--r ", Some("K—r ")), ("Start  ", Some("Start. "))] {
        let mut e = s();
        if input.ends_with("  ") {
            run(&mut e, "tools.autocorrect", json!({"doubleSpacePeriod":true}));
        }
        for c in input.chars() {
            run(&mut e, "text.insert", json!({"text":c}));
        }
        let edit = e.ime_edit_outcome();
        assert!(edit.transformed, "{input:?}");
        if let Some(result) = expected {
            assert_eq!(text(&e), result);
        }
        if input.ends_with("  ") {
            assert!(edit.content_changed && edit.state_changed);
            action(&mut e, "edit.undo");
            assert_eq!(text(&e), input);
        }
    }
}
