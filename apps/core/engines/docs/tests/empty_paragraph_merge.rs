#![cfg(test)]

use document::{CharProps, Document, Path, Pos, StoryRef};
use layout::outline;
use serde_json::{Value, json};
use skaf_docs_engine::{Selection, Session};

const BODY: &str = "A mixed style paragraph.";
const HEADING: &str = "An indexable title";

fn command(session: &mut Session, name: &str, input: &Value) {
    session.run(name, input).unwrap_or_else(|error| panic!("{name} failed: {error}"));
}

fn paragraph(doc: &mut Document, index: usize) -> &mut document::Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(index)).expect("fixture paragraph")
}

fn editing_session() -> Session {
    let input = format!("\n{BODY}\n{HEADING}\n");
    let mut session = Session::new(Document::from_text(&input));
    command(&mut session, "para.style", &json!({ "style": "Heading1" }));
    paragraph(&mut session.doc, 0).mark = CharProps { size: Some(37.0), bold: Some(true), font: Some("Inter".into()), ..Default::default() };
    let body = paragraph(&mut session.doc, 1);
    body.mark = CharProps { size: Some(13.0), bold: Some(false), ..Default::default() };
    body.format(2, 13, &|run| run.italic = Some(true)).expect("body formatting");
    paragraph(&mut session.doc, 2).props.style = Some("Heading2".into());
    session
}

fn outline_after_merge(doc: &Document) {
    assert_eq!(&outline::levels(doc)[..2], &[outline::BODY, 2]);
}

#[test]
fn merging_an_empty_heading_retains_the_other_paragraph_and_its_history() {
    let heading = Pos::body(0, 0);
    let body = Pos::body(1, 0);
    let gestures = [
        ("text.delete", Selection::caret(heading.clone())),
        ("text.backspace", Selection::caret(body.clone())),
        ("text.delete", Selection::new(heading.clone(), body.clone())),
        ("text.delete", Selection::new(body.clone(), heading.clone())),
    ];
    let no_args = json!({});
    for (operation, selection) in gestures {
        for pending_size in [None, Some(46.0)] {
            let mut session = editing_session();
            let expected = session.doc.para_at(&body).expect("original body").clone();
            session.sel = selection.clone();
            if let Some(size) = pending_size {
                session.set_pending_props(CharProps { size: Some(size), bold: Some(true), ..Default::default() });
            }
            let before = serde_json::to_value(&session.doc.body).unwrap();

            command(&mut session, operation, &no_args);
            let survivor = session.doc.para_at(&heading).expect("merged body");
            assert_eq!(survivor.text, expected.text);
            assert_eq!(survivor.props, expected.props);
            assert_eq!(survivor.mark, expected.mark);
            assert_eq!(serde_json::to_value(&survivor.runs).unwrap(), serde_json::to_value(&expected.runs).unwrap());
            let resolved = |p: &document::Paragraph| {
                let c = session.doc.styles.resolve_char(p.props.style.as_deref(), p.props_of_char(0));
                (c.font, c.size, c.bold, c.italic)
            };
            assert_eq!(resolved(survivor), resolved(&expected));
            assert!(session.pending_props().is_none());
            outline_after_merge(&session.doc);

            let after = serde_json::to_value(&session.doc.body).unwrap();
            for (action, state) in [("edit.undo", before), ("edit.redo", after)] {
                command(&mut session, action, &no_args);
                assert_eq!(serde_json::to_value(&session.doc.body).unwrap(), state);
            }
        }
    }
}

#[test]
fn the_body_survives_docx_but_appears_only_once_after_adding_a_toc() {
    let mut session = editing_session();
    command(&mut session, "text.delete", &json!({}));
    outline_after_merge(&session.doc);
    let package = docx::write(&session.doc).expect("save DOCX");
    let restored = docx::read(&package).expect("open saved DOCX");
    outline_after_merge(&restored);
    let first = restored.para_at(&Pos::body(0, 0)).expect("body");
    assert!(first.props.style.is_none());
    assert_eq!(first.mark.size, Some(13.0));
    assert_eq!(first.props_of_char(4).italic, Some(true));

    let mut session = Session::new(restored);
    session.sel = Selection::caret(Pos::body(2, 0));
    command(&mut session, "references.toc", &json!({ "levels": 3 }));
    let text = session.doc.plain_text(StoryRef::Body);
    assert_eq!(text.matches(BODY).count(), 1, "{text}");
    assert_eq!(text.matches(HEADING).count(), 2, "{text}");
}
