use super::*;

fn drag(editor: &mut Session, unit: &str, bounds: &(Pos, Pos), dest: Pos) -> (Pos, Pos) {
    run(editor, "select.dragUnit", json!({"unit":unit,"start":bounds.0,"end":bounds.1,"pos":dest}));
    (editor.sel.drag.start.clone(), editor.sel.drag.end.clone())
}

#[test]
fn multi_click_drag_preserves_units_and_direction() {
    let p = Pos::body;
    let mut editor = draft("Green blue black. Gold silver.\rSecond row here.\rFinal.");
    point(&mut editor, 0, 7);
    action(&mut editor, "select.word");
    let origin = editor.sel.ordered();
    assert_eq!(origin, (p(0, 6), p(0, 11)));
    for (target, a, b) in [(p(0, 13), p(0, 6), p(0, 16)), (p(0, 2), p(0, 11), p(0, 0)), (p(0, 9), p(0, 6), p(0, 11)), (p(1, 8), p(0, 6), p(1, 11))] {
        assert_eq!(drag(&mut editor, "word", &origin, target), (a, b));
    }
    point(&mut editor, 0, 1);
    action(&mut editor, "select.sentence");
    let sentence = editor.sel.ordered();
    assert_eq!(drag(&mut editor, "sentence", &sentence, p(0, 22)).1.off, 30);
    point(&mut editor, 1, 2);
    action(&mut editor, "select.paragraph");
    let para = editor.sel.ordered();
    assert_eq!(para, (p(1, 0), p(2, 0)));
    assert_eq!(drag(&mut editor, "paragraph", &para, p(0, 7)), (p(2, 0), p(0, 0)));
    assert_eq!(drag(&mut editor, "paragraph", &para, p(2, 1)), (p(1, 0), p(2, 6)));
    let before = editor.doc.clone();
    for id in ["select.line", "select.dragUnit"] {
        for args in
            [json!({}), json!({"pos":true}), json!({"unit":"unknown","pos":p(99,usize::MAX)}), json!({"unit":"line","start":false,"end":null})]
        {
            let _ = editor.run(id, &args);
            assert_eq!(editor.doc, before);
        }
    }
}

#[test]
fn gutter_drag_uses_visual_rows_including_trailing_spaces() {
    let first = "Look for the blue sign near the bus stop. ".repeat(14);
    let mut doc = draft(&format!("{first}\rShort row\rDone"));
    let p = Pos::body;
    let layout = doc.layout();
    let head = layout.caret(&p(0, 0)).unwrap();
    let next = layout.selection_bar_at(head.page, 16., head.top + 1.5 * head.height).unwrap();
    assert!(next.off > 0);
    run(&mut doc, "select.line", json!({"pos":next}));
    let (start, finish) = doc.sel.ordered();
    assert_eq!(start, next);
    assert!(finish.path == start.path && finish.off > start.off && finish.off < first.len());
    assert!(first[..finish.off].ends_with(' '));
    run(&mut doc, "select.line", json!({"pos":p(1,1)}));
    let middle = doc.sel.ordered();
    assert_eq!(middle, (p(1, 0), p(2, 0)));
    assert_eq!(drag(&mut doc, "line", &middle, p(2, 1)), (p(1, 0), p(2, 4)));
    assert_eq!(drag(&mut doc, "line", &middle, next.clone()), (p(2, 0), next));
    drag(&mut doc, "document", &middle, p(0, 0));
    assert_eq!(doc.sel.ordered(), (p(0, 0), p(2, 4)));
}

fn codes(doc: &Document) -> Vec<(&str, &str)> {
    doc.body[0]
        .as_para()
        .unwrap()
        .objects
        .iter()
        .filter_map(|obj| match obj {
            skaf_docs_model::InlineObject::Field { instr, result, .. } => Some((instr.as_str(), result.as_str())),
            _ => None,
        })
        .collect()
}

#[test]
fn enclosures_round_trip_change_shape_and_undo_independently() {
    let sentence = "Units 75 or 月";
    let mut doc = draft(sentence);
    let id = "format.enclose";
    select(&mut doc, "Units");
    assert!(doc.run(id, &json!({"shape":"circle"})).is_err());
    select(&mut doc, "月");
    assert!(doc.run(id, &json!({})).is_err());
    run(&mut doc, id, json!({"shape":"circle"}));
    select(&mut doc, "75");
    run(&mut doc, id, json!({"shape":"diamond","style":"enlarge"}));
    let expected = [(r"eq \o\ac(◇,75) \* enlarge", "75"), (r"eq \o\ac(○,月)", "月")];
    assert_eq!(codes(&doc.doc), expected);
    assert_eq!(codes(&roundtrip(&doc.doc)), expected);
    assert_eq!(text(&doc), sentence);
    doc.sel = crate::Selection::caret(Pos::body(0, "Units \u{fffc}".len()));
    run(&mut doc, id, json!({"shape":"square"}));
    assert_eq!(codes(&doc.doc)[0].0, r"eq \o\ac(□,75) \* enlarge");
    run(&mut doc, id, json!({"shape":null}));
    assert_eq!(doc.selected_text(), "75");
    assert_eq!(text(&doc), sentence);
    for count in 1..=4 {
        action(&mut doc, "edit.undo");
        if count == 2 {
            assert_eq!(codes(&doc.doc), expected);
        }
    }
    assert!(codes(&doc.doc).is_empty());
    assert!(doc.run(id, &json!({"shape":null})).is_err());
    action(&mut doc, "caret.docEnd");
    assert!(doc.run(id, &json!({"shape":"triangle","text":"XYZ"})).is_err());
    run(&mut doc, id, json!({"shape":"triangle","text":"Z"}));
    assert_eq!(codes(&doc.doc), [(r"eq \o\ac(△,Z)", "Z")]);
    assert_eq!(text(&doc), format!("{sentence}Z"));
}

#[test]
fn effective_list_indicator_includes_numbering_overrides() {
    let mut doc = draft("Pick up supplies");
    let flags = |e: &Session| {
        let attrs = &e.doc.para_at(&e.sel.drag.end).unwrap().props;
        let state = cmd::para::list_buttons(&e.doc, e.doc.styles.resolve_para(attrs).numbering);
        (state.bullets(), state.numbering(), state.multilevel())
    };
    let none = (false, false, false);
    assert_eq!(flags(&doc), none);
    action(&mut doc, "para.bullets");
    assert_eq!(flags(&doc), (true, false, false));
    let key = doc.doc.para_at(&doc.sel.drag.end).unwrap().props.numbering.unwrap().num();
    let all = Arc::make_mut(&mut doc.doc.numbering);
    let active = all.nums.iter_mut().find(|item| item.id == key).unwrap();
    active.level_overrides.push((1, skaf_docs_model::numbering::Level { text: "%2)".into(), ..Default::default() }));
    for _ in 0..2 {
        run(&mut doc, "para.listLevel", json!({"level":1}));
        assert_eq!(flags(&doc), (false, true, false));
        action(&mut doc, "para.numbering");
        assert_eq!(flags(&doc), none);
        action(&mut doc, "para.numbering");
    }
    run(&mut doc, "para.numbering", json!({"off":true}));
    run(&mut doc, "para.multilevel", json!({"kind":"legal"}));
    for level in [0, 2] {
        run(&mut doc, "para.listLevel", json!({"level":level}));
        assert_eq!(flags(&doc), (false, true, true));
    }
    run(&mut doc, "para.numbering", json!({"off":true}));
    assert_eq!(flags(&doc), none);
}

#[test]
fn replacement_distinguishes_paragraph_boundaries_from_line_breaks() {
    for delimiter in ['\r', '\n', '\u{2029}'] {
        let mut editor = draft("unit unit");
        run(&mut editor, "edit.replaceAll", json!({"text":"unit","with":format!("X{delimiter}Y")}));
        let lines: Vec<_> = editor.doc.body.iter().map(|b| b.as_para().unwrap().text.as_str()).collect();
        if delimiter == '\n' { assert_eq!(lines, ["X\nY X\nY"]) } else { assert_eq!(lines, ["X", "Y X", "Y"]) }
    }
}
