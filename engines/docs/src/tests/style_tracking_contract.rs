use super::*;
use serde_json::Value;
use skaf_docs_model::{
    CharProps, Document, RevisionKind, Style, StyleKind,
    props::{Align, NumRef},
    styles::TableStyleParts,
};

fn editor(source: &str) -> Session {
    Session::new(Document::from_text(source))
}
fn click(edit: &mut Session, name: &str) -> Value {
    run(edit, name, json!({}))
}
fn tracking(edit: &mut Session) {
    run(edit, "review.trackChanges", json!({"value":true}));
}
fn change(edit: &mut Session, id: &str, chr: Value, para: Value) {
    let mut data = json!({"style":id});
    if !chr.is_null() {
        data["chr"] = chr;
    }
    if !para.is_null() {
        data["para"] = para;
    }
    run(edit, "styles.modify", data);
}
fn heading<'a>(edit: &'a Session, id: &str) -> &'a Style {
    edit.doc.styles.get(id).unwrap()
}
fn mutate<'a>(edit: &'a mut Session, id: &str) -> &'a mut Style {
    Arc::make_mut(&mut edit.doc.styles).get_mut(id).unwrap()
}
fn changed(edit: &Session, id: &str) -> bool {
    let style = heading(edit, id);
    style.chr_change.is_some() || style.para_change.is_some()
}
fn authors(edit: &mut Session) -> Vec<String> {
    click(edit, "review.changes").as_array().unwrap().iter().map(|ch| ch["author"].as_str().unwrap().into()).collect()
}

#[test]
fn text_revisions_are_visible_until_accepted() {
    let mut edit = editor("preceding");
    click(&mut edit, "caret.docEnd");
    tracking(&mut edit);
    run(&mut edit, "text.insert", json!({"text":" phrase"}));
    run(&mut edit, "select.text", json!({"text":"pre"}));
    edit.author = "Second author".into();
    click(&mut edit, "text.delete");
    assert_eq!(text(&edit), "preceding phrase");
    assert_eq!(click(&mut edit, "review.changes").as_array().unwrap().len(), 2);
    click(&mut edit, "review.acceptAll");
    assert_eq!(text(&edit), "ceding phrase");
}

#[test]
fn changes_to_the_same_style_by_one_author_share_the_original_properties() {
    let mut edit = editor("Section heading");
    tracking(&mut edit);
    change(&mut edit, "Heading1", json!({"bold":true}), Value::Null);
    change(&mut edit, "Heading1", Value::Null, json!({"align":"right"}));
    let style = heading(&edit, "Heading1");
    let character = style.chr_change.as_ref().unwrap();
    let paragraph = style.para_change.as_ref().unwrap();
    assert_eq!((character.edit.previous.bold, style.chr.bold), (None, Some(true)));
    assert_eq!((paragraph.edit.previous.align, style.para.align), (None, Some(Align::Right)));
    assert_eq!(character.edit.revision, paragraph.edit.revision);
    let list = click(&mut edit, "review.changes");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["kind"], "format");
    assert_eq!(list[0]["start"]["path"], json!([0]));
    let description = list[0]["description"].as_str().unwrap();
    for term in ["Chr", "bold", "Para", "align"] {
        assert!(description.contains(term), "{description}");
    }

    click(&mut edit, "caret.docEnd");
    click(&mut edit, "review.nextChange");
    let start = edit.doc.start_of(StoryRef::Body);
    assert_eq!(edit.sel.ordered(), (start.clone(), start));
    click(&mut edit, "review.reject");
    assert_eq!((heading(&edit, "Heading1").chr.bold, heading(&edit, "Heading1").para.align), (None, None));
    assert!(!changed(&edit, "Heading1"));
    assert!(authors(&mut edit).is_empty());
    change(&mut edit, "Heading1", json!({"bold":true}), Value::Null);
    click(&mut edit, "review.acceptAll");
    assert_eq!(heading(&edit, "Heading1").chr.bold, Some(true));
    assert!(edit.doc.revisions.is_empty());

    for (decision, want) in [("review.rejectAndNext", None), ("review.acceptAndNext", Some(true))] {
        change(&mut edit, "Heading1", json!({"italic":true}), Value::Null);
        click(&mut edit, "review.nextChange");
        click(&mut edit, decision);
        assert_eq!(heading(&edit, "Heading1").chr.italic, want);
        assert!(authors(&mut edit).is_empty());
    }
}

#[test]
fn matching_selection_updates_the_existing_style_revision() {
    let mut edit = editor("Weather");
    run(&mut edit, "styles.apply", json!({"style":"Heading1"}));
    tracking(&mut edit);
    change(&mut edit, "Heading1", json!({"bold":true}), Value::Null);
    select(&mut edit, (0, 0), (0, 7));
    click(&mut edit, "para.alignCenter");
    run(&mut edit, "styles.updateToMatch", json!({"style":"Heading1"}));
    let style = heading(&edit, "Heading1");
    assert_eq!(style.chr_change.as_ref().unwrap().edit.revision, style.para_change.as_ref().unwrap().edit.revision);
}

#[test]
fn a_word_range_keeps_unrelated_style_changes_but_the_whole_body_resolves_them() {
    for operation in ["review.accept", "review.reject"] {
        let mut edit = editor("first line");
        tracking(&mut edit);
        select(&mut edit, (0, 0), (0, 5));
        click(&mut edit, "format.bold");
        edit.author = "Casey".into();
        change(&mut edit, "Heading1", json!({"italic":true}), Value::Null);
        edit.author = "Robin".into();
        change(&mut edit, "Heading2", Value::Null, json!({"align":"center"}));
        select(&mut edit, (0, 0), (0, 5));
        click(&mut edit, operation);
        assert!(heading(&edit, "Heading1").chr_change.is_some());
        assert!(heading(&edit, "Heading2").para_change.is_some());
    }

    let mut edit = editor("erase retain");
    tracking(&mut edit);
    select(&mut edit, (0, 0), (0, 6));
    click(&mut edit, "text.delete");
    change(&mut edit, "Heading1", json!({"bold":true}), Value::Null);
    click(&mut edit, "select.all");
    click(&mut edit, "review.accept");
    assert_eq!(text(&edit), "retain");
    assert!(!changed(&edit, "Heading1"));
}

#[test]
fn navigating_one_style_revision_at_the_shared_anchor_resolves_only_that_revision() {
    for (decision, accept) in [("review.accept", true), ("review.reject", false)] {
        let mut edit = editor("Start");
        tracking(&mut edit);
        let update = |edit: &mut Session, swapped: bool| {
            for (id, author, bold) in [("Heading1", "Casey", !swapped), ("Heading2", "Robin", swapped)] {
                edit.author = author.into();
                change(edit, id, if bold { json!({"bold":true}) } else { json!({"italic":true}) }, Value::Null);
            }
        };
        update(&mut edit, false);
        let start = edit.doc.start_of(StoryRef::Body);
        let at_start = |edit: &Session| assert_eq!(edit.sel.ordered(), (start.clone(), start.clone()));
        click(&mut edit, "caret.docEnd");
        click(&mut edit, "review.nextChange");
        at_start(&edit);
        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,2)}));
        select(&mut edit, (0, 0), (0, 0));
        click(&mut edit, decision);
        assert!(changed(&edit, "Heading1") && changed(&edit, "Heading2"));
        click(&mut edit, "caret.docEnd");
        for _ in 0..2 {
            click(&mut edit, "review.nextChange");
            at_start(&edit);
        }
        click(&mut edit, decision);
        assert!(changed(&edit, "Heading1") && !changed(&edit, "Heading2"));
        assert_eq!(heading(&edit, "Heading2").chr.italic, accept.then_some(true));
        assert_eq!(authors(&mut edit), ["Casey"]);
        click(&mut edit, "caret.docEnd");
        click(&mut edit, "review.previousChange");
        click(&mut edit, decision);
        assert!(!changed(&edit, "Heading1"));
        assert_eq!(heading(&edit, "Heading1").chr.bold, accept.then_some(true));
        update(&mut edit, true);
        assert_eq!(authors(&mut edit), ["Casey", "Robin"]);
        click(&mut edit, if accept { "review.acceptAll" } else { "review.rejectAll" });
        assert!(!changed(&edit, "Heading1") && !changed(&edit, "Heading2"));
        assert!(authors(&mut edit).is_empty());
    }
}

fn define_numbering(edit: &mut Session) -> u32 {
    run(edit, "list.define", json!({"levels":[{"format":"decimal","text":"%1.","style":"Heading1"}]}))["num"].as_u64().unwrap() as u32
}
#[test]
fn numbering_recomputes_inherited_levels_and_clears_an_explicit_styles_inheritance() {
    let mut edit = editor("List entry");
    for definition in [false, true] {
        mutate(&mut edit, "Heading1").numbering_from_base = true;
        if definition {
            define_numbering(&mut edit);
        } else {
            change(&mut edit, "Heading1", Value::Null, json!({"numbering":{"num":1,"level":1}}));
        }
        assert!(!heading(&edit, "Heading1").numbering_from_base);
    }
    mutate(&mut edit, "Heading1").para.numbering = Some(NumRef::new(1, 0));
    let sub = mutate(&mut edit, "Heading2");
    sub.based_on = Some("Heading1".into());
    sub.para.numbering = Some(NumRef::new(1, 1));
    sub.numbering_from_base = true;
    let list = define_numbering(&mut edit);
    assert!(heading(&edit, "Heading2").numbering_from_base);
    assert_eq!(heading(&edit, "Heading2").para.numbering, Some(NumRef::new(list, 1)));
    change(&mut edit, "Heading1", Value::Null, json!({"numbering":{"num":list+1,"level":0}}));
    assert_eq!(heading(&edit, "Heading2").para.numbering, Some(NumRef::new(list + 1, 1)));
}

#[test]
fn style_metadata_does_not_create_a_false_format_revision() {
    let mut edit = editor("");
    tracking(&mut edit);
    let before = edit.doc.clone();
    let first = mutate(&mut edit, "Heading1");
    first.based_on = Some("Title".into());
    first.next = Some("Heading2".into());
    first.linked = Some("Emphasis".into());
    first.name = "Revised heading name".into();
    first.quick = !first.quick;
    first.table = Some(TableStyleParts::default());
    crate::cmd::fmt_revisions::record(&mut edit, "styles.modify", &before);
    assert!(!changed(&edit, "Heading1"));
}

#[test]
fn docx_style_revision_round_trip_retains_old_properties_author_and_table_metadata() {
    let mut edit = editor("Heading text");
    Arc::make_mut(&mut edit.doc.styles).upsert(Style {
        id: "Ledger".into(),
        name: "Ledger table".into(),
        kind: StyleKind::Table,
        builtin: true,
        quick: true,
        priority: Some(8),
        table: Some(TableStyleParts { header_chr: CharProps { bold: Some(true), ..Default::default() }, ..Default::default() }),
        ..Default::default()
    });
    tracking(&mut edit);
    change(&mut edit, "Heading1", json!({"bold":true}), Value::Null);
    change(&mut edit, "Ledger", json!({"italic":true}), Value::Null);
    let bytes = crate::io::save_bytes("revisions.docx", &edit.doc).unwrap();
    let mut restored = Session::new(crate::io::open_bytes("revisions.docx", &bytes).unwrap());
    let was = ["Heading1", "Ledger"].map(|id| heading(&restored, id).clone());
    let first = was[0].chr_change.as_ref().unwrap();
    assert_eq!((was[0].chr.bold, first.edit.previous.bold), (Some(true), None));
    let revision = &restored.doc.revisions[first.edit.revision as usize];
    assert_eq!((revision.kind, revision.author.as_str()), (RevisionKind::Format, "Skaf Docs User"));
    assert!(was[1].chr_change.is_some() && was[1].table.is_some());

    click(&mut restored, "review.rejectAll");
    let h = heading(&restored, "Heading1");
    let t = heading(&restored, "Ledger");
    assert_eq!((h.chr.bold, t.chr.italic), (None, None));
    for (current, original) in [h, t].into_iter().zip(&was) {
        assert!(!changed(&restored, &current.id));
        assert_eq!(
            (&current.id, &current.name, current.builtin, current.quick, current.priority, &current.table),
            (&original.id, &original.name, original.builtin, original.quick, original.priority, &original.table),
        );
    }
}
