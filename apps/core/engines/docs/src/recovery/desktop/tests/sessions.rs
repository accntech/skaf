use super::*;

const SECRET: &str = "local test passphrase";
fn type_in(app: &mut Session, words: &str) {
    app.run("text.insert", &json!({"text":words})).unwrap();
}
fn text(app: &Session) -> String {
    app.doc.plain_text(StoryRef::Body)
}
fn restore(app: &mut Session, key: &str) {
    app.run("file.recover", &json!({"restore":key})).unwrap();
}
fn tabs(app: &mut Session, words: &[&str]) -> Vec<u64> {
    let mut ids = vec![];
    for &body in words {
        if !ids.is_empty() {
            app.run("file.new", &json!({})).unwrap();
        }
        type_in(app, body);
        ids.push(app.document_id());
    }
    flush(app);
    ids
}
fn reopen(home: &Sandbox, id: &str) -> Session {
    drop(home.expect_record(id));
    let app = home.session();
    assert!(app.recovery_documents().iter().any(|record| record.id == id));
    app
}

#[test]
fn idle_or_invalid_revisions_are_not_resubmitted() {
    let home = Sandbox::create();
    let mut app = home.session();
    type_in(&mut app, "draft");
    app.doc.last_section.page_w = f32::NAN;
    flush(&mut app);
    let error = app.recovery_error().unwrap().to_owned();
    app.recovery_slot.due = Instant::now();
    app.recovery_tick();
    assert!(!app.recovery_busy());
    assert!(app.recovery_wait().is_none());
    assert_eq!(app.recovery_error().unwrap(), error);
    app.doc.last_section.page_w = 640.;
    type_in(&mut app, ".");
    flush(&mut app);
    assert!(app.recovery_error().is_none());
    assert!(app.recovery_wait().is_none());
    assert_eq!(home.keys().len(), 1);
}

#[test]
fn late_save_and_document_replacement_have_distinct_shutdown_rules() {
    for switched in [false, true] {
        let home = Sandbox::create();
        let mut app = home.session();
        tabs(&mut app, &["first"]);
        let keys = home.keys();
        if switched {
            app.set_document(Document::new())
        } else {
            app.dirty = false
        }
        assert!(!app.dirty);
        assert_eq!(home.keys(), keys);
        app.finish_recovery();
        assert_eq!(home.keys().len(), usize::from(switched));
        assert_eq!(app.recovery_documents().len(), usize::from(switched));
    }
}

#[test]
fn crash_restore_adopts_storage_and_discard_releases_it() {
    let home = Sandbox::create();
    let mut app = home.session();
    tabs(&mut app, &["A pending edit"]);
    let image = app.doc.clone();
    let key = app.recovery_slot.record_id().unwrap().to_owned();
    drop(app);
    let mut restored = reopen(&home, &key);
    restore(&mut restored, &key);
    drain(&mut restored);
    assert_eq!(restored.doc, image);
    assert_eq!(restored.recovery_slot.record_id(), Some(key.as_str()));
    assert!(restored.dirty && restored.path.is_none() && restored.recovery_documents().is_empty());
    drop(restored);
    let mut startup = reopen(&home, &key);
    startup.run("file.recover", &json!({"discard":key})).unwrap();
    drain(&mut startup);
    assert!(home.keys().is_empty() && startup.recovery_documents().is_empty());
}

#[test]
fn recovering_a_file_never_overwrites_the_input() {
    let home = Sandbox::create();
    let source = home.0.path().join("source.txt");
    fs::write(&source, b"original").unwrap();
    let mut app = home.session();
    app.run("file.open", &json!({"path":source})).unwrap();
    type_in(&mut app, "unsaved ");
    flush(&mut app);
    let expected = app.doc.clone();
    let key = app.recovery_slot.record_id().unwrap().to_owned();
    drop(app);
    let mut next = reopen(&home, &key);
    restore(&mut next, &key);
    drain(&mut next);
    assert!(next.dirty && next.path.is_none());
    assert_eq!(next.doc, expected);
    let output = home.0.path().join("independent.json");
    next.run("file.save", &json!({"path":output})).unwrap();
    drain(&mut next);
    assert!(output.is_file() && home.keys().is_empty());
    assert_eq!(fs::read(source).unwrap(), b"original");
}

#[test]
fn automation_paths_and_active_records_are_not_recovery_ids() {
    use crate::file_access::{AutomationRoots, confine};
    let home = Sandbox::create();
    let folder = tempfile::tempdir().unwrap();
    let foreign = folder.path().join("protected.txt");
    fs::write(&foreign, b"safe").unwrap();
    let roots = AutomationRoots::new(Some(folder.path()), Some(folder.path())).unwrap().unwrap();
    let id = home.seed("from profile");
    let mut app = home.session();
    confine(Some(&roots), || {
        for name in [foreign.to_str().unwrap(), "../protected.txt", "00000000000000000000000000000000"] {
            for op in ["restore", "discard"] {
                let reply = app.run("file.recover", &json!({op:name,"root":folder.path()})).unwrap_err();
                assert!(reply.to_string().contains("no such recovery copy"));
            }
        }
        assert_eq!(app.recovery_documents().len(), 1);
        restore(&mut app, &id);
        drain(&mut app);
        assert_eq!(text(&app), "from profile");
        assert!(app.dirty && app.path.is_none());
        assert!(app.run("file.recover", &json!({"discard":id})).is_err());
    });
    assert_eq!(home.keys(), [id]);
    assert_eq!(fs::read(foreign).unwrap(), b"safe");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn enabling_a_password_drains_pending_snapshots_and_suspends_new_writes() {
    let home = Sandbox::create();
    let mut app = home.session();
    type_in(&mut app, "draft");
    app.recovery_slot.due = Instant::now();
    app.recovery_tick();
    assert!(app.recovery_busy());
    app.run("file.encrypt", &json!({"password":SECRET})).unwrap();
    assert!(home.keys().is_empty());
    type_in(&mut app, " update");
    flush(&mut app);
    assert!(home.keys().is_empty());
    app.run("file.encrypt", &json!({"password":null})).unwrap();
    flush(&mut app);
    assert_eq!(home.keys().len(), 1);
}

#[test]
fn failed_plaintext_removal_blocks_password_change() {
    let home = Sandbox::create();
    let mut app = home.session();
    tabs(&mut app, &["restricted"]);
    let dir = home.root().join(&home.keys()[0]);
    let snapshot = version(&dir, 1);
    let bytes = fs::read(&snapshot).unwrap();
    fs::write(dir.join("other"), b"unexpected").unwrap();
    assert!(app.run("file.encrypt", &json!({"password":SECRET})).is_err());
    assert!(app.password.is_none());
    assert_eq!(fs::read(snapshot).unwrap(), bytes);
}

#[test]
fn both_password_open_and_password_save_avoid_plaintext() {
    let home = Sandbox::create();
    let file = home.0.path().join("sealed.docx");
    crate::io::save_path_with(&file, &Document::from_text("original"), Some(SECRET), &Default::default()).unwrap();
    let before = fs::read(&file).unwrap();
    let mut app = home.session();
    app.run("file.open", &json!({"password":SECRET,"path":file})).unwrap();
    type_in(&mut app, "revision");
    flush(&mut app);
    assert_eq!(fs::read_dir(home.root()).unwrap().count(), 0);
    app.run("file.new", &json!({})).unwrap();
    tabs(&mut app, &["public"]);
    assert_eq!(home.keys().len(), 1);
    app.run("file.save", &json!({"path":home.0.path().join("second.docx"),"password":SECRET})).unwrap();
    drain(&mut app);
    assert_eq!(fs::read_dir(home.root()).unwrap().count(), 0);
    assert_eq!(before, fs::read(file).unwrap());
}

#[test]
fn later_edit_or_save_cancels_replacing_a_blank_draft() {
    for save in [true, false] {
        let home = Sandbox::create();
        let key = home.seed("past");
        let mut app = home.session();
        restore(&mut app, &key);
        let dest = home.0.path().join("kept.json");
        if save {
            app.run("file.save", &json!({"path":dest})).unwrap();
        } else {
            type_in(&mut app, "present");
        }
        drain(&mut app);
        if save {
            assert_eq!(text(&app), "");
            assert_eq!(app.path.as_deref(), Some(dest.as_path()));
        } else {
            assert_eq!(text(&app), "present");
            assert!(app.recovery_error().unwrap().contains("document changed"));
        }
        assert_eq!(app.recovery_documents().len(), 1);
    }
}

#[test]
fn delayed_load_belongs_to_the_requesting_tab() {
    let home = Sandbox::create();
    let key = home.seed("history");
    let mut app = home.session();
    let requester = app.document_id();
    restore(&mut app, &key);
    app.run("file.new", &json!({})).unwrap();
    let other = app.document_id();
    type_in(&mut app, "current");
    drain(&mut app);
    assert_eq!(text(&app), "current");
    app.activate(requester).unwrap();
    drain(&mut app);
    assert_eq!(text(&app), "history");
    assert_eq!(app.documents().len(), 2);
    assert_eq!(app.with_document(other, |app| text(app)).unwrap(), "current");
}

#[test]
fn parked_edits_and_password_changes_are_isolated() {
    let home = Sandbox::create();
    let mut app = home.session();
    let ids = tabs(&mut app, &["Parked", "foreground"]);
    let first = app
        .with_document(ids[0], |a| {
            type_in(a, "!");
            a.recovery_slot.record_id().unwrap().to_owned()
        })
        .unwrap();
    flush(&mut app);
    assert_eq!(home.keys().len(), 2);
    assert_eq!(app.document_id(), ids[1]);
    assert_ne!(app.recovery_slot.record_id(), Some(first.as_str()));
    app.run("file.encrypt", &json!({"password":SECRET})).unwrap();
    assert_eq!(home.keys(), std::slice::from_ref(&first));
    drop(app);
    assert_eq!(contents_for(&mut home.expect_record(&first), &first), "Parked!");
}

#[test]
fn save_and_close_prune_only_their_own_slots() {
    for shutdown in [false, true] {
        let home = Sandbox::create();
        let mut app = home.session();
        let ids = tabs(&mut app, &["one", "two", "three"]);
        assert_eq!(home.keys().len(), 3);
        let retained = app.recovery_slot.record_id().unwrap().to_owned();
        app.with_document(ids[0], |tab| tab.run("file.save", &json!({"path":home.0.path().join("copy.json")})).unwrap()).unwrap();
        app.close_document(ids[1]).unwrap();
        if shutdown {
            app.finish_recovery()
        } else {
            drain(&mut app)
        }
        assert_eq!(home.keys(), [retained]);
    }
}

#[test]
fn recover_multiple_after_crash_without_replacing_current_edits() {
    let home = Sandbox::create();
    let mut first = home.session();
    tabs(&mut first, &["one", "two"]);
    let ids = home.keys();
    drop(first);
    for id in &ids {
        drop(home.expect_record(id));
    }
    let mut app = home.session();
    let original = app.document_id();
    type_in(&mut app, "three");
    assert_eq!(app.recovery_documents().len(), 2);
    for key in ids {
        restore(&mut app, &key);
        drain(&mut app);
    }
    assert!(app.recovery_documents().is_empty());
    let mut all: Vec<_> = app.documents().into_iter().map(|tab| app.with_document(tab.id, |app| text(app)).unwrap()).collect();
    all.sort();
    assert_eq!(all, ["one", "three", "two"]);
    assert!(app.with_document(original, |tab| tab.dirty).unwrap());
}
