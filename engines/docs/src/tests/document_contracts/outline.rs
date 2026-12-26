use super::*;
use skaf_docs_layout::Placed;

fn outline() -> Session {
    let mut e = Session::new(Document::from_text("News\nA\nWeather\nB\nSport\nC"));
    for (i, kind) in [(0, 1), (2, 2), (4, 1)] {
        e.sel = crate::Selection::caret(Pos::body(i, 0));
        run(&mut e, "para.style", json!({"style":format!("Heading{kind}")}));
    }
    action(&mut e, "view.outline");
    e
}

fn check_visible(e: &mut Session, visible: &[u32]) {
    assert_eq!(action(e, "outline.state")["shown"], json!(visible));
    let mut actual: Vec<_> = e.layout().pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { path, story: StoryRef::Body, .. } => path.0.first().copied(),
            _ => None,
        })
        .collect();
    actual.dedup();
    assert_eq!(actual, visible);
}

#[test]
fn outline_commands_control_both_screen_and_state() {
    let mut e = outline();
    let all = &[0, 1, 2, 3, 4, 5];
    check_visible(&mut e, all);
    run(&mut e, "outline.showLevel", json!({"level":1}));
    check_visible(&mut e, &[0, 4]);
    action(&mut e, "outline.showLevel2");
    check_visible(&mut e, &[0, 2, 4]);
    action(&mut e, "outline.showAll");
    check_visible(&mut e, all);
    action(&mut e, "outline.close");
    assert!(e.run("outline.showLevel1", &json!({})).is_err());
    let registry = cmd::registry();
    for (key, name) in [("1", "showLevel1"), ("A", "showAll"), ("=", "expand"), ("-", "collapse")] {
        let command = registry.by_shortcut(&format!("Alt+Shift+{key}")).unwrap();
        assert_eq!(command.id, format!("outline.{name}"));
    }
    let doc = e.doc.clone();
    assert_eq!(action(&mut e, "view.hideWhiteSpace")["value"], true);
    assert!(e.view.hide_white_space);
    run(&mut e, "view.hideWhiteSpace", json!({"value":false}));
    assert!(!e.view.hide_white_space);
    assert_eq!(e.doc, doc);
}

#[test]
fn hierarchy_move_carries_hidden_children_and_undo_restores_them() {
    let mut e = outline();
    e.sel = crate::Selection::caret(Pos::body(0, 0));
    let partly = &[0, 1, 2, 4, 5];
    let folded = &[0, 4, 5];
    let all = &[0, 1, 2, 3, 4, 5];
    for shown in [partly.as_slice(), folded] {
        action(&mut e, "outline.collapse");
        check_visible(&mut e, shown);
    }
    action(&mut e, "caret.end");
    action(&mut e, "caret.right");
    assert_eq!(e.sel.drag.end, Pos::body(4, 0));
    e.sel.drag.end = Pos::body(5, 1);
    action(&mut e, "outline.moveUp");
    assert_eq!(text(&e), "Sport\nC\nNews\nA\nWeather\nB");
    check_visible(&mut e, &[0, 1, 2]);
    action(&mut e, "edit.undo");
    check_visible(&mut e, folded);
    e.sel = crate::Selection::caret(Pos::body(0, 0));
    for shown in [partly.as_slice(), all] {
        action(&mut e, "outline.expand");
        check_visible(&mut e, shown);
    }
    for shown in [folded.as_slice(), all] {
        run(&mut e, "outline.toggle", json!({"block":0}));
        check_visible(&mut e, shown);
    }
    run(&mut e, "outline.selectSubtree", json!({"block":0}));
    assert_eq!(e.selected_text(), "News\nA\nWeather\nB");
}

#[test]
fn heading_edits_are_undoable_and_validate_level_input() {
    let mut e = outline();
    point(&mut e, 1, 0);
    run(&mut e, "outline.level", json!({"level":3}));
    assert_eq!(action(&mut e, "outline.state")["levels"][1], 3);
    action(&mut e, "edit.undo");
    assert_eq!(action(&mut e, "outline.state")["levels"][1], 10);
    point(&mut e, 2, 0);
    for (id, n) in [("outline.promoteToHeading1", 1), ("outline.demoteToBody", 10)] {
        action(&mut e, id);
        assert_eq!(action(&mut e, "outline.state")["levels"][2], n);
    }
    for args in [json!({}), json!({"level":12})] {
        assert!(e.run("outline.level", &args).is_err());
    }
    let registry = cmd::registry();
    for spec in registry.all().iter().filter(|c| c.id.starts_with("outline.")) {
        let mut test = outline();
        for args in [Value::Null, json!({"block":u64::MAX,"level":false}), json!({"level":-1,"index":"x"})] {
            let response = test.run(spec.id, &args);
            assert!(!crate::tests::caught_panic(&registry, &response), "{}", spec.id);
        }
    }
}

#[test]
fn inserting_before_eight_thousand_folded_sections_preserves_identity() {
    let mut source = String::new();
    for n in 0..8000 {
        source.push_str(&format!("Section {n}\nbody\n"));
    }
    let mut d = Document::from_text(source.trim_end());
    for block in (0..16000).step_by(2) {
        d.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(block)).unwrap().props.style = Some("Heading1".into());
    }
    let mut e = Session::new(d);
    action(&mut e, "view.outline");
    action(&mut e, "outline.showLevel1");
    e.sel = crate::Selection::caret(Pos::body(0, 0));
    action(&mut e, "outline.collapse");
    let titles = |session: &Session| {
        session.view.outline.collapsed.iter().map(|(block, _)| session.doc.body[*block].as_para().unwrap().text.clone()).collect::<Vec<_>>()
    };
    let initial = titles(&e);
    assert_eq!(initial.len(), 8000);
    e.sel = crate::Selection::caret(Pos::body(1, 0));
    for _ in 0..10 {
        action(&mut e, "text.newParagraph");
    }
    for _ in 0..20 {
        action(&mut e, "caret.right");
    }
    assert_eq!(titles(&e), initial);
}
