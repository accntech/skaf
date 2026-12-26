use super::*;

fn make(title: &str, footer: &str, reverse: bool) -> Document {
    let mut doc = Document::from_text("Chapter");
    let block = |value: &str| vec![para_block(Paragraph::with_text(value, Default::default()))];
    let mut items = [(skaf_docs_model::PartKind::Header, title), (skaf_docs_model::PartKind::Footer, footer)];
    if reverse {
        items.reverse()
    }
    for (kind, text) in items {
        let id = doc.add_part(kind, block(text));
        if kind == skaf_docs_model::PartKind::Header {
            doc.last_section.headers.default = Some(id)
        } else {
            doc.last_section.footers.default = Some(id)
        }
    }
    doc
}
fn margins(doc: &Document) -> [String; 2] {
    [doc.last_section.headers.default, doc.last_section.footers.default].map(|id| doc.plain_text(StoryRef::part(id.unwrap())))
}
#[test]
fn compare_running_stories_uses_the_slot_and_resolves_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.docx");
    crate::io::save_path(&path, &make("New title", "July", false)).unwrap();
    for (flag, resolve) in [(true, "review.acceptAll"), (true, "review.rejectAll"), (false, "review.acceptAll")] {
        let mut app = Session::new(make("Old title", "May", true));
        let result = app.run("review.compare", &json!({"path":path,"headersFooters":flag})).unwrap();
        assert_eq!(result["notHonoured"], json!([]));
        assert_eq!(result["changes"], if flag { 2 } else { 0 });
        app.run(resolve, &json!({})).unwrap();
        let expected = if flag && resolve == "review.acceptAll" { ["New title", "July"] } else { ["Old title", "May"] };
        assert_eq!(margins(&app.doc), expected);
        let saved = dir.path().join("checked.docx");
        crate::io::save_path(&saved, &app.doc).unwrap();
        assert_eq!(margins(&crate::io::open_path(&saved).unwrap()), expected);
    }
}
#[test]
fn mismatched_slots_are_reported_without_overwriting_a_story() {
    let mut app = Session::new(make("Draft", "May", false));
    let result = app.run("review.compare", &json!({"text":"Chapter","headersFooters":true})).unwrap();
    assert_eq!(result["notHonoured"], json!(["headersFooters"]));
    assert_eq!(margins(&app.doc), ["Draft", "May"]);
}
