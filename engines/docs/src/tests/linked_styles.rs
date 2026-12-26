use super::{para_style, run};
use crate::Session;
use serde_json::json;
use skaf_docs_model::{
    Document, Pos,
    styles::{Style, StyleKind},
};
use std::{ops::Range, sync::Arc};

const PARA: &str = "EditorialExtract";
const RUN: &str = "EditorialExtractInline";
const TITLE: &str = "Editorial Extract";
const LINE: &str = "The archived invoice";
const WORD: Range<usize> = 4..12;

fn editorial_session() -> Session {
    let mut document = Document::from_text(&format!("{LINE}\nCourier receipt"));
    for (id, name, kind, partner) in [(PARA, TITLE, StyleKind::Paragraph, RUN), (RUN, "Editorial Extract Inline", StyleKind::Character, PARA)] {
        Arc::make_mut(&mut document.styles).upsert(Style {
            id: id.into(),
            name: name.into(),
            kind,
            linked: Some(partner.into()),
            ..Style::default()
        });
    }
    let mut session = Session::new(document);
    run(&mut session, "para.style", json!({"style": "Quote"}));
    session
}

fn select(session: &mut Session, ends: ((usize, usize), (usize, usize))) {
    let ((first, start), (last, end)) = ends;
    run(session, "select.range", json!({"anchor": Pos::body(first, start), "focus": Pos::body(last, end)}));
}

#[test]
fn linked_style_on_partial_text_styles_only_the_selection() {
    let mut session = editorial_session();
    select(&mut session, ((0, 0), (0, LINE.len())));
    run(&mut session, "format.color", json!({"color": "383B79"}));
    let position = Pos::body(0, 0);
    let color = session.doc.para_at(&position).unwrap().props_of_char(WORD.start).color.expect("color applied");
    select(&mut session, ((0, WORD.end), (0, WORD.start)));
    let document = session.doc.clone();
    let selection = session.sel.clone();

    run(&mut session, "para.style", json!({"style": TITLE}));
    assert_eq!(session.sel, selection);
    let package = crate::io::save_bytes("extract.docx", &session.doc).unwrap();
    let imported = crate::io::open_bytes("extract.docx", &package).unwrap();
    for checked in [&session.doc, &imported] {
        let line = checked.para_at(&position).unwrap();
        assert_eq!((line.props.style.as_deref(), line.text.as_str()), (Some("Quote"), LINE));
        for (offset, _) in LINE.char_indices() {
            let properties = line.props_of_char(offset);
            assert_eq!((properties.style.as_deref(), properties.color), (WORD.contains(&offset).then_some(RUN), Some(color)), "{offset}");
        }
    }
    run(&mut session, "edit.undo", json!({}));
    assert_eq!((session.doc, session.sel), (document, selection));
}

#[test]
fn linked_style_keeps_paragraph_application_outside_a_partial_selection() {
    for (start, end, second_style) in [
        ((0, WORD.start), (0, WORD.start), None),
        ((0, 0), (0, LINE.len()), None),
        ((0, WORD.start), (1, 0), None),
        ((0, WORD.start), (1, 7), Some(PARA)),
    ] {
        let mut session = editorial_session();
        select(&mut session, (start, end));
        run(&mut session, "para.style", json!({"style": PARA}));
        assert_eq!((para_style(&session, 0).as_deref(), para_style(&session, 1).as_deref()), (Some(PARA), second_style));
        let line = session.doc.para_at(&Pos::body(0, 0)).unwrap();
        assert!(LINE.char_indices().all(|(offset, _)| line.props_of_char(offset).style.is_none()));
    }
}

#[test]
fn partial_selection_keeps_paragraph_application_without_a_character_link() {
    for (command, target, expected) in [
        ("para.style", None, PARA),
        ("para.style", Some("UnregisteredCharacterStyle"), PARA),
        ("para.style", Some("Quote"), PARA),
        ("para.heading1", None, "Heading1"),
    ] {
        let mut session = editorial_session();
        if command == "para.style" {
            Arc::make_mut(&mut session.doc.styles).get_mut(PARA).unwrap().linked = target.map(str::to_owned);
        }
        select(&mut session, ((0, WORD.start), (0, WORD.end)));
        let params = if command == "para.style" { json!({"style": PARA}) } else { json!({}) };
        run(&mut session, command, params);
        let applied = para_style(&session, 0);
        assert_eq!(applied.as_deref(), Some(expected), "{command} {target:?}");
    }
}

#[test]
fn partial_selection_cannot_apply_a_locked_linked_character_style() {
    let mut session = editorial_session();
    run(&mut session, "review.restrict", json!({"mode": "none", "formatting": true, "lockedStyles": [RUN]}));
    select(&mut session, ((0, WORD.start), (0, WORD.end)));
    let before = (session.doc.clone(), session.sel.clone());
    let error = session.run("para.style", &json!({"style": PARA})).unwrap_err();
    assert!(error.to_string().contains("is locked"), "{error}");
    assert_eq!((session.doc, session.sel), before);
}
