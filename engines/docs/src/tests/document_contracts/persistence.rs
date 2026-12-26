use super::*;

#[cfg(not(target_arch = "wasm32"))]
mod disk {
    use super::*;
    use crate::io::{file_stamp, save_path_checked, save_text_path_checked};
    use std::{
        fs,
        path::Path,
        time::{Duration, SystemTime},
    };

    fn outside(path: &Path, data: &[u8]) {
        fs::write(path, data).unwrap();
        let stamp = SystemTime::now() + Duration::from_secs(30);
        fs::File::options().write(true).open(path).unwrap().set_modified(stamp).unwrap();
    }
    fn edit(e: &mut Session) {
        run(e, "text.insert", json!({"text":"."}));
    }

    #[test]
    fn guarded_save_requires_a_known_current_file() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("brief.docx");
        let mut e = draft("Local revision");
        let policy = json!({"ifUnchanged":true});
        run(&mut e, "file.save", json!({"path":file}));
        for copy in [false, true] {
            if copy {
                run(&mut e, "file.save", json!({"copy":true,"path":file}));
            }
            edit(&mut e);
            run(&mut e, "file.save", policy.clone());
            assert!(!e.dirty);
        }
        outside(&file, b"remote");
        edit(&mut e);
        let problem = e.run("file.save", &policy).unwrap_err().to_string();
        assert!(problem.contains("brief.docx") && problem.contains("another program"));
        assert_eq!(fs::read(&file).unwrap(), b"remote");
        assert!(e.dirty);
        fs::remove_file(&file).unwrap();
        assert!(e.run("file.save", &policy).is_err());
        assert!(!file.exists());
        outside(&file, b"restored");
        action(&mut e, "file.save");
        let saved = fs::read(&file).unwrap();
        assert_ne!(saved, b"restored");
        edit(&mut e);
        e.disk_stamp = None;
        assert!(e.run("file.save", &policy).is_err());
        assert_eq!(saved, fs::read(&file).unwrap());
        action(&mut e, "file.save");
        edit(&mut e);
        run(&mut e, "file.save", policy);
    }

    #[test]
    fn a_rename_does_not_refresh_a_stale_open_stamp() {
        for rename in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let path = home.path().join("agenda.docx");
            let mut e = s();
            std::fs::write(&path, skaf_docs_docx::write(&Document::from_text("Agenda")).unwrap()).unwrap();
            run(&mut e, "file.open", json!({"path":path}));
            outside(&path, b"other edit");
            let actual = if rename {
                run(&mut e, "file.rename", json!({"name":"meeting"}));
                home.path().join("meeting.docx")
            } else {
                path
            };
            edit(&mut e);
            assert!(e.run("file.save", &json!({"ifUnchanged":true})).is_err());
            assert_eq!(fs::read(actual).unwrap(), b"other edit");
        }
    }

    #[test]
    fn exporting_a_template_updates_only_its_own_stamp() {
        for own in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let other = home.path().join("master.dotx");
            let path = if own { other.clone() } else { home.path().join("notes.docx") };
            let mut e = draft("Report");
            run(&mut e, "file.save", json!({"path":path}));
            let stamp = e.disk_stamp;
            edit(&mut e);
            run(&mut e, "file.saveTemplate", json!({"path":other}));
            if !own {
                assert_eq!(e.disk_stamp, stamp);
                outside(&path, b"concurrent");
            }
            edit(&mut e);
            let saved = e.run("file.save", &json!({"ifUnchanged":true}));
            assert_eq!(saved.is_ok(), own);
            if !own {
                assert_eq!(fs::read(path).unwrap(), b"concurrent");
            }
        }
    }

    #[test]
    fn guarded_text_and_package_writes_return_the_installed_stamp() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("board.docx");
        let doc = Document::from_text("approved");
        fs::write(&file, b"draft").unwrap();
        let outdated = file_stamp(&file).unwrap();
        outside(&file, b"replacement");
        let package = |stamp| save_path_checked(&file, &doc, None, &Default::default(), Some(stamp));
        let plain = |stamp| save_text_path_checked(&file, "notes", Some(stamp));
        for result in [package(outdated), plain(outdated)] {
            assert!(result.unwrap_err().contains("another program"));
            assert_eq!(fs::read(&file).unwrap(), b"replacement");
        }
        let after = package(file_stamp(&file).unwrap()).unwrap();
        assert_eq!(file_stamp(&file), Some(after));
        assert_eq!(skaf_docs_docx::read(&fs::read(&file).unwrap()).unwrap().plain_text(StoryRef::Body), "approved");
        let final_stamp = plain(after).unwrap();
        assert_eq!(file_stamp(&file), Some(final_stamp));
        assert_eq!(fs::read_to_string(&file).unwrap(), "notes");
    }
}

fn styled() -> Session {
    let mut e = s();
    run(&mut e, "insert.table", json!({"rows":2,"cols":3}));
    run(&mut e, "table.newStyle", json!({"name":"Budget","basedOn":"Table Grid","apply":false}));
    e
}

#[test]
fn normal_table_aliases_are_reserved_even_with_case_and_spacing_changes() {
    let mut e = styled();
    let built_in = e.doc.styles.styles.iter().find(|x| x.is_normal_table()).unwrap().name.clone();
    for alias in ["Normal Table", "Table Normal", "normal table", "TABLE NORMAL"] {
        assert!(e.run("table.newStyle", &json!({"name":alias})).is_err());
        for command in ["styles.rename", "table.modifyStyle", "styles.modify"] {
            assert!(e.run(command, &json!({"style":"Budget","name":alias})).is_err());
        }
    }
    assert!(e.run("styles.rename", &json!({"style":"Budget","name":" Table Normal "})).is_err());
    run(&mut e, "table.modifyStyle", json!({"style":built_in,"name":"table normal"}));
    run(&mut e, "styles.modify", json!({"style":"table normal","name":" normal table "}));
    assert_eq!(e.doc.styles.styles.iter().find(|x| x.is_normal_table()).unwrap().name, "normal table");
    run(&mut e, "styles.modify", json!({"style":"Budget","name":" Audit "}));
    for (from, to) in [("Audit", " Normal Table "), ("Table Grid", " Audit "), ("Audit", "Table Grid")] {
        assert!(e.run("styles.modify", &json!({"style":from,"name":to})).is_err());
    }
    run(&mut e, "styles.modify", json!({"style":"Audit","name":"  "}));
    let user = e.doc.styles.find("Audit").unwrap();
    assert_eq!(user.name, "Audit");
    assert_eq!(user.kind, skaf_docs_model::styles::StyleKind::Table);
}

#[test]
fn stable_style_identifiers_do_not_reserve_previous_display_names() {
    for update in ["table.modifyStyle", "styles.modify"] {
        let mut e = styled();
        for (old, new) in [("Budget", "Items"), ("Items", "Budget"), ("Budget", "Items")] {
            run(&mut e, update, json!({"style":old,"name":new}));
            assert_eq!(e.doc.styles.get("Budget").unwrap().name, new);
        }
        run(&mut e, "table.newStyle", json!({"name":"budget","apply":false}));
        assert!(e.run(update, &json!({"style":"Items","name":"Budget"})).is_err());
        run(&mut e, update, json!({"style":"Items","name":"ITEMS"}));
        assert_eq!(e.doc.styles.get("Budget").unwrap().name, "ITEMS");
        assert_eq!(e.doc.styles.styles.iter().filter(|x| x.name.eq_ignore_ascii_case("budget")).count(), 1);
    }
}

#[test]
fn html_clipboard_moves_picture_bytes_to_a_fresh_session() {
    let mut a = s();
    let original = super::artwork::png(11, 13);
    run(&mut a, "insert.picture", json!({"data":cmd::insert::base64_encode(&original)}));
    action(&mut a, "select.all");
    let html = action(&mut a, "edit.copy")["html"].take();
    assert!(html.as_str().unwrap().contains("data:image/png;base64,"));
    let mut b = s();
    run(&mut b, "edit.paste", json!({"text":"","html":html}));
    assert_eq!(b.doc.media.len(), 1);
    let media = b
        .doc
        .body
        .iter()
        .filter_map(|p| p.as_para())
        .flat_map(|p| &p.objects)
        .find_map(|o| match o {
            skaf_docs_model::InlineObject::Image { media, .. } => Some(media),
            _ => None,
        })
        .unwrap();
    assert_eq!(b.doc.media[media].as_slice(), original);
}
