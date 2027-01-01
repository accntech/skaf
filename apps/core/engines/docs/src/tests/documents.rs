//! Document ownership and window state are separate contracts.
use crate::{Selection, Session};
use document::{Document, Pos, StoryRef};
use serde_json::{Value, json};

fn blank() -> Session {
    Session::new(Document::new())
}
fn invoke(app: &mut Session, op: &str) -> Value {
    app.run(op, &json!({})).unwrap_or_else(|error| panic!("{op} failed {error}"))
}
fn put(app: &mut Session, words: &str) {
    app.run("text.insert", &json!({"text":words})).unwrap();
}
fn body(app: &Session) -> String {
    app.doc.plain_text(StoryRef::Body)
}
fn order(app: &Session) -> Vec<u64> {
    app.documents().into_iter().map(|entry| entry.id).collect()
}

#[test]
fn each_document_owns_its_history_and_search() {
    for via_menu in [true, false] {
        let mut app = blank();
        let first = app.document_id();
        put(&mut app, "Notes");
        app.find.query = "tes".into();
        if via_menu {
            invoke(&mut app, "file.new");
        } else {
            app.add_document(Document::new());
        }
        let second = app.document_id();
        assert_ne!(first, second);
        assert_eq!(order(&app), [first, second]);
        assert!(app.find.query.is_empty() && body(&app).is_empty());
        let titles = app.documents();
        for (i, doc) in titles.iter().enumerate() {
            assert_eq!(doc.title, format!("Document{}", i + 1));
            assert_eq!((doc.active, doc.dirty), (i == 1, i == 0));
        }
        put(&mut app, "Draft");
        app.find.query = "raf".into();
        for _ in 0..2 {
            app.activate(first).unwrap();
        }
        assert_eq!(app.find.query, "tes");
        invoke(&mut app, "edit.undo");
        assert_eq!(body(&app), "");
        app.with_document(second, |other| {
            assert_eq!(body(other), "Draft");
            assert_eq!(other.undo_depth(), 1);
            assert_eq!(other.find.query, "raf");
        })
        .unwrap();
        assert_eq!(app.document_id(), first);
        invoke(&mut app, "edit.redo");
        app.activate(second).unwrap();
        invoke(&mut app, "edit.undo");
        assert!(body(&app).is_empty());
        assert_eq!(app.with_document(first, |other| body(other)).unwrap(), "Notes");
        invoke(&mut app, "file.new");
        assert_eq!(app.documents()[2].title, "Document3");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn opening_files_reuses_the_pristine_slot_and_deduplicates_existing_paths() {
    let folder = tempfile::tempdir().unwrap();
    let make = |name: &str| {
        let path = folder.path().join(format!("{name}.txt"));
        std::fs::write(&path, name).unwrap();
        path
    };
    let left = make("Left");
    let right = make("Right");
    for pristine in [true, false] {
        let mut app = blank();
        if !pristine {
            put(&mut app, "a");
            invoke(&mut app, "text.backspace");
        }
        assert_eq!(app.is_untouched_blank(), pristine);
        let prior = if pristine { vec![] } else { order(&app) };
        let opened = app.run("file.open", &json!({"path":left})).unwrap();
        assert_eq!(opened["alreadyOpen"], false);
        let a = app.document_id();
        assert_eq!(app.documents().last().unwrap().title, "Left");
        app.run("file.open", &json!({"path":right})).unwrap();
        assert_eq!(body(&app), "Right");
        let b = app.document_id();
        let alias = folder.path().join(".").join("Left.txt");
        let switched = app.run("file.open", &json!({"path":alias})).unwrap();
        assert_eq!(switched["alreadyOpen"], true);
        assert_eq!(switched["id"], a);
        assert_eq!(app.find_open(&right), Some(b));
        assert!(app.run("file.open", &json!({"path":folder.path().join("gone.docx")})).is_err());
        assert_eq!(order(&app), prior.into_iter().chain([a, b]).collect::<Vec<_>>());
        assert_eq!(app.document_id(), a);
        assert_eq!(body(&app), "Left");
    }
}

#[test]
fn closing_uses_open_order_and_replaces_the_final_slot() {
    let mut app = blank();
    let ids = [app.document_id(), app.add_document(Document::new()), app.add_document(Document::new())];
    app.activate(ids[1]).unwrap();
    app.close_document(ids[1]).unwrap();
    assert_eq!(order(&app), [ids[0], ids[2]]);
    assert_eq!(app.document_id(), ids[0]);
    app.close_document(ids[2]).unwrap();
    app.close_document(ids[0]).unwrap();
    let scratch = app.document_id();
    assert!(app.is_untouched_blank() && !ids.contains(&scratch));
    assert!(app.close_document(ids[0]).is_err());
    let neighbor = app.add_document(Document::new());
    app.activate(scratch).unwrap();
    app.close_document(scratch).unwrap();
    assert_eq!(app.document_id(), neighbor);
    assert_eq!(order(&app), [neighbor]);
}

#[test]
fn a_background_document_requires_explicit_discard() {
    let mut app = blank();
    put(&mut app, "unsaved");
    let draft = app.document_id();
    let other = app.add_document(Document::new());
    assert!(app.run("file.closeDocument", &json!({"id":draft})).is_err());
    assert_eq!(order(&app), [draft, other]);
    let report = invoke(&mut app, "file.closeDocument");
    assert_eq!(report["active"], draft);
    assert_eq!(report["closed"], other);
    let report = app.run("file.closeDocument", &json!({"id":draft,"force":true})).unwrap();
    assert_eq!(report["documents"].as_array().unwrap().len(), 1);
    assert!(app.is_untouched_blank());
}

#[test]
fn scoped_operations_route_requests_and_restore_only_live_documents() {
    let mut app = blank();
    put(&mut app, "X");
    let target = app.document_id();
    let front = app.add_document(Document::new());
    put(&mut app, "Y");
    let before = (app.rev(), app.undo_depth(), body(&app));
    app.with_document(target, |tab| {
        assert_eq!(tab.document_id(), target);
        put(tab, "1");
        let _ = tab.run("edit.advancedFind", &json!({}));
    })
    .unwrap();
    assert_eq!((app.rev(), app.undo_depth(), body(&app)), before);
    assert_eq!(app.document_id(), front);
    for req in &app.ui_requests {
        if req.get("open").is_some() {
            assert_eq!(req["document"], target);
        }
    }
    assert!(app.with_document(u64::MAX, |_| ()).is_err());
    app.with_document(target, |tab| tab.close_document(front)).unwrap().unwrap();
    assert_eq!(order(&app), [target]);
    assert_eq!(body(&app), "X1");
}

#[test]
fn narration_stops_at_document_boundaries() {
    let mut app = Session::new(Document::from_text("Start here. Continue reading."));
    invoke(&mut app, "caret.docStart");
    invoke(&mut app, "review.readAloud");
    let old = app.document_id();
    assert_eq!(app.read_aloud.document, Some(old));
    let new = app.add_document(Document::from_text("Read this next."));
    assert_eq!(app.read_aloud.state(), crate::speech::State::Stopped);
    app.run("readAloud.skipCitations", &json!({"value":false})).unwrap();
    assert_eq!(app.read_aloud.document, Some(old));
    invoke(&mut app, "review.readAloud");
    assert_eq!(app.read_aloud.document, Some(new));
}

#[test]
fn window_picker_distinguishes_document_ids_from_native_windows() {
    let mut app = blank();
    let previous = app.document_id();
    invoke(&mut app, "file.new");
    let picker = "view.switchWindows";
    let menu = invoke(&mut app, picker);
    let items = menu["documents"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for (row, entry) in items.iter().zip(app.documents()) {
        assert_eq!(row["title"], entry.title);
        assert_eq!(row["active"], entry.active);
        assert_eq!(row["id"], entry.id);
        for key in ["dirty", "path"] {
            assert!(row.get(key).is_some());
        }
    }
    app.run(picker, &json!({"id":previous})).unwrap();
    for window in [1, 2] {
        if window == 2 {
            app.windows.available = true;
            app.windows.current = Some(1);
            app.windows.others = vec![crate::cmd::view::OtherWindow::new(2, "Preview".into())];
        }
        app.ui_requests.clear();
        app.run(picker, &json!({"window":window})).unwrap();
        assert_eq!(app.ui_requests, [json!({"windows":"switchWindow","window":window})]);
    }
    for window in [json!(3), json!("1"), json!(-2), json!({})] {
        assert!(app.run(picker, &json!({"window":window})).is_err());
    }
    assert_eq!(app.document_id(), previous);
}

#[test]
fn malformed_document_requests_leave_a_usable_session() {
    let mut app = blank();
    let start = app.document_id();
    for id in [json!(0), json!(u64::MAX), json!(-1), json!("1"), json!(1.5), json!(1e300), json!({}), json!([])] {
        for op in ["file.closeDocument", "view.switchWindows"] {
            assert!(app.run(op, &json!({"id":id})).is_err(), "{op} {id}");
            assert_eq!(order(&app), [start]);
        }
    }
    for args in [Value::Null, json!([]), json!({"id":null}), json!({"text":5})] {
        for op in ["file.new", "view.switchWindows", "file.closeDocument"] {
            let _ = app.run(op, &args);
            app.clamp_selection();
            assert!(!app.layout().pages.is_empty());
            assert!(order(&app).contains(&app.document_id()));
        }
    }
}

#[test]
fn ids_never_recycle_but_unused_titles_can() {
    let mut app = blank();
    let initial = app.document_id();
    let parallel = blank();
    app.set_document(Document::new());
    let standby = app.document_id();
    assert_eq!(order(&app), [standby]);
    assert_ne!(initial, parallel.document_id());
    assert_ne!(standby, initial);
    let mut work = blank();
    let placeholder = work.document_id();
    work.release_untitled_name();
    invoke(&mut work, "file.new");
    work.close_document(placeholder).unwrap();
    invoke(&mut work, "file.new");
    put(&mut work, "retain title");
    work.release_untitled_name();
    invoke(&mut work, "file.new");
    for (n, item) in work.documents().iter().enumerate() {
        assert_eq!(item.title, format!("Document{}", n + 1));
    }
    assert_eq!(work.documents().len(), 3);
}

#[test]
fn split_views_share_content_and_history_but_not_cursor_zoom_or_typing_groups() {
    let mut app = blank();
    put(&mut app, "Red blue");
    let end = app.sel.drag.end.clone();
    let mut other = app.copy_view();
    macro_rules! switch {
        () => {{
            let old = app.take_view();
            app.put_view(other);
            other = old;
        }};
    }
    switch!();
    app.run("view.zoom", &json!({"value":150})).unwrap();
    switch!();
    assert_eq!(app.view.zoom, 1.);
    app.run("select.text", &json!({"text":" blue"})).unwrap();
    invoke(&mut app, "text.delete");
    assert_eq!(body(&app), "Red");
    switch!();
    assert_eq!(app.view.zoom, 1.5);
    assert_eq!(app.sel.drag.end.off, 3);
    put(&mut app, "!");
    assert_eq!(body(&app), "Red!");
    for expected in ["Red", "Red blue"] {
        switch!();
        invoke(&mut app, "edit.undo");
        assert_eq!(body(&app), expected);
    }
    switch!();
    app.sel = Selection::caret(end);
    for ch in ["X", "Y", "Z"] {
        put(&mut app, ch);
        switch!();
    }
    invoke(&mut app, "edit.undo");
    let result = body(&app);
    assert!(result.contains('X') && result.contains('Y') && !result.contains('Z'));
    drop(other);
}

#[test]
fn a_window_reenters_a_live_header_or_returns_to_the_saved_body_position() {
    for open in ["insert.editFooter", "insert.editHeader"] {
        for close in [None, Some("insert.closeHeader"), Some("edit.undo")] {
            let mut app = Session::new(Document::from_text("Page\nContents"));
            let body_pos = Selection::caret(Pos::body(1, 3));
            app.sel = body_pos.clone();
            app.run(open, &json!({"page":0})).unwrap();
            if close.is_none() {
                put(&mut app, "Retained");
            }
            let selected = app.sel.clone();
            assert!(app.in_header_footer());
            assert_eq!(app.header_footer.position.section(), Some(0));
            let peer = app.copy_view();
            let held = app.take_view();
            app.put_view(peer);
            let revision = app.rev();
            invoke(&mut app, close.unwrap_or("insert.closeHeader"));
            if close.is_none() {
                app.sel = Selection::caret(Pos::body(0, 0));
                put(&mut app, "Edited ");
                assert_ne!(revision, app.rev());
            } else {
                assert!(app.doc.story(selected.drag.end.story).is_none());
            }
            drop(app.take_view());
            app.put_view(held);
            if close.is_none() {
                assert_eq!(app.sel, selected);
                assert!(app.in_header_footer());
                assert_eq!(app.header_footer.position.section(), Some(0));
                invoke(&mut app, "insert.closeHeader");
            } else {
                assert!(app.header_footer.position.return_to().is_none() && app.header_footer.position.section().is_none());
                assert_eq!(body(&app), "Page\nContents");
            }
            assert_eq!(app.sel, body_pos);
        }
    }
}

#[test]
fn ime_and_extra_selections_follow_their_own_views() {
    let mut app = blank();
    put(&mut app, "keep");
    app.join_next_ime_text_replacement();
    let peer = app.copy_view();
    drop(app.take_view());
    app.put_view(peer);
    put(&mut app, " discard");
    invoke(&mut app, "edit.undo");
    assert_eq!(body(&app), "keep");
    for text_change in [true, false] {
        let mut app = blank();
        put(&mut app, "selected");
        app.also_selected.push(app.doc.start_of(StoryRef::Body));
        let held = app.take_view();
        if text_change {
            put(&mut app, ".");
        } else {
            app.run("file.encrypt", &json!({"password":"fixture only"})).unwrap();
            assert!(app.dirty);
        }
        drop(app.take_view());
        app.put_view(held);
        assert_eq!(app.also_selected.is_empty(), text_change);
    }
}

#[test]
fn proofing_preferences_reach_existing_saved_and_future_views() {
    let mut app = blank();
    for _ in 0..2 {
        invoke(&mut app, "file.new");
    }
    assert!(app.view.proofing);
    for (enabled, op, args) in [
        (false, "file.options", json!({"checkSpelling":false})),
        (true, "review.proofing", json!({"value":true})),
        (false, "review.proofing", json!({"value":false})),
    ] {
        let held = app.take_view();
        app.run(op, &args).unwrap();
        app.put_view(held);
        assert_eq!(app.view.proofing, enabled);
        for id in order(&app) {
            app.activate(id).unwrap();
            assert_eq!(app.prefs.check_spelling, enabled);
            assert_eq!(app.view.proofing, enabled);
        }
        invoke(&mut app, "file.new");
        assert_eq!(app.view.proofing, enabled);
    }
}
