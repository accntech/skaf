use super::{COMMAND, enforced, next_region, outside_unchanged, state, typing_pos};
use crate::{Selection, Session};
use serde_json::{Value, json};
use skaf_docs_model::{Block, Document, InlineObject, Paragraph, PartKind, Path, Pos, StoryRef, para::OBJ, props::CharProps};

mod forms;
mod policy;

fn editor(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

fn run(editor: &mut Session, verb: &str, params: Value) -> Value {
    editor.run(verb, &params).unwrap_or_else(|error| panic!("{verb} failed: {error}"))
}

fn select(editor: &mut Session, text: &str) {
    run(editor, "select.text", json!({"text": text}));
}

fn protect(editor: &mut Session, mode: &str) {
    run(editor, COMMAND, json!({"mode": mode}));
}

fn stop(editor: &mut Session) {
    run(editor, COMMAND, json!({"stop": true}));
}

fn exception(editor: &mut Session, phrase: &str) {
    select(editor, phrase);
    run(editor, COMMAND, json!({"exception": "add"}));
}

fn visible(editor: &Session) -> String {
    editor.doc.plain_text(StoryRef::Body).replace(OBJ, "")
}

fn blocked(editor: &mut Session, actions: &[(&str, Value)]) {
    let original = editor.doc.clone();
    let depth = editor.undo_depth();
    for (verb, params) in actions {
        assert!(editor.run(verb, params).is_err(), "{verb} should be refused with {params}");
        assert_eq!(editor.doc, original, "{verb} changed the protected document");
        assert_eq!(editor.undo_depth(), depth, "{verb} added an undo entry");
    }
}

#[test]
fn an_exception_accepts_edits_between_its_two_boundaries() {
    let mut file = editor("Memo\nProvide a response.\nAppendix");
    exception(&mut file, "Provide a response.");
    protect(&mut file, "readOnly");
    select(&mut file, "response");
    run(&mut file, "text.insert", json!({"text": "number"}));
    assert_eq!(visible(&file), "Memo\nProvide a number.\nAppendix");

    select(&mut file, "Appendix");
    blocked(&mut file, &[("text.insert", json!({"text":"Denied"})), ("format.bold", json!({}))]);
    file.sel = Selection::caret(file.doc.perm_ranges()[0].start.clone());
    blocked(&mut file, &[("text.backspace", json!({}))]);

    for _ in 0..4 {
        let _ = file.run("edit.undo", &json!({}));
        assert!(enforced(&file.doc));
    }
}

#[test]
fn replace_all_handles_the_body_notes_and_headers_under_read_only() {
    let mut file = editor("From: [USER]\nTo: [USER]");
    let head = run(&mut file, "insert.header", json!({"text": "Staff [USER]"}))["story"].as_u64().unwrap() as u32;
    run(&mut file, "caret.docStart", json!({}));
    let note = run(&mut file, "references.footnote", json!({"text":"Record [USER]"}))["id"].as_u64().unwrap() as u32;
    file.sel = Selection::caret(Pos::body(0, 0));
    exception(&mut file, "To: [USER]");
    protect(&mut file, "readOnly");
    let summary = run(&mut file, "edit.replaceAll", json!({"text": "[USER]", "with": "Lee"}));
    assert_eq!(summary["replaced"], 1);
    assert!(visible(&file).contains("From: [USER]"));
    assert!(visible(&file).contains("To: Lee"));
    for id in [head, note] {
        let para = file.doc.para(StoryRef::part(id), &Path::top(0)).unwrap();
        assert!(para.text.contains("[USER]"));
    }
}

#[test]
fn home_end_and_paragraph_splits_keep_insertions_inside_an_exception() {
    let mut file = editor("Subject\nType a line\nClosing");
    exception(&mut file, "Type a line");
    protect(&mut file, "readOnly");
    run(&mut file, "caret.home", json!({}));
    assert_eq!(file.sel.drag.end, Pos::body(1, 0));
    run(&mut file, "text.newParagraph", json!({}));
    run(&mut file, "text.insert", json!({"text": "First "}));
    run(&mut file, "caret.end", json!({}));
    run(&mut file, "text.insert", json!({"text": "! Second"}));
    run(&mut file, "text.newParagraph", json!({}));
    assert_eq!(visible(&file), "Subject\n\nFirst Type a line! Second\n\nClosing");
    for at in [file.doc.start_of(StoryRef::Body), file.doc.end_of(StoryRef::Body)] {
        file.sel = Selection::caret(at);
        blocked(&mut file, &[("text.newParagraph", json!({})), ("text.insert", json!({"text":"Denied"}))]);
    }
}

#[test]
fn an_empty_editable_line_preserves_its_neighbor_when_smart_headings_are_on() {
    let mut file = editor("Summary\n\nSignature");
    run(&mut file, "tools.autocorrect", json!({"headingStyles": true}));
    file.sel = Selection::new(Pos::body(1, 0), Pos::body(2, 0));
    run(&mut file, COMMAND, json!({"exception": "add"}));
    protect(&mut file, "readOnly");
    file.sel = Selection::caret(Pos::body(0, 2));
    run(&mut file, "caret.down", json!({}));
    assert_eq!(file.sel.drag.end, Pos::body(1, 0));
    run(&mut file, "text.newParagraph", json!({}));
    run(&mut file, "text.newParagraph", json!({}));
    run(&mut file, "text.insert", json!({"text": "Items"}));
    assert_eq!(visible(&file), "Summary\n\n\nItems\nSignature");
    assert!(file.doc.body.iter().all(|item| item.as_para().is_none_or(|p| p.props.style.is_none())));
}

#[test]
fn table_formatting_requires_access_to_its_protected_cells() {
    let operations = [
        ("table.shading", json!({"color":"125599"})),
        ("table.properties", json!({"align":"center"})),
        ("table.rowHeight", json!({"height":41})),
        ("table.cellAlign", json!({"value":"bottomRight"})),
        ("table.borders", json!({"kind":"none"})),
    ];
    for whole in [false, true] {
        let mut file = editor("Protected title\nStart here");
        let anchor = Pos::body(1, 0);
        file.sel = Selection::caret(file.doc.end_of(StoryRef::Body));
        run(&mut file, "insert.table", json!({"rows":2,"cols":2}));
        for (index, text) in ["Writable", "Origin", "Time", "Place"].into_iter().enumerate() {
            if index != 0 {
                run(&mut file, "text.tab", json!({}));
            }
            run(&mut file, "text.insert", json!({"text": text}));
        }
        if whole {
            file.sel = Selection::new(anchor, file.doc.end_of(StoryRef::Body));
            run(&mut file, COMMAND, json!({"exception":"add"}));
        } else {
            exception(&mut file, "Writable");
        }
        protect(&mut file, "readOnly");
        select(&mut file, "Writable");
        run(&mut file, "text.insert", json!({"text":"Ready"}));
        select(&mut file, "Ready");
        if whole {
            for (command, params) in &operations {
                run(&mut file, command, params.clone());
            }
        } else {
            blocked(&mut file, &operations);
        }
        select(&mut file, "Protected");
        blocked(&mut file, &[("format.bold", json!({}))]);
    }
}

fn marker(id: u32, group: &str, editor: &str) -> InlineObject {
    InlineObject::PermStart { id, group: group.into(), editor: editor.into() }
}

fn provision(count: usize) -> Session {
    let text = format!("λ {}Here{} 終", OBJ.to_string().repeat(count), OBJ.to_string().repeat(count));
    let para = Paragraph {
        runs: vec![skaf_docs_model::para::Run::new(text.len(), CharProps::default())],
        text,
        objects: (0..count as u32)
            .map(|index| marker(index, "everyone", ""))
            .chain((0..count as u32).map(|id| InlineObject::PermEnd { id }))
            .collect(),
        ..Default::default()
    };
    let mut file = editor("");
    file.doc.body = vec![Block::Text(para).into()];
    file.doc.settings.protection = Some("readOnly".into());
    file
}

#[test]
fn adjacent_markers_keep_caret_normalization_linear_and_utf8_safe() {
    let task_time = || std::fs::read_to_string("/proc/thread-self/schedstat").ok()?.split_whitespace().next()?.parse::<u64>().ok();
    let timing = |count: usize| {
        let file = provision(count);
        let begin = "λ ".len();
        let series = OBJ.len_utf8() * count;
        let end = begin + "Here".len() + 2 * series;
        let now = task_time();
        for _ in 0..3 {
            for (at, expected) in [(begin, begin + series), (end, end - series), (1, 1)] {
                assert_eq!(typing_pos(std::hint::black_box(&file), &Pos::body(0, at)).off, expected);
            }
        }
        task_time()?.checked_sub(now?)
    };
    let small = timing(2_000);
    let large = timing(16_000);
    if let (Some(a), Some(b)) = (small, large) {
        assert!(b < 24 * a + 5_000_000, "marker work scaled from {a} to {b} nanoseconds");
    }
}

#[test]
fn author_ranges_and_duplicate_marker_ids_keep_their_caret_behavior() {
    let formatted = |content: &str, editor: &str| {
        let mut para = Paragraph::new();
        para.push_object(marker(5, "", editor), &CharProps::default());
        para.push_text(content, &CharProps::default());
        para.push_object(InlineObject::PermEnd { id: 5 }, &CharProps::default());
        Block::Text(para).into()
    };
    let mut file = editor("");
    file.author = "  Ada  ".into();
    file.doc.body = vec![formatted("A", "aDA")];
    let head = file.doc.add_part(PartKind::Header, vec![formatted("B", "Lou")]);
    for mode in ["readOnly", "comments"] {
        file.doc.settings.protection = Some(mode.into());
        let width = OBJ.len_utf8();
        for story in [StoryRef::Body, StoryRef::part(head)] {
            let left = Pos::new(story, Path::top(0), 0);
            assert_eq!(typing_pos(&file, &left).off, width);
            let right = Pos::new(story, Path::top(0), 2 * width + 1);
            assert_eq!(typing_pos(&file, &right).off, width + 1);
        }
        assert_eq!(state(&file)["exceptions"], 1);
    }
    let a = Pos::body(0, 0);
    file.doc.settings.protection = Some("forms".into());
    assert_eq!(typing_pos(&file, &a), a);
    assert_eq!(typing_pos(&file, &Pos::body(99, 1)), Pos::body(99, 1));
    file.doc.settings.protection = Some("readOnly".into());
    let mut header_edit = file.doc.clone();
    header_edit.insert_text(&Pos::new(StoryRef::part(head), Path::top(0), OBJ.len_utf8()), "!", &CharProps::default()).unwrap();
    assert!(!outside_unchanged(&file.doc, &header_edit, &file.author));
    let mut paragraph = Paragraph::new();
    paragraph.push_object(InlineObject::PermEnd { id: 5 }, &CharProps::default());
    paragraph.push_object(marker(5, "everyone", ""), &CharProps::default());
    paragraph.push_text("Tail", &CharProps::default());
    file.doc.body = vec![Block::Text(paragraph).into()];
    assert_eq!(typing_pos(&file, &Pos::body(0, OBJ.len_utf8())).off, OBJ.len_utf8() * 2);
}

#[test]
fn permission_ids_wrap_safely_and_ranges_can_be_removed_before_enforcement() {
    let mut file = editor("West and east");
    let opening = file.doc.insert_object(&Pos::body(0, 0), marker(u32::MAX, "everyone", ""), &CharProps::default()).unwrap();
    let edge = Pos::body(0, opening.off + "West".len());
    file.doc.insert_object(&edge, InlineObject::PermEnd { id: u32::MAX }, &CharProps::default()).unwrap();
    exception(&mut file, "east");
    assert_eq!(file.doc.perm_ranges().iter().map(|range| range.id).collect::<Vec<_>>(), [u32::MAX, 0]);
    run(&mut file, COMMAND, json!({"exception":"remove"}));
    assert_eq!(file.doc.perm_ranges().len(), 1);
    run(&mut file, COMMAND, json!({"exception":"removeAll"}));
    assert!(file.doc.perm_ranges().is_empty());
    assert_eq!(visible(&file), "West and east");
}
