use serde_json::json;
use skaf_docs::{
    Selection,
    doc::{
        Document, Path, Pos, StoryRef,
        para::{InlineObject, NoteKind, OBJ},
    },
    editor_session,
};

#[test]
fn note_insertion_preserves_selection_and_uses_its_end() {
    let text = "Before café and after.";
    let start = "Before ".len();
    let end = "Before café".len();

    for (command, expected_kind) in [
        ("references.footnote", NoteKind::Footnote),
        ("references.endnote", NoteKind::Endnote),
    ] {
        for (anchor, focus) in [(start, end), (end, start), (end, end)] {
            let mut session = editor_session(Document::from_text(text));
            session.sel = Selection {
                anchor: Pos::body(0, anchor),
                focus: Pos::body(0, focus),
            };
            let before = session.doc.clone();
            let selection = session.sel.clone();

            let result = session.run(command, &json!({})).unwrap();
            let paragraph = session.doc.para(StoryRef::Body, &Path::top(0)).unwrap();
            assert_eq!(
                paragraph.text,
                format!("{}{OBJ}{}", &text[..end], &text[end..])
            );
            let Some(InlineObject::NoteRef { kind, id, .. }) = paragraph.object_at(end) else {
                panic!("expected {command} marker at the end of the selection");
            };
            assert_eq!(*kind, expected_kind);
            assert_eq!(result["id"], json!(id));
            assert_eq!(
                session.sel,
                Selection::caret(session.doc.end_of(StoryRef::Part(*id)))
            );

            session.run("edit.undo", &json!({})).unwrap();
            assert_eq!(session.doc, before);
            assert_eq!(session.sel, selection);
        }
    }
}
