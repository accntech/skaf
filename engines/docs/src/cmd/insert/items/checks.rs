use super::*;
use serde_json::json;
use skaf_docs_model::{Document, StoryRef};

fn displayed(doc: &Document) -> &str {
    let [field] = doc.body[0].as_para().unwrap().objects.as_slice() else { panic!("expected one field") };
    let InlineObject::Field { result, .. } = field else { panic!("expected a scalar field") };
    result
}

#[test]
fn inherited_date_locale_survives_save_and_refresh() {
    let mut session = Session::new(Document::new());
    std::sync::Arc::make_mut(&mut session.doc.styles).default_chr.lang = Some("pt-BR".into());
    let picture = "d 'de' MMMM 'de' yyyy";
    session.run("insert.dateTime", &json!({"format": picture, "update": true})).unwrap();
    let expected = format_date_in(picture, Some("pt-BR"));
    assert_eq!(displayed(&session.doc), expected);
    let bytes = skaf_docs_docx::write(&session.doc).unwrap();
    let mut doc = skaf_docs_docx::read(&bytes).unwrap();
    crate::cmd::references::refresh_date_fields(&mut doc);
    assert_eq!(displayed(&doc), expected);
}

#[test]
fn literal_date_uses_selected_language_without_a_field() {
    let mut session = Session::new(Document::new());
    session.run("insert.dateTime", &json!({"format": "MMMM", "language": "pt-BR", "update": false})).unwrap();
    assert_eq!(session.doc.plain_text(StoryRef::Body), format_date_in("MMMM", Some("pt-BR")));
    let para = session.doc.body[0].as_para().unwrap();
    assert!(para.objects.is_empty());
    assert_eq!(para.props_of_char(0).lang.as_deref(), Some("pt-BR"));
}

#[test]
fn date_picture_tokens_follow_civil_locale_and_unicode_quotes() {
    let value = |language, picture| format_date_parts_in(picture, Some(language), 2026, 10, 20, (12, 0, 0), 2);
    assert_eq!(value("pt-BR", "d''MM 'd''água' MMMM"), "20'10 d'água outubro");
    assert_eq!(value("pt-BR", "ddd MMM"), "sáb out");
    assert_eq!(value("pt-BR", "yyyy 'literal Ω"), "2026 literal Ω");
    assert_eq!(value("de-DE", "ddd, d. MMMM yyyy"), "Sa, 20. Oktober 2026");
    assert_eq!(value("de-CH", "h:mm A/P"), "12:00 PM");
    assert_eq!(default_date_picture(Some("de-CH")), "dd.MM.yyyy");
    assert_eq!(default_time_picture(Some("de-DE")), "HH:mm");
    assert_eq!(default_time_picture(Some("en-US")), "h:mm am/pm");
    for tag in ["de-AT", "de_at", "de-DE", "de-CH"] {
        let expected = if tag.eq_ignore_ascii_case("de-at") || tag == "de_at" { "Jänner Jän" } else { "Januar Jan" };
        assert_eq!(format_date_parts_in("MMMM MMM", Some(tag), 2026, 1, 15, (12, 0, 0), 0), expected);
    }
}

#[test]
fn bare_time_refresh_uses_document_clock_conventions() {
    for lang in ["de-DE", "de-CH", "en-US"] {
        let mut session = Session::new(Document::new());
        session.run("review.language", &json!({"lang": lang, "default": true})).unwrap();
        session.run("insert.field", &json!({"instr":"TIME","result":"stale"})).unwrap();
        crate::cmd::references::refresh_date_fields(&mut session.doc);
        let value = displayed(&session.doc);
        assert!(!value.is_empty() && value != "stale");
        assert_eq!(value.contains("AM") || value.contains("PM"), lang == "en-US");
    }
}

#[test]
fn invalid_insert_arguments_do_not_replace_the_selection() {
    let mut session = Session::new(Document::from_text("Keep this"));
    session.run("select.all", &json!({})).unwrap();
    let before = session.doc.clone();
    for (command, args) in [
        ("insert.dateTime", json!({"format":"before \"after\"","update":true})),
        ("insert.field", json!({"instr":"X","result":" ".repeat(MAX_CONTENT_BYTES+1)})),
        ("insert.symbol", json!({"char":"é".repeat(65)})),
    ] {
        assert!(session.run(command, &args).is_err(), "{command}");
        assert_eq!(session.doc, before, "{command}");
    }
}
