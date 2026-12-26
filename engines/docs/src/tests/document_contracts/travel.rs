use super::*;
use skaf_docs_model::{Paragraph, PartKind, Path, Revision, RevisionKind, para_block, props::LineSpacing};

fn lines() -> Session {
    Session::new(Document::from_text(&"May\n".repeat(175)))
}

#[test]
fn paging_in_all_views_uses_the_same_first_step_and_stops_at_boundaries() {
    let mut target = None;
    for id in ["view.printLayout", "view.webLayout", "view.draft", "view.outline"] {
        let mut e = lines();
        action(&mut e, id);
        action(&mut e, "caret.docStart");
        let top = e.sel.drag.end.clone();
        action(&mut e, "caret.pageDown");
        assert!(e.sel.drag.end.path.0[0] > 10);
        assert_eq!(&e.sel.drag.end, target.get_or_insert_with(|| e.sel.drag.end.clone()));
        action(&mut e, "caret.pageUp");
        assert_eq!(e.sel.drag.end, top);
        if id == "view.printLayout" {
            let n = e.layout().pages.len();
            assert!(n > 1);
            for (key, end) in [("caret.pageDown", e.doc.end_of(StoryRef::Body)), ("caret.pageUp", top)] {
                for _ in 0..n {
                    action(&mut e, key);
                }
                assert_eq!(e.sel.drag.end, end);
            }
        }
        action(&mut e, "caret.docEnd");
        let end = e.sel.drag.end.clone();
        action(&mut e, "caret.pageDown");
        assert_eq!(e.sel.drag.end, end);
    }
}

#[test]
fn paging_to_narrow_rows_always_advances() {
    let wide = "Sales for the first half of the year";
    let data = format!("{}{wide}{}", "x\n".repeat(15), "\ny".repeat(50));
    for id in ["view.webLayout", "view.draft", "view.outline"] {
        let mut e = Session::new(Document::from_text(&data));
        run(&mut e, "layout.margins", json!({"top":370,"bottom":370}));
        for (idx, key) in e.doc.para_paths(StoryRef::Body).iter().enumerate() {
            let props = &mut e.doc.para_mut(StoryRef::Body, key).unwrap().props;
            props.space_before = Some(0.);
            props.space_after = Some(0.);
            props.line_spacing = Some(LineSpacing::fixed(28.));
            props.indent_right = (idx != 15).then_some(690.);
        }
        action(&mut e, id);
        point(&mut e, 15, 0);
        action(&mut e, "caret.end");
        assert_eq!(e.sel.drag.end, Pos::body(15, wide.len()));
        let initial = e.layout().caret(&e.sel.drag.end).unwrap().x;
        for (event, dir) in [("caret.pageDown", std::cmp::Ordering::Greater), ("caret.pageUp", std::cmp::Ordering::Less)] {
            for step in 0..3 {
                let old = e.sel.drag.end.path.clone();
                action(&mut e, event);
                assert_eq!(e.sel.drag.end.path.cmp(&old), dir);
                if step == 0 && event == "caret.pageDown" {
                    assert!(e.layout().caret(&e.sel.drag.end).unwrap().x < initial);
                }
            }
        }
    }
}

#[test]
fn extending_a_folded_subtree_finds_a_visible_caret() {
    let mut e = lines();
    action(&mut e, "view.outline");
    for row in [0, 8] {
        point(&mut e, row, 0);
        action(&mut e, "outline.promoteToHeading1");
    }
    for id in ["outline.collapse", "outline.selectSubtree"] {
        run(&mut e, id, json!({"block":0}));
    }
    let anchor = e.sel.drag.start.clone();
    assert_eq!(e.sel.drag.end.path, Path::top(7));
    assert!(e.layout().caret(&e.sel.drag.end).is_none());
    run(&mut e, "caret.pageDown", json!({"extend":true}));
    assert_eq!(e.sel.drag.start, anchor);
    assert!(e.sel.drag.end.path > Path::top(8));
    assert!(e.layout().caret(&e.sel.drag.end).is_some());
}

fn add(e: &mut Session, cmd: &str) -> StoryRef {
    action(e, "caret.docStart");
    let reply = run(e, cmd, json!({"text":"City: Oslo"}));
    StoryRef::part(serde_json::from_value(reply.get("story").unwrap_or(&reply["id"]).clone()).unwrap())
}
fn rename(e: &mut Session, count: u32) {
    let changed = run(e, "edit.replaceAll", json!({"text":"Oslo","with":"Lima"}));
    assert_eq!(changed["replaced"], count);
}
fn story(e: &Session, key: StoryRef) -> String {
    e.doc.para_at(&Pos::new(key, Path::top(0), 0)).unwrap().text.replace(skaf_docs_model::para::OBJ, "")
}

#[test]
fn replacement_reaches_live_text_in_one_undo_step() {
    for (tracking, note) in [(false, false), (false, true), (true, false)] {
        let mut e = draft("Oslo to Oslo");
        let linked = ["insert.textBox", "insert.header", "insert.footer", "references.footnote", "references.endnote"].map(|id| add(&mut e, id));
        let excluded = StoryRef::part(e.doc.add_part(PartKind::Comment, vec![para_block(Paragraph::with_text("Oslo", Default::default()))]));
        let origin = if note { linked[3] } else { StoryRef::Body };
        e.sel = crate::Selection::caret(Pos::new(origin, Path::top(0), 0));
        if tracking {
            run(&mut e, "review.trackChanges", json!({"enabled":true}));
        }
        rename(&mut e, 7);
        assert_eq!(story(&e, excluded), "Oslo");
        for key in linked {
            assert!(story(&e, key).contains("Lima"));
            if !tracking {
                assert_eq!(story(&e, key).trim(), "City: Lima");
            }
        }
        if !tracking {
            assert_eq!(story(&e, StoryRef::Body), "Lima to Lima");
            assert!(e.undo());
            assert_eq!(story(&e, StoryRef::Body), "Oslo to Oslo");
            for key in linked {
                assert_eq!(story(&e, key).trim(), "City: Oslo");
            }
        }
    }
}

#[test]
fn tracked_replacement_restores_the_active_story() {
    for from_header in [false, true] {
        let mut e = draft(if from_header { "Oslo" } else { "Home" });
        let part = add(&mut e, "insert.header");
        let key = if from_header { part } else { StoryRef::Body };
        e.sel = crate::Selection::caret(Pos::new(key, Path::top(0), 0));
        let old = e.sel.clone();
        run(&mut e, "review.trackChanges", json!({"enabled":true}));
        rename(&mut e, if from_header { 2 } else { 1 });
        assert_eq!(e.sel.drag.end.story, key);
        assert_eq!(e.in_header_footer(), from_header);
        assert!(story(&e, part).contains("Lima"));
        if from_header {
            assert!(story(&e, key).contains("Lima"));
        } else {
            assert_eq!(e.sel, old);
        }
    }
}

#[test]
fn detached_parts_remain_unchanged_even_when_body_matches() {
    let mut e = draft("Local");
    let header = add(&mut e, "insert.header");
    action(&mut e, "insert.removeHeader");
    let note = add(&mut e, "references.footnote");
    e.doc.delete_range(&Pos::body(0, 0), &Pos::body(0, 1)).unwrap();
    point(&mut e, 0, 0);
    rename(&mut e, 0);
    assert_eq!(e.status, "All done. We made 0 replacements.");
    run(&mut e, "document.setText", json!({"text":"Oslo"}));
    rename(&mut e, 1);
    assert_eq!(text(&e), "Lima");
    for key in [header, note] {
        assert!(story(&e, key).contains("Oslo"));
    }
}

#[test]
fn resolving_a_whole_section_does_not_restyle_its_successor() {
    for (kind, id) in [(RevisionKind::Delete, "review.acceptAll"), (RevisionKind::Insert, "review.rejectAll")] {
        let mut e = Session::new(Document::from_text("Title\nDraft\nNotes"));
        point(&mut e, 2, 0);
        run(&mut e, "para.style", json!({"style":"Heading1"}));
        e.doc.revisions.push(Revision { kind, author: "Writer".into(), move_name: None, timing: From::from((String::new(), None)) });
        e.doc.last_section.margin_left = 64.;
        let mut prior = e.doc.last_section.clone();
        prior.margin_left = 130.;
        let p = e.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
        p.section = Some(Box::new(prior));
        p.props.indent_left = Some(18.);
        let tag = |c: &mut skaf_docs_model::CharProps| if id == "review.acceptAll" { c.del = Some(0) } else { c.ins = Some(0) };
        p.format(0, p.len(), &tag).unwrap();
        tag(&mut p.mark);
        assert_eq!(e.doc.sections().len(), 2);
        action(&mut e, id);
        assert_eq!(e.doc.plain_text(StoryRef::Body), "Title\nNotes");
        let after = e.doc.body[1].as_para().unwrap();
        assert_eq!(after.props.style.as_deref(), Some("Heading1"));
        assert!(after.props.indent_left.is_none() && after.section.is_none());
        assert_eq!(e.doc.sections().len(), 1);
        assert_eq!(e.doc.last_section.margin_left, 64.);
    }
}
