use super::*;
use skaf_docs_model::{Path, Revision, StoryRef, Table};

fn get(doc: &Document, n: usize) -> &Paragraph {
    doc.body[n].as_para().unwrap()
}
fn line(doc: &mut Document, n: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(n)).unwrap()
}
fn edit(app: &mut Session, key: &str, data: Value) -> Value {
    app.run(key, &data).unwrap()
}
fn compare(old: Document, new: &str) -> Session {
    let mut app = Session::new(old);
    let result = edit(&mut app, "review.compare", json!({"text":new}));
    assert!(result["changes"].as_u64().unwrap() > 0);
    app
}
fn from_file(old: Document, new: &Document) -> Session {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("second.docx");
    crate::io::save_path(&file, new).unwrap();
    let mut app = Session::new(old);
    edit(&mut app, "review.compare", json!({"path":file}));
    app
}
fn resolve(app: &mut Session, take: bool) {
    edit(app, if take { "review.acceptAll" } else { "review.rejectAll" }, json!({"stopTracking":true}));
}
fn text(app: &Session, expected: &str) {
    assert_eq!(app.doc.plain_text(StoryRef::Body), expected);
    let expected = expected.split('\n').collect::<Vec<_>>();
    assert_eq!(app.doc.body.len(), expected.len());
    for (index, &part) in expected.iter().enumerate() {
        assert_eq!(get(&app.doc, index).plain_text(), part);
    }
}
#[test]
fn isolated_block_joins_and_empty_paragraphs_are_reversible() {
    let base = "Map\nLegend";
    for (expanded, block, content) in [("Map\nRoute\nLegend", 1, "Route"), ("Map\n\nLegend", 1, ""), ("Map\nLegend\nKey", 2, "Key")] {
        for insert in [true, false] {
            let (before, after) = if insert { (base, expanded) } else { (expanded, base) };
            let mut original = Document::from_text(before);
            if !insert {
                line(&mut original, block).mark.bold = Some(true);
            }
            let report = compare(original, after);
            assert_eq!(report.doc.body.len(), 3);
            let entry = get(&report.doc, block);
            assert_eq!(entry.plain_text(), content);
            assert_eq!((entry.mark.ins.is_some(), entry.mark.del.is_some()), (insert, !insert));
            if !insert {
                assert_eq!(entry.mark.bold, Some(true));
            }
            for accept in [true, false] {
                let mut resolved = Session::new(report.doc.clone());
                resolve(&mut resolved, accept);
                text(&resolved, if accept { after } else { before });
            }
        }
    }
    let mut app = Session::new(Document::from_text("First title\nStable\nLast"));
    let result = edit(&mut app, "review.compare", json!({"text":"New title\nStable\nNext item"}));
    assert!(result["changes"].as_u64().unwrap() >= 2);
    resolve(&mut app, true);
    text(&app, "New title\nStable\nNext item");
}
#[test]
fn resolving_middle_and_terminal_edits_reanchors_typing() {
    for deletion in [false, true] {
        let build = |a: &str, b: &str| if deletion { compare(Document::from_text(b), a) } else { compare(Document::from_text(a), b) };
        let mut app = build("A\nB\nC", "A\nextra\nB\nC");
        app.sel = Selection::caret(Pos::body(2, 1));
        resolve(&mut app, deletion);
        assert_eq!(app.sel, Selection::caret(Pos::body(1, 1)));
        edit(&mut app, "text.insert", json!({"text":"+"}));
        text(&app, "A\nB+\nC");
        for (expanded, k) in [("A\nHouse\nend", 2), ("A\nextra\nHouse\nend", 3)] {
            let mut app = build("A\nHouse", expanded);
            edit(&mut app, "select.range", json!({"anchor":Pos::body(k,0),"focus":Pos::body(k,3)}));
            resolve(&mut app, deletion);
            text(&app, "A\nHouse");
            assert_eq!(app.sel, Selection::caret(Pos::body(1, 5)));
            edit(&mut app, "text.insert", json!({"text":"s"}));
            text(&app, "A\nHouses");
        }
    }
}
#[test]
fn reversed_utf8_selections_survive_edits_and_joins() {
    for deletion in [true, false] {
        for selected in [false, true] {
            let mut app = Session::new(Document::from_text(if deletion { "雪月水Q" } else { "月水Q" }));
            edit(&mut app, "review.trackChanges", json!({"value":true}));
            if deletion {
                app.sel = Selection::new(Pos::body(0, 0), Pos::body(0, 3));
                edit(&mut app, "text.delete", json!({}));
            } else {
                edit(&mut app, "text.insert", json!({"text":"雪"}));
            }
            text(&app, "雪月水Q");
            let span = if selected { 3 } else { 0 };
            app.sel = Selection::new(Pos::body(0, 3 + span), Pos::body(0, 3));
            resolve(&mut app, deletion);
            text(&app, "月水Q");
            assert_eq!(app.sel, Selection::new(Pos::body(0, span), Pos::body(0, 0)));
            edit(&mut app, "text.insert", json!({"text":"Z"}));
            text(&app, if selected { "Z水Q" } else { "Z月水Q" });
        }
    }
    let mut app = Session::new(Document::from_text("First\nødiscard\nx🙂B\nEnd"));
    edit(&mut app, "review.trackChanges", json!({"value":true}));
    app.sel = Selection::new(Pos::body(1, 2), Pos::body(2, 1));
    edit(&mut app, "text.delete", json!({}));
    app.sel = Selection::new(Pos::body(2, 5), Pos::body(1, 0));
    resolve(&mut app, true);
    text(&app, "First\nø🙂B\nEnd");
    assert_eq!(app.sel, Selection::new(Pos::body(1, 6), Pos::body(1, 0)));
    edit(&mut app, "text.insert", json!({"text":"N"}));
    text(&app, "First\nNB\nEnd");
}
#[test]
fn required_paragraph_separators_survive_rejection() {
    for tables in [false, true] {
        let mut doc = Document::new();
        doc.revisions.push(Revision::new(RevisionKind::Insert, "P", ""));
        line(&mut doc, 0).mark.ins = Some(0);
        if tables {
            let grid = Arc::new(Block::Grid(Table::new(1, 1, 72.)));
            doc.body.insert(0, grid.clone());
            doc.body.push(grid);
            doc.body.push(para_block(Paragraph::with_text("Done", Default::default())));
        }
        let mut app = Session::new(doc);
        resolve(&mut app, false);
        if tables {
            assert!(matches!(&*app.doc.body[0], Block::Grid(_)) && matches!(&*app.doc.body[2], Block::Grid(_)));
        }
        assert_eq!(app.doc.body.len(), if tables { 4 } else { 1 });
        let separator = get(&app.doc, usize::from(tables));
        assert!(separator.is_empty() && separator.mark.ins.is_none());
    }
}
#[test]
fn dropping_a_section_does_not_inherit_its_paragraph_style() {
    let mut simple = Document::from_text("One\nTitle");
    let mut extra = Document::from_text("One\nBreak\nTitle");
    line(&mut simple, 1).props.style = Some("Heading1".into());
    line(&mut extra, 2).props.style = Some("Heading1".into());
    line(&mut extra, 1).props.style = Some("Normal".into());
    line(&mut extra, 1).section = Some(Default::default());
    for (source, target, take) in [(&simple, &extra, false), (&extra, &simple, true)] {
        let mut app = from_file(source.clone(), target);
        let p = get(&app.doc, 1);
        assert_eq!(p.plain_text(), "Break");
        assert_eq!((p.mark.del.is_some(), p.mark.ins.is_some()), (take, !take));
        resolve(&mut app, take);
        text(&app, "One\nTitle");
        assert_eq!(get(&app.doc, 1).props.style.as_deref(), Some("Heading1"));
    }
}
#[test]
fn deleted_input_text_is_accepted_before_matching() {
    let mut source = Document::from_text("Front\nHidden\nBack");
    source.revisions.push(Revision::new(RevisionKind::Delete, "Prior", ""));
    let p = line(&mut source, 1);
    for r in &mut p.runs {
        r.props.del = Some(0);
    }
    p.mark.del = Some(0);
    let mut app = Session::new(source);
    assert_eq!(edit(&mut app, "review.compare", json!({"author":"Next","text":"Front\nBack"}))["changes"], 0);
    text(&app, "Front\nBack");
    assert_eq!(edit(&mut app, "review.changes", json!({})), json!([]));
    for k in 0..2 {
        let p = get(&app.doc, k);
        assert!(p.mark.del.is_none() && p.runs.iter().all(|r| r.props.del.is_none()));
    }
    resolve(&mut app, false);
    text(&app, "Front\nBack");
}
#[test]
fn incoming_foreign_marks_are_resolved_before_new_stamps() {
    let start = "Front\nBack";
    for grid in [true, false] {
        let mut second = Document::from_text(if grid { start } else { "Front\nJoin\nBack" });
        second.revisions.push(Revision::new(RevisionKind::Delete, "External", ""));
        if grid {
            let mut table = Table::new(1, 1, 120.);
            let Block::Text(p) = Arc::make_mut(&mut table.rows[0].cells[0].blocks[0]) else { panic!() };
            p.mark.del = Some(0);
            second.body.insert(1, Arc::new(Block::Grid(table)));
        } else {
            line(&mut second, 1).mark.del = Some(0);
        }
        let roundtrip = skaf_docs_docx::read(&skaf_docs_docx::write(&second).unwrap()).unwrap();
        let middle = |doc: &Document| match &*doc.body[1] {
            Block::Grid(t) => t.rows[0].cells[0].blocks[0].as_para().unwrap().clone(),
            Block::Text(p) => p.clone(),
        };
        assert!(middle(&roundtrip).mark.del.is_some());
        let mut app = from_file(Document::from_text(start), &second);
        assert!(app.doc.revisions.iter().all(|r| r.author != "External"));
        let p = middle(&app.doc);
        assert!(p.mark.del.is_none());
        if grid {
            assert!(p.mark.ins.is_some());
            resolve(&mut app, true);
            assert!(matches!(&*app.doc.body[1], Block::Grid(_)));
        } else {
            assert_eq!(app.doc.body.len(), 2);
            assert!(p.runs.iter().any(|r| r.props.ins.is_some()));
            let mut prior = Session::new(app.doc.clone());
            resolve(&mut prior, false);
            text(&prior, start);
            resolve(&mut app, true);
            text(&app, "Front\nJoinBack");
            assert_eq!(edit(&mut app, "review.changes", json!({})), json!([]));
        }
    }
}
