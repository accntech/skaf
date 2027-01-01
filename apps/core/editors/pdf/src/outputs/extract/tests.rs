use super::{Command, DocId, Editor, Preferences, Root, document, range_text};
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use std::{collections::BTreeSet, sync::Arc};

fn open_organizer(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Editor>, DocId) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let mut source = None;
    let window = cx.open_window(size(px(780.), px(530.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), window, cx);
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 4)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open("Original.pdf", None, bytes, None)
                .unwrap();
            editor.switch(Some(id), cx);
            editor.dispatch(Command::Grid, window, cx);
            source = Some(id);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, window, cx)
    });
    (
        VisualTestContext::from_window(window.into(), cx),
        editor.unwrap(),
        source.unwrap(),
    )
}

fn click(view: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    view.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = view
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("Missing {selector}"));
    view.simulate_click(bounds.center(), modifiers);
    view.update(|window, cx| window.draw(cx).clear(cx));
}

fn enter_range(view: &mut VisualTestContext, editor: &Entity<Editor>, value: &str) {
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.organizer.range.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        });
    });
    view.simulate_input(value);
    view.run_until_parked();
}

#[gpui::test]
fn organizer_extract_uses_live_selection_and_an_anchored_popover(cx: &mut TestAppContext) {
    let (mut view, editor, source) = open_organizer(cx);
    view.update(|window, cx| window.draw(cx).clear(cx));
    let trigger = view.debug_bounds("page-range-presets").unwrap();
    assert_eq!(trigger.size, size(px(22.), px(30.)));
    click(&mut view, "page-range-presets", Modifiers::default());
    view.simulate_keystrokes("down enter");
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).selection, BTreeSet::from([0, 1, 2, 3]));
    });
    click(&mut view, "grid-page-0", Modifiers::default());
    click(
        &mut view,
        "grid-page-2",
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).organizer.range.read(cx).value().as_str(),
            "1-3"
        );
    });

    let modifiers = if cfg!(target_os = "macos") {
        Modifiers {
            platform: true,
            ..Default::default()
        }
    } else {
        Modifiers {
            control: true,
            ..Default::default()
        }
    };
    click(&mut view, "grid-page-1", modifiers);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).selection, BTreeSet::from([0, 2]));
    });

    enter_range(&mut view, &editor, "99");
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Delete, window, cx)
        })
    });
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).count(), 4);
        assert!(!editor.read(cx).organizer.selection_valid());
    });
    enter_range(&mut view, &editor, "4, 2");
    click(&mut view, "g-export", Modifiers::default());
    let popover = view
        .debug_bounds("extract-options")
        .expect("options popover");
    assert!(popover.left() >= view.debug_bounds("g-export").unwrap().right());
    assert!(popover.right() <= px(780.));
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.grid());
        assert!(editor.dialog.is_none());
        assert_eq!(editor.selection, BTreeSet::from([1, 3]));
        assert!(!editor.organizer.extraction.options().delete && !editor.organizer.extraction.options().separate);
    });
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        assert!(editor.read(cx).grid());
        assert!(!editor.read(cx).organizer.extraction.is_open());
    });
    click(&mut view, "g-export", Modifiers::default());
    click(&mut view, "confirm-extract", Modifiers::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let result = editor.doc().unwrap();
        assert_ne!(result.id, source);
        assert_eq!(result.name, "Original extracted.pdf");
        assert_eq!(result.info.pages.len(), 2);
        assert!(result.dirty && result.path.is_none());
        assert_eq!(
            editor
                .workspace
                .primary
                .session
                .get(source)
                .unwrap()
                .info
                .pages
                .len(),
            4
        );
    });
}

#[gpui::test]
fn separate_extraction_cancels_cleanly_and_removes_pages_only_after_writing(
    cx: &mut TestAppContext,
) {
    let (mut view, editor, source) = open_organizer(cx);
    enter_range(&mut view, &editor, "1, 3");
    for selector in [
        "g-export",
        "extract-delete",
        "extract-separate",
        "confirm-extract",
    ] {
        click(&mut view, selector, Modifiers::default());
    }
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        None
    });
    view.run_until_parked();
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).count(), 4);
        assert!(editor.read(cx).organizer.extraction.is_open());
        assert!(!editor.read(cx).organizer.busy());
    });

    let folder = tempfile::tempdir().unwrap();
    click(&mut view, "confirm-extract", Modifiers::default());
    cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_path_buf()]));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.pdf_active(), Some(source));
        assert_eq!(editor.count(), 2);
        assert_eq!(editor.workspace.primary.session.docs().len(), 1);
        assert!(editor.doc().unwrap().dirty);
        assert!(editor.doc().unwrap().can_undo().is_some());
        assert!(!editor.organizer.extraction.is_open());
    });
    let mut files = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(files.len(), 2);
    let mut session = document::session();
    for (page, path) in [1, 3].into_iter().zip(files) {
        let name = format!("Original page {page}.pdf");
        assert_eq!(path.file_name().unwrap().to_str(), Some(name.as_str()));
        let bytes = Arc::new(std::fs::read(path).unwrap());
        let id = session.open(name, None, bytes, None).unwrap();
        assert_eq!(session.get(id).unwrap().info.pages.len(), 1);
    }
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, window, cx))
    });
    view.update(|_, cx| assert_eq!(editor.read(cx).count(), 4));
}

#[gpui::test]
fn changed_source_keeps_its_pages_and_reports_published_files(cx: &mut TestAppContext) {
    use super::CompletedOutput;
    use crate::Edit;

    let (mut view, editor, source) = open_organizer(cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Extracted.pdf");
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.show_extraction(window, cx).unwrap();
            let revision = editor.doc().unwrap().edit_generation();
            let bytes = editor
                .workspace
                .primary
                .session
                .extract(source, &[0])
                .unwrap();
            editor
                .workspace
                .primary
                .session
                .apply(source, Edit::DeletePages { pages: vec![3] })
                .unwrap();
            editor.complete_extraction(
                Ok(Some(CompletedOutput::Tab(
                    "Extracted.pdf".into(),
                    bytes.clone(),
                ))),
                source,
                revision,
                vec![0],
                window,
                cx,
            );
            assert!(
                editor
                    .organizer
                    .extraction
                    .error()
                    .unwrap()
                    .contains("changed during extraction")
            );
            assert_eq!(editor.workspace.primary.session.docs().len(), 1);
            assert_eq!(editor.count(), 3);

            std::fs::write(&path, &*bytes).unwrap();
            editor.complete_extraction(
                Ok(Some(CompletedOutput::Disk {
                    path: path.clone(),
                    count: 1,
                })),
                source,
                revision,
                vec![0],
                window,
                cx,
            );
            assert!(
                editor
                    .organizer
                    .extraction
                    .error()
                    .unwrap()
                    .contains("source pages could not be removed")
            );
            assert_eq!(editor.count(), 3);
            assert_eq!(std::fs::read(&path).unwrap(), *bytes);
            assert_eq!(editor.notices.last_output.as_deref(), Some(path.as_path()));
            assert!(
                editor
                    .notices
                    .toast()
                    .unwrap()
                    .1
                    .contains("Saved Extracted.pdf")
            );
        });
    });
}

#[gpui::test]
fn rejected_source_removal_discards_staged_separate_extraction(cx: &mut TestAppContext) {
    use super::{OutputKind, Snapshot, extract_selection};

    let (mut view, editor, source) = open_organizer(cx);
    let folder = tempfile::tempdir().unwrap();
    let (snapshot, revision) = view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.show_extraction(w, cx).unwrap();
            editor.organizer.extraction.begin();
            let doc = editor.doc().unwrap();
            (
                Snapshot::capture(&editor.workspace.primary.session, doc, OutputKind::Extract)
                    .unwrap(),
                doc.edit_generation(),
            )
        })
    });
    // Extraction writes both pages to temporary files before validating the deletion.
    let deleted = vec![0, 1, 2, 3];
    let result = extract_selection(
        snapshot,
        vec![0, 2],
        Some(folder.path().to_path_buf()),
        "Original",
        &[],
        deleted.clone(),
    );
    let Err(error) = &result else {
        panic!("deletion should refuse to remove every page")
    };
    assert!(error.to_string().contains("keep at least one page"));
    assert!(folder.path().read_dir().unwrap().next().is_none());
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let toast = editor.notices.toast().cloned();
            editor.complete_extraction(result.map(Some), source, revision, deleted, w, cx);
            assert!(!editor.organizer.busy());
            assert!(editor.organizer.extraction.is_open());
            assert!(editor.organizer.extraction.error().is_some());
            assert_eq!(editor.pdf_active(), Some(source));
            assert_eq!(editor.count(), 4);
            assert_eq!(editor.workspace.primary.session.docs().len(), 1);
            assert!(editor.notices.last_output.is_none());
            assert_eq!(editor.notices.toast(), toast.as_ref());
        })
    });
}

#[test]
fn range_text_preserves_gaps_and_compacts_adjacent_pages() {
    assert_eq!(
        range_text([0, 2, 3, 4, 7, 9, 10], |page| page.to_string()),
        "1, 3-5, 8, 10-11"
    );
}
