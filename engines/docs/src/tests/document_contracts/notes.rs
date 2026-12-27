use super::*;
use document::{InlineObject, PartKind, para::NoteKind};

fn add(e: &mut Session, kind: &str, word: &str) -> u32 {
    let result = run(e, kind, json!({"text":word,"mark":"*"}));
    e.sel = crate::Selection::caret(e.doc.end_of(StoryRef::Body));
    result["id"].as_u64().unwrap() as u32
}

#[test]
fn note_overrides_are_scoped_and_conversion_updates_both_ends() {
    let mut e = draft("North");
    let first = add(&mut e, "references.footnote", "Map");
    run(&mut e, "layout.break", json!({"kind":"nextPage"}));
    run(&mut e, "text.insert", json!({"text":"South"}));
    let second = add(&mut e, "references.footnote", "Survey");
    let options = "references.noteOptions";
    let result = run(&mut e, options, json!({"scope":"section","numStart":4,"numRestart":"eachSect","numFmt":"lowerLetter"}));
    assert_eq!(result["footnote"]["numStart"], 4);
    assert_eq!(result["footnote"]["numFmt"], "lowerLetter");
    let scope = e.doc.sections();
    assert!(scope[0].1.footnote_pr.is_empty());
    assert_eq!(scope[1].1.footnote_pr.num_start, Some(4));
    for invalid in [json!({"kind":"endnote","numRestart":"eachPage"}), json!({"kind":"endnote","pos":"pageBottom"})] {
        assert!(e.run(options, &invalid).is_err());
    }
    let result = run(&mut e, options, json!({"kind":"endnote","numStart":-1,"pos":"sectEnd"}));
    assert_eq!(result["endnote"]["numStart"], 1);
    assert_eq!(result["endnote"]["pos"], "sectEnd");
    run(&mut e, options, json!({"numStart":7}));
    assert!(e.doc.sections()[1].1.footnote_pr.num_start.is_none());
    assert_eq!(e.doc.settings.footnote_pr.num_start, Some(7));
    let convert = "references.convertNotes";
    let original = e.doc.clone();
    assert_eq!(run(&mut e, convert, json!({"to":"endnote"}))["converted"], 2);
    for id in [first, second] {
        assert_eq!(e.doc.parts[&id].kind, PartKind::Endnote);
        let p = e.doc.para(StoryRef::part(id), &document::Path::top(0)).unwrap();
        assert_eq!(p.props.style.as_deref(), Some("EndnoteText"));
        assert!(matches!(&p.objects[0],InlineObject::NoteRef{custom,kind:NoteKind::Endnote,..} if custom=="*"));
    }
    e.doc.objects_in_reading_order(&mut |o| {
        if let InlineObject::NoteRef { kind, .. } = o {
            assert_eq!(*kind, NoteKind::Endnote)
        }
    });
    action(&mut e, "edit.undo");
    assert_eq!(e.doc, original);
    assert!(e.run(convert, &json!({"to":"invalid"})).is_err());
}

#[test]
fn footnote_navigation_excludes_interleaved_endnotes() {
    let mut e = s();
    for id in ["references.footnote", "references.endnote", "references.footnote"] {
        run(&mut e, "text.insert", json!({"text":"ab"}));
        run(&mut e, id, json!({"text":"ref"}));
        e.sel = crate::Selection::caret(e.doc.end_of(StoryRef::Body));
    }
    point(&mut e, 0, 0);
    for expected in [2, 12] {
        action(&mut e, "references.nextFootnote");
        assert_eq!(e.sel.drag.end, Pos::body(0, expected));
    }
}

#[test]
fn converting_one_note_keeps_the_other_note_and_current_selection() {
    let mut e = draft("North");
    let first = add(&mut e, "references.footnote", "One");
    let second = add(&mut e, "references.footnote", "Two");
    let selection = e.sel.clone();
    let original = e.doc.clone();
    assert_eq!(
        run(&mut e, "references.convertNotes", json!({"to":"endnote","id":second}))["converted"],
        1
    );
    assert_eq!(e.doc.parts[&first].kind, PartKind::Footnote);
    assert_eq!(e.doc.parts[&second].kind, PartKind::Endnote);
    e.doc.objects_in_reading_order(&mut |obj| {
        if let InlineObject::NoteRef { id, kind, .. } = obj {
            assert_eq!(*kind, if *id == second { NoteKind::Endnote } else { NoteKind::Footnote });
        }
    });
    assert_eq!(e.sel, selection);
    action(&mut e, "edit.undo");
    assert_eq!(e.doc, original);
}
